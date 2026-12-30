#!/usr/bin/env python3
"""Runs the Go server next to this one and compares what clients rely on besides the answers themselves:
what keeps a torrent running, how soon a film starts, and the text of `/stat`.

Usage, without network access; it takes about half a minute:

    unshare -rn sh -c 'ip link set lo up; tests/compat/behaviour.py path/to/go/TorrServer path/to/torrserver'

`--show` after that prints both texts. `stat.txt`, which the tests of the engine use, is one of the Go server.
"""

import concurrent.futures
import hashlib
import http.server
import json
import pathlib
import random
import re
import shutil
import sys
import tempfile
import threading
import time
import urllib.request

import interop
from interop import MB, PIECE, TRACKER, Tracker, bencode, check

ANNOUNCE = f"http://127.0.0.1:{TRACKER}/announce"


class Server(interop.Server):
    started = []

    def __init__(self, *args, **settings):
        self.started.append(self)
        super().__init__(*args, **settings)


class Film:
    """A torrent with one file."""

    def __init__(self, name, size, seed=0):
        data = random.Random(seed).randbytes(size)
        self.pieces = [data[i : i + PIECE] for i in range(0, size, PIECE)]
        info = {"name": name, "piece length": PIECE, "length": size, "pieces": b"".join(hashlib.sha1(p).digest() for p in self.pieces)}
        self.file, self.hash = bencode({"announce": ANNOUNCE, "info": info}), hashlib.sha1(bencode(info)).hexdigest()

    def add_to(self, server, save=False, with_data=False):
        if with_data:
            (server.cache / self.hash).mkdir(parents=True)
            for i, piece in enumerate(self.pieces):
                (server.cache / self.hash / str(i)).write_bytes(piece)
        body = b'--XX\r\nContent-Disposition: form-data; name="file"; filename="t"\r\n\r\n' + self.file + b"\r\n"
        if save:
            body += b'--XX\r\nContent-Disposition: form-data; name="save"\r\n\r\ntrue\r\n'
        headers = {"Content-Type": "multipart/form-data; boundary=XX"}
        urllib.request.urlopen(urllib.request.Request(server.url + "/torrent/upload", body + b"--XX--\r\n", headers), timeout=20).read()
        time.sleep(0.5)


def side_by_side(work, *plans):
    with concurrent.futures.ThreadPoolExecutor() as pool:
        return [job.result() for job in [pool.submit(work, *plan) for plan in plans]]


def asking_for_the_cache(binary, port, root):
    """How long a torrent runs that nobody plays, and whether a saved one is started."""
    server, film = Server(binary, port, root, f"cache-{port}", UseDisk=True, TorrentDisconnectTimeout=2), Film("cache.mkv", 2 * MB)

    def ask():
        request = json.dumps({"action": "get", "hash": film.hash}).encode()
        urllib.request.urlopen(server.url + "/cache", request, timeout=10).read()

    def state():
        return next((torrent["stat"] for torrent in server.torrents("list") if torrent["hash"] == film.hash), None)

    def runs_after(seconds, asks):
        end = time.time() + seconds
        while time.time() < end:
            if asks:
                ask()
            time.sleep(0.3)
        return state() is not None

    film.add_to(server)
    result = {"kept by /cache": runs_after(7, True), "closed when nobody asks": not runs_after(7, False)}
    film.add_to(server, save=True)
    server.torrents("drop", hash=film.hash)
    time.sleep(0.5)
    before = state()
    ask()
    time.sleep(1)
    result["started by /cache"] = (before, state()) == (5, 3)
    server.stop()
    return result


def first_bytes(rust, binary, port, root, headers, settings):
    """How long a player waits if the peers have just 1 MB/s."""
    film = Film("play.mkv", 100 * MB, port)
    seeder = Server(rust, port, root, f"seeder-{port}", UseDisk=True, UploadRateLimit=1024)
    film.add_to(seeder, with_data=True)
    server = Server(binary, port + 1, root, f"player-{port}", **{"CacheSize": 64 * MB, "PreloadCache": 50, **settings})
    film.add_to(server)
    time.sleep(1.5)
    start = time.time()
    request = urllib.request.Request(f"{server.url}/stream/x?link={film.hash}&index=1&play", headers=headers)
    with urllib.request.urlopen(request, timeout=60) as answer:
        assert answer.read(65536) == film.pieces[0][:65536]
        passed = time.time() - start
    server.stop()
    seeder.stop()
    return passed


def status(rust, binary, port, root):
    """The text of `/stat` with one torrent that is played and one that waits for its info."""
    film = Film("ready.mkv", 20 * MB, port)  # not the same torrent, or the servers would find each other
    seeder = Server(rust, port, root, f"stat-seeder-{port}", UseDisk=True, UploadRateLimit=2048)
    film.add_to(seeder, with_data=True)
    server = Server(binary, port + 1, root, f"stat-{port}", DisableDHT=False)
    film.add_to(server)
    server.torrents("add", link=f"magnet:?xt=urn:btih:{'0' * 39}{port % 10}&dn=waiting&tr={ANNOUNCE}")
    time.sleep(3)
    with urllib.request.urlopen(f"{server.url}/play/{film.hash}/1", timeout=30) as answer:
        answer.read(100_000)
        time.sleep(0.5)
        text = server.get("/stat").decode()
    server.stop()
    seeder.stop()
    return text


def shape(text):
    """The same rules as in `src/engine/tests.rs`"""
    rules = [
        (r'"[^"]*"', "TEXT"),
        (r"(?m)^(Piece States|Reader Pieces):.+$", r"\1: LIST"),
        (r"flags: \S+,", "flags: LETTERS,"),
        (r"next pieces: \[[0-9 ]*\]", "next pieces: [LIST]"),
        (r"Announce key: \S+", "Announce key: KEY"),
        (r"\b[0-9a-f]{40}\b", "HASH"),
        (r"\b[0-9a-f]{16}\b", "BITS"),
        (r"\b(\d+[hm])*[\d.]+[mµ]?s\b", "TIME"),
        (r"\b\d+(\.\d+)?\b", "0"),
        (r"\(0 [kMG]?B\)", "(SIZE)"),
        (r"(\S) {2,}", r"\1  "),
    ]
    for find, replace in rules:
        text = re.sub(find, replace, text)
    return text


def main():
    go, rust = (str(pathlib.Path(path).resolve()) for path in sys.argv[1:3])
    tracker = http.server.ThreadingHTTPServer(("127.0.0.1", TRACKER), Tracker)
    threading.Thread(target=tracker.serve_forever, daemon=True).start()
    root = tempfile.mkdtemp(prefix="behaviour")

    def caches():
        return side_by_side(asking_for_the_cache, (go, 24000, root), (rust, 24001, root))

    def starts():
        waits, whole = {"PreloadOnPlay": True, "PreloadCache": 15}, {"Range": "bytes=0-"}
        plans = [(go, {}, {}), (rust, {}, {}), (go, whole, {}), (rust, whole, {}), (rust, {}, waits)]
        return side_by_side(first_bytes, *((rust, binary, 23200 + 2 * i, root, *plan) for i, (binary, *plan) in enumerate(plans)))

    def texts():
        return side_by_side(status, (rust, go, 23400, root), (rust, rust, 23402, root))

    try:
        with concurrent.futures.ThreadPoolExecutor() as pool:
            jobs = [pool.submit(work) for work in (caches, starts, texts)]
            (go_cache, rust_cache), times, (go_text, rust_text) = (job.result() for job in jobs)
        for what, expected in go_cache.items():
            check(f"/cache: {what}", rust_cache[what] == expected, f"Go: {expected}, here: {rust_cache[what]}")
        for title, theirs, ours in (("no range", times[0], times[1]), ("bytes=0-", times[2], times[3])):
            check(f"&play, {title}: the film starts as soon", ours < theirs + 2, f"Go: {theirs:.1f} s, here: {ours:.1f} s")
        check("&play waits with PreloadOnPlay", times[4] > 5, f"{times[4]:.1f} s")
        same = shape(go_text) == shape(rust_text)
        check("/stat has the same format", same)
        if not same or "--show" in sys.argv:
            print("--- Go", go_text, "--- here", rust_text, sep="\n")
    except BaseException:
        check.failed = True
        raise
    finally:
        for server in Server.started:
            server.process.kill()
        if check.failed:
            print("logs are in", root)
        else:
            shutil.rmtree(root)
    sys.exit(check.failed)


if __name__ == "__main__":
    main()

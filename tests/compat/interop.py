#!/usr/bin/env python3
"""Exchanges data between the Go server and this one in both directions.

Usage, without network access:

    unshare -rn sh -c 'ip link set lo up; tests/compat/interop.py path/to/go/TorrServer path/to/torrserver'
"""

import concurrent.futures
import hashlib
import http.server
import json
import pathlib
import random
import re
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse
import urllib.request

MB = 1 << 20
PIECE = MB
TRACKER = 23000


def bencode(value):
    if isinstance(value, int):
        return b"i%de" % value
    if isinstance(value, str):
        value = value.encode()
    if isinstance(value, bytes):
        return b"%d:%s" % (len(value), value)
    if isinstance(value, list):
        return b"l" + b"".join(map(bencode, value)) + b"e"
    return b"d" + b"".join(bencode(k) + bencode(value[k]) for k in sorted(value)) + b"e"


class Tracker(http.server.BaseHTTPRequestHandler):
    peers = {}

    def do_GET(self):
        query = dict(p.split("=", 1) for p in urllib.parse.urlparse(self.path).query.split("&") if "=" in p)
        known, own = self.peers.setdefault(query["info_hash"].lower(), set()), int(query["port"])
        known.add(own)
        # A Go server that connects to itself takes no more connections from this IP address for a while
        others = known - {own}
        body = bencode({"interval": 5, "peers": b"".join(socket.inet_aton("127.0.0.1") + struct.pack(">H", p) for p in others)})
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_):
        pass


class Server:
    def __init__(self, binary, port, root, name, args=(), **settings):
        self.url, self.dir = f"http://127.0.0.1:{port}", pathlib.Path(root, name)
        self.dir.mkdir()
        self.cache = self.dir / "cache"
        base = {"CacheSize": 512 * MB, "ReaderReadAHead": 95, "PreloadCache": 10, "ConnectionsLimit": 25, "TorrentDisconnectTimeout": 3600,
                "DisableUPNP": True, "DisableDHT": True, "RetrackersMode": 0, "ResponsiveMode": True, "StoreSettingsInJson": True,
                "PeersListenPort": port + 100, "TorrentsSavePath": str(self.cache)}
        (self.dir / "settings.json").write_text(json.dumps({"BitTorr": {**base, **settings}}))
        self.log = open(self.dir / "log", "w")
        self.process = subprocess.Popen([binary, "-d", self.dir, "-p", str(port), *args], stdout=self.log, stderr=self.log)
        for _ in range(100):
            try:
                self.get("/echo")
                break
            except OSError:
                time.sleep(0.1)

    def get(self, path, **headers):
        with urllib.request.urlopen(urllib.request.Request(self.url + path, headers=headers), timeout=10) as answer:
            return answer.read()

    def torrents(self, action, **values):
        data = json.dumps({"action": action, **values}).encode()
        with urllib.request.urlopen(self.url + "/torrents", data, timeout=30) as answer:
            return json.loads(answer.read() or "null")

    def stop(self):
        self.process.terminate()
        self.process.wait(20)


def check(what, ok, more=""):
    print("ok  " if ok else "FAIL", what, more, flush=True)
    check.failed |= not ok


check.failed = False


def exchange(root, title, seeder, leecher, data, encrypt=False):
    """The seeder has the data in its cache, the leecher plays it."""
    pieces = [data[i : i + PIECE] for i in range(0, len(data), PIECE)]
    info = {"name": f"{title}.mkv", "piece length": PIECE, "length": len(data), "pieces": b"".join(hashlib.sha1(p).digest() for p in pieces)}
    digest = hashlib.sha1(bencode(info)).hexdigest()
    file = pathlib.Path(root, f"{title}.torrent")
    file.write_bytes(bencode({"announce": f"http://127.0.0.1:{TRACKER}/announce", "info": info}))
    (seeder.cache / digest).mkdir(parents=True)
    for i, piece in enumerate(pieces):
        (seeder.cache / digest / str(i)).write_bytes(piece)
    body = b'--XX\r\nContent-Disposition: form-data; name="file"; filename="t"\r\n\r\n' + file.read_bytes() + b"\r\n--XX--\r\n"
    request = urllib.request.Request(seeder.url + "/torrent/upload", body, {"Content-Type": "multipart/form-data; boundary=XX"})
    urllib.request.urlopen(request, timeout=20).read()
    time.sleep(1)

    # the leecher knows only the hash and the tracker, so the info comes from the peer
    start = time.time()
    magnet = f"magnet:?xt=urn:btih:{digest}&tr=" + urllib.parse.quote(f"http://127.0.0.1:{TRACKER}/announce", safe="")
    leecher.torrents("add", link=magnet)
    while leecher.torrents("get", hash=digest)["stat"] != 3 and time.time() < start + 10:
        time.sleep(0.05)
    check(f"{title}: info from the peer", leecher.torrents("get", hash=digest)["stat"] == 3, f"{time.time() - start:.2f} s")

    play = f"/play/{digest}/1"

    def seek(at, length):
        start = time.time()
        part = leecher.get(play, Range=f"bytes={at}-{at + length - 1}")
        return part == data[at : at + length], time.time() - start

    rng = random.Random(1)
    seeks = [seek(rng.randrange(len(data) - MB), 200_000) for _ in range(12)]
    check(f"{title}: seeks", all(ok for ok, _ in seeks), f"longest {max(t for _, t in seeks):.2f} s")
    # players leave in the middle of an answer
    for at in (0, len(data) // 2, len(data) - 5 * MB):
        with urllib.request.urlopen(urllib.request.Request(leecher.url + play, headers={"Range": f"bytes={at}-"}), timeout=30) as answer:
            answer.read(100_000)
    with concurrent.futures.ThreadPoolExecutor() as pool:
        ends = pool.submit(seek, len(data) - 300_000, 300_000)
        start = time.time()
        whole = leecher.get(play)
        passed = time.time() - start
        check(f"{title}: whole file", whole == data, f"{len(data) / MB / passed:.0f} MB/s")
        check(f"{title}: its end at the same time", ends.result()[0], f"{ends.result()[1]:.2f} s")
    state = json.loads(urllib.request.urlopen(leecher.url + "/cache", json.dumps({"action": "get", "hash": digest}).encode()).read())
    limit = state["Capacity"]
    check(f"{title}: cache stays within its size", state["Filled"] <= limit + 8 * PIECE, f'{state["Filled"] / MB:.0f} of {limit / MB:.0f} MB')
    return digest


def main():
    go, rust = (str(pathlib.Path(path).resolve()) for path in sys.argv[1:3])
    server = http.server.ThreadingHTTPServer(("127.0.0.1", TRACKER), Tracker)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    data = random.Random(7).randbytes(160 * MB)
    root = tempfile.mkdtemp(prefix="interop")
    try:
        servers = {}
        plans = [
            ("go-to-rust", go, rust, {}, {}), ("rust-to-go", rust, go, {}, {}),
            ("go-to-rust-encrypted", go, rust, {"ForceEncrypt": True}, {}),
            ("rust-to-go-forced", rust, go, {}, {"ForceEncrypt": True}), ("rust-to-go-encrypted", rust, go, {"ForceEncrypt": True}, {}),
            ("go-to-rust-utp", go, rust, {"DisableTCP": True}, {"DisableTCP": True}), ("rust-to-go-utp", rust, go, {"DisableTCP": True}, {"DisableTCP": True}),
        ]
        only = sys.argv[3:]
        for i, (title, seeder, leecher, *settings) in enumerate(plans):
            if only and title not in only:
                continue
            # without a limit TorrServer uploads only to those who have something to offer
            a = Server(seeder, 23100 + 2 * i, root, title + "-a", UseDisk=True, UploadRateLimit=4 << 20, **settings[0])
            b = Server(leecher, 23101 + 2 * i, root, title + "-b", **{"CacheSize": 48 * MB, **settings[1]})
            servers[title] = (a, b)
            time.sleep(1)
            try:
                exchange(root, title, a, b, data)
            except Exception as err:  # the other directions still count
                check(title, False, repr(err))
                for server in (a, b):
                    status = server.torrents("list")[0]
                    print({k: v for k, v in status.items() if k not in ("data", "torrs_hash", "file_stats")})
                    print(server.get("/stat").decode()[:3000])
            a.stop()
            b.stop()
    finally:
        if check.failed:
            print("logs are in", root)
            shutil.rmtree(pathlib.Path(root, "x"), ignore_errors=True)
        else:
            shutil.rmtree(root)
    sys.exit(check.failed)


if __name__ == "__main__":
    main()

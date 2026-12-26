#!/usr/bin/env python3
"""Compares what the Go server (built with `-tags gst`) and this one make of films.

Usage, without network access:

    unshare -rn sh -c 'ip link set lo up; tests/compat/gst.py path/to/go/TorrServer path/to/torrserver film.mkv [Setting=value...]'
"""

import hashlib
import json
import pathlib
import re
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request

sys.path.insert(0, str(pathlib.Path(__file__).parent))
sys.dont_write_bytecode = True
from interop import MB, Server, bencode  # noqa: E402

PIECE = MB
LANGUAGES = {"srt": b"1\n00:00:02,000 --> 00:00:04,000\nFrom a file\n\n"}


def torrent(film):
    """A folder with the film and subtitles, as bytes of the torrent, its hash and its pieces"""
    name = film.stem
    files = {film.name: film.read_bytes(), **{f"{name}.ru.{kind}": text for kind, text in LANGUAGES.items()}}
    # the Go server does not find a last piece in its cache that is shorter than the others
    files["rest.bin"] = bytes(-sum(map(len, files.values())) % PIECE)
    data = b"".join(files.values())
    pieces = [data[i : i + PIECE] for i in range(0, len(data), PIECE)]
    info = {"name": name, "piece length": PIECE, "files": [{"length": len(d), "path": [n]} for n, d in files.items()],
            "pieces": b"".join(hashlib.sha1(p).digest() for p in pieces)}
    # files are numbered by their names
    return bencode({"info": info}), hashlib.sha1(bencode(info)).hexdigest(), pieces, sorted(files).index(film.name) + 1


class Player:
    def __init__(self, binary, port, root, name, film, config):
        self.name = name
        self.server = Server(binary, port, root, name, UseDisk=True, EnableDebug=True)
        data, self.hash, pieces, self.index = torrent(film)
        (self.server.cache / self.hash).mkdir(parents=True)
        for i, piece in enumerate(pieces):
            (self.server.cache / self.hash / str(i)).write_bytes(piece)
        body = b'--XX\r\nContent-Disposition: form-data; name="file"; filename="t"\r\n\r\n' + data + b"\r\n--XX--\r\n"
        self.get("/torrent/upload", body, {"Content-Type": "multipart/form-data; boundary=XX"})
        defaults = json.loads(self.get("/gst/settings")[2])["defaults"]
        self.get("/gst/settings", json.dumps({"config": {**defaults, **config}}).encode())
        time.sleep(1)

    def get(self, path, data=None, headers={}):
        """Status, headers, body and the time it has taken"""
        start = time.time()
        try:
            answer = urllib.request.urlopen(urllib.request.Request(self.server.url + path, data, headers), timeout=60)
        except urllib.error.HTTPError as error:
            answer = error
        with answer:
            return answer.status, dict(answer.headers), answer.read(), time.time() - start


def boxes(data):
    """The names and sizes of the boxes of an MP4 file"""
    result, at = [], 0
    while at + 8 <= len(data):
        size = int.from_bytes(data[at : at + 4], "big")
        result.append(f"{data[at + 4 : at + 8].decode('latin1')}:{size}")
        if size < 8:
            break
        at += size
    return " ".join(result)


def show(data, kind):
    if kind.startswith("video"):
        return f"{len(data)} bytes, sha1 {hashlib.sha1(data).hexdigest()[:8]}, {boxes(data)}"
    return data.decode(errors="replace")


def compare(players, path, headers={}):
    # pipelines go on in the background, so none of them should always have more time
    compare.count += 1
    order = players if compare.count % 2 else players[::-1]
    answers = {player.name: player.get(path, None, headers) for player in order}
    answers = [answers[player.name] for player in players]
    # how the length is sent does not matter
    ignored = ("Date", "Connection", "Access-Control-Allow-Origin", "Transfer-Encoding", "Content-Length")
    clean = [{k: v for k, v in answer[1].items() if k not in ignored} for answer in answers]
    same = answers[0][0] == answers[1][0] and answers[0][2] == answers[1][2] and clean[0] == clean[1]
    times = ", ".join(f"{answer[3]:.2f}" for answer in answers)
    print("ok  " if same else "DIFF", path, headers or "", answers[0][0], f"[{times} s]", flush=True)
    if not same:
        for player, answer, clean_headers in zip(players, answers, clean):
            print(f"  {player.name}: {answer[0]} {clean_headers if clean[0] != clean[1] else ''}\n    ", end="")
            print(show(answer[2], answer[1].get("Content-Type", "")).replace("\n", "\n    "))
    return answers


compare.count = 0


def main():
    go, rust, film, *settings = sys.argv[1:]
    config = {name: json.loads(value) for name, value in (setting.split("=", 1) for setting in settings)}
    with tempfile.TemporaryDirectory() as root:
        film = pathlib.Path(film)
        players = [Player(go, 21000, root, "go", film, config), Player(rust, 22000, root, "rust", film, config)]
        id, index = players[0].hash, players[0].index
        try:
            compare(players, "/gst/settings")
            compare(players, "/gst/echo")
            compare(players, f"/gst/{id}/probe?index={index}")
            master = compare(players, f"/gst/{id}/master.m3u8?index={index}&audio=0&sid=tv")[0]
            if master[0] != 200:
                return
            id += ".tv"
            playlist = compare(players, f"/gst/{id}/video.m3u8?audio=0")[0][2].decode()
            compare(players, f"/gst/{id}/init.mp4?audio=0")
            segments = re.findall(r"seg/\d+\.m4s", playlist)
            for segment in segments[:3]:
                compare(players, f"/gst/{id}/{segment}")
            compare(players, f"/gst/{id}/{segments[2]}", {"Range": "bytes=100-199"})
            for track in re.findall(r"subs/(\d+)\.m3u8", master[2].decode()):
                compare(players, f"/gst/{id}/subs/{track}.m3u8")
                for number in (0, 1):
                    compare(players, f"/gst/{id}/subs/{track}/{number}.vtt")
            # forwards by one, to the end, beyond it, and back
            for number in dict.fromkeys((min(4, len(segments) - 1), len(segments) - 1, len(segments), 1, 2)):
                compare(players, f"/gst/{id}/seg/{number}.m4s")
            compare(players, f"/gst/{id}/video.m3u8?audio=0&seconds=20")
            compare(players, f"/gst/{id}/heartbeat")
            # another viewer who starts in the middle with another audio track
            compare(players, f"/gst/{players[0].hash}/master.m3u8?id={index}&audio=1&seconds=13&sid=phone")
            other = f"/gst/{players[0].hash}.phone"
            playlist = compare(players, f"{other}/video.m3u8?audio=1&seconds=13")[0][2].decode()
            compare(players, f"{other}/init.mp4?audio=1&seconds=13")
            for segment in re.findall(r"seg/\d+\.m4s", playlist)[:2]:
                compare(players, f"{other}/{segment}")
            compare(players, f"/gst/remove?hash={players[0].hash}.phone")
            compare(players, f"{other}/video.m3u8")
            compare(players, f"/gst/remove?hash={id}")
        finally:
            for player in players:
                player.server.stop()
                log = pathlib.Path(player.server.dir, "log").read_text(errors="replace")
                lines = [line for line in log.splitlines() if "gst" in line.lower() or "GStreamer" in line or re.search("panic|sig|fatal", line.lower())]
                print(f"--- log of {player.name}, ended with {player.server.process.returncode}", *lines[:40], sep="\n")


if __name__ == "__main__":
    main()

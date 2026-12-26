"""Torrents whose data is already in the cache, so they play without peers. The Rust tests make the same data."""

import hashlib
import pathlib

HERE = pathlib.Path(__file__).resolve().parent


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


def split(data, size):
    return [data[i : i + size] for i in range(0, len(data), size)]


class Torrent:
    PIECE = 1 << 16

    def __init__(self, name, files, data):
        self.pieces = split(data, self.PIECE)
        info = {"name": name, "piece length": self.PIECE, "files": [{"length": n, "path": path.split("/")} for path, n in files],
                "pieces": b"".join(hashlib.sha1(piece).digest() for piece in self.pieces)}
        self.FILE = bencode({"announce": "http://127.0.0.1:1/ann", "info": info})
        self.HASH = hashlib.sha1(bencode(info)).hexdigest()

    def write_cache(self, folder):
        folder = pathlib.Path(folder, self.HASH)
        folder.mkdir(parents=True)
        for i, piece in enumerate(self.pieces):
            (folder / str(i)).write_bytes(piece)


def show():
    piece = Torrent.PIECE
    files = [("Show.S01E10.mkv", 3 * piece + 1000), ("Show.S01E2.mkv", 2 * piece - 1000), ("Show.S01E2.rus.srt", 30000),
             ("Тест &.zzz", 35536 + piece)]
    data = b"".join(hashlib.sha1(b"%d" % i).digest() for i in range(7 * piece // 20 + 1))[: 7 * piece]
    return Torrent("Show", files, data)


def film():
    """The files of the folder `film` and zeros: Go only takes whole pieces from the cache."""
    files = [(name, (HERE / "film" / name).read_bytes()) for name in FILM_NAMES]
    files.append(("zeros", bytes(Torrent.PIECE - sum(len(data) for _, data in files))))
    return Torrent("Film", [(name, len(data)) for name, data in files], b"".join(data for _, data in files))


FILM_NAMES = sorted(str(p.relative_to(HERE / "film")) for p in (HERE / "film").rglob("*") if p.is_file())
Show, Film = show(), film()
TORRENTS = {"show": Show, "film": Film}

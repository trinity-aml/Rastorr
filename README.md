# TorrServer-RS

A Rust port of [TorrServer](https://github.com/YouROK/TorrServer) **MatriX.153**: it streams torrents
over HTTP without downloading them first. The BitTorrent part is built on the crates of
[mtorrent](https://github.com/DanglingPointer/mtorrent).

It replaces the original in place. The HTTP API, `config.db`, `settings.json`, `accs.db`, the
command line and the `TS_*` variables of the Docker image are the same, and so is the name of the
program, `torrserver`. `/echo` still answers `MatriX.153`, as clients look at that number.

## Build

Rust 1.91 or newer is needed. The web interface comes first; without it the pages of the original
are used, which do not know the additions below.

    (cd web && yarn install --frozen-lockfile && yarn build)
    cargo build --release

The result is `target/release/torrserver`. Start it with `--help` to see the options.

| Cargo feature | On by default | What it adds |
|---|---|---|
| `dlna` | yes | Torrents for TVs |
| `fuse` | yes | Torrents as files, `--fusepath`; not on Windows |
| `telegram` | yes | A bot, `--tgtoken` |
| `webdav` | yes | Torrents as a WebDAV share, `--webdav` |
| `gst` | no | Films in formats that browsers cannot play. GStreamer 1.22 or newer has to be installed |

`TS_VERSION` at build time changes the version that is shown. The Android client expects the first
number in it to be 132 or higher.

**Docker:** `docker build -t torrserver-rs .` The program in the image is linked statically, so it
cannot use GStreamer.

**FreeBSD 13 and newer**, built on Linux with clang: `build/freebsd.sh [amd64] [arm64]`.

## In addition to MatriX.153

From the fork [TorrServer-LT](https://github.com/trinity-aml/TorrServer-LT):

- search in JacRed; categories and pages in Torznab searches
- `/runtime/status` and a page for it in the web interface
- `--streamwa` (`TS_STREAM_WA_ENABLE`): streams without a password when `--httpauth` is on
- preloading before a film is played for the first time
- playlists through GStreamer, and the preferred language of the sound
- export and import of the library, a speed test, and a player window that can be moved

## Tests

    cargo test
    cargo test --features gst

They need no network. `tests/compat.rs` and `tests/telegram.rs` compare the answers with recordings of
the Go server; `tests/compat/record.py` and `tests/telegram/record.py` make these. `server/` holds the
Go sources for reference.

## Not tried yet

Real TVs and players, a real Telegram bot, live JacRed and Torznab servers, hardware encoders, FUSE
inside a container, and running on Windows, macOS and ARM.

## License

GPL-3.0, like TorrServer. The changed crates in [`vendor/`](vendor/README.md) are under Apache-2.0.

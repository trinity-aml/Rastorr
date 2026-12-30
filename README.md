# Rastorr

A Rust port of [TorrServer](https://github.com/YouROK/TorrServer) **MatriX.153**: it streams torrents
over HTTP without downloading them first. The BitTorrent part is built on the crates of
[mtorrent](https://github.com/DanglingPointer/mtorrent). Up to 1.0.6 it was called TorrServer-RS.

It replaces the original in place. The HTTP API, `config.db`, `settings.json`, `accs.db`, the
command line and the `TS_*` variables of the Docker image are the same, and so is the name of the
program, `torrserver`. `/echo` still begins with `MatriX.153`, as clients look at that number. The programs
in the releases add their own one, for example `MatriX.153.RS-1.0.7`.

## Install

On Linux with systemd and on macOS a script installs the server as a service. It starts together with the computer,
on macOS when you log in, unless you choose otherwise. The script asks what it needs to know, in English or Russian.
Other ways are below: the program [by hand](#start) and [Docker](#docker).

**Linux** (amd64, 386, arm64, arm7, arm5, riscv64):

    curl -fsSL https://raw.githubusercontent.com/trinity-aml/Rastorr/master/installRastorrLinux.sh -o installRastorrLinux.sh
    sudo bash ./installRastorrLinux.sh

**macOS** (Apple silicon and Intel), without `sudo`:

    curl -fsSL https://raw.githubusercontent.com/trinity-aml/Rastorr/master/installRastorrMac.sh -o installRastorrMac.sh
    bash ./installRastorrMac.sh

The page is at `http://<address of the computer>:8090` then. Started again, the script updates the server, changes its
settings or removes it. With a command it does not have to ask:

| Command | What it does |
|---|---|
| `--install [VERSION]` | installs the newest version, or this one, for example `1.0.9` |
| `--update` | changes to the newest version |
| `--check` | shows the installed and the newest version |
| `--down VERSION` | changes to an older version, 1.0.7 or newer |
| `--reconfigure` | asks for port, password, read-only mode and log again |
| `--change-user USER` | Linux: runs the service as `root` or `torrserver` |
| `--remove` | removes the program **with all settings and torrents** |

| Option | What it does |
|---|---|
| `--silent` | asks nothing. A new installation gets port 8090, no password and no log, on Linux also BBR if the system has it; an existing one keeps its settings |
| `--gst` | the program with GStreamer, which converts films for browsers. On Linux (amd64 and arm64) the script also installs GStreamer. Updates stay with it, `--no-gst` goes back |
| `--root` | Linux: runs the service as root instead of the user `torrserver` |

In one line, without questions:

    curl -fsSL https://raw.githubusercontent.com/trinity-aml/Rastorr/master/installRastorrLinux.sh | sudo bash -s -- --install --silent

Everything is in `/opt/torrserver`, on macOS in `/Users/Shared/TorrServer`, and the service is called `torrserver`, all
as in the scripts of the original. If one of these has installed TorrServer, `--install` goes on with its settings and
torrents and puts a copy of them into the folder `before-rastorr`. The program of the original stays there too; on
Linux its own script brings it back with `--install`. More options of the server can be added to `/opt/torrserver/torrserver.config`,
on macOS to `torrserver.plist`; the script keeps them.

## Start

The programs are in the [releases](https://github.com/trinity-aml/Rastorr/releases), with a table
that says which file is for which system. On Linux, macOS and FreeBSD make the file executable first
(`chmod +x`). Then

    ./Rastorr-linux-amd64 --path <folder>

keeps settings and torrents in this folder, which has to exist, or in the current one without `--path`.
The page is at `http://<address of the computer>:8090`; `--port` changes the port, `--help` shows all
options.

To switch from the original, stop it and start this program with the same folder. Make a copy of the
folder before that.

If the system does not find the address of `themoviedb.org`, or a wrong one, the server asks a public name server
instead: Quad9, Google, Cloudflare, OpenDNS or Verisign, whichever answers first. The log says so. The original does
the same. So the programs for Linux work on Android too, which has no `/etc/resolv.conf`.

### Docker

`docker compose up -d` starts the published image with the settings in
[docker-compose.yml](docker-compose.yml). Its name is `ghcr.io/trinity-aml/rastorr` now; with the old one,
`torrserver-rs`, there are no new versions after 1.0.6. If you have a `docker-compose.yml` from before, change only
the name of the image in it. To use the new file instead, run `docker compose down` with the old one first and rename
the folder `torrserver` with your data to `rastorr`.

## Build

Rust 1.91 or newer and Node.js 22.12 or newer are needed. The web interface comes first; without it the
pages of the original are used, which do not know the additions below.

    (cd web && npm ci && npm run build)
    cargo build --release

The result is `target/release/torrserver`.

| Cargo feature | On by default | What it adds |
|---|---|---|
| `dlna` | yes | Torrents for TVs |
| `fuse` | yes | Torrents as files, `--fusepath`; not on Windows |
| `telegram` | yes | A bot, `--tgtoken` |
| `webdav` | yes | Torrents as a WebDAV share, `--webdav` |
| `gst` | no | Films in formats that browsers cannot play. GStreamer 1.22 or newer has to be installed |

`TS_VERSION` at build time changes the version that is shown. The Android client expects the first
number in it to be 132 or higher.

**Docker:** `docker build -t rastorr .` makes an image from the sources. The program in it is linked
statically, so it cannot use GStreamer.

**Other systems:** `build/build.sh <platform>...` builds for the platforms of the original, for example
`linux-mipsle`, `android-arm7` or `gst-linux-arm64`; `build/build.sh --list all` shows them. Its first
lines say what has to be installed.

### iOS

Apps on iOS cannot start other programs, so the server is a library for them, as in the original:
`Rastorr-ios-TorrServerKit.xcframework.zip`, for iOS 18.0 and newer, devices and simulators.
`build/ios.sh` makes it on macOS with Xcode. The names are the same, so an app can take either:

```swift
import TorrServerKit

let error = TorrserverkitStartServer(8090, folder) // empty if all is well
// http://127.0.0.1:8090 answers now
TorrserverkitStopServer()
```

The app needs `NSAllowsLocalNetworking` in `NSAppTransportSecurity` and a text in
`NSLocalNetworkUsageDescription`. Settings, torrents and logs are kept in `folder`. FUSE, GStreamer and
ffprobe are not available there. An app that contains the library falls under GPL-3.0.

## Posters and information about films

To find posters, and to tell what a film is about, the web interface needs a key of
[TMDB](https://www.themoviedb.org/settings/api):
**Settings → Players and posters**. It is saved in the settings of the server, so it has to be entered only once.
The addresses of TMDB can be changed there as well.

With a key the page of a torrent shows a picture, the description, the rating and the actors. The browser asks TMDB
for the name in the title of the torrent when the page is opened. If TMDB has no film with this name and year, nothing
is shown; another title for the torrent (**Edit**) makes it look again.

## Search in RuTor

The server does not ask RuTor itself. It downloads a ready-made list (about 50 MB) into its settings folder and
searches that, which takes about 400 MB of RAM. Every 3 hours it looks for a newer one. **Settings → Search** has a
field for the address of another list, such as `http://yourrutorbase.com/rutor.ls`; `http://` can be left out. If
it is empty or does not work, the server takes its standard address, and if that does not work either, a reserve. A new
list replaces the old one only after it could be read. `/rutor/status` tells how many torrents there are, whether the
list is loading, and what went wrong.

## Builds on GitHub

A new tag builds everything and publishes a release and a Docker image. The version is the tag, so it
should look like `MatriX.153.RS-1.0.0`.

To build by hand, open **Actions → Build → Run workflow**. *Use workflow from* chooses a branch or a
tag, *Platform* one platform, a group such as `linux`, or `all`. The files are at the bottom of the page
of the run. With *Publish* they also go into the release of the tag.

## In addition to MatriX.153

From the fork [TorrServer-LT](https://github.com/trinity-aml/TorrServer-LT):

- search in JacRed; categories and pages in Torznab searches
- `/runtime/status` and a page for it in the web interface
- `--streamwa` (`TS_STREAM_WA_ENABLE`): streams without a password when `--httpauth` is on
- *Fill the buffer before playback of a torrent starts* in the settings of the cache (`PreloadOnPlay`): films wait
  for that also in players that do not ask for it. Off unless you switch it on
- playlists through GStreamer, and the preferred language of the sound
- export and import of the library, a speed test between the device and the server with a dial, and a
  player window that can be moved

After ideas from the fork [TorrServer NextGen](https://github.com/lampac-nextgen/TorrServer):

- the player on the page shows the subtitle files of a torrent, and goes on where a film was left if
  *Track playback timecode* is on in the settings
- *Play from here* in the list of files: this episode and those after it, in VLC, Infuse, IINA or as a
  playlist; a button for VidHub
- the log on the page and at `/logs`; it is written with levels, `--loglevel` (`TS_LOG_LEVEL`), and
  continued in a new file when it gets too long, `--logmaxsize` (`TS_LOG_MAX_SIZE`) and `--logkeep`
  (`TS_LOG_KEEP`)
- `--disable-shutdown` (`TS_DISABLE_SHUTDOWN`): nobody can stop the server over HTTP
- changes of `accs.db` count without a restart
- the page as an app, see below
- *Continue watching* above the torrents and on the posters: what was not watched to the end goes on from
  there. This too needs *Track playback timecode*
- the sound can be changed while a film plays (with GStreamer); the player shows speed, peers and cache
- single files can be marked as viewed, the list of files can be searched, and *Info* shows what is in a
  file: codecs, resolution, HDR, sound and subtitles (needs ffprobe)
- the details of a torrent show the speed of the last three minutes next to the bit rate of the film, and
  how much is loaded ahead (the bit rate needs ffprobe)
- the search asks Torznab, RuTor and JacRed at once and shows a torrent that several trackers have once
- several torrents can be dropped or deleted together; a playlist of the torrents that the list shows;
  sorting and category are remembered
- what the button *Play* of a torrent opens: the player of the page, another program, or the link is copied
- torrents can be added without saving them to the library

Other differences:

- a torrent has up to 50 peers (`ConnectionsLimit`), the original has 25. Up to 500 of the addresses it knows
  are tried at the same time (`HalfOpenLimit`), so that the fast peers are found soon; less may help if the
  router cannot cope with so many
- a torrent that nobody watches is closed after the time in the settings, also if GStreamer converted it
- `/cache` starts a torrent and keeps it running, as in the original, but not if the request has
  `"peek": true`. The page asks that way, so looking at the cache there changes nothing
- TCP and uTP cannot both be switched off, as nothing could be downloaded then
- the IP lists and the blocked sites also apply to the port of the media server for TVs (DLNA)

## The page as an app

Browsers can install the page as an app. It then opens magnet links and `.torrent` files, and on
Android it is in the menu *Share*. They allow this only for `https://` with a certificate that they
trust, and for `http://localhost`. Which of these things work depends on the browser; Chrome and Edge
know most of them.

## Tests

    cargo test
    cargo test --features gst
    (cd web && npm test)

They need no network. `tests/compat.rs` and `tests/telegram.rs` compare the answers with recordings of
the Go server; `tests/compat/record.py` and `tests/telegram/record.py` make these with a program built
from [its sources](https://github.com/YouROK/TorrServer/tree/MatriX.153). `original-pages/` holds the web
interface of the original.

Two scripts run such a program next to this one: `tests/compat/interop.py` lets them exchange data, and
`tests/compat/behaviour.py` compares what keeps a torrent running, how soon a film starts and the text of
`/stat`. How to start them is written at their top.

GitHub runs them after every push to `master`, those of the server on Linux (x86_64 and ARM), macOS and
Windows. There `tests/install.sh` also tries the scripts that install the server, on Ubuntu and macOS.

## Not tried yet

A real Telegram bot, and FUSE inside a container and on macOS. The programs for FreeBSD on ARM and for
Android on ARM have only been built; those for x86_64 were started, on FreeBSD 14.5, Android 5.0 and 16. Those
for Linux on MIPS, RISC-V and 32-bit ARM ran only in an emulator.

## License

GPL-3.0, like TorrServer. The changed crates in [`vendor/`](vendor/README.md) keep their licenses:
Apache-2.0 (mtorrent) and MIT (fuser).

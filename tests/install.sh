#!/usr/bin/env bash
# Tries the script that installs the server on this system, with the published releases: it installs an older version,
# updates it, writes the settings again and removes everything. Only for computers that are thrown away afterwards, such
# as those of GitHub: an installation that is there would be removed as well.
set -euo pipefail
[[ ${CI:-} ]] || { echo 'This removes an installed server with its settings. CI=1 says that this is all right' >&2; exit 1; }
cd "$(dirname "$0")/.."

if [[ $(uname) == Darwin ]]; then
    # the old bash of macOS, not a newer one that somebody has installed
    script=(/bin/bash installRastorrMac.sh) folder=/Users/Shared/TorrServer
else
    script=(sudo bash installRastorrLinux.sh) folder=/opt/torrserver
    shellcheck -S error installRastorr*.sh tests/install.sh
fi

run() { echo "== $*"; "${script[@]}" "$@"; }
version() { curl -fsS --max-time 5 http://127.0.0.1:8090/echo; }
fail() { echo "FAILED: $*" >&2; exit 1; }

run --help > /dev/null
run --install 1.0.8 --silent
[[ $(version) == MatriX.153.RS-1.0.8 ]] || fail 'not the version that was asked for'
run --update --silent
newest=$(version)
[[ $newest != MatriX.153.RS-1.0.8 ]] || fail 'not updated'
run --check
run --reconfigure --silent
[[ $(version) == "$newest" ]] || fail 'does not run after new settings'
if [[ $folder == /opt/* ]]; then
    run --install --gst --silent
    [[ $(version) == "$newest" && -x $(command -v gst-launch-1.0) && -e $(echo $folder/Rastorr-gst-*) ]] || fail 'no GStreamer'
    run --install --no-gst --silent
fi
if run --install 0.0.1 --silent; then fail 'installs a version that does not exist'; fi
[[ $(version) == "$newest" ]] || fail 'a failed installation has stopped the server'
run --remove --silent
[[ ! -e $folder ]] || fail "$folder is still there"
! version 2> /dev/null || fail 'still runs'
echo 'All right'

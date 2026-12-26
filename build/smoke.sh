#!/usr/bin/env bash
# Starts a finished program and asks it for its version, a page and the list of torrents, also over
# HTTPS with a certificate that it makes:
# build/smoke.sh <file> <version> [program that runs it, for example qemu-mips]
set -euo pipefail
file=$(realpath "$1") version=$2
shift 2
dir=$(mktemp -d)
port=$((20000 + RANDOM % 20000))
[[ $("$@" "$file" --version | tr -d '\r') == "TorrServer-RS $version" ]] || { echo "wrong version" >&2; exit 1; }
"$@" "$file" --path "$dir" --port "$port" --ip 127.0.0.1 --ssl --sslport "$((port + 1))" > "$dir/log" 2>&1 &
server=$!
finish() {
    kill "$server" 2>/dev/null || true
    for _ in {1..40}; do
        kill -0 "$server" 2>/dev/null || break
        sleep 0.5
    done
    kill -9 "$server" 2>/dev/null || true
    wait "$server" 2>/dev/null || true
    rm -rf "$dir" 2>/dev/null || true
}
trap finish EXIT
fail() { echo "$1" >&2; cat "$dir/log" >&2; exit 1; }
ask() { curl -sS --noproxy '*' --max-time 20 "$@"; }
SECONDS=0
until ask --max-time 5 "http://127.0.0.1:$port/echo" > /dev/null 2>&1; do
    kill -0 "$server" 2>/dev/null || fail "the server has stopped"
    ((SECONDS < 90)) || fail "the server does not answer"
    sleep 0.5
done
[[ $(ask "http://127.0.0.1:$port/echo") == "$version" ]] || fail "/echo is wrong"
[[ $(ask --compressed "http://127.0.0.1:$port/") == *"<title>TorrServer-RS"* ]] || fail "the web interface is missing or old"
[[ $(ask --insecure "https://127.0.0.1:$((port + 1))/echo") == "$version" ]] || fail "HTTPS does not work"
[[ $(ask -d '{"action":"list"}' "http://127.0.0.1:$port/torrents") == "[]" ]] || fail "/torrents is wrong"
echo "$(basename "$file") works"

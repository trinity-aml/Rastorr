#!/usr/bin/env bash
# Builds the server for FreeBSD 13 and newer on Linux: build/freebsd.sh [amd64] [arm64]
#
# Needs clang and the Rust target (rustup target add x86_64-unknown-freebsd). The linker comes with
# Rust, the libraries of FreeBSD are downloaded once. The result is dist/TorrServer-RS-freebsd-*.
#
# TS_VERSION   the version to show, MatriX.153 by default
# FEATURES     more cargo features, for example "gst"
set -euo pipefail
cd "$(dirname "$0")/.."

RELEASE=13.5
SITE=https://archive.freebsd.org/old-releases
declare -A RUST=([amd64]=x86_64 [arm64]=aarch64)
declare -A SHA256=(
    [amd64]=5307c7699365834c9dd66216b774197af34c62b68fa9f526651c7081d8e1c5a5
    [arm64]=5accbba73bcaedd43b2628ad8c2997b6bee02503854098e08c83890559bd2bdf
)

# Downloads the libraries and headers of FreeBSD, unless they are there already.
get_sysroot() {
    local arch=$1 dir=$2
    [[ -e $dir/usr/lib/libc.so ]] && return
    echo "Downloading FreeBSD $RELEASE for $arch"
    rm -rf "$dir" "$dir.new"
    mkdir -p "$dir.new"
    # goes on with a download that was interrupted
    check() { echo "${SHA256[$arch]}  $dir.txz" | sha256sum --status -c - 2>/dev/null; }
    check || curl -fL --retry 3 -C - -o "$dir.txz" "$SITE/$arch/$RELEASE-RELEASE/base.txz"
    check || { echo "wrong checksum, delete $dir.txz and try again" >&2; exit 1; }
    tar -xJf "$dir.txz" -C "$dir.new" --exclude='./usr/lib/debug' ./lib ./usr/lib ./usr/include
    rm "$dir.txz"
    mv "$dir.new" "$dir"
}

build() {
    local arch=$1
    [[ -n ${RUST[$arch]:-} ]] || { echo "unknown architecture $arch, known: ${!RUST[*]}" >&2; exit 1; }
    local target=${RUST[$arch]}-unknown-freebsd sysroot=$PWD/target/sysroot/freebsd-$RELEASE-$arch
    get_sysroot "$arch" "$sysroot"
    local host rust_lld name=${target//-/_}
    host=$(rustc -vV | sed -n 's/^host: //p')
    rust_lld=$(rustc --print sysroot)/lib/rustlib/$host/bin/gcc-ld/ld.lld
    local flags="--target=${RUST[$arch]}-unknown-freebsd${RELEASE%.*} --sysroot=$sysroot"
    env "CC_$name=clang" "CFLAGS_$name=$flags" \
        "CARGO_TARGET_${name^^}_LINKER=clang" \
        "CARGO_TARGET_${name^^}_RUSTFLAGS=$(printf -- '-Clink-arg=%s ' $flags "--ld-path=$rust_lld")-Cstrip=symbols" \
        cargo build --release --target "$target" --features "${FEATURES:-}"
    mkdir -p dist
    cp "target/$target/release/torrserver" "dist/TorrServer-RS-freebsd-$arch"
    ls -l "dist/TorrServer-RS-freebsd-$arch"
}

[[ $# -gt 0 ]] || set -- amd64 arm64
for arch; do
    build "$arch"
done

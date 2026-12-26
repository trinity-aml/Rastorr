#!/usr/bin/env bash
# Builds the server for FreeBSD on Linux: build/freebsd.sh [amd64] [arm64] [arm7]
# It runs on FreeBSD 13 and newer, on arm7 on FreeBSD 14 and newer.
#
# Needs clang, for arm7 also the source of the standard library (rustup component add rust-src). The
# linker comes with Rust, the libraries of FreeBSD are downloaded once. The result is dist/TorrServer-RS-freebsd-*.
#
# TS_VERSION   the version to show, MatriX.153 by default
# FEATURES     more cargo features, for example "gst"
set -euo pipefail
cd "$(dirname "$0")/.."

RELEASE=13.5
SITE=https://archive.freebsd.org/old-releases
declare -A RUST=([amd64]=x86_64 [arm64]=aarch64 [arm7]=armv7)
declare -A SHA256=(
    [amd64]=5307c7699365834c9dd66216b774197af34c62b68fa9f526651c7081d8e1c5a5
    [arm64]=5accbba73bcaedd43b2628ad8c2997b6bee02503854098e08c83890559bd2bdf
)

# There is no base.txz for arm7, only packages
ARM7_RELEASE=14.3
ARM7_SITE=https://pkg.freebsd.org/FreeBSD:14:armv7/base_release_3/Hashed
ARM7_VERSION=14.3p16
ARM7_PACKAGES='c2d9b4752a8f58babcbf3a4ffa518949db7a7f231f91612deb70286b7ec5d9f9 clibs
7a36c490022cc28cf7a6e1e3cfb05c6535962bbd1ec4eacd1e627edc053ae5b2 clibs-dev
539ee0c62273d10b963f31d05b36e1b84b47b6c23384964ac89bb0f0b0927eda runtime
e7c2338dbc6889c8bdb5eec2d5caf989a8c3bdcc19ef4cfd066f07b89b93fb88 runtime-dev
f2764929c1a0e1c20c11c0c9eb394d6323e7329954369ea958f13773b4336eb5 utilities
50e1874e31372cd40784b34af7b9cdf3f1f058a35823bc9218b9361a8e1088e1 utilities-dev
ac7eddeb83e2bf5c9d12581d14ba04b3d8c5c3340c7323d84f316d3663763b0a libexecinfo
7c43de22f65c938f5586d1fcf733cd21ac0795d5b632e8ba3aa0b29bc0d4c68b libexecinfo-dev
330fbfecee2ee6d64c1edef4bbdf66851ea0f8d10106efe65b8ffc6a6d4f438b libcompiler_rt-dev'

get_packages() {
    local dir=$1 sum name
    [[ -e $dir/usr/lib/libc.so ]] && return
    echo "Downloading FreeBSD $ARM7_RELEASE for arm7"
    rm -rf "$dir" "$dir.new"
    mkdir -p "$dir.new"
    while read -r sum name; do
        curl -sSfL --retry 3 -o "$dir.pkg" "$ARM7_SITE/FreeBSD-$name-$ARM7_VERSION~${sum:0:10}.pkg"
        echo "$sum  $dir.pkg" | sha256sum --quiet -c -
        tar --zstd -xf "$dir.pkg" -C "$dir.new" --exclude='+*' --exclude='/usr/share/*' 2> >(grep -v 'Removing leading' >&2)
    done <<< "$ARM7_PACKAGES"
    rm "$dir.pkg"
    mv "$dir.new" "$dir"
}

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
    local target=${RUST[$arch]}-unknown-freebsd release=$RELEASE abi='' options=()
    if [[ $arch == arm7 ]]; then
        # Rust has no ready standard library for it. RUSTC_BOOTSTRAP lets a stable compiler build it
        release=$ARM7_RELEASE abi=-gnueabihf options=(-Zbuild-std=std,panic_abort)
        export RUSTC_BOOTSTRAP=1
    else
        rustup target add "$target"
    fi
    local sysroot=$PWD/target/sysroot/freebsd-$release-$arch
    if [[ $arch == arm7 ]]; then get_packages "$sysroot"; else get_sysroot "$arch" "$sysroot"; fi
    local host rust_lld name=${target//-/_}
    host=$(rustc -vV | sed -n 's/^host: //p')
    rust_lld=$(rustc --print sysroot)/lib/rustlib/$host/bin/gcc-ld/ld.lld
    local flags="--target=$target${release%.*}$abi --sysroot=$sysroot"
    env "CC_$name=clang" "CFLAGS_$name=$flags" \
        "CARGO_TARGET_${name^^}_LINKER=clang" \
        "CARGO_TARGET_${name^^}_RUSTFLAGS=$(printf -- '-Clink-arg=%s ' $flags "--ld-path=$rust_lld")-Cstrip=symbols" \
        cargo build --release --locked --target "$target" --features "${FEATURES:-}" "${options[@]}"
    mkdir -p dist
    cp "target/$target/release/torrserver" "dist/TorrServer-RS-freebsd-$arch"
    ls -l "dist/TorrServer-RS-freebsd-$arch"
}

[[ $# -gt 0 ]] || set -- amd64 arm64
for arch; do
    build "$arch"
done

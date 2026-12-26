#!/usr/bin/env bash
# Builds the server for FreeBSD 13 and newer on Linux: build/freebsd.sh [amd64] [arm64] [arm7]
#
# Needs clang and zstd, for arm7 also the source of the standard library (rustup component add
# rust-src). The linker comes with Rust, the libraries of FreeBSD are downloaded once. The result is
# dist/TorrServer-RS-freebsd-*.
#
# TS_VERSION   the version to show, that of build.rs by default
# FEATURES     more cargo features, for example "gst"
set -euo pipefail
cd "$(dirname "$0")/.."

# The libraries are newer than the oldest system the programs are for. This is fine as long as they
# use nothing that came later, see `check`
RELEASE=14.3
PACKAGE_VERSION=14.3p16
SITE=https://pkg.freebsd.org/FreeBSD:14
# What a program may use of the functions with the version FBSD_1.7 or newer. FreeBSD 13.5 has them
KNOWN='__libc_start1|posix_spawn_file_actions_addchdir_np'
declare -A RUST=([amd64]=x86_64 [arm64]=aarch64 [arm7]=armv7)
declare -A PACKAGES=(
    [amd64]='834d12c36a0a583e64f77c75a46b62701643f3a5ec11d42137fb7b4bd0222b6b clibs
417aa7120df18e0c1c0660f27c921ec89afd4c72cbea4090b7468363b2e6fbbc clibs-dev
6419bc3bd561fa14aade3539febd03300a11c58d82745cb1abdb4821e83ccb7f runtime
2baca5d181a383dcd79898015eab5001cd640dac99e802139013640f7c283aba runtime-dev
c42cc0d4187cbcae41d903a493db7407bbe1367d793ca5bf92dcaa394e776162 utilities
b35fef17d95f0dd77f66470312eb70945735cee8e7921478eaddaf7f899a464b utilities-dev
5024b6610f1bfeb9772cae33d000a7d22d3e2d5a6d4d76c597fb49a7511d4c28 libexecinfo
f3d0acc9283a01e964f7327d837ac2f487e8c6bc7249bb441ac9f7931e0a4804 libexecinfo-dev
88bf5cb79d030c04a5884a3f51abf00045881edc5897a2cde986c21e4f5d38cc libcompiler_rt-dev'
    [arm64]='7122e163fef921b2d4ed07e48b8051ee7006a6ea37bc2022731085138458a2ce clibs
011e423d5e1bb7d3b55c919feecec3821445077fbbe1efe1bd097bdf02656913 clibs-dev
0d3f0f095d1f4f9f2fd3b1e0fff6adbc30c0378ee08af73b112f90ac7ea72390 runtime
8afa3cea934892fd6cfcc9dbf5099dd75203fff504703ed60bd6c7361319d47c runtime-dev
31c1151294786e56b9d687948a3a2a498370ec6f0f68ffaec633e3c3117dc2f7 utilities
65c72f30b221f868b196bf21dc248bf605e7c576799ecefb6b2fcee651b8f4dd utilities-dev
04fa4fe0c7c9675ef43768260ab0e7eb3a854211f18b7b4a3a69e8a7fd41f674 libexecinfo
5233d50ff18da417ece206605b5303a2abde45bdd8864f31eb553d8b8a50b4d0 libexecinfo-dev
a113ec2fd4504ea977cd3b4e2cb6f3694518368f3ce5b01a95efa491fba1b6fa libcompiler_rt-dev'
    [arm7]='c2d9b4752a8f58babcbf3a4ffa518949db7a7f231f91612deb70286b7ec5d9f9 clibs
7a36c490022cc28cf7a6e1e3cfb05c6535962bbd1ec4eacd1e627edc053ae5b2 clibs-dev
539ee0c62273d10b963f31d05b36e1b84b47b6c23384964ac89bb0f0b0927eda runtime
e7c2338dbc6889c8bdb5eec2d5caf989a8c3bdcc19ef4cfd066f07b89b93fb88 runtime-dev
f2764929c1a0e1c20c11c0c9eb394d6323e7329954369ea958f13773b4336eb5 utilities
50e1874e31372cd40784b34af7b9cdf3f1f058a35823bc9218b9361a8e1088e1 utilities-dev
ac7eddeb83e2bf5c9d12581d14ba04b3d8c5c3340c7323d84f316d3663763b0a libexecinfo
7c43de22f65c938f5586d1fcf733cd21ac0795d5b632e8ba3aa0b29bc0d4c68b libexecinfo-dev
330fbfecee2ee6d64c1edef4bbdf66851ea0f8d10106efe65b8ffc6a6d4f438b libcompiler_rt-dev'
)

# Downloads the libraries and headers of FreeBSD, unless they are there already.
get_sysroot() {
    local arch=$1 dir=$2 sum name
    [[ ! -e $dir/usr/lib/libc.so ]] || return 0
    echo "Downloading FreeBSD $RELEASE for $arch"
    rm -rf "$dir" "$dir.new"
    mkdir -p "$dir.new"
    while read -r sum name; do
        curl -sSfL --retry 5 --retry-all-errors --speed-limit 20000 --speed-time 30 -o "$dir.pkg" \
            "$SITE:${RUST[$arch]/x86_64/amd64}/base_release_3/Hashed/FreeBSD-$name-$PACKAGE_VERSION~${sum:0:10}.pkg"
        echo "$sum  $dir.pkg" | sha256sum --quiet -c -
        tar --zstd -xf "$dir.pkg" -C "$dir.new" --exclude='+*' --exclude='/usr/share/*' 2> >(grep -v 'Removing leading' >&2)
    done <<< "${PACKAGES[$arch]}"
    rm "$dir.pkg"
    mv "$dir.new" "$dir"
}

# Fails if a program needs functions that FreeBSD 13 may not have.
check() {
    local newer
    newer=$(readelf --dyn-syms -W "$1" | grep -oE '[^ ]+@FBSD_(1\.[7-9]|1\.[1-9][0-9]|[2-9]\.)[0-9]*' | grep -vE "^($KNOWN)@FBSD_1\.7$" || true)
    [[ -z $newer ]] || { echo "$1 needs functions that FreeBSD 13 may not have:" $newer >&2; return 1; }
}

build() {
    local arch=$1
    [[ -n ${RUST[$arch]:-} ]] || { echo "unknown architecture $arch, known: ${!RUST[*]}" >&2; exit 1; }
    local target=${RUST[$arch]}-unknown-freebsd abi='' options=()
    if [[ $arch == arm7 ]]; then
        # Rust has no ready standard library for it. RUSTC_BOOTSTRAP lets a stable compiler build it
        abi=-gnueabihf options=(-Zbuild-std=std,panic_abort)
        export RUSTC_BOOTSTRAP=1
    else
        rustup target add "$target"
    fi
    local sysroot=$PWD/target/sysroot/freebsd-$RELEASE-$arch
    get_sysroot "$arch" "$sysroot"
    local host rust_lld name=${target//-/_}
    host=$(rustc -vV | sed -n 's/^host: //p')
    rust_lld=$(rustc --print sysroot)/lib/rustlib/$host/bin/gcc-ld/ld.lld
    local flags="--target=$target$RELEASE$abi --sysroot=$sysroot"
    env "CC_$name=clang" "CFLAGS_$name=$flags" \
        "CARGO_TARGET_${name^^}_LINKER=clang" \
        "CARGO_TARGET_${name^^}_RUSTFLAGS=$(printf -- '-Clink-arg=%s ' $flags "--ld-path=$rust_lld")-Cstrip=symbols" \
        cargo build --release --locked --target "$target" --features "${FEATURES:-}" "${options[@]}"
    check "target/$target/release/torrserver"
    mkdir -p dist
    cp "target/$target/release/torrserver" "dist/TorrServer-RS-freebsd-$arch"
    ls -l "dist/TorrServer-RS-freebsd-$arch"
}

[[ $# -gt 0 ]] || set -- amd64 arm64 arm7
for arch; do
    build "$arch"
done

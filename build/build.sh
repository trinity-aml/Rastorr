#!/usr/bin/env bash
# Builds the server for other systems: build/build.sh <platform>...
#
#   build/build.sh linux-arm64 windows-amd64     these platforms
#   build/build.sh linux                         all of Linux
#   build/build.sh --list all                    only shows the names
#
# The result is dist/TorrServer-RS-<platform>. Build the web interface first (see README.md).
#
# Linux needs zig and cargo-zigbuild (pip install ziglang cargo-zigbuild), Android the NDK in
# ANDROID_NDK_HOME, FreeBSD clang. Programs for macOS and Windows are built on these systems, the
# library for iOS on macOS with Xcode.
#
# TS_VERSION   the version to show, that of build.rs by default
set -euo pipefail
cd "$(dirname "$0")/.."

# The platforms of TorrServer, and FreeBSD on arm64. A name with "gst" is a server that converts films
# with GStreamer: it loads the libraries while it runs, which a static program cannot.
# The bash of macOS is old, so there are no associative arrays here
TARGETS='linux-amd64 x86_64-unknown-linux-musl
linux-arm64 aarch64-unknown-linux-musl
linux-arm7 armv7-unknown-linux-musleabihf
linux-arm5 armv5te-unknown-linux-musleabi
linux-386 i686-unknown-linux-musl
linux-mips mips-unknown-linux-musl
linux-mipsle mipsel-unknown-linux-musl
linux-mips64 mips64-unknown-linux-muslabi64
linux-mips64le mips64el-unknown-linux-muslabi64
linux-riscv64 riscv64gc-unknown-linux-musl
windows-amd64 x86_64-pc-windows-msvc
windows-386 i686-pc-windows-msvc
darwin-amd64 x86_64-apple-darwin
darwin-arm64 aarch64-apple-darwin
freebsd-amd64 x86_64-unknown-freebsd
freebsd-arm64 aarch64-unknown-freebsd
freebsd-arm7 armv7-unknown-freebsd
android-amd64 x86_64-linux-android
android-arm64 aarch64-linux-android
android-arm7 armv7-linux-androideabi
android-386 i686-linux-android
ios *-apple-ios
gst-linux-amd64 x86_64-unknown-linux-gnu
gst-linux-arm64 aarch64-unknown-linux-gnu
gst-windows-amd64 x86_64-pc-windows-msvc
gst-darwin-amd64 x86_64-apple-darwin
gst-darwin-arm64 aarch64-apple-darwin'
OLDEST_GLIBC=2.28
ANDROID_API=21

# The platforms a word stands for: one of them, a system, gst or all.
platforms() {
    local word=$1
    [[ $word != macos ]] || word=darwin
    [[ $word != all ]] || word='[a-z]+'
    cut -d' ' -f1 <<< "$TARGETS" | grep -E "^$word(-|\$)" || {
        echo "unknown platform $1, known: $(cut -d' ' -f1 <<< "$TARGETS" | xargs)" >&2
        return 1
    }
}

build() {
    local platform=$1 file=dist/TorrServer-RS-$1 build=build options=(--release --locked) target
    target=$(sed -n "s/^$platform //p" <<< "$TARGETS")
    [[ $platform != gst-* ]] || options+=(--features gst)
    case $target in
        *-ios) build/ios.sh; return ;;
        *-freebsd) FEATURES='' build/freebsd.sh "${platform#*-}"; return ;;
        *-linux-gnu | *-linux-musl*) build=zigbuild ;;
        *-android*)
            local tools name=${target//-/_}
            tools=$(echo "${ANDROID_NDK_HOME:?the folder of the Android NDK}"/toolchains/llvm/prebuilt/*/bin)
            local clang=$tools/${target/#armv7-/armv7a-}$ANDROID_API-clang
            export "CC_$name=$clang" "AR_$name=$tools/llvm-ar" "CARGO_TARGET_$(tr a-z A-Z <<< "$name")_LINKER=$clang" ;;
        # without the runtime of Visual C++, which not every computer has
        *-msvc) export RUSTFLAGS=-Ctarget-feature=+crt-static ;;
    esac
    case $target in
        mips*)
            # Rust has no ready standard library for these. RUSTC_BOOTSTRAP lets a stable compiler build it
            export RUSTC_BOOTSTRAP=1
            options+=(-Zbuild-std=std,panic_abort)
            # Position-independent programs crash as soon as they start a thread. In others the compiler
            # reaches the data of threads the wrong way on mips64, unless it is told how
            export RUSTFLAGS='-Crelocation-model=static -Ztls-model=local-exec' ;;
        *) rustup target add "$target" ;;
    esac
    local built=target/$target/release/torrserver
    [[ $target != *-linux-gnu ]] || target+=.$OLDEST_GLIBC
    cargo $build --target "$target" "${options[@]}"
    if [[ $target == *-windows-* ]]; then built+=.exe file+=.exe; fi
    mkdir -p dist
    cp "$built" "$file"
    ls -l "$file"
}

[[ $# -gt 0 ]] || { sed -n '2,/^set /{/^#/s/^# \{0,1\}//p}' "$0"; exit 1; }
only_list=
if [[ $1 == --list ]]; then only_list=1; shift; fi
names=
for word; do
    found=$(platforms "$word")
    names+="$found "
done
for name in $names; do
    if [[ $only_list ]]; then
        echo "$name"
    else
        # settings for one platform must not reach the next
        (build "$name")
    fi
done

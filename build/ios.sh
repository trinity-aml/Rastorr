#!/usr/bin/env bash
# Builds the server as a library for apps on iOS, on macOS with Xcode: build/ios.sh
#
# The result is dist/TorrServer-RS-ios-TorrServerKit.xcframework.zip, for devices and for simulators.
# An app uses it like the library of TorrServer, see README.md. build/ios/test.sh tries it.
#
# TS_VERSION                   the version to show, that of build.rs by default
# IPHONEOS_DEPLOYMENT_TARGET   the oldest iOS, 18.0 by default like in TorrServer
set -euo pipefail
cd "$(dirname "$0")/.."
export IPHONEOS_DEPLOYMENT_TARGET=${IPHONEOS_DEPLOYMENT_TARGET:-18.0}
[[ $(uname) == Darwin ]] && xcodebuild -version > /dev/null || { echo "This needs macOS with Xcode" >&2; exit 1; }
name=TorrServerKit
work=target/$name
rm -rf "$work"
mkdir -p "$work" dist

# Builds the library for one processor.
library() {
    local rust=$1 sdk=$2 apple=$3
    rustup target add "$rust"
    cargo rustc --release --locked --target "$rust" --lib --crate-type staticlib
    xcrun --sdk "$sdk" clang -target "$apple" -c -Os -fobjc-arc -fmodules -Wall -Werror -o "$work/$rust.o" build/ios/$name.m
    xcrun libtool -static -o "$work/$rust.a" "$work/$rust.o" "target/$rust/release/libtorrserver.a"
    # it warns about every part that has nothing to remove
    xcrun strip -S -x "$work/$rust.a" 2> >(grep -v 'already stripped' >&2)
}

framework() {
    local system=$1 dir=$work/$1/$name.framework
    shift
    mkdir -p "$dir/Headers" "$dir/Modules"
    cp build/ios/*.h "$dir/Headers"
    cp build/ios/module.modulemap "$dir/Modules"
    xcrun lipo -create "$@" -output "$dir/$name"
    cat > "$dir/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key><string>en</string>
    <key>CFBundleExecutable</key><string>$name</string>
    <key>CFBundleIdentifier</key><string>io.github.trinity-aml.$name</string>
    <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
    <key>CFBundleName</key><string>$name</string>
    <key>CFBundlePackageType</key><string>FMWK</string>
    <key>CFBundleShortVersionString</key><string>153.0</string>
    <key>CFBundleSupportedPlatforms</key><array><string>$system</string></array>
    <key>CFBundleVersion</key><string>153</string>
    <key>MinimumOSVersion</key><string>$IPHONEOS_DEPLOYMENT_TARGET</string>
</dict>
</plist>
PLIST
    plutil -lint "$dir/Info.plist"
}

library aarch64-apple-ios iphoneos "arm64-apple-ios$IPHONEOS_DEPLOYMENT_TARGET"
library aarch64-apple-ios-sim iphonesimulator "arm64-apple-ios$IPHONEOS_DEPLOYMENT_TARGET-simulator"
library x86_64-apple-ios iphonesimulator "x86_64-apple-ios$IPHONEOS_DEPLOYMENT_TARGET-simulator"
framework iPhoneOS "$work/aarch64-apple-ios.a"
framework iPhoneSimulator "$work/aarch64-apple-ios-sim.a" "$work/x86_64-apple-ios.a"
xcodebuild -create-xcframework -framework "$work/iPhoneOS/$name.framework" \
    -framework "$work/iPhoneSimulator/$name.framework" -output "$work/$name.xcframework"

zip=dist/TorrServer-RS-ios-$name.xcframework.zip
rm -f "$zip"
(cd "$work" && zip -qr -9 "$OLDPWD/$zip" $name.xcframework)
ls -l "$zip"

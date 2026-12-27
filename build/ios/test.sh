#!/usr/bin/env bash
# Links a program with the library of build/ios.sh for every processor, and runs it in a simulator.
set -euo pipefail
cd "$(dirname "$0")/../.."
kit=target/TorrServerKit
oldest=${IPHONEOS_DEPLOYMENT_TARGET:-18.0}
link() {
    local sdk=$1 target=$2 slice
    slice=$(echo "$kit/TorrServerKit.xcframework/$3")
    xcrun --sdk "$sdk" swiftc -target "$target" -F "$slice" -framework TorrServerKit -o "$kit/test-$sdk-${target%%-*}" build/ios/test.swift
    echo "$target can be linked"
}
link iphoneos "arm64-apple-ios$oldest" ios-arm64
link iphonesimulator "x86_64-apple-ios$oldest-simulator" ios-arm64_x86_64-simulator
link iphonesimulator "arm64-apple-ios$oldest-simulator" ios-arm64_x86_64-simulator

phone=$(xcrun simctl list devices available | grep -m1 -E '^ *iPhone' | grep -oE '[0-9A-F]{8}(-[0-9A-F]{4}){3}-[0-9A-F]{12}')
xcrun simctl bootstatus "$phone" -b | tail -1
dir=$(mktemp -d)
trap 'xcrun simctl shutdown "$phone" || true; rm -rf "$dir"' EXIT
code=0
xcrun simctl spawn "$phone" "$PWD/$kit/test-iphonesimulator-$(uname -m)" $((20000 + RANDOM % 20000)) "$dir/data" || code=$?
cat "$dir/data/torrserver.log"
# it depends on another server, so this is only a hint
grep -q 'trackerslist loaded from https:' "$dir/data/torrserver.log" || echo "No list of trackers was loaded over HTTPS"
exit $code

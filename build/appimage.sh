#!/usr/bin/env bash
# Packs a finished program for Linux as an AppImage: build/appimage.sh amd64|arm64|arm7
# Runs on x86_64. The result is dist/TorrServer-RS-linux-<arch>.AppImage.
set -euo pipefail
cd "$(dirname "$0")/.."

TOOL=1.9.1 RUNTIME=20251108
SITE=https://github.com/AppImage
case ${1:-} in
    amd64) name=x86_64 sum=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d ;;
    arm64) name=aarch64 sum=00cbdfcf917cc6c0ff6d3347d59e0ca1f7f45a6df1a428a0d6d8a78664d87444 ;;
    arm7) name=armhf sum=e9060d37577b8a29914ec12d8740add24e19ff29012fb1fa0f60daf62db0688d ;;
    *) echo "amd64, arm64 or arm7?" >&2; exit 1 ;;
esac
program=dist/TorrServer-RS-linux-$1
dir=target/appimage/$1
rm -rf "$dir"
mkdir -p "$dir/app/usr/bin"

get() {
    curl -sSfL --retry 3 -o "$dir/$1" "$2"
    echo "$3  $dir/$1" | sha256sum --quiet -c -
}
get tool "$SITE/appimagetool/releases/download/$TOOL/appimagetool-x86_64.AppImage" ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0
get runtime "$SITE/type2-runtime/releases/download/$RUNTIME/runtime-$name" "$sum"
chmod +x "$dir/tool"

install -m 755 "$program" "$dir/app/usr/bin/torrserver"
cp web/public/icon.png "$dir/app/torrserver.png"
ln -s usr/bin/torrserver "$dir/app/AppRun"
cat > "$dir/app/torrserver.desktop" <<'DESKTOP'
[Desktop Entry]
Name=TorrServer-RS
Comment=Torrent streaming server
Exec=torrserver
Icon=torrserver
Type=Application
Categories=Network;FileTransfer;
Terminal=true
DESKTOP
# the tool is an AppImage itself; this way it needs no FUSE
ARCH=$name APPIMAGE_EXTRACT_AND_RUN=1 "$dir/tool" --no-appstream --runtime-file "$dir/runtime" "$dir/app" "$program.AppImage"
rm -rf "$dir"
ls -l "$program.AppImage"

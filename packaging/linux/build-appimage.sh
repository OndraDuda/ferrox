#!/bin/sh
# Sestaví dist/Ferrox-x86_64.AppImage   (spouštěj z kořene projektu)
#
# Potřeba: cargo, libwebkit2gtk-4.1-dev, squashfs-tools (mksquashfs), curl
# AppImage = AppImage runtime (malý spouštěč) + squashfs obraz složky AppDir.
set -e

cargo build --release --locked

APPDIR=target/Ferrox.AppDir
rm -rf "$APPDIR"
mkdir -p "$APPDIR/usr/bin" "$APPDIR/usr/share/icons/hicolor/256x256/apps" "$APPDIR/usr/share/applications"
cp target/release/ferrox "$APPDIR/usr/bin/"
cp packaging/linux/AppRun "$APPDIR/AppRun"
chmod +x "$APPDIR/AppRun" "$APPDIR/usr/bin/ferrox"
cp packaging/linux/ferrox.desktop "$APPDIR/"
cp packaging/linux/ferrox.desktop "$APPDIR/usr/share/applications/"
cp assets/icon.png "$APPDIR/ferrox.png"
cp assets/icon.png "$APPDIR/usr/share/icons/hicolor/256x256/apps/ferrox.png"
ln -sf ferrox.png "$APPDIR/.DirIcon"

# oficiální AppImage runtime (type2)
RUNTIME=target/appimage-runtime-x86_64
if [ ! -f "$RUNTIME" ]; then
  curl -fsSL -o "$RUNTIME" https://github.com/AppImage/type2-runtime/releases/download/continuous/runtime-x86_64
fi

mkdir -p dist
mksquashfs "$APPDIR" target/Ferrox.squashfs -root-owned -noappend -comp zstd -quiet
cat "$RUNTIME" target/Ferrox.squashfs > dist/Ferrox-x86_64.AppImage
chmod +x dist/Ferrox-x86_64.AppImage
rm target/Ferrox.squashfs
echo "Hotovo: dist/Ferrox-x86_64.AppImage"

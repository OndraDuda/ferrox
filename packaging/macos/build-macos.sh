#!/bin/sh
# Sestaví dist/Ferrox-macOS.dmg (univerzální: Apple Silicon i Intel)
# Spouštěj na Macu z kořene projektu:  sh packaging/macos/build-macos.sh
#   potřeba: Xcode Command Line Tools (xcode-select --install), rustup
set -e
VERSION=$(grep -m1 '^version' Cargo.toml | cut -d '"' -f2)

rustup target add aarch64-apple-darwin x86_64-apple-darwin
cargo build --release --locked --target aarch64-apple-darwin
cargo build --release --locked --target x86_64-apple-darwin

APP=target/Ferrox.app
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
lipo -create -output "$APP/Contents/MacOS/ferrox" \
  target/aarch64-apple-darwin/release/ferrox \
  target/x86_64-apple-darwin/release/ferrox
sed "s/__VERSION__/$VERSION/g" packaging/macos/Info.plist > "$APP/Contents/Info.plist"
cp assets/icon.icns "$APP/Contents/Resources/icon.icns"

# ad-hoc podpis (bez Apple Developer účtu) – nutné pro Apple Silicon
codesign --force --deep --sign - "$APP"

# DMG s odkazem na Aplikace (přetáhni a hotovo)
mkdir -p dist target/dmg
rm -rf target/dmg/*
cp -R "$APP" target/dmg/
ln -s /Applications target/dmg/Aplikace
rm -f dist/Ferrox-macOS.dmg
hdiutil create -volname "Ferrox" -srcfolder target/dmg -ov -format UDZO dist/Ferrox-macOS.dmg
echo "Hotovo: dist/Ferrox-macOS.dmg"

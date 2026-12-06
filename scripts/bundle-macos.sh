#!/bin/sh
# Build "OpenDeck OS.app" (release) with its icon: scripts/bundle-macos.sh  ->  target/release/OpenDeck OS.app
set -e
cd "$(dirname "$0")/.."
cargo build --release -p opendeckos
APP="target/release/OpenDeck OS.app"
rm -rf "$APP" && mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/opendeckos "$APP/Contents/MacOS/OpenDeckOS"
SET=$(mktemp -d)/icon.iconset && mkdir -p "$SET"
sips -s format png app/assets/icon.svg --out "$SET/icon_512x512@2x.png" >/dev/null
for s in 16 32 128 256 512; do
  sips -z $s $s "$SET/icon_512x512@2x.png" --out "$SET/icon_${s}x${s}.png" >/dev/null
  sips -z $((s * 2)) $((s * 2)) "$SET/icon_512x512@2x.png" --out "$SET/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$SET" -o "$APP/Contents/Resources/OpenDeckOS.icns"
VER=$(sed -n 's/^version = "\(.*\)"/\1/p' app/Cargo.toml | head -1)
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>OpenDeck OS</string>
  <key>CFBundleDisplayName</key><string>OpenDeck OS</string>
  <key>CFBundleIdentifier</key><string>io.opendeckos.app</string>
  <key>CFBundleExecutable</key><string>OpenDeckOS</string>
  <key>CFBundleIconFile</key><string>OpenDeckOS</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VER</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSHighResolutionCapable</key><true/>
</dict></plist>
PLIST
codesign --force -s - "$APP" 2>/dev/null || true
echo "$APP"

#!/bin/sh
# Build "OpenDeck OS.app" (release) with its icon:  scripts/bundle-macos.sh  ->  target/release/OpenDeck OS.app
#   UNIVERSAL=1  build arm64 + x86_64 and merge them (needs both rustup targets)
#   DMG=1        also make target/release/OpenDeckOS-macos.dmg
#   SIGN_IDENTITY="Developer ID Application: …"  sign with hardened runtime instead of ad hoc
#   NOTARY_KEY / NOTARY_KEY_ID / NOTARY_ISSUER  App Store Connect API key (.p8 path): notarize and staple the DMG
set -e
cd "$(dirname "$0")/.."
BIN=target/release/opendeckos
if [ -n "$UNIVERSAL" ]; then
  for t in aarch64-apple-darwin x86_64-apple-darwin; do cargo build --release -p opendeckos --target $t; done
  mkdir -p target/release
  lipo -create target/aarch64-apple-darwin/release/opendeckos target/x86_64-apple-darwin/release/opendeckos -output $BIN
else
  cargo build --release -p opendeckos
fi
APP="target/release/OpenDeck OS.app"
rm -rf "$APP" && mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp $BIN "$APP/Contents/MacOS/OpenDeckOS"
SET=$(mktemp -d)/icon.iconset && mkdir -p "$SET"
for s in 16 32 128 256 512; do
  cp "ios/Assets.xcassets/AppIcon.appiconset/mac-$s@1x.png" "$SET/icon_${s}x${s}.png"
  cp "ios/Assets.xcassets/AppIcon.appiconset/mac-$s@2x.png" "$SET/icon_${s}x${s}@2x.png"
done
iconutil -c icns "$SET" -o "$APP/Contents/Resources/OpenDeckOS.icns"
VER=${VERSION:-$(sed -n 's/^version = "\(.*\)"/\1/p' app/Cargo.toml | head -1)}
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>OpenDeck OS</string>
  <key>CFBundleDisplayName</key><string>OpenDeck OS</string>
  <key>CFBundleIdentifier</key><string>kr.opendeckos.app</string>
  <key>CFBundleExecutable</key><string>OpenDeckOS</string>
  <key>CFBundleIconFile</key><string>OpenDeckOS</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VER</string>
  <key>CFBundleVersion</key><string>$VER</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSAppleEventsUsageDescription</key><string>Shows the track playing in Spotify or Music on your deck.</string>
</dict></plist>
PLIST
if [ -n "$SIGN_IDENTITY" ]; then
  # The hardened runtime blocks asking Spotify and Music for the playing track without this.
  ENT=$(mktemp)
  cat > "$ENT" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>com.apple.security.automation.apple-events</key><true/></dict></plist>
PLIST
  codesign --force --options runtime --timestamp --entitlements "$ENT" -s "$SIGN_IDENTITY" "$APP"
else
  codesign --force -s - "$APP" 2>/dev/null || true
fi
echo "$APP"
if [ -n "$DMG" ]; then
  STAGE=$(mktemp -d)
  cp -R "$APP" "$STAGE/"
  ln -s /Applications "$STAGE/Applications"
  rm -f target/release/OpenDeckOS-macos.dmg
  hdiutil create -volname "OpenDeck OS" -srcfolder "$STAGE" -ov -format UDZO target/release/OpenDeckOS-macos.dmg >/dev/null
  DMGF=target/release/OpenDeckOS-macos.dmg
  [ -z "$SIGN_IDENTITY" ] || codesign --force --timestamp -s "$SIGN_IDENTITY" $DMGF
  if [ -n "$SIGN_IDENTITY" ] && [ -n "$NOTARY_KEY" ]; then
    xcrun notarytool submit $DMGF --key "$NOTARY_KEY" --key-id "$NOTARY_KEY_ID" --issuer "$NOTARY_ISSUER" --wait
    xcrun stapler staple $DMGF
  fi
  echo $DMGF
fi

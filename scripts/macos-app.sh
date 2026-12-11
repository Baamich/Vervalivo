#!/bin/sh
# Build Vervalivo.app on macOS (11 Big Sur or newer, Apple Silicon or Intel).
#
# Needs the Xcode command line tools (xcode-select --install) and Rust (https://rustup.rs).
#
#   sh scripts/macos-app.sh              build target/Vervalivo.app for this Mac
#   sh scripts/macos-app.sh --install    the same and copy it to /Applications
#   sh scripts/macos-app.sh --universal  one app for Apple Silicon and Intel, and a .zip of it
#                                        (target/Vervalivo-<version>-macos.zip) for a release
#
# Then open it: open target/Vervalivo.app
# Default browser: System Settings > Desktop & Dock > Default web browser > Vervalivo.
# Data: ~/Library/Application Support/Vervalivo
set -e
cd "$(dirname "$0")/.."

VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
if [ "$1" = "--universal" ]; then
    rustup target add aarch64-apple-darwin x86_64-apple-darwin
    cargo build --release --bin vervalivo --target aarch64-apple-darwin
    cargo build --release --bin vervalivo --target x86_64-apple-darwin
    lipo -create -output target/vervalivo-universal \
        target/aarch64-apple-darwin/release/vervalivo target/x86_64-apple-darwin/release/vervalivo
    PROGRAM=target/vervalivo-universal
else
    cargo build --release --bin vervalivo
    PROGRAM=target/release/vervalivo
fi

APP=target/Vervalivo.app
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$PROGRAM" "$APP/Contents/MacOS/vervalivo"

# icon: every size Apple asks for, from the 256 px picture
SET=target/vervalivo.iconset
rm -rf "$SET" && mkdir -p "$SET"
for s in 16 32 128 256; do
    sips -z $s $s icons/vervalivo-256.png --out "$SET/icon_${s}x${s}.png" >/dev/null
    d=$((s * 2))
    if [ $d -le 256 ]; then
        sips -z $d $d icons/vervalivo-256.png --out "$SET/icon_${s}x${s}@2x.png" >/dev/null
    fi
done
iconutil -c icns "$SET" -o "$APP/Contents/Resources/vervalivo.icns"
rm -rf "$SET"

cat > "$APP/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Vervalivo</string>
  <key>CFBundleDisplayName</key><string>Vervalivo</string>
  <key>CFBundleIdentifier</key><string>io.github.baamich.vervalivo</string>
  <key>CFBundleExecutable</key><string>vervalivo</string>
  <key>CFBundleIconFile</key><string>vervalivo</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>LSApplicationCategoryType</key><string>public.app-category.productivity</string>
  <key>CFBundleURLTypes</key>
  <array>
    <dict>
      <key>CFBundleURLName</key><string>Web site URL</string>
      <key>CFBundleURLSchemes</key><array><string>http</string><string>https</string></array>
    </dict>
  </array>
  <key>CFBundleDocumentTypes</key>
  <array>
    <dict>
      <key>CFBundleTypeName</key><string>HTML document</string>
      <key>CFBundleTypeRole</key><string>Viewer</string>
      <key>LSItemContentTypes</key><array><string>public.html</string><string>public.xhtml</string></array>
    </dict>
  </array>
</dict>
</plist>
EOF

# a signature made on this Mac: enough to run what you built yourself
codesign --force --deep --sign - "$APP"

if [ "$1" = "--universal" ]; then
    ZIP="target/Vervalivo-$VERSION-macos.zip"
    rm -f "$ZIP"
    ditto -c -k --keepParent "$APP" "$ZIP"
    shasum -a 256 "$ZIP" | sed 's#target/##' > "$ZIP.sha256"
    echo "Built: $ZIP"
elif [ "$1" = "--install" ]; then
    rm -rf /Applications/Vervalivo.app
    cp -R "$APP" /Applications/
    echo "Installed: /Applications/Vervalivo.app"
else
    echo "Built: $APP  (open it: open $APP)"
fi

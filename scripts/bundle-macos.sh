#!/bin/sh
# Builds "Book Learning.app" from the release binary, signs it ad hoc and installs it
# in /Applications. Fonts and sounds are compiled into the binary, so the
# bundle is the binary, an Info.plist and the icon.
#
#   scripts/bundle-macos.sh            build, bundle, sign, install
#   NO_INSTALL=1 scripts/bundle-macos.sh   leave it in target/bundle
#   FEATURES=legacy-import scripts/bundle-macos.sh   build with cargo features
set -eu

cd "$(dirname "$0")/.."
NAME="Book Learning"
# The project lives at github.com/Angele91; BUNDLE_ID overrides it.
BUNDLE_ID="${BUNDLE_ID:-io.github.angele91.booklearning}"
APP="target/bundle/$NAME.app"
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)

cargo build --release -p bl-app ${FEATURES:+--features "$FEATURES"}

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/bl-app "$APP/Contents/MacOS/bl-app"
cp assets/macos/icon.icns "$APP/Contents/Resources/icon.icns"

# Launched from Finder the PATH is /usr/bin:/bin:/usr/sbin:/sbin, which has
# no `claude` (the model fallback); LSEnvironment adds where it lives.
cat > "$APP/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>$NAME</string>
  <key>CFBundleDisplayName</key><string>$NAME</string>
  <key>CFBundleIdentifier</key><string>$BUNDLE_ID</string>
  <key>CFBundleExecutable</key><string>bl-app</string>
  <key>CFBundleIconFile</key><string>icon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>LSApplicationCategoryType</key><string>public.app-category.education</string>
  <key>LSEnvironment</key>
  <dict>
    <key>PATH</key><string>$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin</string>
  </dict>
</dict>
</plist>
EOF

# Ad hoc: no certificate. The keys live in the Keychain behind the
# `security` tool, so they do not depend on this signature.
codesign --force --sign - --timestamp=none "$APP"
codesign --verify --strict "$APP"

if [ "${NO_INSTALL:-}" != 1 ]; then
  rm -rf "/Applications/$NAME.app"
  ditto "$APP" "/Applications/$NAME.app"
  # Installed: the staging copy would show up in Spotlight as a second app.
  rm -rf "$APP"
  echo "Installed /Applications/$NAME.app"
fi

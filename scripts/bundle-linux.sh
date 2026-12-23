#!/bin/sh
# Builds the release binary and wraps it in an AppImage, left in target/bundle.
# Fonts and sounds are compiled into the binary and ONNX Runtime is linked
# statically; linuxdeploy adds the shared libraries the binary links against.
#
# Untested on a real Linux machine so far.
set -eu

cd "$(dirname "$0")/.."
OUT="target/bundle"
APPDIR="$OUT/AppDir"
TOOL="$OUT/linuxdeploy-x86_64.AppImage"

cargo build --release -p bl-app

rm -rf "$APPDIR"
mkdir -p "$OUT"
# The "continuous" release is the only current one, so it is not pinned. It
# carries the AppImage output plugin.
curl -fsSL -o "$TOOL" \
  https://github.com/linuxdeploy/linuxdeploy/releases/download/continuous/linuxdeploy-x86_64.AppImage
chmod +x "$TOOL"

# APPIMAGE_EXTRACT_AND_RUN: run linuxdeploy without FUSE (CI runners).
# NO_STRIP: unconfirmed need; linuxdeploy's bundled `strip` is reported to
# fail on the libraries of recent distributions.
APPIMAGE_EXTRACT_AND_RUN=1 NO_STRIP=1 LDAI_OUTPUT="$OUT/Book-Learning-linux-x86_64.AppImage" \
  "$TOOL" --appdir "$APPDIR" \
  --executable target/release/bl-app \
  --desktop-file assets/linux/book-learning.desktop \
  --icon-file assets/linux/book-learning.png \
  --output appimage

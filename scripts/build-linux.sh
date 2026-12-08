#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DIST_DIR="$ROOT_DIR/dist/linux"

CORE_TARGET="${CARGO_TARGET_DIR:-$ROOT_DIR/core/target}"
APP_TARGET="${CARGO_TARGET_DIR:-$ROOT_DIR/linux-app/target}"

echo "==> [1/3] Building Rust core (betterindex, release)..."
(cd "$ROOT_DIR/core" && cargo build --release)

echo "==> [2/3] Building GTK4 + libadwaita desktop app (betterindex-app, release)..."
(cd "$ROOT_DIR/linux-app" && cargo build --release)

echo "==> [3/3] Staging dist/linux artifacts..."
rm -rf "$DIST_DIR"
mkdir -p "$DIST_DIR/bin" "$DIST_DIR/share/applications" "$DIST_DIR/share/icons/hicolor/scalable/apps"

cp "$CORE_TARGET/release/betterindex" "$DIST_DIR/bin/betterindex"
cp "$APP_TARGET/release/betterindex-app" "$DIST_DIR/bin/betterindex-app"
chmod +x "$DIST_DIR/bin/betterindex" "$DIST_DIR/bin/betterindex-app"

cp "$ROOT_DIR/linux-app/assets/com.betterindex.app.desktop" \
   "$DIST_DIR/share/applications/com.betterindex.app.desktop"
cp "$ROOT_DIR/linux-app/assets/com.betterindex.app.svg" \
   "$DIST_DIR/share/icons/hicolor/scalable/apps/com.betterindex.app.svg"

echo ""
echo "Done! Staged Ubuntu/Linux release at: $DIST_DIR"
echo "  Install locally: ./scripts/install-linux.sh"
echo "  Build .deb pkg:  ./scripts/package-deb.sh"

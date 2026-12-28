#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DIST_DIR="$ROOT_DIR/dist"
APP_BUNDLE="$DIST_DIR/BetterIndex.app"
CONTENTS_DIR="$APP_BUNDLE/Contents"
MACOS_DIR="$CONTENTS_DIR/MacOS"
RESOURCES_DIR="$CONTENTS_DIR/Resources"

echo "==> [1/4] Building Rust core (release)..."
(cd "$ROOT_DIR/core" && cargo build --release)

echo "==> [2/4] Building SwiftUI macOS app (release)..."
(cd "$ROOT_DIR/app" && swift build -c release)

echo "==> [3/4] Assembling BetterIndex.app bundle..."
rm -rf "$APP_BUNDLE"
mkdir -p "$MACOS_DIR" "$RESOURCES_DIR"

cp "$ROOT_DIR/app/.build/release/BetterIndexApp" "$MACOS_DIR/BetterIndexApp"
cp "$ROOT_DIR/core/target/release/betterindex" "$MACOS_DIR/betterindex"
chmod +x "$MACOS_DIR/BetterIndexApp" "$MACOS_DIR/betterindex"
cp "$ROOT_DIR/app/Resources/AppIcon.icns" "$RESOURCES_DIR/AppIcon.icns"

cat > "$CONTENTS_DIR/Info.plist" << 'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key>
    <string>ko</string>
    <key>CFBundleDisplayName</key>
    <string>BetterIndex</string>
    <key>CFBundleExecutable</key>
    <string>BetterIndexApp</string>
    <key>CFBundleIconFile</key>
    <string>AppIcon.icns</string>
    <key>CFBundleIdentifier</key>
    <string>com.betterindex.app</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleName</key>
    <string>BetterIndex</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>0.1.0</string>
    <key>CFBundleVersion</key>
    <string>1</string>
    <key>LSMinimumSystemVersion</key>
    <string>14.0</string>
    <key>LSUIElement</key>
    <true/>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>NSSupportsAutomaticTermination</key>
    <false/>
</dict>
</plist>
EOF

echo "==> [4/4] Ad-hoc code signing BetterIndex.app..."
if ! codesign --force --deep --sign - "$APP_BUNDLE"; then
    echo "error: ad-hoc code signing failed for $APP_BUNDLE" >&2
    exit 1
fi

echo ""
echo "Done! Built: $APP_BUNDLE"
echo "  Run app:    open \"$APP_BUNDLE\""
echo "  CLI / MCP:  \"$MACOS_DIR/betterindex\" mcp-config"

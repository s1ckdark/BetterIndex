#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DIST_DIR="$ROOT_DIR/dist/linux"
VERSION="0.1.0"
ARCH="$(dpkg --print-architecture)"
PKG_NAME="betterindex_${VERSION}_${ARCH}"
STAGE_DIR="$ROOT_DIR/dist/${PKG_NAME}"
DEB_OUT="$ROOT_DIR/dist/${PKG_NAME}.deb"

if [[ ! -x "$DIST_DIR/bin/betterindex" || ! -x "$DIST_DIR/bin/betterindex-app" ]]; then
    "$ROOT_DIR/scripts/build-linux.sh"
fi

echo "==> Packaging $DEB_OUT..."
rm -rf "$STAGE_DIR" "$DEB_OUT"
mkdir -p \
    "$STAGE_DIR/DEBIAN" \
    "$STAGE_DIR/usr/bin" \
    "$STAGE_DIR/usr/share/applications" \
    "$STAGE_DIR/usr/share/icons/hicolor/scalable/apps" \
    "$STAGE_DIR/usr/lib/systemd/user"

install -m 0755 "$DIST_DIR/bin/betterindex" "$STAGE_DIR/usr/bin/betterindex"
install -m 0755 "$DIST_DIR/bin/betterindex-app" "$STAGE_DIR/usr/bin/betterindex-app"
install -m 0644 "$DIST_DIR/share/applications/com.betterindex.app.desktop" \
    "$STAGE_DIR/usr/share/applications/com.betterindex.app.desktop"
install -m 0644 "$DIST_DIR/share/icons/hicolor/scalable/apps/com.betterindex.app.svg" \
    "$STAGE_DIR/usr/share/icons/hicolor/scalable/apps/com.betterindex.app.svg"

cat > "$STAGE_DIR/usr/lib/systemd/user/betterindex.service" << 'EOF'
[Unit]
Description=BetterIndex Tiered File Indexer & MCP Daemon
After=default.target

[Service]
Type=simple
ExecStart=/usr/bin/betterindex daemon
Restart=on-failure
RestartSec=3

[Install]
WantedBy=default.target
EOF

cat > "$STAGE_DIR/DEBIAN/control" << EOF
Package: betterindex
Version: ${VERSION}
Section: utils
Priority: optional
Architecture: ${ARCH}
Maintainer: BetterIndex Maintainers <betterindex@local>
Depends: libgtk-4-1, libadwaita-1-0, libdbus-1-3, poppler-utils, xdg-utils
Recommends: gnome-shell-extension-appindicator
Description: Spotlight-fast tiered file indexer, GTK4 launcher, and MCP server
 BetterIndex indexes local files with ELK-style Hot/Warm/Cold tiers, real-time
 Linux inotify tracking, Korean chosung and FTS5 full-text search across code,
 PDF, Office (DOCX/XLSX/PPTX), HWPX, ODF, and RTF documents, a native GTK4 +
 libadwaita quick launcher, and a built-in Model Context Protocol (MCP) server.
EOF

cat > "$STAGE_DIR/DEBIAN/postinst" << 'EOF'
#!/usr/bin/env bash
set -e
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database -q /usr/share/applications || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -q -f -t /usr/share/icons/hicolor || true
fi
EOF
chmod 0755 "$STAGE_DIR/DEBIAN/postinst"

dpkg-deb --build --root-owner-group "$STAGE_DIR" "$DEB_OUT"
rm -rf "$STAGE_DIR"

echo ""
echo "Built Debian/Ubuntu package: $DEB_OUT"
echo "  Install with: sudo apt install ./$PKG_NAME.deb"
echo "  Enable daemon: systemctl --user enable --now betterindex.service"

#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DIST_DIR="$ROOT_DIR/dist/linux"

BIN_DIR="$HOME/.local/bin"
APP_DIR="$HOME/.local/share/applications"
ICON_DIR="$HOME/.local/share/icons/hicolor/scalable/apps"
AUTOSTART_DIR="$HOME/.config/autostart"

if [[ "${1:-}" == "--uninstall" ]]; then
    echo "==> Uninstalling BetterIndex for current user..."
    if [[ -x "$BIN_DIR/betterindex" ]]; then
        "$BIN_DIR/betterindex" uninstall-agent || true
    fi
    rm -f "$BIN_DIR/betterindex" "$BIN_DIR/betterindex-app"
    rm -f "$APP_DIR/com.betterindex.app.desktop"
    rm -f "$ICON_DIR/com.betterindex.app.svg"
    rm -f "$AUTOSTART_DIR/com.betterindex.app.desktop"
    command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$APP_DIR" || true
    echo "Uninstalled BetterIndex."
    exit 0
fi

if [[ ! -x "$DIST_DIR/bin/betterindex" || ! -x "$DIST_DIR/bin/betterindex-app" ]]; then
    "$ROOT_DIR/scripts/build-linux.sh"
fi

echo "==> [1/4] Installing binaries to $BIN_DIR..."
mkdir -p "$BIN_DIR" "$APP_DIR" "$ICON_DIR" "$AUTOSTART_DIR"
install -m 0755 "$DIST_DIR/bin/betterindex" "$BIN_DIR/betterindex"
install -m 0755 "$DIST_DIR/bin/betterindex-app" "$BIN_DIR/betterindex-app"

echo "==> [2/4] Installing desktop entry & icon..."
sed "s|Exec=betterindex-app|Exec=$BIN_DIR/betterindex-app|g" \
    "$DIST_DIR/share/applications/com.betterindex.app.desktop" \
    > "$APP_DIR/com.betterindex.app.desktop"
install -m 0644 "$DIST_DIR/share/icons/hicolor/scalable/apps/com.betterindex.app.svg" \
    "$ICON_DIR/com.betterindex.app.svg"

cat > "$AUTOSTART_DIR/com.betterindex.app.desktop" << EOF
[Desktop Entry]
Type=Application
Name=BetterIndex
Comment=Spotlight-fast tiered file indexer & quick launcher
Exec=$BIN_DIR/betterindex-app --background
Icon=com.betterindex.app
Terminal=false
X-GNOME-Autostart-enabled=true
EOF

command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$APP_DIR" || true
command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -f -t "$HOME/.local/share/icons/hicolor" || true

echo "==> [3/4] Registering systemd --user background daemon..."
"$BIN_DIR/betterindex" install-agent || true

echo "==> [4/4] Registering GNOME default shortcut (Alt+Space) if on GNOME..."
if command -v gsettings >/dev/null 2>&1 && gsettings get org.gnome.settings-daemon.plugins.media-keys custom-keybindings >/dev/null 2>&1; then
    SLOT="/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/betterindex/"
    CURRENT="$(gsettings get org.gnome.settings-daemon.plugins.media-keys custom-keybindings)"
    if [[ "$CURRENT" != *"$SLOT"* ]]; then
        if [[ "$CURRENT" == "@as []" || "$CURRENT" == "[]" ]]; then
            UPDATED="['$SLOT']"
        else
            UPDATED="${CURRENT%]}"
            UPDATED="${UPDATED}, '$SLOT']"
        fi
        gsettings set org.gnome.settings-daemon.plugins.media-keys custom-keybindings "$UPDATED" || true
    fi
    SCHEMA="org.gnome.settings-daemon.plugins.media-keys.custom-keybinding:$SLOT"
    gsettings set "$SCHEMA" name "BetterIndex Quick Launcher" || true
    gsettings set "$SCHEMA" command "$BIN_DIR/betterindex-app --toggle" || true
    gsettings set "$SCHEMA" binding "<Alt>space" || true
    echo "    Registered GNOME global shortcut: Alt+Space -> $BIN_DIR/betterindex-app --toggle"
else
    echo "    (GNOME gsettings not active — bind '$BIN_DIR/betterindex-app --toggle' in your desktop shortcut settings)"
fi

echo ""
echo "BetterIndex installed!"
echo "  Ensure ~/.local/bin is in your PATH."
echo "  Start tray/launcher: $BIN_DIR/betterindex-app --background &"
echo "  Toggle quick search: $BIN_DIR/betterindex-app --toggle  (or press Alt+Space)"
echo "  MCP config JSON:     $BIN_DIR/betterindex mcp-config"

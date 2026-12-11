#!/bin/sh
# Install Vervalivo for the current user on Linux (no root needed).
#
# From the release archive (vervalivo next to this script): installs that program. It needs the
# WebKitGTK 4.1 library and glibc 2.34+ (Ubuntu 22.04+, Debian 12+, Fedora 35+):
#   Debian/Ubuntu: sudo apt install libwebkit2gtk-4.1-0
#   Fedora:        sudo dnf install webkit2gtk4.1
#   Arch:          sudo pacman -S webkit2gtk-4.1
# From the source code (scripts/ of the repository): builds it first. Needs Rust (https://rustup.rs)
# and the development files:
#   Debian/Ubuntu: sudo apt install build-essential pkg-config libwebkit2gtk-4.1-dev libgtk-3-dev
#   Fedora:        sudo dnf install gcc pkg-config webkit2gtk4.1-devel gtk3-devel
#   Arch:          sudo pacman -S base-devel webkit2gtk-4.1 gtk3
#
#   sh install.sh            install to ~/.local, add to the app menu
#   sh install.sh --default  the same and make Vervalivo the default browser
#   sh install.sh --remove   remove the program (your data in ~/.local/share/vervalivo stays)
set -e
HERE=$(cd "$(dirname "$0")" && pwd)

BIN="$HOME/.local/bin"
DATA="${XDG_DATA_HOME:-$HOME/.local/share}"
APPS="$DATA/applications"
ICON="$DATA/icons/hicolor/256x256/apps"

if [ "$1" = "--remove" ]; then
    rm -f "$BIN/vervalivo" "$APPS/vervalivo.desktop" "$ICON/vervalivo.png"
    command -v update-desktop-database >/dev/null && update-desktop-database "$APPS" || true
    echo "Vervalivo removed. Your data stays in $DATA/vervalivo"
    exit 0
fi

if [ -x "$HERE/vervalivo" ]; then
    PROGRAM="$HERE/vervalivo"
    PICTURE="$HERE/vervalivo.png"
else
    cd "$HERE/.."
    cargo build --release --bin vervalivo
    PROGRAM=target/release/vervalivo
    PICTURE=icons/vervalivo-256.png
fi
MISSING=$(ldd "$PROGRAM" 2>/dev/null | grep "not found" || true)
if [ -n "$MISSING" ]; then
    echo "Missing libraries:"
    echo "$MISSING"
    echo "Install WebKitGTK 4.1 (see the top of this script) and run it again."
    exit 1
fi
install -Dm755 "$PROGRAM" "$BIN/vervalivo"
install -Dm644 "$PICTURE" "$ICON/vervalivo.png"
mkdir -p "$APPS"
cat > "$APPS/vervalivo.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Vervalivo
GenericName=Web Browser
GenericName[ru]=Веб-браузер
Comment=A light browser for every day
Comment[ru]=Лёгкий браузер на каждый день
Exec=$BIN/vervalivo %U
Icon=vervalivo
Terminal=false
Categories=Network;WebBrowser;
MimeType=text/html;application/xhtml+xml;x-scheme-handler/http;x-scheme-handler/https;
StartupNotify=true
StartupWMClass=vervalivo
EOF
command -v update-desktop-database >/dev/null && update-desktop-database "$APPS" || true

if [ "$1" = "--default" ]; then
    xdg-settings set default-web-browser vervalivo.desktop
    echo "Vervalivo is now the default browser."
fi
echo "Installed: $BIN/vervalivo (in the app menu as Vervalivo)"

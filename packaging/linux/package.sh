#!/bin/sh
# Linux packages of a release build:
#   packaging/linux/package.sh VERSION [BINARY] [OUT_DIR]
# makes OUT_DIR/openremote-VERSION-linux-x86_64.AppImage (one file that runs
# on any distro) and OUT_DIR/openremote_VERSION_amd64.deb (Debian, Ubuntu).
# BINARY defaults to target/release/openremote, OUT_DIR to dist.
# APPIMAGETOOL may point at appimagetool; otherwise it is downloaded.
set -eu
VERSION=$1
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
BIN=${2:-$ROOT/target/release/openremote}
OUT=${3:-$ROOT/dist}
mkdir -p "$OUT"
OUT=$(cd "$OUT" && pwd)
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

# The files both packages install: the program, its launcher and icons.
install_tree() {
  d=$1
  install -Dm755 "$BIN" "$d/usr/bin/openremote"
  install -Dm644 "$ROOT/packaging/linux/openremote.desktop" "$d/usr/share/applications/openremote.desktop"
  install -Dm644 "$ROOT/assets/appicon-256.png" "$d/usr/share/icons/hicolor/256x256/apps/openremote.png"
}

# --- .deb -------------------------------------------------------------------
PKG=$WORK/deb
install_tree "$PKG"
install -Dm644 "$ROOT/README.md" "$PKG/usr/share/doc/openremote/README.md"
mkdir -p "$PKG/DEBIAN"
SIZE=$(du -sk "$PKG/usr" | cut -f1)
cat > "$PKG/DEBIAN/control" <<EOF
Package: openremote
Version: $VERSION
Section: net
Priority: optional
Architecture: amd64
Installed-Size: $SIZE
Depends: libc6 (>= 2.35), libxkbcommon0, libxkbcommon-x11-0, libxcb1, libdbus-1-3, zlib1g, libvulkan1
Recommends: mesa-vulkan-drivers
Maintainer: OkkyRoyDirgantara <okkyroydirgantara@users.noreply.github.com>
Homepage: https://github.com/OkkyRoyDirgantara/open-remote
Description: SSH, SFTP, RDP and VNC client, fully offline
 OpenRemote keeps hosts, logins and keys in an encrypted vault on this
 device and connects from it: terminals with split panes, SFTP, an editor
 for remote files, remote desktops over RDP and VNC, port forwarding and an
 assistant that works with your own AI provider.
EOF
dpkg-deb --root-owner-group --build "$PKG" "$OUT/openremote_${VERSION}_amd64.deb" >/dev/null

# --- AppImage ---------------------------------------------------------------
APPDIR=$WORK/OpenRemote.AppDir
install_tree "$APPDIR"
cp "$ROOT/packaging/linux/openremote.desktop" "$APPDIR/openremote.desktop"
cp "$ROOT/assets/appicon-256.png" "$APPDIR/openremote.png"
cp "$ROOT/assets/appicon-256.png" "$APPDIR/.DirIcon"
ln -s usr/bin/openremote "$APPDIR/AppRun"
TOOL=${APPIMAGETOOL:-}
if [ -z "$TOOL" ]; then
  TOOL=$WORK/appimagetool
  curl -fsSL -o "$TOOL" https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage
  chmod +x "$TOOL"
fi
# Runs without FUSE (CI machines and containers have none).
APPIMAGE_EXTRACT_AND_RUN=1 ARCH=x86_64 "$TOOL" --no-appstream "$APPDIR" "$OUT/openremote-$VERSION-linux-x86_64.AppImage" >/dev/null
echo "$OUT/openremote_${VERSION}_amd64.deb"
echo "$OUT/openremote-$VERSION-linux-x86_64.AppImage"

#!/usr/bin/env bash
# Build the nastra deb package from already-built release binaries.
#
# Usage: packaging/build-deb.sh <amd64|arm64> [version]
#
# Expects release binaries under target/<triple>/release/ (built on the
# matching target or via cross/container). Stages the install layout,
# renders packaging/deb/control.template, and runs dpkg-deb --build.
# Emits dist/nastra_<version>_<arch>.deb plus SHA256SUMS, and a cosign
# signature bundle when cosign and NASTRA_COSIGN_PUBLIC_KEY are available.
set -euo pipefail

ARCH="${1:?usage: build-deb.sh <amd64|arm64> [version]}"
VERSION="${2:-0.1.0}"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DIST="$ROOT/dist"

case "$ARCH" in
  amd64) TRIPLE="x86_64-unknown-linux-gnu" ;;
  arm64) TRIPLE="aarch64-unknown-linux-gnu" ;;
  *) echo "unknown arch: $ARCH" >&2; exit 2 ;;
esac

RELEASE="$ROOT/target/$TRIPLE/release"
for bin in nastra-web nastra-agent nastra-files nastra; do
  if [ ! -x "$RELEASE/$bin" ]; then
    echo "missing binary: $RELEASE/$bin (build release first)" >&2
    exit 1
  fi
done

STAGE="$(mktemp -d)"
WORK="$(mktemp -d)"
trap 'rm -rf "$STAGE" "$WORK"' EXIT

# Install layout (docs/setup.md + task spec).
mkdir -p "$STAGE/DEBIAN"
mkdir -p "$STAGE/usr/bin" "$STAGE/usr/share/nastra/web" \
         "$STAGE/etc/nastra/files" "$STAGE/var/lib/nastra" \
         "$STAGE/lib/systemd/system" "$STAGE/usr/lib/sysusers.d"

install -m 0755 "$RELEASE/nastra-web"   "$STAGE/usr/bin/nastra-web"
install -m 0755 "$RELEASE/nastra-agent" "$STAGE/usr/bin/nastra-agent"
install -m 0755 "$RELEASE/nastra-files" "$STAGE/usr/bin/nastra-files"
install -m 0755 "$RELEASE/nastra"       "$STAGE/usr/bin/nastra"

# Embedded frontend resources when a web build exists.
if [ -d "$ROOT/web/apps/shell/dist" ]; then
  cp -R "$ROOT/web/apps/shell/dist/." "$STAGE/usr/share/nastra/web/"
fi

# Maintainer scripts and systemd units.
install -m 0755 "$ROOT/packaging/deb/postinst" "$STAGE/DEBIAN/postinst"
install -m 0755 "$ROOT/packaging/deb/prerm"    "$STAGE/DEBIAN/prerm"
install -m 0755 "$ROOT/packaging/deb/postrm"   "$STAGE/DEBIAN/postrm"
install -m 0644 "$ROOT/packaging/deb/systemd/nastra-web.service"   "$STAGE/lib/systemd/system/nastra-web.service"
install -m 0644 "$ROOT/packaging/deb/systemd/nastra-agent.service" "$STAGE/lib/systemd/system/nastra-agent.service"
# Account creation for the unprivileged web service (systemd-sysusers in postinst).
install -m 0644 "$ROOT/packaging/deb/sysusers.conf" "$STAGE/usr/lib/sysusers.d/nastra.conf"

sed -e "s/@VERSION@/$VERSION/g" -e "s/@ARCH@/$ARCH/g" \
  "$ROOT/packaging/deb/control.template" > "$STAGE/DEBIAN/control"
# dpkg requires the control file to end with a newline.
[ -z "$(tail -c 1 "$STAGE/DEBIAN/control")" ] || printf '\n' >> "$STAGE/DEBIAN/control"

mkdir -p "$DIST"
DEB="$DIST/nastra_${VERSION}_${ARCH}.deb"

if command -v dpkg-deb >/dev/null 2>&1; then
  dpkg-deb --build --root-owner-group "$STAGE" "$DEB"
else
  # Fallback for hosts without dpkg-deb (e.g. macOS build machines):
  # stage tarballs + GNU-format ar archive via the python writer.
  CTRL="$WORK/control"; DATA="$WORK/data"
  mkdir -p "$CTRL" "$DATA"
  cp -R "$STAGE/DEBIAN/." "$CTRL/"
  cp -R "$STAGE/usr" "$STAGE/lib" "$DATA/" 2>/dev/null || true
  [ -d "$STAGE/etc" ] && cp -R "$STAGE/etc" "$DATA/" || true
  [ -d "$STAGE/var" ] && cp -R "$STAGE/var" "$DATA/" || true
  file_md5() {
    if command -v md5sum >/dev/null 2>&1; then
      md5sum "$1" | cut -d' ' -f1
    else
      md5 -q "$1"
    fi
  }
  ( cd "$CTRL" && printf '%s  postinst\n%s  prerm\n%s  postrm\n' \
      "$(file_md5 postinst)" "$(file_md5 prerm)" "$(file_md5 postrm)" > md5sums )
  # Portable tar flags: root ownership, no macOS xattrs/AppleDouble files.
  TAR_OWN="--uid 0 --gid 0 --no-xattrs"
  ( cd "$CTRL" && COPYFILE_DISABLE=1 tar $TAR_OWN -cf - . | xz -9 > "$WORK/control.tar.xz" )
  ( cd "$DATA" && COPYFILE_DISABLE=1 tar $TAR_OWN -cf - . | xz -9 > "$WORK/data.tar.xz" )
  printf '2.0\n' > "$WORK/debian-binary"
  python3 "$ROOT/packaging/deb/gnuar.py" "$DEB" \
    "$WORK/debian-binary" "$WORK/control.tar.xz" "$WORK/data.tar.xz"
fi

(cd "$DIST" && sha256sum "nastra_${VERSION}_${ARCH}.deb" > "SHA256SUMS.${ARCH}")
echo "built: $DEB"

# Optional release signature (cosign blob signature).
if command -v cosign >/dev/null 2>&1 && [ -n "${NASTRA_COSIGN_PUBLIC_KEY:-}" ]; then
  cosign sign-blob --yes --bundle "$DEB.sig" "$DEB" || echo "cosign sign failed (non-fatal)" >&2
fi
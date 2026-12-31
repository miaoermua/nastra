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
trap 'rm -rf "$STAGE"' EXIT

# Install layout (docs/setup.md + task spec).
mkdir -p "$STAGE/DEBIAN"
mkdir -p "$STAGE/usr/bin" "$STAGE/usr/share/nastra/web" \
         "$STAGE/etc/nastra/files" "$STAGE/var/lib/nastra" \
         "$STAGE/lib/systemd/system"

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

sed -e "s/@VERSION@/$VERSION/g" -e "s/@ARCH@/$ARCH/g" \
  "$ROOT/packaging/deb/control.template" > "$STAGE/DEBIAN/control"

mkdir -p "$DIST"
DEB="$DIST/nastra_${VERSION}_${ARCH}.deb"
dpkg-deb --build --root-owner-group "$STAGE" "$DEB"

(cd "$DIST" && sha256sum "nastra_${VERSION}_${ARCH}.deb" > "SHA256SUMS.${ARCH}")
echo "built: $DEB"

# Optional release signature (cosign blob signature).
if command -v cosign >/dev/null 2>&1 && [ -n "${NASTRA_COSIGN_PUBLIC_KEY:-}" ]; then
  cosign sign-blob --yes --bundle "$DEB.sig" "$DEB" || echo "cosign sign failed (non-fatal)" >&2
fi
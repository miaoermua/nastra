#!/usr/bin/env bash
# Universal install script for Nastra (docs/setup.md).
#
# Flow: check support conditions (systemd PID 1, glibc >= 2.35), detect
# arch, fetch the deb, verify SHA-256 and (when possible) the cosign
# signature, install, write the config template, enable services.
#
# Env:
#   NASTRA_RELEASE_BASE      base URL of published debs + SHA256SUMS
#   NASTRA_DEB               local deb path (skips download; for CI/tests)
#   NASTRA_VERSION           package version (default 0.1.0)
#   NASTRA_COSIGN_PUBLIC_KEY cosign public key file for signature checks
set -euo pipefail

log() { printf 'nastra-install: %s\n' "$*"; }
die() { printf 'nastra-install: ERROR: %s\n' "$*" >&2; exit 1; }

# 1. Support conditions.
[ -d /run/systemd/system ] || die "systemd is not PID 1; Nastra supports systemd hosts only"
if command -v ldd >/dev/null 2>&1; then
  GLIBC="$(ldd --version 2>/dev/null | head -1 | grep -oE '[0-9]+\.[0-9]+' | head -1 || echo 0)"
  MAJOR="${GLIBC%%.*}"
  MINOR="${GLIBC##*.}"
  if [ "$MAJOR" -lt 2 ] || { [ "$MAJOR" -eq 2 ] && [ "$MINOR" -lt 35 ]; }; then
    die "glibc >= 2.35 required (found $GLIBC)"
  fi
  log "glibc $GLIBC ok"
fi

# 2. Arch detection.
case "$(uname -m)" in
  x86_64) ARCH=amd64 ;;
  aarch64|arm64) ARCH=arm64 ;;
  *) die "unsupported architecture: $(uname -m)" ;;
esac
log "architecture: $ARCH"

VERSION="${NASTRA_VERSION:-0.1.0}"
DEB_NAME="nastra_${VERSION}_${ARCH}.deb"

# 3. Obtain the deb.
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
if [ -n "${NASTRA_DEB:-}" ]; then
  DEB="$NASTRA_DEB"
  log "using local deb: $DEB"
elif [ -n "${NASTRA_RELEASE_BASE:-}" ]; then
  DEB="$TMP/$DEB_NAME"
  log "downloading $NASTRA_RELEASE_BASE/$DEB_NAME"
  curl -fsSL -o "$DEB" "$NASTRA_RELEASE_BASE/$DEB_NAME" || die "download failed"
  curl -fsSL -o "$TMP/SHA256SUMS" "$NASTRA_RELEASE_BASE/SHA256SUMS.$ARCH" || die "checksum download failed"
else
  die "set NASTRA_RELEASE_BASE or NASTRA_DEB"
fi

# 4. Verify checksum (and signature when available).
if [ -f "$TMP/SHA256SUMS" ]; then
  (cd "$TMP" && grep "$DEB_NAME" SHA256SUMS | sha256sum -c -) || die "SHA-256 verification failed"
  log "SHA-256 verified"
fi
if command -v cosign >/dev/null 2>&1 && [ -n "${NASTRA_COSIGN_PUBLIC_KEY:-}" ] && [ -f "$DEB.sig" ]; then
  cosign verify-blob --key "$NASTRA_COSIGN_PUBLIC_KEY" --signature "$DEB.sig" "$DEB" \
    || die "cosign signature verification failed"
  log "cosign signature verified"
elif [ -n "${NASTRA_COSIGN_PUBLIC_KEY:-}" ]; then
  log "warning: no signature bundle found; installing unsigned (not recommended for production)"
fi

# 5. Install via the package manager.
if command -v apt-get >/dev/null 2>&1; then
  apt-get install -y "$DEB" || die "apt install failed"
elif command -v dpkg >/dev/null 2>&1; then
  dpkg -i "$DEB" || { apt-get install -f -y || die "dpkg install failed"; }
else
  die "no supported package manager (apt/dpkg) found"
fi

# 6. Config template (postinst usually wrote it; belt and braces).
mkdir -p /etc/nastra/files
if [ ! -f /etc/nastra/nastra.toml ]; then
  cat > /etc/nastra/nastra.toml <<'EOF'
[server]
listen = "0.0.0.0:8088"

[server.https]
listen = "0.0.0.0:8443"

[logging]
level = "info"
EOF
  log "wrote /etc/nastra/nastra.toml template"
fi

# 7. Enable and start services.
systemctl daemon-reload
systemctl enable --now nastra-web.service nastra-agent.service
log "nastra installed; web on HTTP :8088 and HTTPS :8443, agent socket at /run/nastra/agent.sock"
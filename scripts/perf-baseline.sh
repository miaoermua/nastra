#!/usr/bin/env bash
# Performance baseline recording (docs/architecture.md "性能预算", v0.1:
# "CI 记录 RSS、CPU、首屏和日志吞吐").
#
# Runs the release binaries against a temporary database, samples idle RSS
# for nastra-web and nastra-agent, measures sustained log throughput through
# the log endpoint, and appends the results to docs/perf-history.md.
#
# Requires Linux with systemd available (journald, systemctl); on other
# hosts it prints what it could measure and skips the rest — CI on a shared
# runner records numbers, the strict gates are v0.2 on a fixed runner.
#
# Usage: scripts/perf-baseline.sh [bin-dir] [output-file]
set -euo pipefail

BIN_DIR="${1:-target/release}"
OUT="${2:-docs/perf-history.md}"
STAMP="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
RESULTS=()

have() { command -v "$1" >/dev/null 2>&1; }

rss_kib() {
  # /proc RSS of a pid in KiB (Linux only).
  [ -r "/proc/$1/status" ] || return 1
  awk '/^VmRSS:/ {print $2}' "/proc/$1/status"
}

start_web() {
  NASTRA_DB_PATH="$TMPDIR/nastra-perf.db" NASTRA_WEB_ADDR=127.0.0.1:18443 \
    "$BIN_DIR/nastra-web" &
  WEB_PID=$!
  for _ in $(seq 1 50); do
    if curl -sf -o /dev/null http://127.0.0.1:18443/api/v1/system; then return 0; fi
    sleep 0.2
  done
  echo "nastra-web did not come up" >&2
  return 1
}

TMPDIR="$(mktemp -d)"
trap 'kill ${WEB_PID:-0} 2>/dev/null || true; rm -rf "$TMPDIR"' EXIT

if [ ! -x "$BIN_DIR/nastra-web" ]; then
  echo "missing $BIN_DIR/nastra-web; build with: cargo build --release" >&2
  exit 1
fi

echo "== perf baseline $STAMP =="

# 1. Idle RSS of nastra-web.
start_web
sleep 2 # let startup allocations settle
WEB_RSS=$(rss_kib "$WEB_PID" || echo 0)
RESULTS+=("nastra-web idle RSS: ${WEB_RSS} KiB")

# 2. Log throughput through the query endpoint (journalctl path when
#    available; the buffered path otherwise).
if have journalctl && [ -d /run/systemd/journal -o -d /var/log/journal ]; then
  START=$(date +%s%N)
  LINES=$(curl -sf "http://127.0.0.1:18443/api/v1/modules/logs/entries" | wc -l)
  END=$(date +%s%N)
  MS=$(( (END - START) / 1000000 ))
  RESULTS+=("log query: ${LINES} entries in ${MS} ms")
else
  RESULTS+=("log throughput: skipped (no journald on this host)")
fi

# 3. nastra-agent idle RSS (socket mode, mock backend off-Linux).
if [ -x "$BIN_DIR/nastra-agent" ]; then
  NASTRA_AGENT_SOCKET="$TMPDIR/agent.sock" "$BIN_DIR/nastra-agent" &
  AGENT_PID=$!
  sleep 1
  AGENT_RSS=$(rss_kib "$AGENT_PID" || echo 0)
  kill "$AGENT_PID" 2>/dev/null || true
  RESULTS+=("nastra-agent idle RSS: ${AGENT_RSS} KiB")
fi

# Record.
{
  echo ""
  echo "## $STAMP"
  for r in "${RESULTS[@]}"; do echo "- $r"; done
} >> "$OUT"
for r in "${RESULTS[@]}"; do echo "$r"; done

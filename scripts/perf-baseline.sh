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

cpu_ticks() {
  # utime+stime of a pid in clock ticks (Linux only). Assumes the process
  # name (field 2) contains no spaces, true for the nastra binaries.
  [ -r "/proc/$1/stat" ] || return 1
  awk '{print $14+$15}' "/proc/$1/stat"
}

TMPDIR="$(mktemp -d)"
trap 'kill ${WEB_PID:-0} ${AGENT_PID:-0} 2>/dev/null || true; rm -rf "$TMPDIR"' EXIT

if [ ! -x "$BIN_DIR/nastra-web" ]; then
  echo "missing $BIN_DIR/nastra-web; build with: cargo build --release" >&2
  exit 1
fi

start_web() {
  # Keep the web log so the first-boot init code can be read back (the
  # temporary database has no admin account yet).
  NASTRA_DB_PATH="$TMPDIR/nastra-perf.db" NASTRA_WEB_ADDR=127.0.0.1:18443 \
    "$BIN_DIR/nastra-web" >"$TMPDIR/web.log" 2>&1 &
  WEB_PID=$!
  for _ in $(seq 1 50); do
    # /api/v1/system requires auth, so probe the public login route: any HTTP
    # answer (even 405) means the listener is up.
    code=$(curl -s -o /dev/null -w '%{http_code}' http://127.0.0.1:18443/api/v1/auth/login || true)
    if [ "$code" != "000" ]; then return 0; fi
    sleep 0.2
  done
  echo "nastra-web did not come up" >&2
  return 1
}

# Create the admin account on a first-boot database and capture the session
# cookie, so authenticated endpoints can be measured. The init code is the
# 32-hex value the web logs at startup (docs/security.md: no default password).
bootstrap_admin() {
  local code
  code=$(sed 's/\x1b\[[0-9;]*m//g' "$TMPDIR/web.log" \
    | grep -o 'init_code=[0-9a-f]\{32\}' | head -1 | cut -d= -f2 || true)
  if [ -z "$code" ]; then
    echo "no init code in web log; assuming an existing account" >&2
    return 0
  fi
  curl -s -c "$TMPDIR/cookies.txt" -H 'Content-Type: application/json' \
    -X POST -d "{\"username\":\"admin\",\"password\":\"perf-baseline-pass\",\"init_code\":\"$code\"}" \
    http://127.0.0.1:18443/api/v1/auth/login >/dev/null
  grep -q nastra_session "$TMPDIR/cookies.txt"
}

echo "== perf baseline $STAMP =="

# 1. Idle RSS of nastra-web.
start_web
sleep 2 # let startup allocations settle
WEB_RSS=$(rss_kib "$WEB_PID" || echo 0)
RESULTS+=("nastra-web idle RSS: ${WEB_RSS} KiB")

bootstrap_admin || echo "admin bootstrap failed; log query may be unauthenticated" >&2

# 2. Log throughput through the query endpoint (journalctl path when
#    available; the buffered path otherwise). Also samples the web process's
#    CPU time consumed by the query (docs/roadmap.md: RSS + CPU + throughput).
if have journalctl && [ -d /run/systemd/journal -o -d /var/log/journal ]; then
  TCK=$(getconf CLK_TCK 2>/dev/null || echo 100)
  CPU_BEFORE=$(cpu_ticks "$WEB_PID" || echo 0)
  START=$(date +%s%N)
  # The endpoint returns a single-line JSON array, so `wc -l` would always
  # count 1; parse and count the entries instead. It also requires a session.
  if have python3; then
    LINES=$(curl -sf -b "$TMPDIR/cookies.txt" "http://127.0.0.1:18443/api/v1/modules/logs/entries" \
      | python3 -c 'import json,sys; print(len(json.load(sys.stdin)))')
  else
    LINES=$(curl -sf -b "$TMPDIR/cookies.txt" "http://127.0.0.1:18443/api/v1/modules/logs/entries" \
      | grep -o '"timestamp"' | wc -l | tr -d ' ')
  fi
  END=$(date +%s%N)
  CPU_AFTER=$(cpu_ticks "$WEB_PID" || echo 0)
  MS=$(( (END - START) / 1000000 ))
  CPU_MS=$(( (CPU_AFTER - CPU_BEFORE) * 1000 / TCK ))
  RESULTS+=("log query: ${LINES} entries in ${MS} ms (${CPU_MS} ms web CPU)")
else
  RESULTS+=("log throughput: skipped (no journald on this host)")
fi

# 3. nastra-agent idle RSS (socket mode).
if [ -x "$BIN_DIR/nastra-agent" ]; then
  NASTRA_AGENT_SOCKET="$TMPDIR/agent.sock" "$BIN_DIR/nastra-agent" >/dev/null 2>&1 &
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
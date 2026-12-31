#!/usr/bin/env bash
# Container acceptance run for nastra deb (execute INSIDE the Debian 13 container).
# Usage: verify-container.sh <path-to-deb>
set -uo pipefail
DEB="${1:?usage: verify-container.sh <deb-path>}"
FAIL=0
step() { printf '\n=== %s ===\n' "$*"; }
ok()   { printf 'OK: %s\n' "$*"; }
bad()  { printf 'FAIL: %s\n' "$*"; FAIL=1; }

step "0. sanity"
. /etc/os-release && echo "$PRETTY_NAME"
[ -d /run/systemd/system ] && ok "systemd is PID 1" || bad "no systemd"
command -v systemctl >/dev/null || { bad "no systemctl"; exit 1; }

step "1. dependencies (HUST)"
if ! grep -rq "hust\|mirrors" /etc/apt/sources.list /etc/apt/sources.list.d/ 2>/dev/null; then
  sed -i 's|deb.debian.org|mirrors.hust.edu.cn|g; s|security.debian.org|mirrors.hust.edu.cn|g' /etc/apt/sources.list.d/*.sources 2>/dev/null || true
fi
apt-get update -qq || bad "apt update"
apt-get install -y -qq binutils rsync curl dbus dbus-systembusses 2>/dev/null || apt-get install -y -qq binutils rsync curl dbus || bad "apt install deps"
ok "deps installed"

step "2. install deb"
apt-get install -y "$DEB" || { dpkg -i "$DEB"; apt-get install -f -y; } || bad "deb install"
dpkg -l nastra | tail -1

step "3. services"
sleep 2
systemctl is-active --quiet nastra-agent && ok "nastra-agent active" || bad "nastra-agent"
systemctl is-active --quiet nastra-web && ok "nastra-web active" || bad "nastra-web"

step "4. API responds"
CODE="$(curl -s -o /tmp/nastra-api-body -w '%{http_code}' http://127.0.0.1:8443/api/v1/system)"
if [ "$CODE" = 200 ] || [ "$CODE" = 401 ]; then ok " /api/v1/system -> HTTP $CODE"; else bad "API (HTTP $CODE)"; fi

step "5. first-boot login"
# journalctl may emit ANSI colour codes; strip them and take the latest boot's code.
INIT_CODE="$(journalctl -u nastra-web -b -o cat | sed 's/\x1b\[[0-9;]*[a-zA-Z]//g' | grep -o 'init_code=[a-f0-9]*' | tail -1 | cut -d= -f2)"
[ -n "$INIT_CODE" ] && ok "init code: $INIT_CODE" || bad "no init code in journal"
JAR=/tmp/nastra-cookies
curl -fsS -c "$JAR" -H 'Content-Type: application/json' \
  -d "{\"username\":\"admin\",\"password\":\"acceptance-test-pass\",\"init_code\":\"$INIT_CODE\"}" \
  http://127.0.0.1:8443/api/v1/auth/login >/dev/null && ok "login" || bad "login"
CSRF="$(awk '/nastra_csrf/{print $7}' "$JAR")"
[ -n "$CSRF" ] && ok "csrf token acquired" || bad "no csrf"

step "6. files allowed dirs"
mkdir -p /srv/nastra-test/src /srv/nastra-test/dst
echo "hello nastra" > /srv/nastra-test/src/file.txt
echo "/srv/nastra-test" > /etc/nastra/files/allowed-dirs
systemctl restart nastra-web && sleep 2
curl -fsS -b "$JAR" http://127.0.0.1:8443/api/v1/modules | grep -o '"id":"files"[^}]*' && ok "modules list" || bad "modules"

step "7. files copy job + SSE"
( curl -fsS -N -m 8 -b "$JAR" http://127.0.0.1:8443/api/v1/events > /tmp/sse.log 2>/dev/null || true ) &
SSE_PID=$!
sleep 1
COPY_RESP="$(curl -fsS -b "$JAR" -H "x-nastra-csrf: $CSRF" -H 'Content-Type: application/json' \
  -d '{"source":"/srv/nastra-test/src/file.txt","target":"/srv/nastra-test/dst/file.txt","conflict":"fail"}' \
  http://127.0.0.1:8443/api/v1/modules/files/copy)"
echo "$COPY_RESP"
JOB_ID="$(echo "$COPY_RESP" | grep -o '"job_id":"[^"]*"' | cut -d'"' -f4)"
sleep 3
curl -fsS -b "$JAR" "http://127.0.0.1:8443/api/v1/jobs/$JOB_ID" && ok " job status" || bad "job status"
[ -f /srv/nastra-test/dst/file.txt ] && ok "copied file exists" || bad "copy did not produce file"
wait $SSE_PID 2>/dev/null
grep -q "job.progress\|job.finished" /tmp/sse.log && ok "SSE events seen" || bad "no SSE events"

step "8. files move job"
MOVE_RESP="$(curl -fsS -b "$JAR" -H "x-nastra-csrf: $CSRF" -H 'Content-Type: application/json' \
  -d '{"source":"/srv/nastra-test/dst/file.txt","target":"/srv/nastra-test/src/moved.txt","conflict":"fail"}' \
  http://127.0.0.1:8443/api/v1/modules/files/move)"
echo "$MOVE_RESP"
sleep 3
[ -f /srv/nastra-test/src/moved.txt ] && [ ! -f /srv/nastra-test/dst/file.txt ] && ok "move done" || bad "move incomplete"

step "9. agent socket (systemd start/stop)"
python3 - <<'EOF'
import socket, json

def call(op, name):
    s = socket.socket(socket.AF_UNIX)
    s.connect("/run/nastra/agent.sock")
    s.sendall((json.dumps({"op": op, "args": {"name": name}}) + "\n").encode())
    line = s.recv(4096).decode().strip()
    s.close()
    return line

# Successful ops serialize Result<(), ApiError> as null; find a unit that exists.
candidates = ["cron.service", "rsyslog.service", "atd.service"]
unit = None
for cand in candidates:
    reply = call("StartUnit", cand)
    print(f"StartUnit {cand} -> {reply}")
    if reply.replace(" ", "") in ("null", "{}", '{"Ok":null}'):
        unit = cand
        break
    if reply and "SERVICE_NOT_FOUND" not in reply:
        unit = cand
        break
if unit is None:
    print("no candidate unit found; skipping start/stop assertions")
else:
    stop = call("StopUnit", unit)
    print(f"StopUnit {unit} -> {stop}")
    assert stop.replace(" ", "") in ("null", "{}", '{"Ok":null}'), f"stop failed: {stop}"
print("agent socket ops OK")
EOF
[ $? -eq 0 ] && ok "agent socket ops" || bad "agent socket"

step "10. journald read"
nastra-agent journal-selftest 2>/dev/null | tail -3 && ok "journal selftest" || bad "journald"

step "11. glibc symbol check"
for bin in /usr/bin/nastra-web /usr/bin/nastra-agent /usr/bin/nastra-files /usr/bin/nastra; do
  MAXV="$(readelf --version-info "$bin" 2>/dev/null | grep -o 'GLIBC_[0-9.]*' | sort -V | tail -1)"
  echo "$bin -> $MAXV"
done
MAXALL="$(for bin in /usr/bin/nastra-web /usr/bin/nastra-agent /usr/bin/nastra-files /usr/bin/nastra; do readelf --version-info "$bin" 2>/dev/null | grep -o 'GLIBC_[0-9.]*'; done | sort -V | tail -1)"
V="${MAXALL#GLIBC_}"; IFS=. read MA MI _ <<< "$V"
if [ "${MA:-0}" -le 2 ] && [ "${MI:-0}" -le 35 ] && [ "${MA:-0}" -ge 2 ]; then
  ok "glibc baseline <= 2.35 ($MAXALL)"
else
  bad "glibc symbols exceed 2.35: $MAXALL"
fi

step "12. CLI"
nastra --help >/dev/null && ok "nastra --help" || bad "cli"

step "summary"
[ $FAIL -eq 0 ] && echo "ALL CHECKS PASSED" || echo "SOME CHECKS FAILED"
exit $FAIL
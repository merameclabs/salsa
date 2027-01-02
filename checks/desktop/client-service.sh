#!/usr/bin/env bash
# The Salsa client as a service on Linux, black-box (docs/guides/operator-clients.md, "On
# Linux"), by a stand-in for systemctl (checks/app/fake_systemctl.py) that runs the unit it
# writes: this machine's systemd is never asked for anything. In a HOME with a space, a % and a $.
# - With no systemd that answers, --service stops before it uses the code.
# - `enrol --service` ends, and the client runs, linked, from a copy that outlives the download; it
#   tells of lingering and never turns it on.
# - Stopped and started (a logout and a login), it links again.
# - `run --service` makes a service of an enrolment kept, with no new code.
# - `run --service --files off` closes the computer's files: the client links again, offering none;
#   `--files on` offers them again.
# - Removed in Salsa, the client stops and its service is gone, so that nothing starts it again.
set -euo pipefail
source "$REPO_ROOT/checks/24-vnc-desktop/lib.sh"
CLIENT_BIN=${SALSA_CLIENT_BIN:-$REPO_ROOT/target/release/salsa-client}
export FAKE_SYSTEMD=$W/systemd
HOME_DIR="$W/a home 100% \$HOME"
UNIT="$HOME_DIR/.config/salsa-client/salsa-client.service"
sc() { python3 -I "$REPO_ROOT/checks/app/fake_systemctl.py" --user "$@"; }
main_pid() { sc show -p MainPID --value salsa-client; }
cleanup_service() {
  rm -f "$FAKE_SYSTEMD/down"
  sc stop salsa-client || true
  cleanup24
}
trap cleanup_service EXIT
[[ -x $CLIENT_BIN ]] || fail "$CLIENT_BIN is missing (the build.release check builds it)"
[[ $(id -u) != 0 ]] || fail "as root the client is a service of the machine's: run this as a user"
mkdir -p "$W/bin" "$FAKE_SYSTEMD" "$HOME_DIR"
printf '#!/bin/sh\nexec python3 -I %q "$@"\n' "$REPO_ROOT/checks/app/fake_systemctl.py" >"$W/bin/systemctl"
printf '#!/bin/sh\necho "$*" >>%q\necho no\n' "$W/loginctl.calls" >"$W/bin/loginctl"
chmod +x "$W/bin/systemctl" "$W/bin/loginctl"

salsa_start
"$SALSA_BIN" target add box --kind vnc --client --state-dir "$SALSA_STATE" >/dev/null
linked() {
  curl -sfk -H 'Sec-Fetch-Site: same-origin' -H "Origin: $SALSA_URL" "$SALSA_URL/api/v1/admin/targets/box" |
    jq -e '.client.connected == true' >/dev/null
}
client() { # OUT WORDS…: the downloaded client with WORDS, to its end, its output in $W/OUT
  local out=$W/$1
  shift
  cp "$CLIENT_BIN" "$W/download"
  timeout 30 env -i PATH="$W/bin:$PATH" HOME="$HOME_DIR" FAKE_SYSTEMD="$FAKE_SYSTEMD" LANG=C.UTF-8 \
    XDG_CONFIG_HOME="$HOME_DIR/.config" "$W/download" "$@" >"$out" 2>&1 </dev/null
}
says() { grep -qF -- "$2" "$W/$1" || fail "$1 doesn't say \"$2\": $(cat "$W/$1")"; }

mapfile -t made < <("$SALSA_BIN" target code box --state-dir "$SALSA_STATE")
code=${made[0]}
pin=$(openssl x509 -in "$SALSA_STATE/tls/cert.pem" -outform DER | sha256sum | cut -d' ' -f1)
enrol=(enrol "$SALSA_URL" "$code" --pin "$pin" --vnc test-pattern --ssh off --service)
touch "$FAKE_SYSTEMD/down"
client none "${enrol[@]}" && fail "a service with no systemd"
says none "--service needs a systemd of yours"
[[ ! -e $HOME_DIR/.config/salsa-client/client.json ]] || fail "it enrolled with no systemd"
rm "$FAKE_SYSTEMD/down"

# The same code still works; the command ends, and the client runs from a copy.
client on "${enrol[@]}" || fail "enrol --service: $(cat "$W/on")"
rm "$W/download"
says on "it runs as your service salsa-client ($HOME_DIR/.local/share/salsa-client/salsa-client)"
says on 'sudo loginctl enable-linger "$USER"'
! grep -qv '^show-user ' "$W/loginctl.calls" || fail "loginctl was told: $(cat "$W/loginctl.calls")"
wait_for 15 linked || fail "the service isn't linked: $(cat "$UNIT")"
[[ $(readlink "/proc/$(main_pid)/exe") == "$HOME_DIR/.local/share/salsa-client/salsa-client" ]] || fail "it runs from the download"

sc stop salsa-client
wait_for 10 eval '! linked' || fail "stopped, it is still linked"
sc start salsa-client
wait_for 15 linked || fail "started again, it isn't linked"

# An enrolment kept: no code.
sc stop salsa-client
sc disable salsa-client.service
rm "$UNIT"
client again run --service || fail "run --service: $(cat "$W/again")"
wait_for 15 linked || fail "run --service: it isn't linked"

# The computer's files, offered by a new enrolment: turned off where the service runs, and on again.
files() { # What the client said of its files as it made the link it has now.
  python3 -I - "$SALSA_STATE/salsa.db" <<'PY'
import sqlite3, sys
row = sqlite3.connect(f"file:{sys.argv[1]}?mode=ro", uri=True).execute(
    "SELECT f.files FROM client_links l JOIN client_link_files f USING (target, link)").fetchone()
print(row[0] if row else "")
PY
}
[[ $(files) == on ]] || fail "a new enrolment's files: $(files)"
for turn in off on; do
  client turned run --service --files $turn || fail "--files $turn: $(cat "$W/turned")"
  wait_for 15 eval '[[ $(files) == $turn ]]' || fail "after --files $turn the service says: $(files)"
done

"$SALSA_BIN" target remove box --state-dir "$SALSA_STATE" >/dev/null
wait_for 15 eval '[[ $(main_pid) == 0 ]]' || fail "removed in Salsa, the client still runs"
[[ ! -e $UNIT && ! -e $FAKE_SYSTEMD/enabled ]] || fail "removed in Salsa, its service is still there"
[[ ! -e $HOME_DIR/.config/salsa-client/client.json ]] || fail "removed in Salsa, its token is still there"
salsa_stop || fail "salsa serve didn't stop cleanly"

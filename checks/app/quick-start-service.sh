#!/usr/bin/env bash
# The quick start as a service of the person's own systemd (docs/guides/operator.md, "Keeping it
# running"), by a stand-in for systemctl (fake_systemctl.py) that runs the unit it writes: this
# machine's systemd is never asked for anything. In a HOME with a space, a % and a $ in its path.
# - With nothing asked, no service: the run stays in its terminal, and systemctl isn't called.
# - SALSA_SERVICE=on with no systemd that answers stops before anything is made.
# - SALSA_SERVICE=on: the run ends, Salsa runs, and it printed the first-run link and how to stop
#   it, to update it, and to have it outlive a logout. loginctl is only ever asked, never told.
# - The quick start again, with nothing said, updates it: another process, the same service, the log
#   of the start before kept. A log that grows over its 10 MB goes on in an empty file, what it held
#   in salsa.log.1. One whose download fails leaves Salsa running as it was.
# - An update to another program keeps the one it replaces in before/, and says so; SALSA_BACK=on puts
#   that one back, downloading nothing, and again returns to the newer. A run that brings the same
#   program (a start after a stop) keeps before/ as it is.
# - A name (SALSA_PUBLIC_URL) and localhost again, each in one run, the service kept.
# - After `systemctl --user stop`, a run starts it. A second SALSA_HOME can't take the service.
# - A start that keeps a backup of a large store first is waited for while it says how far it is.
# - SALSA_SERVICE=off: the service is gone, Salsa runs in the terminal, and stops with it.
set -euo pipefail
source "$REPO_ROOT/checks/05-shell-jobs/lib.sh"
export FAKE_SYSTEMD=$W/systemd
HOME_DIR="$W/a home 100% \$HOME"
S=$HOME_DIR/.salsa
RUN="" FILES=""
sc() { python3 -I "$REPO_ROOT/checks/app/fake_systemctl.py" --user "$@"; }
main_pid() { sc show -p MainPID --value salsa-quick-start; }
cleanup() {
  [[ -z $RUN ]] || kill -TERM -- "-$RUN" 2>/dev/null || true
  rm -f "$FAKE_SYSTEMD/down"
  sc stop salsa-quick-start || true
  [[ -z $FILES ]] || kill -TERM "$FILES" 2>/dev/null || true
}
trap cleanup EXIT
mkdir -p "$W/bin" "$FAKE_SYSTEMD" "$HOME_DIR"
printf '#!/bin/sh\nexec python3 -I %q "$@"\n' "$REPO_ROOT/checks/app/fake_systemctl.py" >"$W/bin/systemctl"
printf '#!/bin/sh\necho "$*" >>%q\ncat %q 2>/dev/null || echo no\n' "$W/loginctl.calls" "$W/linger" >"$W/bin/loginctl"
chmod +x "$W/bin/systemctl" "$W/bin/loginctl"

files_port=$(free_port)
"$REPO_ROOT/tools/quick-start/bundle.sh" --bin "$SALSA_BIN" --out "$W/files" --url "http://127.0.0.1:$files_port" >/dev/null
python3 -I -m http.server --bind 127.0.0.1 --directory "$W/files" "$files_port" >/dev/null 2>&1 &
FILES=$!
wait_for 30 curl -sf -o /dev/null --max-time 5 "http://127.0.0.1:$files_port/quick-start.sh" || fail "the files' own server doesn't answer"
quick() { # OUT VAR=VALUE…: the quick start with those in its environment, its output in $W/OUT
  local out=$W/$1
  shift
  env -i PATH="$W/bin:$PATH" HOME="$HOME_DIR" TMPDIR="$GATE_TMP" FAKE_SYSTEMD="$FAKE_SYSTEMD" LANG=C.UTF-8 \
    SALSA_PORT="$QUICK_PORT" "$@" setsid sh "$W/files/quick-start.sh" >"$out" 2>&1 </dev/null
}
ends() { # OUT WHAT VAR=VALUE…: a run that ends well
  local out=$1 what=$2
  shift 2
  timeout 60 bash -c "$(declare -f quick); $(declare -p W HOME_DIR GATE_TMP FAKE_SYSTEMD QUICK_PORT); quick \"\$@\"" _ "$out" "$@" ||
    fail "$what: $(cat "$W/$out")"
}
says() { grep -qF -- "$2" "$W/$1" || fail "$1 doesn't say \"$2\": $(cat "$W/$1")"; }
answers() { curl -sf --max-time 5 "http://localhost:$QUICK_PORT/healthz" >/dev/null; }

# No service unless asked, and none with no systemd.
# The script binds the port in a salsa serve of its own, so it can't be held for it (held_port): one
# taken after it was picked is picked again, as web/tests/e2e/quick-start-helpers.ts does.
for pick in 1 2 3 4 5; do
  QUICK_PORT=$(free_port)
  quick terminal &
  RUN=$!
  wait_for 30 grep -q '^5. Give an agent\|^quick start: ' "$W/terminal" || fail "in a terminal: $(cat "$W/terminal")"
  grep -q "already listens on 127.0.0.1:$QUICK_PORT\|127.0.0.1:$QUICK_PORT: Address already in use" "$W/terminal" || break
  echo "127.0.0.1:$QUICK_PORT was taken after pick $pick; picking again" >&2
  wait "$RUN" || true
  RUN=""
done
grep -q '^5. Give an agent' "$W/terminal" || fail "in a terminal: $(cat "$W/terminal")"
says terminal "on http://localhost:$QUICK_PORT, until Ctrl-C"
says terminal "the quick start again, with SALSA_SERVICE=on"
[[ ! -e $FAKE_SYSTEMD/calls && ! -e $S/salsa-quick-start.service ]] || fail "a service nobody asked for"
quick beside SALSA_SERVICE=on && fail "a service beside a run in a terminal"
says beside "Salsa is already running from $S"
answers || fail "the run in the terminal was touched"
RUN=$(pgrep -f -x "sh $W/files/quick-start.sh" | head -n 1)
kill -TERM "$RUN"
wait_for 10 grep -q '^Salsa stopped' "$W/terminal" || fail "it didn't stop: $(cat "$W/terminal")"
RUN=""
rm -rf "$S"
touch "$FAKE_SYSTEMD/down"
quick none SALSA_SERVICE=on && fail "a service with no systemd"
says none "no systemd of yours answers here"
[[ ! -e $S ]] || fail "it made $S with no systemd"
quick wrong SALSA_SERVICE=yes && fail "SALSA_SERVICE=yes was taken"
rm "$FAKE_SYSTEMD/down"
quick noback SALSA_BACK=on && fail "it went back to nothing"
says noback "there is no Salsa to go back to"
[[ ! -e $S ]] || fail "it made $S to go back"

# On.
ends on "the service" SALSA_SERVICE=on
answers || fail "Salsa doesn't answer: $(cat "$W/on" "$S/salsa.log")"
says on "on http://localhost:$QUICK_PORT, as a service of yours"
says on "http://localhost:$QUICK_PORT/app/setup#code="
says on "systemctl --user stop salsa-quick-start"
says on "sudo loginctl enable-linger $(id -un)"
! grep -qv '^show-user ' "$W/loginctl.calls" || fail "loginctl was told: $(cat "$W/loginctl.calls")"
[[ $(stat -c %a "$S/salsa.log") == 600 && $(stat -c %a "$S/salsa-quick-start.service") == 600 ]] || fail "others can read it"
first=$(main_pid)
unit=$(sha256sum <"$S/salsa-quick-start.service")

# Again, with nothing said: updated.
echo yes >"$W/linger"
ends again "an update"
says again "It starts with this machine, and stays when you log out"
second=$(main_pid)
[[ $second != 0 && $second != "$first" ]] || fail "the update left the old one ($first, $second)"
[[ -s $S/salsa.log.1 ]] || fail "the log of the start before is gone"
[[ $(sha256sum <"$S/salsa-quick-start.service") == "$unit" ]] || fail "the unit changed: $(cat "$S/salsa-quick-start.service")"
answers || fail "updated, it doesn't answer"
# The log outgrows its limit, with the service running: this start's own lines go to salsa.log.1.
head -c 10100000 /dev/zero | tr '\0' 'x' >>"$S/salsa.log"
wait_for 20 eval '(( $(stat -c %s "$S/salsa.log") < 100000 ))' || fail "the log stays at $(stat -c %s "$S/salsa.log") bytes"
wait_for 5 grep -q "the log reached its 10 MB" "$S/salsa.log" || fail "it doesn't log on: $(cat "$S/salsa.log")"
(( $(stat -c %s "$S/salsa.log.1") > 10100000 )) || fail "what the log held is gone"
[[ $(stat -c %a "$S/salsa.log.1") == 600 && $(main_pid) == "$second" ]] && answers || fail "limiting the log touched more"
rm "$S/salsa.log.1"
# A download that fails touches nothing.
mv "$W/files/SHA256SUMS" "$W/files/away"
quick failed && fail "an update with no checksums went through"
mv "$W/files/away" "$W/files/SHA256SUMS"
[[ $(main_pid) == "$second" ]] && answers || fail "a failed update touched the service: $(cat "$W/failed")"
[[ ! -e $S/before ]] || fail "the same program again left a before/"

# Another program (this one with a byte after its end), then back, then on again.
cp "$S/bin/salsa" "$W/older"
mkdir "$W/other" && tar -xzf "$W"/files/salsa-linux-*.tar.gz -C "$W/other"
printf x >>"$W/other/salsa/bin/salsa"
tar -czf "$(echo "$W"/files/salsa-linux-*.tar.gz)" -C "$W/other" salsa
(cd "$W/files" && sha256sum salsa-linux-*.tar.gz >SHA256SUMS)
is_in() { cmp -s "$S/$1/salsa" "$2" || fail "$S/$1/salsa isn't $2: $(cat "$W/$3")"; }
ends newer "an update to another program"
says newer "kept in $S/before."
says newer "the quick start again, with SALSA_BACK=on"
is_in bin "$W/other/salsa/bin/salsa" newer
is_in before/bin "$W/older" newer
ends same "the same program again"
is_in before/bin "$W/older" same
mv "$W/files/SHA256SUMS" "$W/files/away"
ends goneback "going back" SALSA_BACK=on
mv "$W/files/away" "$W/files/SHA256SUMS"
is_in bin "$W/older" goneback
is_in before/bin "$W/other/salsa/bin/salsa" goneback
[[ -f $S/before/LICENSE && -d $S/before/lib && $(main_pid) != 0 ]] && answers || fail "gone back, it isn't whole: $(cat "$W/goneback")"

# A name, and back.
ends named "a name" SALSA_PUBLIC_URL="https://salsa.home.example:$QUICK_PORT"
says named "on https://salsa.home.example:$QUICK_PORT, as a service of yours, for every computer"
says named "renewed by itself, and nobody has to trust anything again, until"
says named "   $(date -u -d "$(openssl x509 -in "$S/tls/ca.pem" -noout -enddate | cut -d= -f2)" +%F)."
curl -sf --cacert "$S/tls/ca.pem" --connect-to "salsa.home.example:$QUICK_PORT:127.0.0.1:$QUICK_PORT" \
  "https://salsa.home.example:$QUICK_PORT/healthz" >/dev/null || fail "the name doesn't answer: $(tail -n 5 "$S/salsa.log")"
# A failed run back to localhost leaves the name served, and its certificate.
mv "$W/files/SHA256SUMS" "$W/files/away"
quick failed SALSA_PUBLIC_URL="http://localhost:$QUICK_PORT" && fail "a run with no checksums went through"
mv "$W/files/away" "$W/files/SHA256SUMS"
[[ -f $S/tls/cert.pem ]] && grep -q '^\[tls\]' "$S/salsa.toml" || fail "a failed run took the certificate away"
ends back "back to localhost" SALSA_PUBLIC_URL="http://localhost:$QUICK_PORT"
answers || fail "back on localhost, it doesn't answer"
[[ ! -e $S/tls ]] || fail "the certificate is still there"

# Stopped by its person, then a run: started. And one service for one SALSA_HOME.
sc stop salsa-quick-start
ends stopped "a run after a stop"
[[ $(main_pid) != 0 ]] && answers || fail "a run after a stop didn't start it"
quick second SALSA_SERVICE=on SALSA_HOME="$W/other home" SALSA_PORT="$(free_port)" && fail "two homes, one service"
says second "is already Salsa's from $S"

# Off: in the terminal again.
quick off SALSA_SERVICE=off &
wait_for 30 grep -q '^5. Give an agent' "$W/off" || fail "off: $(cat "$W/off")"
says off "The service salsa-quick-start is gone"
says off "on http://localhost:$QUICK_PORT, until Ctrl-C"
[[ $(main_pid) == 0 && ! -e $S/salsa-quick-start.service && ! -e $FAKE_SYSTEMD/enabled ]] || fail "the service is still there"
answers || fail "in the terminal again, it doesn't answer"
RUN=$(pgrep -f -x "sh $W/files/quick-start.sh" | head -n 1)
kill -TERM "$RUN"
wait_for 10 grep -q '^Salsa stopped' "$W/off" || fail "it didn't stop: $(cat "$W/off")"
RUN=""

# A first start that keeps a backup of a large store: its lines are shown, and the run waits for as
# long as they go on, not 60 s. By a program that says them for 20 s before it is Salsa, and a sleep
# of 0.01 s for the script's 0.1, whose 600 are then over in less than that (in the terminal, where
# asking whether Salsa runs costs next to nothing).
cat >"$W/other/salsa/bin/salsa" <<SLOW
#!/usr/bin/env bash
if [[ \$1 == serve ]]; then
  echo "2026-01-01T00:00:00Z  INFO salsa: keeping a backup of the store (2000 MB) at schema version 1 before it moves" >&2
  for ((i = 1; i <= 20; i++)); do
    $(type -P sleep) 1
    echo "2026-01-01T00:00:00Z  INFO salsa: the backup of the store: \$((i * 100)) of 2000 MB copied" >&2
  done
fi
exec $(printf %q "$SALSA_BIN") "\$@"
SLOW
tar -czf "$(echo "$W"/files/salsa-linux-*.tar.gz)" -C "$W/other" salsa
(cd "$W/files" && sha256sum salsa-linux-*.tar.gz >SHA256SUMS)
printf '#!/bin/sh\nexec %q 0.01\n' "$(type -P sleep)" >"$W/bin/sleep"
chmod +x "$W/bin/sleep"
quick slow SALSA_SERVICE=off &
wait_for 60 grep -q '^5. Give an agent\|^quick start: ' "$W/slow" || fail "a start that keeps a backup first: $(cat "$W/slow")"
rm "$W/bin/sleep"
says slow "keeping a backup of the store (2000 MB) at schema version 1 before it moves"
says slow "the backup of the store: 1000 of 2000 MB copied"
says slow "on http://localhost:$QUICK_PORT, until Ctrl-C"
answers || fail "after its backup, it doesn't answer"
RUN=$(pgrep -f -x "sh $W/files/quick-start.sh" | head -n 1)
kill -TERM "$RUN"
wait_for 10 grep -q '^Salsa stopped' "$W/slow" || fail "it didn't stop: $(cat "$W/slow")"
RUN=""

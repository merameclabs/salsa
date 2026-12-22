#!/usr/bin/env bash
# Gate 15: where secrets may be. At RUST_LOG=debug, with a prompted terminal session, password
# sessions of both kinds and a sudo job, no password, sudo secret or answer is:
# - in a line of the server's log (every process's), or its stdout;
# - in the authsshd's logs, or the test sshd's directory (but the fake sudo's own password file);
# - in a file of the state directory outside keys/vault/, salsa.db included;
# - in any API response, CLI output or probe output;
# - in the arguments or the environment of a process of the server's tree that can be read.
# The vault's files do hold them, as a check that the values were looked for.
set -euo pipefail
source "$REPO_ROOT/checks/15-keyboard-interactive-and-vault/lib.sh"
trap cleanup14 EXIT
export RUST_LOG=debug
FAKE=$REPO_ROOT/checks/07-files-and-sudo/fake-sudo.sh

for v in pw code pin sudo; do new_value "$W/$v"; done
IFS= read -r CODE <"$W/code"
IFS= read -r PIN <"$W/pin"
jq -n --rawfile pw "$W/pw" --rawfile code "$W/code" --rawfile pin "$W/pin" '
  def v: rtrimstr("\n");
  {accounts: [
    {user: "pw", methods: ["password"], password: ($pw | v)},
    {user: "otp", methods: ["keyboard-interactive"],
     rounds: [{prompts: [{prompt: "Code: ", echo: true, answer: ($code | v)},
                         {prompt: "PIN: ", echo: false, answer: ($pin | v)}]}]}
  ]}' >"$W/accounts.json"
auth_up H "$W/accounts.json"
sshd_start
sshd_allow dev-ssh
FAKE_DIR=$SSHD_DIR/home/.fake-sudo
mkdir -p "$FAKE_DIR"
printf 'quick\n' >"$FAKE_DIR/mode"
cp "$W/sudo" "$FAKE_DIR/password"
{
  atable pw-ssh H pw 'password_ref = "pw-secret"'
  atable kbd-otp H otp
  printf '[[target]]\nname = "dev-ssh"\nkind = "ssh"\nhost = "127.0.0.1"\nport = %s\nuser = "%s"\nhost_key_sha256 = "%s"\nsudo_path = "%s"\n\n' \
    "$SSHD_PORT" "$SSHD_USER" "$SSHD_HOSTKEY" "$FAKE"
} >"$W/dev.toml"
devserve "$W/dev" "$W/dev.toml"
vset set-pw "$STATE" pw-secret "$W/pw" --target pw-ssh
want_rc set-pw 0
vset set-sudo "$STATE" dev-sudo "$W/sudo" --target dev-ssh
want_rc set-sudo 0

# A session held open while the server's processes are read.
pt hold --target pw-ssh --open-then-close --hold-ms 8000 &
hold=$!
answers "$W/otp.ans" "$CODE,$PIN"
pt otp --target kbd-otp --answers "$W/otp.ans" --prompts-out "$W/otp.trace"
want_pt otp 0
pt term --target pw-ssh
want_pt term 0
acli exec "$AF" exec pw-ssh -- echo exec-ok
want_rc exec 0
acli sudo "$AF" exec --json --sudo --sudo-secret-ref dev-sudo --no-login dev-ssh -- 'echo sudo-ok'
want_rc sudo 0
jq -e '.exit_code == 0' "$W/sudo.out" >/dev/null || fail "the sudo job: $(head -c 300 "$W/sudo.out")"
rest open POST /sessions '{"target":"pw-ssh"}'
[[ $HTTP_STATUS == 201 ]] || fail "POST /sessions pw-ssh: HTTP $HTTP_STATUS"

# The arguments and environments of the server's processes that can be read (the keys process and
# the adapters aren't dumpable).
procs=$SALSA_PID
for p in $(pgrep -P "$SALSA_PID" || true); do procs+=" $p"; done
read_any=0
for p in $procs; do
  for f in cmdline environ; do
    if tr '\0' '\n' <"/proc/$p/$f" >"$W/proc-$p-$f.txt" 2>/dev/null; then
      read_any=1
    else
      rm -f "$W/proc-$p-$f.txt"
    fi
  done
done
((read_any)) || fail "no process of the server's tree could be read"
no_values "$W"/proc-*.txt
wait "$hold" || true
jq -e '.closed == "client_closed"' "$W/hold.out" >/dev/null 2>&1 ||
  fail "the held session: $(cat "$W/hold.out" "$W/hold.err" 2>/dev/null | head -c 400)"
salsa_stop || fail "salsa serve didn't stop cleanly"

grep -q 'DEBUG' "$LOG_FILE" || fail "the log has no DEBUG lines, so RUST_LOG=debug didn't apply"
log_has 'auth answer relayed' || fail "no 'auth answer relayed' line: the prompt wasn't relayed"
log_has 'secrets released' 'target="?dev-ssh"?( |$)' || fail "no 'secrets released' line for dev-ssh"
no_values "$LOG_FILE" "$STATE/stdout" "$W"/*.out "$W"/*.err "$W"/*.trace "$W"/*.body \
  "$(aj H auth_log)" "$(aj H log_file)"
mapfile -t files < <(find "$STATE" -path "$STATE/keys/vault" -prune -o -type f -print)
((${#files[@]} > 0)) || fail "the state directory has no files"
no_values "${files[@]}"
mapfile -t files < <(find "$SSHD_DIR" -path "$FAKE_DIR" -prune -o -type f -print)
no_values "${files[@]}"
# The values were there to find: the vault holds the password and the sudo secret.
for f in pw-secret dev-sudo; do
  grep -qF -f "$VALUES" "$STATE/keys/vault/$f.json" || fail "keys/vault/$f.json doesn't hold its value"
done
echo ok

#!/usr/bin/env bash
# Gate 10: the inventory's CLIs, black-box.
# - `salsa target add|remove|list` and `salsa user grant|revoke|list`: their output lines, JSON
#   shapes, validation (exit 1, naming the flag, writing nothing), duplicates and --replace.
# - The store's modes, and a newer schema version refused.
# - Dev provisioning: CLI targets kept, stale config targets dropped.
# - A CLI change reaches a running server without a restart.
set -euo pipefail
source "$REPO_ROOT/checks/10-identity/lib.sh"
trap login_cleanup EXIT

PIN="SHA256:R5rP/6FhSz8C0UPf7ZfNM2/KxLPVSQBgzSlJvvO4kIg"
base=(--host 10.9.8.7 --port 22 --user alice --host-key "$PIN")

listed() { # the target names `salsa target list --json` shows, as a compact JSON array
  tcli list target list --json
  want_rc list 0
  jq -c '[.targets[].name]' "$W/list.out"
}

# A fresh state directory: the CLI creates it 0700, and salsa.db 0600.
[[ ! -e $STATE ]] || fail "$STATE exists already"
tcli add-a target add a "${base[@]}"
want_rc add-a 0
[[ $(cat "$W/add-a.out") == "added target a" ]] || fail "add printed '$(cat "$W/add-a.out")'"
[[ $(stat -c %a "$STATE") == 700 ]] || fail "the new state directory has mode $(stat -c %a "$STATE"), want 700"
[[ $(stat -c %a "$STATE/salsa.db") == 600 ]] || fail "salsa.db has mode $(stat -c %a "$STATE/salsa.db"), want 600"
for f in "$STATE/salsa.db-wal" "$STATE/salsa.db-shm"; do
  if [[ -e $f ]]; then [[ $(stat -c %a "$f") == 600 ]] || fail "$f has mode $(stat -c %a "$f"), want 600"; fi
done

# The JSON shape, with the defaults.
tcli list target list --json
want_rc list 0
# No key file; the principal a/alice and an unset host_ca instead. An unset password_ref. No tags.
# No certificate pin (cert_sha256, an rdp target's). No clipboard policy (clipboard and
# clipboard_max_bytes, a desktop target's). No rdp login fields (auth, kdc, kdc_cert_sha256, realm,
# spn_host, credentials, logon). No WebSocket url or headers, and no sandbox owner or expiry (null
# for a target the CLI adds). No sound setting (audio, an rdp target's).
jq -e --arg pin "$PIN" '(keys == ["targets"]) and (.targets | length == 1) and (.targets[0] == {
    name: "a", kind: "ssh", host: "10.9.8.7", port: 22, user: "alice", principal: "a/alice",
    host_key_sha256: $pin, host_ca: null, cert_sha256: null, max_sessions: 10, sudo_path: "/usr/bin/sudo", password_ref: null,
    osc52: "deny", osc8_schemes: ["http", "https"], roles: [], tags: [], source: "cli",
    clipboard: null, clipboard_max_bytes: null, audio: null,
    auth: null, kdc: null, kdc_cert_sha256: null, realm: null, spn_host: null, credentials: null, logon: null,
    url: null, headers: null, owner: null, expires_at: null})' "$W/list.out" >/dev/null ||
  fail "target list --json: $(cat "$W/list.out")"
tcli list-text target list
want_rc list-text 0
grep -q '^a\b' "$W/list-text.out" || fail "target list doesn't show a: $(cat "$W/list-text.out")"

# Every field, and roles sorted.
tcli add-b target add b --host db.example --port 2222 --user bob \
  --host-key "$PIN" --max-sessions 4 --sudo-path /opt/sudo --osc52 allow-write \
  --osc8-scheme https --osc8-scheme ssh --role ops --role dev
want_rc add-b 0
tcli list target list --json
jq -e '.targets | map(.name) == ["a", "b"] and (.[1] | .port == 2222 and .max_sessions == 4
    and .sudo_path == "/opt/sudo" and .osc52 == "allow-write" and .osc8_schemes == ["https", "ssh"]
    and .roles == ["dev", "ops"] and .principal == "b/bob")' "$W/list.out" >/dev/null ||
  fail "target b as listed: $(cat "$W/list.out")"

# Validation: exit 1, `salsa target: …` naming the flag, and nothing written.
before=$(listed)
# NAME EXPECTED-TEXT ARGS...
bad() {
  local name=$1 want=$2
  shift 2
  tcli "bad-$name" target add "$@"
  want_rc "bad-$name" 1
  grep -q '^salsa target: ' "$W/bad-$name.err" || fail "$name: stderr doesn't start 'salsa target: ': $(cat "$W/bad-$name.err")"
  grep -qF -- "$want" "$W/bad-$name.err" || fail "$name: the message doesn't name $want: $(cat "$W/bad-$name.err")"
  [[ $(listed) == "$before" ]] || fail "$name: a refused add changed the inventory"
}
bad name 'Bad_Name' Bad_Name "${base[@]}"
bad port --port c --host h --port 0 --user u --host-key "$PIN"
bad host --host c --host '' --port 22 --user u --host-key "$PIN"
bad user --user c --host h --port 22 --user '' --host-key "$PIN"
bad pin --host-key c --host h --port 22 --user u --host-key SHA256:short
bad sessions-low --max-sessions c "${base[@]}" --max-sessions 1
bad sessions-high --max-sessions c "${base[@]}" --max-sessions 257
bad sudo --sudo-path c "${base[@]}" --sudo-path sudo
bad scheme-js --osc8-scheme c "${base[@]}" --osc8-scheme javascript
bad scheme-case --osc8-scheme c "${base[@]}" --osc8-scheme HTTP
schemes=()
for i in $(seq 17); do schemes+=(--osc8-scheme "s$i"); done
bad schemes --osc8-scheme c "${base[@]}" "${schemes[@]}"
bad role --role c "${base[@]}" --role Bad_Role
tcli bad-osc52 target add c "${base[@]}" --osc52 allow
[[ $RC != 0 ]] || fail "--osc52 allow was accepted"
[[ $(listed) == "$before" ]] || fail "a refused --osc52 changed the inventory"

# Duplicates, --replace and remove.
tcli dup target add a "${base[@]}"
want_rc dup 1
if ! grep -qF 'exists' "$W/dup.err" || ! grep -qF -- '--replace' "$W/dup.err"; then
  fail "duplicate add: $(cat "$W/dup.err")"
fi
tcli replace target add a --host 10.9.8.8 --port 23 --user carol --host-key "$PIN" --role lab --replace
want_rc replace 0
[[ $(cat "$W/replace.out") == "replaced target a" ]] || fail "--replace printed '$(cat "$W/replace.out")'"
tcli list target list --json
jq -e '.targets[0] | .host == "10.9.8.8" and .port == 23 and .user == "carol" and .roles == ["lab"]' \
  "$W/list.out" >/dev/null || fail "after --replace: $(cat "$W/list.out")"
tcli replace-new target add n "${base[@]}" --replace
want_rc replace-new 0
[[ $(cat "$W/replace-new.out") == "added target n" ]] || fail "--replace of a new name printed '$(cat "$W/replace-new.out")'"
tcli rm-unknown target remove nope
want_rc rm-unknown 1
grep -qF 'no target named nope' "$W/rm-unknown.err" || fail "remove of an unknown target: $(cat "$W/rm-unknown.err")"
tcli rm-n target remove n
want_rc rm-n 0
[[ $(cat "$W/rm-n.out") == "removed target n" ]] || fail "remove printed '$(cat "$W/rm-n.out")'"
[[ $(listed) == '["a","b"]' ]] || fail "after remove: $(listed)"

# salsa user: emails lowercased, idempotent grants and revokes, the JSON shape.
tcli grant user grant Alice@Example.Test ops dev
want_rc grant 0
[[ $(cat "$W/grant.out") == $'granted ops to alice@example.test\ngranted dev to alice@example.test' ]] ||
  fail "grant printed: $(cat "$W/grant.out")"
tcli grant-again user grant alice@example.test ops
want_rc grant-again 0
tcli revoke user revoke alice@example.test dev
want_rc revoke 0
[[ $(cat "$W/revoke.out") == "revoked dev from alice@example.test" ]] || fail "revoke printed: $(cat "$W/revoke.out")"
tcli revoke-again user revoke alice@example.test dev
want_rc revoke-again 0
tcli users user list --json
want_rc users 0
jq -e '(keys == ["grants", "users"]) and .users == [] and .grants == [{email: "alice@example.test", role: "ops"}]' \
  "$W/users.out" >/dev/null || fail "user list --json: $(cat "$W/users.out")"
long="$(printf 'x%.0s' $(seq 250))@e.st"
for email in noat 'a@b@c' 'with space@example.test' "$long"; do
  tcli bad-email user grant "$email" ops
  want_rc bad-email 1
done
tcli bad-grant-role user grant bob@example.test Bad_Role
want_rc bad-grant-role 1

# A newer schema version is refused, with its number.
cp -r "$STATE" "$W/newer"
# (As a newer salsa moves one that takes its own version alone: application_id is the oldest version
# a store takes; one that takes this salsa's runs on it.)
python3 -I -c 'import sqlite3, sys; c = sqlite3.connect(sys.argv[1]); c.execute("PRAGMA user_version = 99"); c.execute("PRAGMA application_id = 99"); c.commit()' \
  "$W/newer/salsa.db"
RC=0
SALSA_STATE_DIR=$W/newer "$SALSA_BIN" target list >"$W/newer.out" 2>"$W/newer.err" </dev/null || RC=$?
[[ $RC == 1 ]] || fail "a schema version 99 store: target list exited $RC, want 1"
grep -qF 'schema version 99' "$W/newer.err" || fail "the newer-schema message: $(cat "$W/newer.err")"

# Dev provisioning, in a state directory with a CLI target: the config's targets are upserted,
# the CLI target kept, and a target the config stops listing is dropped.
STATE=$W/dev-state
tcli cli-target target add keep "${base[@]}" --role ops
want_rc cli-target 0
for t in p1 p2; do
  printf '[[target]]\nname = "%s"\nkind = "ssh"\nhost = "127.0.0.1"\nport = 22\nuser = "u"\nhost_key_sha256 = "%s"\n\n' "$t" "$PIN"
done >"$W/dev.toml"
printf '[terminal]\nosc52 = "allow-write"\n\n' | cat - "$W/dev.toml" >"$W/dev2.toml"
dev_start "$W/dev2.toml"
log_has 'provisioned targets from the config' || fail "no 'provisioned targets from the config' log line"
tcli dev-list target list --json
jq -e '[.targets[] | {name, source}] == [{name: "keep", source: "cli"}, {name: "p1", source: "config"},
    {name: "p2", source: "config"}] and ([.targets[] | select(.source == "config") | .osc52] == ["allow-write", "allow-write"])' \
  "$W/dev-list.out" >/dev/null || fail "after dev provisioning: $(cat "$W/dev-list.out")"
BASE=$SALSA_URL req GET /api/v1/targets
[[ $HTTP_STATUS == 200 ]] || fail "dev mode's target_list answered $HTTP_STATUS"
jq -e '[.items[].name] == ["keep", "p1", "p2"] and .next_cursor == null' "$RESP" >/dev/null || fail "dev mode's target_list: $(head -c 300 "$RESP")"

# A CLI change reaches the running server, with no restart.
tcli live target add live "${base[@]}"
want_rc live 0
BASE=$SALSA_URL req GET /api/v1/targets
jq -e '[.items[].name] == ["keep", "live", "p1", "p2"] and .next_cursor == null' "$RESP" >/dev/null ||
  fail "a target added while the server runs isn't listed: $(head -c 300 "$RESP")"
tcli unlive target remove live
want_rc unlive 0
BASE=$SALSA_URL req GET /api/v1/targets
jq -e '[.items[].name] == ["keep", "p1", "p2"] and .next_cursor == null' "$RESP" >/dev/null ||
  fail "a target removed while the server runs is still listed: $(head -c 300 "$RESP")"
salsa_stop || fail "salsa serve --dev didn't stop cleanly"

head -n 8 "$W/dev.toml" >"$W/dev3.toml" # p1 only
dev_start "$W/dev3.toml"
tcli dev-list target list --json
jq -e '[.targets[].name] == ["keep", "p1"]' "$W/dev-list.out" >/dev/null ||
  fail "after provisioning p1 only: $(cat "$W/dev-list.out")"
salsa_stop || fail "salsa serve --dev didn't stop cleanly"
echo ok

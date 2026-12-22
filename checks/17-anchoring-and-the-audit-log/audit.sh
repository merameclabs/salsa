#!/usr/bin/env bash
# Gate 17: the audit log, black-box.
# - The store is at the build's schema version, with the audit table; anchor.py's own check of the
#   chain (the keys, compact JSON, prev, the hash).
# - --dev: a terminal session's session.opened and session.closed (exit), in that order;
#   recording.played through the API; recording.exported by cli:UID, in both formats; an agent
#   session's pair (closed); a session still open at SIGTERM closed with shutdown. Each entry has its
#   exact actor and detail.
# - The CLIs: targets (added, replaced, removed), grants, revokes, principals and secrets, each with
#   its exact detail; no entry for a refused change; no secret's value anywhere in salsa.db.
# - Login mode: the setup's CLI entries, alice's session by her user id, and carol's playback by hers.
# - `salsa audit list --json`'s shape, oldest first, and --limit; its table; `salsa audit verify`
#   anchored through the newest entry.
# - With salsa serve stopped: an entry edited, an entry rewritten with every later hash fixed, and
#   the newest entries cut each make `salsa audit verify` (and `salsa anchor verify`) exit 1, naming
#   the entry or the anchor; restored, both pass.
set -euo pipefail
source "$REPO_ROOT/checks/17-anchoring-and-the-audit-log/lib.sh"
trap cleanup17 EXIT
# The store's version as the build knows it: tools/checks/schema_version.py reads it from
# store.rs, so a new version is no edit here.
STORE_VERSION=$(python3 -I "$REPO_ROOT/tools/checks/schema_version.py")
export STORE_VERSION

UIDN=$(id -u)
CLI="cli:$UIDN"
db() { echo "${STATE:?}/salsa.db"; }
entries() { anc audit-entries "$(db)"; }
# entry_where FILTER: the newest entry matching the jq FILTER, compact, waiting up to 5 s for one (the
# edge appends through a queue).
entry_where() {
  local e t0
  t0=$(mono_ms)
  while :; do
    e=$(entries | jq -c "select($1)" | tail -n 1)
    if [[ -n $e ]]; then
      echo "$e"
      return 0
    fi
    (($(mono_since "$t0") < 5000)) || return 1
    sleep 0.1
  done
}
# want_entry ACTION SUBJECT ACTOR DETAIL: the newest ACTION entry about SUBJECT has that actor and detail.
want_entry() {
  local e
  e=$(entry_where ".action == \"$1\" and .subject == \"$2\"") || fail "no $1 entry for $2: $(entries | tail -n 4)"
  jq -e --arg actor "$3" --argjson d "$4" '.actor == $actor and .detail == $d
      and (.at | test("^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z$"))' <<<"$e" >/dev/null ||
    fail "the $1 entry for $2 is $e; want the actor $3 and the detail $4"
}
count() { entries | wc -l; }

# --- --dev ----------------------------------------------------------------------------------------
rec_serve aud
CFG=$W/aud.toml
python3 -I - "$(db)" <<'PY' || fail "the store's schema"
import os
import sqlite3
import sys

c = sqlite3.connect(f"file:{sys.argv[1]}?mode=ro", uri=True)
v = c.execute("PRAGMA user_version").fetchone()[0]
cols = [r[1] for r in c.execute("PRAGMA table_info(audit)")]
# The versions after 6, to the build's, add tables; audit's columns stay.
want = int(os.environ["STORE_VERSION"])
if v != want or cols != ["seq", "entry", "hash"]:
    sys.exit(f"user_version {v} and audit's columns {cols}; want {want} and seq, entry, hash")
PY

# A terminal session, played and exported.
term_run t1 '{"wait_prompt": true}' "$(ty "printf 'AUD-%s\n' OK")" "$(waitfor AUD-OK)" "$(ty exit)" '{"wait_closed": true}'
T1=$(sid_of t1)
want_entry session.opened "$T1" dev "$(jq -nc --arg u "$SSHD_USER" '{kind: "terminal", target: "dev-ssh", ssh_user: $u, handle: null}')"
want_entry session.closed "$T1" dev '{"kind": "terminal", "reason": "exit"}'
entries | jq -s -e --arg s "$T1" '[.[] | select(.subject == $s) | .action] == ["session.opened", "session.closed"]' \
  >/dev/null || fail "$T1's entries aren't one opened, then one closed: $(entries | grep -F "$T1")"
complete() {
  rcli v verify "$T1" --json
  [[ $RC == 0 ]] && jq -e '.state == "complete"' "$W/v.out" >/dev/null
}
until_ok 10 complete || fail "$T1's recording isn't complete: $(cat "$W/v.out" "$W/v.err")"
req GET "/api/v1/recordings/$T1/cast"
[[ $HTTP_STATUS == 200 ]] || fail "the cast of $T1 answered $HTTP_STATUS"
want_entry recording.played "$T1" dev '{"format": "cast"}'
rcli ex1 export "$T1"
want_rcli ex1 0
want_entry recording.exported "$T1" "$CLI" '{"format": "cast"}'
rcli ex2 export "$T1" --format jsonl
want_rcli ex2 0
want_entry recording.exported "$T1" "$CLI" '{"format": "jsonl"}'

# An agent session, opened and closed through the API.
rest ao POST /sessions '{"target": "dev-ssh"}'
[[ $HTTP_STATUS == 201 ]] || fail "opening an agent session answered $HTTP_STATUS: $(head -c 300 "$W/ao.body")"
HANDLE=$(jq -er .handle "$W/ao.body")
rest ac DELETE "/sessions/$HANDLE"
[[ $HTTP_STATUS == 204 ]] || fail "closing the agent session answered $HTTP_STATUS"
e=$(entry_where ".action == \"session.opened\" and .detail.handle == \"$HANDLE\"") ||
  fail "no session.opened entry for the agent session $HANDLE"
ASID=$(jq -r .subject <<<"$e")
want_entry session.opened "$ASID" dev "$(jq -nc --arg u "$SSHD_USER" --arg h "$HANDLE" '{kind: "agent", target: "dev-ssh", ssh_user: $u, handle: $h}')"
want_entry session.closed "$ASID" dev '{"kind": "agent", "reason": "closed"}'

# A session still open when salsa serve stops.
term_bg t2 '{"wait_prompt": true}' '{"sleep_ms": 60000}'
T2=$SID
entry_where ".action == \"session.opened\" and .subject == \"$T2\"" >/dev/null || fail "no session.opened entry for $T2"
salsa_stop || fail "salsa serve didn't stop within 2 s of SIGTERM"
want_entry session.closed "$T2" dev '{"kind": "terminal", "reason": "shutdown"}'
devserve "$STATE" "$CFG"

# The CLIs' changes, each with its entry; none for a refused change.
tcli ta target add x-ssh --host 127.0.0.1 --port 2222 --user xuser --host-key "$WRONG_PIN" --role ops --role lab
want_rc ta 0
want_entry target.added x-ssh "$CLI" '{"replaced": false, "host": "127.0.0.1", "port": 2222, "user": "xuser", "roles": ["lab", "ops"], "tags": []}'
tcli tr target add x-ssh --host 127.0.0.2 --port 2223 --user xuser --host-key "$WRONG_PIN" --role ops --replace
want_rc tr 0
want_entry target.added x-ssh "$CLI" '{"replaced": true, "host": "127.0.0.2", "port": 2223, "user": "xuser", "roles": ["ops"], "tags": []}'
tcli tx target remove x-ssh
want_rc tx 0
want_entry target.removed x-ssh "$CLI" '{}'
tcli ug user grant pat@example.test ops lab ops
want_rc ug 0
want_entry role.granted pat@example.test "$CLI" '{"roles": ["lab", "ops"]}'
tcli ur user revoke pat@example.test lab
want_rc ur 0
want_entry role.revoked pat@example.test "$CLI" '{"roles": ["lab"]}'
tcli kg principal keygen "$W/ci.pem"
want_rc kg 0
cp "$W/kg.out" "$W/ci.jwk"
tcli pa principal add ci-bot --jwk "$W/ci.jwk" --role ops
want_rc pa 0
tcli pl principal list --json
want_rc pl 0
SPID=$(jq -er '.principals[] | select(.name == "ci-bot") | .id' "$W/pl.out")
JKT=$(jq -er '.principals[] | select(.name == "ci-bot") | .jkt' "$W/pl.out")
want_entry principal.added "$SPID" "$CLI" "$(jq -nc --arg j "$JKT" '{name: "ci-bot", roles: ["ops"], jkt: $j}')"
tcli pr principal remove ci-bot
want_rc pr 0
want_entry principal.removed "$SPID" "$CLI" '{"name": "ci-bot"}'
new_value "$W/sec1"
vset ss1 "$STATE" ci-secret "$W/sec1" --target lab-ssh --target dev-ssh
[[ $RC == 0 ]] || fail "salsa secret set exited $RC: $(cat "$W/ss1.err")"
want_entry secret.set ci-secret "$CLI" '{"targets": ["dev-ssh", "lab-ssh"], "replaced": false}'
new_value "$W/sec2"
vset ss2 "$STATE" ci-secret "$W/sec2" --target dev-ssh --replace
[[ $RC == 0 ]] || fail "salsa secret set --replace exited $RC: $(cat "$W/ss2.err")"
want_entry secret.set ci-secret "$CLI" '{"targets": ["dev-ssh"], "replaced": true}'
tcli sr secret remove ci-secret
want_rc sr 0
want_entry secret.removed ci-secret "$CLI" '{}'
n=$(count)
tcli bad1 target add 'Bad Name' --host 127.0.0.1 --port 22 --user u --host-key "$WRONG_PIN"
[[ $RC != 0 ]] || fail "a bad target name was accepted"
tcli bad2 target remove no-such-target
[[ $RC != 0 ]] || fail "removing a target that doesn't exist succeeded"
tcli bad3 principal remove no-such-principal
[[ $RC != 0 ]] || fail "removing a principal that doesn't exist succeeded"
[[ $(count) == "$n" ]] || fail "a refused change appended an entry: $(entries | tail -n 2)"
no_values "$STATE/salsa.db" "$STATE/salsa.db-wal" "$STATE/anchors"
anc audit-check "$(db)" >"$W/ac.json" || fail "anchor.py rejects the audit log"
salsa_stop || fail "salsa serve didn't stop cleanly"

# --- login mode -----------------------------------------------------------------------------------
PORT=$(held_port)
PUBLIC=https://localhost:$PORT
BASE=""
STATE=$W/login
idp_start
# [admin] step_up = false (step-up off: the IdP's sign-in isn't a passkey, and seeing someone else's screen needs one; step-up is the Rust tests' and app-step-up-seen.spec.ts's).
login_config "$W/login.toml" "$(printf '[recording]\nauditor_role = "audit"\n\n[admin]\nstep_up = false')"
add_target dev-ssh ops
for g in "alice ops" "carol audit"; do
  read -r who role <<<"$g"
  tcli "grant-$who" user grant "$who@example.test" "$role"
  want_rc "grant-$who" 0
done
want_entry target.added dev-ssh "$CLI" "$(jq -nc --arg u "$SSHD_USER" --argjson p "$SSHD_PORT" \
  '{replaced: false, host: "127.0.0.1", port: $p, user: $u, roles: ["ops"], tags: []}')"
want_entry role.granted carol@example.test "$CLI" '{"roles": ["audit"]}'
login_start "$W/login.toml"
for who in alice carol; do sign_in "$W/$who.jar" "$who@example.test"; done
probe "$W/alice.jar" --target dev-ssh --cmd "printf 'ALICE-%s\n' OK" --dump-diffs "$W/alice.diffs" >"$W/alice.probe" ||
  fail "alice's session failed: $(cat "$W/alice.probe")"
tcli ul user list --json
want_rc ul 0
ALICE=$(jq -er '.users[] | select(.email == "alice@example.test") | .id' "$W/ul.out")
CAROL=$(jq -er '.users[] | select(.email == "carol@example.test") | .id' "$W/ul.out")
e=$(entry_where ".action == \"session.closed\" and .actor == \"$ALICE\"") || fail "no session.closed entry by alice ($ALICE)"
LSID=$(jq -r .subject <<<"$e")
want_entry session.opened "$LSID" "$ALICE" "$(jq -nc --arg u "$SSHD_USER" '{kind: "terminal", target: "dev-ssh", ssh_user: $u, handle: null}')"
plays() {
  req GET "/api/v1/recordings/$LSID/cast" -b "$W/carol.jar" -H 'Sec-Fetch-Site: same-origin'
  [[ $HTTP_STATUS == 200 ]]
}
until_ok 10 plays || fail "carol can't play alice's recording: $HTTP_STATUS $(head -c 300 "$RESP")"
want_entry recording.played "$LSID" "$CAROL" '{"format": "cast"}'

# list and verify.
tcli al audit list --json
want_rc al 0
jq -e '(keys == ["entries"]) and (.entries | length >= 6)
    and all(.entries[]; keys_unsorted == ["seq", "at", "actor", "action", "subject", "detail"])
    and ([.entries[].seq] | . == sort and .[0] == 1)' "$W/al.out" >/dev/null ||
  fail "salsa audit list --json printed $(head -c 600 "$W/al.out")"
last=$(jq '.entries[-1].seq' "$W/al.out")
tcli al2 audit list --limit 2 --json
want_rc al2 0
jq -e --argjson l "$last" '[.entries[].seq] == [$l - 1, $l]' "$W/al2.out" >/dev/null ||
  fail "salsa audit list --limit 2 --json printed $(cat "$W/al2.out")"
tcli alt audit list
want_rc alt 0
head -n 1 "$W/alt.out" | grep -qE '^SEQ +AT +ACTOR +ACTION +SUBJECT +DETAIL' ||
  fail "salsa audit list's table has no header: $(head -n 2 "$W/alt.out")"
anchored_through() {
  tcli av audit verify --json
  [[ $RC == 0 ]] && jq -e '.ok == true and .anchored_seq == .last_seq and (.anchor | type == "number")
      and .error == null' "$W/av.out" >/dev/null
}
until_ok 8 anchored_through || fail "the audit log isn't anchored through its newest entry: $(cat "$W/av.out" "$W/av.err")"
tcli avt audit verify
want_rc avt 0
grep -qxE "audit entries 1–[0-9]+: ok; anchored through entry [0-9]+ \(anchor [0-9]+\)" "$W/avt.out" ||
  fail "salsa audit verify printed $(cat "$W/avt.out")"

# Edited after the fact, with salsa serve stopped.
salsa_stop || fail "salsa serve didn't stop cleanly"
anc db-copy "$(db)" "$W/audit.bak"
anc audit-tamper "$(db)" edit 2
tcli e1 audit verify
want_rc e1 1
grep -qE "^salsa audit: audit entry 2: " "$W/e1.err" || fail "an edited entry: $(cat "$W/e1.err")"
tcli e1a anchor verify
want_rc e1a 1
grep -qF 'audit entry 2' "$W/e1a.err" || fail "anchor verify of an edited entry: $(cat "$W/e1a.err")"
anc db-copy "$W/audit.bak" "$(db)"
anc audit-tamper "$(db)" rewrite 2
anc audit-check "$(db)" >/dev/null || fail "anchor.py's rewrite should leave a consistent chain"
tcli e2 audit verify
want_rc e2 1
grep -qE "audit entry [0-9]+ isn't the one anchor [0-9]+ holds" "$W/e2.err" || fail "a rewritten chain: $(cat "$W/e2.err")"
anc db-copy "$W/audit.bak" "$(db)"
anc audit-tamper "$(db)" cut 1
tcli e3 audit verify
want_rc e3 1
grep -qE "the audit log ends at entry 1, but anchor [0-9]+ holds entry [0-9]+" "$W/e3.err" || fail "a cut log: $(cat "$W/e3.err")"
anc db-copy "$W/audit.bak" "$(db)"
tcli ok audit verify
want_rc ok 0
tcli oka anchor verify
want_rc oka 0
echo "ok: sessions, playback and CLI changes audited with their details; edits, rewrites and cuts caught"

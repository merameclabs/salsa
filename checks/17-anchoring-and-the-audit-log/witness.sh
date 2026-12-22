#!/usr/bin/env bash
# Gate 17: witnesses, black-box, with a file witness and a webhook witness (witness.py, HTTPS on
# loopback, trusted through ca_file):
# - both get every anchor, in order; the webhook's requests are application/json;
# - the webhook down (503) for about 40 s: a fail_closed session (freeze_after_s = 5) runs a command
#   that prints for 40 s, then another; it is never frozen, gets no recording notice and ends with
#   exit. Meanwhile `salsa anchor status` shows the webhook 30 s or more behind, with its error, and
#   the file witness current; `witness behind` is logged;
# - back up: within 35 s the webhook has every anchor, in order, its lag is 0, and `witness caught up`
#   is logged;
# - a restart resumes both where they were, with at most one identical repeat; a witness added later
#   gets every anchor from 1;
# - with no witness: `no witness: anchors stay on this node`;
# - [[witness]]'s errors name the table and the key; a ca_file that doesn't exist stops salsa serve.
set -euo pipefail
source "$REPO_ROOT/checks/17-anchoring-and-the-audit-log/lib.sh"
trap cleanup17 EXIT

witness_up hook
HF=$HOOK_DIR/anchors.jsonl
WF=$W/wit/anchors.jsonl
mkdir -p "$W/wit"
rec_serve wit "$(printf '[recording]\nmode = "fail_closed"\nfreeze_after_s = 5\n\n'; wfile local-file "$WF"; whook hook "$HOOK_URL" "$HOOK_CA")"
CFG=$W/wit.toml
# same_as NAME FILE: FILE holds every anchor of the log, in order; anchor.py's JSON in $W/NAME.same.
same_as() { anc same "$(alog)" "$2" --all >"$W/$1.same" 2>"$W/$1.same.err"; }

# Both witnesses get every anchor.
term_run s1 '{"wait_prompt": true}' "$(ty "printf 'W-%s\n' ONE")" "$(waitfor W-ONE)" "$(ty exit)" '{"wait_closed": true}'
SID1=$(sid_of s1)
until_ok 10 anchored "$SID1" || fail "$SID1 wasn't anchored: $(cat "$W/anchored.json" "$W/anchored.err")"
until_ok 5 same_as file "$WF" || fail "the file witness: $(cat "$W/file.same.err")"
until_ok 5 same_as hook "$HF" || fail "the webhook witness: $(cat "$W/hook.same.err")"
jq -s -e 'length >= 1 and all(.[]; .content_type | startswith("application/json"))' "$HOOK_DIR/received.jsonl" \
  >/dev/null || fail "the webhook's requests: $(head -n 3 "$HOOK_DIR/received.jsonl")"

# The webhook down for about 40 s: the session never notices.
touch "$HOOK_DIR/down"
t_down=$(mono_ms)
term_bg s2 '{"wait_prompt": true}' \
  "$(ty "for i in \$(seq 1 40); do echo tick-\$i; sleep 1; done; printf 'TICKS-%s\n' DONE")" "$(waitfor TICKS-DONE 60000)" \
  '{"dev": "recording", "save": "after"}' "$(ty "printf 'STILL-%s\n' HERE")" "$(waitfor STILL-HERE)" \
  "$(ty exit)" '{"wait_closed": true}'
while (($(mono_since "$t_down") < 37000)); do sleep 0.5; done
N=$(n_anchors)
status_of hook ".lag_ms >= 30000 and .delivered < $N and (.error | type == \"string\" and test(\"503\"))" >/dev/null ||
  fail "37 s after the webhook went down: $(cat "$W/status.out")"
status_of local-file '.lag_ms < 2000 and .error == null' >/dev/null ||
  fail "the file witness fell behind while the webhook was down: $(cat "$W/status.out")"
log_has 'witness behind' 'witness="?hook"?( |$)' 'lag_ms=' || fail "no 'witness behind' line for hook"
wait "$BG_PID" || fail "the session during the outage failed: $(tail -c 600 "$W/s2/probe.err")"
saved s2 after '.frozen == false and .mode == "fail_closed" and .stalled == false' >/dev/null ||
  fail "the session during the outage: $(cat "$W/s2/after.json")"
[[ -z $(events s2 'select(.type == "Notice" and .kind == "recording")') ]] ||
  fail "the session got a recording notice while the witness was down: $(events s2 'select(.type == "Notice")')"
reason=$(events s2 'select(.type == "Closed") | .reason' | head -n 1 | tr -d '"')
[[ $reason == exit ]] || fail "the session closed with '$reason', want exit"

# Back up: every anchor, in order, within 35 s (the retry backs off to 30 s).
rm "$HOOK_DIR/down"
until_ok 35 same_as hook "$HF" || fail "35 s after the webhook came back it lacks anchors: $(cat "$W/hook.same.err")"
caught_up() { status_of hook '.lag_ms == 0 and .error == null' >/dev/null; }
until_ok 5 caught_up || fail "the webhook's status after it caught up: $(cat "$W/status.out")"
log_has 'witness caught up' 'witness="?hook"?( |$)' || fail "no 'witness caught up' line for hook"
same_as file "$WF" || fail "the file witness: $(cat "$W/file.same.err")"

# A restart resumes both where they were; a new anchor reaches both.
N=$(n_anchors)
restart "$CFG"
tcli grant user grant someone@example.test ops
want_rc grant 0
more() { (($(n_anchors) > N)); }
until_ok 8 more || fail "an audit entry after the restart made no anchor"
until_ok 5 same_as hook "$HF" || fail "after the restart, the webhook: $(cat "$W/hook.same.err")"
until_ok 5 same_as file "$WF" || fail "after the restart, the file witness: $(cat "$W/file.same.err")"
jq -e '.repeats <= 1' "$W/hook.same" >/dev/null && jq -e '.repeats <= 1' "$W/file.same" >/dev/null ||
  fail "a restart repeated more than one anchor: $(cat "$W/hook.same" "$W/file.same")"

# A witness added later gets every anchor, from 1.
LF=$W/late/anchors.jsonl
mkdir -p "$W/late"
awk -v add="$(wfile late "$LF")" '/^\[\[target\]\]/ && !done { print add; print ""; done = 1 } { print }' "$CFG" >"$W/wit2.toml"
restart "$W/wit2.toml"
until_ok 8 same_as late "$LF" || fail "a witness added later doesn't hold every anchor: $(cat "$W/late.same.err")"
salsa_stop || fail "salsa serve didn't stop cleanly"

# No witness.
rec_serve nowit
until_ok 5 log_has 'no witness: anchors stay on this node' || fail "no 'no witness' warning without [[witness]]"
salsa_stop || fail "salsa serve didn't stop cleanly"

# [[witness]]'s errors.
bad() { # NAME TOML PATTERN...
  local name=$1 toml=$2
  shift 2
  printf '%s\n' "$toml" >"$W/bad-$name.toml"
  mkdir -p "$W/st-$name"
  refuses "$name" "$W/st-$name" "$W/bad-$name.toml" '\[\[witness\]\]' "$@"
}
bad kind "$(printf '[[witness]]\nname = "x"\nkind = "pigeon"\npath = "/tmp/x"')" kind
bad name "$(printf '[[witness]]\nname = "Bad Name"\nkind = "file"\npath = "/tmp/x"')" name
bad relative "$(printf '[[witness]]\nname = "x"\nkind = "file"\npath = "x.jsonl"')" path
bad nopath "$(printf '[[witness]]\nname = "x"\nkind = "file"')" path
bad http "$(printf '[[witness]]\nname = "x"\nkind = "webhook"\nurl = "http://127.0.0.1:9/a"')" url
bad fileurl "$(printf '[[witness]]\nname = "x"\nkind = "file"\npath = "/tmp/x"\nurl = "https://a.example/"')" url
bad hookpath "$(printf '[[witness]]\nname = "x"\nkind = "webhook"\nurl = "https://a.example/"\npath = "/tmp/x"')" path
bad unknown "$(printf '[[witness]]\nname = "x"\nkind = "file"\npath = "/tmp/x"\ncolour = 1')" colour
bad dup "$(wfile x /tmp/a; wfile x /tmp/b)" 'named x'
bad nine "$(for i in 1 2 3 4 5 6 7 8 9; do wfile "w$i" "/tmp/w$i"; done)" 'at most 8'
bad cafile "$(whook x https://127.0.0.1:9/a "$W/no-such-ca.pem")" ca_file
echo "ok: both witnesses hold every anchor; a 40 s outage left the session alone and was caught up; restarts resume"

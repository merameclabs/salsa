#!/usr/bin/env bash
# Gate 30: the guards hold desktop sessions, with salsa serve --dev, a fake desktop tagged prod and
# an untagged one.
# 1. desk.py's `hold` scenario on the prod one: observe runs; a click is approval_required and runs
#    nothing; its approval reads pointer and `click 600,600 left x1`; confirmed, it runs once;
#    typing is held as keyboard (`type "x"`) and, declined, is policy_denied and types nothing. The
#    audit has policy.decided entries by dev about fake-prod for observe (allow), pointer (held and
#    confirmed) and keyboard (held).
# 2. The recording: a session that observed, clicked and closed has a complete `desktop` recording
#    on target fake, whose JSONL holds the calls session_open, observe and act with replies of
#    status 200, the observe reply's PNG with the observation's sha256, and display records.
# 3. A kill: `salsa agent kill dev` ends an open desktop session's adapter, salsa frame and salsa
#    encode within 2 s, and the next observe is agent_killed; after `salsa agent lift dev` an open
#    works again.
# 4. The budget: with `[limits] sessions = 1`, a second desktop session is rate_limited with limit
#    sessions, and opens once the first is closed.
set -euo pipefail
source "$REPO_ROOT/checks/30-agent-desktops-observe-and-act/lib.sh"
trap cleanup30 EXIT

fake_start P
fake_start F
desk_env "$(
  fake_toml fake-prod "$P_PORT" prod
  fake_toml fake "$F_PORT"
)"

# --- 1. The policy -------------------------------------------------------------------------------
scenario hold --fake fake-prod --events "$P_EVENTS" --size 1920x1080
audit_entries "$W/audit.json"
decisions() { # ACTION DECISION: how many policy.decided entries by dev about fake-prod
  jq --arg a "$1" --arg d "$2" '[.entries[] | select(.action == "policy.decided" and .actor == "dev"
    and .subject == "fake-prod" and .detail.action == $a and .detail.decision == $d)] | length' "$W/audit.json"
}
for pair in observe:allow pointer:held pointer:confirmed keyboard:held; do
  n=$(decisions "${pair%%:*}" "${pair#*:}")
  ((n >= 1)) || fail "no policy.decided entry for ${pair%%:*} with ${pair#*:}: $(jq -c '[.entries[]
    | select(.action == "policy.decided") | [.subject, .detail.action, .detail.decision]]' "$W/audit.json")"
done
echo "ok: policy.decided records observe, pointer and keyboard decisions on fake-prod"

# --- 2. The recording ----------------------------------------------------------------------------
dj ro call session_open '{"target":"fake","open_key":"rec-1"}'
H=$(jq -r .sc.handle "$W/ro.json")
SID=$(sid_of "$H")
dj robs call observe "{\"handle\":\"$H\"}"
OBS_SHA=$(jq -r '.images[0].sha256' "$W/robs.json")
[[ $OBS_SHA =~ ^[0-9a-f]{64}$ ]] || fail "observe gave no image: $(head -c 400 "$W/robs.json")"
dj ract call act "{\"handle\":\"$H\",\"space\":\"screen\",\"return\":\"none\",\"actions\":[{\"type\":\"click\",\"x\":50,\"y\":50}]}"
dj rclose call session_close "{\"handle\":\"$H\"}"
complete() {
  "$SALSA_BIN" recording verify "$SID" --json --state-dir "$SALSA_STATE" >"$W/verify.json" 2>"$W/verify.err" &&
    jq -e '.ok == true and .state == "complete"' "$W/verify.json" >/dev/null
}
wait_for 10 complete || fail "the recording isn't complete: $(cat "$W/verify.json" "$W/verify.err" 2>/dev/null)"
"$SALSA_BIN" recording list --json --state-dir "$SALSA_STATE" >"$W/list.json" || fail "salsa recording list failed"
jq -e --arg id "$SID" '[.recordings[] | select(.id == $id and .kind == "desktop" and .target == "fake")] | length == 1' \
  "$W/list.json" >/dev/null || fail "salsa recording list: $(head -c 600 "$W/list.json")"
"$SALSA_BIN" recording export "$SID" --format jsonl --state-dir "$SALSA_STATE" >"$W/rec.jsonl" ||
  fail "salsa recording export $SID --format jsonl failed"
python3 -I - "$W/rec.jsonl" "$OBS_SHA" <<'PY' || fail "the recording's JSONL: $(head -c 600 "$W/rec.jsonl")"
import base64
import hashlib
import json
import sys

lines = [json.loads(line) for line in open(sys.argv[1])]
assert lines[0]["header"]["kind"] == "desktop", lines[0]
records = [r for r in lines[1:] if "end" not in r]
calls = {r["call"]: r for r in records if r["kind"] == "call"}
tools = [c["tool"] for c in calls.values()]
for tool in ("session_open", "observe", "act", "session_close"):
    assert tool in tools, f"no {tool} call in the recording: {tools}"
replies = {r["call"]: r for r in records if r["kind"] == "reply"}
for n, c in calls.items():
    if c["tool"] in ("observe", "act"):
        assert replies.get(n, {}).get("status") == 200, f"{c['tool']}'s reply: {replies.get(n)}"
(obs,) = [n for n, c in calls.items() if c["tool"] == "observe"]
body = b"".join(base64.b64decode(r["data"]) for r in records if r["kind"] == "reply_data" and r["call"] == obs)
answer = json.loads(body)
data = base64.b64decode(answer["result"]["content"][0]["data"])
assert hashlib.sha256(data).hexdigest() == sys.argv[2], "the recorded observe reply's PNG isn't the one the agent got"
assert any(r["kind"] == "display" for r in records), "no display records"
print(f"ok: the recording holds {len(calls)} calls with their replies, the observation's PNG and display records")
PY

# --- 3. A kill -----------------------------------------------------------------------------------
dj ko call session_open '{"target":"fake","open_key":"kill-1"}'
H=$(jq -r .sc.handle "$W/ko.json")
SID=$(sid_of "$H")
A=$(adapter_of "$SID") || fail "no adapter for $SID"
FR=$(display_of frame "$SID") || fail "no salsa frame for $SID"
EN=$(display_of encode "$SID") || fail "no salsa encode for $SID"
"$SALSA_BIN" agent kill dev --reason "the guards check" --state-dir "$SALSA_STATE" >"$W/kill.out" 2>&1 ||
  fail "salsa agent kill dev: $(cat "$W/kill.out")"
wait_for 2 gone "$A" "$FR" "$EN" || fail "the desktop session's processes outlived the kill by 2 s"
dj kobs call observe "{\"handle\":\"$H\"}"
jq -e '.is_error == true and .sc.code == "agent_killed"' "$W/kobs.json" >/dev/null ||
  fail "observe after the kill: $(head -c 400 "$W/kobs.json")"
"$SALSA_BIN" agent lift dev --state-dir "$SALSA_STATE" >"$W/lift.out" 2>&1 || fail "salsa agent lift dev: $(cat "$W/lift.out")"
lifted() {
  desk call session_open '{"target":"fake","open_key":"kill-2"}' >"$W/ko2.json" 2>/dev/null &&
    jq -e '.is_error == false' "$W/ko2.json" >/dev/null
}
wait_for 3 lifted || fail "session_open after the lift: $(head -c 400 "$W/ko2.json")"
dj kc call session_close "{\"handle\":\"$(jq -r .sc.handle "$W/ko2.json")\"}"
echo "ok: a kill ends the desktop session's three processes within 2 s, and its calls are agent_killed"

# --- 4. The sessions budget ----------------------------------------------------------------------
salsa_stop
desk_env "$(
  printf '[limits]\nsessions = 1\n\n'
  fake_toml fake "$F_PORT"
)"
dj b1 call session_open '{"target":"fake","open_key":"b-1"}'
jq -e '.is_error == false' "$W/b1.json" >/dev/null || fail "the first session: $(head -c 400 "$W/b1.json")"
dj b2 call session_open '{"target":"fake","open_key":"b-2"}'
jq -e '.is_error == true and .sc.code == "rate_limited" and .sc.limit == "sessions"' "$W/b2.json" >/dev/null ||
  fail "a second session over [limits] sessions = 1: $(head -c 400 "$W/b2.json")"
dj b1c call session_close "{\"handle\":\"$(jq -r .sc.handle "$W/b1.json")\"}"
dj b3 call session_open '{"target":"fake","open_key":"b-2"}'
jq -e '.is_error == false' "$W/b3.json" >/dev/null || fail "the second session after the first closed: $(head -c 400 "$W/b3.json")"
echo "ok: [limits] sessions counts desktop sessions"

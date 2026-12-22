#!/usr/bin/env bash
# Gate 24: desktop sessions' recordings, black-box.
# - best_effort (the default): a closed desktop session's recording verifies complete, is anchored
#   within 15 s, and lists as `desktop`. Its JSONL: the header (kind desktop, ssh_user "", cols and
#   rows 0, input false), `opened`, display records (the first an Epoch), cursor records, no input
#   record, and `end` last. The cast export is refused, by the CLI (exit 1, naming --format jsonl)
#   and by the API (400 invalid_request).
# - fail_closed, freeze_after_s = 5: with the spool stalled and the screen changing, the client gets
#   the `recording` notice, blocked, then Closed with recording_failed, 10–22 s after the stall;
#   `recording froze input` and `recording failed` are logged.
set -euo pipefail
source "$REPO_ROOT/checks/24-vnc-desktop/lib.sh"
trap cleanup24 EXIT

rcli() { # NAME ARGS...: salsa recording ARGS on this server's state directory
  local name=$1
  shift
  cli "$name" recording "$@" --state-dir "$SALSA_STATE"
}

vnc_start A
vnc_toml dev-vnc "$A_PORT" >"$W/salsa.toml"
salsa_start --config "$W/salsa.toml"

# --- best_effort -------------------------------------------------------------------------------------
desktop rec dev-vnc --type 'echo recorded-desktop' --hold-ms 1000
[[ $RC == 0 ]] || fail "the probe exited $RC: $(tail -c 600 "$W/rec.err")"
jq -e '.frames >= 1 and .closed == "client_closed"' "$W/rec.json" >/dev/null || fail "the session: $(cat "$W/rec.json")"
SID=$(jq -r .session_id "$W/rec.json")

complete() {
  rcli verify verify "$SID" --json
  [[ $RC == 0 ]] && jq -e '.ok == true and .state == "complete"' "$W/verify.out" >/dev/null
}
wait_for 10 complete || fail "the recording isn't complete: $(cat "$W/verify.out") $(cat "$W/verify.err")"
anchored() {
  rcli verify verify "$SID" --json
  [[ $RC == 0 ]] && jq -e '.anchored_segments >= 1' "$W/verify.out" >/dev/null
}
wait_for 15 anchored || fail "the recording has no anchored segment after 15 s: $(cat "$W/verify.out")"
rcli list list --json
want_rc list 0
jq -e --arg id "$SID" '[.recordings[] | select(.id == $id and .kind == "desktop" and .target == "dev-vnc")] | length == 1' \
  "$W/list.out" >/dev/null || fail "salsa recording list: $(cat "$W/list.out")"

rcli jsonl export "$SID" --format jsonl
want_rc jsonl 0
python3 -I - "$W/jsonl.out" <<'PY' || fail "the JSONL export: $(head -c 600 "$W/jsonl.out")"
import base64
import json
import sys

lines = [json.loads(line) for line in open(sys.argv[1])]
header = lines[0]["header"]
assert header["kind"] == "desktop", header
assert header["ssh_user"] == "" and header["cols"] == 0 and header["rows"] == 0, header
assert header["input"] is False and header["target"] == "dev-vnc", header
records = [line for line in lines[1:] if "end" not in line]
assert "end" in lines[-1] and lines[-1]["end"]["state"] == "complete", lines[-1]
kinds = [r["kind"] for r in records]
assert not any(k in ("input", "redacted") for k in kinds), "a desktop recording holds input"
events = [r["event"] for r in records if r["kind"] == "event"]
assert events[0] == "opened" and events[-1] == "end", events
assert records[-1]["kind"] == "event" and records[-1]["event"] == "end" and records[-1]["reason"] == "closed", records[-1]
display = [base64.b64decode(r["data"]) for r in records if r["kind"] == "display"]
cursor = [base64.b64decode(r["data"]) for r in records if r["kind"] == "cursor"]
assert display and display[0][0] == 1, "the first display record isn't an Epoch (type 1)"
assert all(1 <= d[0] <= 6 for d in display), "a display record of an unknown type"
assert cursor and all(c[0] == 1 for c in cursor), "no cursor record, or one that isn't a CursorShape"
first_display = kinds.index("display")
assert "opened" in events and kinds.index("event") < first_display, "opened doesn't come before the display"
print(f"ok: {len(display)} display and {len(cursor)} cursor records")
PY

rcli cast export "$SID"
want_rc cast 1
grep -qF -- '--format jsonl' "$W/cast.err" || fail "the cast export's refusal doesn't name --format jsonl: $(cat "$W/cast.err")"
curl -sSk -o "$RESP" -w '%{http_code}' "$SALSA_URL/api/v1/recordings/$SID/cast" >"$W/cast.status" || fail "GET …/cast failed"
[[ $(cat "$W/cast.status") == 400 ]] || fail "recording_cast of $SID: HTTP $(cat "$W/cast.status"), want 400: $(head -c 300 "$RESP")"
jq -e '.code == "invalid_request"' "$RESP" >/dev/null || fail "the cast's refusal: $(head -c 300 "$RESP")"
salsa_stop || fail "salsa serve didn't stop cleanly"

# --- fail_closed, N = 5 s -------------------------------------------------------------------------
{
  printf '[recording]\nmode = "fail_closed"\nfreeze_after_s = 5\n\n'
  vnc_toml dev-vnc "$A_PORT"
} >"$W/fc.toml"
salsa_start --config "$W/fc.toml"
hold_desktop F dev-vnc 40000
# Everything recorded so far is durable before the stall, so the lag starts after it.
settled() {
  curl -sSk -o "$W/rec-state.json" "$SALSA_URL/api/dev/sessions/$F_SID/recording" &&
    jq -e '.pending_bytes == 0 and .frozen == false' "$W/rec-state.json" >/dev/null
}
wait_for 5 settled || fail "the recorder didn't settle before the stall: $(cat "$W/rec-state.json")"
code=$(curl -sSk -o "$RESP" -w '%{http_code}' -X POST -H 'Content-Type: application/json' \
  --data-binary '{"stall": true}' "$SALSA_URL/api/dev/sessions/$F_SID/spool") || fail "the stall failed"
[[ $code == 200 ]] || fail "POST …/spool: HTTP $code: $(head -c 300 "$RESP")"
t_stall=$(stamp)
# The screen changes without Salsa's input: the xterm echoes what xdotool types into it.
x11 A xdotool mousemove 100 100
for i in 1 2 3 4 5 6; do
  x11 A xdotool type --delay 20 "echo stalled-$i"
  x11 A xdotool key Return
  sleep 1
done
probe_done F 30 || fail "the fail_closed session didn't end within 30 s of the stall"
ms=$(ms_since "$t_stall")
jq -e '.closed == "recording_failed"' "$W/F.json" >/dev/null || fail "the fail_closed session: $(cat "$W/F.json"), want recording_failed"
((ms >= 10000 && ms <= 22000)) || fail "the session ended $ms ms after the stall; want 10000–22000 (2N from the first unwritten record)"
jq -e '[.notices[] | select(.kind == "recording")][0].action == "blocked"' "$W/F.json" >/dev/null ||
  fail "no recording notice (blocked) before the end: $(jq -c .notices "$W/F.json")"
log_has 'recording froze input' || fail "no 'recording froze input' line"
log_has 'recording failed' || fail "no 'recording failed' line"
echo ok

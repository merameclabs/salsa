#!/usr/bin/env bash
# Gate 18: agent recordings, black-box, on salsa serve --dev at RUST_LOG=debug, with the test sshd,
# gate 07's fake sudo in mode echo (it prints the password it read) and a vault secret bound to
# dev-ssh, which the fake sudo expects.
# - A REST scenario and an MCP scenario (agentrec.py), each on a session of its own. Each session's
#   recording holds every call the client made on it, numbered from 1:
#   - each call's `call` fields, its request bytes, and its reply bytes, status and Content-Type
#     equal to what the client sent and got, the MCP stream's progress notifications included;
#   - none for calls with an unknown handle;
#   - the header (agent, 120 × 40, input false), `opened` first, and `end` (closed) last, after the
#     close's reply.
# - Every job's job_output, joined, equals its spool's out file on the target with the secret
#   masked, from offset 0 to its size, for a 3 MB job that outran its stream too. Each has
#   job_ended with that size and its exit code.
# - The secret is nowhere: not in the JSONL, the cast, the spool's bytes, or the server's log.
# - The cast is a transcript that a person reads: its header, each call by what it did (a
#   command, a file) and what came of it, a long file cut with `… (M more bytes)`, each job's end,
#   and none of the JSON the calls were sent in.
# - `salsa recording verify` says complete and anchored within 10 s. `salsa recording list` and
#   `recording_list` list it as agent, live while open, and the dev recording endpoint answers for
#   the session.
set -euo pipefail
source "$REPO_ROOT/checks/18-agent-recordings-and-history/lib.sh"
trap cleanup18 EXIT
export RUST_LOG=debug

agent_serve ag "$(printf '[[witness]]\nname = "w"\nkind = "file"\npath = "%s"' "$W/witness.jsonl")"
new_value "$W/secret"
vset s1 "$STATE" ar-sudo "$W/secret" --target dev-ssh
want_rc s1 0
mkdir -p "$FAKE_DIR"
printf 'echo\n' >"$FAKE_DIR/mode"
cp "$W/secret" "$FAKE_DIR/password"
# The cat job's file, and the MCP scenario's: in a directory the target's account can write.
D=$W/scratch
mkdir -p "$D"
tr -d '\n' <"$W/secret" >"$D/ar-secret.txt"
printf 'MR file\n' >"$D/mr-file.txt"

# A live agent session is listed as agent and live, and the dev endpoint answers for it.
ar_open live phase18-live
# The server logs its first DEBUG lines once a session opens (its adapter attaching).
grep -q DEBUG "$LOG_FILE" || fail "the log has no DEBUG lines, so RUST_LOG=debug didn't apply"
list_live() {
  req GET /api/v1/recordings
  [[ $HTTP_STATUS == 200 ]] &&
    jq -e --arg id "$ASID" 'any(.items[]; .id == $id and .kind == "agent" and .state == "live" and .who == "dev")' \
      "$RESP" >/dev/null
}
BASE=$URL
until_ok 5 list_live || fail "recording_list doesn't list the live agent session $ASID as agent and live: $(head -c 600 "$RESP")"
recstat "$ASID"
[[ $HTTP_STATUS == 200 ]] || fail "GET /api/dev/sessions/$ASID/recording answered $HTTP_STATUS for an agent session"
rs ".recording == \"$ASID\" and .mode == \"best_effort\" and .lost_records == 0" >/dev/null ||
  fail "the dev recording endpoint for the agent session: $(head -c 400 "$W/recstat.json")"
log_has 'recording started' "recording=\"?$ASID\"?( |\$)" || fail "no 'recording started' line for the agent session $ASID"
ar_act close-live DELETE "/sessions/$HANDLE"
arj close-live '.status == 204' >/dev/null || fail "closing the live session: $(cat "$W/close-live.json")"

# The two scenarios.
ar rest "$W/rest" --dir "$D" --secret-ref ar-sudo 2>"$W/rest.err" || fail "the REST scenario: $(tail -c 600 "$W/rest.err")"
ar mcp "$W/mcp" --dir "$D" 2>"$W/mcp.err" || fail "the MCP scenario: $(tail -c 600 "$W/mcp.err")"
RH=$(jq -r .handle "$W/rest/calls.json")
MH=$(jq -r .handle "$W/mcp/calls.json")
RSID=$(ar session-of "$RH") || fail "no session for the REST scenario's handle $RH"
MSID=$(ar session-of "$MH") || fail "no session for the MCP scenario's handle $MH"

complete_anchored() { anchored "$1"; }
for sid in "$RSID" "$MSID"; do
  until_ok 10 complete_anchored "$sid" ||
    fail "the agent recording $sid isn't complete and anchored through its last segment within 10 s: $(cat "$W/anchored.json")"
  export_jsonl "$sid" "$W/$sid.jsonl"
  rcli "cast-$sid" export "$sid"
  want_rcli "cast-$sid" 0
done
ar check "$W/$RSID.jsonl" "$W/rest/calls.json" --spool "$SPOOL" --secret "$W/secret" --closed >"$W/rest.check" ||
  fail "the REST session's recording"
ar check "$W/$MSID.jsonl" "$W/mcp/calls.json" --spool "$SPOOL" --secret "$W/secret" --closed >"$W/mcp.check" ||
  fail "the MCP session's recording"
ar cast "$W/cast-$RSID.out" "$W/rest/calls.json" "$RSID" --cut || fail "the REST session's cast"
ar cast "$W/cast-$MSID.out" "$W/mcp/calls.json" "$MSID" || fail "the MCP session's cast"

# verify's text, and list's kind.
rcli vtext verify "$RSID"
want_rcli vtext 0
grep -qx "$RSID: complete: .*" "$W/vtext.out" && grep -q "^$RSID: anchored: " "$W/vtext.out" ||
  fail "salsa recording verify $RSID printed: $(cat "$W/vtext.out")"
rcli list list --json
want_rcli list 0
jq -e --arg r "$RSID" --arg m "$MSID" '[.recordings[] | select(.id == $r or .id == $m) | .kind] == ["agent", "agent"]' \
  "$W/list.out" >/dev/null || fail "salsa recording list --json: $(head -c 600 "$W/list.out")"
rcli vjson verify "$RSID" --json
want_rcli vjson 0
jq -e '.output_bytes >= 3000000' "$W/vjson.out" >/dev/null ||
  fail "verify --json's output_bytes doesn't count the jobs' output: $(head -c 400 "$W/vjson.out")"

# The cast endpoint plays it.
req GET "/api/v1/recordings/$RSID/cast"
[[ $HTTP_STATUS == 200 ]] || fail "recording_cast of $RSID answered $HTTP_STATUS"
cmp -s "$RESP" "$W/cast-$RSID.out" || fail "the cast endpoint and salsa recording export give different casts"

# The secret is nowhere: the exports, the spool's bytes, the log. The target's own spool keeps what
# the jobs printed, so it isn't searched.
no_values "$W/$RSID.jsonl" "$W/$MSID.jsonl" "$W/cast-$RSID.out" "$W/cast-$MSID.out" "$STATE/spool" "$LOG_FILE"
salsa_stop || fail "salsa serve didn't stop cleanly"
no_values "$LOG_FILE"
echo "ok: $(jq -r .calls "$W/rest.check") REST and $(jq -r .calls "$W/mcp.check") MCP calls recorded byte-exact; every job's output whole and masked"

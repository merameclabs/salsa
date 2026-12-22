#!/usr/bin/env bash
# Gate 16: crash consistency: kill -9 during writes, black-box. A session floods `seq 1 100000000`;
# once the dev endpoint reports at least 20 MB of output durable, the writer is killed:
# - the adapter alone: the recording verifies incomplete; its output, after the marker, is an exact
#   prefix of the flood; it holds at least the output the endpoint called durable just before the
#   kill; and the recordings API (`recording_list`) lists it incomplete;
# - the whole server (kill -9 of salsa serve, whose children die with it): the same after a restart
#   on the same state directory, and no temporary file is left in the spool.
set -euo pipefail
source "$REPO_ROOT/checks/16-terminal-recording-and-playback/lib.sh"
trap cleanup16 EXIT

FLOOD=("$(ty "printf 'FLOOD-%s\n' BEGIN; seq 1 100000000")" '{"sleep_ms": 60000}')
reached() {
  recstat "$1"
  [[ $HTTP_STATUS == 200 ]] && rs '.durable_output_bytes >= 20000000' >/dev/null
}
# after_crash SID DURABLE: the recording is incomplete, an exact prefix of the flood, and holds at
# least DURABLE bytes of output.
after_crash() {
  local sid=$1 durable=$2 total
  rcli "v-$sid" verify "$sid" --json
  want_rcli "v-$sid" 0
  jq -e '.ok == true and .state == "incomplete"' "$W/v-$sid.out" >/dev/null ||
    fail "after the kill, verify --json printed $(cat "$W/v-$sid.out")"
  export_jsonl "$sid" "$W/$sid.jsonl"
  rec bytes "$W/$sid.jsonl" output >"$W/$sid.out"
  if ! rec seq-prefix "$W/$sid.out" FLOOD-BEGIN >"$W/$sid.prefix"; then
    # Name the cause when the recorder dropped records at its memory cap (a `lost` record stands for
    # them), as when fdatasync falls 8 MiB behind the flood on a slow box.
    local lost
    lost=$(rec kinds "$W/$sid.jsonl" | grep -c '^lost$' || true)
    fail "the recorded output isn't a prefix of the flood: $(cat "$W/$sid.prefix"); lost records in the recording: $lost"
  fi
  total=$(stat -c %s "$W/$sid.out")
  ((total >= durable)) || fail "the recording holds $total bytes of output; $durable were durable before the kill"
  rm -f "$W/$sid.jsonl" "$W/$sid.out"
}
listed() { # SID STATE
  req GET /api/v1/recordings
  [[ $HTTP_STATUS == 200 ]] && jq -e --arg id "$1" --arg s "$2" 'any(.items[]; .id == $id and .state == $s)' \
    "$RESP" >/dev/null
}

# The adapter, killed.
rec_serve crash
S=$STATE
term_bg a '{"wait_prompt": true}' "${FLOOD[@]}"
A=$SID
until_ok 30 reached "$A" || fail "the flood didn't reach 20 MB durable within 30 s: $(cat "$W/recstat.json")"
D=$(jq -r .durable_output_bytes "$W/recstat.json")
apid=$(adapter_pid "$A")
[[ -n $apid ]] || fail "session $A has no adapter"
kill -KILL "$apid"
wait_gone 5 "$apid" || fail "the adapter $apid survived kill -9"
after_crash "$A" "$D"
until_ok 10 listed "$A" incomplete || fail "recording_list doesn't list $A incomplete: $(head -c 600 "$RESP")"

# The whole server, killed.
term_bg b '{"wait_prompt": true}' "${FLOOD[@]}"
B=$SID
until_ok 30 reached "$B" || fail "the second flood didn't reach 20 MB durable within 30 s: $(cat "$W/recstat.json")"
D=$(jq -r .durable_output_bytes "$W/recstat.json")
bpid=$(adapter_pid "$B")
pid=$SALSA_PID
SALSA_PID=""
kill -KILL "$pid"
wait "$pid" 2>/dev/null || true
wait_gone 5 "$bpid" || fail "the adapter $bpid outlived its supervisor's kill -9"
devserve "$S" "$W/crash.toml"
after_crash "$B" "$D"
until_ok 10 listed "$B" incomplete || fail "after the restart, recording_list doesn't list $B incomplete"
# find, not compgen: the dev shell's bash is built without it, and the test would pass unchecked.
hidden=$(find "$S/spool" -mindepth 1 -maxdepth 1 -name '.*' -print)
[[ -z $hidden ]] || fail "the spool holds temporary files: $hidden"
echo "ok: both kills left incomplete recordings that verify, hold an exact prefix of the flood, and keep what was durable"

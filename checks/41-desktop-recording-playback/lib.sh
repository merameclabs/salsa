# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Gate 41's helpers. Source it after an earlier gate's lib, which gives salsa serve, the testenvs,
# the probes, `fail` and `wait_for` (gate 38's for records.sh and picture.sh, gate 30's for
# act-frozen.sh):
#
#   C41                          this directory
#   rec_py MODE ARGS...          python3 -I records.py MODE ARGS…: prints its ok line; fails with
#                                its message
#   records_get NAME SID [QUERY] recording_records, GET /api/v1/recordings/SID/records[?QUERY] from
#                                $SALSA_URL: the body
#                                in $W/NAME.body, the headers in $W/NAME.headers, the status in
#                                HTTP_STATUS
#   complete_rec SID             true when `salsa recording verify SID` says complete; its JSON is
#                                in $W/verify-SID.json
#   played_count SID FORMAT      how many recording.played entries the audit has for SID with
#                                FORMAT (gate 29's audit_entries)

C41="$REPO_ROOT/checks/41-desktop-recording-playback"

rec_py() { # MODE ARGS...
  local mode=$1
  python3 -I "$C41/records.py" "$@" >"$W/rec-$mode.out" 2>&1 ||
    fail "records.py $mode: $(tail -c 800 "$W/rec-$mode.out")"
  cat "$W/rec-$mode.out"
}

records_get() { # NAME SID [QUERY]
  local name=$1 sid=$2 url="$SALSA_URL/api/v1/recordings/$2/records"
  if [[ -n ${3:-} ]]; then url="$url?$3"; fi
  HTTP_STATUS=$(curl -sSk -D "$W/$name.headers" -o "$W/$name.body" -w '%{http_code}' "$url") ||
    fail "GET $url failed"
}

complete_rec() { # SID
  "$SALSA_BIN" recording verify "$1" --json --state-dir "$SALSA_STATE" >"$W/verify-$1.json" 2>/dev/null &&
    jq -e '.ok == true and .state == "complete"' "$W/verify-$1.json" >/dev/null
}

played_count() { # SID FORMAT
  audit_entries "$W/audit-played.json"
  jq --arg s "$1" --arg f "$2" '[.entries[] | select(.action == "recording.played" and .subject == $s
    and .detail.format == $f)] | length' "$W/audit-played.json"
}

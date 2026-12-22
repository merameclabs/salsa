#!/usr/bin/env bash
# Gate 30: desktop agent sessions open, on the fake desktop, on x11vnc and on FreeRDP's shadow
# server.
# - desk.py's `open` scenario on the fake desktop (1920 x 1080): session_open's members, line, step
#   and image (every whole tile's colour); reuse by open_key; an image profile of 800 x 600; the
#   refusals; the wrong kind of session both ways; the encodings the adapter asked for.
# - That session's processes (its adapter, salsa frame and salsa encode), its dev stats (agent:
#   true, the encoder held and no access unit made) and its session.opened entry; session_close
#   ends its processes, and then observe is session_expired.
# - x11vnc's and the shadow server's first observations are their X screens exactly (xwd).
# - REST: POST /sessions on dev-vnc is 201 with the five members, its jobs are 400 with the
#   wrong-kind message, and DELETE closes it. `salsa exec dev-vnc -- true` exits 125 with that
#   message, and leaves no session open.
set -euo pipefail
source "$REPO_ROOT/checks/30-agent-desktops-observe-and-act/lib.sh"
trap cleanup30 EXIT

fake_start F
vnc_start V
rdp_start R
jobs_env "$(
  fake_toml fake "$F_PORT"
  vnc_toml dev-vnc "$V_PORT"
  rdp_toml dev-rdp "$R_PORT" "$R_CERT" dev-rdp-pw "$R_USER"
)"
secret dev-rdp-pw dev-rdp "$R_PASSWORD"

# --- The fake desktop ---------------------------------------------------------------------------
scenario open --fake fake --events "$F_EVENTS" --size 1920x1080 --ssh dev-ssh --handle-file "$W/open.handle"
H=$(tr -d '\n' <"$W/open.handle")
SID=$(sid_of "$H")
A=$(adapter_of "$SID") || fail "agent session $H ($SID) has no adapter"
FR=$(display_of frame "$SID") || fail "agent session $H ($SID) has no salsa frame"
EN=$(display_of encode "$SID") || fail "agent session $H ($SID) has no salsa encode"
dev_stats "$SID" "$W/stats.json"
jq -e '.agent == true and .video.encode.held == true and .video.encode.frames == 0
    and (.video.frame.picture | .width == 1920 and .height == 1080)' "$W/stats.json" >/dev/null ||
  fail "the agent session's dev stats: $(head -c 800 "$W/stats.json")"
echo "ok: the session runs its adapter ($A), salsa frame ($FR) and salsa encode ($EN), held, with agent: true"
audit_entries "$W/audit.json"
jq -e --arg h "$H" '[.entries[] | select(.action == "session.opened" and .detail.handle == $h) | .detail]
    == [{"kind": "agent", "target": "fake", "ssh_user": "", "handle": $h}]' "$W/audit.json" >/dev/null ||
  fail "session.opened for $H: $(jq -c --arg h "$H" '[.entries[] | select(.detail.handle? == $h)]' "$W/audit.json")"
dj close call session_close "{\"handle\":\"$H\"}"
jq -e '.is_error == false and .sc.closed == true' "$W/close.json" >/dev/null || fail "session_close: $(cat "$W/close.json")"
wait_for 5 gone "$A" "$FR" "$EN" || fail "the session's processes still run 5 s after session_close"
dj after call observe "{\"handle\":\"$H\"}"
jq -e '.is_error == true and .sc.code == "session_expired"' "$W/after.json" >/dev/null ||
  fail "observe after session_close: $(head -c 400 "$W/after.json")"
echo "ok: session_close ends the three processes, and observe is then session_expired"

# --- x11vnc and the shadow server: the observation is the X screen --------------------------------
for t in V:dev-vnc R:dev-rdp; do
  name=${t%%:*}
  target=${t#*:}
  dj "o-$name" call session_open "{\"target\":\"$target\",\"open_key\":\"x-$name\"}" --save "$W/o-$name"
  jq -e '.is_error == false and (.images | length) == 1 and .sc.created == true' "$W/o-$name.json" >/dev/null ||
    fail "session_open on $target: $(head -c 600 "$W/o-$name.json")"
  dj "png-$name" png "$W/o-$name-1.png"
  read -r xw xh xs < <(xwd_rgb "$name")
  jq -e --argjson w "$xw" --argjson h "$xh" --arg s "$xs" '.width == $w and .height == $h and .rgb_sha256 == $s' \
    "$W/png-$name.json" >/dev/null ||
    fail "$target's first observation isn't its X screen ($xw x $xh, $xs): $(cat "$W/png-$name.json")"
  dj "c-$name" call session_close "{\"handle\":\"$(jq -r .sc.handle "$W/o-$name.json")\"}"
  echo "ok: $target's first observation is its X screen exactly, ${xw}x${xh}"
done

# --- REST, and salsa exec -----------------------------------------------------------------------
MSG='dev-vnc is a vnc target: jobs and files need an ssh target'
api POST /sessions '{"target":"dev-vnc","open_key":"rest-1"}'
expect 201
jq -e 'keys == ["created", "handle", "idle_ttl_ms", "open_key", "target"] and .created == true' "$RESP" >/dev/null ||
  fail "POST /sessions on dev-vnc: $(head -c 400 "$RESP")"
HR=$(jq -r .handle "$RESP")
api POST "/sessions/$HR/jobs" '{"cmd":"true"}'
expect 400 invalid_request false
jq -e --arg m "$MSG" '.error.message == $m' "$RESP" >/dev/null || fail "a job on a desktop session: $(head -c 400 "$RESP")"
api DELETE "/sessions/$HR"
expect 204
echo "ok: REST opens a desktop session (201, five members), refuses its jobs, and closes it"
cli exec exec dev-vnc -- true
want_rc exec 125
grep -qxF "salsa: invalid_request: $MSG" "$W/exec.err" ||
  fail "salsa exec dev-vnc: stderr '$(cat "$W/exec.err")', want 'salsa: invalid_request: $MSG'"
api GET /sessions
expect 200
jq -e '[.sessions[] | select(.open_key == "cli:dev-vnc")] == []' "$RESP" >/dev/null ||
  fail "salsa exec left its desktop session open: $(head -c 400 "$RESP")"
echo "ok: salsa exec dev-vnc exits 125 with the message, and closes the session it opened"

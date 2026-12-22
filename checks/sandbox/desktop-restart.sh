#!/usr/bin/env bash
# Edge-restart survival for desktops: a person's vnc and rdp desktops outlive kill -9 of their edge.
# - Three desktops, each held 25 s by a probe that resumes a lost connection as a page does
#   (`--resume-on-loss`): two on dev-vnc, one viewed over V (V) and one over rects (R), and one on
#   dev-rdp (the patched shadow server, which resets in-channel, probed so: its display may start
#   again at an Epoch) opened over passthrough (P), as the app opens one.
# - kill -9 of the edge: another edge is ready within 5 s and adopts the three (`adopted=3`),
#   whose adapters live on (the same remote sessions), their old display processes gone and new
#   ones started (a new salsa frame and salsa encode each).
# - Each probe resumed within 10 s of the kill, and its picture started again within 10 s of it: V
#   from a key frame, R from an Epoch, and P (its passthrough stream went with the edge, so its slot
#   is adopted on V) from a key frame over V, or from an Epoch over passthrough where it returned
#   at the new display's first Epoch (it does when its resume attaches before that Epoch, which
#   is a race of the two); their streams were valid throughout (a new attachment's VideoConfig
#   and key frame, or its Epoch).
# - Each closes client_closed at its hold's end, its adapter exits, the audit closes it
#   client_closed (once), and its recording verifies complete.
set -euo pipefail
source "$REPO_ROOT/checks/35-egress-transitions-and-epochs/lib.sh"
trap cleanup35 EXIT
ALL=(V R P)

vnc_start A
rdp_start D --gfx-reset
{
  video_toml dev-vnc "$A_PORT"
  rdp_toml dev-rdp "$D_PORT" "$D_CERT" d-pw "$D_USER"
} >"$W/salsa.toml"
salsa_start --config "$W/salsa.toml"
secret d-pw dev-rdp "$D_PASSWORD"
ready dev-rdp 'epoch as text: reset in-channel'

hold_desktop V dev-vnc 25000 --egress v --resume-on-loss
display_pids V
hold_desktop R dev-vnc 25000 --egress rects --resume-on-loss
display_pids R
hold_desktop P dev-rdp 25000 --egress passthrough --resume-on-loss
display_pids P
drawing() { # SESSION: salsa encode has made access units, or the adapter has sent frames
  dev_stats "$1" "$W/d.json" && jq -e '.video.encode.frames > 0' "$W/d.json" >/dev/null
}
wait_for 10 drawing "$V_SID" || fail "V's desktop drew nothing: $(head -c 600 "$W/d.json")"

# kill -9 of the edge.
edge=$(tree_role edge)
[[ -n $edge && $edge != *$'\n'* ]] || fail "salsa serve has no one edge child: $edge"
kill -KILL "$edge"
killed=$(mono_ms)
wait_for 5 log_has 'another edge is ready' || fail "no other edge was ready within 5 s of kill -9 of the edge"
log_has 'adopted the sessions a dead edge kept' 'adopted=3' ||
  fail "the new edge didn't adopt the three desktops: $(grep 'adopted the sessions' "$SALSA_STATE/stderr")"
for name in "${ALL[@]}"; do
  adapter_var="${name}_PID" frame_var="${name}_FRAME" encode_var="${name}_ENCODE" sid_var="${name}_SID"
  alive "${!adapter_var}" || fail "$name: its adapter didn't outlive its edge"
  [[ $(adapter_of "${!sid_var}") == "${!adapter_var}" ]] || fail "$name: another adapter runs its session"
  gone_within 5000 "${!frame_var}" "${!encode_var}" || fail "$name: its old display processes outlived its edge"
  renewed() {
    local f e
    f=$(display_of frame "${!sid_var}") && e=$(display_of encode "${!sid_var}") &&
      [[ $f != "${!frame_var}" && $e != "${!encode_var}" ]]
  }
  wait_for 5 renewed || fail "$name: no new salsa frame and salsa encode within 5 s of the new edge"
done
wait_for 10 drawing "$V_SID" || fail "V's desktop drew nothing on the new edge: $(head -c 600 "$W/d.json")"

for name in "${ALL[@]}"; do
  probe_done "$name" 40 || fail "$name: the probe didn't end after its hold"
  jq -e '.error == null and .closed == "client_closed"' "$W/$name.json" >/dev/null ||
    fail "$name: the probe's outcome: $(head -c 800 "$W/$name.json") $(tail -c 400 "$W/$name.err")"
  jq -e '(.losses | length) == 1 and .losses[0].ms < 10000' "$W/$name.json" >/dev/null ||
    fail "$name: want one loss resumed within 10 s: $(jq -c .losses "$W/$name.json")"
  echo "$name: resumed $(jq -r '.losses[0].ms' "$W/$name.json") ms after the loss, $(($(mono_ms) - killed)) ms ago"
done
within() { # FIELD: the loss's FIELD (first_key_ms, first_epoch_ms, first_frame_ms), if under 10 s
  jq -r --arg f "$1" '.losses[0][$f] // empty | select(. < 10000)'
}
# V had a key frame before the loss too.
jq -e '.keyframes >= 2' "$W/V.json" >/dev/null && [[ -n $(within first_key_ms <"$W/V.json") ]] ||
  fail "V: want a key frame within 10 s of the loss: $(jq -c '{keyframes, egresses, losses}' "$W/V.json")"
[[ -n $(within first_epoch_ms <"$W/R.json") && -n $(within first_frame_ms <"$W/R.json") ]] ||
  fail "R: want an Epoch and a frame within 10 s of the loss: $(jq -c '{epochs, frames, losses}' "$W/R.json")"
# P's picture was passthrough's before the loss. After it: over V from a key frame, or over
# passthrough alone (no V at all) from an Epoch and a frame drawn on it.
if ms=$(within first_key_ms <"$W/P.json") && [[ -n $ms ]]; then
  echo "P: drew again over V, its key frame $ms ms after the loss"
elif ms=$(within first_epoch_ms <"$W/P.json") && [[ -n $ms && -n $(within first_frame_ms <"$W/P.json") ]] &&
  jq -e '.keyframes == 0 and .codec == null and .egress == "passthrough"' "$W/P.json" >/dev/null; then
  echo "P: drew again over passthrough, its Epoch $ms ms after the loss"
else
  fail "P: want a key frame over V, or an Epoch over passthrough, within 10 s of the loss: $(jq -c '{keyframes, epochs, frames, egresses, egress, losses}' "$W/P.json")"
fi

for name in "${ALL[@]}"; do
  adapter_var="${name}_PID" sid_var="${name}_SID"
  gone_within 5000 "${!adapter_var}" || fail "$name: its adapter outlived its close by 5 s"
  complete() {
    cli verify recording verify "${!sid_var}" --json --state-dir "$SALSA_STATE"
    [[ $RC == 0 ]] && jq -e '.ok == true and .state == "complete"' "$W/verify.out" >/dev/null
  }
  wait_for 10 complete || fail "$name: its recording isn't complete: $(cat "$W/verify.out") $(cat "$W/verify.err")"
done
"$SALSA_BIN" audit list --json --limit 0 --state-dir "$SALSA_STATE" >"$W/audit.json" 2>"$W/audit.err" ||
  fail "salsa audit list: $(head -c 400 "$W/audit.err")"
for name in "${ALL[@]}"; do
  sid_var="${name}_SID"
  reasons=$(jq -r --arg s "${!sid_var}" '[.entries[] | select(.subject == $s and .action == "session.closed") | .detail.reason] | join(",")' "$W/audit.json")
  [[ $reasons == client_closed ]] || fail "$name: its session.closed entries: '$reasons', want one client_closed"
done
echo ok

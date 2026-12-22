#!/usr/bin/env bash
# The live sessions' thumbnails: a desktop's thumbnail and its age, black-box, in --dev (whose
# browser is an admin), on a 1024x768 vnc testenv playing ffplay's testsrc2, a picture that keeps
# changing.
# - A person's desktop over V is held. Its thumbnail (live_session_thumbnail), read again and again
#   as the app reads it, is a JPEG (image/jpeg, FF D8, no-store), and each read's Salsa-Age-Ms is
#   whole milliseconds, at most 800: a changing desktop's is never more than about a second old.
#   The picture changes from still to still: three different JPEGs within 15 s.
# - The reads asked for the stills: the session's dev stats count them made.
# - With --idle: five seconds after the last read, the session makes no more stills, though its
#   picture changes. It waits out the product's 5 s (THUMB_FOR) and two times 30 frames, 7 s of
#   the check's 10, so it is a line of its own on main (live.thumbs-idle, in gates.toml's
#   [deep]); the hub's unit test thumbnails_ask_for_stills_while_read_and_say_their_age holds the
#   same rule before a merge, on paused time.
# - A query is 400, and an id no session has 404.
set -euo pipefail
IDLE=0
case ${1:-} in
  "") ;;
  --idle) IDLE=1 ;;
  *) echo "usage: thumbs.sh [--idle]" >&2; exit 2 ;;
esac
source "$REPO_ROOT/checks/45-v-watch-rungs-watchers-stills/lib.sh"
# shellcheck source=../clock/work-clock.sh
source "$REPO_ROOT/checks/clock/work-clock.sh"
trap cleanup45 EXIT
# The deadlines are on the work clock: a stop of the whole VM spends none of them.
work_clock "$W"

vnc_start A
v_env "$(video_toml dev-vnc "$A_PORT")"
video_on A
opener O dev-vnc 90000
composed() { dev_stats "$O_SID" "$W/f.json" && jq_at "$W/f.json" '.video.frame_done != null and .video.frame_done > 0'; }
work_wait 15 composed || fail "salsa frame composed nothing of the session: $(jq -c .video "$W/f.json" | head -c 600)"

thumb() { # NAME [QUERY]: GET the held session's thumbnail as the dev browser: $W/NAME.body, $W/NAME.h; sets CODE
  CODE=$(curl -sS -k -D "$W/$1.h" -o "$W/$1.body" -w '%{http_code}' -H 'Sec-Fetch-Site: same-origin' \
    "$SALSA_URL/api/v1/live-sessions/${O_SID}/thumbnail${2:-}") || fail "curl GET the thumbnail failed"
}
hdr() { # NAME HEADER: the header's value in $W/NAME.h
  grep -i "^$2:" "$W/$1.h" | head -n 1 | cut -d: -f2- | tr -d '\r' | sed 's/^ *//'
}

# --- Read as the app reads it, until three different stills -------------------------------------------
t0=$(work_ms)
n=0
declare -A seen=()
while ((${#seen[@]} < 3)); do
  (($(work_since "$t0") < 15000)) ||
    fail "three different stills didn't come within 15 s: ${#seen[@]} in $n reads ($(work_paused) ms of pauses not counted)"
  n=$((n + 1))
  thumb "t$n"
  [[ $CODE == 200 ]] || fail "read $n of the thumbnail answered $CODE: $(head -c 300 "$W/t$n.body")"
  [[ $(hdr "t$n" content-type) == image/jpeg ]] || fail "read $n's Content-Type is '$(hdr "t$n" content-type)'"
  [[ $(hdr "t$n" cache-control) == no-store ]] || fail "read $n's Cache-Control is '$(hdr "t$n" cache-control)'"
  [[ $(head -c 2 "$W/t$n.body" | od -An -tx1 | tr -d ' \n') == ffd8 ]] || fail "read $n isn't a JPEG"
  age=$(hdr "t$n" salsa-age-ms)
  [[ $age =~ ^[0-9]+$ ]] || fail "read $n's Salsa-Age-Ms is '$age', not whole milliseconds"
  ((age <= 800)) || fail "read $n of a changing desktop's thumbnail is $age ms old, over 800"
  seen[$(sha256sum <"$W/t$n.body" | cut -c1-64)]=1
done
echo "ok: a changing desktop's thumbnail is a JPEG at most 800 ms old: $n reads, ${#seen[@]} different stills"

dev_stats "$O_SID" "$W/s1.json"
jq_at "$W/s1.json" '.video.stills.made >= 3' ||
  fail "the dev stats' stills after the reads: $(jq -c .video.stills "$W/s1.json")"
echo "ok: the reads asked for the stills"

# --- No reader, no stills (--idle) ---------------------------------------------------------------------
idle() {
# The session wants stills for 5 s after the last read. Past that (and past a still then in flight),
# the count holds while the picture goes on changing: 30 more frames composed, twice.
t_last=$(stamp)
past() { (($(ms_since "$t_last") > 5000)); }
wait_for 10 past || fail "5 s didn't pass"
frames() { dev_stats "$O_SID" "$W/sm.json" && jq -r .video.frame_done "$W/sm.json"; }
grown() { (($(frames) >= $1 + 30)); }
f=$(frames)
work_wait 15 grown "$f" || fail "the picture stopped changing: $(jq -c .video "$W/sm.json" | head -c 300)"
made=$(jq -r .video.stills.made "$W/sm.json")
f=$(frames)
work_wait 15 grown "$f" || fail "the picture stopped changing: $(jq -c .video "$W/sm.json" | head -c 300)"
jq_at "$W/sm.json" ".video.stills.made == $made" ||
  fail "the session made stills with no reader: $made, then $(jq -c .video.stills "$W/sm.json")"
echo "ok: 5 s after the last read the session makes no more stills, though its picture changes"
}
if ((IDLE)); then idle; fi

thumb q '?x=1'
[[ $CODE == 400 ]] || fail "a thumbnail's read with a query answered $CODE, want 400"
O_SID_KEEP=$O_SID
O_SID=s-0000000000000000000000ff
thumb unknown
[[ $CODE == 404 ]] || fail "an unknown session's thumbnail answered $CODE, want 404"
O_SID=$O_SID_KEEP
echo "ok: a query is 400, an unknown id 404"

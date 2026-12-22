#!/usr/bin/env bash
# Gate 22: limits, black-box.
# 1. [limits]' refusals at start, each naming its key; a server with [limits] starts (the dialer
#    parses the same file).
# 2. Calls, with calls_per_minute = 20 (login mode): a burst to the limit, then rate_limited with
#    retry_after and limit, on MCP and on REST (429, Retry-After, the envelope unchanged);
#    `salsa exec`'s line; another agent's bucket is its own; after retry_after, calls work again.
# 3. Budgets, with sessions = 3 and jobs = 3: the session limit, a reuse by open_key still served,
#    a close freeing a place, concurrent opens held to it; the job limit with a queued job counted,
#    a job's end freeing a place, a closed session's jobs leaving the count, concurrent runs held to
#    it; a call over a budget makes no approval.
# One server has all three limits: part 3 runs while part 2's refused agent waits out its
# retry_after (3 s at most, half of this check's time when it was a sleep of its own), and that
# agent's call after retry_after comes last. Each of part 3's agents is new, so its own bucket of 20
# calls is never what refuses it.
set -euo pipefail
source "$REPO_ROOT/checks/22-kill-switch-budgets-and-rate-limits/lib.sh"
trap cleanup22 EXIT

j() { jq -nc "$@"; }

opened() { # NAME TOKEN TARGET KEY: session_open; sets HO
  mj "$1" call --token "$2" session_open "$(j --arg t "$3" --arg k "$4" '{target: $t, open_key: $k}')"
  complete "$1"
  HO=$(jqr "$1" .sc.handle)
}

started() { # NAME TOKEN HANDLE CMD: shell_run with yield_ms 0; sets JO
  mj "$1" call --token "$2" shell_run "$(j --arg h "$3" --arg c "$4" '{handle: $h, cmd: $c, yield_ms: 0}')"
  complete "$1"
  JO=$(job_of "$1")
}

limited() { # NAME LIMIT N AGENT: $W/NAME.json is rate_limited for a budget of N (sessions or jobs)
  local msg
  case $2 in
    sessions) msg="agent $4 has $3 open sessions, its limit ([limits] sessions): close one with session_close, or retry after 5 s" ;;
    jobs) msg="agent $4 has $3 running or queued jobs, its limit ([limits] jobs): wait for one to end, or retry after 5 s" ;;
  esac
  jqe "$1" '.status == 200 and .result_type == "complete" and .is_error == true
    and (.sc | keys_unsorted == ["code", "message", "retryable", "retry_after", "limit"])
    and .sc.code == "rate_limited" and .sc.retryable == true and .sc.limit == $l and .sc.retry_after == 5
    and .sc.message == $m and .text == ("error code=rate_limited retryable=true: " + $m)' --arg l "$2" --arg m "$msg"
}

count() { # NAME CODE: how many of $W/NAME.json's codes are CODE
  jq --arg c "$2" '[.codes[] | select(. == $c)] | length' "$W/$1.json"
}

jobs_are() { # AGENT N: alice's connector tokens (connector_token_list) count N jobs for AGENT
  a22 tokens --cookie="$ALICE" | jq -e --arg a "$1" --argjson n "$2" 'any(.body.items[]; .agent == $a and .jobs == $n)' >/dev/null
}

# 1. [limits]' refusals.
target='[[target]]
name = "dev-ssh"
kind = "ssh"
host = "127.0.0.1"
port = 22
user = "u"
host_key_sha256 = "'$WRONG_PIN'"
'
n=0
for t in 'calls_per_minute = 0|calls_per_minute|1 to 100000' 'calls_per_minute = 100001|calls_per_minute|1 to 100000' \
  'sessions = 0|sessions|1 to 1000' 'sessions = 1001|sessions|1 to 1000' 'jobs = 0|jobs|1 to 10000' \
  'jobs = 10001|jobs|1 to 10000' 'jobs = "5"|jobs|1 to 10000' 'calls_per_minute = 1.5|calls_per_minute|1 to 100000'; do
  IFS='|' read -r line key range <<<"$t"
  n=$((n + 1))
  printf '[limits]\n%s\n\n%s' "$line" "$target" >"$W/lim$n.toml"
  serve_rc "lim$n" --dev --listen 127.0.0.1:0 --config "$W/lim$n.toml"
  want_err "lim$n" 1 "[limits] $key is "
  want_err "lim$n" 1 "it must be an integer from $range"
done
printf '[limits]\nother = 1\n\n%s' "$target" >"$W/limx.toml"
serve_rc limx --dev --listen 127.0.0.1:0 --config "$W/limx.toml"
want_err limx 1 "[limits] has no key other"
echo "ok: [limits]' refusals"

# 2. Calls.
STATE=$W/login
conn_env "$(printf '[limits]\ncalls_per_minute = 20\nsessions = 3\njobs = 3\n')"
principal svc ops
mint c1 "$ALICE" one shell_run dev-ssh
T1=$CT
P1=$(tp "$CT_ID" "$AU")
mint c2 "$ALICE" two shell_run dev-ssh
T2=$CT
aj b1 burst 24 --token "$T1" session_open '{"target": "dev-ssh", "open_key": "b"}'
jqe b1 '(.codes | length) == 24 and (.codes[0:20] | all(. == "ok")) and .codes[20] == "rate_limited"
  and (.refused.sc | keys_unsorted == ["code", "message", "retryable", "retry_after", "limit"])
  and .refused.sc.code == "rate_limited" and .refused.sc.retryable == true and .refused.sc.limit == "calls_per_minute"
  and (.refused.sc.retry_after | type == "number" and . >= 1 and . <= 3)
  and .refused.sc.message == ("agent " + $p + " is over its limit of 20 calls a minute ([limits] calls_per_minute); retry after "
    + (.refused.sc.retry_after | tostring) + " s")
  and .refused.text == ("error code=rate_limited retryable=true: " + .refused.sc.message)' --arg p "$P1"
S=$(jqr b1 .refused.sc.retry_after)
# After the refusal, so retry_after from here is past it. On the clock the server's own timers
# run on (mono_ms), which a pause of the VM doesn't advance.
REFUSED=$(mono_ms)
opened c2o "$T2" dev-ssh c
echo "ok: MCP's calls limited; another agent's bucket is its own"

AF=$W/svc.json
for i in $(seq 20); do
  rest "rs$i" GET /sessions
  [[ $HTTP_STATUS == 200 ]] || fail "the service principal's call $i answered $HTTP_STATUS: $(head -c 300 "$W/rs$i.body")"
done
rest rs21 GET /sessions
rest_err rs21 429 rate_limited true
RA=$(retry_after rs21)
[[ $RA =~ ^[0-9]+$ ]] && ((RA >= 1 && RA <= 3)) || fail "Retry-After is '$RA', want whole seconds from 1 to 3"
jq -e --arg sp "$SP" --arg ra "$RA" \
  '.error.message == ("agent " + $sp + " is over its limit of 20 calls a minute ([limits] calls_per_minute); retry after " + $ra + " s")' \
  "$W/rs21.body" >/dev/null || fail "REST's rate_limited message: $(cat "$W/rs21.body")"
acli e1 "$AF" exec dev-ssh -- true
[[ $RC == 125 ]] || fail "salsa exec over the limit exited $RC"
grep -qE "^salsa: rate_limited: agent $SP is over its limit of 20 calls a minute \(\[limits\] calls_per_minute\); retry after [0-9]+ s\$" "$W/e1.err" ||
  fail "salsa exec's line: $(cat "$W/e1.err")"
echo "ok: REST's calls limited (429, Retry-After $RA), and salsa exec's line"

# 3. Budgets.
sshd_allow q-ssh
tcli add-q target add q-ssh --host 127.0.0.1 --port "$SSHD_PORT" --user "$SSHD_USER" \
  --host-key "$SSHD_HOSTKEY" --role ops --max-sessions 2 --replace
want_rc add-q 0
tagged prod-ssh ops prod

# Sessions: the limit, a reuse, a close freeing a place.
mint s1 "$ALICE" sess shell_run dev-ssh
TS=$CT
PS=$(tp "$CT_ID" "$AU")
opened sa "$TS" dev-ssh a
HA=$HO
opened sb "$TS" dev-ssh b
opened sc "$TS" dev-ssh c
HC=$HO
mj sd call --token "$TS" session_open '{"target": "dev-ssh", "open_key": "d"}'
limited sd sessions 3 "$PS"
opened sa2 "$TS" dev-ssh a
[[ $HO == "$HA" ]] || fail "a reuse by open_key answered $HO, not $HA"
mj cc call --token "$TS" session_close "$(j --arg h "$HC" '{handle: $h}')"
complete cc
opened sd2 "$TS" dev-ssh d
mint s2 "$ALICE" sess2 shell_run dev-ssh
aj t1 together 6 --token "$CT" session_open '{"target": "dev-ssh", "open_key": "t{i}"}'
[[ $(count t1 ok) == 3 && $(count t1 rate_limited) == 3 ]] || fail "6 concurrent opens with a budget of 3: $(jq -c .codes "$W/t1.json")"
echo "ok: the sessions budget"

# Jobs: the limit with a queued job counted, an end freeing a place, a closed session's jobs leaving
# the count.
mint j1 "$ALICE" jobs shell_run,shell_write,wait_event dev-ssh,q-ssh
TJ=$CT
PJ=$(tp "$CT_ID" "$AU")
opened oq "$TJ" q-ssh q
HQ=$HO
opened jd "$TJ" dev-ssh d
HD=$HO
started ja "$TJ" "$HQ" "sleep 30"
JA=$JO
started jb "$TJ" "$HQ" "sleep 31"
jqe jb '.sc.status == "queued"'
started jc "$TJ" "$HD" "sleep 32"
aj ga tokens --cookie="$ALICE"
jqe ga 'any(.body.items[]; .agent == $p and .sessions == 2 and .jobs == 3)' --arg p "$PJ"
mj jx call --token "$TJ" shell_run "$(j --arg h "$HD" '{handle: $h, cmd: "sleep 33", yield_ms: 0}')"
limited jx jobs 3 "$PJ"
mj ka call --token "$TJ" shell_write "$(j --arg h "$HQ" --arg job "$JA" '{handle: $h, job: $job, signal: "KILL", yield_ms: 5000}')"
complete ka
jqe ka '.sc.status == "exited"'
# The count drops when the adapter sees the job end, which can come a moment after the answer.
until_ok 3 jobs_are "$PJ" 2 || fail "the ended job is still counted"
started jd2 "$TJ" "$HD" "sleep 34"
mj jy call --token "$TJ" shell_run "$(j --arg h "$HD" '{handle: $h, cmd: "sleep 35", yield_ms: 0}')"
limited jy jobs 3 "$PJ"
mj cd call --token "$TJ" session_close "$(j --arg h "$HD" '{handle: $h}')"
complete cd
until_ok 3 jobs_are "$PJ" 1 || fail "the closed session's jobs are still counted"
started je "$TJ" "$HQ" "sleep 36"
started jf "$TJ" "$HQ" "sleep 37"
mj jz call --token "$TJ" shell_run "$(j --arg h "$HQ" '{handle: $h, cmd: "sleep 38", yield_ms: 0}')"
limited jz jobs 3 "$PJ"
echo "ok: the jobs budget: queued jobs counted, an end frees a place, a closed session's jobs leave the count"

# Concurrent runs are held to the budget.
mint j2 "$ALICE" jobs2 shell_run dev-ssh
TJ2=$CT
opened jo "$TJ2" dev-ssh o
aj t2 together 6 --token "$TJ2" shell_run "$(j --arg h "$HO" '{handle: $h, cmd: "sleep 40 # {i}", yield_ms: 0}')"
[[ $(count t2 ok) == 3 && $(count t2 rate_limited) == 3 ]] || fail "6 concurrent runs with a budget of 3: $(jq -c .codes "$W/t2.json")"

# A call over a budget makes no approval, even where the policy would hold it.
mint j3 "$ALICE" jobs3 shell_run dev-ssh,prod-ssh
TJ3=$CT
opened p1 "$TJ3" dev-ssh p1
HD3=$HO
opened p2 "$TJ3" prod-ssh p2
HP3=$HO
for i in 1 2 3; do started "f$i" "$TJ3" "$HD3" "sleep 4$i"; done
mj hp call --token "$TJ3" shell_run "$(j --arg h "$HP3" '{handle: $h, cmd: "echo held"}')"
limited hp jobs 3 "$(tp "$CT_ID" "$AU")"
mj ap approvals --cookie="$ALICE"
jqe ap '.status == 200 and .body.items == [] and .body.next_cursor == null'
echo "ok: concurrent runs held to the budget; no approval over a budget"

# Part 2's first agent, once its retry_after has passed since the refusal.
wait_ms=$((S * 1000 + 10 - ($(mono_ms) - REFUSED))) # 10 ms: /proc/uptime's resolution
if ((wait_ms > 0)); then sleep "$(printf '%d.%03d' $((wait_ms / 1000)) $((wait_ms % 1000)))"; fi
opened again "$T1" dev-ssh b
echo "ok: calls served again after retry_after"

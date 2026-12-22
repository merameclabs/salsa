#!/usr/bin/env bash
# Gate 20: jobs bound to their owner, in login mode with service principals ci (ops, lab) and cj
# (ops), a connector token of alice's on dev-ssh, and the test sshd's spool.
# - A started job's row in `jobs`: its target, its owner and its run ("" for REST's unnamed run,
#   the RUN for an MCP run).
# - Each of these gets not_found with exactly the adapter's message, and `job refused` with its
#   reason: cj's handle over REST (a poll and a signal) and over MCP (wait_event, a signal, a poll);
#   the connector token's handle; ci's own handle on lab-ssh (target); ci's other run (run), and
#   its unnamed run over REST (run). The job runs on.
# - Another lane of the job's run reaches it.
# - After a restart on the same state: ci reaches both jobs from new sessions, over REST and in
#   its run (another lane); cj and ci's other run still get not_found.
# - A spool directory made by hand, which no record names, is not_found (reason unknown).
set -euo pipefail
source "$REPO_ROOT/checks/20-connector-tokens-runs-and-jobs/lib.sh"
trap cleanup19 EXIT

conn_env
principal ci ops lab
AFI=$W/ci.json
CI=$SP
principal cj ops
AFJ=$W/cj.json
mint ta "$ALICE" jobs-a shell_run,shell_write,wait_event dev-ssh
TA=$CT
SPOOL=$SSHD_DIR/home/.salsa/jobs

msg() { echo "job $1 doesn't exist on the target (or its spool directory was cleaned up)"; }
nf_rest() { # NAME JOB
  [[ $HTTP_STATUS == 404 ]] || fail "$1: HTTP $HTTP_STATUS, want 404: $(head -c 300 "$W/$1.body")"
  api_error "$1" not_found
  jq -e --arg m "$(msg "$2")" '.error.message == $m' "$W/$1.body" >/dev/null ||
    fail "$1: the message isn't the adapter's: $(jq -c .error.message "$W/$1.body")"
}
nf_tool() { # NAME JOB
  err_tool "$1" not_found
  jqe "$1" '.sc.message == $m' --arg m "$(msg "$2")"
}
row_is() { # JOB TARGET OWNER RUN
  local got want
  got=$(db "SELECT target, owner, run FROM jobs WHERE job = ?" "$1" | jq -c .)
  want=$(jq -nc --arg t "$2" --arg o "$3" --arg r "$4" '[$t, $o, $r]')
  [[ $got == "$want" ]] || fail "job $1's row is '$got', want $want"
}

# 1. ci starts J over REST (the unnamed run) and JR over MCP in run r1.
AF=$AFI
rest h-ci POST /sessions '{"target": "dev-ssh", "open_key": "ci-1"}'
[[ $HTTP_STATUS == 201 ]] || fail "ci's POST /sessions answered $HTTP_STATUS: $(head -c 300 "$W/h-ci.body")"
HCI=$(jq -r .handle "$W/h-ci.body")
rest j-ci POST "/sessions/$HCI/jobs" '{"cmd": "sleep 300; echo done", "login": false, "yield_ms": 0}'
[[ $HTTP_STATUS == 201 ]] && jq -e '.status == "running"' "$W/j-ci.body" >/dev/null ||
  fail "ci's job: HTTP $HTTP_STATUS $(head -c 300 "$W/j-ci.body")"
J=$(jq -r .job "$W/j-ci.body")
row_is "$J" dev-ssh "$CI" ""
sp_tool m-r1 "$AFI" session_open '{"target": "dev-ssh", "open_key": "ci-r", "run_id": "r1/main"}'
ok_tool m-r1
HR1=$(jqr m-r1 .sc.handle)
sp_tool m-jr "$AFI" shell_run "{\"handle\": \"$HR1\", \"run_id\": \"r1/main\", \"cmd\": \"sleep 300\", \"login\": false, \"yield_ms\": 0}"
ok_tool m-jr
JR=$(jqr m-jr .sc.job)
row_is "$JR" dev-ssh "$CI" r1
echo "ok: the jobs' rows"

# 2. Other principals' handles.
AF=$AFJ
rest h-cj POST /sessions '{"target": "dev-ssh", "open_key": "cj-1"}'
HCJ=$(jq -r .handle "$W/h-cj.body")
mark
rest x-cj POST "/sessions/$HCJ/jobs/$J" '{"yield_ms": 0}'
nf_rest x-cj "$J"
job_refused "$J" owner
rest x-cjsig POST "/sessions/$HCJ/jobs/$J" '{"signal": "KILL", "yield_ms": 0}'
nf_rest x-cjsig "$J"
sp_tool m-cj "$AFJ" session_open '{"target": "dev-ssh", "open_key": "cj-m"}'
ok_tool m-cj
HCJM=$(jqr m-cj .sc.handle)
sp_tool m-cjwait "$AFJ" wait_event "{\"handle\": \"$HCJM\", \"job\": \"$J\", \"timeout_ms\": 0}"
nf_tool m-cjwait "$J"
sp_tool m-cjsig "$AFJ" shell_write "{\"handle\": \"$HCJM\", \"job\": \"$J\", \"signal\": \"INT\", \"yield_ms\": 0}"
nf_tool m-cjsig "$J"
sp_tool m-cjpoll "$AFJ" shell_write "{\"handle\": \"$HCJM\", \"job\": \"$J\"}"
nf_tool m-cjpoll "$J"
opj t-open tool --token "$TA" session_open '{"target": "dev-ssh", "open_key": "t-1"}'
ok_tool t-open
HT=$(jqr t-open .sc.handle)
opj t-wait tool --token "$TA" wait_event "{\"handle\": \"$HT\", \"job\": \"$J\", \"timeout_ms\": 0}"
nf_tool t-wait "$J"
echo "ok: another principal's handle gets not_found"

# 3. The owner's handle on another target, and its other runs.
AF=$AFI
rest h-cilab POST /sessions '{"target": "lab-ssh", "open_key": "ci-lab"}'
HCL=$(jq -r .handle "$W/h-cilab.body")
mark
rest x-cilab POST "/sessions/$HCL/jobs/$J" '{"yield_ms": 0}'
nf_rest x-cilab "$J"
job_refused "$J" target
sp_tool m-lane "$AFI" wait_event "{\"handle\": \"$HR1\", \"job\": \"$JR\", \"run_id\": \"r1/other\", \"timeout_ms\": 0}"
ok_tool m-lane
jqe m-lane '.sc.status == "running"'
sp_tool m-r2 "$AFI" session_open '{"target": "dev-ssh", "open_key": "ci-r", "run_id": "r2/main"}'
ok_tool m-r2
HR2=$(jqr m-r2 .sc.handle)
mark
sp_tool m-x2 "$AFI" wait_event "{\"handle\": \"$HR2\", \"job\": \"$JR\", \"run_id\": \"r2/main\", \"timeout_ms\": 0}"
nf_tool m-x2 "$JR"
job_refused "$JR" run
rest x-unnamed POST "/sessions/$HCI/jobs/$JR" '{"yield_ms": 0}'
nf_rest x-unnamed "$JR"
rest p-ci POST "/sessions/$HCI/jobs/$J" '{"yield_ms": 0}'
[[ $HTTP_STATUS == 200 ]] && jq -e '.status == "running"' "$W/p-ci.body" >/dev/null ||
  fail "ci's own poll of $J: HTTP $HTTP_STATUS $(head -c 300 "$W/p-ci.body")"
echo "ok: the owner's other target and other run get not_found, its other lane doesn't"

# 4. A restart on the same state.
oauth_restart
AF=$AFI
rest h2-ci POST /sessions '{"target": "dev-ssh", "open_key": "ci-2"}'
[[ $HTTP_STATUS == 201 ]] || fail "ci's POST /sessions after the restart answered $HTTP_STATUS"
HCI2=$(jq -r .handle "$W/h2-ci.body")
rest p2-ci POST "/sessions/$HCI2/jobs/$J" '{"yield_ms": 0}'
[[ $HTTP_STATUS == 200 ]] && jq -e '.status == "running"' "$W/p2-ci.body" >/dev/null ||
  fail "ci's poll of $J after the restart: HTTP $HTTP_STATUS $(head -c 300 "$W/p2-ci.body")"
sp_tool m2-r1 "$AFI" session_open '{"target": "dev-ssh", "open_key": "ci-r2", "run_id": "r1/again"}'
ok_tool m2-r1
HR1B=$(jqr m2-r1 .sc.handle)
sp_tool m2-jr "$AFI" wait_event "{\"handle\": \"$HR1B\", \"job\": \"$JR\", \"run_id\": \"r1/again\", \"timeout_ms\": 0}"
ok_tool m2-jr
jqe m2-jr '.sc.status == "running"'
AF=$AFJ
rest h2-cj POST /sessions '{"target": "dev-ssh", "open_key": "cj-2"}'
HCJ2=$(jq -r .handle "$W/h2-cj.body")
mark
rest x2-cj POST "/sessions/$HCJ2/jobs/$J" '{"yield_ms": 0}'
nf_rest x2-cj "$J"
job_refused "$J" owner
sp_tool m2-r2 "$AFI" session_open '{"target": "dev-ssh", "open_key": "ci-r3", "run_id": "r2/again"}'
ok_tool m2-r2
HR2B=$(jqr m2-r2 .sc.handle)
sp_tool m2-x "$AFI" wait_event "{\"handle\": \"$HR2B\", \"job\": \"$JR\", \"run_id\": \"r2/again\", \"timeout_ms\": 0}"
nf_tool m2-x "$JR"
echo "ok: after a restart the owner reaches its jobs, and nobody else"

# 5. A spool made by hand, with no record.
JH=j-$(python3 -I -c 'import secrets; print(secrets.token_hex(12))')
mkdir -m 700 "$SPOOL/$JH"
printf 'hand-made\n' >"$SPOOL/$JH/out"
printf '0\n' >"$SPOOL/$JH/exit"
AF=$AFI
mark
rest x-hand POST "/sessions/$HCI2/jobs/$JH" '{"yield_ms": 0}'
nf_rest x-hand "$JH"
job_refused "$JH" unknown
echo "ok: a job with no record is not_found"

# The jobs end.
rest end-j POST "/sessions/$HCI2/jobs/$J" '{"signal": "KILL", "yield_ms": 5000}'
sp_tool end-jr "$AFI" shell_write "{\"handle\": \"$HR1B\", \"job\": \"$JR\", \"run_id\": \"r1/again\", \"signal\": \"KILL\", \"yield_ms\": 5000}"

#!/usr/bin/env bash
# Gate 20: handles bound to their run, in login mode with two connector tokens of alice's (ra for
# every tool on dev-ssh and lab-ssh, rb another actor) and a service principal ci (ops), whose REST
# and DPoP MCP calls come from salsa-dev's headers.
# - The schemas: every tool has the optional run_id with its pattern, session_close
#   included; malformed run_ids are invalid_request, and the longest RUN/LANE passes.
# - A handle opened in run ra (`ra/main`): `agent session open` logs run ra; it works for
#   ra/main and ra/sub-1, lanes with steps of their own, and two lanes of the run run side by side;
#   it is session_expired for rb/main, for no run_id and for `ra` (a lane of the unnamed run), with
#   every tool, session_close included, and stays open; the other token is still refused.
# - open_key per run: rb's and the unnamed run's opens with the same key open new sessions; a lane
#   of the unnamed run reopens the unnamed one, and ra/other reopens ra's; the same key on another
#   target in run ra is precondition_failed, and in run rc opens.
# - An unnamed handle refuses a named run, and takes a lane of its own run.
# - session_close by another lane of the session's run closes it.
# - REST is the unnamed run: a run's handle opened over MCP is session_expired there (jobs and
#   DELETE) and GET /sessions doesn't list it; a REST handle refuses a named run over MCP and takes
#   none.
set -euo pipefail
source "$REPO_ROOT/checks/20-connector-tokens-runs-and-jobs/lib.sh"
trap cleanup19 EXIT

conn_env
oauth_serve # opj's 41 requests go to one oauth.py; the two lanes' `op` and sp_tool's start their own
ALL=shell_run,shell_write,fs_read,fs_write,wait_event
mint ta "$ALICE" runs-a "$ALL" dev-ssh,lab-ssh
TA=$CT
mint tb "$ALICE" runs-b "$ALL" dev-ssh
TB=$CT
principal ci ops
AF=$W/ci.json
H0=sh-000000000000000000000000
rep() { printf "$1%.0s" $(seq "$2"); }

# 1. The schemas, and malformed run_ids.
opj tl mcp --token "$TA" tools/list
RE='^([A-Za-z0-9._:-]{1,64}/)?[A-Za-z0-9._:-]{1,64}$'
jqe tl '[.body.result.tools[].name] == ["session_open", "session_close", "shell_run", "shell_write", "fs_read", "fs_write", "wait_event"]
  and all(.body.result.tools[]; .inputSchema.properties.run_id.type == "string"
    and .inputSchema.properties.run_id.pattern == $re and (.inputSchema.required | index("run_id") | not))' --arg re "$RE"
n=0
for rid in "/x" "a/" "a/b/c" "a b" "$(rep r 65)" "$(rep r 64)/$(rep l 65)"; do
  n=$((n + 1))
  opj "bad$n" tool --token "$TA" shell_run "$(jq -nc --arg h "$H0" --arg r "$rid" '{handle: $h, cmd: "true", run_id: $r}')"
  err_tool "bad$n" invalid_request
done
opj longest tool --token "$TA" shell_run "$(jq -nc --arg h "$H0" --arg r "$(rep r 64)/$(rep l 64)" '{handle: $h, cmd: "true", run_id: $r}')"
err_tool longest session_expired
echo "ok: run_id's schema and grammar"

# 2. A handle in run ra: its lanes, and every other run refused.
mark
opj o1 tool --token "$TA" session_open '{"target": "dev-ssh", "open_key": "k1", "run_id": "ra/main"}'
ok_tool o1
jqe o1 '.sc.created == true and .sc.run_id == "ra/main"'
H1=$(jqr o1 .sc.handle)
since_has 'agent session open' "handle=\"?$H1" 'run="?ra"?( |$)' || fail "no 'agent session open' line for $H1 with run ra"
opj r1 tool --token "$TA" shell_run "{\"handle\": \"$H1\", \"run_id\": \"ra/main\", \"cmd\": \"echo one\", \"login\": false}"
ok_tool r1
jqe r1 '.sc.run_id == "ra/main" and .sc.step == "0.0.1" and .sc.exit_code == 0'
J1=$(jqr r1 .sc.job)
opj r2 tool --token "$TA" shell_run "{\"handle\": \"$H1\", \"run_id\": \"ra/sub-1\", \"cmd\": \"echo two\", \"login\": false}"
ok_tool r2
jqe r2 '.sc.run_id == "ra/sub-1" and .sc.step == "0.0.1" and .sc.exit_code == 0'
t0=$(stamp)
op tool --token "$TA" shell_run "{\"handle\": \"$H1\", \"run_id\": \"ra/p1\", \"cmd\": \"sleep 2\", \"login\": false}" >"$W/p1.json" &
p1=$!
op tool --token "$TA" shell_run "{\"handle\": \"$H1\", \"run_id\": \"ra/p2\", \"cmd\": \"sleep 2\", \"login\": false}" >"$W/p2.json" &
p2=$!
wait "$p1" || fail "the first lane's call failed"
wait "$p2" || fail "the second lane's call failed"
ms=$(ms_since "$t0")
ok_tool p1
ok_tool p2
jqe p1 '.sc.exit_code == 0'
jqe p2 '.sc.exit_code == 0'
((ms < 3500)) || fail "two lanes of run ra took $ms ms for two 2 s jobs: they didn't run side by side"
for rid in rb/main NONE ra; do
  for t in shell_run shell_write fs_read fs_write wait_event session_close; do
    case $t in
      shell_run) a='{"cmd": "true"}' ;;
      shell_write) a="{\"job\": \"$J1\"}" ;;
      fs_read) a='{"path": "/etc/hosts"}' ;;
      fs_write) a='{"path": "/tmp/runs20", "if_match": "absent", "content": "x"}' ;;
      wait_event) a="{\"job\": \"$J1\", \"timeout_ms\": 0}" ;;
      session_close) a='{}' ;;
    esac
    name="x-$t-${rid//\//_}"
    opj "$name" tool --token "$TA" "$t" "$(jq -nc --argjson a "$a" --arg h "$H1" --arg r "$rid" \
      '$a + {handle: $h} + (if $r == "NONE" then {} else {run_id: $r} end)')"
    err_tool "$name" session_expired
  done
done
opj still tool --token "$TA" wait_event "{\"handle\": \"$H1\", \"job\": \"$J1\", \"run_id\": \"ra/x\", \"timeout_ms\": 0}"
ok_tool still
jqe still '.sc.status == "exited"'
opj x-tb tool --token "$TB" shell_run "{\"handle\": \"$H1\", \"run_id\": \"ra/main\", \"cmd\": \"true\"}"
err_tool x-tb session_expired
echo "ok: run ra's handle takes its own lanes and refuses every other run and actor"

# 3. open_key per run.
opj o2 tool --token "$TA" session_open '{"target": "dev-ssh", "open_key": "k1", "run_id": "rb/main"}'
ok_tool o2
H2=$(jqr o2 .sc.handle)
jqe o2 '.sc.created == true'
[[ $H2 != "$H1" ]] || fail "run rb's open_key k1 gave run ra's session"
opj o3 tool --token "$TA" session_open '{"target": "dev-ssh", "open_key": "k1"}'
ok_tool o3
H3=$(jqr o3 .sc.handle)
jqe o3 '.sc.created == true'
[[ $H3 != "$H1" && $H3 != "$H2" ]] || fail "the unnamed run's open_key k1 gave another run's session"
opj o4 tool --token "$TA" session_open '{"target": "dev-ssh", "open_key": "k1", "run_id": "lane-x"}'
ok_tool o4
jqe o4 '.sc.handle == $h and .sc.created == false' --arg h "$H3"
opj o5 tool --token "$TA" session_open '{"target": "dev-ssh", "open_key": "k1", "run_id": "ra/other"}'
ok_tool o5
jqe o5 '.sc.handle == $h and .sc.created == false' --arg h "$H1"
opj o6 tool --token "$TA" session_open '{"target": "lab-ssh", "open_key": "k1", "run_id": "ra/main"}'
err_tool o6 precondition_failed
opj o7 tool --token "$TA" session_open '{"target": "lab-ssh", "open_key": "k1", "run_id": "rc/main"}'
ok_tool o7
echo "ok: open_key is per run"

# 4. An unnamed handle refuses a named run; session_close by another lane of the run.
opj x-h3 tool --token "$TA" shell_run "{\"handle\": \"$H3\", \"run_id\": \"ra/main\", \"cmd\": \"true\"}"
err_tool x-h3 session_expired
opj h3-lane tool --token "$TA" shell_run "{\"handle\": \"$H3\", \"run_id\": \"lane-y\", \"cmd\": \"true\", \"login\": false}"
ok_tool h3-lane
opj c2 tool --token "$TA" session_close "{\"handle\": \"$H2\", \"run_id\": \"rb/other\"}"
ok_tool c2
jqe c2 '.sc.closed == true'
opj c2-gone tool --token "$TA" shell_run "{\"handle\": \"$H2\", \"run_id\": \"rb/main\", \"cmd\": \"true\"}"
err_tool c2-gone session_expired
echo "ok: an unnamed handle, and session_close by its run"

# 5. REST is the unnamed run.
sp_tool m1 "$AF" session_open '{"target": "dev-ssh", "open_key": "s1", "run_id": "rs/main"}'
ok_tool m1
HS=$(jqr m1 .sc.handle)
rest r-hs POST "/sessions/$HS/jobs" '{"cmd": "true"}'
[[ $HTTP_STATUS == 410 ]] || fail "REST on run rs's handle answered $HTTP_STATUS, want 410: $(head -c 300 "$W/r-hs.body")"
api_error r-hs session_expired
rest r-del DELETE "/sessions/$HS"
[[ $HTTP_STATUS == 410 ]] || fail "REST's DELETE of run rs's handle answered $HTTP_STATUS, want 410"
rest r-open POST /sessions '{"target": "dev-ssh", "open_key": "s2"}'
[[ $HTTP_STATUS == 201 ]] || fail "POST /sessions answered $HTTP_STATUS: $(head -c 300 "$W/r-open.body")"
HR=$(jq -r .handle "$W/r-open.body")
rest r-list GET /sessions
[[ $HTTP_STATUS == 200 ]] || fail "GET /sessions answered $HTTP_STATUS"
jq -e --arg s "$HS" --arg r "$HR" '([.sessions[].handle] | index($r)) and ([.sessions[].handle] | index($s) | not)' \
  "$W/r-list.body" >/dev/null || fail "GET /sessions must list $HR and not $HS: $(head -c 400 "$W/r-list.body")"
sp_tool m2 "$AF" shell_run "{\"handle\": \"$HR\", \"run_id\": \"rs/main\", \"cmd\": \"true\"}"
err_tool m2 session_expired
sp_tool m3 "$AF" shell_run "{\"handle\": \"$HR\", \"cmd\": \"true\", \"login\": false}"
ok_tool m3
sp_tool m4 "$AF" shell_run "{\"handle\": \"$HS\", \"run_id\": \"rs/x\", \"cmd\": \"true\", \"login\": false}"
ok_tool m4
echo "ok: REST is the unnamed run"

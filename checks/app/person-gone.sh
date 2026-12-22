#!/usr/bin/env bash
# A person an admin turns off or removes has their agents' jobs stopped on the targets, as a kill
# stops them, black-box in login mode with the test IdP and sshd (gate 20's set-up: alice on dev-ssh
# and lab-ssh), carol an admin, and [admin] step_up = false (the IdP's sign-in isn't a passkey;
# step-up is the Rust tests' and app-step-up.spec.ts's).
# - alice's connector token runs `sleep` in a session open on dev-ssh, and in one on lab-ssh that it
#   closed (its job runs on, as when another node holds the session: only its record names it).
# - carol turns alice off (admin_user_put): once it answers, both jobs' processes are gone; the
#   audit log has agent.stopped by carol for the token's agent, because user.disabled, with its
#   session and its two jobs; the answer names no unreached target; and no kill is left in force.
# - carol turns her on, the token runs a job again, and carol removes her (admin_user_delete): once
#   it answers (`UserRemoved`, no unreached target), the job's processes are gone, audited because
#   user.removed.
set -euo pipefail
source "$REPO_ROOT/checks/22-kill-switch-budgets-and-rate-limits/lib.sh"
trap cleanup22 EXIT

conn_env "$(printf '[admin]\nstep_up = false')"
tcli grant-carol user grant carol@example.test admin
want_rc grant-carol 0
cookie_of carol@example.test
CAROL=$COOKIE
CU=$(user_id carol@example.test)
export AU CU

admin() { # METHOD PATH [CURL ARGS...]: /api/v1/admin/PATH as carol, same-origin
  local m=$1 p=$2
  shift 2
  req "$m" "/api/v1/admin/$p" -H "Cookie: __Host-salsa_session=$CAROL" -H 'Sec-Fetch-Site: same-origin' "$@"
}
want() { # STATUS
  [[ $HTTP_STATUS == "$1" ]] || fail "$LAST answered $HTTP_STATUS, want $1: $(head -c 400 "$RESP")"
}
j() { jq -nc "$@"; }
opened() { # NAME TARGET: session_open as the token; sets HO
  mj "$1" call --token "$T" session_open "$(j --arg t "$2" --arg k "$1" '{target: $t, open_key: $k}')"
  complete "$1"
  HO=$(jqr "$1" .sc.handle)
}
started() { # NAME HANDLE CMD: shell_run with yield_ms 0; sets JO
  mj "$1" call --token "$T" shell_run "$(j --arg h "$2" --arg c "$3" '{handle: $h, cmd: $c, yield_ms: 0}')"
  complete "$1"
  JO=$(job_of "$1")
}
stopped() { # BECAUSE SESSIONS JOBS: the audit's agent.stopped for the token's agent, as carol
  audit_has agent.stopped "^$CU\$" "^$AGENT\$" \
    ".because == \"$1\" and .sessions == $2 and .jobs == $3 and .unreached == []"
}

mint gone "$ALICE" gone shell_run dev-ssh,lab-ssh
T=$CT
AGENT=$(tp "$CT_ID" "$AU")
export AGENT

# --- Turned off: the jobs of its open session and of its closed one stop before the answer ---------
opened o1 dev-ssh
started r1 "$HO" "sleep 611"
J1=$JO
opened o2 lab-ssh
H2=$HO
started r2 "$H2" "sleep 612"
J2=$JO
mj c2 call --token "$T" session_close "$(j --arg h "$H2" '{handle: $h}')"
complete c2
until_alive 10 "$J1" "$J2"
admin PUT "users/$AU" -H 'Content-Type: application/json' -H 'If-Match: *' \
  --data-binary '{"roles": ["lab", "ops"], "disabled": true}'
want 200
[[ $(jq -c .unreached "$RESP") == '[]' ]] || fail "turning alice off named unreached targets: $(head -c 400 "$RESP")"
all_gone "$J1" "$J2"
stopped user.disabled 1 2
[[ -z $(kill_rows "$AGENT") ]] || fail "a kill was left for $AGENT: $(kill_rows "$AGENT")"
echo "ok: turning alice off stopped her agent's jobs on both targets before the answer, audited"

# --- Removed: the same ----------------------------------------------------------------------------
admin PUT "users/$AU" -H 'Content-Type: application/json' -H 'If-Match: *' \
  --data-binary '{"roles": ["lab", "ops"], "disabled": false}'
want 200
opened o3 dev-ssh
started r3 "$HO" "sleep 613"
J3=$JO
until_alive 10 "$J3"
admin DELETE "users/$AU" -H 'If-Match: *'
want 200
[[ $(jq -c . "$RESP") == '{"unreached":[]}' ]] || fail "removing alice answered $(head -c 400 "$RESP")"
all_gone "$J3"
stopped user.removed 1 1
echo "ok: removing alice stopped her agent's job before the answer, audited"

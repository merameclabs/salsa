# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Gate 21 helpers, on top of gate 20's (which bring gates 19, 14, 13, 11, 10, 01 and 00's): tagged
# targets, policies, the scripted MCP client (mcp21.py), held calls, and the audit's decisions.
#
#   C21                          this directory
#   m21 ARGS...                  python3 -I mcp21.py --base $PUBLIC --ca $CA ARGS…
#   mj NAME ARGS...              m21 ARGS…, its JSON in $W/NAME.json; fails unless it exits 0
#   m21_serve                    after PUBLIC and CA are set: one mcp21.py (its `serve`) for the
#                                rest of the script, as gate 19's oauth_serve is for opj. mj then
#                                sends it each request, with the same answer and failure, without
#                                a Python's start for each; in a subshell (or `m21 … &`), mj and
#                                m21 start a Python as before
#   tagged NAME ROLE TAG...      `salsa target add --replace` NAME on the test sshd (allowed in its
#                                principals file), with ROLE and each TAG
#   policy_file NAME TEXT...     writes $W/NAME.cedar: the built-in policy, then each TEXT line
#   policy_set NAME              `salsa policy set $W/NAME.cedar`; fails unless it exits 0; sets PH
#                                (the new version's sha256)
#   policy_hash                  the sha256 of the policy in force (`salsa policy show --json`)
#   held NAME                    $W/NAME.json (mj … call) is an input_required with a requestState;
#                                sets AP (its approval's id) and ST (its requestState)
#   needs_confirm NAME           $W/NAME.json is the tool error approval_required, with its
#                                approval; sets AP
#   complete NAME                $W/NAME.json is a complete result that isn't an error
#   tool_err NAME CODE           $W/NAME.json is a complete result, the tool error CODE
#   rpc_err NAME REASON          $W/NAME.json is the JSON-RPC error -32602 for a requestState
#                                refused with REASON
#   decided ACTOR TARGET FILTER  within 3 s, a policy.decided entry by ACTOR (exact) about TARGET
#                                (exact) whose detail passes FILTER (jq)
#   decisions ACTOR              how many policy.decided entries ACTOR has
#   canon ARGS                   the canonical arguments' SHA-256 (hex)
source "$REPO_ROOT/checks/20-connector-tokens-runs-and-jobs/lib.sh"

C21=$REPO_ROOT/checks/21-per-action-policy-and-confirm
AP=""
ST=""
PH=""

M21_PID="" # m21_serve's process, the shell that started it, and the ends of its two pipes
M21_SHELL=""
M21_W=""
M21_R=""

m21() { python3 -I "$C21/mcp21.py" --base "${PUBLIC:?}" --ca "${CA:?}" "$@"; }

m21_serve() {
  [[ -z $M21_PID ]] || fail "m21_serve: called twice"
  # The pipes' ends are copied, as oauth_serve's are.
  coproc M21_SERVE { exec python3 -I "$C21/mcp21.py" --base "${PUBLIC:?}" --ca "${CA:?}" serve; }
  M21_PID=$M21_SERVE_PID
  M21_SHELL=$BASHPID
  exec {M21_R}<&"${M21_SERVE[0]}" {M21_W}>&"${M21_SERVE[1]}"
  bg_add "$M21_PID"
}

mj() { # NAME ARGS...
  local name=$1
  shift
  if [[ -n $M21_PID && $BASHPID == "$M21_SHELL" ]]; then
    serve_send mcp21.py "$M21_PID" "$M21_W" "$M21_R" "$name" "$@"
    return 0
  fi
  m21 "$@" >"$W/$name.json" 2>"$W/$name.err" || fail "mcp21.py $* ($name) failed: $(tail -c 600 "$W/$name.err")"
}

tagged() { # NAME ROLE TAG...
  local name=$1 role=$2 t tags=()
  shift 2
  for t in "$@"; do tags+=(--tag "$t"); done
  sshd_allow "$name"
  tcli "add-$name" target add "$name" --host 127.0.0.1 --port "$SSHD_PORT" --user "$SSHD_USER" \
    --host-key "$SSHD_HOSTKEY" --role "$role" "${tags[@]}" --replace
  want_rc "add-$name" 0
}

policy_file() { # NAME TEXT...
  local name=$1
  shift
  "$SALSA_BIN" policy show --built-in >"$W/$name.cedar" </dev/null || fail "salsa policy show --built-in failed"
  printf '\n%s\n' "$@" >>"$W/$name.cedar"
}

policy_set() { # NAME
  tcli "set-$1" policy set "$W/$1.cedar"
  want_rc "set-$1" 0
  PH=$(grep -o 'sha256 [0-9a-f]\{64\}' "$W/set-$1.out" | cut -d' ' -f2)
  [[ $PH == $(sha256sum "$W/$1.cedar" | cut -d' ' -f1) ]] ||
    fail "salsa policy set $1 printed '$(cat "$W/set-$1.out")', not the file's sha256"
}

policy_hash() {
  SALSA_STATE_DIR=$STATE "$SALSA_BIN" policy show --json </dev/null | jq -er .sha256 || fail "salsa policy show --json failed"
}

held() { # NAME
  jqe "$1" '.status == 200 and .result_type == "input_required" and (.state | type == "string" and length > 0)
    and .is_error == null and .sc == null'
  ST=$(jqr "$1" .state)
  AP=$(jq -r '(.inputs.confirm.params.url // "") | capture("/app/confirmations/(?<a>ap-[0-9a-f]{24})$").a // empty' "$W/$1.json")
  [[ -n $AP ]] || fail "$1: no ap-… id in the elicitation's URL: $(head -c 600 "$W/$1.json")"
}

needs_confirm() { # NAME
  jqe "$1" '.status == 200 and .result_type == "complete" and .is_error == true
    and .sc.code == "approval_required" and .sc.retryable == true
    and (.sc.approval | keys_unsorted == ["id", "expires_at", "url"])
    and (.sc.approval.id | test("^ap-[0-9a-f]{24}$"))
    and .sc.approval.url == ($p + "/app/confirmations/" + .sc.approval.id)' --arg p "$PUBLIC"
  AP=$(jqr "$1" .sc.approval.id)
}

complete() { # NAME
  jqe "$1" '.status == 200 and .result_type == "complete" and .is_error == false and .error == null'
}

tool_err() { # NAME CODE
  jqe "$1" '.status == 200 and .result_type == "complete" and .is_error == true and .sc.code == $c' --arg c "$2"
}

rpc_err() { # NAME REASON
  jqe "$1" '.status == 200 and .error.code == -32602 and (.error.message | endswith("(" + $r + ")"))
    and .result_type == null' --arg r "$2"
}

decided() { # ACTOR TARGET FILTER
  audit_has policy.decided "^$(regex_quote "$1")\$" "^$(regex_quote "$2")\$" "$3"
}

decisions() { # ACTOR
  "$SALSA_BIN" audit list --json --limit 0 --state-dir "$STATE" </dev/null |
    jq --arg a "$1" '[.entries[] | select(.action == "policy.decided" and .actor == $a)] | length'
}

canon() { m21 canon "$1" | jq -r .args; }

#!/usr/bin/env bash
# Gate 23: the live sandboxes. A --dev server with a file witness and a vault secret, a terminal
# session and an agent session open. Then, for the keys process, the dialer, the edge, the
# supervisor and both adapters, in that order (each part prints `ok: PROCESS`):
# - /proc: Seccomp 2, NoNewPrivs 1, no permitted, effective or ambient capability, a core limit of
#   0; each child has more seccomp filters than the supervisor, so it added its own to the tree's;
#   the keys process and the adapters aren't dumpable, and the others are;
# - one `sandbox applied` line naming the process (one per adapter), with landlock=full and
#   seccomp=on, and namespaces=user,net for the keys process and the adapters;
# - its profile digest equals what `salsa-dev sandbox PROCESS --describe` builds for the same
#   inputs, so the probes in denials.sh and tripwires.sh test the profile that runs;
# - `compartments off` with the server's uid.
# Then the agent session still runs a job.
set -euo pipefail
source "$REPO_ROOT/checks/23-compartments-hardening/lib.sh"
trap jobs_cleanup EXIT

env23
hold_terminal T 60000
api POST /sessions '{"target":"dev-ssh"}'
expect 201
H=$(jq -r .handle "$RESP")
api POST "/sessions/$H/jobs" '{"cmd":"echo live-ok"}'
expect 201
jq -e '.status == "exited" and (.head | contains("live-ok"))' "$RESP" >/dev/null ||
  fail "the agent session's job: $(head -c 300 "$RESP")"
A=""
for p in $(tree_role adapter); do
  if [[ $p != "$T_PID" ]]; then A=$p; fi
done
[[ -n $A ]] || fail "the agent session has no adapter"
A_SID=$(session_of "$A")
S=$SALSA_PID
K=$(tree_role keys)
D=$(tree_role dialer)
E=$(tree_role edge)
[[ -n $K && -n $D && -n $E ]] || fail "salsa serve lacks a keys, dialer or edge child: keys '$K', dialer '$D', edge '$E'"
SUP_FILTERS=$(status_of "$S" Seccomp_filters)
[[ $SUP_FILTERS =~ ^[0-9]+$ ]] && ((SUP_FILTERS >= 2)) ||
  fail "the supervisor has Seccomp_filters '$SUP_FILTERS', want at least 2 (the tree's filters A and B)"

proc_ok() { # PID WHAT DUMPABLE(yes|no) CHILD(yes|no)
  local p=$1 what=$2 c v owner core
  v=$(status_of "$p" Seccomp)
  [[ $v == 2 ]] || fail "$what ($p): Seccomp is '$v', want 2 (filter mode)"
  v=$(status_of "$p" NoNewPrivs)
  [[ $v == 1 ]] || fail "$what ($p): NoNewPrivs is '$v', want 1"
  for c in CapPrm CapEff CapAmb; do
    v=$(status_of "$p" "$c")
    [[ $v == 0000000000000000 ]] || fail "$what ($p): $c is '$v', want no capabilities"
  done
  core=$(awk '/^Max core file size/ { print $5, $6 }' "/proc/$p/limits")
  [[ $core == "0 0" ]] || fail "$what ($p): the core file size limit is '$core', want '0 0'"
  owner=$(stat -c %u "/proc/$p/status")
  if [[ $3 == yes ]]; then
    [[ $owner == "$(id -u)" ]] || fail "$what ($p) isn't dumpable; it stays dumpable, for the gate's /proc reads"
  else
    [[ $owner != "$(id -u)" ]] || fail "$what ($p) is dumpable (/proc/$p/status is uid $owner's); it must not be"
  fi
  if [[ $4 == yes ]]; then
    v=$(status_of "$p" Seccomp_filters)
    [[ $v =~ ^[0-9]+$ ]] && ((v > SUP_FILTERS)) ||
      fail "$what ($p) has Seccomp_filters '$v', no more than the supervisor's $SUP_FILTERS: it added no filter of its own"
  fi
}

line_ok() { # PROCESS [REGEX...]: exactly one `sandbox applied` line for PROCESS, with them
  local process=$1 n
  shift
  n=$(log_count 'sandbox applied' "process=\"?$process\"?( |\$)" 'landlock="?full' 'seccomp="?on' \
    'profile="?[0-9a-f]{16}' "$@")
  [[ $n == 1 ]] || fail "want one 'sandbox applied' line for process=$process with landlock=full, seccomp=on and a profile${*:+ and $*}; found $n: $(grep 'sandbox applied' "$SALSA_STATE/stderr" | grep "$process" | head -n 3)"
}

digest_ok() { # PROCESS
  local live probe
  live=$(live_profile "$1") || fail "no single profile digest for process=$1 in the log"
  sb "$1" --describe
  ((SB_RC == 0)) || fail "salsa-dev sandbox $1 --describe exited $SB_RC: $(tail -c 400 "$W/sb.err")"
  probe=$(jq -r '.profile // empty' "$W/sb.json")
  [[ $live == "$probe" ]] ||
    fail "the live $1's profile is $live, but salsa-dev sandbox $1 builds ${probe:-nothing} for the same inputs. Its description: $(jq -r '.description // empty' "$W/sb.json" | head -c 800)"
}

proc_ok "$K" "the keys process" no yes
line_ok keys 'namespaces="?user,net'
digest_ok keys
echo "ok: keys"

proc_ok "$D" "the dialer" yes yes
line_ok dialer
digest_ok dialer
echo "ok: dialer"

proc_ok "$E" "the edge" yes yes
line_ok edge
digest_ok edge
echo "ok: edge"

proc_ok "$S" "the supervisor" yes no
line_ok supervisor
digest_ok supervisor
log_has 'compartments off' "uid=\"?$(id -u)\"?( |\$)" ||
  fail "no 'compartments off' line with uid=$(id -u): $(grep -i compartments "$SALSA_STATE/stderr" | head -n 3)"
echo "ok: supervisor"

for pair in "$T_PID:$T_SID:the terminal session's adapter" "$A:$A_SID:the agent session's adapter"; do
  IFS=: read -r p sid what <<<"$pair"
  proc_ok "$p" "$what" no yes
  log_has 'sandbox applied' "$(regex_quote "$sid")" 'process="?adapter"?( |$)' 'landlock="?full' 'seccomp="?on' \
    'namespaces="?user,net' 'profile="?[0-9a-f]{16}' ||
    fail "$what: no 'sandbox applied' line with process=adapter, session $sid, landlock=full, seccomp=on, namespaces=user,net and a profile"
done
live_profile adapter >/dev/null || fail "the adapters' 'sandbox applied' lines don't name one profile"
echo "ok: adapters"

# Still working after all of that.
api POST "/sessions/$H/jobs" '{"cmd":"echo still-ok"}'
expect 201
jq -e '.head | contains("still-ok")' "$RESP" >/dev/null || fail "the agent session stopped working: $(head -c 300 "$RESP")"
echo ok

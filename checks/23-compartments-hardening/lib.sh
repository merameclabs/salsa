# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Gate 23 helpers, on top of gate 09's (and so 05's, 01's and 00's).
#
#   env23 [TOML]                the test sshd; a config $CFG with TOML first, then a file witness
#                               ($WITNESS) and dev-ssh; salsa serve --dev on it; then a vault secret,
#                               probe-secret, bound to dev-ssh ($VAULT_FILE). Sets TARGET_HOME too
#   sb PROCESS ARGS...          `salsa-dev sandbox PROCESS` with this server's inputs, then ARGS;
#                               stdout in $W/sb.json, stderr in $W/sb.err, the exit status in SB_RC
#   sb_ok PROCESS OP ARG        the op succeeds under PROCESS's profile
#   sb_errno PROCESS ERRNO OP ARG   the op fails with ERRNO under it
#   sb_killed PROCESS OP ARG    its seccomp kills the probe (SIGSYS: status 159)
#   live_profile PROCESS        the profile digest of salsa serve's `sandbox applied` line(s) for
#                               PROCESS; fails unless they all name the same one
#   log_count REGEX...          how many lines of salsa serve's stderr match every regex
#   delegated_parent [cpu]      the nearest writable cgroup above this shell's whose
#                               cgroup.subtree_control has memory and pids (and cpu, when asked)
#   make_cgroup [cpu]           makes $CG under delegated_parent ($REL is its path below
#                               /sys/fs/cgroup), and $W/salsa-in-cgroup, which moves itself into $CG,
#                               then execs $SALSA_BIN: salsa serve alone in a delegated cgroup, as a
#                               systemd service with Delegate=yes runs it
#   remove_cgroup               removes $CG and the session cgroups left in it
source "$REPO_ROOT/checks/09-compartments/lib.sh"

CFG=""
WITNESS=""
VAULT_FILE=""
CG=""
REL=""
SB_RC=0

env23() { # [TOML]
  sshd_start
  TARGET_HOME=$SSHD_DIR/home
  CFG=$W/salsa.toml
  WITNESS=$W/witness.jsonl
  {
    if [[ -n ${1:-} ]]; then printf '%s\n\n' "$1"; fi
    printf '[[witness]]\nname = "probe-file"\nkind = "file"\npath = "%s"\n\n' "$WITNESS"
    target_toml dev-ssh "$SSHD_PORT" "$SSHD_HOSTKEY"
  } >"$CFG"
  salsa_start --config "$CFG"
  serve_env
  printf 'probe-secret-value\n' |
    "$SALSA_BIN" secret set probe-secret --target dev-ssh --state-dir "$SALSA_STATE" >"$W/secret.out" 2>&1 ||
    fail "salsa secret set failed: $(tail -c 300 "$W/secret.out")"
  VAULT_FILE=$SALSA_STATE/keys/vault/probe-secret.json
  [[ -f $VAULT_FILE ]] || fail "the vault has no $VAULT_FILE: $(ls "$SALSA_STATE/keys/vault" 2>&1)"
}

sb() { # PROCESS ARGS...
  local process=$1
  shift
  SB_RC=0
  "$DEV" sandbox "$process" --state-dir "$SALSA_STATE" --config "$CFG" --dev --web-root "$REPO_ROOT/web/dist" \
    --program "$(realpath "$SALSA_BIN")" "$@" >"$W/sb.json" 2>"$W/sb.err" </dev/null || SB_RC=$?
}

_sb_what() { echo "salsa-dev sandbox $*"; }

sb_ok() { # PROCESS OP ARG
  sb "$@"
  ((SB_RC == 0)) || fail "$(_sb_what "$@") exited $SB_RC, want 0. stderr: $(tail -c 400 "$W/sb.err")"
  jq -e --arg p "$1" --arg op "$2" '.process == $p and .op == $op and .ok == true and (.profile | test("^[0-9a-f]{16}$"))' \
    "$W/sb.json" >/dev/null || fail "$(_sb_what "$@"): want ok, got: $(head -c 400 "$W/sb.json")"
}

sb_errno() { # PROCESS ERRNO OP ARG
  local process=$1 errno=$2
  shift 2
  sb "$process" "$@"
  ((SB_RC == 0)) || fail "$(_sb_what "$process" "$@") exited $SB_RC, want 0 with errno $errno. stderr: $(tail -c 400 "$W/sb.err")"
  jq -e --arg e "$errno" '.ok == false and .errno == $e' "$W/sb.json" >/dev/null ||
    fail "$(_sb_what "$process" "$@"): want errno $errno, got: $(head -c 400 "$W/sb.json")"
}

sb_killed() { # PROCESS OP ARG
  sb "$@"
  ((SB_RC == 159)) || fail "$(_sb_what "$@") exited $SB_RC, want 159 (killed by SIGSYS). stdout: $(head -c 300 "$W/sb.json"); stderr: $(tail -c 300 "$W/sb.err")"
}

live_profile() { # PROCESS
  python3 -I - "${LOG_FILE:-$SALSA_STATE/stderr}" "$1" <<'PY'
import re
import sys

want = sys.argv[2]
found = []
with open(sys.argv[1], errors="replace") as f:
    for line in f:
        if "sandbox applied" not in line:
            continue
        p = re.search(r'process="?([a-z]+)"?(\s|$)', line)
        d = re.search(r'profile="?([0-9a-f]{16})"?(\s|$)', line)
        if p and p.group(1) == want:
            found.append(d.group(1) if d else None)
if not found or None in found or len(set(found)) != 1:
    sys.exit(f"want one profile digest on the 'sandbox applied process={want}' lines, found {found}")
print(found[0])
PY
}

log_count() { # REGEX...
  python3 -I - "${LOG_FILE:-$SALSA_STATE/stderr}" "$@" <<'PY'
import re
import sys

pats = [re.compile(p) for p in sys.argv[2:]]
with open(sys.argv[1], errors="replace") as f:
    print(sum(1 for line in f if all(p.search(line) for p in pats)))
PY
}

delegated_parent() { # [cpu]
  local own cand c ok
  local -a need=(memory pids)
  if [[ ${1:-} == cpu ]]; then need+=(cpu); fi
  own=$(awk -F: '$1 == "0" { print $3 }' /proc/self/cgroup)
  [[ -n $own ]] || return 1
  cand=$(dirname "/sys/fs/cgroup$own")
  while [[ $cand == /sys/fs/cgroup/* ]]; do
    if [[ -w $cand && -w $cand/cgroup.procs ]]; then
      ok=1
      for c in "${need[@]}"; do
        grep -qw "$c" "$cand/cgroup.subtree_control" 2>/dev/null || ok=0
      done
      if ((ok == 1)); then
        echo "$cand"
        return 0
      fi
    fi
    cand=$(dirname "$cand")
  done
  return 1
}

make_cgroup() { # [cpu]
  local parent
  parent=$(delegated_parent "${1:-}") ||
    fail "no writable cgroup above /sys/fs/cgroup$(awk -F: '$1 == "0" { print $3 }' /proc/self/cgroup) has ${1:+cpu, }memory and pids in its cgroup.subtree_control; run the gate from a shell under user@$(id -u).service"
  CG=$parent/salsa-gate23-$$-$RANDOM
  mkdir "$CG"
  REL=${CG#/sys/fs/cgroup}
  printf '#!/bin/sh\necho $$ >"%s/cgroup.procs" || exit 97\nexec "%s" "$@"\n' "$CG" "$SALSA_BIN" >"$W/salsa-in-cgroup"
  chmod +x "$W/salsa-in-cgroup"
}

remove_cgroup() {
  [[ -n ${CG:-} && -d $CG ]] || return 0
  local d
  for d in "$CG"/*/; do rmdir "$d" 2>/dev/null || true; done
  rmdir "$CG" 2>/dev/null || true
}

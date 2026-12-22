#!/usr/bin/env bash
# Gate 23: [compartments]' refusals, every one an unprivileged user can reach. Each run of salsa
# serve must exit 1 with `salsa serve: MESSAGE` on stderr, before it prints a startup line.
# - As this user: [compartments] is refused, since salsa serve doesn't run as root; a malformed
#   table is refused first, by its form.
# - As root, through `$SALSA_UNSHARE --map-root-user` (uid 0 with one mapped uid): no config, or a
#   config without [compartments]; a missing or unknown key; an account that doesn't exist; root as
#   the account; ranges that aren't FIRST-LAST within 1000–4294967294; a range holding the account's
#   uid; a state directory that is missing, or isn't the account's.
# Distinct uids need a root VM, which this check doesn't have.
set -euo pipefail
source "$REPO_ROOT/checks/23-compartments-hardening/lib.sh"
trap cleanup EXIT

[[ -n ${SALSA_UNSHARE:-} && -x $SALSA_UNSHARE ]] ||
  fail "SALSA_UNSHARE (the dev shell's util-linux unshare) is missing; run the gate in the dev shell"
getent passwd nobody >/dev/null || fail "this host has no account nobody, which the check uses"
getent passwd root >/dev/null || fail "this host has no account root"
NOBODY_UID=$(getent passwd nobody | cut -d: -f3)
NOBODY_GID=$(getent passwd nobody | cut -d: -f4)
GOOD_RANGE="200000-200999"
STATE=$W/state
mkdir -p "$STATE"

refused() { # AS(user|root) STATE CONFIG(-: none) MESSAGE
  local as=$1 st=$2 cfg=$3 msg=$4 rc=0
  local -a args=(serve --dev --listen 127.0.0.1:0 --state-dir "$st" --web-root "$REPO_ROOT/web/dist")
  if [[ $cfg != - ]]; then args+=(--config "$cfg"); fi
  if [[ $as == root ]]; then
    timeout 20 "$SALSA_UNSHARE" --map-root-user -- "$SALSA_BIN" "${args[@]}" >"$W/serve.out" 2>"$W/serve.err" </dev/null || rc=$?
  else
    timeout 20 "$SALSA_BIN" "${args[@]}" >"$W/serve.out" 2>"$W/serve.err" </dev/null || rc=$?
  fi
  local shown="as $as, with no config"
  if [[ $cfg != - ]]; then shown="as $as, with $(tr '\n' ' ' <"$cfg")"; fi
  ((rc == 1)) || fail "$shown: salsa serve exited $rc, want 1. stderr: $(tail -c 500 "$W/serve.err")"
  grep -qxF "salsa serve: $msg" "$W/serve.err" ||
    fail "$shown: no line 'salsa serve: $msg'. stderr: $(tail -c 600 "$W/serve.err")"
  [[ ! -s $W/serve.out ]] || fail "$shown: salsa serve printed a startup line before refusing: $(head -c 200 "$W/serve.out")"
}

config() { # LINE...: a config file with these lines; prints its path
  local f
  f=$(mktemp "$W/compartments.XXXXXX")
  printf '%s\n' "$@" >"$f"
  echo "$f"
}

# As this user.
refused user "$STATE" "$(config '[compartments]' 'user = "nobody"' "adapter_uids = \"$GOOD_RANGE\"")" \
  "[compartments] gives each adapter a uid of its own, which needs salsa serve to run as root; it runs as uid $(id -u)"
refused user "$STATE" "$(config '[compartments]' 'user = "nobody"' 'adapter_uids = "x"')" \
  '[compartments] adapter_uids is "x"; it must be a range FIRST-LAST of uids from 1000 to 4294967294'
echo "ok: unprivileged"

# As root (uid 0 in a user namespace). The state directory, made by this user, is root's there.
ROOT_NEEDS='salsa serve runs as root, so the config needs [compartments] with user and adapter_uids: only the supervisor runs as root'
refused root "$STATE" - "$ROOT_NEEDS"
refused root "$STATE" "$(config '[cgroups.agent]' 'pids_max = 32')" "$ROOT_NEEDS"
refused root "$STATE" "$(config '[compartments]' 'user = "nobody"')" \
  '[compartments] needs both user and adapter_uids'
refused root "$STATE" "$(config '[compartments]' 'user = "nobody"' "adapter_uids = \"$GOOD_RANGE\"" 'uids = 5')" \
  '[compartments] has no key uids'
refused root "$STATE" "$(config '[compartments]' 'user = "salsa-no-such-account-23"' "adapter_uids = \"$GOOD_RANGE\"")" \
  "[compartments] user salsa-no-such-account-23 isn't an account on this host"
refused root "$STATE" "$(config '[compartments]' 'user = "root"' "adapter_uids = \"$GOOD_RANGE\"")" \
  '[compartments] user root is uid 0; it must be an unprivileged account'
for bad in '"70000"' '"300000-200000"' '"100-2000"' '"200000-4294967295"' '200000'; do
  refused root "$STATE" "$(config '[compartments]' 'user = "nobody"' "adapter_uids = $bad")" \
    "[compartments] adapter_uids is $bad; it must be a range FIRST-LAST of uids from 1000 to 4294967294"
done
# N names the account's uid when the range holds it, else its gid.
lo=$((NOBODY_UID - 10))
hi=$((NOBODY_UID + 10))
refused root "$STATE" "$(config '[compartments]' 'user = "nobody"' "adapter_uids = \"$lo-$hi\"")" \
  "[compartments] adapter_uids $lo-$hi holds $NOBODY_UID, user nobody's uid or gid"
if ((NOBODY_GID != NOBODY_UID && NOBODY_GID >= 1010)); then
  lo=$((NOBODY_GID - 10))
  hi=$((NOBODY_GID + 10))
  if ((NOBODY_UID < lo || NOBODY_UID > hi)); then
    refused root "$STATE" "$(config '[compartments]' 'user = "nobody"' "adapter_uids = \"$lo-$hi\"")" \
      "[compartments] adapter_uids $lo-$hi holds $NOBODY_GID, user nobody's uid or gid"
  fi
fi
GOOD=$(config '[compartments]' 'user = "nobody"' "adapter_uids = \"$GOOD_RANGE\"")
refused root "$W/no-such-state" "$GOOD" \
  "the state directory $W/no-such-state doesn't exist; with [compartments], make it for user nobody first: install -d -o nobody -m 0700 $W/no-such-state"
refused root "$STATE" "$GOOD" \
  "the state directory $STATE belongs to uid 0; with [compartments] it must belong to user nobody (uid $NOBODY_UID): chown -R nobody $STATE"
echo "ok: root"
echo ok

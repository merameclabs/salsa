#!/usr/bin/env bash
# Gate 09: the dialer's destination policy, end to end. Every row of the policy table, through POST
# /api/v1/sessions: 403 target_denied (not retryable), with the rule in the message and a `dial
# denied` log line whose decision took under 1 s (its `ms`: a denial never tries a connection
# first). Allowed targets by IP and by name work and log `dialed`; a closed port and an
# unresolvable name are 503 target_unavailable. SWP's Open fails with target_denied too, and
# denials leave no adapter behind.
#
# The whole denial within 1 s, as a client sees it, is timing: with `--measure` this prints the
# slowest denial request's own time (API_MS), `{"denial_ms": {"max": MS, "n": N}}`, for the gate's
# measure line, which runs alone. Beside other checks it can't hold: every open writes and syncs
# its recording's header before its adapter starts, and on a shared disk
# busy with links that alone has taken over a second.
set -euo pipefail
source "$REPO_ROOT/checks/09-compartments/lib.sh"
trap jobs_cleanup EXIT
MEASURE=0
if [[ ${1:-} == --measure ]]; then
  MEASURE=1
  exec 3>&1 1>&2 # stdout is the measure's JSON alone
fi

sshd_start
# shellcheck disable=SC2034  # gate 05's jobs_cleanup (target_kill) reads it
TARGET_HOME=$SSHD_DIR/home
EDGE_PORT=$(held_port)
closed_port CLOSED

# NAME HOST PORT EXPECT, where EXPECT is `ok`, `unavailable`, or the rule that denies it.
CASES=(
  "dev-ssh 127.0.0.1 $SSHD_PORT ok"
  "by-name localhost $SSHD_PORT ok"
  "metadata 169.254.169.254 22 metadata"
  "metadata-ecs 169.254.170.2 22 metadata"
  "metadata-alibaba 100.100.100.200 22 metadata"
  "metadata-azure 168.63.129.16 22 metadata"
  "metadata-v6 fd00:ec2::254 22 metadata"
  "metadata-mapped ::ffff:169.254.169.254 22 metadata"
  "link-local 169.254.10.1 22 link-local"
  "link-local-v6 fe80::1 22 link-local"
  "unspecified 0.0.0.0 $SSHD_PORT unspecified"
  "unspecified-v6 :: $SSHD_PORT unspecified"
  "multicast 224.0.0.1 22 multicast"
  "self 127.0.0.1 $EDGE_PORT salsa"
  "self-loopback 127.0.0.2 $EDGE_PORT salsa"
  "self-name localhost $EDGE_PORT salsa"
  "closed-port 127.0.0.1 $CLOSED unavailable"
  "nxdomain salsa-gate.invalid 22 unavailable"
)
# No keys: sessions log in with certificates, for the principals the sshd lists.
for c in "${CASES[@]}"; do
  read -r n h p _ <<<"$c"
  sshd_allow "$n"
  printf '[[target]]\nname = "%s"\nkind = "ssh"\nhost = "%s"\nport = %s\nuser = "%s"\nhost_key_sha256 = "%s"\n\n' \
    "$n" "$h" "$p" "$SSHD_USER" "$SSHD_HOSTKEY"
done >"$W/salsa.toml"
SALSA_LISTEN=127.0.0.1:$EDGE_PORT salsa_start --config "$W/salsa.toml"
serve_env
[[ $SALSA_URL == "https://127.0.0.1:$EDGE_PORT" ]] || fail "salsa serve listens at $SALSA_URL, not port $EDGE_PORT"

opened=0 denials=0 slowest=0
for c in "${CASES[@]}"; do
  read -r n h p want <<<"$c"
  api POST /sessions "{\"target\":\"$n\"}"
  case $want in
    ok)
      expect 201
      opened=$((opened + 1))
      handle=$(jq -r .handle "$RESP")
      api POST "/sessions/$handle/jobs" '{"cmd":"echo dialed-ok"}'
      expect 201
      jq -e '.head | contains("dialed-ok")' "$RESP" >/dev/null || fail "$n: the session's job: $(head -c 300 "$RESP")"
      log_has '\bdialed\b' "target=\"?$n\"?( |$)" "127\\.0\\.0\\.1:$SSHD_PORT" ||
        fail "$n: no 'dialed' log line naming the target and 127.0.0.1:$SSHD_PORT"
      ;;
    unavailable)
      expect 503 target_unavailable true
      ;;
    *)
      expect 403 target_denied false
      jq -e --arg r "($want)" '.error.message | contains($r)' "$RESP" >/dev/null ||
        fail "$n: the message doesn't name the rule ($want): $(jq -r .error.message "$RESP")"
      log_has 'dial denied' "target=\"?$n\"?( |$)" "rule=\"?$want\"?( |$)" ||
        fail "$n: no 'dial denied' log line with target $n and rule $want"
      decided=$({ grep -E "dial denied .*target=\"?$n\"?( |$)" "${LOG_FILE:-$SALSA_STATE/stderr}" |
        grep -oE '\bms=[0-9]+' | tail -n 1; } || true)
      [[ -n $decided ]] || fail "$n: its 'dial denied' line has no ms"
      ((${decided#ms=} < 1000)) || fail "$n: the dialer took ${decided#ms=} ms to deny it; want < 1 s"
      denials=$((denials + 1))
      if ((API_MS > slowest)); then slowest=$API_MS; fi
      ;;
  esac
done

# SWP: Open of a denied target fails with target_denied.
"$DEV" probe term --url "$SALSA_SWP" --insecure --target metadata --expect-error target_denied ||
  fail "SWP Open of metadata didn't fail with target_denied"

# Only the two allowed sessions have adapters: denials and failures left nothing behind.
wait_for 5 adapters_are "$opened" || fail "salsa serve has $(adapters) adapters; want $opened (the open sessions)"
if ((MEASURE)); then
  printf '{"denial_ms": {"max": %d, "n": %d}}\n' "$slowest" "$denials" >&3
else
  echo ok
fi

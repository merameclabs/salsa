#!/usr/bin/env bash
# Gate 10: roles and ownership over SWP and the contract's target_list.
# - alice (ops) sees and opens dev-ssh only; bob (lab) sees lab-ssh only; carol sees nothing.
# - A target outside your roles is unknown_target, like a missing one.
# - Another user's Join is unknown_session; the owner's works.
# - A revoked grant and a removed target take effect at the next request, and a running session the
#   revoked grant authorized ends, access_revoked.
set -euo pipefail
source "$REPO_ROOT/checks/10-identity/lib.sh"
trap login_cleanup EXIT
login_env
# What the server logged of connections and sessions that ended badly, for a failure's message: the
# scratch that has the whole log is kept for a few runs only.
said() { grep -E 'closing the SWP connection|session failed|WARN|ERROR' "$LOG_FILE" | tail -n 5 | cut -c1-400; }
A=$W/alice.jar
B=$W/bob.jar
C=$W/carol.jar
sign_in "$A" alice@example.test
sign_in "$B" bob@example.test
sign_in "$C" carol@example.test

[[ $(targets_of "$A") == '["dev-ssh"]' ]] || fail "alice's targets: $(targets_of "$A")"
[[ $(targets_of "$B") == '["lab-ssh"]' ]] || fail "bob's targets: $(targets_of "$B")"
[[ $(targets_of "$C") == '[]' ]] || fail "carol's targets: $(targets_of "$C")"

probe "$A" --target dev-ssh --cmd 'echo access-ok' --dump-diffs "$W/alice.diffs" >/dev/null ||
  fail "alice couldn't use dev-ssh. The server said: $(said)"
grep -qa 'access-ok' "$W/alice.diffs" || fail "alice's session didn't echo access-ok"
for t in lab-ssh no-such-target; do
  probe "$A" --target "$t" --expect-error unknown_target || fail "alice's Open of $t wasn't unknown_target"
done
probe "$C" --target dev-ssh --expect-error unknown_target || fail "carol's Open of dev-ssh wasn't unknown_target"

# A session alice holds open: it would wait, then echo, but the revoke below ends it first.
H=$W/held
mkdir -p "$H"
printf '%s\n' '{"wait_prompt": true}' '{"sleep_ms": 12000}' '{"type": "echo still-here\r"}' \
  '{"wait": "still-here", "timeout_ms": 10000}' >"$H/script.jsonl"
probe "$A" --target dev-ssh --script "$H/script.jsonl" --out "$H" >"$H/probe.out" 2>"$H/probe.err" &
held=$!
sid=""
for ((i = 0; i < 1000; i++)); do # up to 10 s
  sid=$(jq -er .session_id "$H/session.json" 2>/dev/null) && break
  sid=""
  sleep 0.01
done
[[ -n $sid ]] || fail "alice's held session didn't open: $(tail -c 400 "$H/probe.err"). The server said: $(said)"

probe "$B" --join "$sid" --expect-error unknown_session || fail "bob's Join of alice's session wasn't unknown_session"
probe "$A" --join "$sid" >/dev/null || fail "alice couldn't Join her own session"

# Revoking alice's grant applies to her next request, and ends the session it authorized.
tcli revoke user revoke alice@example.test ops
want_rc revoke 0
[[ $(targets_of "$A") == '[]' ]] || fail "after the revoke, alice's targets: $(targets_of "$A")"
probe "$A" --target dev-ssh --expect-error unknown_target || fail "after the revoke, alice could still open dev-ssh"
! wait "$held" || fail "alice's running session outlived the revoke: $(tail -c 600 "$H/probe.err")"
grep -q 'AccessRevoked' "$H/probe.err" ||
  fail "alice's running session didn't end for the revoke: $(tail -c 600 "$H/probe.err"). The server said: $(said)"

# Removing lab-ssh applies to bob's next request.
tcli remove target remove lab-ssh
want_rc remove 0
[[ $(targets_of "$B") == '[]' ]] || fail "after the removal, bob's targets: $(targets_of "$B")"
probe "$B" --target lab-ssh --expect-error unknown_target || fail "after the removal, bob could still open lab-ssh"

# Granting again gives alice dev-ssh back.
tcli regrant user grant alice@example.test ops
want_rc regrant 0
[[ $(targets_of "$A") == '["dev-ssh"]' ]] || fail "after granting again, alice's targets: $(targets_of "$A")"
echo ok

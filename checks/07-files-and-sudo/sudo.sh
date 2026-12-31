#!/usr/bin/env bash
# Gate 07: sudo jobs through the fake sudo (fake-sudo.sh): the command lines the gateway builds,
# answering the prompt once, the environment after sudo, refusals, signals, config errors and the
# CLI. The secrets come from the vault, so a secret's config errors are the vault's refusals.
set -euo pipefail
source "$GATE_DIR/lib.sh"
trap 'fs_cleanup; jobs_cleanup' EXIT
sudo_env password
open_session

HEX32='^[0-9a-f]{32}$'

# nonce_of PID: the nonce in the fake sudo's -p argument for call PID, after checking the argv's
# shape: -S -p '[salsa sudo NONCE]\n' -- /bin/sh …
nonce_of() {
  fake_argv "$1"
  [[ ${ARGV[0]-} == -S && ${ARGV[1]-} == -p && ${ARGV[3]-} == -- && ${ARGV[4]-} == /bin/sh ]] ||
    fail "the fake sudo's arguments: $(printf '%q ' "${ARGV[@]}")"
  local p=${ARGV[2]}
  [[ $p == "[salsa sudo "*"]"$'\n' ]] || fail "the prompt is $(printf '%q' "$p")"
  p=${p#"[salsa sudo "}
  p=${p%"]"$'\n'}
  [[ $p =~ $HEX32 ]] || fail "the nonce is $(printf '%q' "$p")"
  echo "$p"
}
count() { { fake_events "$1" | grep -cx "$2"; } || true; } # PID EVENT

# With a secret: the prompt is answered once; the command sees the job's environment again after
# sudo's reset, runs in the workdir, reads end-of-file, and its exit status comes through.
cli s1 exec --json --sudo --sudo-secret-ref dev-sudo --no-login --workdir "$FS" --env "V=it's" dev-ssh -- \
  'echo "fake=$FAKE_SUDO job=$SALSA_JOB nc=$NO_COLOR v=$V pwd=$(pwd -P)"; cat; echo read-done; exit 3'
want_rc s1 3
J1=$(jq -r .job "$W/s1.out")
P1=$(fake_pid "$J1")
N1=$(nonce_of "$P1")
printf '[salsa sudo %s]\nfake=1 job=%s nc=1 v=%s pwd=%s\nread-done\n' "$N1" "$J1" "it's" "$(cd "$FS" && pwd -P)" >"$W/s1.want"
jq -j .head "$W/s1.out" >"$W/s1.head"
cmp -s "$W/s1.head" "$W/s1.want" || fail "a sudo job's output: $(cat "$W/s1.head"), want $(cat "$W/s1.want")"
[[ $(count "$P1" prompt) == 1 && $(count "$P1" match) == 1 && $(count "$P1" early) == 0 &&
  $(fake_events "$P1" | grep -c '^leak' || true) == 0 ]] || fail "the fake sudo's events: $(fake_events "$P1" | tr '\n' ' ')"
if grep -q "$J1" "$SALSA_STATE/stderr"; then
  grep "$J1" "$SALSA_STATE/stderr" | grep -q 'dev-sudo' || fail "the job started line doesn't name the secret ref"
else
  fail "the server logged nothing for job $J1"
fi

# Every job gets a new nonce.
cli s2 exec --json --sudo --sudo-secret-ref dev-sudo --no-login dev-ssh -- true
want_rc s2 0
N2=$(nonce_of "$(fake_pid "$(jq -r .job "$W/s2.out")")")
[[ $N2 != "$N1" ]] || fail "two jobs got the same nonce"

# Without a secret: -n, no FIFO, and sudo's own refusal.
cli s3 exec --json --sudo --no-login dev-ssh -- true
want_rc s3 1
J3=$(jq -r .job "$W/s3.out")
fake_argv "$(fake_pid "$J3")"
[[ ${ARGV[0]-} == -n && ${ARGV[1]-} == -- && ${ARGV[2]-} == /bin/sh ]] ||
  fail "without a secret the fake sudo got $(printf '%q ' "${ARGV[@]}")"
jq -e '.head | contains("sudo: a password is required")' "$W/s3.out" >/dev/null || fail "$(cat "$W/s3.out")"
[[ ! -p $SPOOL/$J3/in ]] || fail "a sudo job without a secret has a FIFO"

# A wrong secret: written once; sudo asks again, reads end-of-file, and fails.
cli s4 exec --json --sudo --sudo-secret-ref wrong-sudo --no-login dev-ssh -- true
want_rc s4 1
P4=$(fake_pid "$(jq -r .job "$W/s4.out")")
[[ $(count "$P4" prompt) == 2 && $(count "$P4" mismatch) == 1 && $(count "$P4" eof) == 1 &&
  $(count "$P4" match) == 0 ]] || fail "a wrong secret: the fake sudo's events: $(fake_events "$P4" | tr '\n' ' ')"
jq -e '.head | contains("Sorry, try again.") and contains("sudo: no password was provided")' "$W/s4.out" >/dev/null ||
  fail "a wrong secret's output: $(jq -r .head "$W/s4.out")"

# A lecture before the prompt changes nothing.
fake_mode lecture
cli s5 exec --json --sudo --sudo-secret-ref dev-sudo --no-login dev-ssh -- 'echo ok'
want_rc s5 0
jq -e '.head | test("usual lecture(.|\n)*\\[salsa sudo [0-9a-f]{32}\\]\nok\n$")' "$W/s5.out" >/dev/null ||
  fail "a lecture: $(jq -r .head "$W/s5.out")"

# NOPASSWD: no prompt, so nothing is written, even when the command prints a prompt of its own.
fake_mode nopasswd
cli s6 exec --json --sudo --sudo-secret-ref dev-sudo --no-login --yield-ms 0 dev-ssh -- \
  'echo "[salsa sudo 00000000000000000000000000000000]"; sleep 4; echo end'
want_rc s6 75
J6=$(jq -r .job "$W/s6.out")
sleep 1.5
got=$(timeout 1 cat "$SPOOL/$J6/in" | od -An -c || true)
[[ -z $got ]] || fail "the gateway wrote to a sudo job's FIFO without sudo's prompt: $got"
cli s6b job --yield-ms 10000 "dev-ssh:$J6"
want_rc s6b 0
[[ $(count "$(fake_pid "$J6")" prompt) == 0 ]] || fail "the NOPASSWD fake prompted"

# chars and eof are refused for a sudo job, from any session; INT reaches the command; a timeout
# stops it.
fake_mode password
run_job '{"cmd":"sleep 30","login":false,"sudo":true,"sudo_secret_ref":"dev-sudo","yield_ms":3000}'
[[ $ST == running ]] || fail "a sudo sleep is $ST after 3 s"
H1=$H
for body in '{"chars":"x"}' '{"eof":true}'; do
  api POST "/sessions/$H/jobs/$J" "$body"
  expect 409 precondition_failed false
done
open_session '{"target":"dev-ssh","open_key":"second"}'
api POST "/sessions/$H/jobs/$J" '{"chars":"x"}'
expect 409 precondition_failed false
H=$H1
write_job '{"signal":"INT","yield_ms":5000}'
jq -e '.status == "exited" and .exit_code == 130' "$RESP" >/dev/null || fail "INT to a sudo job: $(cat "$RESP")"
cli s7 exec --sudo --sudo-secret-ref dev-sudo --no-login --timeout-ms 1000 --yield-ms 15000 dev-ssh -- 'sleep 30'
want_rc s7 124

# Refusals.
for body in '{"cmd":"true","sudo":true,"tty":true}' '{"cmd":"true","sudo":true,"stdin":true}' \
  '{"cmd":"true","sudo_secret_ref":"dev-sudo"}' '{"cmd":"true","sudo":false,"sudo_secret_ref":"dev-sudo"}' \
  '{"cmd":"true","sudo":true,"sudo_secret_ref":"Dev Sudo"}'; do
  api POST "/sessions/$H/jobs" "$body"
  expect 400 invalid_request false
done
for ref in no-such-secret other-sudo; do
  api POST "/sessions/$H/jobs" "{\"cmd\":\"true\",\"sudo\":true,\"sudo_secret_ref\":\"$ref\"}"
  expect 404 not_found false
done
open_session '{"target":"dev-ssh-nosudo"}'
api POST "/sessions/$H/jobs" '{"cmd":"true","sudo":true}'
expect 500 internal false
jq -e '.error.message | contains("/nonexistent/sudo")' "$RESP" >/dev/null || fail "a missing sudo_path: $(cat "$RESP")"
H=$H1
cli s8 exec --sudo-secret-ref dev-sudo dev-ssh -- true
want_rc s8 125
grep -q '^salsa: invalid_request: ' "$W/s8.err" || fail "--sudo-secret-ref without --sudo printed $(cat "$W/s8.err")"

# Config errors stop salsa serve before it listens (and never show a value).
bad_config() { # NAME PATTERN [STATE]: $W/bad.toml must make salsa serve fail, with PATTERN in stderr
  local rc=0 state=${3:-}
  [[ -n $state ]] || state=$(mktemp -d "${GATE_TMP:-/tmp}/phase07-state.XXXXXX")
  timeout 15 "$SALSA_BIN" serve --dev --listen 127.0.0.1:0 --state-dir "$state" --web-root "$REPO_ROOT/web/dist" \
    --config "$W/bad.toml" >"$W/bad.out" 2>"$W/bad.err" </dev/null || rc=$?
  [[ $rc != 0 && $rc != 124 ]] || fail "$1: salsa serve exited $rc; want a config error"
  grep -q -- "$2" "$W/bad.err" || fail "$1: the error doesn't mention $2: $(head -c 400 "$W/bad.err")"
}
target_block() { target_toml dev-ssh "$SSHD_PORT" "$SSHD_HOSTKEY"; }
# There is no dev secret file: the secrets are in the vault (`salsa secret set` and keys/vault/
# in the state directory). A config that names one is refused: `[secrets]` is no table.
{ printf '[secrets]\ndev_file = "s.toml"\n\n'; target_block; } >"$W/bad.toml"
bad_config "a dev secret file" 'unknown field `secrets`'
# vault_state NAME: a state directory whose vault holds one good secret, as `salsa secret set`
# wrote it; sets VS (the state directory) and VF (the secret's file).
vault_state() {
  VS=$(mktemp -d "${GATE_TMP:-/tmp}/phase07-state.XXXXXX")
  printf 'long-enough-value\n' | "$SALSA_BIN" secret set "$1" --target dev-ssh --state-dir "$VS" \
    >/dev/null 2>"$W/vault-state.err" || fail "salsa secret set $1: $(cat "$W/vault-state.err")"
  VF=$VS/keys/vault/$1.json
}
target_block >"$W/bad.toml"
vault_state open-secret
chmod 644 "$VF"
bad_config "a vault file readable by others" "chmod 600" "$VS"
vault_state bogus-secret
jq -c '. + {bogus: 1}' "$VF" >"$W/bogus.json"
cat "$W/bogus.json" >"$VF"
bad_config "an unknown key in a vault file" "bogus" "$VS"
# The vault's own refusals, at `salsa secret set`, never showing a value.
vault_refuses() { # NAME PATTERN VALUE ARGS...
  local name=$1 pat=$2 value=$3 rc=0
  shift 3
  printf '%s\n' "$value" | "$SALSA_BIN" secret set "$@" --state-dir "$SALSA_STATE" \
    >"$W/$name.out" 2>"$W/$name.err" || rc=$?
  [[ $rc == 1 ]] || fail "$name: salsa secret set exited $rc, want 1: $(cat "$W/$name.err")"
  grep -q -- "$pat" "$W/$name.err" || fail "$name: the error doesn't mention $pat: $(cat "$W/$name.err")"
  if grep -qF -- "$value" "$W/$name.err" "$W/$name.out"; then fail "$name: the output shows the value"; fi
}
vault_refuses short "short-one" seven77 short-one --target dev-ssh
vault_refuses bad-target "No Such" long-enough-value s --target 'No Such'
vault_refuses existing "--replace" long-enough-value dev-sudo --target dev-ssh
{ target_block; printf 'sudo_path = "sudo"\n'; } >"$W/bad.toml"
bad_config "a relative sudo_path" "sudo_path"
echo ok

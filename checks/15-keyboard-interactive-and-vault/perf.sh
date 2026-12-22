#!/usr/bin/env bash
# Gate 15's measurements: how long a terminal session takes to open when the target wants more than
# the certificate, on salsa serve --dev and `salsa-dev testenv authsshd`. 5 warm-ups, then 30
# sequential `salsa-dev probe term` opens of each target; `opened_ms` runs from the launch request
# to `Opened`:
# - kbd-otp: the certificate refused, then one prompt, which the probe answers at once;
# - pw-ssh: the vault read, the certificate refused, then the vaulted password.
# Prints one JSON object on stdout; everything else goes to stderr.
set -euo pipefail
source "$REPO_ROOT/checks/15-keyboard-interactive-and-vault/lib.sh"
trap cleanup14 EXIT

new_value "$W/pw"
new_value "$W/code" 12
IFS= read -r CODE <"$W/code"
jq -n --rawfile pw "$W/pw" --rawfile code "$W/code" '
  def v: rtrimstr("\n");
  {accounts: [
    {user: "pw", methods: ["password"], password: ($pw | v)},
    {user: "otp", methods: ["keyboard-interactive"],
     rounds: [{prompts: [{prompt: "One-time code: ", echo: false, answer: ($code | v)}]}]}
  ]}' >"$W/accounts.json"
auth_up P "$W/accounts.json" >&2
{
  atable pw-ssh P pw 'password_ref = "pw-secret"'
  atable kbd-otp P otp
} >"$W/dev.toml"
devserve "$W/dev" "$W/dev.toml" >&2
vset set-pw "$STATE" pw-secret "$W/pw" --target pw-ssh
want_rc set-pw 0
answers "$W/otp.ans" "$CODE"

samples() { # TARGET OUT ARGS...
  local target=$1 out=$2 i
  shift 2
  : >"$out"
  for ((i = 0; i < 35; i++)); do
    pt "sample" --target "$target" "$@"
    want_pt sample 0
    jq -e '.exit_status == 0 and (.opened_ms | type == "number")' "$W/sample.out" >/dev/null ||
      fail "$target: $(cat "$W/sample.out")"
    ((i < 5)) || jq -r .opened_ms "$W/sample.out" >>"$out"
  done
}
samples kbd-otp "$W/kbd.ms" --answers "$W/otp.ans"
samples pw-ssh "$W/pw.ms"
python3 -I - "$W/kbd.ms" "$W/pw.ms" <<'PY'
import json
import math
import sys


def summary(path):
    xs = sorted(float(line) for line in open(path) if line.strip())
    n = len(xs)
    return {"n": n, "p50": xs[n // 2], "p95": xs[math.ceil(0.95 * n) - 1]}


print(json.dumps({"kbd_open_ms": summary(sys.argv[1]), "password_open_ms": summary(sys.argv[2])}))
PY

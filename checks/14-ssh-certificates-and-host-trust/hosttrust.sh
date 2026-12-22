#!/usr/bin/env bash
# Gate 14: host trust, through the agent API.
# - A right pin, the host CA, and the host CA through the name localhost work, and log `host
#   verified` with trust=pin or trust=ca.
# - Each refusal is 502 host_key_mismatch with its `host key refused` reason, and the sshd saw no
#   authentication: a wrong pin (pin), another host CA (ca), a certificate for another name
#   (principal), an expired certificate (expired), and a host with no certificate
#   (not_certificate).
# - The host key changes (SIGHUP): the pinned target is `pin`, with the new key's fingerprint, and
#   the CA target `not_certificate`. Once the host CA signs the new key, the CA target works
#   again, with no change to Salsa.
# - The config refuses a target with neither, both, a garbage or an RSA host CA. The CLI's
#   --host-ca: none or both of the flags are usage errors; an RSA key, a certificate and two keys
#   are refused; a good key from a file or stdin is stored without its comment.
set -euo pipefail
source "$REPO_ROOT/checks/14-ssh-certificates-and-host-trust/lib.sh"
trap cleanup14 EXIT

sshd_up p
sshd_up n --host-cert-principal other.example
sshd_up x --host-cert-expired
sshd_up z --no-host-cert
[[ $(sj z host_ca) == "" ]] || fail "testenv --no-host-cert printed host_ca $(sj z host_ca), want null"
allow p pin-ok ca-ok ca-name pin-bad ca-other
allow n ca-principal
allow x ca-expired
allow z ca-bare
P_CA=$(sj p host_ca)
{
  ttable pin-ok p pin
  ttable ca-ok p ca
  ttable ca-name p ca localhost
  ttable pin-bad p "host_key_sha256 = \"$WRONG_PIN\""
  ttable ca-other p "host_ca = \"$(sj n host_ca)\""
  ttable ca-principal n ca
  ttable ca-expired x ca
  ttable ca-bare z "host_ca = \"$P_CA\""
} >"$W/trust.toml"
devserve "$W/h" "$W/trust.toml"
for s in p n x z; do trust "$s" "$W/h"; done

opens() { # TARGET TRUST: the session opens, runs a job, and the log says `host verified` trust=TRUST
  mark
  rest "open-$1" POST /sessions "{\"target\":\"$1\"}"
  [[ $HTTP_STATUS == 201 ]] || fail "$1: HTTP $HTTP_STATUS, want 201: $(head -c 300 "$W/open-$1.body")"
  local h
  h=$(jq -r .handle "$W/open-$1.body")
  rest "job-$1" POST "/sessions/$h/jobs" '{"cmd":"echo trusted-ok"}'
  if [[ $HTTP_STATUS != 201 ]] || ! jq -e '.head | contains("trusted-ok")' "$W/job-$1.body" >/dev/null; then
    fail "$1: the job: HTTP $HTTP_STATUS, $(head -c 300 "$W/job-$1.body")"
  fi
  since_has 'host verified' "trust=\"?$2\"?( |\$)" || fail "$1: no 'host verified' line with trust=$2"
}

blocked() { # TARGET REASON SSHD [FINGERPRINT]: 502 host_key_mismatch, the reason, no authentication
  local n
  n=$(sshd_lines "$3")
  mark
  rest "open-$1" POST /sessions "{\"target\":\"$1\"}"
  [[ $HTTP_STATUS == 502 ]] || fail "$1: HTTP $HTTP_STATUS, want 502: $(head -c 300 "$W/open-$1.body")"
  api_error "open-$1" host_key_mismatch
  jq -e --arg r "$2" '.error.message | contains($r)' "$W/open-$1.body" >/dev/null ||
    fail "$1: the message doesn't name the reason $2: $(jq -r .error.message "$W/open-$1.body")"
  local pats=('host key refused' "reason=\"?$2\"?( |\$)")
  if [[ -n ${4:-} ]]; then pats+=("fingerprint=\"?$(regex_quote "$4")\"?( |\$)"); fi
  since_has "${pats[@]}" || fail "$1: no 'host key refused' line with reason=$2 ${4:+and fingerprint $4}"
  if sshd_since "$3" "$n" | grep -q 'publickey'; then
    fail "$1: sshd $3 saw an authentication attempt: $(sshd_since "$3" "$n" | grep publickey)"
  fi
}

opens pin-ok pin
opens ca-ok ca
opens ca-name ca
blocked pin-bad pin p
blocked ca-other ca p
blocked ca-principal principal n
blocked ca-expired expired x
blocked ca-bare not_certificate z

# The host key changes, as when an admin rebuilds the host.
D=$(sj p dir)
hup_p() { # restarts sshd p, and waits until it listens again
  local before
  before=$(grep -c 'Server listening' "$(sj p log_file)")
  kill -HUP "$(sj p pid)"
  listening() { (($(grep -c 'Server listening' "$(sj p log_file)") > before)); }
  until_ok 10 listening || fail "sshd p didn't listen again after SIGHUP"
}
rm "$D/ssh_host_ed25519_key" "$D/ssh_host_ed25519_key.pub"
ssh-keygen -q -t ed25519 -N '' -C rotated -f "$D/ssh_host_ed25519_key"
NEW_FP=$(ssh-keygen -lf "$D/ssh_host_ed25519_key.pub" | awk '{ print $2 }')
hup_p
blocked pin-ok pin p "$NEW_FP"
blocked ca-ok not_certificate p
ssh-keygen -q -s "$D/host_ca" -h -I rotated -n 127.0.0.1,localhost -V -5m:+1d "$D/ssh_host_ed25519_key.pub"
hup_p
opens ca-ok ca
blocked pin-ok pin p "$NEW_FP"
salsa_stop || fail "salsa serve didn't stop cleanly"

# The config's refusals: each names the target and the keys.
ssh-keygen -q -t rsa -b 2048 -N '' -C rsa-ca -f "$W/rsa-ca"
k=0
for trust in '' "host_key_sha256 = \"$(sj p host_key_sha256)\"
host_ca = \"$P_CA\"" 'host_ca = "ssh-ed25519 not-base64!"' "host_ca = \"$(cut -d' ' -f1-2 "$W/rsa-ca.pub")\""; do
  k=$((k + 1))
  printf '[[target]]\nname = "bad-trust"\nkind = "ssh"\nhost = "127.0.0.1"\nport = 22\nuser = "u"\n%s\n' \
    "$trust" >"$W/bad$k.toml"
  serve_rc "bad$k" --dev --listen 127.0.0.1:0 --config "$W/bad$k.toml"
  want_err "bad$k" 1 bad-trust
done
for k in 1 2; do
  if ! grep -qF host_key_sha256 "$W/bad$k.err" || ! grep -qF host_ca "$W/bad$k.err"; then
    fail "bad$k: the error doesn't name host_key_sha256 and host_ca: $(cat "$W/bad$k.err")"
  fi
done
if ! grep -qF host_ca "$W/bad3.err" || ! grep -qF host_ca "$W/bad4.err"; then
  fail "a bad host_ca's error doesn't name host_ca: $(cat "$W/bad3.err" "$W/bad4.err")"
fi

# The CLI's --host-ca.
STATE=$W/cli
base=(--host 10.9.8.7 --port 22 --user alice)
tcli none target add t "${base[@]}"
want_rc none 2
cp "$D/host_ca.pub" "$W/hostca.pub"
tcli both target add t "${base[@]}" --host-key "$(sj p host_key_sha256)" --host-ca "$W/hostca.pub"
want_rc both 2
cat "$W/hostca.pub" "$W/rsa-ca.pub" >"$W/two.pub"
for f in rsa-ca.pub two.pub; do
  tcli "bad-$f" target add t "${base[@]}" --host-ca "$W/$f"
  want_rc "bad-$f" 1
  if ! grep -q '^salsa target: ' "$W/bad-$f.err" || ! grep -qF -- --host-ca "$W/bad-$f.err"; then
    fail "--host-ca $f: $(cat "$W/bad-$f.err")"
  fi
done
tcli bad-cert target add t "${base[@]}" --host-ca "$D/ssh_host_ed25519_key-cert.pub"
want_rc bad-cert 1
grep -qF -- --host-ca "$W/bad-cert.err" || fail "--host-ca with a certificate: $(cat "$W/bad-cert.err")"
printf '# the lab host CA\n\n%s\n' "$(cat "$W/hostca.pub")" >"$W/commented.pub"
tcli good target add t "${base[@]}" --host-ca "$W/commented.pub"
want_rc good 0
RC=0
SALSA_STATE_DIR=$STATE "$SALSA_BIN" target add t2 "${base[@]}" --host-ca - <"$W/hostca.pub" >"$W/stdin.out" 2>"$W/stdin.err" ||
  RC=$?
[[ $RC == 0 ]] || fail "--host-ca - from stdin: exit $RC: $(cat "$W/stdin.err")"
tcli list target list --json
want_rc list 0
want=$(cut -d' ' -f1-2 "$W/hostca.pub")
jq -e --arg ca "$want" '[.targets[] | select(.name == "t" or .name == "t2")] | length == 2
    and all(.host_ca == $ca and .host_key_sha256 == null)' "$W/list.out" >/dev/null ||
  fail "the listed host CAs: $(cat "$W/list.out"), want host_ca '$want' and host_key_sha256 null"
echo ok

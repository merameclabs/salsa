#!/usr/bin/env bash
# Gate 14: the user CA's store and `salsa ca show`, black-box.
# - In a fresh state directory `salsa ca show` makes the CA: keys/ 0700, an unencrypted OpenSSH
#   private key 0600, and its .pub 0644, which ssh-keygen -y agrees with. It prints the same line
#   again, through $SALSA_STATE_DIR too; --json's shape and fingerprint; four at once agree; a
#   deleted .pub is written again.
# - Refused with exit 1 and the path named, by `salsa ca show` and by `salsa serve`'s start: a key
#   open to others, garbage, an encrypted key, an RSA key, and a .pub of another key.
# - `salsa serve` logs `keys ready` with created=true, then created=false after a restart, with
#   `ca show`'s fingerprint.
set -euo pipefail
source "$REPO_ROOT/checks/14-ssh-certificates-and-host-trust/lib.sh"
trap cleanup14 EXIT

ca() { # NAME STATE [ARGS...]: stdout $W/NAME.out, stderr $W/NAME.err, status RC
  local name=$1 state=$2
  shift 2
  RC=0
  "$SALSA_BIN" ca show --state-dir "$state" "$@" >"$W/$name.out" 2>"$W/$name.err" </dev/null || RC=$?
}
mode() { stat -c %a "$1"; }
key_of() { cut -d' ' -f1-2 "$1"; }

# A fresh state directory.
S=$W/fresh
ca first "$S"
want_rc first 0
line=$(cat "$W/first.out")
[[ $(wc -l <"$W/first.out") == 1 ]] || fail "ca show printed $(wc -l <"$W/first.out") lines, want 1"
[[ $line =~ ^ssh-ed25519\ [A-Za-z0-9+/]+=*\ salsa-user-ca$ ]] || fail "ca show printed '$line'"
[[ $(mode "$S/keys") == 700 ]] || fail "keys/ has mode $(mode "$S/keys"), want 700"
[[ $(mode "$S/keys/ssh-user-ca") == 600 ]] || fail "ssh-user-ca has mode $(mode "$S/keys/ssh-user-ca"), want 600"
[[ $(mode "$S/keys/ssh-user-ca.pub") == 644 ]] ||
  fail "ssh-user-ca.pub has mode $(mode "$S/keys/ssh-user-ca.pub"), want 644"
[[ $(head -n 1 "$S/keys/ssh-user-ca") == '-----BEGIN OPENSSH PRIVATE KEY-----' ]] ||
  fail "ssh-user-ca isn't an OpenSSH private key: $(head -n 1 "$S/keys/ssh-user-ca")"
[[ $(cat "$S/keys/ssh-user-ca.pub") == "$line" ]] || fail "ssh-user-ca.pub isn't the line ca show printed"
[[ $(ssh-keygen -y -P '' -f "$S/keys/ssh-user-ca" | cut -d' ' -f1-2) == "$(key_of "$W/first.out")" ]] ||
  fail "ssh-keygen -y of ssh-user-ca isn't the printed key"

ca again "$S"
want_rc again 0
[[ $(cat "$W/again.out") == "$line" ]] || fail "a second ca show printed another line: $(cat "$W/again.out")"
RC=0
SALSA_STATE_DIR=$S "$SALSA_BIN" ca show >"$W/env.out" 2>"$W/env.err" </dev/null || RC=$?
[[ $RC == 0 && $(cat "$W/env.out") == "$line" ]] || fail "ca show through SALSA_STATE_DIR: exit $RC, $(cat "$W/env.out" "$W/env.err")"

ca json "$S" --json
want_rc json 0
fp=$(ssh-keygen -lf "$S/keys/ssh-user-ca.pub" | awk '{ print $2 }')
jq -e --arg l "$line" --arg fp "$fp" 'keys == ["fingerprint", "public_key"] and .public_key == $l and .fingerprint == $fp' \
  "$W/json.out" >/dev/null || fail "ca show --json: $(cat "$W/json.out"), want public_key '$line' and fingerprint $fp"

rm "$S/keys/ssh-user-ca.pub"
ca rewrite "$S"
want_rc rewrite 0
[[ $(cat "$W/rewrite.out") == "$line" && $(cat "$S/keys/ssh-user-ca.pub") == "$line" ]] ||
  fail "after deleting the .pub, ca show printed $(cat "$W/rewrite.out") and wrote $(cat "$S/keys/ssh-user-ca.pub" 2>&1)"

# Four at once, in another fresh directory, end with one key.
P=$W/parallel
pids=()
for i in 1 2 3 4; do
  "$SALSA_BIN" ca show --state-dir "$P" >"$W/par$i.out" 2>"$W/par$i.err" </dev/null &
  pids+=("$!")
done
for i in 1 2 3 4; do
  wait "${pids[$((i - 1))]}" || fail "ca show #$i of four at once failed: $(cat "$W/par$i.err")"
done
for i in 2 3 4; do
  [[ $(cat "$W/par$i.out") == "$(cat "$W/par1.out")" ]] || fail "four ca show at once printed different keys"
done
[[ $(cat "$P/keys/ssh-user-ca.pub") == "$(cat "$W/par1.out")" ]] || fail "four at once: the .pub isn't what they printed"

# Refusals. bad NAME TEXT: the store in $W/st-NAME is refused by ca show and by salsa serve --dev.
bad() {
  local name=$1 text=$2
  ca "ca-$name" "$W/st-$name"
  want_rc "ca-$name" 1
  grep -q '^salsa ca: ' "$W/ca-$name.err" || fail "$name: ca show's error doesn't start 'salsa ca: ': $(cat "$W/ca-$name.err")"
  grep -qF -- "$text" "$W/ca-$name.err" || fail "$name: ca show's error doesn't name '$text': $(cat "$W/ca-$name.err")"
  serve_rc "$name" --dev --listen 127.0.0.1:0
  want_err "$name" 1 "$text"
}
store_with() { # NAME KEY_FILE PUB_FILE: $W/st-NAME/keys holding them as the CA's files
  mkdir -p "$W/st-$1/keys"
  chmod 700 "$W/st-$1" "$W/st-$1/keys"
  cp "$2" "$W/st-$1/keys/ssh-user-ca"
  cp "$3" "$W/st-$1/keys/ssh-user-ca.pub"
  chmod 600 "$W/st-$1/keys/ssh-user-ca"
}
store_with open "$S/keys/ssh-user-ca" "$S/keys/ssh-user-ca.pub"
chmod 640 "$W/st-open/keys/ssh-user-ca"
bad open "$W/st-open/keys/ssh-user-ca"
grep -qF 'chmod 600' "$W/ca-open.err" || fail "a key open to others: the message doesn't say chmod 600: $(cat "$W/ca-open.err")"

printf 'not a key\n' >"$W/garbage"
store_with garbage "$W/garbage" "$S/keys/ssh-user-ca.pub"
bad garbage "$W/st-garbage/keys/ssh-user-ca"

ssh-keygen -q -t ed25519 -N 'gate-passphrase' -C enc -f "$W/enc"
store_with encrypted "$W/enc" "$W/enc.pub"
bad encrypted "$W/st-encrypted/keys/ssh-user-ca"

ssh-keygen -q -t rsa -b 2048 -N '' -C rsa -f "$W/rsa"
store_with rsa "$W/rsa" "$W/rsa.pub"
bad rsa "$W/st-rsa/keys/ssh-user-ca"

ssh-keygen -q -t ed25519 -N '' -C other -f "$W/other"
store_with mismatch "$S/keys/ssh-user-ca" "$W/other.pub"
bad mismatch "$W/st-mismatch/keys/ssh-user-ca.pub"
grep -qF "doesn't match" "$W/ca-mismatch.err" || fail "a .pub of another key: $(cat "$W/ca-mismatch.err")"

# salsa serve makes the CA at its first start, and keeps it.
: >"$W/empty.toml"
devserve "$W/srv" "$W/empty.toml"
srv_fp=$(ca_fp "$W/srv")
q=$(regex_quote "$srv_fp")
log_has 'keys ready' 'created="?true"?( |$)' "ssh_user_ca=\"?$q\"?( |$)" ||
  fail "no 'keys ready' line with created=true and ssh_user_ca=$srv_fp: $(grep 'keys ready' "$LOG_FILE" || true)"
salsa_stop || fail "salsa serve didn't stop cleanly"
devserve "$W/srv" "$W/empty.toml"
log_has 'keys ready' 'created="?false"?( |$)' "ssh_user_ca=\"?$q\"?( |$)" ||
  fail "after a restart, no 'keys ready' line with created=false and the same CA: $(grep 'keys ready' "$LOG_FILE" || true)"
echo ok

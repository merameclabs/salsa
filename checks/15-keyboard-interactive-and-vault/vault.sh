#!/usr/bin/env bash
# Gate 15: the vault and `salsa secret`, black-box.
# - set, list, replace and remove; the directory and file modes; the file's exact JSON; the state
#   directory from --state-dir or $SALSA_STATE_DIR.
# - Refusals: exit 1 (2 for usage), the value never shown, and nothing written.
# - Four sets of one new name at once: exactly one succeeds.
# - Files the vault refuses: `salsa secret list` exits 1 naming the path, and salsa serve stops
#   before it listens. A temporary file is ignored.
# - `keys ready` counts the vault's secrets.
set -euo pipefail
source "$REPO_ROOT/checks/15-keyboard-interactive-and-vault/lib.sh"
trap cleanup14 EXIT

mode() { stat -c %a "$1"; }
STATE=$W/v
V=$STATE/keys/vault

# set, in a state directory that doesn't exist yet.
new_value "$W/v1"
vset set1 "$STATE" alpha.b-1 "$W/v1" --target t1 --target t2
want_rc set1 0
[[ $(cat "$W/set1.out") == "set secret alpha.b-1 for t1, t2" ]] || fail "set printed '$(cat "$W/set1.out")'"
[[ $(mode "$STATE/keys") == 700 && $(mode "$V") == 700 ]] ||
  fail "keys/ is $(mode "$STATE/keys") and keys/vault/ is $(mode "$V"); want 700 for both"
[[ -f $V/alpha.b-1.json && $(mode "$V/alpha.b-1.json") == 600 ]] ||
  fail "keys/vault/alpha.b-1.json is missing or not 0600: $(ls -la "$V")"
jq -e --rawfile v "$W/v1" '(keys == ["name", "targets", "updated_at", "value"]) and .name == "alpha.b-1"
    and .targets == ["t1", "t2"] and .value == ($v | rtrimstr("\n"))
    and (.updated_at | test("^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}(\\.[0-9]+)?Z$"))' \
  "$V/alpha.b-1.json" >/dev/null || fail "alpha.b-1.json doesn't hold a secret's JSON"
UPDATED=$(jq -r .updated_at "$V/alpha.b-1.json")

# list, with $SALSA_STATE_DIR (tcli), as JSON and as a table.
tcli list secret list --json
want_rc list 0
jq -e --arg u "$UPDATED" '. == {secrets: [{name: "alpha.b-1", targets: ["t1", "t2"], updated_at: $u,
    typeable: false, typed_at: null}]}' \
  "$W/list.out" >/dev/null || fail "secret list --json: $(cat "$W/list.out")"
tcli table secret list
want_rc table 0
read -r -a header <"$W/table.out"
[[ ${header[*]} == "NAME TARGETS UPDATED TYPING" ]] || fail "secret list's header: ${header[*]}"
awk -v u="$UPDATED" '$1 == "alpha.b-1" && $2 == "t1,t2" && $3 == u && $4 == "-" && NF == 4' "$W/table.out" | grep -q . ||
  fail "secret list's row: $(cat "$W/table.out")"

# An existing name needs --replace; --replace keeps the mode and takes the new targets and value.
vset again "$STATE" alpha.b-1 "$W/v1" --target t1
want_rc again 1
grep -q -- '--replace' "$W/again.err" || fail "an existing name: $(cat "$W/again.err")"
new_value "$W/v2"
vset repl "$STATE" alpha.b-1 "$W/v2" --target t3 --replace
want_rc repl 0
[[ $(cat "$W/repl.out") == "replaced secret alpha.b-1 for t3" ]] || fail "--replace printed '$(cat "$W/repl.out")'"
[[ $(mode "$V/alpha.b-1.json") == 600 ]] || fail "after --replace the file is $(mode "$V/alpha.b-1.json")"
jq -e --rawfile v "$W/v2" '.targets == ["t3"] and .value == ($v | rtrimstr("\n"))' "$V/alpha.b-1.json" >/dev/null ||
  fail "--replace didn't replace the targets and the value"

# remove.
tcli rm secret remove alpha.b-1
want_rc rm 0
[[ $(cat "$W/rm.out") == "removed secret alpha.b-1" ]] || fail "remove printed '$(cat "$W/rm.out")'"
[[ ! -e $V/alpha.b-1.json ]] || fail "remove left the file"
tcli rm2 secret remove alpha.b-1
want_rc rm2 1
grep -qF 'no secret named alpha.b-1' "$W/rm2.err" || fail "removing an unknown name: $(cat "$W/rm2.err")"

# The edges of the value's length pass.
printf 'eight888\n' >"$W/eight"
vset eight "$STATE" e8 "$W/eight" --target t1
want_rc eight 0
head -c 1024 /dev/zero | tr '\0' 'k' >"$W/k1024"
vset k1024 "$STATE" k1024 "$W/k1024" --target t1
want_rc k1024 0
jq -e '.value | length == 1024' "$V/k1024.json" >/dev/null || fail "a 1,024-byte value wasn't kept whole"

# Refusals: exit 1, nothing written, and the value nowhere in the output.
listing() { ls -A "$V" | tr '\n' ' '; }
before=$(listing)
refuse() { # NAME VALUE-FILE WANT-RC PATTERN SECRET ARGS...
  local name=$1 file=$2 rc=$3 pat=$4 secret=$5
  shift 5
  vset "$name" "$STATE" "$secret" "$file" "$@"
  [[ $RC == "$rc" ]] || fail "$name: salsa secret set exited $RC, want $rc: $(cat "$W/$name.err")"
  grep -qi -- "$pat" "$W/$name.err" || fail "$name: the error doesn't mention $pat: $(cat "$W/$name.err")"
  [[ $(listing) == "$before" ]] || fail "$name: a refused set wrote to the vault: $(listing)"
}
printf 'long-enough-value\n' >"$W/ok"
n=0
for bad in Bad .dot _under 'a b' 'a/b' "$(printf 'x%.0s' {1..64})"; do
  n=$((n + 1))
  refuse "name-$n" "$W/ok" 1 'name' "$bad" --target t1
done
refuse bad-target "$W/ok" 1 'No Such' good-name --target 'No Such'
refuse empty-target "$W/ok" 1 'target' good-name --target ''
refuse no-target "$W/ok" 2 'target' good-name
printf 'seven77\n' >"$W/seven"
RULE='must be 8 to 1024 bytes of UTF-8, with no NUL, CR or LF'
refuse short "$W/seven" 1 "the value of short-one $RULE" short-one --target t1
if grep -qF seven77 "$W/short.err"; then fail "an error shows the value"; fi
head -c 1025 /dev/zero | tr '\0' 'k' >"$W/k1025"
refuse long "$W/k1025" 1 "the value of long-one $RULE" long-one --target t1
printf 'carriage\rreturn\n' >"$W/cr"
refuse cr "$W/cr" 1 "the value of cr-one $RULE" cr-one --target t1
printf 'first-line\nsecond-line\n' >"$W/lines"
refuse lines "$W/lines" 1 "the value of lines-one $RULE" lines-one --target t1
printf 'nul-\0-inside\n' >"$W/nul"
refuse nul "$W/nul" 1 "the value of nul-one $RULE" nul-one --target t1
: >"$W/empty"
refuse empty "$W/empty" 1 "the value of empty-one $RULE" empty-one --target t1
# Each refusal's error (NAME.err), against a part of its value that an echo of it would carry.
for shown in short:seven77 long:kkkkkkkkkkkkkkkk cr:carriage cr:return lines:first-line lines:second-line nul:-inside; do
  [[ -s $W/${shown%%:*}.err ]] || fail "no error was kept for ${shown%%:*}"
  if grep -qF -- "${shown#*:}" "$W/${shown%%:*}.err"; then
    fail "the error for ${shown%%:*} shows the value: $(cat "$W/${shown%%:*}.err")"
  fi
done
"$SALSA_BIN" secret set --help >"$W/help.out" 2>&1 || true
if grep -qiE -- '--value|--password' "$W/help.out"; then fail "salsa secret set takes a value in an argument: $(cat "$W/help.out")"; fi

# Four sets of one new name at once: one succeeds, and the others say it exists.
for i in 1 2 3 4; do
  ( rc=0; "$SALSA_BIN" secret set race --target t1 --state-dir "$STATE" <"$W/v1" >"$W/race$i.out" 2>"$W/race$i.err" || rc=$?
    echo "$rc" >"$W/race$i.rc" ) &
done
wait
won=0
for i in 1 2 3 4; do
  case $(cat "$W/race$i.rc") in
    0) won=$((won + 1)) ;;
    1) grep -q -- '--replace' "$W/race$i.err" || fail "a losing set: $(cat "$W/race$i.err")" ;;
    *) fail "a racing set exited $(cat "$W/race$i.rc"): $(cat "$W/race$i.err")" ;;
  esac
done
((won == 1)) || fail "$won of four racing sets of one name succeeded; want exactly one"
jq -e --rawfile v "$W/v1" '.value == ($v | rtrimstr("\n"))' "$V/race.json" >/dev/null || fail "the race left a broken file"

# No output so far held a value.
no_values "$W"/*.out "$W"/*.err

# A temporary file is ignored.
printf 'junk' >"$V/.half.json.tmp-1"
tcli tmp secret list --json
want_rc tmp 0

# keys ready counts the secrets (e8, k1024 and race).
STATE=$W/v
printf '' >"$W/empty.toml"
dev_start "$W/empty.toml"
log_has 'keys ready' 'secrets="?3"?( |$)' || fail "no 'keys ready' line with secrets=3: $(grep 'keys ready' "$LOG_FILE" || true)"
salsa_stop || fail "salsa serve didn't stop cleanly"

# Files the vault refuses, each in a state directory of its own.
broken() { # NAME: a state directory with one good secret, ready to break; sets B (its vault)
  local s=$W/broken-$1
  vset "mk-$1" "$s" good "$W/ok" --target t1
  want_rc "mk-$1" 0
  B=$s/keys/vault
}
lists_refusing() { # NAME STATE PATTERN...
  local name=$1 s=$2 p
  shift 2
  RC=0
  "$SALSA_BIN" secret list --state-dir "$s" >"$W/$name.out" 2>"$W/$name.err" </dev/null || RC=$?
  [[ $RC == 1 ]] || fail "$name: secret list exited $RC, want 1: $(cat "$W/$name.err")"
  for p in "$@"; do
    grep -q -- "$p" "$W/$name.err" || fail "$name: secret list's error doesn't match $p: $(cat "$W/$name.err")"
  done
}
broken open
chmod 644 "$B/good.json"
lists_refusing open "$W/broken-open" "$B/good.json" 'chmod 600'
serve_refuses open "$W/broken-open" "$B/good.json" 'chmod 600'

broken key
jq -c '. + {bogus: 1}' "$B/good.json" >"$W/key.json"
cat "$W/key.json" >"$B/good.json"
lists_refusing key "$W/broken-key" "$B/good.json" bogus
serve_refuses key "$W/broken-key" "$B/good.json" bogus

broken name
mv "$B/good.json" "$B/other.json"
lists_refusing name "$W/broken-name" "$B/other.json" good
serve_refuses name "$W/broken-name" "$B/other.json"

broken json
(umask 077 && printf '{"name": "half"' >"$B/half.json")
lists_refusing json "$W/broken-json" "$B/half.json"
serve_refuses json "$W/broken-json" "$B/half.json"

no_values "$W"/*.out "$W"/*.err
echo ok

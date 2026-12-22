#!/usr/bin/env bash
# The local demo's keys file, providers.env (tools/demo-local/providers-env.sh's
# read_providers_file), without a demo: each form of a line gives the value a shell would (quoted or
# not, export, CRLF, a trailing # comment dropped, never kept in a key), a line it can't read is
# left out by its number with its value never printed, a variable not the vendors' is named and
# left, and a file others may read, or not a file, isn't read.
set -euo pipefail
W=$(mktemp -d "${GATE_TMP:-/tmp}/demo-local-providers-env.XXXXXX")
trap 'rm -rf "$W"' EXIT
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
# shellcheck source=../../tools/demo-local/providers-env.sh
source "$REPO_ROOT/tools/demo-local/providers-env.sh"
# shellcheck disable=SC2034  # read by read_providers_file
VENDORS=("anthropic ANTHROPIC claude-opus-5-5" "openai OPENAI gpt-6.2-sol" "gemini GEMINI gemini-3.8-flash")
PROVIDERS_FILE=$W/providers.env
declare -A FROM_FILE=()
providers_note=""

# read FILE-CONTENT: read_providers_file on it at mode 0600; its stderr in $W/err.
read_file() {
  printf '%s' "$1" >"$PROVIDERS_FILE"
  chmod 0600 "$PROVIDERS_FILE"
  FROM_FILE=()
  providers_note=""
  read_providers_file 2>"$W/err"
}
# want NAME VALUE: FROM_FILE[NAME] is VALUE.
want() {
  [[ ${FROM_FILE[$1]+set} == set ]] || fail "$1 wasn't read: $(cat "$W/err")"
  [[ ${FROM_FILE[$1]} == "$2" ]] || fail "$1 is '${FROM_FILE[$1]}', want '$2'"
}

# The forms a shell takes, each with a comment after it or not.
K=sk-ant-0123456789abcdef
forms=(
  "ANTHROPIC_API_KEY=$K"
  "ANTHROPIC_API_KEY=$K # work key"
  "ANTHROPIC_API_KEY=$K"$'\t'"#tab then comment"
  "ANTHROPIC_API_KEY=$K   "
  "ANTHROPIC_API_KEY=\"$K\""
  "ANTHROPIC_API_KEY=\"$K\"  # work"
  "ANTHROPIC_API_KEY=\"$K\"# right after"
  "ANTHROPIC_API_KEY='$K'"
  "ANTHROPIC_API_KEY='$K' # work"
  "export ANTHROPIC_API_KEY=$K # exported"
  "  export   ANTHROPIC_API_KEY=\"$K\" # indented"
  "ANTHROPIC_API_KEY= $K # a space after ="
)
for f in "${forms[@]}"; do
  read_file "$f"$'\n'
  want ANTHROPIC_API_KEY "$K"
  [[ ! -s $W/err ]] || fail "the line [$f] gave: $(cat "$W/err")"
  read_file "$f"$'\r\n'
  want ANTHROPIC_API_KEY "$K"
done
# A # inside a word, or inside quotes, is the value's; a quoted value keeps its spaces.
read_file $'ANTHROPIC_API_KEY=sk#ant#1234\nANTHROPIC_MODEL="claude # x" # c\nANTHROPIC_BASE_URL=\'http://127.0.0.1:9/#a\'\n'
want ANTHROPIC_API_KEY 'sk#ant#1234'
want ANTHROPIC_MODEL 'claude # x'
want ANTHROPIC_BASE_URL 'http://127.0.0.1:9/#a'
# The model and base URL with comments, comments and blank lines, and no newline at the end.
read_file $'# the demo\'s keys\n\nANTHROPIC_MODEL=claude-sonnet-5-5 # cheaper\n   # indented comment\nOPENAI_API_KEY=sk-openai-1 # later'
want ANTHROPIC_MODEL claude-sonnet-5-5
want OPENAI_API_KEY sk-openai-1
[[ ! -s $W/err ]] || fail "comments and blank lines gave: $(cat "$W/err")"

# Lines it can't read: left out, named by number, the value never printed.
S=secret-canary-4711
bad=(
  "ANTHROPIC_API_KEY=$S more-$S"
  "ANTHROPIC_API_KEY=\"$S"
  "ANTHROPIC_API_KEY=\"$S\"tail"
  "ANTHROPIC_API_KEY='$S\" # mixed"
  "ANTHROPIC_API_KEY=ab\"$S\""
)
for f in "${bad[@]}"; do
  read_file $'# first\n'"$f"$'\n'
  [[ ${FROM_FILE[ANTHROPIC_API_KEY]+set} != set ]] || fail "the line [$f] was read as '${FROM_FILE[ANTHROPIC_API_KEY]}'"
  grep -qxF "demo-local: $PROVIDERS_FILE, line 2: the value of ANTHROPIC_API_KEY isn't one word or one quoted string (a comment after it starts with a space and #): left out" "$W/err" ||
    fail "the line [$f] isn't refused by its number: $(cat "$W/err")"
  ! grep -qF "$S" "$W/err" || fail "the refusal of [$f] prints its value"
done
read_file "$S"$'\n'"OTHER_KEY=$S"$'\n'
grep -qxF "demo-local: $PROVIDERS_FILE, line 1 isn't NAME=value: left out" "$W/err" || fail "a junk line: $(cat "$W/err")"
grep -qxF "demo-local: $PROVIDERS_FILE, line 2: OTHER_KEY isn't a variable demo-local reads (the vendors': anthropic openai gemini): left out" "$W/err" ||
  fail "an unknown variable: $(cat "$W/err")"
! grep -qF "$S" "$W/err" || fail "a line left out is printed"
((${#FROM_FILE[@]} == 0)) || fail "lines left out were read: ${!FROM_FILE[*]}"

# A file others may read, or not a file: not read, and said why.
for mode in 0644 0640 0604 0700; do
  read_file "ANTHROPIC_API_KEY=$K"$'\n'
  chmod "$mode" "$PROVIDERS_FILE"
  FROM_FILE=()
  read_providers_file 2>"$W/err"
  if [[ $mode == 0700 ]]; then
    want ANTHROPIC_API_KEY "$K"
  else
    ((${#FROM_FILE[@]} == 0)) || fail "a file of mode $mode was read"
    [[ $providers_note == "$PROVIDERS_FILE may be read by others (mode $mode): not read. Make it yours alone (chmod 600 $PROVIDERS_FILE) and start again" ]] ||
      fail "a file of mode $mode: '$providers_note'"
  fi
done
rm "$PROVIDERS_FILE"
mkdir "$PROVIDERS_FILE"
FROM_FILE=()
providers_note=""
read_providers_file
[[ $providers_note == "$PROVIDERS_FILE isn't a file: not read" ]] || fail "a directory: '$providers_note'"
rmdir "$PROVIDERS_FILE"
providers_note=""
read_providers_file
[[ -z $providers_note && ${#FROM_FILE[@]} == 0 ]] || fail "no file: '$providers_note'"
echo "ok: providers.env's lines read as a shell would (quotes, export, CRLF, a trailing # comment dropped), a line it can't read left out by number with its value unprinted, a variable not the vendors' named, and a file others may read or a directory not read"

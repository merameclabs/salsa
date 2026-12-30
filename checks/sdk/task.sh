#!/usr/bin/env bash
# shellcheck disable=SC2154  # vendor_PORT comes from the helpers' printf -v
# sdk.task: a developer's first program with each SDK (sdk/python/examples/task.py and
# web/packages/sdk/examples/task.ts), and with curl (sdk/curl/task.sh, which docs/guides/agents.md
# shows whole), black-box, as `salsa serve --dev`'s agent. A scripted model
# asks which word to print, runs the command (held, on a target tagged prod) and ends; the person at
# the terminal answers and confirms. All three print the same. Then a target that isn't
# there: each says so in one line, and exits 1. The answer to curl's start is lost once: the start
# sent again with its start_key is that run, not a second.
# Meanwhile the server's two [[webhook]]s tell each SDK's receiver (examples/webhook.py, which the
# guide shows whole too, and webhook.ts) of each run: that it needs a reply, that it needs a
# decision, and that it is done, once each, in that order. TypeScript's comes up only after the first
# run, so what waited for it is sent again. A request that isn't signed is refused. A last run, whose
# only command fails though its agent says it is done, is told to both as done and unfinished.
set -euo pipefail
source "$REPO_ROOT/checks/48-vendor-computer-use-adapters-and/lib.sh"
trap cleanup48 EXIT

GUIDE=$REPO_ROOT/docs/guides/agents.md
# The guide shows the two programs as they are, after their headers.
shown() { # FILE FROM: the guide has FILE's lines from the one after FROM on
  python3 -I - "$GUIDE" "$REPO_ROOT/$1" "$2" <<'PY' || fail "docs/guides/agents.md doesn't show $1 as it is"
import sys
guide, program = (open(f, encoding="utf-8").read() for f in sys.argv[1:3])
sys.exit(program.split(sys.argv[3] + "\n", 1)[1].strip("\n") + "\n```\n" not in guide)
PY
}
shown sdk/curl/task.sh 'set -euo pipefail'
shown sdk/python/examples/webhook.py '`portal-webhook` is the config'"'s"' `secret_file`.
"""'

sshd_start
(umask 077; echo "whsec_$(openssl rand -base64 32)" >"$W/hook-secret")
hooks=""
for sdk in python typescript; do
  port=$(free_port)
  printf -v "hook_$sdk" '%s' "$port"
  hooks+=$'\n[[webhook]]\nprincipal = "dev"\n'"url = \"http://127.0.0.1:$port/\""$'\n'"secret_file = \"$W/hook-secret\""$'\n'
done
receiver() { # SDK PROGRAM...: its receiver, listening
  local sdk=$1 port_var=hook_$1
  shift
  PYTHONUNBUFFERED=1 "$@" "${!port_var}" "$W/hook-secret" >"$W/$sdk.told" 2>"$W/$sdk.told.err" &
  VENDOR_PIDS+=("$!")
  wait_for 10 curl -s -o /dev/null "http://127.0.0.1:${!port_var}/" || fail "the $sdk receiver isn't up: $(cat "$W/$sdk.told.err")"
}
receiver python python3 "$REPO_ROOT/sdk/python/examples/webhook.py"
ws_env "$(target_toml prod-ssh "$SSHD_PORT" "$SSHD_HOSTKEY")"$'\n''tags = ["prod"]'"$hooks"
export SALSA_AGENT_FILE=$AGENT_FILE
KEY=sk-ant-gate-task
python3 -I "$REPO_ROOT/checks/app/transcript.py" --out "$W/task.json" \
  chat "Which word?" shell "printf 'salsa-%s\\n' task" say "It printed salsa-task." "done"

declare -A PROGRAM=(
  [python]="python3 $REPO_ROOT/sdk/python/examples/task.py"
  [typescript]="node $REPO_ROOT/web/packages/sdk/examples/task.ts"
  [curl]="bash $REPO_ROOT/sdk/curl/task.sh"
)
mkdir "$W/bin" && ln -s "$SALSA_BIN" "$W/bin/salsa"
# curl, whose first answer to a start is lost on its way: the start_key makes the second the same run.
cat >"$W/bin/curl" <<SH
#!/usr/bin/env bash
if [[ \$* == *"-X POST"*/api/v1/runs && ! -e "$W/lost" ]]; then
  "$(command -v curl)" "\$@" >"$W/lost"
  exit 52
fi
exec "$(command -v curl)" "\$@"
SH
chmod +x "$W/bin/curl"
export PATH=$W/bin:$PATH
provider() { # NAME SCRIPT: a provider of that name, whose model follows the script
  local sdk=$1
  rm -f "$W/vendor.vport"
  python3 -I "$REPO_ROOT/checks/app/vendor.py" "$2" --port-file "$W/vendor.vport" --log "$W/$sdk.vlog" \
    --key-sha256 "$(printf '%s' "$KEY" | sha256sum | cut -d' ' -f1)" 2>"$W/$sdk.vendor.err" &
  VENDOR_PIDS+=("$!")
  for ((i = 0; i < 1000; i++)); do [[ -s $W/vendor.vport ]] && break; sleep 0.01; done
  printf '%s' "$KEY" | "$SALSA_BIN" provider set "$sdk" --kind anthropic --model claude-opus-5-5 \
    --base-url "http://127.0.0.1:$(cat "$W/vendor.vport")" --state-dir "$SALSA_STATE" >"$W/$sdk.set" 2>&1 ||
    fail "salsa provider set $sdk: $(cat "$W/$sdk.set")"
}
for sdk in python typescript curl; do
  provider "$sdk" "$W/task.json"
  # The only provider --dev's agent may use, so the program names none.
  RC=0
  # shellcheck disable=SC2086  # the program and its file are two words
  printf 'task\ny\n' | timeout 60 ${PROGRAM[$sdk]} prod-ssh 'Print a word' >"$W/$sdk.out" 2>"$W/$sdk.err" || RC=$?
  [[ $RC == 0 ]] || fail "the $sdk program exited $RC: $(tail -c 800 "$W/$sdk.out" "$W/$sdk.err")"
  [[ $(tail -n 1 "$W/$sdk.out") == "It printed salsa-task." ]] || fail "the $sdk program's last line isn't the result: $(cat "$W/$sdk.out")"
  for said in '  asking: ' '  message: task' '  confirmation: ' '  decided: ' '  ended: It printed salsa-task.'; do
    grep -qF "$said" "$W/$sdk.out" || fail "the $sdk program didn't print '$said': $(cat "$W/$sdk.out")"
  done
  RC=0
  # shellcheck disable=SC2086
  timeout 60 ${PROGRAM[$sdk]} nowhere 'Print a word' >"$W/$sdk.refused" 2>&1 </dev/null || RC=$?
  [[ $RC == 1 && $(wc -l <"$W/$sdk.refused") == 1 ]] || fail "a target that isn't there: the $sdk program exited $RC: $(cat "$W/$sdk.refused")"
  "$SALSA_BIN" provider remove "$sdk" --state-dir "$SALSA_STATE" >/dev/null 2>&1 || fail "salsa provider remove $sdk"
done
cmp "$W/python.refused" "$W/typescript.refused" || fail "the two SDKs say a refusal in different words"
cmp "$W/python.refused" "$W/curl.refused" || fail "curl's program says a refusal in other words: $(cat "$W/curl.refused")"
diff <(grep -v usage "$W/python.out") <(grep -v usage "$W/typescript.out") || fail "the two programs' output differs"
# Its prompts go to the terminal alone, where the SDKs' programs print them before the next event.
events() { sed 's/^> //; s/^Let it? \[y\/N\] //' "$W/$1.out" | grep '^  ' | grep -v usage; }
diff <(events python) <(events curl) || fail "curl's events differ from the SDKs'"
recording=$(sed -n 's/^recording: //p' "$W/curl.err")
[[ $recording == s-* ]] || fail "curl's program named no recording: $(cat "$W/curl.err")"
[[ $(jq -r .state "$W/lost") == starting ]] || fail "no answer of curl's start was lost: $(cat "$W/lost")"
lost=$(jq -r .url "$AGENT_FILE")/api/v1/runs/$(jq -r .id "$W/lost")/events
"$SALSA_BIN" headers GET "$lost" | curl -sk -H @- "$lost" >"$W/lost.run"
[[ $(jq -r ".run.sessions[].recording" "$W/lost.run") == "$recording" ]] ||
  fail "curl's program followed $recording, not the run whose answer was lost: $(cat "$W/lost.run")"

receiver typescript node "$REPO_ROOT/web/packages/sdk/examples/webhook.ts"
# Three runs, each: a reply, a decision, its end.
told_all() { [[ $(wc -l <"$W/$1.told") -ge 9 ]]; }
for sdk in python typescript; do
  wait_for 45 told_all "$sdk" || fail "the $sdk receiver was told only: $(cat "$W/$sdk.told")"
  [[ $(awk '{print $1, $3}' "$W/$sdk.told" | uniq -c | wc -l) == 9 && $(awk '{print $2}' "$W/$sdk.told" | uniq -c | awk '{print $1}' | tr '\n' ' ') == "3 3 3 " ]] ||
    fail "the $sdk receiver wasn't told of each run in order: $(cat "$W/$sdk.told")"
  [[ $(head -n 3 "$W/$sdk.told" | cut -d' ' -f1,3) == $'run.needs_person reply\nrun.needs_person confirm\nrun.state done' ]] ||
    fail "the $sdk receiver was told: $(cat "$W/$sdk.told")"
  port_var=hook_$sdk
  # wall clock: a message's time is on it, and only its signature is to be wrong here
  code=$(curl -s -o /dev/null -w '%{http_code}' -H 'webhook-id: ev-1' -H "webhook-timestamp: $(date +%s)" -H 'webhook-signature: v1,AAAA' --data '{}' "http://127.0.0.1:${!port_var}/")
  [[ $code == 401 ]] || fail "the $sdk receiver answered $code to a request nobody signed"
done
grep -q unfinished "$W/python.told" && fail "a run whose command worked was told as unfinished: $(cat "$W/python.told")"
# The run that ends unfinished, from the server's own reckoning of it to the receivers.
python3 -I "$REPO_ROOT/checks/app/transcript.py" --out "$W/unfinished.json" \
  shell "printf half; exit 3" say "All is well." "done"
provider unfinished "$W/unfinished.json"
printf 'y\n' | timeout 60 ${PROGRAM[python]} prod-ssh 'Print a word' >"$W/unfinished.out" 2>"$W/unfinished.err" ||
  fail "the run that ends unfinished: $(tail -c 800 "$W/unfinished.out" "$W/unfinished.err")"
told_end() { [[ $(wc -l <"$W/$1.told") -ge 11 ]]; }
for sdk in python typescript; do
  wait_for 20 told_end "$sdk" || fail "the $sdk receiver wasn't told of the last run's end: $(cat "$W/$sdk.told")"
  [[ $(tail -n 2 "$W/$sdk.told" | cut -d' ' -f1,3-) == $'run.needs_person confirm\nrun.state done unfinished' ]] ||
    fail "the $sdk receiver was told of the run that ended unfinished: $(tail -n 2 "$W/$sdk.told")"
done
cmp "$W/python.told" "$W/typescript.told" || fail "the two receivers were told different things"
echo "ok: a program of a few lines with each SDK, and with curl, starts a task, answers it, confirms its command and prints its result, alike; and each SDK's receiver is told when a run needs a person and when it ended, and when it ended unfinished"

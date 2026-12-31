#!/usr/bin/env bash
# The local demo's LLM providers (tools/demo-local/demo-local.sh), from the keys it finds, on the
# fake vendor (checks/app/vendor.py) on loopback:
# - A key in the environment (ANTHROPIC_API_KEY, the vendor as ANTHROPIC_BASE_URL): the demo prints
#   the provider it set up (name, model, base URL, where its key came from), the app offers it, and
#   an agent's task on self-ssh and on self-vnc, started on it with nothing set up in the app, ends
#   done: the vendor saw the key, and the default model. An OPENAI_API_KEY beside it (a second fake
#   vendor, speaking the Responses API, as OPENAI_BASE_URL) is the provider openai, offered beside
#   it: a task on self-vnc started on it ends done, the vendor seeing its key as a bearer token
#   and OpenAI's default model. A GEMINI_API_KEY (a third, speaking the Interactions API, as
#   GEMINI_BASE_URL) is the provider gemini so, the vendor seeing its key in x-goog-api-key and
#   Gemini's default model.
# - The file (XDG_CONFIG_HOME/salsa/providers.env) with mode 0644: refused by name, not read; the
#   demo starts all the same, with no provider, and says where a key goes.
# - Made the owner's alone (0600): its key, base URL and model are the provider's (a line's
#   trailing # comment left out of its value), but for a variable the environment also has
#   (ANTHROPIC_MODEL), whose value wins; a run on self-ssh ends done on it.
# - A base URL Salsa refuses (http:// off loopback), from the file: the line says so, naming
#   ANTHROPIC_BASE_URL and the file, and the demo starts with no provider. An OPENAI_CA_FILE that
#   isn't PEM: its line names the variable and the file, not the CLI's --ca-file.
# - A gateway behind a private CA: the fake vendor over TLS with a certificate a CA of the check's
#   own signed, as an https:// ANTHROPIC_BASE_URL with a path, and ANTHROPIC_CA_FILE a bundle of
#   that CA after the system's (SSL_CERT_FILE):
#   the provider keeps the private CA and, of the system's, only those the web PKI lacks, the
#   demo says how many, and a run on self-ssh
#   ends done through it. The provider changed in the app to trust no CA, a run fails, its reason
#   naming the provider's CA certificates.
# - Each key is in no output of the demo's, no file of its directory (its logs, Salsa's state and
#   recordings) but the vault's key file, and no process's arguments or (but the demo script's own,
#   which is the person's) environment.
# The scenarios run in three groups side by side (the environment's keys; the file; a refused base
# URL and the gateway), each a process of this script's own with its demo, port and directories.
# shellcheck disable=SC2016  # jq filters, with jq's own $variables, in single quotes
set -euo pipefail
source "$REPO_ROOT/checks/00-walking-skeleton/lib.sh"
SALSA=${SALSA_BIN:-$REPO_ROOT/target/release/salsa}
DEV=${SALSA_DEV_BIN:-$REPO_ROOT/target/release/salsa-dev}
SCRIPT=$REPO_ROOT/tools/demo-local/demo-local.sh
# `providers.sh --group NAME ROOT`: one group of the scenarios below (the check runs both so),
# with a scratch (W), a demo directory, a port and a config directory of its own in ROOT/NAME.
if [[ ${1:-} == --group ]]; then
  GROUP=$2 ROOT=$3
else
  GROUP="" ROOT=$(mktemp -d "${GATE_TMP:-/tmp}/demo-local-providers.XXXXXX")
fi
group() {
  W=$ROOT/$1
  mkdir -p "$W"
  DIR=$W/demo
  PORT=$(held_port) # for the demo's salsa serve, which takes it over (gate 00's)
  export SALSA_HELD_PORT=$PORT
  URL=https://127.0.0.1:$PORT
  CFG=$W/config
  FILE=$CFG/salsa/providers.env
}
KEY=sk-ant-demo-env-canary-$RANDOM$RANDOM$RANDOM
OKEY=sk-openai-demo-env-canary-$RANDOM$RANDOM$RANDOM
GKEY=gemini-demo-env-canary-$RANDOM$RANDOM$RANDOM
FKEY=sk-ant-demo-file-canary-$RANDOM$RANDOM$RANDOM
DEMO_PID=""
VENDORS=()

stop_demo() { # stops the demo's process group, if it runs
  [[ -n $DEMO_PID ]] || return 0
  kill -INT -- "-$DEMO_PID" 2>/dev/null || true
  for ((i = 0; i < 200; i++)); do alive "$DEMO_PID" || break; sleep 0.1; done
  kill -KILL -- "-$DEMO_PID" 2>/dev/null || true
  DEMO_PID=""
}
cleanup() {
  stop_demo
  for p in "${VENDORS[@]}"; do kill -TERM -- "-$p" 2>/dev/null || true; done
}
GROUP_PIDS=()
# The groups' processes, each told to stop (its own EXIT trap stops its demo and vendors).
stop_groups() {
  local p
  for p in "${GROUP_PIDS[@]}"; do kill -TERM "$p" 2>/dev/null || true; done
  for p in "${GROUP_PIDS[@]}"; do wait "$p" 2>/dev/null || true; done
}
trap stop_groups EXIT
trap 'exit 143' TERM # a check's timeout: the groups are told, and stop what they started

[[ -x $SALSA && -x $DEV ]] || fail "the release binaries are missing (the build.release check builds them)"

# vendor NAME KEY [--vendor openai|gemini] [--tls DIR] STEPS... (each run's steps a word, `|` between
# runs): the fake vendor on the runs' transcripts one after another (Anthropic's answers, OpenAI's or
# Gemini's), checking each request's key against KEY; with --tls, over TLS with DIR's cert.pem and
# key.pem (checks/app/private-ca.sh's). Sets VPORT.
vendor() {
  local name=$1 key=$2 steps=() i=0 as=() tls=()
  shift 2
  if [[ ${1:-} == --vendor ]]; then
    as=(--vendor "$2")
    shift 2
  fi
  if [[ ${1:-} == --tls ]]; then
    tls=(--tls-cert "$2/cert.pem" --tls-key "$2/key.pem")
    shift 2
  fi
  : >"$W/$name.parts"
  for s in "$@" "|"; do
    if [[ $s == "|" ]]; then
      python3 -I "$REPO_ROOT/checks/app/transcript.py" "${as[@]}" "${steps[@]}" >"$W/$name.$i.json" || fail "transcript.py: ${steps[*]}"
      echo "$W/$name.$i.json" >>"$W/$name.parts"
      steps=()
      i=$((i + 1))
    else
      steps+=("$s")
    fi
  done
  mapfile -t parts <"$W/$name.parts"
  jq -s '{exchanges: [.[].exchanges[]]}' "${parts[@]}" >"$W/$name.json"
  set -m
  python3 -I "$REPO_ROOT/checks/app/vendor.py" "$W/$name.json" --port-file "$W/$name.port" --log "$W/$name.log" \
    --key-sha256 "$(printf '%s' "$key" | sha256sum | cut -d' ' -f1)" "${tls[@]}" >"$W/$name.err" 2>&1 </dev/null &
  VENDORS+=("$!")
  set +m
  local deadline=$(($(mono_ms) + 10000))
  until [[ -s $W/$name.port ]]; do
    (($(mono_ms) < deadline)) || fail "the fake vendor $name wrote no port: $(cat "$W/$name.err")"
    sleep 0.05
  done
  VPORT=$(cat "$W/$name.port")
}

# start_demo NAME=VALUE...: the demo with only these of the vendors' variables (none of the
# person's, and XDG_CONFIG_HOME the check's), in a process group of its own, as a terminal's
# foreground job is; waits for its Open line. The variables are exported by a subshell, so that no
# key is a process's argument.
start_demo() {
  : >"$W/out"
  : >"$W/err"
  set -m
  (
    unset ANTHROPIC_API_KEY ANTHROPIC_BASE_URL ANTHROPIC_MODEL ANTHROPIC_CA_FILE OPENAI_API_KEY OPENAI_BASE_URL OPENAI_MODEL \
      OPENAI_CA_FILE GEMINI_API_KEY GEMINI_BASE_URL GEMINI_MODEL GEMINI_CA_FILE
    export XDG_CONFIG_HOME=$CFG
    for kv in "$@"; do export "${kv?}"; done
    exec "$SCRIPT" --bin "$SALSA" --dev-bin "$DEV" --dir "$DIR" --port "$PORT"
  ) >"$W/out" 2>"$W/err" </dev/null &
  DEMO_PID=$!
  set +m
  local deadline=$(($(mono_ms) + 120000))
  until grep -qxF "Open $URL" "$W/out"; do
    alive "$DEMO_PID" || fail "demo-local exited before its Open line: $(tail -c 1500 "$W/err") $(tail -c 600 "$W/out")"
    (($(mono_ms) < deadline)) || fail "no Open line within 120 s: $(tail -c 1500 "$W/err")"
    sleep 0.2
  done
}
# end_demo: Ctrl-C, exit 0. Its output is kept as out.NAME and err.NAME.
end_demo() {
  kill -INT -- "-$DEMO_PID"
  local rc=0 deadline=$(($(mono_ms) + 30000))
  while alive "$DEMO_PID"; do
    (($(mono_ms) < deadline)) || fail "demo-local didn't stop within 30 s of SIGINT"
    sleep 0.1
  done
  wait "$DEMO_PID" || rc=$?
  DEMO_PID=""
  [[ $rc == 0 ]] || fail "demo-local exited $rc on SIGINT, want 0: $(tail -c 800 "$W/err")"
  cp "$W/out" "$W/out.$1"
  cp "$W/err" "$W/err.$1"
}
api() { # METHOD PATH [BODY]: the dev server's API, as the page calls it
  local args=(-sS -k -X "$1" -H 'Sec-Fetch-Site: same-origin')
  if [[ -n ${3:-} ]]; then args+=(-H 'Content-Type: application/json' --data-binary "$3"); fi
  curl "${args[@]}" "$URL/api/v1$2"
}
# run_done TARGET TASK [PROVIDER]: a run on the demo's provider (anthropic), as the agent panel
# starts one, followed to done.
run_done() {
  run_ends done "$@"
}
# run_ends STATE TARGET TASK [PROVIDER]: run_done's run, followed to STATE (done or failed); its
# last events are W/events.json.
run_ends() {
  local want=$1 run state="" deadline provider=${4:-anthropic}
  shift
  run=$(api POST /runs "$(jq -nc --arg t "$1" --arg task "$2" --arg p "$provider" '{provider: $p, target: $t, task: $task}')" | jq -r '.id // empty')
  [[ -n $run ]] || fail "starting a run on the provider $provider, on $1: $(api POST /runs '{}')"
  deadline=$(($(mono_ms) + 90000))
  while [[ $state != "$want" ]]; do
    (($(mono_ms) < deadline)) || fail "the run on $1 didn't end $want within 90 s: $(api GET "/runs/$run/events" | head -c 1500)"
    api GET "/runs/$run/events?wait_ms=1000" >"$W/events.json"
    state=$(jq -r '.run.state' "$W/events.json")
    [[ $state == "$want" || ($state != done && $state != failed && $state != stopped) ]] || fail "the run on $1 ended $state, want $want: $(head -c 1500 "$W/events.json")"
  done
}
# no_leak NAME KEY...: no KEY in the demo's output (out and err), in any file under its directory
# but the vault's key files of the providers anthropic, openai and gemini, or in a process's arguments; nor in the
# environment of a process the demo started (each marked SALSA_DEMO_LOCAL=DIR). The keys are a
# pattern file's, so that no grep here has one in its arguments.
no_leak() {
  local name=$1 f p
  shift
  (umask 077 && printf '%s\n' "$@" >"$W/keys")
  for f in "$W/out" "$W/err"; do ! grep -qFf "$W/keys" "$f" || fail "$name: the demo's output has a key: $(basename "$f")"; done
  f=$(grep -rlaFf "$W/keys" "$DIR" | grep -vxF -e "$DIR/state/keys/vault/providers/anthropic.key" \
    -e "$DIR/state/keys/vault/providers/openai.key" -e "$DIR/state/keys/vault/providers/gemini.key" || true)
  [[ -z $f ]] || fail "$name: a key is in the demo's files: $f"
  # One grep over every process's file, not two a process: 440 processes' greps were 0.8 s of each
  # of the four scenarios. A process that ends meanwhile is an unreadable file, which grep -s skips.
  f=$(grep -lsaFf "$W/keys" /proc/[0-9]*/cmdline | head -n 1 || true)
  [[ -z $f ]] || fail "$name: a key is in the arguments of process $(proc_of "$f"): $(tr '\0' ' ' <"$f" | head -c 200)"
  mapfile -t p < <(grep -lszxF "SALSA_DEMO_LOCAL=$DIR" /proc/[0-9]*/environ || true)
  ((${#p[@]} > 0)) || fail "$name: no process is marked SALSA_DEMO_LOCAL=$DIR (the demo's processes are)"
  f=$(grep -lsaFf "$W/keys" "${p[@]}" | head -n 1 || true)
  [[ -z $f ]] || fail "$name: a key is in the environment of the demo's process $(proc_of "$f"): $(tr '\0' ' ' <"${f%/environ}/cmdline" | head -c 200)"
}
proc_of() { # /proc/PID/FILE: PID
  local rest=${1#/proc/}
  echo "${rest%%/*}"
}
# vendor_saw NAME MODEL [AUTH [PATH]]: each request the vendor NAME had came with its key (as AUTH:
# x-api-key, Anthropic's), for MODEL, at PATH (/v1/messages, with or without its beta).
vendor_saw() {
  [[ -s $W/$1.log ]] || fail "the vendor $1 had no request"
  jq -se --arg m "$2" --arg a "${3:-x-api-key}" --arg p "${4:-/v1/messages}" \
    'all(.[]; .key_ok == true and .auth == $a and .body.model == $m and (.path | startswith($p)))' "$W/$1.log" >/dev/null ||
    fail "the vendor $1's requests: $(jq -c '{n, key_ok, auth, path, model: .body.model}' "$W/$1.log" | head -c 800)"
}

# 1. The keys in the environment, each vendor as its base URL: Anthropic's, OpenAI's and Gemini's.
from_the_environment() {
  vendor openai "$OKEY" --vendor openai say 'I look.' screenshot say Looked. 'done'
  OPORT=$VPORT
  vendor gemini "$GKEY" --vendor gemini say 'I look.' screenshot say Looked. 'done'
  GPORT=$VPORT
  vendor env "$KEY" say 'I write it.' shell "printf 'X-%s\\n' PROV >prov.txt" say Wrote. 'done' '|' screenshot say Looked. 'done'
  start_demo "ANTHROPIC_API_KEY=$KEY" "ANTHROPIC_BASE_URL=http://127.0.0.1:$VPORT" "OPENAI_API_KEY=$OKEY" "OPENAI_BASE_URL=http://127.0.0.1:$OPORT" \
    "GEMINI_API_KEY=$GKEY" "GEMINI_BASE_URL=http://127.0.0.1:$GPORT"
  grep -qxF "Provider anthropic: model claude-opus-5-5, base URL http://127.0.0.1:$VPORT, its key from ANTHROPIC_API_KEY in the environment" "$W/out" ||
    fail "the demo doesn't print the provider it set up: $(cat "$W/out")"
  grep -qxF "Provider openai: model gpt-6.2-sol, base URL http://127.0.0.1:$OPORT, its key from OPENAI_API_KEY in the environment" "$W/out" ||
    fail "the demo doesn't print the OpenAI provider it set up: $(cat "$W/out")"
  grep -qxF "Provider gemini: model gemini-3.8-flash, base URL http://127.0.0.1:$GPORT, its key from GEMINI_API_KEY in the environment" "$W/out" ||
    fail "the demo doesn't print the Gemini provider it set up: $(cat "$W/out")"
  ! grep -q "doesn't speak" "$W/out" || fail "the demo says a kind isn't spoken: $(cat "$W/out")"
  [[ $(tail -n 1 "$W/out") == "Open $URL" ]] || fail "the Open line isn't the last: $(tail -c 600 "$W/out")"
  api GET /providers | jq -e '.items == [{name: "anthropic", kind: "anthropic", model: "claude-opus-5-5"}, {name: "gemini", kind: "gemini", model: "gemini-3.8-flash"},
    {name: "openai", kind: "openai", model: "gpt-6.2-sol"}]' >/dev/null ||
    fail "the app offers: $(api GET /providers)"
  jq -e '.providers == [{name: "anthropic", kind: "anthropic", model: "claude-opus-5-5", base_url: "http://127.0.0.1:'"$VPORT"'"},
    {name: "gemini", kind: "gemini", model: "gemini-3.8-flash", base_url: "http://127.0.0.1:'"$GPORT"'"},
    {name: "openai", kind: "openai", model: "gpt-6.2-sol", base_url: "http://127.0.0.1:'"$OPORT"'"}]' "$DIR/demo.json" >/dev/null ||
    fail "demo.json's providers: $(jq -c .providers "$DIR/demo.json")"
  run_done self-ssh 'Write X-PROV into prov.txt'
  grep -qxF X-PROV "$DIR/home/prov.txt" || fail "the run on self-ssh didn't write prov.txt"
  run_done self-vnc 'Look at the screen'
  run_done self-vnc 'Look at the screen' openai
  run_done self-vnc 'Look at the screen' gemini
  vendor_saw env claude-opus-5-5
  vendor_saw openai gpt-6.2-sol bearer /responses
  vendor_saw gemini gemini-3.8-flash x-goog-api-key /v1beta/interactions
  no_leak env "$KEY" "$OKEY" "$GKEY"
  end_demo env

}

# 2. The file, which others may read: refused by name, and the demo starts with no provider.
from_the_file() {
  mkdir -p "$CFG/salsa"
  printf '# the local demo'"'"'s keys\nANTHROPIC_API_KEY=%s\n' "$FKEY" >"$FILE"
  chmod 0644 "$FILE"
  start_demo
  grep -qxF "demo-local: $FILE may be read by others (mode 0644): not read. Make it yours alone (chmod 600 $FILE) and start again" "$W/err" ||
    fail "a file of mode 0644 isn't refused by name: $(cat "$W/err")"
  grep -q "^Agents: no model provider. Put ANTHROPIC_API_KEY (or OPENAI_API_KEY, or GEMINI_API_KEY) in the environment of just demo-local, or as a line ANTHROPIC_API_KEY=… in $FILE" "$W/out" ||
    fail "with no key it doesn't say where one goes: $(cat "$W/out")"
  api GET /providers | jq -e '.items == []' >/dev/null || fail "with the file refused, the app offers: $(api GET /providers)"
  no_leak refused "$FKEY"
  [[ ! -e $DIR/state/keys/vault/providers/anthropic.key ]] || fail "the refused file's key is in the vault"
  end_demo refused

  # 3. The file, the owner's alone, with a base URL and a model; the environment's model wins.
  vendor file "$FKEY" say 'I write it.' shell "printf 'X-%s\\n' FILE >file.txt" say Wrote. 'done'
  printf 'ANTHROPIC_API_KEY="%s"  # the work key\nexport ANTHROPIC_BASE_URL=http://127.0.0.1:%s # the fake vendor\nANTHROPIC_MODEL=claude-sonnet-5-5\n' "$FKEY" "$VPORT" >"$FILE"
  chmod 0600 "$FILE"
  start_demo ANTHROPIC_MODEL=claude-haiku-5-5
  grep -qxF "Provider anthropic: model claude-haiku-5-5, base URL http://127.0.0.1:$VPORT, its key from ANTHROPIC_API_KEY in $FILE" "$W/out" ||
    fail "the demo doesn't print the provider from the file: $(cat "$W/out") $(cat "$W/err")"
  ! grep -q 'may be read by others\|line [0-9]' "$W/err" || fail "the file is refused: $(cat "$W/err")"
  run_done self-ssh 'Write X-FILE into file.txt'
  grep -qxF X-FILE "$DIR/home/file.txt" || fail "the run on self-ssh didn't write file.txt"
  vendor_saw file claude-haiku-5-5
  cmp -s <(printf '%s' "$FKEY") "$DIR/state/keys/vault/providers/anthropic.key" || fail "the vault's key isn't the file's, its comment left out"
  no_leak file "$FKEY" "$KEY"
  end_demo file

}

# 4. A base URL Salsa refuses, from the file, beside the environment's key: said, naming the
# variable and where it came from, and the demo starts with no provider. A CA file that isn't PEM,
# beside OpenAI's key: said naming its variable (not the CLI's --ca-file, which the person never typed).
refused_and_behind_a_ca() {
  mkdir -p "$CFG/salsa"
  printf 'ANTHROPIC_BASE_URL=http://10.0.0.1:9 # off loopback\n' >"$FILE"
  chmod 0600 "$FILE"
  printf 'a gateway certificate\n' >"$W/not-pem.crt"
  start_demo "ANTHROPIC_API_KEY=$KEY" "OPENAI_API_KEY=$OKEY" "OPENAI_CA_FILE=$W/not-pem.crt"
  grep -q "^ANTHROPIC_API_KEY found (ANTHROPIC_API_KEY in the environment, ANTHROPIC_BASE_URL in $FILE): no provider set up: an http:// base URL must name a loopback host" "$W/out" ||
    fail "a refused base URL isn't said with its variable: $(cat "$W/out")"
  grep -qF "OPENAI_API_KEY found (OPENAI_API_KEY in the environment, OPENAI_CA_FILE in the environment): no provider set up: OPENAI_CA_FILE $W/not-pem.crt: the CA certificates must be PEM" "$W/out" ||
    fail "a CA file that isn't PEM isn't said with its variable: $(cat "$W/out")"
  ! grep -qF -- "--ca-file $W" "$W/out" || fail "the demo names the CLI's --ca-file for a variable: $(cat "$W/out")"
  grep -q "^Agents: no model provider" "$W/out" || fail "with the provider refused, the Agents line: $(cat "$W/out")"
  api GET /providers | jq -e '.items == []' >/dev/null || fail "with the base URL refused, the app offers: $(api GET /providers)"
  no_leak bad-url "$KEY" "$OKEY"
  end_demo bad-url
  # 5. A gateway behind a private CA, its CA in a bundle after the system's (no providers.env).
  rm -f "$FILE"
  bash "$REPO_ROOT/checks/app/private-ca.sh" "$W/ca"
  system=${SSL_CERT_FILE:-/etc/ssl/certs/ca-certificates.crt}
  [[ -s $system ]] || system=/dev/null
  cat "$system" "$W/ca/ca.pem" >"$W/ca/bundle.pem"
  vendor tls "$KEY" --tls "$W/ca" say 'I write it.' shell "printf 'X-%s\\n' TLS >tls.txt" say Wrote. 'done'
  GATEWAY=https://127.0.0.1:$VPORT/anthropic-api
  start_demo "ANTHROPIC_API_KEY=$KEY" "ANTHROPIC_BASE_URL=$GATEWAY" "ANTHROPIC_CA_FILE=$W/ca/bundle.pem"
  # It keeps the private CA, and of the system's only those the web PKI lacks (on the reference
  # machine, a few of over a hundred; how many depends on the system's bundle).
  api GET /admin/providers | jq -r '.items[0].settings.ca_certificates' >"$W/ca/kept.pem"
  kept=$(grep -c -- '-----BEGIN CERTIFICATE-----' "$W/ca/kept.pem" || true)
  total=$(grep -c -- '-----BEGIN CERTIFICATE-----' "$W/ca/bundle.pem" || true)
  word=certificates
  ((kept != 1)) || word=certificate
  grep -qxF "Provider anthropic: model claude-opus-5-5, base URL $GATEWAY, its key from ANTHROPIC_API_KEY in the environment, trusting $kept CA $word of $W/ca/bundle.pem (ANTHROPIC_CA_FILE in the environment)" "$W/out" ||
    fail "the demo doesn't say how many CA certificates the provider trusts ($kept): $(cat "$W/out") $(cat "$W/err")"
  ((kept >= 1 && (total == 1 || kept < total))) || fail "the provider kept $kept of the bundle's $total certificates: the web PKI's should be left out"
  ca_der=$(openssl x509 -outform DER <"$W/ca/ca.pem" | sha256sum | cut -d' ' -f1)
  "$SALSA" provider list --json --state-dir "$DIR/state" </dev/null | jq -e --arg f "$ca_der" '.providers[0].ca_sha256 | index($f) != null' >/dev/null ||
    fail "the provider's CA certificates don't hold the private CA ($ca_der): $("$SALSA" provider list --json --state-dir "$DIR/state" </dev/null)"
  run_done self-ssh 'Write X-TLS into tls.txt'
  grep -qxF X-TLS "$DIR/home/tls.txt" || fail "the run through the private CA's gateway didn't write tls.txt"
  vendor_saw tls claude-opus-5-5 x-api-key /anthropic-api/v1/messages
  # Changed in the app to trust no CA (with the key, which a change of them needs): a run fails,
  # and its reason names the setting.
  seen=$(wc -l <"$W/tls.log")
  curl -sS -k -X PUT -H 'Sec-Fetch-Site: same-origin' -H 'If-Match: *' -H 'Content-Type: application/json' --data-binary @- \
    "$URL/api/v1/admin/providers/anthropic" >"$W/put.json" <<<"$(jq -nc --arg u "$GATEWAY" --arg k "$KEY" \
      '{kind: "anthropic", model: "claude-opus-5-5", base_url: $u, roles: [], ca_certificates: "", key: $k}')"
  jq -e '.settings.ca_certificates == ""' "$W/put.json" >/dev/null || fail "the provider wasn't changed to trust no CA: $(head -c 600 "$W/put.json")"
  run_ends failed self-ssh 'Write X-TLS into tls.txt'
  jq -e '[.. | strings | select(test("UnknownIssuer") and test("its CA certificates"))] | length > 0' "$W/events.json" >/dev/null ||
    fail "the failed run's reason doesn't name the provider's CA certificates: $(head -c 1500 "$W/events.json")"
  [[ $(wc -l <"$W/tls.log") == "$seen" ]] || fail "the vendor had a request over a connection the provider shouldn't trust"
  no_leak tls "$KEY"
  end_demo tls
}

if [[ -n $GROUP ]]; then
  group "$GROUP"
  trap cleanup EXIT
  "$GROUP"
  exit 0
fi

# The three groups side by side, each a process of its own (this script, --group) with its demo,
# its vendors and its clean-up: one after the other they took 10 s, half of it the demo's five
# starts. Each is started with job control on, as a script started there is: a background job
# without it ignores SIGINT, and so would the demo it starts, which stops on SIGINT (a subshell's
# own `set -m` doesn't undo that).
GROUPS_RUN=(from_the_environment from_the_file refused_and_behind_a_ca)
set -m
for g in "${GROUPS_RUN[@]}"; do
  bash "$0" --group "$g" "$ROOT" >"$ROOT/$g.log" 2>&1 </dev/null &
  GROUP_PIDS+=("$!")
done
set +m
failed=0
for i in "${!GROUP_PIDS[@]}"; do
  if ! wait "${GROUP_PIDS[$i]}"; then
    g=${GROUPS_RUN[$i]}
    echo "--- $g ($ROOT/$g.log):" >&2
    cat "$ROOT/$g.log" >&2
    failed=1
  fi
done
GROUP_PIDS=()
((failed == 0)) || exit 1
echo "ok: just demo-local sets up the provider anthropic from ANTHROPIC_API_KEY in the environment and from a providers.env of mode 0600 (the environment winning), runs end done on it on self-ssh and self-vnc with nothing set up in the app, OPENAI_API_KEY and GEMINI_API_KEY beside it are the providers openai and gemini (a run on self-vnc ends done on each), a file of mode 0644 is refused by name with the demo started all the same, a base URL Salsa refuses is said with its variable and where it came from, a gateway behind a private CA in ANTHROPIC_CA_FILE (in a system bundle) serves a run and without it a run fails naming the setting, and no key is in its output, its files, a process's arguments or its processes' environments"

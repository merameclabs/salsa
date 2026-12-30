# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Gate 50's helpers (S8 on the reference machine), on top of gate 31's (`watch_env`, `page`,
# `lease`, `sessions`, `fake_since`, `lines`), which bring 30's (`fake_start`, `fake_toml`, `desk`)
# and 05's (`api`, `cli`, `wait_for`):
#
#   C50                     this directory
#   s8_env                  two fake desktops at 1280x800, s8 and s8-prod (tagged prod), the test
#                           sshd's dev-ssh, and `salsa serve --dev` with an [[mcp.client]] row for
#                           s8-ts-sdk (3000 ms), at RUST_LOG=salsa=info,salsa_edge=debug; sets and
#                           exports S8_EVENTS, S8_PROD_EVENTS, SALSA_STATE, SALSA_URL and W
#   hosts_install           installs hosts/package-lock.json into target/s8-hosts (once per lock
#                           version, from registry.npmjs.org) with hosts/ts-host.mjs; sets TS_HOST
#   tap_cmd NAME            the tap's command line for a host's MCP config, as a JSON array:
#                           python3 -I tap.py $W/NAME.tap.jsonl -- salsa mcp --state-dir STATE
#   fake_mark FILE          the line number the fake desktop's log FILE writes next (1-based), for
#                           gate 31's `fake_since FILE LINE`
#   cue_wait DIR NAME [S]   waits up to S seconds (default 120) for the model's DIR/NAME.reached
#   cue_go DIR NAME         lets the model go on past its cue NAME
#   claude_run NAME SCRIPT [VAR=VALUE...]   real Claude Code ($SALSA_CLAUDE -p) against the
#                           scripted model's SCRIPT, through the tap, in claude_env's environment;
#                           logs in $W/NAME.{tap,model}.jsonl, its stream-json in $W/NAME.out, its
#                           stderr in $W/NAME.err, status in RC. VAR=VALUE go into its environment.
#                           claude_start runs it in the background (sets CC_PID, its pid)
#   codex_find              sets CODEX, the pinned Codex, or fails and says how to fetch it
#   codex_start NAME SCRIPT [EXTRA]   the same for real Codex (codex exec)
#   wait_pid PID SECONDS    waits for PID, its status in RC; after SECONDS it TERMs it, sets RC
#                           to 124 and returns 1
#   s8py ARGS...            python3 -I s8.py ARGS...
#   cleanup50               the EXIT trap: models, hosts, then gate 31's cleanup
source "$REPO_ROOT/checks/31-watch-and-take-over-live/lib.sh"

C50="$REPO_ROOT/checks/50-m3-agent-host-matrix-and"
PROCS50=()
SCRATCH50=()

s8_env() {
  fake_start s8 --size 1280x800
  fake_start s8prod --size 1280x800
  S8_EVENTS=$s8_EVENTS
  S8_PROD_EVENTS=$s8prod_EVENTS
  local toml
  # $(…) drops each table's last newline: put them back.
  toml="$(fake_toml s8 "$s8_PORT")"$'\n\n'"$(fake_toml s8-prod "$s8prod_PORT" prod)"$'\n\n'
  toml+=$'[[mcp.client]]\nname = "s8-ts-sdk"\nmax_wait_ms = 3000\n'
  RUST_LOG=salsa=info,salsa_edge=debug watch_env "$toml"
  export S8_EVENTS S8_PROD_EVENTS SALSA_STATE SALSA_URL W SALSA_BIN
}

hosts_install() {
  bash "$C50/hosts/install.sh" "$W/npm-ci.log" ||
    fail "npm ci of the S8 hosts failed (registry.npmjs.org must be reachable)"
  TS_HOST=$REPO_ROOT/target/s8-hosts/ts-host.mjs
}

tap_cmd() { # NAME
  jq -nc --arg py "$(command -v python3)" --arg tap "$C50/tap.py" --arg log "$W/$1.tap.jsonl" \
    --arg salsa "$SALSA_BIN" --arg state "$SALSA_STATE" \
    '[$py, "-I", $tap, $log, "--", $salsa, "mcp", "--state-dir", $state]'
}

fake_mark() { echo $(($(lines "$1") + 1)); } # FILE

cue_wait() { # DIR NAME [SECONDS]
  wait_for "${3:-120}" test -e "$1/$2.reached" ||
    fail "the scripted model never reached its cue $2 within ${3:-120} s"
}

cue_go() { : >"$1/$2.go"; } # DIR NAME

model_start() { # NAME SCRIPT
  local name=$1 i pid
  mkdir -p "$W/$name.cues"
  rm -f "$W/$name.port"
  python3 -I "$C50/model.py" --port-file "$W/$name.port" --log "$W/$name.model.jsonl" --script "$2" \
    --cues "$W/$name.cues" 2>"$W/$name.model.err" &
  pid=$!
  PROCS50+=("$pid")
  for ((i = 0; i < 500; i++)); do
    [[ -s $W/$name.port ]] && break
    alive "$pid" || fail "the scripted model exited: $(tail -c 400 "$W/$name.model.err")"
    sleep 0.01
  done
  [[ -s $W/$name.port ]] || fail "the scripted model wrote no port"
  MODEL_PORT=$(cat "$W/$name.port")
}

# The environment for $SALSA_CLAUDE, in a scratch directory outside the repository (no
# CLAUDE.md), with a fresh HOME and CLAUDE_CONFIG_DIR. Sets CC_ENV (env -i's arguments) and CC_CWD.
claude_env() { # NAME [VAR=VALUE...]
  local name=$1 scratch
  shift
  [[ -x ${SALSA_CLAUDE:-} ]] || fail "SALSA_CLAUDE isn't set to an executable: run in the dev shell"
  scratch=$(mktemp -d /tmp/s8-claude.XXXXXX)
  SCRATCH50+=("$scratch")
  mkdir -p "$scratch/home" "$scratch/config" "$scratch/cwd"
  jq -n --argjson cmd "$(tap_cmd "$name")" \
    '{mcpServers: {salsa: {type: "stdio", command: $cmd[0], args: $cmd[1:]}}}' >"$W/$name.mcp.json"
  CC_CWD=$scratch/cwd
  CC_ENV=(PATH="$PATH" HOME="$scratch/home" CLAUDE_CONFIG_DIR="$scratch/config"
    ANTHROPIC_API_KEY=s8-scripted ANTHROPIC_BASE_URL="http://127.0.0.1:$MODEL_PORT"
    CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1 DISABLE_AUTOUPDATER=1 ENABLE_TOOL_SEARCH=false "$@")
}

claude_start() { # NAME SCRIPT [VAR=VALUE...]
  local name=$1 script=$2
  shift 2
  : >"$W/$name.tap.jsonl"
  : >"$W/$name.model.jsonl"
  model_start "$name" "$script"
  claude_env "$name" "$@"
  (cd "$CC_CWD" && exec env -i "${CC_ENV[@]}" "$SALSA_CLAUDE" -p go --mcp-config "$W/$name.mcp.json" \
    --strict-mcp-config --allowedTools mcp__salsa --output-format stream-json --verbose \
    >"$W/$name.out" 2>"$W/$name.err" </dev/null) &
  CC_PID=$!
  PROCS50+=("$CC_PID")
}

# Codex, of the nixpkgs that flake.lock pins, sets CODEX. It is 1.0 GB with what it needs, so the dev
# shell doesn't bring it, and a check doesn't fetch it.
codex_find() {
  local out
  out=$(cd "$REPO_ROOT" && nix build --offline --no-link --print-out-paths --inputs-from . nixpkgs#codex 2>"$W/codex.find") ||
    fail "Codex isn't on this machine: fetch it once with: nix build --no-link --inputs-from . nixpkgs#codex ($(tail -c 300 "$W/codex.find"))"
  CODEX=$out/bin/codex
}

# Real Codex (codex exec) against the scripted model's SCRIPT, through the tap, with a HOME of its own, on
# a network that has the model and Salsa and nothing else. Salsa is added as the guide says (codex mcp
# add), and EXTRA goes under it in config.toml. As claude_start: NAME's logs, and CC_PID.
codex_start() { # NAME SCRIPT [EXTRA]
  local name=$1 script=$2 extra=${3:-} scratch cmd
  local -a args env
  : >"$W/$name.tap.jsonl"
  : >"$W/$name.model.jsonl"
  model_start "$name" "$script"
  scratch=$(mktemp -d /tmp/s8-codex.XXXXXX)
  SCRATCH50+=("$scratch")
  mkdir -p "$scratch/home/.codex" "$scratch/cwd"
  cmd=$(tap_cmd "$name")
  mapfile -t args < <(jq -r '.[]' <<<"$cmd")
  env=(PATH="$PATH" HOME="$scratch/home" SCRIPTED_KEY=s8-scripted)
  cat >"$scratch/home/.codex/config.toml" <<TOML
model = "gpt-5.5"
model_provider = "scripted"
[analytics]
enabled = false
[model_providers.scripted]
name = "scripted"
base_url = "http://127.0.0.1:$MODEL_PORT/v1"
wire_api = "responses"
env_key = "SCRIPTED_KEY"
TOML
  env -i "${env[@]}" "$CODEX" mcp add salsa -- "${args[@]}" >"$W/$name.add" 2>&1 ||
    fail "codex mcp add: $(tail -c 400 "$W/$name.add")"
  grep -qxF '[mcp_servers.salsa]' "$scratch/home/.codex/config.toml" || fail "codex mcp add wrote no [mcp_servers.salsa]"
  [[ -z $extra ]] || sed -i "/^\[mcp_servers.salsa\]\$/a $extra" "$scratch/home/.codex/config.toml"
  (cd "$scratch/cwd" && exec env -i "${env[@]}" \
    "$REPO_ROOT/tools/harness/own-network" --out "$MODEL_PORT" --out "${SALSA_URL##*:}" \
    "$CODEX" exec --json --skip-git-repo-check go >"$W/$name.out" 2>"$W/$name.err" </dev/null) &
  CC_PID=$!
  PROCS50+=("$CC_PID")
}

wait_pid() { # PID SECONDS
  local i
  for ((i = 0; i < $2 * 10; i++)); do
    alive "$1" || break
    sleep 0.1
  done
  if alive "$1"; then
    kill -TERM "$1" 2>/dev/null || true
    RC=124
    return 1
  fi
  RC=0
  wait "$1" || RC=$?
}

claude_run() { # NAME SCRIPT [VAR=VALUE...]
  claude_start "$@"
  wait_pid "$CC_PID" 300 || true
}

s8py() { python3 -I "$C50/s8.py" "$@"; }

cleanup50() {
  local p d
  for p in "${PROCS50[@]}"; do pkill -TERM -P "$p" 2>/dev/null || true; kill -TERM "$p" 2>/dev/null || true; done
  for p in "${PROCS50[@]}"; do wait "$p" 2>/dev/null || true; done
  for d in "${SCRATCH50[@]}"; do rm -rf "$d"; done
  cleanup31
}

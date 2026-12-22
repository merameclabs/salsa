#!/usr/bin/env bash
# Gate 32: the vision demo, walked end to end on the release binary from an empty state directory.
# - The release salsa is hard-linked alone into an empty directory, and tools/demo-env.sh starts the
#   demo's environment around it in a directory that doesn't exist yet: login mode, provisioned
#   only through salsa's CLI, served with no --web-root from an empty working directory.
# - web/tests/demo/vision.spec.ts walks the demo in Chromium: alice signs in and opens a terminal
#   over WebTransport, a VNC desktop over V and an RDP desktop over passthrough; she authorizes the
#   scripted MCP agent, which runs commands, edits a file, waits for her confirmation and drives a
#   desktop; she watches it, takes over and hands back. Its JSON report must show the one test,
#   passed, with the walk's steps.
# - Then the server's own records (salsa audit list and salsa recording list) agree, and the
#   environment stops on SIGTERM, leaving no process behind.
# shellcheck disable=SC2016  # jq filters, with jq's own $variables, in single quotes
set -euo pipefail
source "$REPO_ROOT/checks/00-walking-skeleton/lib.sh"
DEV=${SALSA_DEV_BIN:-$REPO_ROOT/target/release/salsa-dev}
W=$(mktemp -d "${GATE_TMP:-/tmp}/phase32-demo.XXXXXX")
DIR=$W/demo
BIN=$W/bin/salsa
TITLE='the vision, end to end, on the release binary'
STEPS='["alice signs in", "a terminal over WebTransport", "a VNC desktop as H.264 video",
  "an RDP desktop over passthrough", "alice authorizes the agent", "the agent runs commands and edits a file",
  "a held command waits for alice", "the agent drives the desktop", "alice watches, takes over and hands back",
  "the agent closes its sessions"]'
ENV_PID=""

cleanup() {
  if [[ -n $ENV_PID ]] && alive "$ENV_PID"; then
    kill -TERM "$ENV_PID" 2>/dev/null || true
    for ((i = 0; i < 150; i++)); do alive "$ENV_PID" || break; sleep 0.1; done
    kill -KILL "$ENV_PID" 2>/dev/null || true
  fi
  rm -f "$BIN"
}
trap cleanup EXIT

[[ -x $SALSA_BIN ]] || fail "$SALSA_BIN is missing (the build.release check builds it)"
[[ -x $REPO_ROOT/tools/demo-env.sh ]] || fail "tools/demo-env.sh is missing or not executable"
mkdir -p "$W/bin"
# A hard link: the gate's directory is on target/'s filesystem, and the binary is hundreds of MB.
ln "$SALSA_BIN" "$BIN" 2>/dev/null || cp "$SALSA_BIN" "$BIN"
# Held for demo-env.sh's salsa serve, which takes it over (SALSA_HELD_PORT: gate 00's held_port).
PORT=$(held_port)

# early_exit: fails with what tools/demo-env.sh left when it stopped before it was ready: its exit
# status (0 is a SIGINT or SIGTERM it took; 128+N a signal N it didn't), its stderr and the end of
# its stdout, or that it is still running when `alive` said otherwise.
early_exit() {
  local rc=0
  if kill -0 "$ENV_PID" 2>/dev/null && [[ $(sed -E 's/.*\) (.).*/\1/' "/proc/$ENV_PID/stat" 2>/dev/null) != Z ]]; then
    fail "tools/demo-env.sh is running, but alive said it had exited"
  fi
  wait "$ENV_PID" || rc=$?
  ENV_PID=""
  fail "tools/demo-env.sh exited ($rc) before it was ready. Its stderr: $(tail -c 1500 "$W/env.err") Its stdout ends: $(tail -c 400 "$W/env.out")"
}

# 1. The environment, from nothing.
[[ ! -e $DIR ]] || fail "$DIR exists before the demo starts"
SALSA_HELD_PORT=$PORT "$REPO_ROOT/tools/demo-env.sh" --bin "$BIN" --dev-bin "$DEV" --dir "$DIR" --port "$PORT" >"$W/env.out" 2>"$W/env.err" </dev/null &
ENV_PID=$!
J=$DIR/demo.json
for ((i = 0; i < 1200; i++)); do # up to 120 s: four testenvs, the IdP and salsa serve
  [[ -s $J ]] && grep -q '^Open ' "$W/env.out" && break
  alive "$ENV_PID" || early_exit
  sleep 0.1
done
[[ -s $J ]] || fail "tools/demo-env.sh wrote no demo.json within 120 s. Its stderr: $(tail -c 1500 "$W/env.err")"
OPEN="Open https://localhost:$PORT and sign in as alice@example.test (password: password)"
[[ $(tail -n 1 "$W/env.out") == "$OPEN" ]] || fail "tools/demo-env.sh's last line isn't '$OPEN': $(tail -n 3 "$W/env.out")"
jq -e --arg url "https://localhost:$PORT" --arg dir "$DIR" --arg bin "$BIN" --argjson port "$PORT" '
  .url == $url and .port == $port and .dir == $dir and .state_dir == ($dir + "/state")
  and .config == ($dir + "/salsa.toml") and .bin == $bin and .ca == ($dir + "/state/tls/cert.pem")
  and .user == {"email": "alice@example.test", "password": "password"}
  and .agent == {"client_id": "demo-agent", "name": "Demo agent", "redirect_uri": "http://127.0.0.1/callback"}
  and ([.targets[] | [.name, .kind, .tags]] == [["dev-ssh", "ssh", []], ["prod-ssh", "ssh", ["prod"]],
       ["dev-vnc", "vnc", []], ["dev-rdp", "rdp", []]])
  and ([.targets[] | select(.kind != "ssh") | (.display | test("^:[0-9]+$")) and .width > 0 and .height > 0] | all)
  and ([.pids | .salsa, .sshd, .vnc, .rdp, .idp] | all(type == "number"))' "$J" >/dev/null ||
  fail "demo.json isn't what tools/demo-env.sh should write: $(head -c 1500 "$J")"
pid=$(jq -r .pids.salsa "$J")
alive "$pid" || fail "demo.json's salsa pid $pid isn't running"
args=$(tr '\0' ' ' <"/proc/$pid/cmdline")
[[ $args == "$BIN serve "* ]] || fail "pid $pid isn't $BIN serve: $args"
[[ $args != *--web-root* && $args != *--dev* ]] || fail "salsa serve runs with --web-root or --dev: $args"
[[ $(readlink "/proc/$pid/cwd") == "$DIR/run" ]] || fail "salsa serve's working directory is $(readlink "/proc/$pid/cwd"), not $DIR/run"
[[ -z $(ls -A "$DIR/run") ]] || fail "$DIR/run isn't empty: $(ls -A "$DIR/run")"
echo "ok: tools/demo-env.sh serves login mode on $BIN alone, from an empty state directory, with no --web-root"

# 2. The walk.
rc=0
# Its own outputDir: Playwright empties it when a run starts, and gate 00's e2e may be running in
# web/test-results beside this check.
(cd "$REPO_ROOT/web" && SALSA_DEMO=$J PLAYWRIGHT_JSON_OUTPUT_FILE=$W/walk.json SALSA_DEMO_OUTPUT=$W/walk-results \
  ./node_modules/.bin/playwright test -c playwright.demo.config.ts --reporter=list,json) >"$W/walk.out" 2>&1 </dev/null || rc=$?
if ((rc != 0)); then
  tail -n 120 "$W/walk.out" >&2
  fail "the walk failed (exit $rc); its output is in $W/walk.out, its traces under $W/walk-results/"
fi
jq -e --arg t "$TITLE" --argjson steps "$STEPS" '
  [.. | objects | select(has("specs")) | .specs[]] as $specs
  | ($specs | length) == 1 and $specs[0].title == $t
  and ($specs[0].tests | length) == 1 and ($specs[0].tests[0].results | length) == 1
  and $specs[0].tests[0].results[0].status == "passed"
  and [$specs[0].tests[0].results[0].steps[]?.title] == $steps
  and .stats.expected == 1 and .stats.unexpected == 0 and .stats.skipped == 0 and .stats.flaky == 0' "$W/walk.json" >/dev/null ||
  fail "the walk's report isn't one passed test '$TITLE' with the walk's steps: $(jq -c '[.. | objects | select(has("specs")) | .specs[] | {title, results: [.tests[].results[] | {status, steps: [.steps[]?.title]}]}], .stats' "$W/walk.json" 2>/dev/null | head -c 1500)"
echo "ok: the walk passed, step by step"

# 3. The server's records.
"$BIN" audit list --json --limit 0 --state-dir "$DIR/state" >"$W/audit.json" </dev/null || fail "salsa audit list failed"
U=$(jq -r '[.entries[] | select(.action == "consent.granted" and .detail.client_id == "demo-agent")] | .[0].actor // empty' "$W/audit.json")
[[ $U =~ ^u-[0-9a-f]{24}$ ]] || fail "no consent.granted for demo-agent by a user: $(jq -c '[.entries[] | select(.action == "consent.granted")]' "$W/audit.json" | head -c 600)"
APP="^mc-[0-9a-f]{24}/for:$U\$"
audit() { # FILTER WHAT: some entry passes FILTER
  jq -e --arg u "$U" --arg app "$APP" "any(.entries[]; $1)" "$W/audit.json" >/dev/null || fail "the audit log has no $2"
}
audit '.action == "consent.granted" and .actor == $u and .detail.client_id == "demo-agent" and .detail.assurance == "loopback"' \
  "consent.granted for demo-agent with assurance loopback"
for t in "terminal dev-ssh" "desktop dev-vnc" "desktop dev-rdp"; do
  read -r kind target <<<"$t"
  audit ".action == \"session.opened\" and .actor == \$u and .detail.kind == \"$kind\" and .detail.target == \"$target\"" \
    "session.opened ($kind on $target) by alice"
done
for target in dev-ssh prod-ssh dev-vnc; do
  audit ".action == \"session.opened\" and (.actor | test(\$app)) and .detail.kind == \"agent\" and .detail.target == \"$target\"" \
    "session.opened (agent on $target) by the agent for alice"
done
jq -e --arg app "$APP" '[.entries[] | select(.action == "policy.decided" and (.actor | test($app)) and .detail.action == "shell.run")
  | .detail.decision] as $d | ($d | index("held")) as $h | ($d | index("confirmed")) as $c
  | $h != null and $c != null and $h < $c' "$W/audit.json" >/dev/null ||
  fail "the audit log has no policy.decided held, then confirmed, for the agent's shell.run: $(jq -c '[.entries[] | select(.action == "policy.decided") | .detail | {action, decision}]' "$W/audit.json" | head -c 600)"
audit '.action == "approval.decided" and .actor == $u and .detail.decision == "confirmed" and .detail.via == "page" and .detail.target == "prod-ssh"' \
  "approval.decided (confirmed, via page, prod-ssh) by alice"
jq -e --arg u "$U" '[.entries[] | select(.action == "session.lease" and .actor == $u) | .detail | [.op, .state]] as $l
  | ($l | index([["take_over", "person"]])) as $t | ($l | index([["hand_back", "agent"]])) as $b
  | $t != null and $b != null and $t < $b' "$W/audit.json" >/dev/null ||
  fail "the audit log has no session.lease take_over, then hand_back, by alice: $(jq -c '[.entries[] | select(.action == "session.lease") | .detail]' "$W/audit.json" | head -c 600)"
"$BIN" recording list --json --state-dir "$DIR/state" >"$W/recordings.json" </dev/null || fail "salsa recording list failed"
for target in dev-ssh dev-vnc dev-rdp; do
  jq -e --arg u "$U" --arg t "$target" 'any(.recordings[]; .principal == $u and .target == $t)' "$W/recordings.json" >/dev/null ||
    fail "no recording of alice's session on $target: $(jq -c '[.recordings[] | {kind, target, principal}]' "$W/recordings.json" | head -c 900)"
done
for target in dev-ssh prod-ssh dev-vnc; do
  jq -e --arg app "$APP" --arg t "$target" 'any(.recordings[]; (.principal // "" | test($app)) and .target == $t)' "$W/recordings.json" >/dev/null ||
    fail "no recording of the agent's session on $target: $(jq -c '[.recordings[] | {kind, target, principal}]' "$W/recordings.json" | head -c 900)"
done
echo "ok: the audit log and the recordings show alice's sessions, her consent, her confirmation and her take-over, and the agent's sessions"

# 4. It stops, and leaves nothing running.
pids=$(jq -r '.pids[]' "$J")
kill -TERM "$ENV_PID"
rc=0
for ((i = 0; i < 150; i++)); do alive "$ENV_PID" || break; sleep 0.1; done
alive "$ENV_PID" && fail "tools/demo-env.sh was still running 15 s after SIGTERM"
wait "$ENV_PID" || rc=$?
ENV_PID=""
((rc == 0)) || fail "tools/demo-env.sh exited $rc after SIGTERM: $(tail -c 600 "$W/env.err")"
for p in $pids; do
  for ((i = 0; i < 50; i++)); do alive "$p" || break; sleep 0.1; done
  alive "$p" && fail "pid $p ($(tr '\0' ' ' <"/proc/$p/cmdline" | head -c 200)) outlived tools/demo-env.sh"
done
left=$(pgrep -f -- "$DIR" || true)
[[ -z $left ]] || fail "processes naming $DIR outlived tools/demo-env.sh: $(for p in $left; do tr '\0' ' ' <"/proc/$p/cmdline" 2>/dev/null; echo; done | head -c 600)"
[[ -z $(ls -A "$DIR/run") ]] || fail "$DIR/run isn't empty after the demo: $(ls -A "$DIR/run")"
echo "ok: the demo stops on SIGTERM and leaves no process behind"

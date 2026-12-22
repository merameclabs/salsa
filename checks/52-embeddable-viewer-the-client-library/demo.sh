#!/usr/bin/env bash
# shellcheck disable=SC2034  # EDGE, TARGET_HOME and the like are read by the sourced helpers
# Gate 52's demo, for trying it by hand: a page on another origin shows a terminal and a
# desktop through @salsa/elements, with tickets from its backend. In the dev shell, after `cargo
# build --release` and `npm --prefix web run build` (which builds the packages' dist/):
#
#   bash checks/52-embeddable-viewer-the-client-library/demo.sh
#
# It starts gate 01's test sshd and a 1024x768 vnc testenv, the release `salsa serve --dev --listen
# 127.0.0.1:8452` on a state directory of its own with the targets dev-ssh and dev-vnc and an
# [embed] that lists http://localhost:8453 and the dev principal, and the plain example
# (web/examples/plain/serve.py) on http://localhost:8453 as the dev principal, for those two
# targets. It prints
#   ready host=http://localhost:8453/?terminal=dev-ssh&desktop=dev-vnc salsa=https://127.0.0.1:8452 state=S
# and its commands. The example's lines (`ticket open dev-ssh 200`, …) follow as they come. Then it
# reads commands, one a line:
#   check   prints one line per session in the audit log: `session ID KIND OWNER USER open`, or
#           `… closed REASON` (USER is `-` for a session that isn't an embed's)
#   quit    stops the example, serve and the testenvs, and exits 0
set -euo pipefail
REPO_ROOT=${REPO_ROOT:-$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)}
export REPO_ROOT
export SALSA_BIN=${SALSA_BIN:-$REPO_ROOT/target/release/salsa}
export SALSA_DEV_BIN=${SALSA_DEV_BIN:-$REPO_ROOT/target/release/salsa-dev}
# shellcheck source=../24-vnc-desktop/lib.sh
source "$REPO_ROOT/checks/24-vnc-desktop/lib.sh"
HOST_PID=""
SERVE_PID=""
stop_all() {
  [[ -z $HOST_PID ]] || { kill -TERM "$HOST_PID" 2>/dev/null || true; wait "$HOST_PID" 2>/dev/null || true; }
  [[ -z $SERVE_PID ]] || { kill -TERM "$SERVE_PID" 2>/dev/null || true; wait "$SERVE_PID" 2>/dev/null || true; }
  HOST_PID=""
  SERVE_PID=""
}
trap 'stop_all; target_kill; cleanup24' EXIT

LISTEN=127.0.0.1:8452
HOST=http://localhost:8453
STATE=$W/state
mkdir -m 700 "$STATE"
[[ -x $SALSA_BIN && -x $DEV ]] || fail "build first: cargo build --release -p salsa -p salsa-dev"
for f in web/packages/client/dist/salsa-client.js web/packages/elements/dist/salsa-elements.js; do
  [[ -s $REPO_ROOT/$f ]] || fail "build the web client first: npm --prefix web run build ($f is missing)"
done

sshd_start
TARGET_HOME=$SSHD_DIR/home
vnc_start A --size 1024x768
{
  target_toml dev-ssh "$SSHD_PORT" "$SSHD_HOSTKEY"
  vnc_toml dev-vnc "$A_PORT"
  printf '\n[embed]\norigins = ["%s"]\nprincipals = ["dev"]\n' "$HOST"
} >"$W/salsa.toml"

# Created here, so the first poll can't run before the background shell has opened them: jq on a
# missing file exits 2, which ends this check under set -e.
: >"$W/serve.out"
: >"$W/serve.err"
"$SALSA_BIN" serve --dev --listen "$LISTEN" --state-dir "$STATE" --config "$W/salsa.toml" \
  >"$W/serve.out" 2>"$W/serve.err" &
SERVE_PID=$!
line=""
for ((i = 0; i < 1000; i++)); do # up to 10 s
  line=$(jq -cR 'fromjson? | select(.event? == "listening")' "$W/serve.out" 2>/dev/null | head -n 1)
  [[ -n $line ]] && break
  alive "$SERVE_PID" || fail "salsa serve exited before listening: $(tail -n 20 "$W/serve.err")"
  sleep 0.01
done
[[ -n $line ]] || fail "salsa serve printed no startup line within 10 s: $(tail -n 20 "$W/serve.err")"
sshd_trust "$STATE"

python3 -I "$REPO_ROOT/web/examples/plain/serve.py" --port 8453 --agent-file "$STATE/dev-agent.json" \
  --target dev-ssh --target dev-vnc --user demo@plain.example >"$W/host.out" 2>"$W/host.err" &
HOST_PID=$!
for ((i = 0; i < 1000; i++)); do # up to 10 s
  [[ $(head -n 1 "$W/host.out" 2>/dev/null) == "plain: $HOST/" ]] && break
  alive "$HOST_PID" || fail "the plain example exited: $(tail -n 20 "$W/host.err")"
  sleep 0.01
done
[[ $(head -n 1 "$W/host.out" 2>/dev/null) == "plain: $HOST/" ]] ||
  fail "the plain example printed no 'plain: $HOST/' line within 10 s: $(tail -n 5 "$W/host.err")"
tail -n +2 -f "$W/host.out" &
TAIL_PID=$!
trap 'kill "$TAIL_PID" 2>/dev/null || true; stop_all; target_kill; cleanup24' EXIT

echo "ready host=$HOST/?terminal=dev-ssh&desktop=dev-vnc salsa=https://$LISTEN state=$STATE"
echo "commands: check | quit"

check() {
  SALSA_STATE_DIR=$STATE "$SALSA_BIN" audit list --json --limit 0 >"$W/audit.json" </dev/null ||
    { echo "salsa audit list failed"; return 0; }
  jq -r '
    [.entries[] | select(.action == "session.opened" or .action == "session.closed")] as $e
    | ($e | map(select(.action == "session.closed")) | map({(.subject): .detail.reason}) | add // {}) as $closed
    | $e[] | select(.action == "session.opened")
    | "session \(.subject) \(.detail.kind) \(.actor) \(.detail.user // "-") "
      + (if $closed[.subject] then "closed \($closed[.subject])" else "open" end)' "$W/audit.json"
}

while IFS= read -r cmd; do
  case $cmd in
    check) check ;;
    quit) break ;;
    "") ;;
    *) echo "unknown command: $cmd (check | quit)" ;;
  esac
done
exit 0

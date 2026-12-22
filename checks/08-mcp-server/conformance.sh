#!/usr/bin/env bash
# mcp.conformance: the MCP conformance suite's server scenarios that apply to Salsa, at protocol
# version 2026-07-28, through the shim, judged by conformance.py.
# - The suite is installed from conformance/package-lock.json into target/mcp-conformance,
#   once per version of the lock file, by `npm ci --ignore-scripts` from the npm registry.
# - salsa serve runs without targets: no scenario opens a session.
set -euo pipefail
source "$GATE_DIR/lib.sh"
SHIM_PID=""
trap '[[ -n $SHIM_PID ]] && kill "$SHIM_PID" 2>/dev/null; cleanup' EXIT

DIR=$REPO_ROOT/target/mcp-conformance
LOCK_DIR=$C8/conformance
want=$(cat "$LOCK_DIR/package.json" "$LOCK_DIR/package-lock.json" | sha256sum | cut -d' ' -f1)
if [[ $(cat "$DIR/.installed" 2>/dev/null) != "$want" ]]; then
  rm -rf "$DIR"
  mkdir -p "$DIR"
  cp "$LOCK_DIR/package.json" "$LOCK_DIR/package-lock.json" "$DIR/"
  # The update notifier can outlive npm and hold its output open.
  if ! (cd "$DIR" && NO_UPDATE_NOTIFIER=1 npm ci --ignore-scripts --no-audit --no-fund --no-update-notifier \
    >"$W/npm-ci.log" 2>&1); then
    tail -n 30 "$W/npm-ci.log" >&2
    fail "npm ci of the conformance suite failed (registry.npmjs.org must be reachable)"
  fi
  echo "$want" >"$DIR/.installed"
fi
SUITE=$DIR/node_modules/@modelcontextprotocol/conformance/dist/index.js
[[ $(node "$SUITE" --version) == 0.2.0-alpha.12 ]] || fail "the conformance suite isn't version 0.2.0-alpha.12"

salsa_start
python3 -I "$C8/conformance.py" shim "$SALSA_STATE" >"$W/shim.port" 2>"$W/shim.stderr" &
SHIM_PID=$!
wait_for 10 test -s "$W/shim.port" || fail "the shim printed no port"
PORT=$(cat "$W/shim.port")

for scenario in server-stateless tools-list caching http-header-validation http-custom-header-server-validation \
  server-sse-multiple-streams; do
  rc=0
  node "$SUITE" server --url "http://127.0.0.1:$PORT/mcp" --scenario "$scenario" --spec-version 2026-07-28 \
    -o "$W/results/$scenario" >"$W/$scenario.log" 2>&1 || rc=$?
  echo "$scenario: exit $rc (the judge decides)"
done
python3 -I "$C8/conformance.py" judge "$W/results"

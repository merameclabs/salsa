#!/usr/bin/env bash
# Gate 19: the MCP conformance suite's authorization-server scenarios, against login mode with a
# registered public client, at protocol version 2026-07-28:
# - authorization-server-metadata-endpoint: the metadata, its issuer, endpoints, code and S256, and
#   client_id_metadata_document_supported;
# - authorization-code-grant: the suite prints an authorization URL and waits for its callback on
#   127.0.0.1; oauth.py does the person's part (the consent page as alice, Allow, the
#   redirect), and the suite checks the redirect (code, state, iss) and the token answer.
# The suite is gate 08's (0.2.0-alpha.12), installed from its lock file into target/mcp-conformance
# when it isn't there. It runs on Node, which trusts the server's certificate through
# NODE_EXTRA_CA_CERTS. Every check must be SUCCESS: no FAILURE, WARNING or SKIPPED.
set -euo pipefail
source "$REPO_ROOT/checks/19-mcp-authorization-server/lib.sh"
trap cleanup19 EXIT

DIR=$REPO_ROOT/target/mcp-conformance
LOCK_DIR=$REPO_ROOT/checks/08-mcp-server/conformance
want=$(cat "$LOCK_DIR/package.json" "$LOCK_DIR/package-lock.json" | sha256sum | cut -d' ' -f1)
if [[ $(cat "$DIR/.installed" 2>/dev/null) != "$want" ]]; then
  rm -rf "$DIR"
  mkdir -p "$DIR"
  cp "$LOCK_DIR/package.json" "$LOCK_DIR/package-lock.json" "$DIR/"
  if ! (cd "$DIR" && NO_UPDATE_NOTIFIER=1 npm ci --ignore-scripts --no-audit --no-fund --no-update-notifier \
    >"$W/npm-ci.log" 2>&1); then
    tail -n 30 "$W/npm-ci.log" >&2
    fail "npm ci of the conformance suite failed (registry.npmjs.org must be reachable)"
  fi
  echo "$want" >"$DIR/.installed"
fi
SUITE=$DIR/node_modules/@modelcontextprotocol/conformance/dist/index.js
[[ $(node "$SUITE" --version) == 0.2.0-alpha.12 ]] || fail "the conformance suite isn't version 0.2.0-alpha.12"

oauth_env
client_add conformance --redirect-uri http://127.0.0.1/callback --display-name "MCP conformance"
cookie_of alice@example.test
CB=$(free_port)
mkdir -p "$W/results"
NODE_EXTRA_CA_CERTS=$CA node "$SUITE" authorization --url "$PUBLIC" --client-id conformance --resource "$RES" \
  --port "$CB" --spec-version 2026-07-28 -o "$W/results" >"$W/suite.out" 2>&1 &
SUITE_PID=$!
bg_add "$SUITE_PID"

url=""
for ((i = 0; i < 3000; i++)); do # up to 30 s
  url=$(grep -oE "^$(regex_quote "$PUBLIC")/oauth/authorize\\?[^[:space:]]+" "$W/suite.out" | head -n 1 || true)
  [[ -n $url ]] && break
  alive "$SUITE_PID" || break
  sleep 0.01
done
[[ -n $url ]] || fail "the suite printed no authorization URL: $(tail -n 30 "$W/suite.out")"
opj browser browser --cookie="$COOKIE" -- "$url"
jqe browser '.request.status == 200 and .request.body.state == "consent" and .decide.status == 200
  and (.location | startswith("http://127.0.0.1:" + $p + "/callback?code=")) and .callback_status == 200' --arg p "$CB"

rc=0
for ((i = 0; i < 6000; i++)); do # up to 60 s
  alive "$SUITE_PID" || break
  sleep 0.01
done
alive "$SUITE_PID" && fail "the suite didn't finish within 60 s of the callback: $(tail -n 30 "$W/suite.out")"
wait "$SUITE_PID" || rc=$?
python3 -I - "$W/results" "$rc" "$W/suite.out" <<'PY'
import json
import sys
from pathlib import Path

results, rc, out = Path(sys.argv[1]), int(sys.argv[2]), Path(sys.argv[3])
want = {"authorization-server-metadata-endpoint": {"authorization-server-metadata", "authorization-server-metadata-cimd"},
        "authorization-code-grant": {"authorization-code-grant"}}
problems = []
for scenario, ids in want.items():
    dirs = sorted(results.glob(f"authorization-server-{scenario}-*"))
    if len(dirs) != 1:
        problems.append(f"{scenario}: {len(dirs)} result directories")
        continue
    checks = json.loads((dirs[0] / "checks.json").read_text())
    seen = {c["id"] for c in checks}
    if not ids <= seen:
        problems.append(f"{scenario}: no check {sorted(ids - seen)}")
    for c in checks:
        if c["status"] != "SUCCESS":
            problems.append(f"{scenario}: {c['id']} is {c['status']}: {c.get('errorMessage') or c.get('description')}")
if rc != 0:
    problems.append(f"the suite exited {rc}")
if problems:
    print("FAIL: " + "; ".join(problems), file=sys.stderr)
    print(out.read_text()[-3000:], file=sys.stderr)
    sys.exit(1)
print("ok: the conformance suite's authorization-server-metadata-endpoint and authorization-code-grant pass")
PY

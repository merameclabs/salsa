#!/usr/bin/env bash
# Gate 19's bench, on a release salsa serve in login mode with the test IdP and sshd, and a
# registered client with an https redirect. oauth.py signs alice in and takes a token through the
# flow, then:
# - bearer_run_ms: 50 MCP shell_run calls of `true` on one open session, with the client token, on
#   one kept-alive HTTPS connection, after 5 to warm up;
# - refresh_ms: 30 refresh_token grants in a row, each rotating the last, each on a fresh TLS
#   connection.
# It prints one JSON object: {"bearer_run_ms": {"p50", "p95", "max", "n"}, "refresh_ms": {…}}.
set -euo pipefail
source "$REPO_ROOT/checks/19-mcp-authorization-server/lib.sh"
trap cleanup19 EXIT

oauth_env
client_add perf-app --redirect-uri https://perf.example/cb
cookie_of alice@example.test
flow p1 "$COOKIE" perf-app https://perf.example/cb
[[ -n $TOKEN && -n $REFRESH ]] || fail "the flow gave no tokens: $(head -c 400 "$W/p1.json")"
opj open tool --token "$TOKEN" session_open '{"target": "dev-ssh", "open_key": "perf"}'
jqe open '.status == 200 and .is_error == false'
HANDLE=$(jqr open .sc.handle)
op bench-run --token "$TOKEN" --handle "$HANDLE" --count 5 >"$W/warm.json" 2>"$W/warm.err" ||
  fail "the warm-up failed: $(tail -c 400 "$W/warm.err")"
op bench-run --token "$TOKEN" --handle "$HANDLE" --count 50 >"$W/run.json" 2>"$W/run.err" ||
  fail "bench-run failed: $(tail -c 400 "$W/run.err")"
op bench-refresh --client-id perf-app --refresh-token="$REFRESH" --count 30 >"$W/refresh.json" 2>"$W/refresh.err" ||
  fail "bench-refresh failed: $(tail -c 400 "$W/refresh.err")"
jq -cs '{bearer_run_ms: .[0].bearer_run_ms, refresh_ms: .[1].refresh_ms}' "$W/run.json" "$W/refresh.json"

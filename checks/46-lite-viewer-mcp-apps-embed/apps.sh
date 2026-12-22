#!/usr/bin/env bash
# Gate 46: MCP Apps at /mcp, black-box, in --dev, on the fake desktop and dev-ssh, through apps.py
# as --dev's agent.
# - Without the UI capability: tools/list is api/mcp-tools.json exactly (eleven tools, no _meta),
#   server/discover's capabilities are {"tools": {}}, resources/list and resources/read are -32601,
#   and live_view_ticket and lease are unknown tools.
# - With it: _meta.ui.resourceUri on session_open and request_human, the two app tools of
#   api/mcp-app-tools.json last, discover with resources, and the model-visible list within 32,768
#   bytes; resources/list exactly; resources/read gives web/dist/mcp-app/live-view.html byte for
#   byte, with connectDomains wss://127.0.0.1:PORT and prefersBorder; an unknown URI is -32002.
# - live_view_ticket: a view ticket, its wss URL, edge, expiry within 61 s and watch URL on a
#   desktop, no ticket in the line; nulls on an ssh session; a JWK with d and another run refused.
# - lease: pause and take_over pause only while the agent holds the lease; hand_back isn't an op.
# Then the same through salsa mcp's MCP 2025-11-25 front (apps.py --front), as VS Code speaks it:
# initialize's capabilities stand for discover's, and the front drops the 2026-only members.
set -euo pipefail
source "$REPO_ROOT/checks/46-lite-viewer-mcp-apps-embed/lib.sh"
trap cleanup45 EXIT

HTML=$REPO_ROOT/web/dist/mcp-app/live-view.html
[[ -s $HTML ]] || fail "$HTML is missing: the web.build check builds it (npm run build)"
fake_start F
watch_env "$(fake_toml fake "$F_PORT")"
python3 -I "$C46/apps.py" --state "$SALSA_STATE" scenario --vnc fake --ssh dev-ssh --html "$HTML" ||
  fail "the MCP Apps scenario failed (above)"
python3 -I "$C46/apps.py" --state "$SALSA_STATE" --front scenario --vnc fake --ssh dev-ssh --html "$HTML" ||
  fail "the MCP Apps scenario through salsa mcp's 2025-11-25 front failed (above)"

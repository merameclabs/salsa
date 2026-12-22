#!/usr/bin/env bash
# shellcheck disable=SC2154  # fake_PORT, fake_EVENTS and the like come from the helpers' printf -v
# sdk.ts.demo: the TypeScript SDK's example (web/packages/sdk/examples/desktop.ts), black-box, as
# `salsa serve --dev`'s dev agent, over real HTTPS with the agent file's ca_file: a job on an ssh
# target over REST, then a desktop over MCP (gate 30's fake desktop, 1920x1080, whose input log
# shows what reached it), where it clicks 300,200 of its 1365x768 screenshot, types `salsa` and
# presses Return. Then the same agent file without its ca_file: the server's certificate isn't
# trusted, and the SDK says `unreachable`.
set -euo pipefail
source "$REPO_ROOT/checks/48-vendor-computer-use-adapters-and/lib.sh"
trap cleanup48 EXIT
EXAMPLE=$REPO_ROOT/web/packages/sdk/examples/desktop.ts

sshd_start
fake_start fake
# $(…) drops target_toml's closing blank line, so the two tables are joined with one.
ws_env "$(target_toml dev-ssh "$SSHD_PORT" "$SSHD_HOSTKEY")"$'\n\n'"$(fake_toml fake "$fake_PORT")"
jq -e '.ca_file | type == "string"' "$AGENT_FILE" >/dev/null || fail "--dev's agent file names no ca_file: $(cat "$AGENT_FILE")"
mark=$(events_mark fake)

RC=0
(cd "$REPO_ROOT/web" && timeout 60 node "$EXAMPLE" --agent-file "$AGENT_FILE" --desktop fake --text salsa --json) \
  >"$W/demo.out" 2>"$W/demo.err" || RC=$?
[[ $RC == 0 ]] || fail "the example exited $RC; stdout: $(tail -c 800 "$W/demo.out"); stderr: $(tail -c 800 "$W/demo.err")"
python3 -I - "$W/demo.out" "$fake_EVENTS" "$mark" <<'PY' || fail "the example's run isn't what it says (above)"
import json
import sys

out = [json.loads(line) for line in open(sys.argv[1]) if line.strip()]
events = [json.loads(line) for line in open(sys.argv[2]) if line.strip()][int(sys.argv[3]):]
bad = []
steps = {o["step"]: o for o in out}
rest = steps.get("rest", {})
if not (rest.get("status") == "exited" and rest.get("exit_code") == 0 and rest.get("output") == "salsa-sdk-ts"):
    bad.append(f"REST's job on dev-ssh: {rest}")
opened = steps.get("opened", {})
if opened.get("image") != {"width": 1365, "height": 768} or not str(opened.get("handle", "")).startswith("sh-"):
    bad.append(f"the desktop opened as {opened}, not 1365x768 with a handle")
acted = steps.get("acted", {})
if not (acted.get("status") == "ran" and acted.get("ran_actions") == 3 and acted.get("screenshot") == "image/png"):
    bad.append(f"the act: {acted}")
presses = [i for i, e in enumerate(events) if e.get("type") == "pointer" and e.get("buttons", 0) & 1]
if not presses:
    bad.append(f"no button press reached the desktop: {events[-10:]}")
else:
    first = events[presses[0]]
    # The example's click, (300, 200) of the image, on the 1920x1080 screen.
    want = (300 * 1920 / 1365, 200 * 1080 / 768)
    if abs(first["x"] - want[0]) > 3 or abs(first["y"] - want[1]) > 3:
        bad.append(f"the press landed at ({first['x']}, {first['y']}), want about ({want[0]:.0f}, {want[1]:.0f})")
    downs = [e["keysym"] for e in events[presses[0]:] if e.get("type") == "key" and e.get("down")]
    typed = [ord(c) for c in "salsa"] + [0xFF0D]
    if downs != typed:
        bad.append(f"the keys pressed after the click were {[hex(k) for k in downs]}, want s a l s a Return")
for b in bad:
    print(f"FAIL: {b}")
if bad:
    sys.exit(1)
print("ok: the TypeScript example ran a job over REST, and its click, salsa and Return reached the desktop over MCP")
PY

# The ca_file is the trust: without it, the system's roots don't know --dev's certificate.
jq 'del(.ca_file)' "$AGENT_FILE" >"$SALSA_STATE/no-ca-agent.json"
RC=0
(cd "$REPO_ROOT/web" && timeout 60 node "$EXAMPLE" --agent-file "$SALSA_STATE/no-ca-agent.json" --json) \
  >"$W/noca.out" 2>"$W/noca.err" || RC=$?
[[ $RC == 1 ]] || fail "without the ca_file the example exited $RC, not 1; stdout: $(tail -c 600 "$W/noca.out"); stderr: $(tail -c 600 "$W/noca.err")"
jq -e 'select(.step == "failed") | .code == "unreachable" and (.detail | test("certificate"))' "$W/noca.out" >/dev/null ||
  fail "without the ca_file the example didn't fail as unreachable for the certificate: $(cat "$W/noca.out")"
echo "ok: without the agent file's ca_file, the server's certificate isn't trusted: $(jq -r .detail "$W/noca.out")"

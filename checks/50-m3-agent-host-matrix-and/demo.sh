#!/usr/bin/env bash
# The demo, for trying the hosts by hand: `salsa serve --dev` with the fake
# desktops s8 and s8-prod (tagged prod) and dev-ssh, and the scripted model with its `demo` script
# (open s8-prod, click at 640,400). It prints `ready`, the state directory, its work directory,
# the targets and the page's URL; it writes a VS Code workspace W/vscode whose .vscode/mcp.json
# starts salsa mcp through the tap (W/vscode/tap.jsonl) and prints the code command line for it;
# last it prints the interactive claude command line (lib.sh's claude_env environment, without
# -p). Then it prints `s8-prod: press at X,Y` for each press the fake desktops log, and runs until
# Ctrl-C.
set -euo pipefail
# Outside the gate (run by hand), the repository is the one this script is in.
export REPO_ROOT=${REPO_ROOT:-$(git -C "$(dirname "$0")" rev-parse --show-toplevel)}
source "$REPO_ROOT/checks/50-m3-agent-host-matrix-and/lib.sh"
trap cleanup50 EXIT

s8_env
model_start demo demo
mkdir -p "$W/vscode/.vscode" "$W/vscode/user" "$W/vscode/ext"
jq -n --arg py "$(command -v python3)" --arg tap "$C50/tap.py" --arg log "$W/vscode/tap.jsonl" \
  --arg salsa "$SALSA_BIN" --arg state "$SALSA_STATE" \
  '{servers: {salsa: {type: "stdio", command: $py,
    args: ["-I", $tap, $log, "--", $salsa, "mcp", "--state-dir", $state]}}}' >"$W/vscode/.vscode/mcp.json"
: >"$W/demo.tap.jsonl"
claude_env demo

echo "ready"
echo "state directory: $SALSA_STATE"
echo "work directory: $W"
echo "targets: s8 (1280x800), s8-prod (1280x800, tagged prod), dev-ssh"
echo "page: $SALSA_URL"
echo "VS Code (its tap log is $W/vscode/tap.jsonl):"
echo "  code --user-data-dir $W/vscode/user --extensions-dir $W/vscode/ext --disable-workspace-trust $W/vscode"
echo "Claude Code (interactive; type go; its tap log is $W/demo.tap.jsonl, the model's log $W/demo.model.jsonl):"
{
  printf 'cd %q && exec env -i' "$CC_CWD"
  printf ' %q' "${CC_ENV[@]}" "$SALSA_CLAUDE" --mcp-config "$W/demo.mcp.json" --strict-mcp-config --allowedTools mcp__salsa
  printf '\n'
} >"$W/claude-demo.sh"
echo "  (the same line is in $W/claude-demo.sh: bash $W/claude-demo.sh runs it)"
sed 's/^/  /' "$W/claude-demo.sh"

# Each press on either fake desktop, as it lands.
python3 -I -c '
import json, sys, time
files = {"s8": open(sys.argv[1]), "s8-prod": open(sys.argv[2])}
buttons = {k: 0 for k in files}
while True:
    quiet = True
    for name, f in files.items():
        line = f.readline()
        if not line:
            continue
        quiet = False
        try:
            e = json.loads(line)
        except ValueError:
            continue
        if e.get("type") == "pointer":
            if e["buttons"] & ~buttons[name]:
                print("%s: press at %d,%d" % (name, e["x"], e["y"]), flush=True)
            buttons[name] = e["buttons"]
    if quiet:
        time.sleep(0.1)
' "$S8_EVENTS" "$S8_PROD_EVENTS" &
PROCS50+=("$!")
wait

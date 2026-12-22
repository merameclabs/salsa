#!/usr/bin/env bash
# s8.hosts-env: the pinned hosts. $SALSA_CLAUDE is nixpkgs' Claude Code
# 2.1.308, and the claude on PATH, if any, isn't it; the lock installs @modelcontextprotocol/sdk
# 1.32.2 into target/s8-hosts; the dev shell's Python has openai-agents 0.20.0 and mcp 2.2.0.
set -euo pipefail
# Outside the gate (run by hand), the repository is the one this script is in.
export REPO_ROOT=${REPO_ROOT:-$(git -C "$(dirname "$0")" rev-parse --show-toplevel)}
source "$REPO_ROOT/checks/50-m3-agent-host-matrix-and/lib.sh"
trap cleanup50 EXIT
[[ -n ${SALSA_CLAUDE:-} && -x $SALSA_CLAUDE ]] || fail "SALSA_CLAUDE isn't an executable: run in the dev shell"
[[ $SALSA_CLAUDE == /nix/store/*-claude-code-*/bin/claude ]] || fail "SALSA_CLAUDE isn't nixpkgs' claude-code: $SALSA_CLAUDE"
v=$(env -i PATH="$PATH" HOME="$W" DISABLE_AUTOUPDATER=1 "$SALSA_CLAUDE" --version)
[[ $v == "2.1.308 (Claude Code)" ]] || fail "\$SALSA_CLAUDE --version: $v, want 2.1.308 (Claude Code)"
echo "claude-code ${v%% *}"
if on_path=$(command -v claude); then
  [[ $(readlink -f "$on_path") != "$(readlink -f "$SALSA_CLAUDE")" ]] ||
    fail "the dev shell put \$SALSA_CLAUDE on PATH ($on_path): it would shadow the person's own Claude Code"
fi
case :$PATH: in *"${SALSA_CLAUDE%/claude}"*) fail "PATH holds $SALSA_CLAUDE's directory" ;; esac
hosts_install
v=$(jq -r .version "$REPO_ROOT/target/s8-hosts/node_modules/@modelcontextprotocol/sdk/package.json")
[[ $v == 1.32.2 ]] || fail "the installed @modelcontextprotocol/sdk is $v, want 1.32.2"
echo "@modelcontextprotocol/sdk $v"
python3 -I - <<'PY' || fail "the dev shell's Python packages"
from importlib.metadata import version
import sys
got = {"openai-agents": version("openai-agents"), "mcp": version("mcp")}
want = {"openai-agents": "0.20.0", "mcp": "2.2.0"}
for k in want:
    print(f"{k} {got[k]}")
sys.exit(0 if got == want else 1)
PY

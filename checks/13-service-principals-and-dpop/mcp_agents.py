#!/usr/bin/env python3
"""Gate 13's probes of `salsa mcp` with service principals. Run with `python3 -I`, from login.sh
and dev.sh, with gate 08's mcp.py as a library.
They read SALSA_BIN (the salsa binary), W (a scratch directory) and REPO_ROOT.

    mcp_agents.py login OWNER OTHER LAB STRANGER
        Each argument is an agent file. As OWNER: server/discover, then session_open on dev-ssh
        and shell_run of `echo mcp-ok`. As OTHER, a principal with the same role: OWNER's handle
        is session_expired for shell_run and session_close, and session_open with the same
        open_key gives another handle, while OWNER's still works. As LAB, a principal without
        dev-ssh's role: session_open is not_found. As STRANGER, whose key isn't registered:
        server/discover is answered with -32600, from salsa mcp itself.
    mcp_agents.py dev STATE
        salsa mcp --state-dir STATE, with no agent file named: server/discover answers.
"""

import os
import sys
from pathlib import Path

sys.path.insert(0, str(Path(os.environ["REPO_ROOT"]) / "checks/08-mcp-server"))
import mcp as m8  # noqa: E402

want, short = m8.want, m8.short


def discover(px, id):
    px.send(m8.req("server/discover", {}, id=id)[0])
    m, _ = px.answer(id)
    return m


def login(owner_af, other_af, lab_af, stranger_af):
    owner = m8.Proxy("--agent-file", owner_af)
    other = m8.Proxy("--agent-file", other_af)
    lab = m8.Proxy("--agent-file", lab_af)
    stranger = m8.Proxy("--agent-file", stranger_af)
    try:
        m = discover(owner, "d1")
        want("result" in m, f"server/discover as the owner: {short(m)}")
        h = owner.tool("session_open", {"target": "dev-ssh", "open_key": "gate-mcp"}, id="o1").ok().sc["handle"]
        t = owner.tool("shell_run", {"handle": h, "cmd": "echo mcp-ok", "login": False}, id="r1").ok()
        want("mcp-ok" in (t.sc.get("head") or ""), f"shell_run's output: {short(t.sc)}")
        print("the owner opens a session and runs a job")

        other.tool("shell_run", {"handle": h, "cmd": "echo stolen", "login": False}, id="x1").error("session_expired")
        other.tool("session_close", {"handle": h}, id="x2").error("session_expired")
        h2 = other.tool("session_open", {"target": "dev-ssh", "open_key": "gate-mcp"}, id="o2").ok().sc["handle"]
        want(h2 != h, "one open_key from two principals gave one handle")
        owner.tool("shell_run", {"handle": h, "cmd": "true", "login": False}, id="r2").ok()
        print("another principal's handle is session_expired, and its open_key is its own")

        lab.tool("session_open", {"target": "dev-ssh", "open_key": "gate-lab"}, id="o3").error("not_found")
        print("a target outside the principal's roles is not_found")

        m = discover(stranger, "s1")
        err = m.get("error") or {}
        want(err.get("code") == -32600 and str(err.get("message", "")).startswith("salsa mcp: the server refused the service principal"),
             f"an unregistered key through salsa mcp: {short(m)}")
        print("an unregistered key gets -32600 from salsa mcp")
    finally:
        for px in (owner, other, lab, stranger):
            px.close()


def dev(state):
    px = m8.Proxy("--state-dir", state)
    try:
        m = discover(px, "d1")
        want("result" in m, f"server/discover through salsa mcp --state-dir: {short(m)}")
        print("salsa mcp finds --dev's agent file")
    finally:
        px.close()


def main():
    try:
        if len(sys.argv) == 6 and sys.argv[1] == "login":
            login(*sys.argv[2:])
        elif len(sys.argv) == 3 and sys.argv[1] == "dev":
            dev(sys.argv[2])
        else:
            sys.exit("usage: mcp_agents.py login OWNER OTHER LAB STRANGER | dev STATE")
    except m8.Fail as e:
        print(f"FAIL: {e}", file=sys.stderr, flush=True)
        sys.exit(1)


if __name__ == "__main__":
    main()

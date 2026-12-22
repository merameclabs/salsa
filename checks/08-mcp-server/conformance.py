#!/usr/bin/env python3
"""Gate 08's conformance-suite helpers. Run with `python3 -I`.

    conformance.py shim STATE
        A loopback bridge for the suite, which can't send an Authorization header and whose
        header scenarios use Node's plain node:http. It listens on a free 127.0.0.1 port, which it
        prints on stdout, and forwards each connection's one request over TLS to the MCP endpoint
        of the `salsa serve --dev` whose state directory is STATE (its dev-agent.json, and
        tls/cert.pem as the only trusted certificate). It adds `Authorization: DPoP <token>` and a
        fresh `DPoP` proof, from `salsa-dev agent headers` with dev-agent.json, for the
        URL the request names (https://, its Host, its path: the Host passes unchanged, so the
        edge sees that URL too), and `Connection: close` to the request and to the response.
        Other header bytes pass unchanged, so the suite's own header values (whitespace, case,
        base64) reach the edge as it sent them. When either side closes, so does the other: a
        client that goes away is a dropped stream at the edge.

    conformance.py judge RESULTS
        Reads RESULTS/<scenario>/**/checks.json of every scenario below, and passes when every
        check is SUCCESS, SKIPPED or INFO, except exactly the allowed failures (ALLOWED), each only
        with its expected message.
"""

import json
import os
import socket
import ssl
import subprocess
import sys
import threading
from pathlib import Path

DEV = os.environ.get("SALSA_DEV_BIN") or str(Path(os.environ.get("REPO_ROOT", ".")) / "target/release/salsa-dev")

SCENARIOS = [
    "server-stateless",
    "tools-list",
    "caching",
    "http-header-validation",
    "http-custom-header-server-validation",
    "server-sse-multiple-streams",
]

NOT_TESTABLE = "Not testable: server does not list the diagnostic tool"
NO_METHOD = "returned JSON-RPC error -32601"
# (scenario, check id) -> how its failure message must start (^) or what it must contain.
ALLOWED = {
    # The suite's diagnostic fixture tools: a product server doesn't list them.
    ("server-stateless", "sep-2575-server-rejects-undeclared-capability"): ("^", NOT_TESTABLE),
    ("server-stateless", "sep-2575-missing-capability-http-400"): ("^", NOT_TESTABLE),
    ("server-stateless", "sep-2575-http-server-no-independent-requests-on-stream"): ("^", NOT_TESTABLE),
    ("server-stateless", "sep-2575-server-no-log-without-loglevel"): ("^", NOT_TESTABLE),
    # Methods of capabilities Salsa doesn't declare.
    ("caching", "sep-2549-prompts-list-caching-hints"): ("in", NO_METHOD),
    ("caching", "sep-2549-resources-list-caching-hints"): ("in", NO_METHOD),
    ("caching", "sep-2549-resources-templates-list-caching-hints"): ("in", NO_METHOD),
}


def head(sock):
    buf = b""
    while b"\r\n\r\n" not in buf:
        chunk = sock.recv(65536)
        if not chunk:
            return None, buf
        buf += chunk
    h, rest = buf.split(b"\r\n\r\n", 1)
    return h.split(b"\r\n"), rest


def without(lines, names):
    return [l for l in lines if not l.split(b":", 1)[0].strip().lower() in names]


def pipe(src, dst):
    try:
        while True:
            data = src.recv(65536)
            if not data:
                break
            dst.sendall(data)
    except OSError:
        pass
    finally:
        for s in (src, dst):
            try:
                s.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass


def auth_lines(agent_file, method, url):
    """One request's DPoP headers, from salsa-dev, as header lines."""
    out = subprocess.run([DEV, "agent", "headers", "--agent-file", str(agent_file), "--method", method, "--url", url],
                         capture_output=True, timeout=60)
    if out.returncode != 0:
        raise OSError(f"salsa-dev agent headers failed: {out.stderr[:300]!r}")
    return [line for line in out.stdout.splitlines() if line]


def bridge(client, host, port, agent_file, ctx):
    up = None
    try:
        lines, rest = head(client)
        if lines is None:
            return
        method, target = (lines[0].split(b" ") + [b"", b""])[:2]
        named = [l.split(b":", 1)[1].strip() for l in lines[1:] if l.split(b":", 1)[0].strip().lower() == b"host"]
        url = "https://" + (named[0] if named else b"").decode(errors="replace") + target.decode(errors="replace").split("?")[0]
        out = [lines[0]] + without(lines[1:], {b"connection", b"keep-alive", b"authorization", b"dpop"})
        out += auth_lines(agent_file, method.decode(errors="replace"), url) + [b"Connection: close"]
        up = ctx.wrap_socket(socket.create_connection((host, port)), server_hostname=host)
        up.sendall(b"\r\n".join(out) + b"\r\n\r\n" + rest)
        threading.Thread(target=pipe, args=(client, up), daemon=True).start()
        rlines, rrest = head(up)
        if rlines is None:
            client.sendall(rrest)
            return
        rout = [rlines[0]] + without(rlines[1:], {b"connection", b"keep-alive"}) + [b"Connection: close"]
        client.sendall(b"\r\n".join(rout) + b"\r\n\r\n" + rrest)
        pipe(up, client)
    except OSError:
        pass
    finally:
        client.close()
        if up is not None:
            up.close()


def shim(state):
    agent_file = Path(state, "dev-agent.json")
    api = json.loads(agent_file.read_text())
    host, port = api["url"][len("https://") :].rsplit(":", 1)
    ctx = ssl.create_default_context(cafile=str(Path(state, "tls", "cert.pem")))
    srv = socket.create_server(("127.0.0.1", 0))
    print(srv.getsockname()[1], flush=True)
    while True:
        client, _ = srv.accept()
        threading.Thread(target=bridge, args=(client, host, int(port), agent_file, ctx), daemon=True).start()


def judge(results):
    problems, seen = [], 0
    for scenario in SCENARIOS:
        files = sorted(Path(results, scenario).glob("**/checks.json"))
        if len(files) != 1:
            problems.append(f"{scenario}: {len(files)} checks.json files, want 1 (did the suite run?)")
            continue
        checks = json.loads(files[0].read_text())
        if not checks:
            problems.append(f"{scenario}: no checks")
        for c in checks:
            seen += 1
            status, cid, message = c.get("status"), c.get("id"), c.get("errorMessage") or ""
            if status in ("SUCCESS", "SKIPPED", "INFO"):
                continue
            rule = ALLOWED.get((scenario, cid))
            if rule and status == "FAILURE" and (message.startswith(rule[1]) if rule[0] == "^" else rule[1] in message):
                print(f"allowed: {scenario} {cid}: {message[:120]}")
                continue
            problems.append(f"{scenario} {cid}: {status}: {message[:300]}")
    for p in problems:
        print(f"FAIL: {p}", file=sys.stderr)
    print(f"{seen} checks in {len(SCENARIOS)} scenarios, {len(problems)} problems")
    sys.exit(1 if problems else 0)


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "shim":
        shim(sys.argv[2])
    elif len(sys.argv) == 3 and sys.argv[1] == "judge":
        judge(sys.argv[2])
    else:
        sys.exit("usage: conformance.py shim STATE | judge RESULTS")

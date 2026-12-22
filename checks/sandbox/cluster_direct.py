#!/usr/bin/env python3
"""A node's own URL, black-box: a page goes straight to its session's node. Two `salsa serve --dev`
on one SQLite store, each with WebTransport and a URL of its own (`[node] url`, a name the client
resolves to 127.0.0.1), a test sshd (`dev-ssh`), and an OTLP collector the nodes send their
counters to every second (`[telemetry]`).

1. A terminal opened at node 1 is held there (`salsa-dev ticket connect … hold`).
2. Its join, launched and redeemed through node 2 (`POST /api/v1/launches`, `/api/v1/tickets`),
   names node 1's own URL, with node 1's WebTransport certificate, and the instance's URL (node 2's
   address here) as `fallback_url`. Joined there over WebTransport, pinned to that certificate, from
   another origin: no node carried anything (each node's `salsa.relay.carried`, `connection`, is
   still 0 in an export sent after the join).
3. The same join's ticket at its `fallback_url` (as a page that can't reach node 1's URL): node 2
   carries it to node 1, joined, and node 2's counter says 1.
4. A ticket for node 1's session at node 2's own URL is refused there (`unknown_session`), and
   carried nowhere.
5. A node's own URL serves nothing but a session's connection in login mode (the Rust tests); here,
   `--dev`, node 1's address with a foreign `Origin` is refused 403, as before.

With `--measure` (the measure line, on main): a test VNC desktop too, and `salsa-dev bench
relay` on it and on the terminal, each opened at node 1's own URL and resumed there (straight) and
through node 2's address (relayed) alternately, three rounds of 60 echoes; it prints the report as
JSON: each echo's p50 straight (`direct_ms`) and relayed, what the second hop adds, and the load.

Every wait has a deadline. It prints `ok: …` lines, or `FAIL: …` and exits 1.
"""

from __future__ import annotations

import http.client
import http.server
import importlib.machinery
import importlib.util
import json
import os
import shutil
import signal
import ssl
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent


def cluster_module():
    loader = importlib.machinery.SourceFileLoader("salsa_cluster_check", str(HERE / "cluster.py"))
    spec = importlib.util.spec_from_loader(loader.name, loader)
    module = importlib.util.module_from_spec(spec)
    loader.exec_module(module)
    return module


C = cluster_module()
Fail, run, wait_for, SALSA, SALSA_DEV = C.Fail, C.run, C.wait_for, C.SALSA, C.SALSA_DEV


class Collector(http.server.BaseHTTPRequestHandler):
    """An OTLP/HTTP collector: each node's metrics exports, newest last."""
    protocol_version = "HTTP/1.1"
    exports: list[dict] = []
    lock = threading.Lock()

    def log_message(self, *args):
        pass

    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("Content-Length", "0")))
        if self.path == "/v1/metrics":
            with Collector.lock:
                Collector.exports.append({"at": time.monotonic(), "body": json.loads(body)})
        self.send_response(200)
        self.send_header("Content-Length", "0")
        self.end_headers()


def carried(node: str, since: float) -> int | None:
    """NODE's `salsa.relay.carried` connections in its newest export sent after SINCE (monotonic):
    `None` before one."""
    with Collector.lock:
        exports = list(Collector.exports)
    for export in reversed(exports):
        if export["at"] < since:
            return None
        rm = export["body"]["resourceMetrics"][0]
        attrs = {a["key"]: a["value"]["stringValue"] for a in rm["resource"]["attributes"]}
        if attrs.get("service.instance.id") != node:
            continue
        for m in rm["scopeMetrics"][0]["metrics"]:
            if m["name"] == "salsa.relay.carried":
                for p in m["sum"]["dataPoints"]:
                    if p["attributes"][0]["value"]["stringValue"] == "connection":
                        return int(p["asInt"])
        raise Fail(f"{node}'s export has no salsa.relay.carried: {export['body']}")
    return None


def counted(nodes: dict[str, int], since: float) -> None:
    """Waits for each node's export after SINCE, and checks its carried connections."""
    got: dict[str, int | None] = {}

    def all_in() -> bool:
        got.update({n: carried(n, since) for n in nodes})
        return all(v is not None for v in got.values())
    wait_for(10, "each node's export of its counters", all_in)
    if got != nodes:
        raise Fail(f"the nodes' salsa.relay.carried connections: {got}, not {nodes}")


def api(port: int, path: str, body: dict) -> dict:
    conn = http.client.HTTPSConnection("127.0.0.1", port, timeout=30, context=ssl._create_unverified_context())
    try:
        conn.request("POST", path, body=json.dumps(body), headers={"content-type": "application/json"})
        answer = conn.getresponse()
        data = answer.read()
        if answer.status != 200:
            raise Fail(f"POST {path} at 127.0.0.1:{port}: {answer.status} {data[:400]!r}")
        return json.loads(data)
    finally:
        conn.close()


def ticket(port: int, launch: dict, jwk: dict) -> dict:
    """A launch and its redeem at 127.0.0.1:PORT, as Salsa's page makes them."""
    code = api(port, "/api/v1/launches", launch)["code"]
    return api(port, "/api/v1/tickets", {"code": code, "jwk": jwk})


def connect(url: str, answer: dict, key: Path, *attach: str, resolve: str | None = None,
            transport: str = "wss", origin: str | None = None) -> dict:
    """`salsa-dev ticket connect` to URL with ANSWER's ticket."""
    args = [SALSA_DEV, "ticket", "connect", "--url", url, "--insecure", "--ticket", answer["ticket"],
            "--edge", answer["edge"], "--key", str(key), "--transport", transport]
    if resolve:
        args += ["--resolve", resolve]
    if origin:
        args += ["--header", f"Origin: {origin}"]
    if transport == "webtransport":
        for h in (answer.get("webtransport") or {}).get("certificate_hashes", []):
            args += ["--cert-sha256", h]
    for a in attach:
        args += ["--attach", a]
    p = run(*args, check=False, timeout=60)
    if p.returncode != 0:
        raise Fail(f"ticket connect to {url}: exit {p.returncode}: {p.stderr[-800:]}")
    return json.loads(p.stdout.strip().splitlines()[-1])


def measure(n1, n2, own: str) -> dict:
    """`bench relay`: straight to node 1's own URL against relayed through node 2's address."""
    p = run(SALSA_DEV, "bench", "relay", "--direct", f"https://{own}", "--direct-at", "127.0.0.1",
            "--via", n2.url, "--insecure", "--terminal", "dev-ssh", "--desktop", "dev-vnc",
            "--rounds", "3", "--samples", "60", timeout=600)
    print(p.stderr.strip(), file=sys.stderr)
    return json.loads(p.stdout.strip().splitlines()[-1])


def main() -> int:
    argv = sys.argv[1:]
    measuring = "--measure" in argv
    C.use_store([a for a in argv if a != "--measure"])
    w = Path(tempfile.mkdtemp(prefix="cluster-direct-", dir=os.environ.get("GATE_TMP")))
    started: list = []
    procs: list = []
    status = 1
    try:
        store = w / "shared/salsa.db"
        store.parent.mkdir()
        first = w / "node1"
        first.mkdir(mode=0o700)
        (w / "user-ca.pub").write_text(run(SALSA, "ca", "show", "--state-dir", str(first)).stdout)
        sshd = subprocess.Popen([SALSA_DEV, "testenv", "sshd", "--json", "--user-ca", str(w / "user-ca.pub"),
                                 "--target", "dev-ssh"], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                                stdin=subprocess.DEVNULL, text=True, start_new_session=True)
        procs.append(sshd)
        info = json.loads(sshd.stdout.readline())
        cert = json.loads(run(SALSA_DEV, "testenv", "cert", "--dir", str(w / "tls"), "--name", "localhost",
                              "--ip", "127.0.0.1").stdout)
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        context.load_cert_chain(cert["cert_file"], cert["key_file"])
        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Collector)
        server.socket = context.wrap_socket(server.socket, server_side=True)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        target = ("[[target]]\nname = \"dev-ssh\"\nkind = \"ssh\"\nhost = \"127.0.0.1\"\n"
                  f"port = {info['port']}\nuser = {json.dumps(info['user'])}\n"
                  f"host_key_sha256 = {json.dumps(info['host_key_sha256'])}\n"
                  f"\n[telemetry]\notlp = \"https://127.0.0.1:{server.server_address[1]}\"\n"
                  f"ca_file = {json.dumps(cert['ca_file'])}\ninterval_s = 1\n")
        if measuring:
            vnc = subprocess.Popen([SALSA_DEV, "testenv", "vnc", "--json", "--size", "800x600"],
                                   stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, stdin=subprocess.DEVNULL,
                                   text=True, start_new_session=True)
            procs.append(vnc)
            desk = json.loads(vnc.stdout.readline())
            target = (f"[[target]]\nname = \"dev-vnc\"\nkind = \"vnc\"\nhost = \"127.0.0.1\"\n"
                      f"port = {desk['port']}\n\n") + target
        n1 = C.Node(w, 1, store, target, webtransport="on")
        n2 = C.Node(w, 2, store, target, webtransport="on")
        # Each node's own URL: a name of its own on its port, which the client resolves.
        own = {n: f"n{n.i}.salsa.test:{n.port}" for n in (n1, n2)}
        for n in (n1, n2):
            n.config.write_text(n.config.read_text().replace("[node]\n", f"[node]\nurl = \"https://{own[n]}\"\n", 1))
        started += [n1, n2]
        n1.start()
        n1.ready()
        n2.start_args = ["--join", C.join_token(n1.state)]
        n2.start()
        n2.ready()
        if measuring:
            print(json.dumps(measure(n1, n2, own[n1])))
            status = 0
            return status
        key = w / "page.key"
        jwk = json.loads(run(SALSA_DEV, "ticket", "redeem", "--url", n1.url, "--insecure", "--code", "x",
                             "--key", str(key)).stdout)["jwk"]

        # 1. A terminal opened at node 1, held.
        opened = ticket(n1.port, {"target": "dev-ssh"}, jwk)
        if opened.get("fallback_url") is not None or opened["url"] != f"wss://127.0.0.1:{n1.port}/swp":
            raise Fail(f"an open's ticket names {opened['url']} and fallback {opened.get('fallback_url')}")
        each = w / "held.jsonl"
        held = subprocess.Popen(
            [SALSA_DEV, "ticket", "connect", "--url", opened["url"], "--insecure", "--ticket", opened["ticket"],
             "--edge", opened["edge"], "--key", str(key), "--attach", "open:dev-ssh", "--attach", "hold:120000",
             "--each", str(each)], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, stdin=subprocess.DEVNULL,
            start_new_session=True)
        procs.append(held)
        wait_for(20, "the terminal opened at node 1", lambda: each.exists() and each.read_text().strip() != "")
        first_attach = json.loads(each.read_text().splitlines()[0])
        session = first_attach.get("session_id") or first_attach.get("session")
        if not session:
            raise Fail(f"the open at node 1: {first_attach}")
        print(f"ok: a terminal opened at node 1 and held there ({session})")

        # 2. Its join through node 2 names node 1's own URL; joined there over WebTransport.
        since = time.monotonic()
        answer = ticket(n2.port, {"join": session}, jwk)
        n1_url = f"wss://{own[n1]}/swp"
        if answer["url"] != n1_url or answer.get("fallback_url") != f"wss://127.0.0.1:{n2.port}/swp" \
                or not (answer.get("webtransport") or {}).get("certificate_hashes"):
            raise Fail(f"the join's ticket through node 2: {answer | {'ticket': '…'}}")
        got = connect(n1_url, answer, key, f"join:{session}", resolve=f"{own[n1]}:127.0.0.1",
                      transport="webtransport", origin=f"https://127.0.0.1:{n2.port}")
        if [a.get("result") for a in got.get("attach", [])] != ["joined"] or got.get("transport") != "webtransport" \
                or got.get("certificate_sha256") not in answer["webtransport"]["certificate_hashes"]:
            raise Fail(f"the join at node 1's own URL: {got}")
        print(f"ok: a join through node 2 names node 1's own URL, and joins there over WebTransport, "
              f"pinned to node 1's certificate, from another origin: {got['attach']}")
        counted({"n1": 0, "n2": 0}, time.monotonic())
        print("ok: neither node carried a connection (salsa.relay.carried)")

        # 3. At the fallback URL, as a page that can't reach node 1's: carried by node 2.
        answer = ticket(n2.port, {"join": session}, jwk)
        got = connect(answer["fallback_url"], answer, key, f"join:{session}")
        if [a.get("result") for a in got.get("attach", [])] != ["joined"]:
            raise Fail(f"the join at the fallback URL: {got}")
        counted({"n1": 0, "n2": 1}, time.monotonic())
        print(f"ok: the same join at its fallback_url is carried by node 2 to node 1: {got['attach']}")

        # 4. A ticket for node 1's session at node 2's own URL: refused, carried nowhere.
        answer = ticket(n2.port, {"join": session}, jwk)
        got = connect(f"wss://{own[n2]}/swp", answer, key, f"join:{session}", resolve=f"{own[n2]}:127.0.0.1")
        results = [a.get("result") for a in got.get("attach", [])]
        if results != ["unknown_session"]:
            raise Fail(f"a ticket for node 1's session at node 2's own URL wasn't refused: {got}")
        counted({"n1": 0, "n2": 1}, time.monotonic())
        print(f"ok: a ticket for node 1's session is refused at node 2's own URL ({results[0]}), and carried "
              "nowhere")

        # 5. --dev at a node's address keeps its own origin rule.
        conn = http.client.HTTPSConnection("127.0.0.1", n1.port, timeout=30, context=ssl._create_unverified_context())
        conn.request("GET", "/swp", headers={"Origin": "https://evil.example", "Connection": "Upgrade",
                                             "Upgrade": "websocket", "Sec-WebSocket-Version": "13",
                                             "Sec-WebSocket-Key": "dGhlIHNhbXBsZSBub25jZQ=="})
        refused = conn.getresponse().status
        conn.close()
        if refused != 403:
            raise Fail(f"a foreign Origin at node 1's address: {refused}, not 403")
        print("ok: --dev: a foreign Origin at a node's address is refused 403, as before")
        status = 0
    except Fail as e:
        print(f"FAIL: {e}")
        for node in started:
            print(f"--- node {node.i} ({node.state.name}):\n{node.tail()}")
    finally:
        for node in started:
            node.kill(signal.SIGTERM)
        for p in procs:
            if p.poll() is None:
                os.killpg(p.pid, signal.SIGTERM)
                p.wait()
        shutil.rmtree(w, ignore_errors=True)
    return status


if __name__ == "__main__":
    sys.exit(main())

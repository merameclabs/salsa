#!/usr/bin/env python3
"""The audit, black-box: one audit log with several nodes writing. Three `salsa serve --dev` on
one SQLite store (`[store] path`), nodes 2 and 3 joined with a token, each giving
another up after 3 s of silence (`[node] dev_lost_after_s`, which is also how long the SIEM's lease
lasts unrenewed), a test sshd (`dev-ssh`), and three stand-ins every node is configured with: a
SIEM (RFC 5425 syslog over TLS), an OTLP/HTTP collector (`[telemetry]`, every second: metrics at
`/v1/metrics`, spans at `/v1/traces`) and a webhook witness. With `--postgres` (under `tools/pg-scratch run`) the store is a Postgres database:
cluster.py's `use_store`.

1. Agents' terminals held open: one through node 1, two through node 2, and one through node 3 with
   node 1's open key, which is node 1's session again. The collector's last
   export from each node (`service.instance.id`) has `salsa.sessions.open` 1, 2 and 0: the sum is
   the store's open sessions, and none is counted twice. Each call made is one `execute_tool` span
   from the node that holds its session, whichever node the agent reached: node 3's two calls,
   made with a trace context, are node 1's spans, children of the caller's span in its trace. A
   call through node 3 whose caller goes before its reply is node 1's span too, `incomplete`.
2. The three nodes each append 1,000 entries through their audit queues at once (`POST
   /api/dev/audit`): `salsa audit verify` passes, the log is one chain with no gap, and each node's
   1,000 are there in its order.
3. The SIEM gets every entry once, in order, with three nodes up.
4. The sessions closed and anchored: `salsa anchor verify` given node 3's state directory (and
   node 1's) checks every node's anchors and recordings (`nodes`, each ok, with its recordings), and
   `salsa recording verify` given node 3's verifies node 1's recording. The webhook witness has
   each node's anchors (three anchor keys), each node's from 1 with no gap.
5. The exporting node killed (every process at once): another takes the SIEM over within 30 s and
   the entries appended since arrive; what the dead node's death sent twice is at most one batch
   (256). `salsa anchor verify` on a node left fails, naming the dead node.

With `--measure` it does steps 1 to 2 alone, twice, and prints one JSON line: the entries a second
the three writers reach (`entries_per_s`, the better of the two), and the load average beside them.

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
import socket
import ssl
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
# A caller's trace context: its trace and its span.
TRACE, PARENT = "0af7651916cd43dd8448eb211c80319c", "b7ad6b7169203331"


def cluster_module():
    loader = importlib.machinery.SourceFileLoader("salsa_cluster_check", str(HERE / "cluster.py"))
    spec = importlib.util.spec_from_loader(loader.name, loader)
    module = importlib.util.module_from_spec(spec)
    loader.exec_module(module)
    return module


C = cluster_module()
Fail, run, wait_for, SALSA, SALSA_DEV = C.Fail, C.run, C.wait_for, C.SALSA, C.SALSA_DEV

EACH = 1000
BATCH = 256


class Syslog:
    """A SIEM: RFC 5425 frames over TLS, each message's OCSF `metadata.sequence` kept in order."""

    def __init__(self, context: ssl.SSLContext):
        self.seqs: list[int] = []
        self.lock = threading.Lock()
        self.sock = socket.socket()
        self.sock.bind(("127.0.0.1", 0))
        self.sock.listen(16)
        self.port = self.sock.getsockname()[1]
        self.context = context
        threading.Thread(target=self.accept, daemon=True).start()

    def accept(self) -> None:
        while True:
            try:
                conn, _ = self.sock.accept()
            except OSError:
                return
            threading.Thread(target=self.read, args=(conn,), daemon=True).start()

    def read(self, conn: socket.socket) -> None:
        try:
            stream = self.context.wrap_socket(conn, server_side=True)
        except (OSError, ssl.SSLError):
            return
        buf = b""
        while True:
            try:
                data = stream.recv(65536)
            except (OSError, ssl.SSLError):
                return
            if not data:
                return
            buf += data
            while True:
                space = buf.find(b" ")
                if space < 0:
                    break
                n = int(buf[:space])
                if len(buf) < space + 1 + n:
                    break
                message, buf = buf[space + 1:space + 1 + n], buf[space + 1 + n:]
                event = json.loads(message.split(b"\xef\xbb\xbf", 1)[1])
                with self.lock:
                    self.seqs.append(event["metadata"]["sequence"])

    def got(self) -> list[int]:
        with self.lock:
            return list(self.seqs)


class Hooks(http.server.BaseHTTPRequestHandler):
    """The collector (`POST /v1/metrics` and `/v1/traces`) and the webhook witness (`POST
    /anchors`)."""
    protocol_version = "HTTP/1.1"
    metrics: list[dict] = []
    traces: list[dict] = []
    anchors: list[dict] = []
    lock = threading.Lock()

    def log_message(self, *args):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers.get("Content-Length", "0"))))
        got = {"/v1/metrics": Hooks.metrics, "/v1/traces": Hooks.traces, "/anchors": Hooks.anchors}.get(self.path)
        if got is None:
            self.send_response(404)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        with Hooks.lock:
            got.append(body)
        self.send_response(200)
        self.send_header("Content-Length", "0")
        self.end_headers()


def https_hooks(context: ssl.SSLContext) -> int:
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Hooks)
    server.socket = context.wrap_socket(server.socket, server_side=True)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server.server_address[1]


def open_sessions(node: str) -> int | None:
    """The newest export of NODE (its `service.instance.id`): its `salsa.sessions.open`, summed
    over the kinds; `None` before one."""
    with Hooks.lock:
        exports = list(Hooks.metrics)
    for body in reversed(exports):
        rm = body["resourceMetrics"][0]
        attrs = {a["key"]: a["value"]["stringValue"] for a in rm["resource"]["attributes"]}
        if attrs.get("service.instance.id") != node:
            continue
        for m in rm["scopeMetrics"][0]["metrics"]:
            if m["name"] == "salsa.sessions.open":
                return sum(int(p["asInt"]) for p in m["gauge"]["dataPoints"])
        return 0
    return None


def spans() -> list[tuple[str, dict, dict]]:
    """Every span the collector has: its node (the export's `service.instance.id`), the span, and
    its attributes by key."""
    with Hooks.lock:
        exports = list(Hooks.traces)
    found = []
    for body in exports:
        for rs in body["resourceSpans"]:
            node = next(a["value"]["stringValue"] for a in rs["resource"]["attributes"]
                        if a["key"] == "service.instance.id")
            for span in rs["scopeSpans"][0]["spans"]:
                attrs = {a["key"]: next(iter(a["value"].values())) for a in span["attributes"]}
                found.append((node, span, attrs))
    return found


def request(node, method: str, path: str, body: dict | None = None, timeout: float = 120) -> tuple[int, dict]:
    conn = http.client.HTTPSConnection("127.0.0.1", node.port, timeout=timeout,
                                       context=ssl._create_unverified_context())
    try:
        conn.request(method, path, body=json.dumps(body).encode() if body is not None else None,
                     headers={"Sec-Fetch-Site": "same-origin", "Origin": node.url,
                              "Content-Type": "application/json"})
        answer = conn.getresponse()
        data = answer.read()
        return answer.status, (json.loads(data) if data[:1] == b"{" else {"text": data.decode(errors="replace")})
    finally:
        conn.close()


def close(node, handle: str) -> None:
    p = run(SALSA_DEV, "mcp", "call", "--dev", "--state-dir", str(node.state), "--insecure", "session_close",
            json.dumps({"handle": handle}), timeout=60)
    if json.loads(p.stdout).get("isError"):
        raise Fail(f"session_close {handle}: {p.stdout[-400:]}")


def append_at_once(nodes: list, each: int) -> tuple[float, list[str]]:
    """EACH entries through every node's audit queue at once: the seconds from the start to the
    last node's answer, and each node's subject."""
    barrier = threading.Barrier(len(nodes) + 1)
    answers: list = [None] * len(nodes)

    def one(i: int, node) -> None:
        barrier.wait()
        try:
            answers[i] = request(node, "POST", "/api/dev/audit", {"entries": each})
        except Exception as e:  # noqa: BLE001 (reported below)
            answers[i] = (0, {"text": repr(e)})

    threads = [threading.Thread(target=one, args=(i, n)) for i, n in enumerate(nodes)]
    for t in threads:
        t.start()
    barrier.wait()
    started = time.monotonic()
    for t in threads:
        t.join()
    took = time.monotonic() - started
    for node, (code, body) in zip(nodes, answers):
        if code != 200:
            raise Fail(f"POST /api/dev/audit at node {node.i}: {code} {body}")
    return took, [body["subject"] for _, body in answers]


def audit_verify(node) -> dict:
    p = run(SALSA, "audit", "verify", "--json", "--state-dir", str(node.state), check=False)
    if p.returncode != 0:
        raise Fail(f"salsa audit verify at node {node.i} exited {p.returncode}: {p.stdout[-400:]} {p.stderr[-400:]}")
    return json.loads(p.stdout)


def check_chain(node, subjects: list[str], each: int) -> int:
    """The one chain: verified, seq 1 to its head with no gap, each subject's entries 1 to EACH in
    its order. The head."""
    v = audit_verify(node)
    entries = C.audit(node.state)
    seqs = [e["seq"] for e in entries]
    if seqs != list(range(1, len(seqs) + 1)) or v.get("last_seq") != len(seqs):
        raise Fail(f"the audit log isn't one chain from 1 with no gap: {len(seqs)} entries, verify {v}")
    for subject in subjects:
        ns = [e["detail"]["n"] for e in entries if e["action"] == "dev.marked" and e["subject"] == subject]
        if ns != list(range(1, each + 1)):
            raise Fail(f"{subject}'s entries aren't 1 to {each} in order: {len(ns)} of them")
    return len(seqs)


def anchor_verify(node) -> tuple[int, dict]:
    p = run(SALSA, "anchor", "verify", "--json", "--state-dir", str(node.state), check=False, timeout=120)
    return p.returncode, json.loads(p.stdout or "{}")


def main() -> int:
    argv = sys.argv[1:]
    measure = "--measure" in argv
    C.use_store([a for a in argv if a != "--measure"])
    # A measure's stdout is its one JSON line (gatelib's `measure`): its steps' lines go to stderr.
    out = sys.stderr if measure else sys.stdout
    w = Path(tempfile.mkdtemp(prefix="cluster-audit-", dir=os.environ.get("GATE_TMP")))
    started: list = []
    procs: list = []
    status = 1
    try:
        store = w / "shared/salsa.db"
        store.parent.mkdir()
        first = w / "node1"
        first.mkdir(mode=0o700)
        ca = run(SALSA, "ca", "show", "--state-dir", str(first)).stdout
        (w / "user-ca.pub").write_text(ca)
        sshd = subprocess.Popen([SALSA_DEV, "testenv", "sshd", "--json", "--user-ca", str(w / "user-ca.pub"),
                                 "--target", "dev-ssh"], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                                stdin=subprocess.DEVNULL, text=True, start_new_session=True)
        procs.append(sshd)
        info = json.loads(sshd.stdout.readline())
        cert = json.loads(run(SALSA_DEV, "testenv", "cert", "--dir", str(w / "tls"), "--name", "localhost",
                              "--ip", "127.0.0.1").stdout)
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        context.load_cert_chain(cert["cert_file"], cert["key_file"])
        siem = Syslog(context)
        hooks = https_hooks(context)
        target = ("[[target]]\nname = \"dev-ssh\"\nkind = \"ssh\"\nhost = \"127.0.0.1\"\n"
                  f"port = {info['port']}\nuser = {json.dumps(info['user'])}\n"
                  f"host_key_sha256 = {json.dumps(info['host_key_sha256'])}\n")
        ca_file = json.dumps(cert["ca_file"])
        extra = ("dev_lost_after_s = 3\n"
                 f"\n[siem]\nhost = \"127.0.0.1\"\nport = {siem.port}\nca_file = {ca_file}\n"
                 f"\n[telemetry]\notlp = \"https://127.0.0.1:{hooks}\"\nca_file = {ca_file}\ninterval_s = 1\n"
                 f"\n[[witness]]\nname = \"hook\"\nkind = \"webhook\"\nurl = \"https://127.0.0.1:{hooks}/anchors\"\n"
                 f"ca_file = {ca_file}\n")
        nodes = [C.Node(w, i, store, target, extra) for i in (1, 2, 3)]
        n1, n2, n3 = nodes
        started += nodes
        n1.start()
        n1.ready()
        for n in (n2, n3):
            n.start_args = ["--join", C.join_token(n1.state)]
            n.start()
            n.ready()

        # 1. Sessions held open on nodes 1 and 2; node 3's open with node 1's key is node 1's.
        h1, _ = C.mcp_shell(n1, "echo one", "k-1")
        h2a, _ = C.mcp_shell(n2, "echo two", "k-2a")
        h2b, _ = C.mcp_shell(n2, "echo three", "k-2b")
        again, _ = C.mcp_shell(n3, "echo again", "k-1", f"00-{TRACE}-{PARENT}-01")
        if again != h1:
            raise Fail(f"node 3's open with node 1's key isn't node 1's session: {again} and {h1}")
        open_now = int(C.sql(store, "SELECT count(*) FROM open_sessions")[0][0])
        if open_now != 3:
            raise Fail(f"the store has {open_now} open sessions, not 3")
        want = {"n1": 1, "n2": 2, "n3": 0}
        wait_for(20, f"each node's newest export says {want}",
                 lambda: {n: open_sessions(n) for n in want} == want)
        print(f"ok: salsa.sessions.open from three nodes sums to the store's {open_now} open sessions: {want}",
              file=out)
        # Each open and each command is one span, from the node that holds the session.
        wait_for(20, "the collector has the eight calls' spans", lambda: len(spans()) >= 8)
        got = sorted((node, a["gen_ai.tool.name"], int(a["salsa.call"])) for node, _, a in spans())
        calls = [("session_open", 1), ("shell_run", 2)]
        want_spans = sorted([("n1", tool, n + more) for tool, n in calls for more in (0, 2)]
                            + [("n2", tool, n) for tool, n in calls for _ in (0, 1)])
        if got != want_spans:
            raise Fail(f"the calls' spans are {got}, not {want_spans}")
        sessions = {node: {a["salsa.session.id"] for n, _, a in spans() if n == node} for node in ("n1", "n2")}
        if (len(sessions["n1"]), len(sessions["n2"])) != (1, 2):
            raise Fail(f"the spans' sessions aren't one of node 1's and two of node 2's: {sessions}")
        traced = [(node, s.get("parentSpanId")) for node, s, a in spans() if s["traceId"] == TRACE]
        if traced != [("n1", PARENT)] * 2:
            raise Fail(f"the caller's trace hasn't node 3's two calls as node 1's spans under its span: {traced}")
        wrong = [s for _, s, a in spans()
                 if s["name"] != f"execute_tool {a['gen_ai.tool.name']}" or a["gen_ai.operation.name"] != "execute_tool"
                 or "status" in s or a["salsa.call.outcome"] != "complete" or a["salsa.target"] != "dev-ssh"]
        if wrong:
            raise Fail(f"spans that aren't a completed execute_tool on dev-ssh: {wrong}")
        leaked = [w for w in ("echo one", "echo again", "k-1", h1, h2a, h2b) if w in json.dumps(Hooks.traces)]
        if leaked:
            raise Fail(f"the spans carry what the calls did: {leaked}")
        print("ok: eight calls are eight execute_tool spans, each from the node that holds its session; "
              "node 3's, made with a trace context, are node 1's, children of the caller's span", file=out)
        # A call its caller leaves before the reply, through node 3 to node 1's session: still node
        # 1's span, `incomplete`, under the caller's.
        before = len(spans())
        left = subprocess.Popen([C.SALSA_DEV, "mcp", "call", "--dev", "--state-dir", str(n3.state), "--insecure",
                                 "--open", "dev-ssh", "--open-key", "k-1", "--traceparent", f"00-{TRACE}-{PARENT}-01",
                                 "shell_run", json.dumps({"cmd": "sleep 8; echo late", "yield_ms": 20000})],
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        try:
            # salsa-dev says its open only at its end: the open's span says it was made.
            wait_for(20, "node 1's span of node 3's open", lambda: len(spans()) > before)
            time.sleep(1)
            if left.poll() is not None:
                raise Fail(f"node 3's call was answered before its caller left: "
                           f"{left.stderr.read()[-600:]}{left.stdout.read()[-600:]}")
        finally:
            left.kill()
            left.wait()
        wait_for(20, "node 1's spans of the call its caller left", lambda: len(spans()) >= before + 2)
        got = sorted((node, a["gen_ai.tool.name"], a["salsa.call.outcome"], a.get("error.type"),
                      s.get("status", {}).get("code"), s["traceId"], s.get("parentSpanId"))
                     for node, s, a in spans()[before:])
        want_left = [("n1", "session_open", "complete", None, None, TRACE, PARENT),
                     ("n1", "shell_run", "incomplete", "incomplete", 2, TRACE, PARENT)]
        if got != want_left:
            raise Fail(f"the call its caller left through node 3 is {got}, not {want_left}")
        print("ok: a call its caller left through node 3 is node 1's span, incomplete, status ERROR", file=out)

        # 2. Three nodes each append EACH entries at once.
        took, subjects = append_at_once(nodes, EACH)
        head = check_chain(n2, subjects, EACH)
        rate = 3 * EACH / took
        print(f"ok: three nodes appended {EACH} entries each at once in {took:.2f} s ({rate:.0f} a second): "
              f"salsa audit verify passes, one chain of {head} with no gap, each node's in its order", file=out)
        if measure:
            took2, subjects2 = append_at_once(nodes, EACH)
            check_chain(n2, subjects2, EACH)
            best = max(rate, 3 * EACH / took2)
            store_kind = "postgres" if C.POSTGRES else "sqlite"
            print(json.dumps({"store": store_kind, "writers": 3, "entries": 3 * EACH,
                              "entries_per_s": round(best), "seconds": [round(took, 3), round(took2, 3)],
                              "load": os.getloadavg()[0]}))
            status = 0
            return status

        # 3. The SIEM gets each entry once, in order.
        wait_for(30, f"the SIEM has entries 1 to {head}", lambda: len(siem.got()) >= head)
        time.sleep(1.5)
        got = siem.got()
        if got[:head] != list(range(1, head + 1)) or len(got) != len(set(got)):
            dups = len(got) - len(set(got))
            raise Fail(f"the SIEM's entries aren't 1 to {head} once each: {len(got)} received, {dups} twice")
        exporter = C.sql(store, "SELECT node FROM leases WHERE name = 'siem'")[0][0]
        print(f"ok: the SIEM got entries 1 to {len(got)} once each, from {exporter} alone")

        # 4. Sessions closed and anchored: any node checks every node's anchors and recordings.
        for h in (h1, h2a, h2b):
            close(n1 if h == h1 else n2, h)
        entries = C.audit(n1.state)
        rec1 = C.session_of(entries, h1)

        def every_anchored():
            for node in (n3, n1):
                code, v = anchor_verify(node)
                others = {o["node"]: o for o in v.get("nodes", [])}
                if code != 0 or not v.get("ok") or len(others) != 2:
                    return False
                if others.get("n1", {}).get("recordings", 0) < 1 and node is n3:
                    return False
                if others.get("n2", {}).get("recordings", 0) < 2:
                    return False
            return True
        wait_for(30, "salsa anchor verify at nodes 3 and 1 checks every node's anchors and recordings",
                 every_anchored)
        _, v = anchor_verify(n3)
        print(f"ok: salsa anchor verify at node 3: {[(o['node'], o['last_seq'], o['recordings']) for o in v['nodes']]}"
              f" and its own, ok")
        p = run(SALSA, "recording", "verify", rec1, "--state-dir", str(n3.state), check=False, timeout=120)
        if p.returncode != 0:
            raise Fail(f"salsa recording verify {rec1} at node 3: {p.returncode} {p.stderr[-400:]}")
        print("ok: salsa recording verify at node 3 verifies node 1's recording")

        def witnessed():
            with Hooks.lock:
                anchors = list(Hooks.anchors)
            by_kid: dict[str, list[int]] = {}
            for a in anchors:
                by_kid.setdefault(a["kid"], []).append(a["seq"])
            return by_kid
        wait_for(20, "the witness has three nodes' anchors", lambda: len(witnessed()) == 3)
        for kid, seqs in witnessed().items():
            if sorted(set(seqs)) != list(range(1, max(seqs) + 1)):
                raise Fail(f"the witness's anchors of {kid} aren't 1 to {max(seqs)}: {sorted(seqs)}")
        print(f"ok: the webhook witness has each node's anchors: {sorted((k, max(s)) for k, s in witnessed().items())}")

        # 5. The exporting node dies: another carries on within 30 s.
        dead = next(n for n in nodes if f"n{n.i}" == exporter)
        left = [n for n in nodes if n is not dead]
        C.signal_node(dead, signal.SIGKILL)
        dead.proc.wait(timeout=20)
        died = time.monotonic()
        before = siem.got()
        _, more = append_at_once(left, 100)
        head2 = int(C.sql(store, "SELECT max(seq) FROM audit")[0][0])
        wait_for(30, f"the SIEM gets entries to {head2} from another node", lambda: max(siem.got()) >= head2)
        took = time.monotonic() - died
        got = siem.got()
        twice = len(got) - len(set(got))
        if sorted(set(got)) != list(range(1, head2 + 1)):
            raise Fail(f"the SIEM lacks entries: {head2 - len(set(got))} of 1 to {head2}")
        if twice > BATCH:
            raise Fail(f"{twice} entries sent twice, more than one batch ({BATCH})")
        taker = C.sql(store, "SELECT node FROM leases WHERE name = 'siem'")[0][0]
        saved = json.loads((next(n for n in left if f"n{n.i}" == taker).state / "anchors/siem.json").read_text())
        if taker == exporter or not saved.get("exporting"):
            raise Fail(f"the SIEM's lease is {taker}'s, and its siem.json says {saved}")
        print(f"ok: {exporter} killed, {taker} carried on: entries to {head2} within {took:.1f} s, "
              f"{twice} sent twice ({len(got) - len(before)} since the kill)")
        code, v = anchor_verify(left[0])
        if code == 0 or not any(e.startswith(f"node {exporter}: ") for e in v.get("errors", [])):
            raise Fail(f"salsa anchor verify with {exporter} dead: exit {code}, {v}")
        print(f"ok: salsa anchor verify at node {left[0].i} fails, naming {exporter}, which is away")
        status = 0
    except Fail as e:
        print(f"FAIL: {e}")
        for n in started:
            print(f"--- node {n.i}'s log ---\n{n.tail()}")
    finally:
        for n in started:
            n.kill()
        for p in procs:
            try:
                os.killpg(p.pid, signal.SIGTERM)
                p.wait(timeout=10)
            except (ProcessLookupError, subprocess.TimeoutExpired):
                pass
        if status == 0:
            shutil.rmtree(w, ignore_errors=True)
    return status


if __name__ == "__main__":
    sys.exit(main())

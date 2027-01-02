#!/usr/bin/env python3
"""A store that a release made, moved and used by this build: nothing in it is lost or read otherwise.

    update.py               # the check, with SALSA_BIN and SALSA_DEV_BIN (the release binaries)
    update.py make NAME     # makes released/NAME.tar.gz and NAME.json with SALSA_BIN, a release's

released/ holds a small server's state as an earlier release left it (`salsa store backup`): people's
grants, targets of each kind with their pins, secrets, a client's enrolment, a fleet key, a principal, a
policy, a skill changed once, preferences, a run done, a run asleep, and their recordings; and beside it what that release's API said of them.
Every name is made up, and its keys were made for it and open nothing. For each:

1. It is restored by this build's `salsa store restore`, at its own schema version.
   Time: the check passes on any later day. The sleeping run's wait would be over a week after the
   store was made, and its end wakes it. So the restored store's wait is moved, before anything
   starts on it, to begin now and last as long as it did, and the run is then truly asleep. A fleet
   key's `state` is compared with what it must be today, live before its `expires_at` and ended
   from then, and a client's code past its hour with none. Everything else is compared as the release said it, its dates too.
2. A new node doesn't move it: `salsa serve --join`, its token mistyped, is refused with what to do,
   and leaves the store and its directory as they were.
3. A new node with the instance's file (`--instance-file`) moves it, a backup kept first in its own
   state directory.
4. A start moves it, with a backup of it kept first, and removes the copy of the store that a backup
   killed half way left. The API then says all that the release's said, and may say more. A desktop's
   files go as its clipboard does, and a target's tag differs only by the members it has gained.
5. It is used: the target opened with the old CA's certificate, the sleeping run stopped, the
   recordings verified and exported, the audit log verified with its anchors.
6. The backup kept, restored, is the store as it was before the start.

Then on Postgres (a throwaway one, tools/pg-scratch): a store at the schema version before this
build's refuses `--join` the same way, its dump unchanged.
"""

from __future__ import annotations

import gzip
import hashlib
import importlib.machinery
import importlib.util
import json
import os
import shutil
import signal
import sqlite3
import subprocess
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
RELEASED = HERE / "released"


def load(name: str, path: Path):
    loader = importlib.machinery.SourceFileLoader(name, str(path))
    module = importlib.util.module_from_spec(importlib.util.spec_from_loader(name, loader))
    loader.exec_module(module)
    return module


C = load("salsa_cluster_check", ROOT / "checks/sandbox/cluster.py")
A = load("salsa_agent_run", ROOT / "tools/harness/agent-run")
Fail, run, wait_for, SALSA, SALSA_DEV = C.Fail, C.run, C.wait_for, C.SALSA, C.SALSA_DEV
SANDBOXES = '[sandboxes]\ndomains = ["localhost"]\ncidrs = ["127.0.0.1/32"]\n'
# What is read of a store, and the members that a restart or the clock changes.
READS = ["/me/preferences", "/admin/targets", "/admin/secrets", "/admin/users", "/admin/roles",
         "/admin/policy", "/admin/principals", "/admin/client-keys", "/skills", "/runs", "/recordings"]
# The directions a desktop's files go in where only its clipboard's are set.
FOLLOWS = {"both": "both", "to-remote": "upload", "from-remote": "download", "off": "off"}
MOVES = {"seen_at", "updated_at", "last_seen_at", "after"}


class Server:
    """A `salsa serve --dev` on STATE."""

    def __init__(self, state: Path, log: Path, *args: str):
        self.state, self.log = state, log
        port = C.free_port()
        self.url = f"https://127.0.0.1:{port}"
        with open(log, "wb") as out:
            self.proc = subprocess.Popen(
                [SALSA, "serve", "--dev", "--listen", f"127.0.0.1:{port}", "--state-dir", str(state),
                 "--webtransport", "off", *args], stdout=out, stderr=out, stdin=subprocess.DEVNULL,
                start_new_session=True)

    def ready(self) -> Server:
        def up() -> bool:
            if self.proc.poll() is not None:
                raise Fail(f"salsa serve ended (exit {self.proc.returncode}): {self.said()[-1500:]}")
            return '"event":"listening"' in self.said()
        wait_for(60, "salsa serve listening", up)
        return self

    def said(self) -> str:
        return self.log.read_text(errors="replace")

    def stop(self) -> None:
        if self.proc.poll() is None:
            os.killpg(self.proc.pid, signal.SIGTERM)
            self.proc.wait(timeout=30)

    def get(self, path: str) -> dict:
        status, doc = A.api(self.url, "GET", path)
        if status != 200:
            raise Fail(f"GET {path}: {status} {json.dumps(doc)[:400]}")
        return doc


def cli(state: Path, *args: str, stdin: str | None = None) -> str:
    return run(SALSA, *args, "--state-dir", str(state), stdin=stdin).stdout


def facts(server: Server) -> dict:
    """What the API says of the store."""
    said = {path: server.get(path) for path in READS}
    said["salsa user list"] = json.loads(cli(server.state, "user", "list", "--json"))
    for one in said["/runs"]["items"]:
        said[f"/runs/{one['id']}/events"] = server.get(f"/runs/{one['id']}/events")
    for one in said["/recordings"]["items"]:
        said[f"/recordings/{one['id']}"] = server.get(f"/recordings/{one['id']}")
    return said


def lost(old, new, at: str = "") -> list[str]:
    """Where NEW doesn't say what OLD does. A member or an item more is no loss."""
    if isinstance(old, dict) and isinstance(new, dict):
        return [line for key, value in old.items() if key not in MOVES
                for line in ([f"{at}/{key}: gone, was {json.dumps(value)[:120]}"] if key not in new
                             else lost(value, new[key], f"{at}/{key}"))]
    if isinstance(old, list) and isinstance(new, list):
        name = next((k for k in ("id", "seq", "name", "email") if old and all(
            isinstance(x, dict) and k in x for x in old + new) and len({x[k] for x in new}) == len(new)), None)
        if name is not None:
            there = {x[name]: x for x in new}
            return [line for x in old for line in (lost(x, there[x[name]], f"{at}[{x[name]}]") if x[name] in there
                                                   else [f"{at}[{x[name]}]: gone"])]
        if len(old) == len(new):
            return [line for i, pair in enumerate(zip(old, new)) for line in lost(*pair, f"{at}[{i}]")]
    return [] if old == new else [f"{at}: {json.dumps(old)[:160]} became {json.dumps(new)[:160]}"]


def sshd(w: Path, state: Path, procs: list) -> dict:
    """A test sshd that trusts STATE's CA for the target web: what it says of itself."""
    (w / "ca.pub").write_text(cli(state, "ca", "show"))
    proc = subprocess.Popen([SALSA_DEV, "testenv", "sshd", "--json", "--user-ca", str(w / "ca.pub"), "--target", "web"],
                            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, stdin=subprocess.DEVNULL, text=True,
                            start_new_session=True)
    procs.append(proc)
    return json.loads(proc.stdout.readline())


def make(name: str) -> None:
    """released/NAME: the state, and what its release says of it."""
    w = Path(tempfile.mkdtemp(prefix="made-", dir=os.environ.get("GATE_TMP")))
    procs: list = []
    started: list[dict] = []
    server = None
    try:
        state = w / "state"
        state.mkdir(mode=0o700)
        box = sshd(w, state, procs)
        server = Server(state, w / "log").ready()
        cli(state, "target", "add", "web", "--host", "127.0.0.1", "--port", str(box["port"]), "--user", box["user"],
            "--host-key", box["host_key_sha256"], "--role", "ops", "--group", "lab/linux", "--tag", "staging")
        pin = "ab" * 32
        for target, kind, port, extra in (("screen", "vnc", "5900", []),
                                          ("office", "rdp", "3389", ["--user", "alice", "--cert-sha256", pin, "--auth", "ntlm"])):
            cli(state, "secret", "set", f"{target}-pw", "--target", target, stdin=f"made-up-{target}")
            cli(state, "target", "add", target, "--kind", kind, "--host", f"{target}.example.com", "--port", port,
                "--password-ref", f"{target}-pw", "--role", "ops", *extra)
        cli(state, "target", "add", "laptop", "--kind", "vnc", "--client")
        cli(state, "target", "code", "laptop")
        cli(state, "target", "key", "add", "fleet")
        (w / "jwk").write_text(run(SALSA, "principal", "keygen", str(w / "agent.pem")).stdout)
        cli(state, "principal", "add", "ci-bot", "--jwk", str(w / "jwk"), "--role", "ops")
        cli(state, "user", "grant", "alice@example.com", "ops")
        cli(state, "user", "grant", "bob@example.com", "ops", "lab")
        (w / "policy").write_text(cli(state, "policy", "show") + "\n// kept by hand\n")
        cli(state, "policy", "set", str(w / "policy"))
        for words, when in (("First words.", {"If-None-Match": "*"}), ("Restart {{service}}.", {"If-Match": "*"})):
            status, doc = A.api(server.url, "PUT", "/skills/restart-web", {
                "description": "Restart the web server", "instructions": words, "targets": ["web"],
                "inputs": ["service"], "roles": ["ops"]}, when)
            if status not in (200, 201):
                raise Fail(f"the skill: {status} {doc}")
        mine = server.get("/me/preferences")["preferences"]
        status, doc = A.api(server.url, "PUT", "/me/preferences", {**mine, "muted": True}, {"If-Match": "*"})
        if status != 200:
            raise Fail(f"the preferences: {status} {doc}")
        for task, ends, steps in (
                ("Say what runs here", "done", ["say", "I look.", "shell", "echo hello", "say", "It is fine.", "done"]),
                ("Wait for the file", "sleeping", ["wait_for", "the file", "with", "check_every", "600", "with",
                                                   "command", '"test -e /nonexistent"', "done"])):
            p = run(sys.executable, "-I", str(ROOT / "tools/harness/agent-run"), "web", task, "--url", server.url, "--",
                    *steps, timeout=120)
            started.append(json.loads(p.stdout))
            wait_for(60, f"the run {ends}", lambda ends=ends: any(
                r["id"] == started[-1]["run"] and r["state"] == ends for r in server.get("/runs")["items"]))
        # Its recording whole, and anchored.
        wait_for(60, "the recordings anchored", lambda: all(
            r["state"] == "live" or server.get(f"/recordings/{r['id']}")["verification"]["anchor"]
            for r in server.get("/recordings")["items"]))
        # The sleeping run's session as a stop leaves it.
        server.stop()
        server = Server(state, w / "log").ready()
        wait_for(30, "the run asleep again", lambda: any(r["state"] == "sleeping" for r in server.get("/runs")["items"]))
        time.sleep(12)
        cli(state, "node", "file", str(w / "instance"))
        said = facts(server)
        server.stop()
        run(SALSA, "store", "backup", "--state-dir", str(state), "--out", str(w / "made.tar"))
        RELEASED.mkdir(exist_ok=True)
        (RELEASED / f"{name}.tar.gz").write_bytes(gzip.compress((w / "made.tar").read_bytes(), mtime=0))
        (RELEASED / f"{name}.json").write_text(json.dumps(
            {"schema": version(state / "salsa.db"), "instance_file": (w / "instance").read_text(), "api": said},
            indent=1, sort_keys=True) + "\n")
        print(f"made released/{name}")
    finally:
        for one in started:
            subprocess.run([sys.executable, "-I", str(ROOT / "tools/harness/agent-run"), "--stop", json.dumps(one),
                            "--rm"], check=False, capture_output=True, timeout=60)
        stop_all(server, procs)
        shutil.rmtree(w, ignore_errors=True)


def stop_all(server: Server | None, procs: list) -> None:
    if server:
        server.stop()
    for proc in procs:
        if proc.poll() is None:
            os.killpg(proc.pid, signal.SIGTERM)
            proc.wait(timeout=20)


def version(db: Path) -> int:
    with sqlite3.connect(f"file:{db}?mode=ro", uri=True) as conn:
        return conn.execute("PRAGMA user_version").fetchone()[0]


def dump(db: Path) -> list[str]:
    with sqlite3.connect(f"file:{db}?mode=ro", uri=True) as conn:
        return list(conn.iterdump())


def as_of_now(db: Path, api: dict) -> dict:
    """Moves the wait of DB's sleeping run to begin now, and gives what the release's API said, as
    it must read today."""
    api = json.loads(json.dumps(api))
    now = int(time.time())  # wall clock: a run's wait and a key's end are dates
    with sqlite3.connect(db) as conn:
        rows = conn.execute("SELECT id, wait FROM runs WHERE state = 'sleeping'").fetchall()
        if len(rows) != 1:
            raise Fail(f"the store holds {len(rows)} sleeping runs, not one")
        run_id, wait = rows[0][0], json.loads(rows[0][1])
        later = now - wait["started"]
        for at in ("started", "deadline", "next"):
            wait[at] += later
        conn.execute("UPDATE runs SET wait = ? WHERE id = ?", (json.dumps(wait, separators=(",", ":")), run_id))
    conn.close()
    for asleep in (next(r for r in api["/runs"]["items"] if r["id"] == run_id), api[f"/runs/{run_id}/events"]["run"]):
        asleep["wait"]["until"], asleep["wait"]["next_check"] = utc(wait["deadline"]), utc(wait["next"])
    for key in api["/admin/client-keys"]["items"]:
        key["state"] = "live" if key["expires_at"] > utc(now) else "ended"
    for target in api["/admin/targets"]["items"]:
        if target.get("client") and (target["client"]["code_expires_at"] or "9") <= utc(now):
            target["client"]["code_expires_at"] = None
        # A desktop from before it had a files setting moves files as its clipboard goes, over no
        # ssh target.
        settings = target["settings"]
        if settings["kind"] != "ssh" and "files" not in settings:
            settings["files"] = FOLLOWS[settings["clipboard"]["mode"]]
            settings["files_via"] = None
    return api


def tagged(was: dict, api: dict, said: dict) -> None:
    """A target's tag is made over its settings, so it changes where those have members the release
    didn't know, and there alone: the settings less those members still make the tag it gave. Puts
    the tags of now in API, once that is so."""
    there = {t["settings"]["name"]: t for t in said["/admin/targets"]["items"]}
    now = {t["settings"]["name"]: t for t in api["/admin/targets"]["items"]}
    for old in was["/admin/targets"]["items"]:
        name = old["settings"]["name"]
        if name not in there:
            continue  # `lost` says so
        new = there[name]["settings"]
        added = set(now[name]["settings"]) - set(old["settings"])
        if set(new) - set(old["settings"]) != added:
            raise Fail(f"{name}'s settings have {sorted(set(new) - set(old['settings']))} more, not {sorted(added)}")
        if tag({k: v for k, v in new.items() if k not in added}) != old["etag"]:
            raise Fail(f"{name}'s settings, less {sorted(added)}, don't make the tag {old['etag']} they had")
        now[name]["etag"] = tag(new)


def tag(settings: dict) -> str:
    """A target's tag, as `etag` (salsa-control's settings.rs) makes it: over its settings as they
    are answered, in the schema's order."""
    text = json.dumps(settings, separators=(",", ":"), ensure_ascii=False)
    return f'"{hashlib.sha256(text.encode()).hexdigest()[:32]}"'


def utc(at: int) -> str:
    return time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(at))


def digest(path: Path) -> dict[str, str]:
    """Each file under PATH, and its bytes' SHA-256."""
    return {str(p.relative_to(path)): hashlib.sha256(p.read_bytes()).hexdigest()
            for p in sorted(path.rglob("*")) if p.is_file()}


def join_refused(w: Path, config: Path, what: str) -> None:
    """`--join` with a mistyped token, on CONFIG's older store: refused, saying what to do."""
    new = w / "joins"
    p = run(SALSA, "serve", "--dev", "--listen", "127.0.0.1:0", "--state-dir", str(new), "--config", str(config),
            "--join", TYPED, check=False, timeout=30)
    if p.returncode != 1 or "a new node doesn't move the store" not in p.stderr or "Upgrade a node" not in p.stderr:
        raise Fail(f"--join on {what} exited {p.returncode}: {p.stderr[-800:]}")
    if new.exists() and any(new.iterdir()):
        raise Fail(f"--join on {what}, refused, left {digest(new)}")


def moved(state: Path, schema: int, at: Path) -> None:
    """The store AT was moved by the node of STATE, which kept a backup of it."""
    kept = state / "before-update" / f"schema-{schema}.tar"
    if version(at) <= schema or not kept.is_file() or list(kept.parent.iterdir()) != [kept]:
        raise Fail(f"{at} is at {version(at)} (was {schema}); {kept.parent} holds "
                   f"{[p.name for p in kept.parent.iterdir()] if kept.parent.is_dir() else 'nothing'}")


def check(data: Path, w: Path) -> None:
    was = json.loads(data.read_text())
    schema, procs, server = was["schema"], [], None
    tar = w / "made.tar"
    tar.write_bytes(gzip.decompress((RELEASED / f"{data.stem}.tar.gz").read_bytes()))
    try:
        # 1. Restored.
        state = w / "state"
        run(SALSA, "store", "restore", str(tar), "--state-dir", str(state))
        if version(state / "salsa.db") != schema:
            raise Fail(f"restored at schema version {version(state / 'salsa.db')}, not {schema}")
        api = as_of_now(state / "salsa.db", was["api"])
        as_it_was = dump(state / "salsa.db")
        # 2. A new node's token, mistyped.
        shared = w / "shared"
        shared.mkdir(mode=0o700)
        shutil.copy(state / "salsa.db", shared / "salsa.db")
        config = w / "cluster.toml"
        config.write_text(f'[store]\npath = "{shared}/salsa.db"\n\n[node]\nname = "n2"\n\n{SANDBOXES}')
        before = digest(shared)
        join_refused(w, config, "a SQLite store")
        if digest(shared) != before:
            raise Fail("--join, refused, changed the store")
        print(f"ok: a new node's --join on the store at schema version {schema} is refused, saying which node to "
              "upgrade first; the store is as it was, byte for byte")
        # 3. A new node from the instance's file.
        (w / "instance").write_text(was["instance_file"])
        (w / "instance").chmod(0o600)
        server = Server(w / "n2", w / "n2.log", "--config", str(config), "--instance-file", str(w / "instance")).ready()
        server.stop()
        moved(w / "n2", schema, shared / "salsa.db")
        print("ok: a new node with the instance's file moves it, a backup kept first")
        # 4. A start.
        dead = state / ".backup-copy-dead"
        dead.mkdir()
        shutil.copy(state / "salsa.db", dead / "salsa.db")
        (w / "one.toml").write_text(SANDBOXES)
        server = Server(state, w / "log", "--config", str(w / "one.toml")).ready()
        moved(state, schema, state / "salsa.db")
        if dead.exists():
            raise Fail("a start left the copy of the store that a killed backup left")
        said = facts(server)
        tagged(was["api"], api, said)
        gone = [line for path, doc in api.items() for line in lost(doc, said.get(path), path)]
        if gone:
            raise Fail("the API no longer says of the store:\n  " + "\n  ".join(gone[:30]))
        print(f"ok: a start moves it, a backup kept first, and removes a killed backup's copy; the API says all that "
              f"it said ({len(api)} reads)")
        # 5. Used.
        box = sshd(w, state, procs)
        cli(state, "target", "add", "web", "--replace", "--host", "127.0.0.1", "--port", str(box["port"]), "--user",
            box["user"], "--host-key", box["host_key_sha256"], "--role", "ops")
        p = run(SALSA_DEV, "mcp", "call", "--dev", "--state-dir", str(state), "--insecure", "--open", "web", "shell_run",
                json.dumps({"cmd": "printf 'X-%s' DONE"}), check=False)
        if "X-DONE" not in p.stdout:
            raise Fail(f"a command on its target: {(p.stdout + p.stderr)[-800:]}")
        asleep = [r["id"] for r in said["/runs"]["items"] if r["state"] == "sleeping"]
        if len(asleep) != 1:
            raise Fail(f"its runs asleep: {asleep}")
        status, doc = A.api(server.url, "POST", f"/runs/{asleep[0]}/stop")
        if status != 200 or doc.get("state") != "stopped":
            raise Fail(f"the sleeping run stopped: {status} {doc}")
        for one in api["/recordings"]["items"]:
            cli(state, "recording", "verify", one["id"])
            if not cli(state, "recording", "export", one["id"], "--format", "jsonl"):
                raise Fail(f"its recording {one['id']} exports nothing")
        cli(state, "audit", "verify")
        server.stop()
        print("ok: its target opens, its sleeping run stops, its recordings and its audit log verify")
        # 6. The way back.
        run(SALSA, "store", "restore", str(state / "before-update" / f"schema-{schema}.tar"), "--state-dir",
            str(w / "back"))
        if version(w / "back/salsa.db") != schema or dump(w / "back/salsa.db") != as_it_was:
            raise Fail("the backup kept isn't the store as it was")
        print("ok: the backup kept is the store as it was")
    finally:
        stop_all(server, procs)


# A join token of a token's shape that no instance made.
TYPED = ""


def postgres(w: Path) -> None:
    """A store on Postgres one version older than this build's, and a new node."""
    url = os.environ["SALSA_TEST_POSTGRES_PLAIN"]
    config = w / "pg.toml"
    config.write_text(f'[store]\nurl = "{url}"\n\n[node]\nname = "n1"\n\n{SANDBOXES}')
    Server(w / "pg1", w / "pg1.log", "--config", str(config)).ready().stop()

    def sql(statement: str) -> str:
        return run("psql", url, "-XAt", "-v", "ON_ERROR_STOP=1", "-c", statement).stdout.strip()
    table = sql("SELECT table_name FROM information_schema.columns WHERE column_name = 'takes_from'")
    sql(f"UPDATE {table} SET version = version - 1")

    def pg_dump() -> list[str]:
        # pg_dump's \restrict lines carry a random word.
        return [line for line in run("pg_dump", url).stdout.splitlines() if "restrict" not in line]
    before = pg_dump()
    config.write_text(config.read_text().replace('"n1"', '"n2"'))
    join_refused(w, config, "a Postgres store")
    if pg_dump() != before:
        raise Fail("--join, refused, changed the store on Postgres")
    print("ok: --join on an older store on Postgres is refused the same way, its dump as it was")


def main() -> int:
    global TYPED
    if sys.argv[1:2] == ["make"]:
        make(sys.argv[2])
        return 0
    if "SALSA_TEST_POSTGRES_PLAIN" not in os.environ:
        os.execv(ROOT / "tools/pg-scratch", ["pg-scratch", "run", "--", sys.executable, "-I", __file__])
    w = Path(tempfile.mkdtemp(prefix="update-", dir=os.environ.get("GATE_TMP")))
    try:
        # Another instance's token: of the right shape, and none of this store's.
        other = w / "other"
        server = Server(other, w / "other.log").ready()
        TYPED = C.join_token(other)
        server.stop()
        found = sorted(RELEASED.glob("*.json"))
        if not found:
            raise Fail(f"no store in {RELEASED}")
        for data in found:
            print(f"{data.stem}:")
            one = w / data.stem
            one.mkdir()
            check(data, one)
        postgres(w)
    except Fail as e:
        print(f"FAIL: {e}")
        return 1
    finally:
        shutil.rmtree(w, ignore_errors=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())

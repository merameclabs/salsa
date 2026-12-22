#!/usr/bin/env python3
"""container.cluster: tools/container/cluster/compose.yaml, read as Docker Compose reads it, and its
nodes started as it starts them.

    tools/pg-scratch run -- python3 -I checks/container/cluster.py SALSA

It needs no Docker, and keeps the compose file from going stale in two ways:

- **What it says, against what it runs:** each node runs the image's own command
  (tools/container/image.py's COMMAND: the file gives none), set up from its environment alone:
  its https public URL, the instance's file and WebTransport off, the same on
  each node; each node's hostname is its service's name, and its volume is its
  own, at the image's state directory; every path the command and the config name is a config or
  a secret the node mounts; the front's HAProxy config sends to the nodes' shared name on the
  port they listen on, checks their /readyz over TLS, and listens on the port it publishes; the
  store's URL names the Postgres service and its user and database, on a network the two share;
  no secret is in an environment variable, and Postgres takes its password from the same secret
  file as the nodes.
- **What it runs:** the image's command with the nodes' environment and the salsa.toml beside
  the compose file (a file: Compose gives the read-only nodes no inline config), on this machine,
  with the
  release binary SALSA: each container path mapped to a scratch one (the state directory, the
  config, the certificate, /run/secrets), the listener to a free port on loopback, and `[store]
  url` to the Postgres `tools/pg-scratch run` gives. The instance's file is made by the guide's
  command (`salsa node file FILE --new`) and the certificate by openssl. Three nodes started at
  once make one instance (one `made a new instance`, two `joined the instance`), `salsa node list`
  shows three serving, each node's /readyz answers `ok` over TLS, the image's health check passes
  on each, and SIGTERM stops each with status 0.

Prints one line per step. Exits 1 at the first failure.
"""

from __future__ import annotations

import importlib.util
import json
import os
import pathlib
import re
import shutil
import signal
import socket
import ssl
import subprocess
import sys
import tempfile
import time
import typing

import yaml

ROOT = pathlib.Path(__file__).resolve().parents[2]
COMPOSE = ROOT / "tools/container/cluster/compose.yaml"
IMAGE = ROOT / "tools/container/image.py"
DEADLINE = 30.0
NAME = "salsa.test"  # the .env's SALSA_NAME for this run


def fail(message: str) -> typing.NoReturn:
    print(f"container.cluster: FAIL {message}", flush=True)
    sys.exit(1)


def ok(message: str, started: float | None = None) -> None:
    ms = f" ({(time.monotonic() - started) * 1000:.0f} ms)" if started else ""
    print(f"container.cluster: ok {message}{ms}", flush=True)


def image_constants() -> tuple[str, list[str], str, int]:
    """The image's NAME, its COMMAND, its state directory and its port: image.py's own."""
    spec = importlib.util.spec_from_file_location("image", IMAGE)
    assert spec and spec.loader
    image = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(image)
    return image.NAME, list(image.COMMAND), f"/{image.STATE}", image.PORT


def interpolate(text: str, env: dict[str, str]) -> str:
    """Compose's ${VAR}, ${VAR:-default} and ${VAR:?error}, from ENV."""

    def one(m: re.Match) -> str:
        var, op, arg = m.group(1), m.group(2), m.group(3)
        if env.get(var):
            return env[var]
        if op == ":-":
            return arg
        fail(f"${{{var}}} has no value and no default ({arg})")
        return ""

    return re.sub(r"\$\{(\w+)(?:(:[-?])([^}]*))?\}", one, text)


def flag(command: list[str], name: str) -> str:
    return command[command.index(name) + 1]


def config_text(config: dict) -> str:
    """A config's text: inline (content:), or a file beside the compose file (file:)."""
    if "file" in config:
        return (COMPOSE.parent / config["file"]).read_text()
    return config["content"]


def static(compose: dict) -> dict:
    """What the compose file says, checked. Returns what the run needs."""
    errors: list[str] = []
    image_name, image_command, state, port = image_constants()
    services = compose["services"]
    nodes = {
        name: s
        for name, s in services.items()
        if s.get("image", "").startswith(f"{image_name}:")
    }
    if sorted(nodes) != ["node-1", "node-2", "node-3"]:
        errors.append(f"the nodes are {sorted(nodes)}, not node-1, node-2 and node-3")
    secrets = compose.get("secrets", {})
    configs = compose.get("configs", {})
    # The image's own command, which no node replaces: what changes is in its environment.
    command = image_command
    for name, s in nodes.items():
        if "command" in s or "entrypoint" in s:
            errors.append(
                f"{name} replaces the image's command ({' '.join(image_command)}): give its "
                f"settings in environment:"
            )
    environment = nodes["node-1"].get("environment") or {}
    if any((s.get("environment") or {}) != environment for s in nodes.values()):
        errors.append("the nodes' environments differ")
    if (
        sorted(environment)
        != [
            "SALSA_INSTANCE_FILE",
            "SALSA_PUBLIC_URL",
            "SALSA_WEBTRANSPORT",
        ]
        or environment.get("SALSA_WEBTRANSPORT") != "off"
    ):
        errors.append(
            f"a node's environment is {environment}, not its public URL, the instance's file "
            f"and SALSA_WEBTRANSPORT off"
        )
    if not str(environment.get("SALSA_PUBLIC_URL", "")).startswith("https://"):
        errors.append(
            f"the nodes' public URL {environment.get('SALSA_PUBLIC_URL')} isn't https"
        )
    listen_port = int(flag(command, "--listen").rsplit(":", 1)[1])
    mounted: dict[
        str, tuple[str, str]
    ] = {}  # container path: (config or secret, its name)
    for name, s in nodes.items():
        if s.get("hostname") != name:
            errors.append(
                f"{name}'s hostname is {s.get('hostname')!r}, not its service's name"
            )
        if s.get("volumes") != [f"{name}:{state}"]:
            errors.append(
                f"{name}'s volumes are {s.get('volumes')}, not {name}:{state}"
            )
        if name not in compose.get("volumes", {}):
            errors.append(f"{name}'s volume isn't under volumes:")
        if s.get("restart") != "unless-stopped":
            errors.append(f"{name}'s restart is {s.get('restart')!r}")
        for c in s.get("configs", []):
            mounted[c["target"]] = ("config", c["source"])
        for sec in s.get("secrets", []):
            mounted[f"/run/secrets/{sec}"] = ("secret", sec)
    for path, (kind, name) in mounted.items():
        if name not in (configs if kind == "config" else secrets):
            errors.append(
                f"the nodes mount the {kind} {name}, which isn't under {kind}s:"
            )
    for name, sec in secrets.items():
        if not sec.get("file", "").startswith("./secrets/"):
            errors.append(f"the secret {name} isn't a file in ./secrets/: {sec}")
    config_target = flag(command, "--config")
    if mounted.get(config_target, ("", ""))[0] != "config":
        errors.append(f"--config {config_target} isn't a config the nodes mount")
    for c in nodes["node-1"].get("configs", []):
        if nodes["node-1"].get("read_only") and "file" not in configs.get(c["source"], {}):
            errors.append(
                f"the config {c['source']} isn't a file: Compose gives the read-only nodes "
                "no inline one"
            )
    toml = config_text(configs[mounted[config_target][1]])
    instance = environment.get("SALSA_INSTANCE_FILE", "")
    if mounted.get(instance, ("", ""))[0] != "secret":
        errors.append(f"SALSA_INSTANCE_FILE {instance} isn't a secret the nodes mount")
    for path in re.findall(r'"(/[^"]+)"', toml):
        if path not in mounted:
            errors.append(f"salsa.toml names {path}, which the nodes don't mount")
    # The store: Postgres's service, user and database, on a network the nodes share.
    m = re.search(r'url = "postgres://(\w+)@([\w-]+):(\d+)/(\w+)"', toml)
    pg = services.get("postgres", {})
    env = pg.get("environment", {})
    if not m:
        errors.append("salsa.toml's [store] has no postgres:// url")
    else:
        user, host, _, db = m.groups()
        if host not in services or (
            env.get("POSTGRES_USER"),
            env.get("POSTGRES_DB"),
        ) != (
            user,
            db,
        ):
            errors.append(
                f"[store] url names {user}@{host}/{db}, not the service "
                f"postgres's POSTGRES_USER and POSTGRES_DB"
            )
        shared = set(pg.get("networks", [])) & set(nodes["node-1"]["networks"])
        if not shared:
            errors.append("Postgres and the nodes share no network")
    password = re.search(r'password_file = "(/run/secrets/[^"]+)"', toml)
    if not password or env.get("POSTGRES_PASSWORD_FILE") != password.group(1):
        errors.append(
            "Postgres's POSTGRES_PASSWORD_FILE isn't the secret salsa.toml's password_file names"
        )
    for service, s in services.items():
        for key, value in (s.get("environment") or {}).items():
            if re.search(r"PASSWORD|SECRET|KEY|TOKEN", key) and not key.endswith(
                "_FILE"
            ):
                errors.append(f"{service}'s environment has {key}={value}")
    # The front: HAProxy to the nodes' shared name, on their port, /readyz over TLS.
    front = services.get("front", {})
    cfg = config_text(configs[front["configs"][0]["source"]])
    template = re.search(r"server-template \w+ \d+-\d+ ([\w-]+):(\d+)", cfg)
    if not template:
        errors.append("the front's config has no server-template")
    else:
        alias, tport = template.group(1), int(template.group(2))
        for name, s in nodes.items():
            aliases = [
                a
                for net in s["networks"].values()
                if net
                for a in (net.get("aliases") or [])
            ]
            if alias not in aliases:
                errors.append(f"{name} hasn't the name {alias} the front sends to")
        if tport != listen_port:
            errors.append(
                f"the front sends to port {tport}, and the nodes listen on {listen_port}"
            )
    for needed in (
        "mode tcp",
        "option httpchk GET /readyz",
        "check-ssl",
        "resolvers docker",
    ):
        if needed not in cfg:
            errors.append(f"the front's config hasn't {needed!r}")
    bind = re.search(r"bind :(\d+)", cfg)
    published = [interpolate(p, {}) for p in front.get("ports", [])]
    if not bind or published != [f"{port}:{bind.group(1)}"]:
        errors.append(
            f"the front binds {bind and bind.group(1)} and publishes {published}"
        )
    for e in errors:
        print(f"container.cluster: {e}", flush=True)
    if errors:
        fail(f"{len(errors)} things the compose file says are wrong")
    return {
        "command": command,
        "environment": environment,
        "toml": toml,
        "mounted": mounted,
        "state": state,
    }


def readyz(port: int) -> tuple[int, bytes]:
    ctx = ssl.create_default_context()
    ctx.check_hostname = False
    ctx.verify_mode = ssl.CERT_NONE
    with (
        socket.create_connection(("127.0.0.1", port), timeout=5) as raw,
        ctx.wrap_socket(raw, server_hostname=NAME) as s,
    ):
        s.sendall(
            f"GET /readyz HTTP/1.1\r\nHost: {NAME}\r\nConnection: close\r\n\r\n".encode()
        )
        data = b""
        while chunk := s.recv(65536):
            data += chunk
    head, _, body = data.partition(b"\r\n\r\n")
    return int(head.split()[1]), body


def free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def run_nodes(salsa: str, spec: dict, scratch: pathlib.Path) -> None:
    postgres = os.environ.get("SALSA_TEST_POSTGRES_PLAIN")
    if not postgres:
        fail("run it under tools/pg-scratch run, which gives SALSA_TEST_POSTGRES_PLAIN")
    secrets = scratch / "secrets"
    secrets.mkdir(mode=0o700)
    t = time.monotonic()
    made = subprocess.run(
        [salsa, "node", "file", str(secrets / "instance"), "--new"],
        check=False,
        capture_output=True,
        text=True,
    )
    if made.returncode != 0:
        fail(f"salsa node file --new: {made.stderr}")
    ok("the instance's file, by the guide's salsa node file --new", t)
    subprocess.run(
        ["openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256",
         "-nodes", "-days", "30", "-subj", f"/CN={NAME}", "-addext",
         f"subjectAltName=DNS:{NAME}", "-keyout", str(secrets / "tls-key"),
         "-out", str(scratch / "salsa.crt")],
        check=True, capture_output=True,
    )  # fmt: skip
    (secrets / "store-password").write_text("not-asked-on-the-socket\n")
    os.chmod(secrets / "store-password", 0o600)
    # Each container path the nodes mount, mapped to the scratch one.
    paths: dict[str, str] = {}
    for target, (kind, name) in spec["mounted"].items():
        if kind == "secret":
            paths[target] = str(secrets / name)
        elif target == flag(spec["command"], "--config"):
            paths[target] = str(scratch / "salsa.toml")
        else:
            paths[target] = str(scratch / pathlib.Path(target).name)
    toml = spec["toml"]
    for target, here in paths.items():
        toml = toml.replace(f'"{target}"', json.dumps(here))
    toml, n = re.subn(
        r'url = "postgres://[^"]+"', f"url = {json.dumps(postgres)}", toml
    )
    if n != 1:
        fail("salsa.toml has no one [store] url to point at this run's Postgres")
    (scratch / "salsa.toml").write_text(toml)
    nodes = []
    t = time.monotonic()
    for i in (1, 2, 3):
        port = free_port()
        state = scratch / f"node-{i}"
        argv = []
        for word in spec["command"]:
            word = paths.get(word, word)
            if word == spec["state"]:
                word = str(state)
            argv.append(word)
        argv[argv.index("--listen") + 1] = f"127.0.0.1:{port}"
        env = {k: paths.get(v, v) for k, v in spec["environment"].items()}
        log = open(scratch / f"node-{i}.log", "w+")  # noqa: SIM115 (closed in the finally below)
        proc = subprocess.Popen(
            [salsa, *argv],
            env={**os.environ, **env},
            stdout=subprocess.DEVNULL,
            stderr=log,
            start_new_session=True,
        )
        nodes.append((i, port, state, proc, log))

    def logs(tail: int = 3000) -> str:
        return "\n".join(
            f"node-{i}: " + (scratch / f"node-{i}.log").read_text()[-tail:]
            for i, *_ in nodes
        )

    try:
        end = time.monotonic() + DEADLINE
        for i, port, state, proc, log in nodes:
            while "listening addr=" not in (scratch / f"node-{i}.log").read_text():
                if proc.poll() is not None:
                    fail(f"node-{i} ended (exit {proc.returncode}):\n{logs()}")
                if time.monotonic() > end:
                    fail(f"node-{i} didn't listen within {DEADLINE:.0f} s:\n{logs()}")
                time.sleep(0.05)
        said = logs(tail=0)
        counts = (said.count("made a new instance"), said.count("joined the instance"))
        if counts != (1, 2):
            fail(
                f"{counts[0]} nodes made the instance and {counts[1]} joined it:\n{said}"
            )
        ok(
            "three nodes started at once from the image's command, the compose file's environment and config: one made the instance, two joined",
            t,
        )
        t = time.monotonic()
        while True:
            listed = subprocess.run(
                [salsa, "node", "list", "--state-dir", str(nodes[0][2]), "--json"],
                check=False,
                capture_output=True,
                text=True,
            )
            rows = json.loads(listed.stdout)["nodes"] if listed.returncode == 0 else []
            if sum(r.get("state") == "serving" for r in rows) == 3:
                break
            if time.monotonic() - t > DEADLINE:
                fail(f"salsa node list: {listed.stdout}{listed.stderr}")
            time.sleep(0.1)
        ok("salsa node list: three nodes serving", t)
        t = time.monotonic()
        for i, port, *_ in nodes:
            status, body = readyz(port)
            if (status, body.strip()) != (200, b"ok"):
                fail(
                    f"node-{i}'s /readyz answered {status} {body!r}, the front's check wants 200 ok"
                )
            health = subprocess.run(
                [salsa, "healthcheck", "--addr", f"127.0.0.1:{port}"],
                check=False,
                capture_output=True,
                text=True,
            )
            if health.returncode != 0:
                fail(f"node-{i}'s health check: {health.stderr}")
        ok(
            "each node's /readyz answers ok over TLS, and the image's health check passes",
            t,
        )
        t = time.monotonic()
        for i, port, state, proc, log in nodes:
            os.killpg(proc.pid, signal.SIGTERM)
        for i, port, state, proc, log in nodes:
            if proc.wait(timeout=10) != 0:
                fail(f"node-{i} exited {proc.returncode} after SIGTERM:\n{logs()}")
        ok("SIGTERM stopped each, status 0", t)
    finally:
        for i, port, state, proc, log in nodes:
            if proc.poll() is None:
                os.killpg(proc.pid, signal.SIGKILL)
                proc.wait()
            log.close()


def main() -> None:
    if len(sys.argv) != 2:
        print(__doc__.split("\n\n")[1], file=sys.stderr)
        sys.exit(2)
    salsa = sys.argv[1]
    t = time.monotonic()
    compose = yaml.safe_load(interpolate(COMPOSE.read_text(), {"SALSA_NAME": NAME}))
    spec = static(compose)
    ok(
        "the compose file's nodes, front, store and secrets agree with each other and the image",
        t,
    )
    base = os.environ.get("GATE_TMP") or os.path.expanduser("~/scratch")
    os.makedirs(base, exist_ok=True)
    scratch = pathlib.Path(tempfile.mkdtemp(prefix="container-cluster-", dir=base))
    try:
        run_nodes(salsa, spec, scratch)
    finally:
        shutil.rmtree(scratch, ignore_errors=True)


if __name__ == "__main__":
    main()

#!/usr/bin/env python3
"""container.guide: the operator's guide's and the README's copies of the container image's facts.

- The guide's "With Docker Compose" yaml is tools/container/compose.yaml, byte for byte.
- Every `docker run` names the image by its published name, tools/container/image.py's NAME.
- No `docker run` that serves gives a command after NAME, and neither compose file gives a
  `command:` or an `entrypoint:`: a container runs the image's own (image.py's COMMAND), set up
  from its environment. Each `-e VAR=VALUE` names a variable `salsa serve` reads
  (an `env = "…"` of ServeArgs in crates/salsa/src/main.rs), as does each variable of the compose
  files' `environment:`; and the public URL (the image's SETTINGS, or the run's
  SALSA_PUBLIC_URL) is `http://localhost:PORT` when the port is published on 127.0.0.1:PORT, an
  https one when it is published on every address.
- Each `docker run` that serves publishes 8443 on TCP and UDP, mounts the volume at the state
  directory, gives the container the image's seccomp profile (--security-opt SECCOMP), which
  the commands write first (WRITE_PROFILE), and hardens it (HARDENED: a read-only root, every
  capability dropped, no new privileges), as each compose file's Salsa service does; one that runs
  a CLI command (`--rm`, no `serve`) runs `salsa`, of that image or of the older one that a `docker
  tag` before it named NAME:before. None is privileged, adds a capability or goes
  unconfined.
- The README's quick start holds the same of its commands, which are the guide's "For yourself"
  commands, as written.
- Docker Hub's page, tools/container/dockerhub.md, which image.yml sends: its commands are the
  README's quick start's, as written, the first of them the README's first; its links are
  absolute (Docker Hub has no repository to resolve a relative one against); and it is within
  Docker Hub's 25,000 characters.
- Each block that moves the image Compose runs (`docker compose pull`, or the older image given its
  name back) writes that image's profile after it (WRITE_PROFILE).
- "Several containers as one instance", in the guide's page on several nodes (CLUSTER_GUIDE), names
  tools/container/cluster/compose.yaml, whose nodes take the profile its commands write, and its
  fourth node is that file's node-3 with its number changed. Its `docker run` commands and its
  moves to another image are held as the container section's are.
  Its upgrade goes node by node: no `docker compose down`, and each `docker compose up` makes one
  node of that file again (`--no-deps NODE`), between a `salsa node drain` of it and its `salsa node
  undrain`.
- "With Podman": its `podman run` commands are held to the same as the
  `docker run` ones, with the image by its full name (PODMAN_NAME). Its Quadlet unit is
  tools/container/salsa.container, byte for byte, and runs that image as the compose file runs
  Salsa's service: no command, HARDENED and the profile, which its commands write where the unit
  reads it, 8443 on TCP and UDP on the host's loopback with the public URL to match, the volume,
  nothing looser, and started at boot. Each of its blocks that starts Salsa (a `podman run` that
  serves, or `systemctl --user start`) turns lingering on first (LINGER): without it, systemd
  stops a rootless container when its user's last session ends.
"""

from __future__ import annotations

import importlib.util
import itertools
import pathlib
import re
import shlex
import urllib.parse
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
GUIDE = ROOT / "docs/guides/operator.md"
CLUSTER_GUIDE = ROOT / "docs/guides/operator-cluster.md"
README = ROOT / "README.md"
COMPOSE = ROOT / "tools/container/compose.yaml"
QUADLET = ROOT / "tools/container/salsa.container"
CLUSTER = ROOT / "tools/container/cluster/compose.yaml"
IMAGE = ROOT / "tools/container/image.py"
DOCKERHUB = ROOT / "tools/container/dockerhub.md"
WORKFLOW = ROOT / ".github/workflows/image.yml"
MAIN = ROOT / "crates/salsa/src/main.rs"
SECCOMP = "seccomp=salsa-seccomp.json"
LOOSER = ("--privileged", "--cap-add", "seccomp=unconfined", "apparmor=unconfined")
# What every serving `docker run` gives, and how a compose service says each.
HARDENED = {
    "--read-only": ("read_only", "true"),
    "--cap-drop ALL": ("cap_drop", "ALL"),
    "--security-opt no-new-privileges": ("security_opt", "no-new-privileges:true"),
}


def image_constants() -> tuple[str, list[str], dict[str, str]]:
    """image.py's NAME, its COMMAND and its SETTINGS."""
    spec = importlib.util.spec_from_file_location("image", IMAGE)
    assert spec and spec.loader
    image = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(image)
    return image.NAME, list(image.COMMAND), dict(image.SETTINGS)


def serve_variables() -> set[str]:
    """The variables salsa serve reads: ServeArgs' `env = "…"`."""
    text = MAIN.read_text()
    start = text.index("struct ServeArgs {")
    body = text[start : text.index("\n}\n", start)]
    return set(re.findall(r'env = "(SALSA_\w+)"', body))


NAME, COMMAND, SETTINGS = image_constants()
VARIABLES = serve_variables()
WRITE_PROFILE = f"docker run --rm {NAME} seccomp-profile > salsa-seccomp.json"
# Podman asks which registry a short name means, and without a terminal refuses it.
PODMAN_NAME = f"docker.io/{NAME}"
# Each runtime's run command, and the image's name as it gives it.
RUNTIMES = {"docker run ": NAME, "podman run ": PODMAN_NAME}
# The tag "Updating" gives the older image before the pull, for a one-off run of it in "Going back".
BEFORE = "before"
# What keeps a rootless container, which runs under its user's systemd, up past their logout.
LINGER = 'sudo loginctl enable-linger "$USER"'


def profiles(text: str) -> list[str]:
    """Each block of the guide's that moves the image Compose runs (a pull, or the older image given
    its name back) writes that image's seccomp profile after it, as `docker run`'s update does."""
    errors, moves = [], 0
    for block in sh_blocks(text):
        lines = [line.strip() for line in block.splitlines()]
        for i, line in enumerate(lines):
            if line.startswith("docker compose pull") or line == f"docker tag {NAME}:before {NAME}:latest":
                moves += 1
                if WRITE_PROFILE not in lines[i + 1 :]:
                    errors.append(f"the guide's `{line}` isn't followed by {WRITE_PROFILE}")
    return errors if moves else ["the guide moves Compose to no other image"]


def section(text: str, heading: str) -> str:
    start = text.index(f"\n## {heading}\n")
    end = text.find("\n## ", start + 1)
    return text[start:] if end < 0 else text[start:end]


def sh_blocks(text: str) -> list[str]:
    return re.findall(r"```sh\n(.*?)```", text, re.DOTALL)


def runs(blocks: list[str], where: str) -> tuple[list[str], int]:
    """The docker run commands of BLOCKS, checked: the errors, and how many serve."""
    errors = []
    first = next((b for b in blocks if "docker run" in b), "")
    if WRITE_PROFILE not in first.splitlines()[:1]:
        errors.append(
            f"{where}: the first block with docker run doesn't start with {WRITE_PROFILE}"
        )
    for looser in LOOSER:
        if looser in "".join(blocks):
            errors.append(f"{where}: a command has {looser}")
    served = 0
    tagged = set()
    for block in blocks:
        for line in block.replace("\\\n", " ").splitlines():
            if line.startswith("docker tag "):
                tagged.add(line)
            run = next((r for r in RUNTIMES if line.startswith(r)), None)
            if run is None:
                continue
            name = RUNTIMES[run]
            words = shlex.split(line)
            # A run of one CLI command (`docker run --rm … NAME node file …`) serves nothing:
            # it takes the image's user and the volume or directory it writes, and no port.
            if "--rm" in words and "serve" not in words:
                image = next((w for w in words[2:] if w in (name, f"{name}:{BEFORE}")), None)
                cli = words[words.index(image, 2) :] if image else []
                if image not in (None, name) and f"docker tag {name} {name}:{BEFORE}" not in tagged:
                    errors.append(f"{where}: no command before it makes {name}:{BEFORE}: {line}")
                if len(cli) < 2:
                    errors.append(
                        f"{where}: a one-off {run}that runs no salsa command of {name}: {line}"
                    )
                continue
            served += 1
            published = [words[i + 1] for i, w in enumerate(words[:-1]) if w == "-p"]
            if not any(p.endswith(":8443") for p in published) or not any(
                p.endswith(":8443/udp") for p in published
            ):
                errors.append(f"{where}: publishes no 8443 on TCP and UDP: {line}")
            if "salsa:/var/lib/salsa" not in words:
                errors.append(f"{where}: mounts no volume at /var/lib/salsa: {line}")
            options = list(itertools.pairwise(words))
            if ("--security-opt", SECCOMP) not in options:
                errors.append(f"{where}: gives no --security-opt {SECCOMP}: {line}")
            for option in HARDENED:
                if tuple(option.split()) not in options and option not in words:
                    errors.append(f"{where}: gives no {option}: {line}")
            # The image is the first word that isn't an option or an option's value.
            i = 2
            while words[i].startswith("-"):
                i += 1 if words[i] in ("-d", "--rm", "--read-only") else 2
            if words[i] != name:
                errors.append(
                    f"{where}: runs the image {words[i]!r}, not {name}: {line}"
                )
            if given := words[i + 1 :]:
                errors.append(
                    f"{where}: a command after the image, which replaces its own "
                    f"({shlex.join(COMMAND)}): give its settings with -e: {shlex.join(given)}"
                )
            env = dict(SETTINGS)
            for flag, value in options:
                if flag != "-e":
                    continue
                var, eq, val = value.partition("=")
                if not eq or var not in VARIABLES:
                    errors.append(
                        f"{where}: -e {value} isn't VAR=VALUE of a variable salsa serve reads "
                        f"({', '.join(sorted(VARIABLES))}): {line}"
                    )
                env[var] = val
            errors += url_for_ports(
                env.get("SALSA_PUBLIC_URL", ""),
                [p.removesuffix("/udp").removesuffix("/tcp") for p in published],
                f"{where}: {line}",
            )
    return errors, served


def url_for_ports(url: str, published: list[str], where: str) -> list[str]:
    """The public URL agrees with where the port is published (`-p HOST:8443`, HOST being
    127.0.0.1:PORT or PORT alone): http://localhost:PORT on the host's 127.0.0.1:PORT, https on
    every address."""
    hosts = {p.rsplit(":", 1)[0] for p in published}
    loopback = {
        h.removeprefix("127.0.0.1:") for h in hosts if h.startswith("127.0.0.1:")
    }
    if hosts and len(loopback) == len(hosts):
        if [url] != [f"http://localhost:{port}" for port in loopback]:
            return [
                f"publishes on the host's 127.0.0.1:{','.join(loopback)}, and serves {url!r}: {where}"
            ]
    elif not url.startswith("https://"):
        return [f"publishes on every address, and serves {url!r}, not https: {where}"]
    else:
        # The URL names the port browsers reach: the published one (443 when it has none, the
        # port an ACME server checks the name on).
        port = urllib.parse.urlsplit(url).port or 443
        if hosts and str(port) not in {h.rsplit(":", 1)[-1] for h in hosts}:
            return [f"publishes {','.join(sorted(hosts))}, and serves {url!r} on {port}: {where}"]
    return []


def values(block: str, key: str) -> list[str]:
    """The values of BLOCK's KEY, one service's (or x-node's) at its first indent: `key: value`,
    `key: [a, b]`, or a list of `- a` lines under it (with comments between them)."""
    m = re.search(rf"^(\s+){key}:(.*)\n((?:\1\s+(?:-|#).*\n)*)", block, re.MULTILINE)
    if not m:
        return []
    inline = m.group(2).strip()
    if inline.startswith("["):
        return [v.strip() for v in inline.strip("[]").split(",") if v.strip()]
    if inline:
        return [inline]
    return re.findall(r"^\s+- (\S+)", m.group(3), re.MULTILINE)


def hardened(block: str, where: str) -> list[str]:
    """BLOCK, a compose service of Salsa's, runs it as the guide's `docker run` does: its seccomp
    profile and HARDENED, and nothing looser."""
    errors = []
    for option, (key, value) in [*HARDENED.items(), ("", ("security_opt", SECCOMP))]:
        if value not in values(block, key):
            errors.append(
                f"{where} has no {key}: {value}" + (f" ({option})" if option else "")
            )
    for key in ("privileged", "cap_add"):
        if re.search(rf"^\s+{key}:", block, re.MULTILINE):
            errors.append(f"{where} has {key}:")
    if unconfined := [v for v in values(block, "security_opt") if "unconfined" in v]:
        errors.append(f"{where} has security_opt {', '.join(unconfined)}")
    return errors


def compose_settings(path: pathlib.Path) -> list[str]:
    """PATH gives no command, and its environment only variables salsa serve reads."""
    errors = []
    text = path.read_text()
    where = path.relative_to(ROOT)
    for key in ("command", "entrypoint"):
        if re.search(rf"^\s+{key}:", text, re.MULTILINE):
            errors.append(f"{where} gives a {key}:, which replaces the image's own")
    for block in re.findall(r"^(\s+)environment:\n((?:\1  .*\n)+)", text, re.MULTILINE):
        for var in re.findall(r"^\s+(\w+):", block[1], re.MULTILINE):
            if var.startswith("SALSA_") and var not in VARIABLES:
                errors.append(f"{where} sets {var}, which salsa serve doesn't read")
    return errors


def cluster(text: str) -> list[str]:
    """The cluster's section (TEXT, of CLUSTER_GUIDE): the compose file it names exists, and its
    fourth node is the file's node-3 with its number changed."""
    errors = []
    sub = text
    if f"`{CLUSTER.relative_to(ROOT)}`" not in sub:
        errors.append(f"the cluster's section doesn't name {CLUSTER.relative_to(ROOT)}")
    compose = CLUSTER.read_text()
    node = re.search(r"^x-node: &node\n(?:  .*\n)+", compose, re.MULTILINE)
    errors += hardened(node.group(0) if node else "", "the cluster's x-node")
    up = next(
        (
            b
            for b in re.findall(r"```sh\n(.*?)```", sub, re.DOTALL)
            if "docker compose up" in b
        ),
        "",
    )
    if WRITE_PROFILE not in up.splitlines():
        errors.append(
            f"the cluster's commands don't write the profile ({WRITE_PROFILE})"
        )
    node3 = re.search(r"^  node-3:\n(?:    .*\n)+", compose, re.MULTILINE)
    fourth = re.search(r"```yaml\n(  node-4:\n.*?)```", sub, re.DOTALL)
    if not node3 or not fourth:
        errors.append(
            "no node-3 service in the cluster's compose file, or no node-4 in the guide"
        )
    elif fourth.group(1) != node3.group(0).replace("node-3", "node-4"):
        errors.append(
            f"the guide's fourth node isn't {CLUSTER.relative_to(ROOT)}'s node-3, renamed:\n"
            f"{fourth.group(1)}"
        )
    return errors + upgrade(sub)


def upgrade(sub: str) -> list[str]:
    """The cluster's **Upgrading:** goes node by node: none of its commands
    stops every node (`docker compose down`), and each `docker compose up` makes one node's
    container again (`--no-deps` and its service alone, else Compose makes every node still on the
    old image again, undrained), after a `salsa node drain` of that node and before its `salsa node
    undrain`."""
    part = re.search(r"\n\*\*Upgrading:\*\*(.*?)(?=\n\*\*\w|\Z)", sub, re.DOTALL)
    if not part:
        return ["the cluster's section has no **Upgrading:**"]
    nodes = set(re.findall(r"^  (node-\d+):$", CLUSTER.read_text(), re.MULTILINE))
    lines = [line.strip() for b in sh_blocks(part.group(1)) for line in b.splitlines() if line.strip()]
    errors, ups = [], 0
    for i, line in enumerate(lines):
        if line.startswith("docker compose down"):
            errors.append(f"the cluster's upgrade stops every node together ({line}): drain, make "
                          "again and undrain one node at a time")
        if not line.startswith("docker compose up"):
            continue
        ups += 1
        args = shlex.split(line)[3:]
        services = [a for a in args if not a.startswith("-")]
        if "--no-deps" not in args or len(services) != 1 or services[0] not in nodes:
            errors.append(f"the cluster's upgrade makes more than one node again at once ({line}): "
                          "`docker compose up -d --no-deps NODE`, one node of the compose file")
            continue
        node = re.escape(services[0])
        if not any(re.search(rf"\bsalsa node drain {node}-\w+$", before) for before in lines[:i]):
            errors.append(f"the cluster's upgrade makes {services[0]} again without draining it first")
        if not any(re.search(rf"\bsalsa node undrain {node}-\w+$", after) for after in lines[i + 1 :]):
            errors.append(f"the cluster's upgrade doesn't undrain {services[0]} once it is made again")
    if not ups:
        errors.append("the cluster's upgrade has no `docker compose up` of a node")
    return errors


def quadlet(text: str) -> list[str]:
    """"With Podman": its unit is QUADLET, which runs PODMAN_NAME as the compose file runs
    Salsa's service, and its commands write the profile where the unit reads it."""
    errors = []
    where = QUADLET.relative_to(ROOT)
    sub = text[text.index("\n### With Podman\n") :]
    sub = sub[: sub.index("\n### ", 1)]
    unit = QUADLET.read_text()
    shown = re.search(r"```ini\n(.*?)```", sub, re.DOTALL)
    if not shown or shown.group(1) != unit:
        errors.append(f"the guide's Quadlet unit under 'With Podman' isn't {where}")
    if f"`{where}`" not in sub:
        errors.append(f"'With Podman' doesn't name {where}")
    keys: dict[str, list[str]] = {}
    for line in unit.splitlines():
        key, eq, value = line.partition("=")
        if eq and not line.startswith("#"):
            keys.setdefault(key, []).append(value)
    want = {
        "Image": f"{PODMAN_NAME}:latest",
        "ReadOnly": "true",
        "DropCapability": "ALL",
        "NoNewPrivileges": "true",
        "Volume": "salsa:/var/lib/salsa",
        "WantedBy": "default.target",
    }
    errors += [
        f"{where} has no {key}={value}"
        for key, value in want.items()
        if value not in keys.get(key, [])
    ]
    for key in ("Exec", "Entrypoint", "AddCapability", "PodmanArgs", "SecurityLabelDisable"):
        if key in keys:
            errors.append(f"{where} has {key}=")
    for looser in LOOSER:
        if looser in unit:
            errors.append(f"{where} has {looser}")
    profile = keys.get("SeccompProfile", [""])[0]
    if not profile.endswith("/salsa-seccomp.json"):
        errors.append(f"{where} gives no SeccompProfile= of salsa-seccomp.json")
    write = f"podman run --rm {PODMAN_NAME} seccomp-profile > {profile.replace('%h', '~')}"
    if not any(write in b.splitlines() for b in sh_blocks(sub)):
        errors.append(f"'With Podman' doesn't write the unit's profile: {write}")
    errors += lingers(sub)
    env = dict(SETTINGS)
    for value in keys.get("Environment", []):
        var, _, val = value.partition("=")
        if var not in VARIABLES:
            errors.append(f"{where} sets {var}, which salsa serve doesn't read")
        env[var] = val
    published = keys.get("PublishPort", [])
    for proto in ("tcp", "udp"):
        if not any(p.endswith(f":8443/{proto}") for p in published):
            errors.append(f"{where} publishes no 8443/{proto}")
    errors += url_for_ports(
        env.get("SALSA_PUBLIC_URL", ""),
        [p.removesuffix("/udp").removesuffix("/tcp") for p in published],
        str(where),
    )
    return errors


def lingers(sub: str) -> list[str]:
    """Each block of SUB, "With Podman", that starts Salsa turns lingering on (LINGER) before
    it does."""
    errors = []
    found = 0
    for block in sh_blocks(sub):
        lines = block.replace("\\\n", " ").splitlines()
        for n, line in enumerate(lines):
            words = shlex.split(line)
            one_off = "--rm" in words and "serve" not in words
            starts = (line.startswith("podman run ") and not one_off) or line.startswith(
                "systemctl --user start "
            )
            found += starts
            if starts and LINGER not in lines[:n]:
                errors.append(
                    f"'With Podman' starts Salsa with no {LINGER} before it, so systemd "
                    f"stops it at logout: {line}"
                )
    if not found:
        errors.append("'With Podman' has no block that starts Salsa (podman run, or systemctl --user start)")
    return errors


def dockerhub(quick: list[str]) -> list[str]:
    """Docker Hub's page against the README's quick start's blocks."""
    errors = []
    page = DOCKERHUB.read_text()
    where = DOCKERHUB.relative_to(ROOT)
    if f"readme-filepath: {where}\n" not in WORKFLOW.read_text():
        errors.append(f"{WORKFLOW.relative_to(ROOT)} doesn't send {where}")
    blocks = sh_blocks(page)
    if not blocks or not quick or blocks[0] != quick[0]:
        errors.append(
            f"{where}'s first commands aren't the README's quick start's first, as written"
        )
    errors += [
        f"{where} has commands that aren't the README's quick start's:\n{b}"
        for b in blocks
        if b not in quick
    ]
    errors += [
        f"{where} links {link}, which isn't an absolute https URL"
        for link in re.findall(r"\]\(([^)]*)\)", page)
        if not link.startswith("https://")
    ]
    if len(page) > 25_000:
        errors.append(f"{where} has {len(page)} characters, past Docker Hub's 25,000")
    return errors


def main() -> None:
    errors: list[str] = []
    text = section(GUIDE.read_text(), "Salsa in a container")
    compose = re.search(
        r"### With Docker Compose\n.*?```yaml\n(.*?)```", text, re.DOTALL
    )
    if not compose:
        errors.append(
            "the guide's section has no compose yaml under 'With Docker Compose'"
        )
    elif compose.group(1) != COMPOSE.read_text():
        errors.append(f"the guide's compose yaml isn't {COMPOSE.relative_to(ROOT)}")
    if f"    image: {NAME}:latest\n" not in COMPOSE.read_text():
        errors.append(f"{COMPOSE.relative_to(ROOT)}'s image isn't {NAME}:latest")
    blocks = sh_blocks(text)
    up = next((b for b in blocks if "docker compose up" in b), "")
    if WRITE_PROFILE not in up.splitlines()[:1]:
        errors.append(
            f"the guide's first block with docker compose up doesn't start with {WRITE_PROFILE}"
        )
    for looser in LOOSER:
        if looser in COMPOSE.read_text():
            errors.append(f"{COMPOSE.relative_to(ROOT)} has {looser}")
    errors += compose_settings(COMPOSE) + compose_settings(CLUSTER)
    errors += profiles(text)
    service = re.search(
        r"^  salsa:\n(?:    .*\n|\s*\n)+", COMPOSE.read_text(), re.MULTILINE
    )
    errors += hardened(
        service.group(0) if service else "",
        f"{COMPOSE.relative_to(ROOT)}'s service salsa",
    )
    ports = re.findall(
        r'^      - "([\d.]+:\d+):\d+/tcp"',
        service.group(0) if service else "",
        re.MULTILINE,
    )
    url = re.search(
        r"^      SALSA_PUBLIC_URL: (\S+)$",
        service.group(0) if service else "",
        re.MULTILINE,
    )
    if not url:
        errors.append(f"{COMPOSE.relative_to(ROOT)} sets no SALSA_PUBLIC_URL")
    else:
        errors += url_for_ports(
            url.group(1), [f"{p}:8443" for p in ports], str(COMPOSE.relative_to(ROOT))
        )
    if not VARIABLES or not set(SETTINGS) <= VARIABLES:
        errors.append(
            f"the image sets {sorted(SETTINGS)}, and salsa serve reads {sorted(VARIABLES)}"
        )
    found, served = runs(blocks, "the guide")
    errors += found
    several = section(CLUSTER_GUIDE.read_text(), "Several containers as one instance")
    found, _ = runs(sh_blocks(several), "the guide's cluster")
    errors += found + profiles(several)
    errors += cluster(several)
    errors += quadlet(text)
    if served < 5:
        errors.append(
            f"{served} docker and podman run commands in the guide's section, not the 5 it has"
        )
    # The README's quick start: the guide's "For yourself" commands, as written.
    quick = sh_blocks(section(README.read_text(), "Quick start"))
    found, quick_served = runs(quick, "the README's quick start")
    errors += found
    yourself = next((b for b in blocks if "docker run" in b), None)
    if not any(b == yourself for b in quick):
        errors.append(
            "the README's quick start doesn't have the guide's 'For yourself' commands, as "
            f"written:\n{yourself}"
        )
    errors += dockerhub(quick)
    for e in errors:
        print(f"container.guide: {e}")
    if errors:
        sys.exit(1)
    print(
        f"container.guide: ok ({served} docker and podman run commands in the guide, {quick_served} in the "
        f"README, the compose file, {NAME} {shlex.join(COMMAND)})"
    )


if __name__ == "__main__":
    main()

#!/usr/bin/env python3
"""Salsa's container image (docs/guides/operator.md, "Salsa in a container"): `just image`.

    python3 -I tools/container/image.py --bin SALSA --ca-bundle FILE --out DIR [--clients DIR]
        [--revision REV] [--epoch SECONDS]

Writes DIR/salsa-VERSION-linux-ARCH.tar.gz, which `docker load` takes (and `podman load`): an
image tagged NAME:VERSION and NAME:latest, for the architecture SALSA was built for. VERSION is
what `salsa version` says: the workspace's, or a published build's own (SALSA_VERSION, which
image.yml gives the build: tools/container/publish). NAME is the
published image's (.github/workflows/image.yml pushes this build there), so the guide's commands
run an image built from a checkout as they run one pulled. The file is
what `docker save` writes: an OCI image layout (index.json, blobs/sha256/) with Docker's
manifest.json beside it, gzipped.

The image holds no distribution. Its two layers:
- the base: the Nix store paths SALSA links (its ELF interpreter and RUNPATH: glibc, the C++
  runtime, zlib) with what they need in turn (nix-store -qR); /etc/passwd and /etc/group with
  the user salsa (uid and gid 10001); /etc/ssl/certs/ca-certificates.crt (FILE, nixpkgs'
  cacert); /etc/salsa/salsa.toml, a config with no table; /var/lib/salsa, the state directory
  (salsa's, 0700: a volume Docker makes starts as it is); /tmp. Salsa writes nothing outside the
  volume, so the container runs with a read-only root (`docker run --read-only`): TMPDIR is the
  state directory, for what takes a temporary file (`salsa recording export --format mp4`).
  And /usr/share/doc/salsa: LICENSE, NOTICE and THIRD-PARTY-NOTICES, the repository's (Salsa's
  licence, whose work the binary and the image's libraries are, and the notices and licence
  texts of every work the binary is built from), and licences/, the licence texts of the
  libraries the store paths and the CA certificates are, with a README that says where each
  one's source is (tools/notices/libraries.py, which refuses a store path whose library it has
  no texts for: FILE too is in the Nix store).
- the binary: SALSA without its debug info, as /usr/local/bin/salsa, with a RUNPATH of its Nix
  store directories alone. With --clients, the Salsa client's builds in that DIR (`just
  client-downloads`) too, as /usr/local/share/salsa-client/, which the binary offers for download.

It runs as salsa: `salsa serve --container`, listening on 0.0.0.0:8443 (TCP, and UDP for
WebTransport) with the state directory /var/lib/salsa (a volume) and the config
/etc/salsa/salsa.toml, and the public URL http://localhost:8443 from its environment
(SALSA_PUBLIC_URL), which a container's own (-e, Compose's environment:) replaces with no command
retyped. Its health check is `salsa healthcheck`.
XDG_STATE_HOME is /var/lib, so the CLIs (`docker exec salsa salsa user list`) find the state
directory with no --state-dir.

Every file's time is EPOCH (default: the commit's), so one commit and one binary make the same
file. Needs nix-store, objcopy, patchelf and readelf (the dev shell has them).
"""

from __future__ import annotations

import argparse
import datetime
import gzip
import hashlib
import io
import json
import os
import re
import subprocess
import sys
import tarfile
import tempfile
from typing import NoReturn

# The image's name: the Docker Hub repository it is published to.
NAME = "merameclabs/salsa"
UID = GID = 10001
STATE = "var/lib/salsa"
BIN = "usr/local/bin/salsa"
# Where the binary finds the Salsa client's builds it offers for download.
CLIENTS = "usr/local/share/salsa-client"
PORT = 8443
# Salsa's licence and its notices of the works of others, from the repository's root, in the
# image, and the directory there of the licence texts of the image's libraries.
DOC = "usr/share/doc/salsa"
NOTICES = ["LICENSE", "NOTICE", "THIRD-PARTY-NOTICES"]
LICENCES = "licences"
ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
LIBRARIES = os.path.join(ROOT, "tools/notices/libraries.py")
HOLDS = (
    "This container image holds, beside the salsa binary (/usr/local/bin/salsa), the Nix store "
    "paths below, each whole and as nixpkgs built it, and the CA certificates nixpkgs makes from "
    "Mozilla's root store (/etc/ssl/certs/ca-certificates.crt)."
)
ARCHES = {"AArch64": "arm64", "Advanced Micro Devices X86-64": "amd64"}

COMMAND = [
    "serve",
    "--container",
    "--listen",
    f"0.0.0.0:{PORT}",
    "--state-dir",
    f"/{STATE}",
    "--config",
    "/etc/salsa/salsa.toml",
]

# What salsa serve reads from the environment where no flag gives it, as the image
# sets it: a container's own -e, or Compose's environment:, replaces it. COMMAND gives none of
# these flags, or the variable would be ignored.
SETTINGS = {"SALSA_PUBLIC_URL": f"http://localhost:{PORT}"}

CONFIG = """\
# Salsa's config in its container image (docs/guides/operator.md, "Salsa in a container").
# Every table is optional: with none, people sign in with passkeys, and the first admin is made
# from the first-run link in `docker logs`. To set Salsa up, mount a config of your own over this
# file, readable by uid 10001 (-v ./salsa.toml:/etc/salsa/salsa.toml:ro), or a directory over
# /etc/salsa with the files it names. The operator's guide lists the tables.
"""

PASSWD = f"root:x:0:0:root:/root:/nonexistent\nsalsa:x:{UID}:{GID}:Salsa:/{STATE}:/nonexistent\n"
GROUP = f"root:x:0:\nsalsa:x:{GID}:\n"
NSSWITCH = "passwd: files\ngroup: files\nhosts: files dns\n"


def die(message: str) -> NoReturn:
    print(f"image: {message}", file=sys.stderr)
    sys.exit(2)


def run(*argv: str) -> str:
    return subprocess.run(argv, check=True, capture_output=True, text=True).stdout


def store_path(path: str) -> str:
    """The /nix/store/HASH-NAME that `path` is in."""
    m = re.match(r"^(/nix/store/[^/]+)", path)
    if not m:
        die(f"{path} isn't in the Nix store")
    return m.group(1)


class Layer:
    """One layer's tar, made in memory, with fixed owners, modes and times."""

    def __init__(self, epoch: int) -> None:
        self.epoch = epoch
        self.buf = io.BytesIO()
        # Closed by close(), which returns the bytes.
        self.tar = tarfile.open(fileobj=self.buf, mode="w", format=tarfile.PAX_FORMAT)  # noqa: SIM115
        self.names: set[str] = set()

    def _info(
        self, name: str, kind: bytes, mode: int, uid: int = 0, gid: int = 0
    ) -> tarfile.TarInfo:
        info = tarfile.TarInfo(name)
        info.type = kind
        info.mode = mode
        info.uid, info.gid = uid, gid
        info.uname = info.gname = ""
        info.mtime = self.epoch
        return info

    def dir(self, name: str, mode: int = 0o755, uid: int = 0, gid: int = 0) -> None:
        parent = os.path.dirname(name)
        if parent and parent not in self.names:
            self.dir(parent)
        if name not in self.names:
            self.names.add(name)
            self.tar.addfile(self._info(name, tarfile.DIRTYPE, mode, uid, gid))

    def file(self, name: str, data: bytes, mode: int = 0o644) -> None:
        self.dir(os.path.dirname(name))
        info = self._info(name, tarfile.REGTYPE, mode)
        info.size = len(data)
        self.names.add(name)
        self.tar.addfile(info, io.BytesIO(data))

    def symlink(self, name: str, target: str) -> None:
        info = self._info(name, tarfile.SYMTYPE, 0o777)
        info.linkname = target
        self.names.add(name)
        self.tar.addfile(info)

    def tree(self, root: str) -> None:
        """A store path as it is: its directories, files (with their modes) and symlinks."""

        def add(path: str) -> None:
            name = path.lstrip("/")
            st = os.lstat(path)
            if os.path.islink(path):
                self.symlink(name, os.readlink(path))
            elif os.path.isdir(path):
                self.dir(name, st.st_mode & 0o7777)
                for child in sorted(os.listdir(path)):
                    add(os.path.join(path, child))
            else:
                with open(path, "rb") as f:
                    self.file(name, f.read(), st.st_mode & 0o7777)

        self.dir(os.path.dirname(root.lstrip("/")))
        add(root)

    def close(self) -> bytes:
        self.tar.close()
        return self.buf.getvalue()


def blob(data: bytes) -> tuple[str, int]:
    return "sha256:" + hashlib.sha256(data).hexdigest(), len(data)


def main() -> None:
    p = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    p.add_argument("--bin", required=True, help="the release binary (just release)")
    p.add_argument(
        "--ca-bundle", required=True, help="the CA certificates (nixpkgs' cacert)"
    )
    p.add_argument(
        "--out", required=True, help="the directory the image's file is written to"
    )
    p.add_argument(
        "--clients",
        help="a directory of the Salsa client's builds (just client-downloads)",
    )
    p.add_argument("--revision", default="", help="the commit, for the image's labels")
    p.add_argument("--epoch", type=int, default=0, help="every file's time (seconds)")
    a = p.parse_args()

    version_out = run(a.bin, "version").splitlines()
    m = re.match(r"^salsa (\S+)$", version_out[0] if version_out else "")
    if not m:
        die(f"{a.bin} version printed {version_out!r}")
    version = m.group(1)
    if len(version_out) < 2 or not version_out[1].startswith("web client: built in"):
        die(f"{a.bin} has no web client built in: build it with just release")
    header = run("readelf", "-h", a.bin)
    machine = re.search(r"Machine:\s*(.+)", header)
    arch = ARCHES.get(machine.group(1).strip()) if machine else None
    if not arch:
        die(f"{a.bin} is for an architecture the image doesn't take")

    with tempfile.TemporaryDirectory() as tmp:
        # The binary, without its debug info, and with a RUNPATH of its Nix store directories.
        salsa = os.path.join(tmp, "salsa")
        run("objcopy", "--strip-debug", a.bin, salsa)
        interp = run("patchelf", "--print-interpreter", salsa).strip()
        rpath = [
            d for d in run("patchelf", "--print-rpath", salsa).strip().split(":") if d
        ]
        kept = [d for d in rpath if d.startswith("/nix/store/") and os.path.isdir(d)]
        run("patchelf", "--set-rpath", ":".join(kept), salsa)
        roots = sorted({store_path(interp), *(store_path(d) for d in kept)})
        closure = sorted(set(run("nix-store", "-qR", *roots).split()))
        with open(salsa, "rb") as f:
            binary = f.read()
        # The licence texts of the libraries the closure and the CA certificates are, and where
        # their source is: a store path with no texts stops the image here.
        texts = os.path.join(tmp, LICENCES)
        made = subprocess.run(
            [sys.executable, "-I", LIBRARIES, "--out", texts, "--holds", HOLDS, *closure, a.ca_bundle],
            capture_output=True,
            text=True,
        )
        if made.returncode != 0:
            die(f"the image's libraries have no licence texts to ship:\n{made.stderr.strip()}")
        licences: dict[str, bytes] = {}
        for folder, _, names in sorted(os.walk(texts)):
            for name in sorted(names):
                with open(os.path.join(folder, name), "rb") as f:
                    licences[os.path.relpath(os.path.join(folder, name), texts)] = f.read()

    epoch = a.epoch
    base = Layer(epoch)
    for path in closure:
        base.tree(path)
    base.file("etc/passwd", PASSWD.encode())
    base.file("etc/group", GROUP.encode())
    base.file("etc/nsswitch.conf", NSSWITCH.encode())
    with open(a.ca_bundle, "rb") as f:
        base.file("etc/ssl/certs/ca-certificates.crt", f.read())
    base.file("etc/salsa/salsa.toml", CONFIG.encode())
    for notice in NOTICES:
        with open(os.path.join(ROOT, notice), "rb") as f:
            base.file(f"{DOC}/{notice}", f.read())
    for name, data in licences.items():
        base.file(f"{DOC}/{LICENCES}/{name}", data)
    base.dir("tmp", 0o1777)
    base.dir(STATE, 0o700, UID, GID)
    base_tar = base.close()
    app = Layer(epoch)
    app.file(BIN, binary, 0o755)
    if a.clients:
        builds = [n for n in sorted(os.listdir(a.clients)) if n.startswith("salsa-client-")]
        if not builds:
            die(f"{a.clients} has no build of the client")
        for name in builds:
            with open(os.path.join(a.clients, name), "rb") as f:
                app.file(f"{CLIENTS}/{name}", f.read())
    app_tar = app.close()

    created = datetime.datetime.fromtimestamp(epoch, datetime.UTC).strftime(
        "%Y-%m-%dT%H:%M:%SZ"
    )
    layers = [blob(base_tar), blob(app_tar)]
    labels = {
        "org.opencontainers.image.title": "Salsa",
        "org.opencontainers.image.description": (
            "AI agents that use computers as people do, with a person in charge: "
            "a browser-native gateway to RDP, VNC and SSH"
        ),
        "org.opencontainers.image.version": version,
        "org.opencontainers.image.source": "https://github.com/merameclabs/salsa",
    }
    if a.revision:
        labels["org.opencontainers.image.revision"] = a.revision
    seconds = 1_000_000_000
    config = {
        "created": created,
        "architecture": arch,
        "os": "linux",
        "config": {
            "User": f"{UID}:{GID}",
            "Env": [
                "PATH=/usr/local/bin",
                "XDG_STATE_HOME=/var/lib",
                f"TMPDIR=/{STATE}",
                "SSL_CERT_FILE=/etc/ssl/certs/ca-certificates.crt",
                *(f"{k}={v}" for k, v in SETTINGS.items()),
            ],
            "Entrypoint": [f"/{BIN}"],
            "Cmd": COMMAND,
            "WorkingDir": f"/{STATE}",
            "ExposedPorts": {f"{PORT}/tcp": {}, f"{PORT}/udp": {}},
            "Volumes": {f"/{STATE}": {}},
            "StopSignal": "SIGTERM",
            "Healthcheck": {
                "Test": ["CMD", f"/{BIN}", "healthcheck"],
                "Interval": 30 * seconds,
                "Timeout": 10 * seconds,
                # An update's first start keeps a backup of the store before it serves, minutes for a
                # large one. The first good answer ends it, asked for each second.
                "StartPeriod": 600 * seconds,
                "StartInterval": 1 * seconds,
                "Retries": 3,
            },
            "Labels": labels,
        },
        "rootfs": {"type": "layers", "diff_ids": [d for d, _ in layers]},
        "history": [
            {
                "created": created,
                "created_by": "tools/container/image.py: the Nix store closure, /etc, /usr/share/doc/salsa, /var/lib/salsa",
            },
            {"created": created, "created_by": f"tools/container/image.py: /{BIN}"},
        ],
    }
    config_json = json.dumps(config, indent=None, sort_keys=True).encode()
    config_digest, config_size = blob(config_json)
    manifest = {
        "schemaVersion": 2,
        "mediaType": "application/vnd.oci.image.manifest.v1+json",
        "config": {
            "mediaType": "application/vnd.oci.image.config.v1+json",
            "digest": config_digest,
            "size": config_size,
        },
        "layers": [
            {
                "mediaType": "application/vnd.oci.image.layer.v1.tar",
                "digest": d,
                "size": n,
            }
            for d, n in layers
        ],
        "annotations": {"org.opencontainers.image.created": created},
    }
    manifest_json = json.dumps(manifest, sort_keys=True).encode()
    manifest_digest, manifest_size = blob(manifest_json)
    tags = [version, "latest"]
    index = {
        "schemaVersion": 2,
        "mediaType": "application/vnd.oci.image.index.v1+json",
        "manifests": [
            {
                "mediaType": "application/vnd.oci.image.manifest.v1+json",
                "digest": manifest_digest,
                "size": manifest_size,
                "annotations": {
                    "io.containerd.image.name": f"docker.io/{NAME}:{tag}",
                    "org.opencontainers.image.ref.name": tag,
                },
            }
            for tag in tags
        ],
    }

    def path_of(digest: str) -> str:
        return "blobs/sha256/" + digest.split(":", 1)[1]

    docker_manifest = [
        {
            "Config": path_of(config_digest),
            "RepoTags": [f"{NAME}:{tag}" for tag in tags],
            "Layers": [path_of(d) for d, _ in layers],
        }
    ]

    os.makedirs(a.out, exist_ok=True)
    name = f"salsa-{version}-linux-{arch}.tar.gz"
    final = os.path.join(a.out, name)
    partial = final + ".partial"
    outer = Layer(epoch)
    outer.dir("blobs/sha256")
    for data in (base_tar, app_tar, config_json, manifest_json):
        outer.file(path_of(blob(data)[0]), data)
    outer.file("oci-layout", b'{"imageLayoutVersion":"1.0.0"}')
    outer.file("index.json", json.dumps(index, sort_keys=True).encode())
    outer.file("manifest.json", json.dumps(docker_manifest, sort_keys=True).encode())
    image = outer.close()
    with (
        open(partial, "wb") as raw,
        gzip.GzipFile(
            fileobj=raw, mode="wb", compresslevel=6, mtime=0, filename=""
        ) as gz,
    ):
        gz.write(image)
    os.replace(partial, final)
    mib = os.path.getsize(final) / 2**20
    print(
        f"image: {final} ({mib:.0f} MiB): {NAME}:{version} and {NAME}:latest, linux/{arch}, "
        f"{len(closure)} store paths; docker load -i {final}"
    )


if __name__ == "__main__":
    main()

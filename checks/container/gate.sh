#!/usr/bin/env bash
# Salsa in a container: the image `just image` makes, started as a container starts, and the
# operator's guide's copies of what the image and its compose file say.
# areas: container sandbox identity
# (`sandbox`: the processes and their sandboxes, which the container's defaults narrow; `identity`:
# first run, plain HTTP and [tls], which the container's start refuses or serves.)
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"

# The image from the release binary (tools/container/image), unpacked and started as a runtime
# starts it, in namespaces of the check's own (start.py): its entrypoint and command as its user, on
# a volume. The first-run line, /version, its health check, plain HTTP to the host alone, a stop by
# SIGTERM within docker stop's grace, a clean start on the same volume, and an unwritable volume and
# an https public URL without [tls] refused at the start. And what the image carries of others'
# work: LICENSE, NOTICE and THIRD-PARTY-NOTICES, and in licences/ the texts of every store path's
# library and the CA certificates', each named with its source. About 7 s.
check start --timeout 120 -- bash "$C/start.sh"

# The quick start's tarball from the same binary (tools/quick-start/bundle.sh), as an artifact that
# stands alone: the repository's LICENSE, NOTICE and THIRD-PARTY-NOTICES, and for the two GCC
# libraries of its lib/ their licence texts in full and where their source is (tarball.sh). The
# image's own are container.start's. About 3 s.
check tarball --timeout 180 -- bash "$C/tarball.sh"

# The binaries themselves carry them: `salsa licences` and `salsa-client licences` print the
# repository's LICENSE, NOTICE and THIRD-PARTY-NOTICES, each whole (licences.sh). Under a second.
check licences --timeout 60 -- bash "$C/licences.sh"

# The guide's compose file is tools/container/compose.yaml and its Quadlet unit
# tools/container/salsa.container, and its docker and podman run commands, the compose files and the
# unit run the image as it is, hardened, with its profile. No build.
check guide --timeout 30 -- python3 -I "$C/guide.py"

# Publishing: tools/container/publish, each step image.yml runs, against a registry of the line's
# own (crane registry serve), with two runs' small images of both architectures: pinned tags kept,
# both architectures under one tag, latest moved only when asked; the version; the release binary's
# release, with gh a stand-in. No build; about 3 s.
check publish --timeout 60 -- bash "$C/publish.sh"

# Several containers as one instance: tools/container/cluster/compose.yaml read as Compose reads it
# (the nodes' command against the image's, their hostnames, volumes, configs and secrets, the
# front's HAProxy config against the nodes, the store against the Postgres service, no secret in an
# environment), then its three nodes started at once from its command and inline config with the
# release binary, on a Postgres of the line's own: one instance, three serving, each /readyz ok over
# TLS as the front checks it, and the image's health check. About 4 s.
check cluster --timeout 120 -- "$REPO_ROOT/tools/pg-scratch" run -- python3 -I "$C/cluster.py" "$REPO_ROOT/target/release/salsa"

# The container's seccomp profile, tools/container/seccomp.json: Docker's default (its pinned copy,
# from the moby/profiles version tools/container/seccomp.py names) with one rule added, unshare with
# exactly CLONE_NEWUSER | CLONE_NEWNET, the flags crates/salsa-sandbox gives it, and nothing else
# changed; `salsa seccomp-profile` prints it, and the guide's copy of the rule is that rule. Under a
# second.
check seccomp --timeout 30 -- python3 -I "$C/seccomp.py" "$REPO_ROOT/target/release/salsa"

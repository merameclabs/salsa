# Salsa in a container, on real Docker

The operator's guide's [Salsa in a container](../guides/operator.md#salsa-in-a-container),
followed in December 2026 on machines with Docker Engine (and, at the end, rootless Podman) and
nothing of Salsa's on them, with the image built by `tools/container/image` (what `just image`
runs) from the release binary. Each section is one walk of the guide's commands as written: what
was run, how long it took, and what it found.

- **The machine:** a fresh AWS `t4g.medium`
  running Ubuntu 24.04.5, aarch64, with AppArmor's
  `apparmor_restrict_unprivileged_userns = 1`. Docker Engine 29.10.2 and Docker Compose 5.8.1 from
  Docker's own apt repository (`docker info`: the default AppArmor profile, the builtin seccomp
  profile, cgroupns). Nothing else of Salsa's.
- **The image:** `salsa-0.1.0-linux-arm64.tar.gz`, 44 MiB, copied to the machine. `docker load` named it
  `salsa:0.1.0` and `salsa:latest` (156 MB of content).
- **The targets:** the Docker host itself, reached from the container at its gateway `172.17.0.1`:
  its sshd (user `salsa`, a password) and a VNC desktop (Xvfb, an xterm and x11vnc on 5901,
  installed for the walk).
- **The browser:** on another computer: Chromium with a virtual passkey
  authenticator, through `ssh -N -L PORT:127.0.0.1:PORT` to the Docker host, as the guide says for a
  browser elsewhere. Port 8443 was taken on that computer, so the walk used the
  guide's "To use another port" command with port 57581. The guide's
  first command, on 8443, was run as written, and reached from the Docker host itself
  (`curl http://localhost:8443/version`: 200; `docker ps`: healthy).

## What happened, and when

| Time | Step |
|---|---|
| 0 s | `docker run -d --name salsa --restart unless-stopped -p 127.0.0.1:57581:8443 -p 127.0.0.1:57581:8443/udp -v salsa:/var/lib/salsa salsa serve --container …` on the Docker host |
| 0.43 s | The first-run link in `docker logs salsa` (0.68 s for the guide's first command, on 8443) |
| 13.2 s | The first admin made with a passkey, in the browser through the tunnel |
| 23.3 s | A connection to the Docker host's sshd saved (its password through New secret), its terminal open, and `uname -a; id` run in it |

**0.4 s from `docker run` to the first-run link, and 23 s to the first session's command run**, by
the Docker host's clock. The browser's steps were typed by a script one command at a time,
so the second time is mostly that pace; a person reading and typing takes a few minutes. The
session went over a WebSocket: the tunnel carries no UDP.

Then, on the same container:

- **A VNC desktop:** a `vnc` connection to the Docker host's x11vnc opened in the browser, the xterm
  drawn. Its adapter, `salsa frame` and `salsa
  encode` logged `sandbox applied` with `landlock=full seccomp=on namespaces=none (EPERM: Operation
  not permitted)`.
- **An agent's call:** a connector token of the admin's (`POST /api/v1/me/connector-tokens`, as
  Your agents makes one), then `salsa-dev mcp call --token … --url http://localhost:57581 --open
  this-host shell_run '{"cmd": "hostname; id -un"}'` from the other computer: the Docker host's name,
  `salsa`, exit code 0.
- **`docker stop salsa`:** 236 ms, exit 0; the log ends with the sessions' recordings closed
  `complete=true`. **`docker start salsa`:** a clean start (no `unclean shutdown`, no spool or
  cgroup tidying, no first-run link: there is an admin). The browser, signed out before the stop,
  signed in with the same passkey, and both connections were there.
- **`docker rm salsa`, then the same `docker run` on the same volume:** clean again; signed in with
  the same passkey, and `this-host`'s terminal ran a command.
- **From the network:** a second container with the port published on every address (`-p
  9443:8443`) answered the Docker host's own `curl` (200), and closed a connection from another computer
  with no answer; its log said `a plain HTTP connection from beyond the container's host refused`,
  with that computer's address and the gateway, `172.17.0.1`.
- **Refused at the start:** a root-owned host directory as the volume (`salsa serve: the state
  directory /var/lib/salsa isn't writable: it belongs to uid 0 (gid 0, mode 0755), and salsa serve
  runs as uid 10001 …`, exit 1; under `--restart unless-stopped`, Docker's restarts each said it
  again), and `--public-url https://salsa.home.example:8443` without `[tls]` (exit 2, with the
  reason). The same host directory, `chown 10001:10001`, started.
- **For others, with a name:** the guide's `/etc/salsa` steps with a self-signed certificate for
  `salsa.home.example`, and its `docker run` on every address: `serving the configured
  certificate`, the first-run link at `https://salsa.home.example:8443/app/setup#code=…`,
  `/version` over TLS from the host's private address (200), and `salsa healthcheck` in the
  container answering over TLS.
- **`docker exec salsa salsa user list`** and **`salsa ca show`** read the volume's state with no
  `--state-dir`.

## With Docker Compose

The guide's `compose.yaml`, as written: `docker compose up -d` to the first-run link in 0.67 s,
`/version` answered on the host's `127.0.0.1:8443`, healthy; `docker compose stop` in 319 ms, and
`docker compose start` clean. Then the same file with the guide's change for another port (its
`command:` and the two ports), walked in the browser as above: a first admin with a passkey, a
connection, and its terminal's command run, 15.6 s after `docker compose up`. Compose's network has a gateway of
its own; the Docker host's sshd was reached at `172.17.0.1` all the same.

## The sandbox under Docker's defaults

Each process's line, in the container (no `--privileged`, no capability added, Docker's seccomp and
AppArmor profiles):

| Process | Landlock | seccomp | namespaces | capabilities |
|---|---|---|---|---|
| supervisor | full (ABI 8) | on | off | none (bounding set kept) |
| keys | full | on | none (EPERM) | none (bounding set kept) |
| edge, dialer | full | on | off | none (bounding set kept) |
| adapter, frame, encode | full | on | none (EPERM) | none (bounding set kept) |

`cgroups unavailable` (`/sys/fs/cgroup` is read-only in the container). The process ran as uid and
gid 10001, `NoNewPrivs: 1`, `CapEff: 0`.

Two things the defaults refused, and what was done:

- **`pidfd_getfd`**, which every child of the supervisor used to own the fds it inherits: Docker's
  default profile allows it only with `CAP_SYS_PTRACE`, so the keys process and the edge died at
  their start (`taking the inherited fd: Operation not permitted`). They now send each fd to
  themselves over a socket pair (`SCM_RIGHTS`), which no runtime's default refuses.
- **`unshare`**, so the processes that ask for user and network namespaces go without
  (`namespaces=none`), as on a host that forbids unprivileged user namespaces. Docker's default
  profile with `unshare` allowed (and nothing else changed) gave them `namespaces=user,net` on the
  same machine, under Docker's AppArmor profile and Ubuntu's restriction: the image's own profile
  gives them back (below, "With the image's seccomp profile").

## What the walk didn't cover

- **Docker Desktop on a Mac** (arm64, the same image): not walked. What to
  look at there: whether a connection to a port published on `127.0.0.1` reaches the container from
  its gateway (Salsa serves it then), and the sandbox's lines.
- **x86_64:** below.
- **A browser on the Docker host itself:** the walk's browser was on another computer through the
  guide's `ssh -L`; `curl` on the host reached `http://localhost:8443` directly, which is the same
  path a browser there takes.
- **WebTransport from the host's browser:** the tunnel carries no UDP; the UDP port is published,
  untried.

## x86_64

Both images made from one commit (`937b19e`), each by `just image bundle` on a machine of its
architecture, and the x86_64 one followed through the guide on an x86_64 Docker host.

- **The build:** the arm64 image took 205 s on a 7-core arm64 machine (the web client, `cargo build
  --release` of `salsa` with `SALSA_COMMIT`, the image and the quick start's tarball); the x86_64
  one was built on an AWS `m7i.4xlarge` (Ubuntu 24.04, fresh, Nix installed for it). The results:
  `salsa-0.1.0-linux-arm64.tar.gz` (43 MiB), `salsa-0.1.0-linux-amd64.tar.gz` (44 MiB),
  `salsa-linux-aarch64.tar.gz` (28 MiB), `salsa-linux-x86_64.tar.gz` (29 MiB), `quick-start.sh`
  and `SHA256SUMS`; each binary's `salsa version` said `commit: 937b19e…`.
- **The Docker host:** a fresh AWS `t3.medium`, Ubuntu 24.04.5
  x86_64, an Intel Xeon Platinum 8259CL (AVX2): Docker Engine 29.10.2 and Compose from Docker's apt
  repository, its
  sshd taking passwords, and a VNC desktop (Xvfb, an xterm, x11vnc on 5901) as targets.
- **The guide as written:** `docker load -i salsa-0.1.0-linux-amd64.tar.gz` (`salsa:0.1.0`,
  `salsa:latest`), then its first `docker run` on `127.0.0.1:8443`: **the first-run link in
  0.67 s**, `(healthy)`. `docker exec salsa salsa version` said `commit:
  937b19e355fe28c89b7dcb038b3ec7ec5951c883`, as the arm64 image's binary does, and `/version` the
  same; the image's `org.opencontainers.image.revision` label too, with architecture `amd64`.
- **In the browser:** Chromium on another computer through the guide's `ssh -N -L
  8443:127.0.0.1:8443 DOCKER_HOST`, on the link as printed: the first admin with a passkey, an SSH
  connection to the Docker host at `172.17.0.1` (its key fetched and pinned, the password through
  New secret, Roles `admin`), and its terminal ran `uname -m` (`x86_64`) and `docker exec salsa
  salsa version`. A VNC connection to
  `172.17.0.1:5901` drew the desktop's xterm.
- **The sandbox:** the same lines as on arm64: `landlock=full landlock_abi=8 seccomp=on` in every
  process, `namespaces=none (EPERM: Operation not permitted)` for the keys process, the adapters,
  `salsa frame` and `salsa encode`.
- **`docker stop salsa`:** 292 ms, exit 0; `docker start` clean (no `unclean`), `docker exec salsa
  salsa user list` showed the admin.
- **Compose:** the guide's `compose.yaml` as written, `docker compose up -d`: the first-run link in
  0.54 s, healthy, `/version` with the same commit, `docker compose stop` in 243 ms.
  (The cluster's compose file came later: below.)

## Several containers as one instance

The operator's guide's [Several containers as one
instance](../guides/operator.md#several-containers-as-one-instance), with
`tools/container/cluster/compose.yaml` (three nodes on Postgres behind HAProxy), on a Docker host
with nothing of Salsa's but the image.

- **The machine:** a fresh AWS `t4g.medium`, Ubuntu 24.04.5,
  aarch64, 2 vCPU and 3.8 GB: Docker
  Engine 29.10.2 and Compose 5.8.1, its sshd and a VNC desktop (x11vnc on 5901) as targets.
- **The images:** `salsa-0.1.0-linux-arm64.tar.gz` (`tools/container/image` on a build of the
  release binary), copied over and `docker load`ed; `postgres:17-alpine`
  (PostgreSQL 17.12) and `haproxy:3.2-alpine` (HAProxy 3.2.28) pulled from Docker Hub before the
  timed run.
- **The name:** `salsa.home.example`, with a self-signed certificate for it made by `openssl`. The
  browser was Chromium on another computer, which resolved the name to the machine
  and reached the front's published port, 8443, over the network; it was set to accept a certificate it doesn't trust, which a person's browser doesn't (passkeys
  need one it trusts, as the guide says).

### From nothing to serving

The guide's commands as written, in a new directory holding `compose.yaml`, `salsa.crt` and
`salsa.key`, with no volume on the host: `.env`, the three secrets (`salsa node file --new` in a
`docker run --rm` of the image), then `docker compose up -d`.

| Time | Step |
|---|---|
| 0 s | `docker compose up -d` |
| 3.8 s | `up` returned: Postgres made its database and was healthy, the three nodes started |
| 4.3 s | The first-run link in `docker compose logs` (node-1's) |
| 4.5 s | `salsa node list` (`docker compose exec node-1`): three nodes `serving`, `node-1-297d` at `node-1:8443`, `node-2-6663`, `node-3-a84c` |
| 4.6 s | `/readyz` through the front: `ok` |

**4.6 s from `docker compose up -d` to an instance of three nodes serving through the front.** Of
the three started at once, node-3 said `made a new instance`, node-1 and node-2 `joined the
instance`. The first admin was made with a passkey through the front.

### Through the front

- **The front carried WSS alone, no WebTransport:** HAProxy passes TCP, so the nodes run
  `--webtransport off` (their `listening` line: `"webtransport":null`), so a session's ticket says
  `"webtransport": null` and the page goes to WSS at once: every session went over WSS through the
  front.
- **Sessions land on nodes:** an SSH connection to the Docker host (its key pinned, its password a
  vault secret set through node-2) and a VNC connection to its desktop (added through node-3),
  opened through the front, each in a window of its own: they opened on two nodes, node-1 and
  node-2 (`salsa node list`'s SESSIONS), and the terminal ran `uname -m` and `docker compose ps`. In an earlier run of the same
  file, the terminal opened on node-3 and the desktop on node-2.
- **A resume through another node:** the page's connections cut (`docker compose restart front`),
  the page resumed its desktop through the new connection: node-3 carried its launch to node-2
  (`carrying an operation to the session's node`), and twice node-1 carried its SWP connection
  (`carrying an SWP connection to the session's node node=node-2-…`, node-2: `a viewer resumed`).
  Typed into the desktop's xterm through node-1, drawn by node-2.
- **The front's health checks:** a node drained (`salsa node drain`) went `DOWN` in the front's log
  within 2 s (`Layer7 wrong status, code: 503`); a node added came `UP` with no change to the front.

### A node killed, replaced, added and removed

- **`docker kill salsa-node-2-1`** with the desktop on node-2 and the terminal on node-3: 15 s after
  the kill, node-1 logged `gave up a node that stopped answering … sessions=1`, the audit log closed
  the desktop `node_lost`, and its page said `The node that held this session stopped, which ended
  it` with Reopen. The terminal on
  node-3 went on: a command typed after it ran. `restart: unless-stopped` doesn't restart a
  container killed by hand; **`docker compose up -d`** started it, and it was the same node
  (`node-2-ec9a`, `node started`), `serving`.
- **A node's container and volume removed** (`docker compose rm --stop --force node-3`, `docker
  volume rm salsa_node-3`), then `docker compose up -d`: it joined from the instance's file as a new
  node, `node-3-d6d0`, and `node-3-081d` showed `gone` until `salsa node remove` took it out.
- **A fourth node** (the guide's edit: `node-4` and its volume): `docker compose up -d` started it,
  it joined, the front found it (`Server nodes/node4 … is UP`). Then the guide's removal: drained,
  `drained` in `salsa node list`, its container removed, `salsa node remove`, its volume removed.

### Down, up, backed up and restored

- **`docker compose down`** (0.8 s), then **`up -d`** (2.8 s): no `unclean` in any log; signed out
  before, the admin signed in with the same passkey through the front; both connections were
  there; the Recordings page listed the six recordings, and a desktop recording made on node-2
  played, `Verified: 5 segments, 5 anchored`. The two made on the node whose
  volume was removed said `This recording is on node node-3-081d, which is away. It plays here once
  node-3-081d is back`, though that node was removed. The guide says a node's volume holds
  its recordings.
- **The guide's backup** (`pg_dump` through `docker compose exec -T`, 122 kB; `docker compose cp` of
  node-1's `keys/`; `secrets/` in a tarball), then `docker compose down --volumes` and the guide's
  restore: Postgres alone, `pg_restore` into its new database, `docker compose up -d`. Each node
  joined from the file as a new node (the old three `gone`, then removed), both connections were
  there, and the SSH connection opened with its password from the restored vault.
- **Upgrading** is `docker compose down` then `up -d` on the loaded image, as above; a newer image
  wasn't tried.

### No secret where Docker shows it

`tools/container/no-secrets`, run as root on the Docker host in the compose directory while the
cluster ran, looked for the three secrets (the instance's file, its token and its secret's bytes;
Postgres's password; the TLS key's PEM and DER) as they are and in base64, in the compose files
(`compose.yaml`, `.env`, `docker compose config`), `docker inspect` of the five containers, their
networks and volumes, the cmdline and environment of the containers' 38 processes, and the 4,300
files of the three images (`docker image save`, each layer unpacked): **none found**, in 12 s. A
password put in `.env` on purpose was found there. Postgres's server process has no
`POSTGRES_PASSWORD` in its environment (its image's entrypoint reads the file and doesn't pass it
on).

### What the walk didn't cover

- **A certificate a person's browser trusts,** with a real name: the walk's Chromium accepted the
  self-signed one.
- **An image upgrade** across store versions: there was one image.
- **x86_64:** the compose file names no architecture; the walk was on arm64.

## With the image's seccomp profile

The guide's commands with `--security-opt
seccomp=salsa-seccomp.json`, the profile written by the image itself, on a fresh AWS `t4g.medium`,
Ubuntu 24.04.5, aarch64,
`kernel.apparmor_restrict_unprivileged_userns = 1`: Docker
Engine 29.10.2 (the default AppArmor profile). The image: `tools/container/image` on a
release build, copied over and `docker load`ed.

- **The profile:** `docker run --rm salsa seccomp-profile > salsa-seccomp.json` wrote
  `tools/container/seccomp.json`: Docker's default (moby/profiles' seccomp v0.3.0, what Docker
  29.10.2 vendors) with one rule at its end, `unshare` with arg 0 equal to `0x50000000`
  (`CLONE_NEWUSER | CLONE_NEWNET`).
- **The guide's first command, as written** (`-p 127.0.0.1:8443:8443 …`): the keys process logged
  `namespaces=user,net capabilities=none` (at info; without the profile it is `namespaces=none
  (EPERM: Operation not permitted) capabilities=none (bounding set kept)`, at warn). The supervisor,
  the edge and the dialer, which make no namespaces, `namespaces=off` as before.
- **In the browser,** through `ssh -L` and the guide's "another port" command (with the profile)
  on another port: a first admin with a passkey; two targets added with `docker
  exec salsa salsa target add` (the host's sshd at `172.17.0.1`, its password through `salsa
  secret set`, and its x11vnc on 5901). The VNC desktop drew, and its adapter, `salsa encode`
  and `salsa frame` each logged `landlock=full landlock_abi=8 seccomp=on namespaces=user,net
  capabilities=none`. The SSH terminal ran `hostname; id -un`; its adapter the same line.
- **Without the profile:** the same command with no `--security-opt`, on the same volume: the keys
  process, the VNC session's adapter, `salsa frame` and `salsa encode` said `namespaces=none (EPERM:
  Operation not permitted)`, at warn, and the desktop drew.
- **What else the profile lets through:** nothing, by a probe of `busybox:1.37`'s `unshare` under
  each profile. `unshare -U -n` (`0x50000000`): refused by Docker's default, allowed by Salsa's.
  `-U` alone (`0x10000000`), `-n` alone (`0x40000000`), `-U -n -m` (`0x50020000`) and `-U -n -p`
  (`0x70000000`): `Operation not permitted` under both.
- **Compose:** `tools/container/compose.yaml` (with its `security_opt`) beside the written profile,
  `docker compose up -d`: the first-run link, the keys process `namespaces=user,net`, and
  `docker inspect` showing the profile's JSON in the container's `SecurityOpt`. Compose reads the
  file from the compose file's directory (`docker compose -f c/compose.yaml up` from elsewhere
  found it there), and in a directory without it refused to make the container: `opening seccomp
  profile (salsa-seccomp.json) failed: open …/salsa-seccomp.json: no such file or directory`.
- **The cluster:** the guide's "Several containers as one instance" commands as written, with the
  profile written first and `tools/container/cluster/compose.yaml`'s nodes taking it (Postgres
  17, HAProxy 3.2, a self-signed certificate for `salsa.home.example`): three nodes `serving` in
  `salsa node list`, and each node's keys process `namespaces=user,net`.

x86_64 wasn't walked with the profile: the profile is the same file for both architectures (its
`archMap` and rules are Docker's), and the sandbox's call is the same.

## Read-only, every capability dropped, no new privileges

The guide's commands with `--read-only
--cap-drop ALL --security-opt no-new-privileges` beside the image's seccomp profile, on a fresh AWS
`t4g.medium`, Ubuntu 24.04.5, aarch64,
`kernel.apparmor_restrict_unprivileged_userns = 1` (Docker
Engine 29.10.2, Compose 5.8.1, the host's sshd, an x11vnc desktop, and
xrdp 0.9.24 with an Xfce session). The image: `tools/container/image` on a release
build, copied over and `docker load`ed as `merameclabs/salsa`.

- **The README's quick start block, taken from the file and run as one paste:** the first-run
  link in 1.0 s, `(healthy)`. `docker inspect`: `ReadonlyRootfs true`, `CapDrop [ALL]`,
  `SecurityOpt [no-new-privileges seccomp=…]`; `/proc/PID/status` of `salsa serve`: uid 10001,
  `CapEff 0`, `CapBnd 0`, `NoNewPrivs 1`.
- **In the browser,** through `ssh -N -L` and the guide's "another port" command on another port
  (57331), in Chromium with a virtual passkey: the first admin; three
  targets added with `docker exec salsa salsa target add` and their passwords with `salsa secret
  set` (the host's sshd at `172.17.0.1`, its x11vnc on 5901, its xrdp on 3389 with `--auth tls`
  and its certificate's pin). The terminal ran `docker inspect` of its own container (`ro=true
  capdrop=[ALL]`); the VNC
  desktop drew and took typing; the RDP
  desktop drew Xfce.
- **An agent's call:** a connector token (`POST /api/v1/me/connector-tokens`), then `salsa-dev mcp
  call --open this-host shell_run` from the other computer: the Docker host's name, `salsa`, exit code 0.
- **Recordings:** the four (terminal, VNC, RDP, the agent's) listed; the VNC desktop's verified
  (`11 segments, 11 anchored`), played in Forensic replay to its end at 4×, and as Video (the MP4
  the edge makes in the volume, `recording video made`) to its end. `docker exec salsa salsa
  recording export ID --format mp4 > rdp.mp4` wrote the RDP desktop's video (339 kB).
- **`docker restart salsa`:** 0.45 s, clean (no `unclean`, no spool tidying); signed out first,
  the admin signed in with the same passkey, and the terminal ran a command.
- **Compose:** `tools/container/compose.yaml` as written, with the guide's three commands: the
  link in 2.8 s, healthy, the container read-only with `[ALL]` dropped and `no-new-privileges`,
  the keys process `namespaces=user,net capabilities=none`.
- **The cluster:** the guide's commands as written with `tools/container/cluster/compose.yaml`
  and its `salsa.toml` (a self-signed certificate for `salsa.home.example`): 6.0 s to three
  nodes `serving`, each read-only with `[ALL]` dropped, `/readyz` through the front `ok`.

**The sandbox's lines** were what they were without the options, but for the capabilities: every
process `landlock=full landlock_abi=8 seccomp=on capabilities=none`; the keys process, the three
adapters, `salsa frame` and `salsa encode` `namespaces=user,net`; the supervisor, the edge and the
dialer `namespaces=off`. Without `--cap-drop ALL` those three said `capabilities=none (bounding
set kept)`, since they can't empty the bounding set Docker gives; with it the set is empty from
the start. `cgroups unavailable` as before (`/sys/fs/cgroup` is read-only in any container).

**What the options found:**

- **Salsa's own temporary files.** `salsa recording export --format mp4` takes a scratch file from
  `tempfile` (`$TMPDIR`, else `/tmp`), and `/tmp` is in the read-only root: run with
  `TMPDIR=/tmp` it failed, `salsa recording: Read-only file system (os error 30)`. The image's
  `TMPDIR` is now `/var/lib/salsa`, the volume, so it needs no `--tmpfs`. Nothing else wrote
  outside the volume: no other `Read-only file system` in any log of the walk.
- **Compose's inline configs.** Compose refuses a `content:` config in a read-only service
  (`cannot create config "salsa_salsa.toml" in read-only service node-3: file is the sole
  supported option`): it copies such a config into the container's root. The cluster's
  `salsa.toml` is now a file beside its compose file, as `salsa.crt` was. The front's
  `haproxy.cfg`, in a service that isn't read-only, stays inline.

## Backing up, updating across a schema change, and going back

On a fresh AWS `t4g.medium`, Ubuntu 24.04.5, aarch64 (Docker Engine 29.10.2).
Two images, each made by its own commit's `tools/container/image` from a release
build, copied over and `docker load`ed:

- **The older:** the last commit before the store's schema moved from 54 to
  55 (`724660d2a`), tagged `merameclabs/salsa:latest`, as a person who had pulled it would have it.
  It has no `salsa
  store backup`, no seccomp profile and no `-e` settings, so it ran with its own guide's "another
  port" command (`serve --container … --public-url http://localhost:46673`).
- **The newer:** a later commit (`25c0ec5`), schema 55, `docker load`ed under
  `merameclabs/salsa:0.1.0` and `:latest`, which moved `latest` to it as `docker pull` would.

The browser was Chromium with a virtual passkey, on another computer, through `ssh -N -L
46673:127.0.0.1:46673` to the Docker host.

1. **The older image:** `docker run` on the volume `salsa`; the first admin made from the first-run
   link with a passkey; a connection to the Docker host's sshd added with `docker exec salsa salsa
   target add this-host … --role admin` and its password with `salsa secret set`; opened in the
   browser, its shell ran `printf "OLD-%s\n" IMAGE`.
2. **The backup, while the older one ran:** `docker load` of the newer image, then `docker run --rm
   -v salsa:/var/lib/salsa merameclabs/salsa store backup > before-update.tar`: `backed up
   /var/lib/salsa: the store (schema version 54, audit entries 1–8), keys/, anchors/, spool/ (1
   recordings); 11 files; left out: flight, vault.lock, video`, 906 kB.
3. **The update:** `docker stop salsa && docker rm salsa`, the seccomp profile written by the newer
   image, and the guide's hardened `docker run` with `-e SALSA_PUBLIC_URL=http://localhost:46673`
   on the same volume: `(healthy)` in 3 s, `salsa node list` `0.1.0 (store 55)`, `salsa audit
   verify` `audit entries 1–8: ok; anchored through entry 8 (anchor 5)`. Signed out, the browser
   signed in with the same passkey, and `this-host` opened and ran a command. With that session open, `(umask
   077; docker exec salsa salsa store backup > after-update.tar)` in the read-only container: mode
   0600, audit entries 1–11, 2 recordings.
4. **The older image on the moved volume:** `docker stop salsa`, then the older image's `docker run`
   on `salsa`: `ERROR salsa: /var/lib/salsa/salsa.db has schema version 55; this salsa knows 54`,
   `salsa serve: the edge exited before it was ready (status 1)`, exit 1, nothing served.
5. **Going back:** `docker run --rm -i -v salsa-back:/var/lib/salsa merameclabs/salsa store restore
   < before-update.tar` (the newer image: `the store is at schema version 54, and this salsa's is
   55: salsa audit verify of the salsa that runs it checks its audit log`), then the older image on
   `salsa-back`: `(healthy)`; in it, `salsa audit verify` `audit entries 1–8: ok; anchored through
   entry 8 (anchor 5)` and `salsa anchor verify` `anchors 1–5: ok: 1 recordings, audit entries
   1–8`. The browser signed in with the same passkey (its sign count 3, past the restored store's
   1), and `this-host` opened and ran a command.
6. **A restore at the same schema:** `after-update.tar` onto a new volume under the newer image:
   `audit entries 1–11: ok; anchored through entry 11 (anchor 8)`. Onto `salsa-back`, which held a
   server: refused, `isn't empty (it holds salsa.db-wal)`. A file that isn't a backup (the host's
   `/etc/hostname`) was refused too; it said `failed to read entire block`, and now says `this
   isn't a backup that salsa store backup wrote: …`.

**What the walk found:** a backup written with the shell's own `>` is as the umask makes it
(`-rw-rw-r--`), so the guide's commands run it under `umask 077`; and the summary said
`1 recordings`, now `1 recording`.

### What the walk didn't cover

- **Compose's update** (`docker compose pull`, `docker compose run --rm -T salsa store backup`,
  `docker compose up -d`): the same image and volume, untried.
- **A backup moved to another Docker host:** the restore was onto another volume of the same host;
  the file is all that moves.

## Under rootless Podman

The guide's commands with what [With
Podman](../guides/operator.md#with-podman) changes, and its Quadlet unit across a reboot, as the
user `salsa` (no root, no daemon, no Docker), on two fresh AWS `t4g.medium`s
(Podman from Fedora's repositories, the host's sshd and an x11vnc
desktop as targets). The image: `tools/container/image` on a release build, copied over, `podman load`ed and tagged `docker.io/merameclabs/salsa`, as
a `podman pull` names it.

| Host | Fedora | Kernel | Podman | pasta (passt) | crun | Landlock ABI |
|---|---|---|---|---|---|---|
| the first | 44 | 6.19.10 | 5.8.1 | 2026-01-20 | 1.27 | 7 |
| the second | 45 | 7.2.11 | 6.1.3 | 2026-07-28 | 1.29.1 | 10 |

Both run SELinux enforcing, with no firewall, and pasta as Podman's network, which Podman starts
with `--no-map-gw --map-guest-addr 169.254.1.2`.

### What broke: the host's own connection, refused

At first, on Fedora 44: the guide's commands with `podman` started the container,
`(healthy)`, and printed the first-run link, but `curl http://localhost:8443/version` on the host
got an empty reply, and the log said `a plain HTTP connection from beyond the container's host
refused … peer=10.0.0.180:54824 gateway=10.0.0.1, fe80::1`: the host's own connection, refused as
if from the network. So the first-run page doesn't load on the Podman host.

Pasta gives the container the host's address and default route, and a probe (a container that
answers each connection with its peer's address) said where each connection comes from, the same
under Podman 5 and 6:

| Connection | Published on | The container sees |
|---|---|---|
| The host's `127.0.0.1` | `127.0.0.1:PORT` or every address | the container's own address (the host's, `10.0.0.180`) |
| The host's `::1` | every address | a link-local address |
| The host's own private address | every address | `169.254.1.2`, pasta's address for the host |
| Another computer | every address | that computer's own address |

**The change:** `salsa serve --container` serves plain HTTP to a connection from the address it
reached, beside loopback and the gateways (crates/salsa-edge/src/container.rs). Such a connection
was made in the container's own network namespace: the kernel drops a packet from beyond it that
claims one of its addresses, and answers such a handshake to itself. A connection from the network
keeps its own address, and is still refused.

### The walk, on Podman 5.8.1 (Fedora 44)

- **The guide's "With Podman" commands, as written:** the profile written by `podman run --rm
  docker.io/merameclabs/salsa seccomp-profile`, the `podman run` started, the first-run link
  printed, `(healthy)`. `curl http://localhost:8443/version` on the host answered. (A short name
  that isn't in local storage, `podman pull merameclabs/…`, said `short-name resolution enforced
  but cannot prompt without a TTY`, which the guide's full name avoids.)
- **In the browser,** Chromium on another computer with a virtual passkey, through the guide's
  `ssh -N -L 8443:127.0.0.1:8443` to the Podman host, on the link as printed: the first admin with a
  passkey. An SSH connection to
  the other machine, Fedora 45's sshd at its private address (added with `podman exec salsa
  salsa target add`, its password with `salsa secret set`), opened its terminal from the Targets
  page, and `uname -a; id; podman --version` ran.
- **From the network:** a second container with the port on every address (`-p 9443:8443`): a
  connection from another computer was closed with no answer, and its log said `a plain HTTP connection
  from beyond the container's host refused … peer=203.0.113.7`, that computer's address; the
  host's `curl http://127.0.0.1:9443` was served. The host's connection to its own private address
  (`169.254.1.2` in the container) was refused too, where Docker serves it from the gateway; the
  guide publishes on every address only for HTTPS, where none of this applies.
- **The host as a connection:** `host.containers.internal` is `169.254.1.2`, which Salsa's dialer
  refuses (link-local). With `--network pasta:--map-gw`, a VNC connection to the container's
  gateway, `10.0.0.1:5901`, drew the Podman host's own x11vnc desktop.

**The sandbox's lines** were Docker's with the image's profile, every process `landlock=full
landlock_abi=7 seccomp=on capabilities=none`; the keys process, the VNC session's adapter, `salsa
frame` and `salsa encode` `namespaces=user,net`, and the SSH session's adapter too; the supervisor,
the edge and the dialer `namespaces=off`. `cgroups unavailable` (`/sys/fs/cgroup` read-only), as
under Docker. `salsa serve`: `CapEff 0`, `CapBnd 0`, `NoNewPrivs 1`; uid 10001 in the container is
uid 599824 on the host (the user's subuid range, which starts at 589824), and the volume's
directory, `~/.local/share/containers/storage/volumes/salsa/_data`, belongs to it, mode 0700.
Without `--security-opt seccomp=…`, under Podman's own default profile, the keys process said
`namespaces=user,net` all the same, on both versions: Podman's default allows `unshare`, as
Docker's doesn't. The guide gives the image's profile all the same, the narrower of the two.

### Served again after a reboot, with no one logged in

The guide's Quadlet steps, as written, on the same volume: `podman rm -f salsa`,
`tools/container/salsa.container` copied into `~/.config/containers/systemd/` with the profile
beside it, `sudo loginctl enable-linger "$USER"` (it was off), `systemctl --user daemon-reload`,
`systemctl --user start salsa`: `active`, `(healthy)`, `/version` answered, the keys process
`namespaces=user,net`. Quadlet's generated command had `--read-only --cap-drop all
--security-opt=no-new-privileges --security-opt seccomp=%h/…/salsa-seccomp.json` and the two
`--publish 127.0.0.1:8443:8443`.

Then `systemctl reboot`, and no SSH login after it. Checked as root, without a login:
`0 users`, the user's one session lingering's `manager`; the user's systemd started at 11.6 s
from the kernel's start and `salsa.service` at 12.1 s; `/version` answered on the host's
`localhost:8443`; `podman ps` said `(healthy)`, and the log had no `unclean`. Then, through a new
tunnel, the admin signed out and in again with the same passkey (its sign count 2), and the
terminal to Fedora 45 ran `uptime; who`.

Then the guide's other lines for the unit: `journalctl --user -u salsa` held Salsa's log;
`systemctl --user stop salsa` took 284 ms, and `start` then `restart` came back clean (no
`unclean`). With `Network=pasta:--map-gw` added to the unit (Quadlet's command then had `--network
pasta:--map-gw`), an SSH connection to the container's gateway, `10.0.0.1`, the host's default
route, opened the Podman host's own terminal, where `systemctl --user is-active salsa` said `active`.

### Past a logout: lingering, for the plain `podman run` too

On a fresh Fedora 44 machine: the guide's first "For yourself"
commands, run over SSH with lingering off (Fedora's default), lasted only as long as the session.
10 s after the last session closed, systemd stopped `user@1001.service` and the container with it
(`Stopping libpod-<id>.scope`, `container died`, then `container restart` failing with `sd-bus
call: Permission denied`), and `--restart unless-stopped` didn't bring it back. Under Docker the
daemon keeps a container past a logout. With lingering on, the same container was still healthy
and answering 25 s after the last session closed. The guide's "For yourself" commands under
Podman now turn lingering on first, as its Quadlet steps did, and `container.guide` fails a block
of "With Podman" that starts Salsa without it.

### On Podman 6.1.3 (Fedora 45)

The same commands, scripted: the first-run link 4.0 s after the first command (the profile's
`podman run` included); the host's `curl http://localhost:8443/version` answered; from another computer
to a port on every address refused, with its address in the log; every process `landlock=full
landlock_abi=10 seccomp=on`, the keys process `namespaces=user,net`. The Quadlet steps as written,
then a reboot: with `0 users`, `salsa.service` started at 8.5 s from the kernel's start, healthy,
`/version` answered, and the first-run link was in its log again (that volume had no admin).

### What the walk didn't cover

- **slirp4netns,** Podman's other rootless network (`--network slirp4netns`): pasta is Podman 5's
  and 6's default, and the walk used it alone.
- **x86_64:** the walk was on arm64; Podman's networking is the same code on both.
- **RHEL, CentOS Stream and Podman Desktop:** Fedora alone. RHEL 10 ships Podman 5, as Fedora 44 does.
- **Rootful Podman** (`sudo podman`): its default network is a bridge, as Docker's is.

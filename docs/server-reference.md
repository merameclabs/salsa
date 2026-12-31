# Server reference: embedding, video and sandboxes

For the person who runs a Salsa server. [Running Salsa](guides/operator.md) covers the install,
certificates, the service, backups and day-to-day operations. This page is the reference for five
config topics that guide points to:

| Topic | Config | Section |
|---|---|---|
| Letting another site show Salsa's sessions, and calling its backend | `[embed]`, `[[webhook]]` | [Embedding Salsa in another site](#embedding-salsa-in-another-site) |
| How many desktops and video encodes one server carries | `[budget]`, `[resync]` | [The frame budget](#the-frame-budget) |
| Encoding desktops' video on an NVIDIA GPU | `[gpu]` | [GPU encoding](#gpu-encoding) |
| What the sandbox needs from the host, per-session uids and limits | `[compartments]`, `[cgroups]` | [Sandboxes, uids and cgroups](#sandboxes-uids-and-cgroups) |
| Machines reached over a WebSocket, and agents' own sandboxes | `[sandboxes]` | [WebSocket targets and sandboxes](#websocket-targets-and-sandboxes) |

Every table here is optional and works in both modes (with sign-in, and `--dev`). `salsa serve`
reads the config at its start and refuses an unknown key or a value out of range, naming it.

## Embedding Salsa in another site

Another web application can show Salsa's terminals, desktops and recordings in its own pages.
[Embedding Salsa](guides/embedding.md) is the guide for the people who build that site: the
packages, the tickets, the events stream and the example hosts. This section is the server's
side. Salsa admits such a page only from the origins you list, and only through tickets that a
listed service principal's backend asks for:

```toml
[embed]
origins = ["https://portal.example.com", "http://localhost:8453"]
principals = ["portal"]
```

| Key | Value |
|---|---|
| `origins` | 1–32 exact origins, as browsers send them: `scheme://host[:port]`. `https`, or `http` for `localhost`, `127.0.0.1` and `[::1]` alone. The host is lowercase, a port appears only when it isn't the scheme's default, and there is no path (not even `/`), query, fragment, userinfo or `*`. None may be Salsa's own public origin. |
| `principals` | 1–32 service principals (`salsa principal add`'s names) whose backends may mint embed tickets. A name is checked for its form only, so a principal added later works. In `--dev` the only one is `dev`. |

Both keys are required. Without the table nothing embeds Salsa, and every `/api/v1/embed/…`
request answers `not_found`.

What the table changes:

- **Connections.** A session connection from a listed origin is admitted, and takes only an
  embed ticket. An embed ticket is refused from every other origin, Salsa's own included (the log
  says `ticket refused` with `reason=embed_origin`). A person's signed-in session is never
  accepted from a listed origin, so the two paths don't mix.
- **Framing.** `/embed/frame`, the page a site puts in an iframe, may be framed by the listed
  origins alone. Every other page of Salsa stays unframeable (`frame-ancestors 'none'`).
- **CORS.** Only the routes that read a recording with a playback grant, or move a terminal's
  files with a file grant, answer the listed origins with CORS headers. Nothing else does.

An embedded session is recorded and audited like every session, as the principal's, with the
embedder's user in its `session.opened` entry and its recording. A desktop counts against
[the frame budget](#the-frame-budget). `salsa agent kill` on the principal stops its runs, ends
its open embedded sessions and refuses its new tickets.

### A program of a principal's, called back

`[[webhook]]` names an address that Salsa tells when a run of a service principal's needs a
person, and when one ended. It works with or without `[embed]`, and may be given up to 16 times:

```toml
[[webhook]]
principal = "portal"
url = "https://portal.example.com/salsa"
secret_file = "portal-webhook"
ca_file = "portal-ca.pem"
server = true
```

| Key | Value |
|---|---|
| `principal` | The service principal's name (`salsa principal list`), or `dev` in `--dev`. |
| `url` | `https`, or `http` for `localhost`, `127.0.0.1` and `[::1]` alone, with no credentials. Only the config sets it: no person and no agent can, in the app or the API. An address inside your own network is one Salsa will call. |
| `secret_file` | A file of mode 0600, relative to the config, whose first line is `whsec_` and the base64 of 24 to 64 random bytes: `echo "whsec_$(openssl rand -base64 32)"` prints one. The receiver holds the same, and checks each message's signature with it (Standard Webhooks). |
| `ca_file` | Optional: the CA of a receiver that the web PKI doesn't vouch for. |
| `server` | Optional, `false` by default. `true` also sends `server.disk` when a node's disk is nearly full. Leave it out for a receiver that isn't yours. |

A message carries ids, a state and a link. It never carries the task, the agent's words, a
command or a picture. Messages go in order, and each is sent again until the receiver answers
2xx, for up to a day. The queue is the principal's newest 256 events, kept in the store, so a
restart loses none; a receiver that was away for longer is told that it missed some. The log
says `webhook failing` once, with the reason, and `webhook resumed`. With several nodes, give
each the same table: one node sends at a time. Remove the table when you remove its principal.

[Directing agents](guides/agents.md) lists what each message says.

## The frame budget

Desktops cost the server most. Each desktop session runs a `salsa frame` process that decodes
its picture, and video (V) encodes it again. The frame budget keeps a server within what it can
do, and slows watchers down before anyone at a keyboard.

```toml
[budget]
desktops = 28        # desktop sessions with a salsa frame at once: 1-10000.
                     # Default: one per 256 MiB of the host's memory, at least 4
encode_units = 36    # video encoding at once, in units of 640 x 360 at 30 frames a second:
                     # 1-1000000. Default: 9 per CPU
lean_launch = true   # false: refuse a person's RDP desktop when every place is taken,
                     # instead of opening it lean. Default: true
```

- **`desktops`.** A VNC session, an RDP session of class `full`, or an agent's desktop holds a
  place from its open until its processes have ended. An open beyond the limit starts nothing: a
  person's page shows the error `at_capacity`, and an agent's `session_open` answers
  `rate_limited` (REST 429 with `Retry-After`, `limit` `desktops`).
- **`lean_launch`.** With every place taken, a person's RDP desktop that the browser can draw
  itself opens `lean` instead: its adapter alone, with no `salsa frame`, holding no place
  ([lean sessions](#session-limits-cgroups)). A VNC desktop, and an RDP one that needs video, are
  still refused.
- **`encode_units`.** One unit is 640 × 360 at 30 frames a second, so a 1920 × 1080 picture costs
  9 units at 30 frames a second and 5 at 15, and 3840 × 2160 costs 36. The encoder of the person
  who opened a desktop always runs at full rate, whatever it costs. Watchers share what is left:
  when the total is over the limit, watchers' video steps down to 15 frames a second, then to
  stills (their session's details say `Picture: V (over capacity)`), and steps back up when there
  is room. The server logs `watch rung level` at each change. A desktop that the
  [GPU](#gpu-encoding) encodes costs no units.

In `--dev`, `GET /api/dev/budget` shows what is in use against both limits.

**After a restart,** every open desktop needs a fresh picture at once. The server hands them out
at a pace, and a page that waits for its turn keeps its last picture:

```toml
[resync]
events_per_s = 50          # fresh pictures a second: 1-100000. Default 50
bytes_per_s = 50000000     # their key frames' bytes a second: 100000-100000000000. Default 50000000
```

## GPU encoding

Without `[gpu]`, Salsa encodes desktops' video in software (AV1), a `salsa encode` process per
desktop, and that is the default for a reason: a server without a GPU serves people's desktops
well. On a server with an NVIDIA GPU, the **GPU encode broker** encodes people's desktops with
NVENC instead, at a fraction of the CPU per stream. Turn it on when many people use video at
once. `salsa gpu bench` measures how many streams your card carries.

```toml
[gpu]
backend = "nvenc"                 # required
device = 0                        # the CUDA device: 0-15. Default 0
driver_dir = "/opt/salsa-nvidia"  # optional: a directory holding the driver's libraries
                                  # (libcuda.so.1 at least) and no libc.so.6.
                                  # Unset: the loader's own paths
preset = "p1"                     # NVENC's preset, "p1" (fastest) to "p7". Default "p1"
sessions = 20                     # people's desktops it encodes at once: 1-1024. Default 20
```

What to know before you turn it on:

- **It encodes H.264, for people's desktops.** The broker takes a desktop that a person opened
  in a browser that decodes H.264, up to `sessions` at once. Every other desktop keeps its own
  software encoder: an agent's desktop, a browser without H.264, and a desktop beyond `sessions`
  (the log says `gpu broker full`).
- **Salsa starts without the GPU.** If the driver or the device is missing, the log says `gpu
  broker unavailable: REASON; desktops encode in software` and the server serves as if `[gpu]`
  were absent. If the broker dies (`gpu broker exited`), `salsa serve` starts it again by itself:
  the desktops it encoded go on, each on a software encoder of its own or on the broker again
  ([When a process dies](guides/operator-upkeep.md#when-a-process-dies)).
- **When it works,** the log says `gpu broker ready backend=nvenc device=0 name="…" …` at start.
- **The driver is yours to install,** under NVIDIA's license. Salsa ships no part of it and
  loads it at run time.

### Installing the driver

- **Ubuntu:** install the newest `-server` driver branch that `ubuntu-drivers list --gpgpu`
  offers, with its NVENC library (`libnvidia-encode-NNN-server`), and reboot. Create
  `/dev/nvidia-uvm` at every boot (`nvidia-modprobe -u -c=0`, from a systemd unit): the broker's
  sandbox doesn't let the driver run `nvidia-modprobe` itself.
- **`driver_dir`:** `salsa serve` refuses a directory that holds `libc.so.6`, such as Ubuntu's
  `/usr/lib/x86_64-linux-gnu`, because a Salsa built with its own C library must not load
  another. Make a directory of symlinks to the driver's libraries alone (`libcuda.so.1`,
  `libnvidia-encode.so.1`, `libnvcuvid.so.1`, `libnvidia-ptxjitcompiler.so.1`, and
  `libnvidia-ml.so.1` for the telemetry) and name it.
- **NixOS:** with `hardware.nvidia` and `hardware.graphics` enabled, set
  `driver_dir = "/run/opengl-driver/lib"`.
- **Consumer cards:** NVIDIA's driver limits how many NVENC sessions a consumer card runs at
  once, and a desktop with a watcher uses two. Set `sessions` to half that limit.

### Checking a GPU and choosing `sessions`

`salsa gpu check` says whether a GPU works with the broker. It needs no running server:

```sh
salsa gpu check --driver-dir /opt/salsa-nvidia
```

It prints a line per check, `ok` or `FAIL`, and exits 0 when all pass, 1 when one fails, and 2
when the GPU or its driver is unavailable, saying why. `--device N` picks another GPU, `--preset
pN` another preset, and `--json` prints JSON.

`salsa gpu bench` measures how many streams the GPU carries:

```sh
salsa gpu bench --driver-dir /opt/salsa-nvidia --streams 40 --content office --fps 15
```

It encodes `--streams` streams at once (`--size`, 1920x1080 by default) for `--seconds` (20) and
prints JSON with `kept_up`: true when every stream kept its rate. Raise `--streams` until
`kept_up` is false, then set `[gpu] sessions` to half the largest count that kept up (a desktop
with a watcher encodes two streams), or fewer if the GPU serves other work.

## Sandboxes, uids and cgroups

`salsa serve` is a tree of processes, each in a sandbox cut to what it does, so that a bug in one
yields that process's reach and no more:

| Process | Files | Network | Starts programs |
|---|---|---|---|
| **Supervisor** (`salsa serve` itself) | its profile applies to every process below: only `salsa` may be executed | no TCP port bound after start | only `salsa` |
| **Keys** (the SSH user CA, the vault, the recording and anchor keys) | reads its own key files | none | no |
| **Edge** (HTTPS, the app, the API, MCP) | the store, recordings and anchors; not the keys or the TLS key files | accepts on the listener it was given; connects out (sign-in provider, webhooks) | no |
| **Dialer** (the only process that connects to targets) | reads the store | connects out; never listens | no |
| **Adapter** (one per session), and a desktop's `salsa frame` and `salsa encode` | none | none of its own: the dialer hands it the target's connection | no |

No process may use ptrace, mount, load kernel modules or gain privileges.

### What the sandbox needs from the host

| The host has | Salsa uses it for | When it is missing |
|---|---|---|
| Landlock | each process's file and network rules | Without Landlock `salsa serve` doesn't start (`the sandbox: …`). An older Landlock than the profile asks for (ABI 6) enforces part of it: `landlock=partial`, logged as a warning. |
| seccomp | each process's system call filter | `salsa serve` doesn't start. |
| Unprivileged user namespaces | a private user and network namespace for the keys process, each adapter and the display processes | They run without one: `namespaces=none (ERRNO)`, logged as a warning. Landlock and seccomp still hold. |
| cgroup v2, delegated to the service | [per-session limits](#session-limits-cgroups) | `cgroups unavailable`: sessions share the server's cgroup. |
| Root at start, with `[compartments]` | [a uid for each session](#a-uid-for-each-session-compartments) | `compartments off`: every process runs as the user who started `salsa serve`. |

Ubuntu 24.04 restricts user namespaces with AppArmor, and a container under Docker's default
seccomp profile refuses them. [Running Salsa](guides/operator.md#the-release-binary) has the
AppArmor profile, and its container section the seccomp profile, that give them back.

**How to tell.** Each process logs one line as its sandbox is applied:

```
sandbox applied process=edge profile=4f0c2e9a1b7d3a55 landlock=full landlock_abi=8 seccomp=on namespaces=off capabilities=none dumpable=true oom_score_adj=0 core_limit=0
```

Look for `landlock=full` and `seccomp=on` on every line, and `namespaces=user,net` on the lines
of `keys`, `adapter`, `frame` and `encode` (`namespaces=off` is right for the supervisor, the
edge and the dialer, which make none). `profile` is a digest of the rules applied.

**DNS changes.** The edge and the dialer may read only the resolver's files they were granted at
start (`/etc/resolv.conf`, `/etc/hosts` and the like). When a tool replaces one with a new file,
as NetworkManager does on RHEL-family systems, `salsa serve` notices within 2 s and restarts
itself in place, at most once every 10 s: sessions end as for any restart, and the log says `the
resolver's files were replaced`. systemd-resolved, and tools that rewrite the file in place,
cause no restart.

### A uid for each session: `[compartments]`

Without root, the default, every process of the tree runs as the user who started `salsa serve`.
The sandboxes hold, but an adapter that escaped its own could signal or read its siblings as
that user. Started as root with `[compartments]`, each adapter gets a uid of its own:

```toml
[compartments]
user = "salsa"                  # the account the keys process, the edge and the dialer run as
adapter_uids = "200000-209999"  # each adapter runs as a free uid of the range, with the gid of
                                # the same number
```

- The supervisor binds the listener and sets cgroups up as root, then keeps only `CAP_SETUID`,
  `CAP_SETGID` and `CAP_KILL`. No child runs as root. The log says `compartments enabled`.
- Both keys are required. `user` is an account that isn't uid 0; the range is `FIRST-LAST` within
  1000–4294967294 and holds neither `user`'s uid nor its gid. The state directory belongs to
  `user`, and the config and `[tls]`'s files must be readable by it.
- `salsa serve` refuses to start as root without the table, and refuses the table when it isn't
  root.
- With every uid of the range in use, a new session fails: `no free uid in [compartments]
  adapter_uids`.

```sh
useradd --system --home-dir /var/lib/salsa --shell /usr/sbin/nologin salsa
install -d -o salsa -m 0700 /var/lib/salsa
install -d -m 0755 /etc/salsa
install -o root -g salsa -m 0640 salsa.toml /etc/salsa/salsa.toml   # with [compartments]
```

The systemd unit is [the operator guide's](guides/operator.md#the-release-binary) without its
`User=salsa` line, so that `salsa serve` starts as root.

### Session limits: `[cgroups]`

When `salsa serve` runs alone in a delegated cgroup v2 (`Delegate=cpu memory pids`, as in that
unit), each session's processes get cgroups of their own with their class's limits, and
the log says `cgroups enabled`. The defaults:

| Table | Applies to | `memory_max_mib` | `pids_max` | `cpu_percent` |
|---|---|---|---|---|
| `[cgroups.terminal]` | a person's terminal session | 128 | 32 | 100 |
| `[cgroups.agent]` | an agent's session | 256 | 32 | 100 |
| `[cgroups.full]` | a desktop session's adapter | 128 | 32 | 100 |
| `[cgroups.lean]` | a lean RDP session's adapter | 128 | 32 | 100 |
| `[cgroups.frame]` | a desktop's `salsa frame` | 384 | 16 | 100 |
| `[cgroups.encode]` | a desktop's `salsa encode` | 1024 | 16 | 200 |
| `[cgroups.broker]` | the GPU encode broker | 2048 | 256 | 400 |

Every key is optional. `memory_max_mib` is 16–65536, `pids_max` 8–4096, and `cpu_percent` 5–6400
(100 is one CPU). Swap is off for each session's cgroup.

A process that outgrows its memory limit is killed alone. The log says `adapter killed by the
OOM killer` (or `display process killed by the OOM killer`) with the session and its class, and
that session ends; the others go on. Raise the class's `memory_max_mib` if your sessions need
more.

**Lean RDP sessions.** An RDP target of class `lean` (`salsa target add … --class lean`, or
Session class in the admin's form; `full` is the default) runs a person's session with its
adapter alone when the browser can draw the host's graphics itself: the server does no pixel
work for it, and it holds no place in [the frame budget](#the-frame-budget). In exchange, its
recording has no display checkpoints, and someone else can watch it only where a `salsa rdp
probe --epoch` of the target found that the host can be asked to repaint
([RDP desktops](desktops.md#rdp-desktops)); elsewhere a join is refused with `lean_session`.
Agents' desktops always run `full`.

## WebSocket targets and sandboxes

Some machines are reachable only through an HTTPS front that carries VNC or SSH inside a
WebSocket: a sandbox service such as E2B, or a Proxmox VE console
([Proxmox consoles](homelab.md#proxmox-consoles)). Salsa speaks both protocols inside a
WebSocket, so such a machine is a target like any other: opened in the app, watched, taken over
and recorded as usual.

### Adding a WebSocket target

`--url` takes the place of `--host` and `--port`, for `ssh` and `vnc` targets:

```sh
salsa target add e2b-desk --kind vnc --url wss://6080-SANDBOXID.e2b.app/websockify \
  --header e2b-traffic-access-token=e2b-token
printf '%s' "$TOKEN" | salsa secret set e2b-token --target e2b-desk
salsa target add e2b-shell --kind ssh --url wss://8081-SANDBOXID.e2b.app/ \
  --user user --host-key SHA256:… --header e2b-traffic-access-token=e2b-token
```

| Flag | Value |
|---|---|
| `--url` | `wss://HOST[:PORT]/PATH[?QUERY]`, port 443 by default. `ws://` is refused. The address is checked like any target's ([What Salsa won't connect to](homelab.md#what-salsa-wont-connect-to)). |
| `--header NAME=SECRET_REF` | Adds a header to the WebSocket upgrade, at most 8. Its value is the vault secret `SECRET_REF` bound to the target (`salsa secret set SECRET_REF --target TARGET`), read at each open and never logged, audited or recorded. `Host`, `Origin`, `Connection`, `Upgrade`, `Content-Length`, `Transfer-Encoding` and `Sec-WebSocket-*` can't be set. |
| `--cert-sha256 HEX` | Pins the WebSocket server's certificate. Without it the certificate must chain to a public CA and name the host. |

When an open fails: a certificate that doesn't verify is `certificate_mismatch` in the app; a 401
or 403 from the front, or a header whose secret isn't bound, is `auth_failed`; any other answer
is `target_unreachable`.

An SSH target's sshd must trust Salsa's user CA (`salsa ca show`), as any SSH target's
([Setting it up](homelab.md#setting-it-up)).

### Letting agents register their own sandboxes

An agent that creates a sandbox for its task can open it through Salsa, so that its work there is
watched and recorded like the rest. `[sandboxes]` says where such sandboxes may be. Without it,
agents can register none (`target_denied`):

```toml
[sandboxes]
domains = ["*.e2b.app"]     # names a sandbox's host may have; at most 64
cidrs = ["192.0.2.0/24"]    # addresses a sandbox may be at; at most 64
max_ttl_s = 86400           # the longest life an agent may ask for: 60-604800. Default 86400
```

A domain is a lowercase name, optionally starting `*.` (which matches `a.e2b.app` and
`a.b.e2b.app`, not `e2b.app`). A sandbox is connected to only when every address its host
resolves to is in a listed CIDR, or is a public address of a listed domain's name: a listed name
that resolves to a private address is refused.

An agent registers one in three ways:

- **REST:** `POST /api/v1/targets` with `name` (starting `sbx-`), `kind` (`ssh` or `vnc`), `url`
  (`wss://…` or `tcp://HOST:PORT`) and, as needed, `user`, `host_key_sha256`, `cert_sha256`,
  `headers`, `password` and `ttl_ms` (an hour by default). `DELETE /api/v1/targets/NAME` removes
  it.
- **A shell:** `salsa sandbox add` and `salsa sandbox remove`. Secret values never go on the
  command line: each `--header` names a header, and its value is a line of stdin, then one line
  for `--password`.

  ```sh
  printf '%s\n' "$TOKEN" | salsa sandbox add sbx-desk --kind vnc \
    --url wss://6080-SANDBOXID.e2b.app/websockify --header e2b-traffic-access-token
  salsa sandbox add sbx-shell --kind ssh --url wss://8081-SANDBOXID.e2b.app/ --user user \
    --host-key-sha256 SHA256:… --ttl-ms 7200000
  salsa sandbox remove sbx-desk
  ```
- **MCP, for one session:** `session_open` with `ephemeral` (`kind`, `url` and the optional
  fields, but no `headers` or `password`) in place of `target`. The sandbox goes when the session
  ends.

What holds for every sandbox target:

- **Only its owner uses it.** No other principal's agent or page lists, opens or removes it. An
  admin's `salsa target list` shows it with SOURCE `agent`, and `salsa target remove` removes it.
- **At most 16 for each principal** at once.
- **It ends** at its TTL, at its owner's removal, at the end of the session it was opened for,
  or when the server restarts. Its owner's sessions on it then end.
- **Its header values and password stay in the server's memory** and nowhere else: not in the
  store, the vault, a log, the audit log or a recording.

[Directing agents](guides/agents.md) says which kinds of agent may register sandboxes.

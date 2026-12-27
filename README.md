<div align="center">

<img src="web/app/src/ds/app-icon.svg" alt="" width="88" height="88">

# Salsa

**Remote computers in the browser, for people and AI agents.**

A gateway for RDP, SSH and VNC: one binary, with its web client inside.

[![CI](https://github.com/merameclabs/salsa/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/merameclabs/salsa/actions/workflows/ci.yml)
[![Docs](https://img.shields.io/badge/docs-merameclabs.github.io%2Fsalsa-blue)](https://merameclabs.github.io/salsa/)
[![Docker image](https://img.shields.io/docker/v/merameclabs/salsa?sort=semver&label=docker)](https://hub.docker.com/r/merameclabs/salsa)
[![OpenSSF Scorecard](https://api.scorecard.dev/projects/github.com/merameclabs/salsa/badge)](https://scorecard.dev/viewer/?uri=github.com/merameclabs/salsa)
[![License: BSL 1.1](https://img.shields.io/badge/license-BSL%201.1-blue)](LICENSE)

[Quick start](#quick-start) · [Documentation](https://merameclabs.github.io/salsa/) · [Features](#features) · [Salsa against Guacamole](docs/guacamole-parity.md) · [Status](#status)

<img src="docs/guides/images/user-agent.png" alt="A desktop session in Salsa with the agent panel beside it: the agent's steps, and a click it wants to make held for the person's Confirm or Decline" width="820">

</div>

## What is Salsa?

Salsa is a browser-native remote-access gateway for RDP, SSH and VNC, built for both humans and
AI agents. A person signs in and opens a terminal or a desktop in a browser tab, with nothing to
install on the computer they sit at. An agent works the same computers, over MCP, the REST API or
a task typed in the app, under a policy that holds what matters for a person's confirmation, and
that person can watch it live, take over at any moment, and hand back.

It is intended as a modern alternative to Apache Guacamole: [the parity table](docs/guacamole-parity.md)
compares the two feature by feature, as a person meets them, and every row that says Salsa has
something names the test that shows it. [`VISION.md`](VISION.md) says what Salsa is for.

## Features

### Remote machines in the browser

- **SSH terminals**, with the gateway holding the terminal's state and syncing it to the browser,
  file upload and download, a screen reader mode, and sessions that others can join or watch.
- **VNC desktops**, through Salsa's own RFB client, tested with x11vnc, TigerVNC and macOS.
  Tight (its lossless forms, and Tight's JPEG on a LAN), ZRLE, Raw and CopyRect updates work, as do
  the server's cursor and resizes, joining, resuming and recording; VeNCrypt's anonymous TLS,
  resizing from the browser and scaling don't yet.
- **RDP desktops**, with NLA (Kerberos by default, NTLM by opt-in) against a pinned certificate,
  sound, HiDPI and resizing, keyboard layouts, and a clipboard for text, HTML and images under a
  per-target policy. Windows Server 2016 to 2025 open ([the RDP interop report](docs/reports/m2.md)).
- **Computers with no inbound port** run the Salsa client, which dials out to Salsa over HTTPS.

### It feels local

- **WebTransport** (QUIC) where UDP gets through, and WSS otherwise.
- **Desktops as AV1 video** decoded with WebCodecs, or exact pixels on request. RDP desktops as
  passthrough: the host's own codecs, decoded in the browser with WebAssembly and WebGL2.
  Chrome, Edge and Firefox decode AV1. Safari decodes it only on a device with a hardware AV1
  decoder (Apple's M3 and later, iPhone 15 Pro and later); elsewhere it gets a VNC desktop's
  exact pixels and an RDP desktop as passthrough, until the planned VP9 fallback is built.
- **Terminal state sync**, so a slow link skips lines instead of falling behind, and the session's
  recording gives them back.

### Agents as first-class users

- **Give an agent a task as a prompt**, beside a session, on an LLM provider an administrator set
  up. On a desktop it sees the screen and uses the mouse and keyboard; on a terminal it runs
  commands and reads and writes files. A task can wait for a change for hours or days.
- **Bring your own agent** over MCP from the hosts people run (Claude Code, claude.ai, VS Code,
  Cursor, the OpenAI Agents SDK: [Agent hosts](docs/homelab.md#agent-hosts)), or through the REST
  API, the Python and TypeScript SDKs, and `salsa exec`.

### A person directs and takes over

<table>
  <tr>
    <td width="33%"><img src="docs/guides/images/user-home.png" alt="Salsa's home: a task for an agent, what needs you, and the targets"></td>
    <td width="33%"><img src="docs/guides/images/user-take-over.png" alt="A person in control of an agent's desktop session, with Hand back"></td>
    <td width="33%"><img src="docs/guides/images/user-recording.png" alt="A terminal recording in the player, verified, with speed and download"></td>
  </tr>
  <tr>
    <td align="center">Give a task, see what needs you</td>
    <td align="center">Take over, then hand back</td>
    <td align="center">Play back any session</td>
  </tr>
</table>

- **Watch and take over:** a person watches an agent's session live, takes over at any moment,
  and hands it back. An agent can also ask for a person itself.
- **Confirmations:** actions the policy holds wait for a person's Confirm or Decline, in the app's
  Inbox or in Microsoft Teams, Slack or Discord. Browser notifications say when one waits.
- **Many runs at once:** one page lists every run, the ones that need you first.
- **A kill switch:** a person stops an agent at once, and its sessions and jobs with it.

### Identity, policy, recording and sandboxing

- **Sign-in** with OIDC or a passkey. Salsa keeps no passwords of its own, and roles decide who
  opens what.
- **Credentials stay in the gateway:** every SSH session logs in with a certificate made for it,
  and passwords live in a vault that never reaches the browser or an agent.
- **A [Cedar](https://www.cedarpolicy.com/) policy** decides each agent action: allow, deny, or
  hold for confirmation.
- **Every session is recorded**, a person's and an agent's, encrypted and hash-chained. Recordings
  and the audit log are anchored every few seconds and can be witnessed off the gateway, so
  tampering shows.
- **Every process is sandboxed** to what it does, with seccomp and Landlock.

### Built to be embedded

- **Web components** (`<salsa-terminal>`, `<salsa-desktop>`, `<salsa-player>`), a React example
  and an iframe put sessions, recordings and agents in another application's pages:
  [Embedding Salsa](docs/guides/embedding.md).
- **Coming from Guacamole?** `salsa import guacamole` brings its connections, users and groups:
  [Moving from Guacamole](docs/guides/admin.md#moving-from-guacamole).

## Salsa and Guacamole, measured

Salsa beside [Apache Guacamole](https://guacamole.apache.org/) 1.6.0 on the same SSH, VNC and RDP
targets, in the same browser, behind a network link shaped with real packets
([`bench/`](bench/README.md)). A workflow measures both again and rewrites this section, so the
numbers are those of the run it names. Where Guacamole leads, the
[full report](docs/reports/bench.md) lists every row.

<!-- bench:begin -->
Run `2026-12-27T01:15:02Z`: Salsa `salsa 0.2.0` at `e6fdec91d2dc`; Guacamole (docker mode: guacd guacamole/guacd:1.6.0@sha256:8974eaa9ba32f713daf311e7cc8cd7e4cdfba1edea39eed75524e78ef4b08f4f, guacamole guacamole/guacamole:1.6.0@sha256:f344085e618bb05e22b964b0208dbd06d3468275bac70206f93805245e067b40, nginx 1.30.6); chromium 158.0.8127.88 (chrome), headless; 2 cores, x86_64, Linux 7.0.0-1020-azure.

Each cell is Salsa / Guacamole, the medians, the leader's in bold.

| Indicator | Profile | SSH | VNC | RDP | Over all profiles |
|---|---|---|---|---|---|
| First picture, web client cached, ms | broadband | 587 / **465** | 464 / **412** | **865** / 2970 | Salsa 11, level 0, Guacamole 7 |
| First picture, empty cache, ms | mobile | **3632** / 9012 | **3502** / 6475 | **3494** / 15053 | Salsa 4, level 1, Guacamole 1 |
| Key to picture, ms | broadband | 36.6 / **34.5** | **45.4** / 62.9 | **48** / 62.7 | Salsa 17, level 0, Guacamole 1 |
| Bandwidth down, idle, kbit/s | broadband | **0.767** / 3.59 | **0.995** / 1.93 | **0.823** / 1.92 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, typing, kbit/s | broadband | **27.1** / 32.5 | **33.2** / 42.2 | **33.4** / 35.3 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, scrolling text, kbit/s | broadband | **49.3** / 99.3 | **281** / 1201 | **256** / 905 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, a window dragged, kbit/s | broadband | – | **200** / 531 | **163** / 396 | Salsa 3, level 0, Guacamole 1 |
| Bandwidth down, video in a window, kbit/s | broadband | – | **1527** / 8715 | **1382** / 8598 | Salsa 4, level 0, Guacamole 0 |
| Motion: distinct frames shown, fps | broadband | – | 18 / **19** | **18** / 16.5 | Salsa 10, level 0, Guacamole 2 |
| Motion: age of the frame shown, less the target's own delay, ms | broadband | – | 338 / **181** | 292 / 305 | Salsa 5, level 2, Guacamole 5 |
| Settled picture against the target's, PSNR, dB | constrained | – | **60.7** / 28.2 | **60.7** / 51.8 | Salsa 4, level 0, Guacamole 0 |
| Time to sharp (45 dB) after motion stops, ms | constrained | – | – | 1027 / **415** | Salsa 0, level 0, Guacamole 1 |
| Back after a 5 s outage, ms | broadband | – | **1926** / 4718 | – | Salsa 1, level 0, Guacamole 0 |
| Back after a 20 s outage, ms | broadband | **14290** / 18112 | **12997** / 17672 | – | Salsa 2, level 0, Guacamole 0 |
| Server: memory, one session open, MB | lan | **94.5** / 265 | **160** / 250 | **128** / 261 | Salsa 3, level 0, Guacamole 0 |
| Server CPU, video in a window, % of a core | broadband | – | **80.4** / 86.4 | **89.9** / 95.6 | Salsa 4, level 0, Guacamole 0 |
| Browser CPU, video in a window, % of a core | broadband | – | 87.9 / **71.4** | 72.1 / **62.8** | Salsa 0, level 1, Guacamole 3 |
| Web client's code as sent (JS, WASM, CSS), kB | lan | **298** / 1398 | **295** / 1398 | **274** / 1398 | Salsa 6, level 0, Guacamole 0 |
| Server: start to first HTTPS 200, ms | lan | **46.1** / 6586 |  |  | Salsa 1, level 0, Guacamole 0 |
| Server: installed size, MB | lan | **221** / 924 |  |  | Salsa 1, level 0, Guacamole 0 |

**Salsa leads 187, level 10, Guacamole leads 25, of 222 rows.** Every row, every profile, and each row where Guacamole leads: [docs/reports/bench.md](docs/reports/bench.md).

The same scene in both, recorded one after the other on the same link and shown side by side at its true speed, Salsa on the left (each picture links to the whole video; the other profiles are in the report):

**`lan`**

[![Salsa and Guacamole side by side on a VNC desktop, lan profile](https://github.com/merameclabs/salsa/raw/bench-media/vnc-lan.webp)](https://github.com/merameclabs/salsa/raw/bench-media/vnc-lan.webm)

**`mobile`**

[![Salsa and Guacamole side by side on a VNC desktop, mobile profile](https://github.com/merameclabs/salsa/raw/bench-media/vnc-mobile.webp)](https://github.com/merameclabs/salsa/raw/bench-media/vnc-mobile.webm)

**`constrained`**

[![Salsa and Guacamole side by side on a VNC desktop, constrained profile](https://github.com/merameclabs/salsa/raw/bench-media/vnc-constrained.webp)](https://github.com/merameclabs/salsa/raw/bench-media/vnc-constrained.webm)
<!-- bench:end -->

## Quick start

On a Linux machine with [Docker Engine](https://docs.docker.com/engine/install/), arm64 or amd64
(with AVX2: Intel Haswell, AMD Excavator or newer):

```sh
docker run --rm merameclabs/salsa seccomp-profile > salsa-seccomp.json
docker run -d --name salsa --restart unless-stopped \
  --read-only --cap-drop ALL --security-opt no-new-privileges \
  --security-opt seccomp=salsa-seccomp.json \
  -p 127.0.0.1:8443:8443 -p 127.0.0.1:8443:8443/udp \
  -v salsa:/var/lib/salsa merameclabs/salsa
timeout 10 docker logs -f salsa 2>&1 | grep -m 1 'first run: open'
```

The first line writes the image's seccomp profile, which keeps all of Salsa's sandbox in the
container; the second starts Salsa on `http://localhost:8443`, with its state in the volume
`salsa`, a read-only root, no capability and no new privileges; the last waits for the first-run
link, which Salsa writes within a second, and prints it.

There is no certificate to trust: Salsa serves plain HTTP to this machine alone, and browsers let
passkeys work on `http://localhost`. With the browser on another computer, reach Salsa through
SSH from there, `HOST` being this machine's address, and open the links there as they are:

```sh
ssh -N -L 8443:127.0.0.1:8443 HOST
```

1. **Make the first admin.** Open the first-run link, type your email and name, and click Make the
   admin with a passkey.
2. **Add a first connection.** Connections, then Add a connection. For this machine's own SSH
   server: Name `this-machine`, Host `172.17.0.1` (this machine, as the container reaches it on
   Docker's default network), Port `22`, your User on this machine, the Host key pin (the `SHA256:…`
   that `ssh-keyscan -t ed25519 localhost | ssh-keygen -lf -` prints here), and Roles `admin`.
   Beside Password secret, click New secret, type your password on this machine as its Value, and
   Save it. Then Save the target. (For another machine: its address, and the pin `ssh-keyscan -t
   ed25519 HOST | ssh-keygen -lf -` prints.)
3. **Open it.** Targets, then `this-machine`: its terminal, in the browser.

To remove it all: `docker rm -f salsa`, then `docker volume rm salsa`. [Salsa in a
container](docs/guides/operator.md#salsa-in-a-container) has the rest: another port, a server for
others with a name and a certificate, Docker Compose, updating, and several containers as one
instance.

### Without Docker: the release binary

On a Linux machine, aarch64 or x86_64 with AVX2, with glibc 2.39 or newer (Ubuntu 24.04, Debian 13,
Fedora 40 and later), and curl, tar and sha256sum:

```sh
curl -fsSL https://github.com/merameclabs/salsa/releases/latest/download/quick-start.sh | sh
```

It installs Salsa in `~/.salsa` (asking for sudo once on Ubuntu, for AppArmor), starts it on
`http://localhost:8443` until Ctrl-C, and prints the first-run link and what to type in step 2:
Host `127.0.0.1`, your user and the pin. Then the steps above are the same, and so is the tunnel
from another computer (the command prints `HOST` with your user).

<details>
<summary>Updating, sharing the machine, and removing it</summary>

Run it again to update and start Salsa, once it has stopped (a run while it runs leaves it alone,
and says so): what it made is kept. On Ubuntu, the AppArmor profile lets whatever is at
`~/.salsa/bin/salsa` use user namespaces, which Ubuntu otherwise keeps from programs you run: on a
machine you share, install Salsa as [the operator's guide](docs/guides/operator.md#the-release-binary)
says.

To remove it all: stop it, `rm -rf ~/.salsa`, and on Ubuntu `sudo apparmor_parser -R
/etc/apparmor.d/salsa-quick-start` and `sudo rm` that file.

A browser test follows this command and these steps as they are written here, so they can't go
stale.

</details>

## Documentation

The documentation site is <https://merameclabs.github.io/salsa/>. The guides, by who reads them:

| Guide | For |
|---|---|
| [Using Salsa](docs/guides/user.md) | A person using the app: signing in, sessions, recordings, and directing an agent and taking over from it |
| [Administering Salsa](docs/guides/admin.md) | The administrator, in the app: first run, people with roles, connections, live sessions, the audit log, agents' access and LLM providers |
| [Running Salsa](docs/guides/operator.md) | The operator: the container image, the release binary, a build from source, and the CLI |
| [Directing agents](docs/guides/agents.md) | Connecting Claude Code and other agents, confirmations, watching and taking over |
| [Embedding Salsa](docs/guides/embedding.md) | Salsa's parts in another web application |
| [Salsa in a homelab](docs/homelab.md) | The reference, topic by topic: every setting, protocol and command |

For how it is made: [the architecture](docs/PLAN.md) and [the design details](docs/design/).
[The reports](docs/reports/) hold the measurements; [the vision report](docs/reports/vision.md)
goes through [`VISION.md`](VISION.md)'s major functionality item by item.

## Status

Salsa is young, pre-1.0, and built breadth first. Every item of [`VISION.md`](VISION.md)'s major
functionality works end to end, thin but real.

- **Releases** are development builds, numbered `0.2.0-dev.N`. Until 1.0 the REST API, the
  configuration file and the stored state can change between them, and no upgrade path is
  promised: read a release's notes before you move to it.
- **Platforms:** the server runs on Linux, arm64 or amd64 (with AVX2), as a container or as a
  binary for glibc 2.39 or newer. The app runs in a current Chrome, Edge or Firefox, or Safari 26;
  [the browser matrix](docs/reports/browser-matrix.md) says what has been tried in which browser.
- [The parity table](docs/guacamole-parity.md) says, row by row, what Salsa has, what is planned,
  and what is not planned.
- [The quick start's report](docs/reports/quick-start.md) times the quick start on a fresh
  machine: the first-run link 1 s after the command started, and a command run in a terminal 77 s
  after it.
- Some of what is thin today: the vault's files aren't encrypted at rest, and recordings aren't
  uploaded or deleted by Salsa, so their spool grows.

## Development

Everything runs inside a Nix dev shell that pins the toolchain. You need Nix with flakes enabled.

```sh
nix develop      # or `direnv allow`, once
just dev         # build the web client and run `salsa serve --dev` on https://127.0.0.1:8443
just check       # formatting, clippy with -D warnings, the TypeScript typecheck
just test        # the Rust tests and the web unit tests
just gate        # the gate: every check your change affects
```

- [Developing Salsa](docs/development.md): the dev shell, the checks, the layout, and the rules
  the repository holds.
- [Development recipes](docs/dev-recipes.md): every `just dev-*` recipe, the settings each takes,
  and what the server it runs does.
- [Contributing](CONTRIBUTING.md): how to propose a change, and how contributions are licensed.

## Security

To report a vulnerability, follow [`SECURITY.md`](SECURITY.md). Please don't open a public issue.

## License

Salsa is source-available under the [Business Source License 1.1](LICENSE), licensed by Meramec
Labs: you may copy, modify and use it, in production too, as long as you don't offer it to third
parties, hosted or embedded, in a paid product that competes with Meramec Labs' paid versions of
Salsa. Each version becomes available under the Apache License 2.0 four years after it is
published; [`LICENSE`](LICENSE) is the authoritative text.

Third-party work that the repository carries is credited in [`NOTICE`](NOTICE), and
[`THIRD-PARTY-NOTICES`](THIRD-PARTY-NOTICES) has the copyright notices and licence texts of
everything the programs are built from; both go with every build Salsa ships.

Apache Guacamole and Apache are trademarks of The Apache Software Foundation. Other names are the
property of their owners. Salsa is not affiliated with or endorsed by any of them.

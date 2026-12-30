<div align="center">

<img src="web/app/src/ds/app-icon.svg" alt="" width="88" height="88">

# Salsa

**Remote desktops and terminals in the browser that feel local, for people and AI agents.**

A modern alternative to Apache Guacamole: RDP, SSH and VNC from one binary, with its web client inside.

[![CI](https://github.com/merameclabs/salsa/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/merameclabs/salsa/actions/workflows/ci.yml)
[![Docs](https://img.shields.io/badge/docs-merameclabs.github.io%2Fsalsa-blue)](https://merameclabs.github.io/salsa/)
[![OpenSSF Scorecard](https://api.scorecard.dev/projects/github.com/merameclabs/salsa/badge)](https://scorecard.dev/viewer/?uri=github.com/merameclabs/salsa)
[![License: BSL 1.1](https://img.shields.io/badge/license-BSL%201.1-blue)](LICENSE)

[Salsa and Guacamole, measured](#salsa-and-guacamole-measured) · [Feature by feature](#salsa-and-guacamole-feature-by-feature) · [Quick start](#quick-start) · [Features](#features) · [Documentation](#documentation)

</div>

## Why Salsa

If you run Apache Guacamole today, Salsa does the same job (a gateway that puts RDP, SSH and VNC
sessions in a browser tab, with nothing to install where the person sits) and is built differently
where it shows:

- **It keeps up on a bad link.** Desktops travel as AV1 video over WebTransport (QUIC) instead of
  a queue of image updates over a WebSocket, so a slow link drops quality, not seconds. A terminal
  shows a key as it is typed, before the echo has made the round trip.
  [The numbers and the videos are below](#salsa-and-guacamole-measured).
- **AI agents are users too.** An agent works the same computers over MCP, the REST API or a task
  typed in the app, under a policy that holds what matters for a person's Confirm. That person
  watches it live, takes over at any moment, and hands back.
- **Every session is recorded, and credentials never leave the gateway.** Recordings are
  encrypted and hash-chained, people sign in with OIDC or a passkey, each SSH session gets a
  certificate of its own, and every process is sandboxed.
- **One binary.** No servlet container, no separate proxy daemon and no database to set up first: the
  server, the web client and the CLI are one file, or one container.
- **Moving is one command.** `salsa import guacamole` brings a Guacamole installation's
  connections, users and groups.

## Salsa and Guacamole, measured

Salsa beside [Apache Guacamole](https://guacamole.apache.org/) 1.6.0 (Apache's own images) on the
same SSH, VNC and RDP targets, in the same browser, behind a network link shaped with real packets.
One product's session is open at a time, and the two take turns at going first.

<!-- bench:begin -->
**A video playing in a window of a VNC desktop, over a phone's hotspot (5 Mbit/s, 150 ms, 1 % loss)** (`mobile`)

[![A video playing in a window of a VNC desktop, over a phone's hotspot (5 Mbit/s, 150 ms, 1 % loss): Salsa on the left, Guacamole on the right](https://github.com/merameclabs/salsa/raw/bench-media/motion-vnc-mobile.webp)](https://github.com/merameclabs/salsa/raw/bench-media/motion-vnc-mobile.webm)

Both products, recorded one after the other on the same shaped link and shown at true speed. The line under each is read from its own pictures; the picture links to the whole video.

| | Salsa | Guacamole | |
|---|--:|--:|---|
| Frames a second of a video, over a phone's hotspot | **26 fps** | 6.5 fps | 3.9× more |
| Frames a second of a video, on a 1 Mbit/s link | **29 fps** | 3 fps | 9.7× more |
| How far behind the desktop that video is shown, on a 1 Mbit/s link | **190 ms** | 5.8 s | 30× faster |
| Bandwidth that video takes on broadband | **3.5 Mbit/s** | 9.5 Mbit/s | 2.7× less |
| A key typed in SSH to its letter on screen, over a phone's hotspot | **13 ms** | 169 ms | 13× faster |
| A click to an RDP desktop's first picture, on broadband | **429 ms** | 2.7 s | 6.4× faster |
| The same on a first visit, nothing cached, over a phone's hotspot | **3.2 s** | 12 s | 3.6× faster |
| Back after the network drops for 5 s | **598 ms** | 3.3 s | 5.5× faster |
| Server CPU while that video plays | **57 %** | 89 % | 1.6× less |
| Server memory with one SSH session open | **94 MB** | 323 MB | 3.4× less |
| Server start to its first answer | **25 ms** | 4.1 s | 167× faster |
| Web client download (JS, WASM, CSS) | **299 kB** | 1.4 MB | 4.7× less |
| Installed size | **221 MB** | 924 MB | 4.2× less |

Each number is the median of the run below. **Salsa leads 205, level 13, Guacamole leads 4, of 222 rows.** Every row on every link, and each row where Guacamole leads, is in [the full report](docs/reports/bench.md).

**A line typed in an SSH terminal, over a phone's hotspot (5 Mbit/s, 150 ms, 1 % loss)** (`mobile`)

[![A line typed in an SSH terminal, over a phone's hotspot (5 Mbit/s, 150 ms, 1 % loss): Salsa on the left, Guacamole on the right](https://github.com/merameclabs/salsa/raw/bench-media/typing-ssh-mobile.webp)](https://github.com/merameclabs/salsa/raw/bench-media/typing-ssh-mobile.webm)

**An RDP connection opened from the home page, over home broadband (50 Mbit/s, 20 ms)** (`broadband`)

[![An RDP connection opened from the home page, over home broadband (50 Mbit/s, 20 ms): Salsa on the left, Guacamole on the right](https://github.com/merameclabs/salsa/raw/bench-media/open-rdp-broadband.webp)](https://github.com/merameclabs/salsa/raw/bench-media/open-rdp-broadband.webm)

<sub>Run `2026-12-30T03:07:03Z`: Salsa `salsa 0.2.0` at `3a524083362a`; Guacamole (docker mode: guacd guacamole/guacd:1.6.0@sha256:8974eaa9ba32f713daf311e7cc8cd7e4cdfba1edea39eed75524e78ef4b08f4f, guacamole guacamole/guacamole:1.6.0@sha256:f344085e618bb05e22b964b0208dbd06d3468275bac70206f93805245e067b40, nginx 1.30.6); chromium 158.0.8127.88 (chrome), headless; 4 cores, x86_64, Linux 7.0.0-1020-azure.</sub>
<!-- bench:end -->

**Measure it yourself.** [`bench/`](bench/README.md) is the whole tool, and a workflow runs it
again on GitHub's runners when Salsa changes and rewrites this section, so the numbers are those
of the run it names and nothing here is typed by hand:

```sh
nix develop -c just release                # Salsa, from this checkout
nix develop .#bench -c bench/run up        # both products, the targets and the shaped link
nix develop .#bench -c bench/run measure   # every number above, and the rest of the report
nix develop .#bench -c bench/run video     # the side-by-side clips
```

## Salsa and Guacamole, feature by feature

| | Salsa | Apache Guacamole 1.6 |
|---|---|---|
| **Protocols** | SSH, VNC, RDP | SSH, VNC, RDP, Telnet, Kubernetes |
| **How a desktop reaches the browser** | AV1 video decoded with WebCodecs, or exact pixels on request; an RDP host's own codecs passed through | Image updates (PNG, JPEG, WebP) drawn on a canvas |
| **Transport** | WebTransport (QUIC), WSS where UDP doesn't get through | WebSocket, HTTP where that doesn't |
| **Terminal** | Its state is synced to the browser, which draws it and shows keys ahead of their echo | Drawn on the server and sent as a picture |
| **AI agents** | MCP server, REST API, Python and TypeScript SDKs, tasks typed in the app | None |
| **Oversight of an agent** | A policy for each action, confirmations, live watching, take over and hand back, a kill switch | Not applicable |
| **Recording** | Every session, encrypted and hash-chained | The connections an admin gives a recording path |
| **Sign-in** | OIDC and passkeys; no passwords kept | Its own passwords, LDAP, SAML, CAS, OIDC, TOTP, Duo and more |
| **Credentials for targets** | A certificate for each SSH session; a vault that never reaches the browser | Connection parameters; an external vault through an extension |
| **What runs** | One binary, or one container | A proxy daemon (guacd), a Java web application and its servlet container, usually a database |
| **In another application** | Web components, a React example, an iframe | A JavaScript library |
| **Languages** | English | 15 |
| **License** | Business Source License 1.1 (Apache 2.0 after four years) | Apache 2.0 |

**Where Guacamole is ahead today.** Salsa is young. It has no Telnet or Kubernetes connections, no
LDAP or SAML of its own (an OIDC provider fronts them), no RD Gateway, RemoteApp, or drive, printer
and microphone redirection for RDP, no on-screen keyboard or touch mouse for phones and tablets,
and one language. Guacamole has years of production behind it, and Salsa has not.

[The parity table](docs/guacamole-parity.md) goes through Guacamole 1.6's web application screen by
screen and says of each feature whether Salsa has it, plans it or doesn't, and why;
[its first table](docs/guacamole-parity.md#at-a-glance) counts them. Every row that says Salsa has
something names the test that shows it.
[Moving from Guacamole](docs/guides/admin.md#moving-from-guacamole) is the importer's guide.

## Quick start

> [!NOTE]
> The first public image and release are on their way. Until `docker pull merameclabs/salsa`
> answers, run Salsa from a checkout: [Development](#development) has the two commands.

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
   Docker's default network), your User on this machine, and the Host key pin (the `SHA256:…`
   that `ssh-keyscan -t ed25519 localhost | ssh-keygen -lf -` prints here).
   Beside Password secret, click New secret, type your password on this machine as its Value, and
   Save it. Then Save the target. (For another machine: its address, and the pin `ssh-keyscan -t
   ed25519 HOST | ssh-keygen -lf -` prints.)
3. **Open it.** Targets, then `this-machine`: its terminal, in the browser.
4. **Set up an LLM provider.** Agents, then LLM providers, then Set up a provider: choose the API
   (Anthropic, OpenAI or Gemini), paste your API key, and click Set up. Salsa asks the model for a
   short answer, and says whether it came.
5. **Give an agent a task.** On Targets, under What should an agent do?, choose `this-machine`, type
   a task (`Which Linux is this, and how full is its disk?`), and click Start. Open the run
   to watch it work, answer it, or stop it.
6. **Or use an agent of your own,** which needs no provider. For Claude Code, `claude mcp add
   --transport http salsa http://localhost:8443/mcp`, then `/mcp` in it, salsa, and Authenticate;
   then ask it `How full is the disk of this-machine?`. [Other
   clients](docs/guides/agents.md#connecting-another-mcp-client) take one step more.

Then a desktop: how to connect [a Windows computer](docs/guides/admin.md#a-windows-computer) and [a
Linux desktop](docs/guides/admin.md#a-linux-desktop), for you and for agents.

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

To reach it from your other computers and your phone, run it again with a name for it: [From the quick
start to your other
computers](docs/guides/operator.md#from-the-quick-start-to-your-other-computers).

Run it again to update and start Salsa, once it has stopped (a run while it runs leaves it alone,
and says so): what it made is kept. With `SALSA_BACK=on` before `sh`, it goes back to the version the
last update replaced. On Ubuntu, the AppArmor profile lets whatever is at
`~/.salsa/bin/salsa` use user namespaces, which Ubuntu otherwise keeps from programs you run: on a
machine you share, install Salsa as [the operator's guide](docs/guides/operator.md#the-release-binary)
says.

To remove it all: stop it, `rm -rf ~/.salsa`, and on Ubuntu `sudo apparmor_parser -R
/etc/apparmor.d/salsa-quick-start` and `sudo rm` that file.

A browser test follows this command and these steps as they are written here, so they can't go
stale.

</details>

## Features

<div align="center">
<img src="docs/guides/images/user-agent.png" alt="A desktop session in Salsa with the agent panel beside it: the agent's steps, and a click it wants to make held for the person's Confirm or Decline" width="820">
</div>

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

- **Releases** will be development builds, numbered `0.2.0-dev.N`; the first is not out yet.
  Until 1.0 the REST API, the configuration file and the stored state can change between them, and
  no upgrade path is promised: read a release's notes before you move to it.
- **Platforms:** the server runs on Linux, arm64 or amd64 (with AVX2), as a container or as a
  binary for glibc 2.39 or newer. The app runs in a current Chrome, Edge or Firefox, or Safari 26;
  [the browser matrix](docs/reports/browser-matrix.md) says what has been tried in which browser.
- **Against Guacamole:** [the benchmark](docs/reports/bench.md) has every number, the ones Salsa
  loses too, and [the parity table](docs/guacamole-parity.md) says, row by row, what Salsa has,
  what is planned, and what is not planned.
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

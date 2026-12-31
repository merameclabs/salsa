<div align="center">

<img src="web/app/src/ds/app-icon.svg" alt="" width="88" height="88">

# Salsa

**AI agents that use computers the way people do, with a person in charge.**

Salsa reaches desktops and terminals over RDP, VNC and SSH and puts them in a browser tab.
An agent clicks, types and runs commands there. You watch it live, confirm what matters,
take over, and hand back. With no agent at all, it is a modern Apache Guacamole that feels local.

[![CI](https://github.com/merameclabs/salsa/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/merameclabs/salsa/actions/workflows/ci.yml)
[![Docs](https://img.shields.io/badge/docs-merameclabs.github.io%2Fsalsa-blue)](https://merameclabs.github.io/salsa/)
[![OpenSSF Scorecard](https://api.scorecard.dev/projects/github.com/merameclabs/salsa/badge)](https://scorecard.dev/viewer/?uri=github.com/merameclabs/salsa)
[![License: BSL 1.1](https://img.shields.io/badge/license-BSL%201.1-blue)](LICENSE)

[What Salsa does](#what-salsa-does) · [Measured against Guacamole](#salsa-and-guacamole-measured) · [Quick start](#quick-start) · [Features](#features) · [Documentation](#documentation)

<a href="https://github.com/merameclabs/salsa/raw/docs-media/hero.webm"><img src="https://github.com/merameclabs/salsa/raw/docs-media/hero.webp" alt="A remote desktop in a browser tab, with Salsa's agent panel beside it. The person types the task Refund order 1042, then archive it, and presses Start. The agent opens the order and presses Refund; its click on Issue refund is held, with Confirm and Decline, until the person presses Confirm. The page says Refunded $129.00, the agent presses Archive, and the panel says Done with the agent's summary of what it did." width="820"></a>

<sub>A person types a task for an agent on a remote desktop. The agent works; its click on Issue refund
is held by policy until the person presses Confirm; then it finishes the task and says what it did.
Real time, a real model. The picture links to the full clip.</sub>

</div>

## What Salsa does

Most work on a computer still goes through screens that were made for people. Salsa puts an agent
in front of those screens as they are (a Windows desktop, a Linux desktop, a shell), through the
RDP, VNC and SSH those computers already speak, and keeps a person able to see it, stop it and
step in.

<div align="center">
<img src="docs/images/how-it-fits.svg" alt="How Salsa fits together. People in a browser get AV1 video (an RDP host's own codecs can pass through instead) and terminal state over WebTransport or WSS; AI agents make tool calls over HTTPS through MCP, the REST API, the SDKs or salsa exec. Salsa, one binary, holds the web app, OIDC or passkey sign-in, policy and confirmations, the credentials and every session's recording, with each session in a sandbox. It reaches desktops over RDP and VNC and servers over SSH, and computers with no inbound port open run the Salsa client, which dials out over HTTPS." width="830">
</div>

### Agents use the computers

- **Give a task in your own words.** Choose a target, type what should be done, and press Start.
  On a desktop the agent sees the screen and uses the mouse and the keyboard; on a terminal it
  runs commands and reads and writes files. It runs on the LLM provider you set up: Anthropic,
  OpenAI or Gemini.
- **Tasks that wait.** An agent can wait for a window, an approval or a file, for hours or days,
  holding no session meanwhile, and go on when it has come. A restart of the server doesn't end
  the task.
- **Skills.** Teach a task once, by writing it down or by doing it once on a desktop, and start it
  from then on with its inputs filled in.
- **Or bring your own agent.** Claude Code, claude.ai, VS Code and other MCP clients sign in to
  Salsa's MCP server as you; your own program uses the REST API, the Python or the TypeScript
  SDK, or `salsa exec` from a shell.

[Directing agents](docs/guides/agents.md) is the guide.

### One person, many agents

<div align="center">
<a href="https://github.com/merameclabs/salsa/raw/docs-media/agents-runs.webm"><img src="https://github.com/merameclabs/salsa/raw/docs-media/agents-runs.webp" alt="The Runs page: under Need you, a run waiting for a reply and a run whose command rm -r exports/2026-11 on ledger-db is held; under At work, two more. The person presses Confirm, types a reply and sends it, then presses Watch on a run and sees the agent approving returns on a remote desktop." width="820"></a>

<sub>One person, five agent runs on five targets. Runs lists the two that need the person first: they
confirm a held command, answer a question, and open a third run to watch it work on a desktop.
Real time; the agents' steps are scripted for the recording.</sub>
</div>

- **See which run needs you.** One page lists every run, the ones that need you first, and a
  browser notification says when one waits.
- **Confirm what matters.** A [Cedar](https://www.cedarpolicy.com/) policy decides each action an
  agent takes: allow it, deny it, or hold it for your Confirm or Decline, in the app or in
  Microsoft Teams, Slack or Discord.
- **Watch, take over, hand back.** Open any agent's session live, take the keyboard and the mouse
  at any moment (to sign in for it, say, or to get it past a step), and hand it back. An agent
  can ask for you itself:
  [a clip of that](docs/guides/user.md#watching-taking-over-and-handing-back) is in the guide.
- **Stop it.** The kill switch stops an agent at once, and its sessions and jobs with it.
- **Play it back.** Every session is recorded, a person's and an agent's.

<div align="center">
<img src="docs/images/agent-run.svg" alt="An agent's run, overseen. A person gives a task as a prompt. The agent looks at the screen or the output and acts; each action goes to Salsa's policy, which allows it, denies it, or holds it until the person confirms or declines in the Inbox or in chat. Allowed and confirmed actions reach the computer, and the agent looks again. The person can watch, take over the computer and hand back. Every call and its reply, the screen and each decision are recorded." width="830">
</div>

[Using Salsa](docs/guides/user.md#directing-an-agent) has each of these as the app shows it.

### Desktops and terminals that feel local

<div align="center">
<a href="https://github.com/merameclabs/salsa/raw/docs-media/desktop.webm"><img src="https://github.com/merameclabs/salsa/raw/docs-media/desktop.webp" alt="The Targets page; a click on back-office-rdp opens its desktop in a tab. A notes window is dragged off a dispatch board, a note is typed into it, and the board's shipment list is scrolled down and back while its chart keeps moving." width="820"></a>

<sub>An RDP desktop (a Linux host's) opened from Targets in a browser tab: a window dragged, a line
typed and a list scrolled, while the page on it keeps updating. Real time.</sub>
</div>

- **A desktop is video.** It travels as AV1 over WebTransport (QUIC), or over WSS where UDP
  doesn't get through, and the browser's own decoder shows it, so a slow link costs quality, not
  seconds. An RDP host's own codecs can pass straight through to the browser.
- **A terminal shows a key as it is typed,** before its echo has made the round trip, and a slow
  link skips lines instead of falling behind.
- **One binary.** The server, the web client and the CLI are one file, or one container. There
  is no servlet container, no separate proxy daemon and no database to set up first.
- **Moving from Guacamole is one command.** `salsa import guacamole` brings an installation's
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
| Frames a second of a video, over a phone's hotspot | **28 fps** | 6.5 fps | 4.4× more |
| Frames a second of a video, on a 1 Mbit/s link | **30 fps** | 3.5 fps | 8.4× more |
| How far behind the desktop that video is shown, on a 1 Mbit/s link | **165 ms** | 5.8 s | 35× faster |
| Bandwidth that video takes on broadband | **3.5 Mbit/s** | 9.5 Mbit/s | 2.7× less |
| A key typed in SSH to its letter on screen, over a phone's hotspot | **13 ms** | 173 ms | 13× faster |
| A click to an RDP desktop's first picture, on broadband | **429 ms** | 2.7 s | 6.4× faster |
| The same on a first visit, nothing cached, over a phone's hotspot | **3.4 s** | 10 s | 3.1× faster |
| Back after the network drops for 5 s | **606 ms** | 3.4 s | 5.6× faster |
| Server CPU while that video plays | **58 %** | 90 % | 1.5× less |
| Server memory with one SSH session open | **96 MB** | 304 MB | 3.2× less |
| Server start to its first answer | **28 ms** | 4 s | 144× faster |
| Web client download (JS, WASM, CSS) | **310 kB** | 1.4 MB | 4.5× less |
| Installed size | **221 MB** | 924 MB | 4.2× less |

Each number is the median of the run below. **Salsa leads 202, level 17, Guacamole leads 2, of 221 rows.** Every row on every link, and each row where Guacamole leads, is in [the full report](docs/reports/bench.md).

**A line typed in an SSH terminal, over a phone's hotspot (5 Mbit/s, 150 ms, 1 % loss)** (`mobile`)

[![A line typed in an SSH terminal, over a phone's hotspot (5 Mbit/s, 150 ms, 1 % loss): Salsa on the left, Guacamole on the right](https://github.com/merameclabs/salsa/raw/bench-media/typing-ssh-mobile.webp)](https://github.com/merameclabs/salsa/raw/bench-media/typing-ssh-mobile.webm)

**An RDP connection opened from the home page, over home broadband (50 Mbit/s, 20 ms)** (`broadband`)

[![An RDP connection opened from the home page, over home broadband (50 Mbit/s, 20 ms): Salsa on the left, Guacamole on the right](https://github.com/merameclabs/salsa/raw/bench-media/open-rdp-broadband.webp)](https://github.com/merameclabs/salsa/raw/bench-media/open-rdp-broadband.webm)

<sub>Run `2026-12-30T18:26:22Z`: Salsa `salsa 0.2.0` at `b9387d731cec`; Guacamole (docker mode: guacd guacamole/guacd:1.6.0@sha256:8974eaa9ba32f713daf311e7cc8cd7e4cdfba1edea39eed75524e78ef4b08f4f, guacamole guacamole/guacamole:1.6.0@sha256:f344085e618bb05e22b964b0208dbd06d3468275bac70206f93805245e067b40, nginx 1.30.6); chromium 158.0.8127.88 (chrome), headless; 4 cores, x86_64, Linux 7.0.0-1020-azure.</sub>
<!-- bench:end -->

**Measure it yourself.** [`bench/`](bench/README.md) is the whole tool. A workflow runs it again
on GitHub's runners when Salsa changes and rewrites this section, so the numbers are those of the
run it names and none is typed by hand:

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

<div align="center">
<img src="docs/images/what-runs.svg" alt="What runs. Apache Guacamole 1.6: the browser gets images over a WebSocket from a Java web application in a servlet container, usually with a database, which speaks the Guacamole protocol to the guacd proxy daemon, which reaches the computers over RDP, VNC and SSH. Salsa: the browser gets AV1 video over WebTransport from one binary, the gateway and the web app, whose store is a SQLite file, and which reaches the computers over RDP, VNC and SSH." width="830">
</div>

**Where Guacamole is ahead today.** Salsa is young. It has no Telnet or Kubernetes connections, no
LDAP or SAML of its own (an OIDC provider fronts them), no RD Gateway, RemoteApp, or drive, printer
and microphone redirection for RDP, no on-screen keyboard or touch mouse for phones and tablets,
and one language. Guacamole has years of production behind it, and Salsa has not.

[The parity table](docs/guacamole-parity.md) goes through Guacamole 1.6's web application screen by
screen and says of each feature whether Salsa has it, plans it or doesn't, and why. Every row that
says Salsa has something names the test that shows it.

## Quick start

<!-- unpublished-note -->
> [!NOTE]
> Salsa's container image, release and packages are not published yet, so the commands here that
> pull `merameclabs/salsa`, download a release or install a published package don't work today.
> What works today is a build from source, in a clone of the repository:
> `nix develop -c just demo-local` runs Salsa on this machine with three targets, and
> `nix develop -c just release` builds the binary.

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
container. The second starts Salsa on `http://localhost:8443`, with its state in the volume
`salsa`, a read-only root, no capability and no new privileges. The last prints the first-run
link, which Salsa writes within a second.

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
   Docker's default network) and your User on this machine. For the Host key pin, click Fetch
   the key from the host, compare its fingerprint with the `SHA256:…` that `ssh-keyscan -t
   ed25519 localhost | ssh-keygen -lf -` prints here, and click Pin this key. Beside Password
   secret, click New secret, type your password on this machine as its Value, and Save it. Then
   Save the connection.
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
container](docs/guides/operator.md#salsa-in-a-container) has the rest: a server for others with a
name and a certificate, Docker Compose, Podman, backing up and updating.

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

Run it again to update Salsa, once it has stopped: what it made is kept. To reach it from your
other computers and your phone, run it again with a name for it: [From the quick start to your
other computers](docs/guides/operator.md#from-the-quick-start-to-your-other-computers). On Ubuntu,
the AppArmor profile lets whatever is at `~/.salsa/bin/salsa` use user namespaces: on a machine
you share, install Salsa as [the operator's guide](docs/guides/operator.md#the-release-binary)
says. To remove it all: stop it, `rm -rf ~/.salsa`, and on Ubuntu `sudo apparmor_parser -R
/etc/apparmor.d/salsa-quick-start` and `sudo rm` that file.

## Try it from a checkout

The local demo runs Salsa with three targets that are this machine: a shell, and one desktop
reached by VNC and by RDP. It needs Linux and [Nix](https://nixos.org/download/) with flakes
enabled, and no server, root or Docker:

```sh
git clone https://github.com/merameclabs/salsa.git && cd salsa
nix develop -c just demo-local
```

The first run builds Salsa, which takes a while. It then prints `Open https://127.0.0.1:8447`:
the app with no sign-in, you its admin, behind a certificate it made itself, which the browser
asks you to accept. Open `self-ssh` for a terminal, or `self-vnc` or `self-rdp` for the desktop.

For an agent, start it with `ANTHROPIC_API_KEY`, `OPENAI_API_KEY` or `GEMINI_API_KEY` in the
environment: the demo sets up the LLM provider from it. Then open a target, press Agent, and
type a task. With `--confirm` after `demo-local`, each of the agent's actions waits for your
Confirm. Ctrl-C stops all of it. The targets run as you, on this machine: [Directing
agents](docs/guides/agents.md#try-it-on-this-machine-the-local-demo) says what an agent there can
reach.

## Features

### Remote machines in the browser

- **SSH terminals**, with the gateway holding the terminal's state and syncing it to the browser,
  file upload and download, a screen reader mode, and sessions that others can join or watch.
- **VNC desktops**, through Salsa's own RFB client, tested with x11vnc, TigerVNC and macOS
  ([Desktops: VNC and RDP](docs/desktops.md) has what each host takes).
  Tight (its lossless forms, and Tight's JPEG on a LAN), ZRLE, Raw and CopyRect updates work, as do
  VeNCrypt's X.509 TLS, the server's cursor, a desktop sized to the browser's window where the
  server allows it, joining, resuming and recording; VeNCrypt's anonymous TLS and a HiDPI scale
  don't yet.
- **RDP desktops**, with NLA (Kerberos by default, NTLM by opt-in) against a pinned certificate,
  sound, HiDPI and resizing, keyboard layouts, and a clipboard for text, HTML and images under a
  per-target policy. Windows Server 2016 to 2025, GNOME Remote Desktop and xrdp open ([the
  tested hosts](docs/desktops.md#rdp-desktops)).
- **Computers with no inbound port** run the Salsa client, which connects out to Salsa.

### Identity, policy, recording and sandboxing

- **Sign-in** with OIDC or a passkey. Salsa keeps no passwords of its own, and roles decide who
  opens what.
- **Credentials stay in the gateway:** every SSH session logs in with a certificate made for it,
  and passwords live in a vault that never reaches the browser or an agent.
- **Recordings are encrypted and hash-chained.** They and the audit log are anchored every few
  seconds and can be witnessed off the gateway, so tampering shows.
- **Every process is sandboxed** to what it does, with seccomp and Landlock.

### Built to be embedded

- **Web components** (`<salsa-terminal>`, `<salsa-desktop>`, `<salsa-player>`, `<salsa-agent>`),
  a React example and an iframe put sessions, recordings and agents in another application's
  pages: [Embedding Salsa](docs/guides/embedding.md).
- **A task API:** your program starts a run, follows it, answers it and stops it, as the app
  does ([Directing agents](docs/guides/agents.md)).

## Documentation

The documentation site is <https://merameclabs.github.io/salsa/>. The guides, by who reads them:

| Guide | For |
|---|---|
| [Using Salsa](docs/guides/user.md) | A person using the app: signing in, sessions, recordings, and directing an agent and taking over from it |
| [Administering Salsa](docs/guides/admin.md) | The administrator, in the app: first run, people with roles, connections, live sessions, the audit log, agents' access and LLM providers |
| [Running Salsa](docs/guides/operator.md) | The operator: the container image, the release binary, a build from source, and the CLI |
| [Directing agents](docs/guides/agents.md) | Connecting Claude Code and other agents, confirmations, watching and taking over |
| [Embedding Salsa](docs/guides/embedding.md) | Salsa's parts in another web application |
| [Salsa in a homelab](docs/homelab.md) | Someone running Salsa at home or in a lab, for their own computers |

The reference, by topic: [desktops over VNC and RDP](docs/desktops.md), [agents' hosts, policy and
limits](docs/agent-reference.md), [recordings and the audit log](docs/recordings.md), and [the
server: embedding, video and sandboxes](docs/server-reference.md).

For how it is made: [the architecture](docs/PLAN.md) and [the design details](docs/design/).
[The reports](docs/reports/) hold the measurements, and [`VISION.md`](VISION.md) says what Salsa
is for.

## Status

Salsa is young, pre-1.0, and built breadth first: every item of [`VISION.md`](VISION.md)'s major
functionality works end to end, thin but real.

- **Releases** will be development builds, numbered `0.2.0-dev.N`; the first is not out yet.
  Until 1.0 the REST API, the configuration file and the stored state can change between them, and
  no upgrade path is promised: read a release's notes before you move to it.
- **Platforms:** the server runs on Linux, arm64 or amd64 (with AVX2), as a container or as a
  binary for glibc 2.39 or newer. The app runs in a current Chrome, Edge or Firefox, or Safari 26
  or later; [the browser matrix](docs/reports/browser-matrix.md) says what has been tried in which
  browser.
- **Safari** (and every browser on iOS and iPadOS) uses WSS alone, and decodes AV1 only on a
  device with a hardware AV1 decoder (Apple's M3 and later, iPhone 15 Pro and later). Elsewhere
  it gets a VNC desktop's exact pixels and an RDP desktop as passthrough: a VP9 fallback isn't
  built.
- **Thin today:** the vault's files aren't encrypted at rest, and recordings aren't uploaded or
  deleted by Salsa, so their spool grows.

## Development

Everything runs inside a Nix dev shell that pins the toolchain. You need Nix with flakes enabled.

```sh
nix develop      # or `direnv allow`, once
just dev         # build the web client and run `salsa serve --dev` on https://127.0.0.1:8443
just check       # formatting, clippy with -D warnings, the TypeScript typecheck
just test        # the Rust tests and the web unit tests
just gate        # the gate: every check your change affects
```

[Developing Salsa](docs/development.md) has the dev shell, the checks, the layout and the rules
the repository holds; [Development recipes](docs/dev-recipes.md) has every `just dev-*` recipe;
[Contributing](CONTRIBUTING.md) says how to propose a change, and how contributions are licensed.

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

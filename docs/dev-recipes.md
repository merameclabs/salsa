# Development recipes

What each `just` recipe that runs Salsa from a checkout starts, who you are in it, and the
settings it takes. [Developing Salsa](development.md) covers the dev shell, the checks, the layout
and the rules; this page is for when you want a running server to try a change on.

What Salsa itself does (targets, sign-in, recordings, agents, policy) is in
[the guides](guides/README.md), not here.

## Which recipe

Run them in the dev shell (`nix develop`). Each builds what it needs, prints the URL to open and
the state directory it uses, and stops everything it started on Ctrl-C.

| Recipe | You get | Sign-in | URL |
|---|---|---|---|
| [`just dev`](#just-dev) | The server alone, no targets | None | <https://127.0.0.1:8443> |
| [`just dev-ssh`](#just-dev-ssh) | The server with throwaway SSH, VNC and RDP targets | None | <https://127.0.0.1:8443> |
| [`just dev-embed`](#just-dev-embed) | `dev-ssh`, and the embed kit's example hosts | None | <https://127.0.0.1:8443> |
| [`just dev-login`](#just-dev-login) | Login mode: a test identity provider, users with roles | `alice@example.test` and others | <https://localhost:8444> |
| [`just dev-lan`](#just-dev-lan) | Login mode on every interface, its own certificate, passkeys | `alice@example.test` | `https://salsa.test:8445` |
| [`just dev-cluster`](#just-dev-cluster) | Several nodes on one store, behind a front | As `dev-ssh` or `dev-login` | Port 8448 (`--login`: 8449) |
| [`just demo`](#just-demo) | The release binary in login mode, with one target of each kind | `alice@example.test` | <https://localhost:8446> |
| [`just demo-local`](#just-demo-local) | The release binary with this machine as its targets, for an agent | None | <https://127.0.0.1:8447> |

The servers use a self-signed certificate: accept it in the browser the first time. Without
sign-in (`salsa serve --dev`) the browser is the dev user, an admin, every target is yours, and
the server listens on loopback only.

Every test user's password is `password`.

## `just dev`

Builds the web client and runs `salsa serve --dev`. The root opens the app at `/app/`. There are
no targets until you add one with `salsa target add`, with `SALSA_STATE_DIR` set to the directory
the recipe prints.

State is kept in `${XDG_STATE_HOME:-~/.local/state}/salsa` across runs, the certificate with it.

`SALSA_DEV_WEBTRANSPORT=off` serves WSS alone; `blackhole` binds the UDP port and never reads it,
as a firewall that drops UDP would. The dev-ssh family takes it too.

## `just dev-ssh`

`dev`, with test hosts started beside it and listed as targets. This is the one to use for most
work on terminals, desktops and agents.

| Target | What it is |
|---|---|
| `dev-ssh` | A throwaway OpenSSH `sshd` that trusts only Salsa's user CA: a shell as you |
| `prod-ssh` | The same sshd, tagged `prod`: the built-in agent policy holds an agent's actions there for your confirmation |
| `dev-vnc`, `dev-vnc-tiger`, `dev-vnc-x509` | VNC desktops with an xterm: x11vnc, TigerVNC, and TigerVNC over VeNCrypt's X.509 TLS |
| `dev-rdp` | An RDP desktop (FreeRDP's shadow server) that logs in with Kerberos, plays sound and follows the window's size |
| `dev-rdp-you` | The same desktop, asking whoever opens it for an account |
| `dev-rdp-progressive`, `dev-rdp-avc` | RDP desktops that send RemoteFX Progressive and AVC, as Windows hosts do; NTLM |
| `dev-ssh-ws`, `dev-vnc-ws` | The sshd and a VNC desktop reached over WebSocket, behind an HTTPS front that wants a token |

Their passwords are random, kept in the vault, and never printed. The recipe prints each host's
port, directory and log. [`tools/harness/README.md`](../tools/harness/README.md), "The test
hosts", says what each accepts and how to add a target of your own that works on them.

`just dev-restart` restarts the server alone on the same state, with the test hosts kept
(`--kill` ends it with SIGKILL, as a crash would; `--bin DIR` starts `DIR/salsa` instead, for a
before-and-after comparison).

### Settings

Set them in the recipe's environment: `SALSA_DEV_TAGS=prod just dev-ssh`. The comment above each
recipe in the `justfile` is the full reference; a recipe refuses a value it doesn't know before
it builds anything.

| Setting | What it does |
|---|---|
| `SALSA_DEV_TOML=FILE` | Merges FILE into the config the recipe writes: any setting of the server's |
| `SALSA_DEV_SERVE_ARGS='…'` | Adds words to `salsa serve`'s command line |
| `SALSA_DEV_STORE=postgres` | Runs the store on a throwaway Postgres instead of `salsa.db` (`postgres-tls`: over TLS) |
| `SALSA_DEV_TAGS=TAG[,TAG…]` | Tags `dev-ssh` and the desktops; with `prod`, an agent's actions there wait for your confirmation |
| `SALSA_DEV_LIMITS=KEY=N[,…]` | Writes `[limits]`: each agent's `calls_per_minute`, `sessions`, `jobs` |
| `SALSA_DEV_BUDGET=KEY=N[,…]` | Writes `[budget]`: the server's `desktops` and `encode_units` |
| `SALSA_DEV_CGROUPS=CLASS.KEY=N[,…]` | Writes `[cgroups.terminal]` and `[cgroups.agent]`: `memory_max_mib`, `pids_max`, `cpu_percent` |
| `SALSA_DEV_CGROUP=1` | Runs the server in a new delegated cgroup, so that each session's process gets its class's limits |
| `SALSA_DEV_RECORDING=fail_closed` | `[recording] mode`; `SALSA_DEV_RECORDING_INPUT=1` records what is typed, `SALSA_DEV_FREEZE_AFTER_S=N` sets the lag at which input freezes |
| `SALSA_DEV_WITNESS_URL=URL` | Adds a webhook witness for anchors (`SALSA_DEV_WITNESS_CA=FILE` for its CA), beside the file witness that is always there |
| `SALSA_DEV_CLIPBOARD=both\|to-remote\|from-remote\|off` | The desktops' clipboard policy (default `both`) |
| `SALSA_DEV_OSC52=allow-write` | Lets a program in a terminal write the clipboard |
| `SALSA_DEV_AUTH=1` | Adds `dev-otp` (a one-time code and a PIN after the certificate, printed) and `dev-password` (a vault password) |
| `SALSA_DEV_SUDO=PATH` | Makes PATH `dev-ssh`'s sudo, with the vault secret `dev-sudo` (`SALSA_DEV_SUDO_SECRET` is its value) |
| `SALSA_DEV_HOST_CA=1` | `dev-ssh` trusts the sshd's host CA instead of its pinned key |
| `SALSA_DEV_WRONG_HOST=1` | Adds `wrong-host`, whose certificates the sshd refuses |
| `SALSA_DEV_DENIED_TARGETS=1` | Adds `metadata` and `salsa-self`, two addresses the dialer refuses |
| `SALSA_DEV_RDP_CLASS=lean\|full` | The RDP targets' session class: `lean` relays the host's graphics with no decode or encode on the server |
| `SALSA_DEV_RDP_RESET=0` | Runs the stock FreeRDP server: no Kerberos, sound or resize, and NTLM for `dev-rdp` |
| `SALSA_DEV_RDP_EPOCHS=off\|in-channel`, `SALSA_DEV_RDP_PROFILE=video\|text`, `SALSA_DEV_RDP_AVC=420\|444`, `SALSA_DEV_RDP_AAC=1` | What the RDP test hosts offer and how Salsa switches between ways of sending a desktop |
| `SALSA_DEV_GPU=software\|nvenc` | Writes `[gpu]`: the GPU encode broker (`software` is its stand-in; `nvenc` needs an NVIDIA GPU) |
| `SALSA_DEV_H264=1` | Builds and runs Salsa with its own H.264, a cargo feature that no shipped build has |
| `SALSA_DEV_PUSH_SERVICE=URL`, `SALSA_DEV_TEAMS=URL` (with `SALSA_DEV_TEAMS_SECRET=FILE`), `SALSA_DEV_SMTP=HOST:PORT` | Point notifications at the harness's stand-ins for Web Push, a Teams bot and (login mode) SMTP |

## `just dev-embed`

`dev-ssh` with the embed kit's three example hosts (`web/examples/`) running against it: the
plain example on <http://localhost:8453>, the React example on `:8454` and the iframe example's
site on `:8463`. The server's `[embed]` table lists their origins. It takes `dev-ssh`'s settings
and uses its state directory, and `just dev-restart` works on it. One more origin,
<http://localhost:8473>, is listed with nothing on it: `tools/harness/embed-page DIR` serves a
page of your own there. [Embedding Salsa](guides/embedding.md) is the guide.

## `just dev-login`

Login mode, as a deployment runs: `salsa serve` without `--dev`, a test OIDC provider (Dex) and a
throwaway sshd. Click **Continue with single sign-on**:

| User | Roles | What they see |
|---|---|---|
| `alice@example.test` | `ops` | `dev-ssh`, and `prod-ssh` (tagged `prod`) |
| `bob@example.test` | `lab` | `lab-ssh` |
| `carol@example.test` | `audit` | No target; every recording |
| `frank@example.test` | `admin` | No target; the admin's pages |

Each run starts from a fresh store in `~/.local/state/salsa-login`; `SALSA_DEV_KEEP_DB=1` keeps
the last run's users, grants and sessions. It takes `SALSA_DEV_TOML`, `SALSA_DEV_SERVE_ARGS`,
`SALSA_DEV_STORE` and the notification settings. There is no `dev-restart` for it: stop it and
start it again.

## `just dev-lan`

Login mode beyond loopback, for trying Salsa from another device and for passkeys: `salsa serve`
on `0.0.0.0:8445` as `https://salsa.test:8445`, with a certificate for `salsa.test` from a test
CA. The recipe prints this machine's LAN address (`SALSA_LAN_ADDR` overrides it) and the CA's
file: map `salsa.test` to the address in `/etc/hosts` on the device you browse from, and trust
the CA there.

Sign in as `alice@example.test`; her targets are `dev-ssh` and `salsa-self` (the server's own
address, which the dialer refuses). Signed in, **Add a passkey** registers one; signed out,
**Use a passkey** uses it. The test identity provider listens on loopback only, so
another device signs in with a passkey or not at all. [`homelab.md`](homelab.md) describes the
same setup for real use.

## `just dev-cluster`

Two nodes (`just dev-cluster 3`: up to nine) of one instance, on one store, behind a front that
sends each new connection to the next node in turn, as a load balancer does. `--login` makes it
`dev-login`'s setup, with the front at <https://localhost:8449>; without it, `dev-ssh`'s, with
the front on port 8448. `--urls` gives each node a URL of its own, which a session's page then
uses directly.

It prints each node's URL and state directory. `salsa node list --state-dir DIR` lists the nodes,
and `just dev-restart --node I` restarts one. WebTransport is off unless `SALSA_DEV_WEBTRANSPORT`
turns it on, since the front carries TCP alone.

## `just demo`

The release binary (`just release` first, which it does) in login mode from an empty state
directory, with `dev-ssh`, `prod-ssh`, `dev-vnc` and `dev-rdp`. Sign in as `alice@example.test`.
`just demo-first-run` is the same with nobody granted a role: the first-run link the server
prints makes the first admin in the app.

## `just demo-local`

An agent using this machine, with no cloud account, root or Docker, on a machine with or without
a screen.

```sh
just demo-local              # self-ssh, self-vnc and self-rdp; Ctrl-C stops everything
just demo-local --confirm    # the same, with each of an agent's actions held for your Confirm
```

It builds the release binary and serves it with no sign-in and three targets that are this
machine: `self-ssh`, a shell as you, and `self-vnc` and `self-rdp`, one desktop of the demo's own
(never your screen) with a window manager, a terminal and a browser, reached two ways.

**What an agent there can reach.** The targets run as you, so your files and your network are
within its reach. They start in a home directory of the demo's own with none of your environment
variables, and listen on `127.0.0.1` alone. `--confirm` tags the three `prod`, so the built-in
policy holds an agent's commands, file writes, clicks and keys until you click Confirm in the
app.

**Giving an agent a task.** Click Agent on a target. The demo sets up a model provider from each
key it finds; with none, set one up in the app under Agents, Model providers. It reads
`ANTHROPIC_API_KEY`, `OPENAI_API_KEY` and `GEMINI_API_KEY` from its environment, or from
`${XDG_CONFIG_HOME:-~/.config}/salsa/providers.env`, which must be readable by you alone:

```sh
mkdir -p ~/.config/salsa && touch ~/.config/salsa/providers.env && chmod 600 ~/.config/salsa/providers.env
echo 'ANTHROPIC_API_KEY=sk-ant-…' >>~/.config/salsa/providers.env
```

Beside each key, `PREFIX_BASE_URL` names a gateway, `PREFIX_MODEL` a model (the defaults are
`claude-opus-5-5`, `gpt-6.2-sol` and `gemini-3.8-flash`) and `PREFIX_CA_FILE` a private CA. The
key goes to Salsa's vault on stdin: it is never in the targets' environment, an argument, a log
or the output, and the demo prints where each key came from, never the key.

**From another computer,** run the `ssh -N -L 8447:127.0.0.1:8447 …` line the demo prints there,
and open its link.

Its state is in `~/.local/state/salsa-demo-local`, emptied at each start. A second run while one
is going says so and leaves the first alone. [The agents' guide](guides/agents.md) continues from
here: connecting Claude Code and other MCP hosts.

## Builds

| Recipe | What it makes |
|---|---|
| `just release` | `target/release/salsa`: one file, with the web client built in |
| `just bundle` | The quick start's tarball and script, in `target/quick-start/` |
| `just image` | The container image, as `target/image/salsa-VERSION-linux-ARCH.tar.gz` for `docker load` |
| `just client-windows`, `just client-downloads DIR` | The Salsa client for Windows, and the downloads a server offers |
| `just packages` | The npm packages and the Python SDK's wheel, in `target/packages/` |

The operator's guide, [Build from source](guides/operator.md#build-from-source), says how to
deploy what these make.

## Ports and state

| Recipe | Port | State directory under `${XDG_STATE_HOME:-~/.local/state}/` |
|---|---|---|
| `dev`, `dev-ssh`, `dev-embed` | 8443 | `salsa` |
| `dev-login` | 8444 (Dex on 5556) | `salsa-login` |
| `dev-lan` | 8445 (Dex on 5557) | `salsa-lan` |
| `demo`, `demo-first-run` | 8446 | `salsa-demo` |
| `demo-local` | 8447 | `salsa-demo-local` |
| `dev-cluster` | Front 8448, nodes 8443 and 8482 up; `--login`: front 8449, nodes 8444 and 8492 up | `salsa` and `salsa-nodeI`; `salsa-login` and `salsa-login-nodeI` |
| `dev-embed`'s example hosts | 8453, 8454, 8463, and 8473 for a page of your own | |

To run a second checkout beside the first, set `SALSA_SLOT=N` in it: every port moves 100 × N up
and every state directory gets a `-slotN` suffix.

The `salsa` CLI reaches a running recipe's server through its state directory:
`SALSA_STATE_DIR=~/.local/state/salsa target/debug/salsa target list`.

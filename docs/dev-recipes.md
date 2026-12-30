# Development recipes

The reference for running Salsa from a checkout: what each `just dev-*` recipe starts, every
`SALSA_DEV_*` setting it reads, and what the server it runs does, topic by topic.
[Developing Salsa](development.md) is the contributor's guide (the dev shell, the checks, the
layout, the rules), and [`CONTRIBUTING.md`](../CONTRIBUTING.md) says how to propose a change.

## The dev shell

Everything runs inside a Nix dev shell that pins the toolchain: Rust 1.99.1, Node 24, Playwright
and its browsers, cargo-nextest, cargo-deny and the rest. You need Nix with flakes enabled, and
optionally [direnv](https://direnv.net/).

Run `direnv allow` once in the repository, and direnv enters the shell whenever you `cd` in. Or
run `nix develop` by hand. The first time takes a few minutes, because it downloads the Rust
toolchain.

## Running Salsa

`just dev` builds the web client and starts `salsa serve --dev` on
<https://127.0.0.1:8443>. Open the URL it prints, then accept the self-signed certificate.
The server's root opens Salsa's web application, the app, at `/app/`: its home lists the
targets. It connects when you open one, and the session's details then say
`Transport: WebTransport`. It uses WebTransport (QUIC, on UDP port 8443) where that gets
through, and WSS otherwise. The certificate is kept under
`$XDG_STATE_HOME/salsa/tls/` (usually `~/.local/state/salsa/tls/`) and reused across
restarts until it nears its end: it is valid 397 days, and a start within 30 days of that
makes a new one, which you accept again.

## The recipes, and what the server does

- `just dev-ssh` does the same with a terminal target: it starts a throwaway OpenSSH
  `sshd` on a free port (`salsa-dev testenv sshd`) that trusts only Salsa's user CA, and
  configures it as `dev-ssh`. Click `dev-ssh` in the app for a shell. It prints the sshd's
  directory, its log, and the file where it records each session's certificate (read one
  with `ssh-keygen -L -f -`). `SALSA_DEV_HOST_CA=1` makes `dev-ssh` trust the sshd's host
  CA instead of its pin, and `SALSA_DEV_WRONG_HOST=1` adds `wrong-host`, whose certificates
  the sshd refuses. `SALSA_DEV_AUTH=1` also starts a russh test server
  (`salsa-dev testenv authsshd`) with two targets: `dev-otp`, which asks for a one-time code
  and a PIN after the certificate (the recipe prints them), and `dev-password`, which logs in
  with the vault's `dev-password`. `SALSA_DEV_SUDO=PATH` makes PATH `dev-ssh`'s sudo, with the
  vault's `dev-sudo`. `SALSA_DEV_TAGS=TAG[,TAG…]` gives `dev-ssh` those tags: with `prod`,
  the agent policy holds the dev agent's commands there until you confirm them in the app's
  Inbox. A second target on the same sshd, `prod-ssh`, is always tagged `prod`: what the tag
  does shows there, beside `dev-ssh` without it.
  It also serves a desktop, `dev-vnc`: Xvfb with an xterm, served by x11vnc with VNC
  authentication (`salsa-dev testenv vnc`), whose random 8-character password is the vault's
  `dev-vnc-password`; the recipe prints the display and the port. Click `dev-vnc` for the
  desktop in the page.
  And an RDP desktop, `dev-rdp`: an X desktop with an xterm, shared by FreeRDP's shadow server
  with NLA (`salsa-dev testenv rdp`), for the user `salsa` with the vault's random
  `dev-rdp-password`, pinned to the testenv's certificate. A second one,
  `dev-rdp-progressive`, sends RemoteFX Progressive, as Windows does for images.
  `SALSA_DEV_CLIPBOARD=both|to-remote|from-remote|off` is the desktops' clipboard
  policy (the default is `both`).
  `SALSA_DEV_LIMITS=KEY=N[,KEY=N…]` writes a `[limits]` table, such as
  `calls_per_minute=6,sessions=2`, and prints `limits: …`.
  `SALSA_DEV_CGROUPS=CLASS.KEY=N[,CLASS.KEY=N…]` writes `[cgroups.CLASS]` tables, such as
  `terminal.cpu_percent=20`, and prints `cgroups: …`; `SALSA_DEV_CGROUP=1` starts
  `salsa serve` alone in a new cgroup under the nearest writable ancestor of your shell's
  cgroup that delegates `memory` and `pids` (preferring one with `cpu`), prints `cgroup: DIR`,
  and removes DIR when the server stops: each session's adapter then gets a cgroup with its
  class's limits. Its sessions are recorded in `~/.local/state/salsa/spool/`:
  `SALSA_DEV_RECORDING=fail_closed`, `SALSA_DEV_RECORDING_INPUT=1` and
  `SALSA_DEV_FREEZE_AFTER_S=N` set `[recording]`'s `mode`, `input` and `freeze_after_s`.
  Its anchors go to a file witness, `local-file`, at
  `~/.local/state/salsa-witness/anchors.jsonl` (it prints the `salsa anchor verify
  --witness` command), and `SALSA_DEV_WITNESS_URL=URL` (with `SALSA_DEV_WITNESS_CA=FILE`)
  adds a webhook witness. Ctrl-C stops them all.
- `just dev-login` runs login mode at <https://localhost:8444>: a throwaway sshd, a test
  OIDC provider (Dex, `salsa-dev testenv idp`) and `salsa serve` without `--dev`. Click
  `Sign in` and use `alice@example.test` (who may use `dev-ssh`, and `prod-ssh`, tagged
  `prod`, where the agent policy holds agents' commands for her confirmation), `bob@example.test`
  (`lab-ssh`), `carol@example.test` (no target, but the role `audit`, the server's
  `[recording] auditor_role`: every recording) or `frank@example.test` (no target, but the
  role `admin`: the admin's pages), each with the password `password`.
  Its state directory is `${XDG_STATE_HOME:-~/.local/state}/salsa-login`, and each run
  starts from a fresh inventory, audit log and anchors (its file witness,
  `salsa-login-witness/anchors.jsonl`, starts again too). Ctrl-C stops everything.
- `just dev-lan` runs login mode beyond loopback: `salsa serve` on `0.0.0.0:8445` as
  <https://salsa.test:8445>, with a certificate for `salsa.test` from a test CA (`[tls]`). It
  prints the box's LAN address (`$SALSA_LAN_ADDR`, else the default route's): map
  `salsa.test` to it in `/etc/hosts` (or the harness's `browser start --resolve`), and trust
  the CA file it prints. Its targets are `dev-ssh` and `salsa-self`, the box's own address
  on Salsa's port, which the dialer refuses. Signed in, `Add a passkey` registers one;
  signed out, `Sign in with a passkey` uses it alone. Ctrl-C stops everything.
- `just release` builds the web client, then the release binary with it built in,
  `target/release/salsa`, which `just image` makes the container image of and `just bundle` the
  release tarball of ([Build from source](guides/operator.md#build-from-source)).
- `just demo` serves the vision demo on that release binary at <https://localhost:8446>, in
  login mode from a fresh state directory, with an SSH, a VNC and an RDP target and a
  registered agent app: sign in as alice@example.test with the password `password`.
- **`just demo-local`** is the local demo of computer use: an agent on this machine, with
  nothing in AWS, no root and no Docker, on a machine with or without a screen of its own.

  ```sh
  just demo-local              # self-ssh, self-vnc and self-rdp; Ctrl-C stops everything
  just demo-local --confirm    # the same, with each of an agent's actions held for your Confirm
  ```

  It builds the release binary, then serves Salsa at <https://127.0.0.1:8447> with no
  sign-in (you are its admin) and three targets that are this machine: `self-ssh`, a shell
  as you through a throwaway sshd that trusts only the demo; and `self-vnc` and `self-rdp`,
  one desktop of the demo's own reached two ways (never your screen), with a window manager,
  a terminal and a browser. The lines it prints before the `Open` line say what an agent
  there can reach: the targets run as you, so your files and your network are within its
  reach; they start in a home of their own (in the demo's directory) with none of your
  environment's variables, and listen on 127.0.0.1 alone. `--confirm` tags the three `prod`,
  so the built-in policy holds an agent's commands, file writes, clicks and keys until you
  click Confirm in the app. To give an agent a task, click Agent on a target: the
  demo sets up its LLM provider from your key, if it finds one, and else you set one up
  under Agents, LLM providers. From another computer, run the
  `ssh -N -L 8447:127.0.0.1:8447 …` line it prints there, and open the link. Its directory
  is `${XDG_STATE_HOME:-~/.local/state}/salsa-demo-local`, emptied at each start; a second
  run while one is going says so and leaves the first alone. Its window manager is built
  once from the flake's nixpkgs and kept by a link in
  `${XDG_CACHE_HOME:-~/.cache}/salsa-demo-local` (delete that to let `nix-collect-garbage`
  take it).

  **Where keys go.** Your Anthropic key as `ANTHROPIC_API_KEY`, in the environment of
  `just demo-local` or as a line `ANTHROPIC_API_KEY=…` in
  `${XDG_CONFIG_HOME:-~/.config}/salsa/providers.env`, a file yours alone (`chmod 600`: one
  others may read is refused, by name, and the demo starts without it). Beside it,
  `ANTHROPIC_BASE_URL` (a gateway; else `https://api.anthropic.com`) and `ANTHROPIC_MODEL`
  (else `claude-opus-5-5`), and `ANTHROPIC_CA_FILE`, a PEM file of the CA that signed a
  gateway's certificate, when a private one did (a bundle such as `$SSL_CERT_FILE` works:
  what the web PKI already trusts is left out); the environment wins over the file, variable by variable. The
  file's lines are read as a shell reads them (`export`, quotes, a `# comment` after the
  value, which isn't part of it); a line it can't read is left out and named by its number.

  ```sh
  mkdir -p ~/.config/salsa && touch ~/.config/salsa/providers.env && chmod 600 ~/.config/salsa/providers.env
  echo 'ANTHROPIC_API_KEY=sk-ant-…' >>~/.config/salsa/providers.env
  ```

  At each start the demo sets up the provider `anthropic` from it, before the link, and prints
  a line with its model, its base URL and where its key came from (never the key), so Agent on
  a target starts on it. The key reaches the vault on stdin, and isn't in the targets' or
  Salsa's environment, an argument, a log or the output. `OPENAI_API_KEY` (with
  `OPENAI_BASE_URL`, else `https://api.openai.com/v1`, and `OPENAI_MODEL`, else `gpt-6.2-sol`)
  becomes the provider `openai` alike, and `GEMINI_API_KEY` (with `GEMINI_BASE_URL`, else
  `https://generativelanguage.googleapis.com`, and `GEMINI_MODEL`, else `gemini-3.8-flash`)
  the provider `gemini`; with several keys, each is set up, and the agent panel offers each. A key the vendor refuses doesn't stop the start: the run that uses
  it fails with the vendor's reason.
- Targets live in the inventory, `salsa.db` in the state directory. Only `--dev` reads
  `[[target]]` tables from `salsa serve --dev --config salsa.toml` (`name`, `kind = "ssh"`,
  `host`, `port`, `user`, and either `host_key_sha256`, the host key's pin as
  `ssh-keygen -lf` prints it, or `host_ca`, a host CA's public key line; or `kind = "vnc"`
  with `host`, `port` and an optional `password_ref`; or `kind = "rdp"` with `host`, `port`,
  `user`, `password_ref` and `cert_sha256`), and they
  provision the inventory at startup. A target holds no key: `private_key_file` is refused.
  See `crates/salsa-config/src/config.rs`.
- **`salsa target`** manages the inventory: `salsa target add NAME --host HOST --port PORT
  --user USER (--host-key SHA256:… | --host-ca FILE) [--role ROLE]… [--tag TAG]…`, or for
  a VNC desktop `salsa target add NAME --kind vnc --host HOST --port PORT
  [--password-ref NAME] [--role ROLE]… [--tag TAG]…`, or for an RDP desktop `salsa target
  add NAME --kind rdp --host HOST --port PORT --user USER --password-ref NAME --cert-sha256
  HEX --realm REALM --kdc URL [--role ROLE]… [--tag TAG]…` (`--auth ntlm` in place of the
  realm and KDC for an NTLM host)
  (`--replace` changes one, its roles and tags included), `salsa target remove NAME` and
  `salsa target list [--json]`, which shows each target's principal, roles and tags. A tag,
  such as `prod`, is what the agent policy reads (below): `^[a-z0-9][a-z0-9-]{0,62}$`, at most
  16; `--dev`'s `[[target]]` tables take `tags = ["prod"]`. `--host-ca FILE` (or `-` for stdin) holds the host CA's public key:
  the host presents a host certificate it signed, whose principals must include `--host`.
  A user may use a target that has one of their roles; a target with no roles is no one's,
  outside `--dev`.
- **Targets and certificates:** every session logs in with an SSH certificate made for it.
  The session's adapter makes an Ed25519 key that never leaves its memory, and the keys
  process (`salsa keys`, the only process that holds Salsa's SSH user CA) certifies it for
  one principal, `TARGET/USER`. `salsa ca show` prints the CA (and makes it, in
  `<state>/keys/`, on first use). On each host, put that line in the file `sshd_config`'s
  `TrustedUserCAKeys` names, and list the principal `salsa target list` shows for the target
  in its `AuthorizedPrincipalsFile` (`TARGET/USER`, one per line). Certificates last
  `[ssh] cert_ttl_s` seconds (6–3600, default 3600) and renew at a third of their life.
  Terminal sessions get `permit-pty`, agent sessions no extension, and neither may forward.
  See [`homelab.md`](homelab.md) for a host's setup.
- **VNC desktops**: a `vnc` target opens its desktop in the page, through Salsa's
  own RFB client (3.8, 3.7 and 3.3), with no authentication, VNC authentication,
  Apple Remote Desktop's (a Mac's Screen Sharing, with `--user`), or VeNCrypt's X.509 TLS
  pinned to the server's certificate (`--cert-sha256`) or checked by its CA (`--cert-ca`). Its password is a vault
  secret (`--password-ref`); VNC authentication uses only its first 8 bytes, and Apple's takes
  the Mac account's password as it is, however short. Tight's lossless forms (a person's
  sessions; an agent's stay on ZRLE), and on a LAN Tight's JPEG passed to the page as the
  server made it, ZRLE, Raw and CopyRect updates, the server's cursor and resizes, keys, the
  mouse, join, resume and recording (JSONL export, and playback in the page) work, with
  x11vnc, TigerVNC and macOS; VeNCrypt's anonymous TLS, resizing from the browser and scaling
  don't yet. Without VeNCrypt the gateway → target leg is
  unencrypted, with DES authentication: keep it on a network you trust. See
  [`homelab.md`](homelab.md)'s "VNC desktops".
- **RDP desktops** work too: an `rdp` target (`salsa target add NAME --kind
  rdp --host HOST --port 3389 --user USER --password-ref NAME --cert-sha256 HEX --realm REALM
  --kdc URL`) logs in with NLA, Kerberos by default and NTLM only by opt-in (`--auth ntlm`),
  once the server's TLS certificate matches its pin.
  Salsa relays and decodes what Windows sends under its profile: ClearCodec,
  Progressive, Planar and Uncompressed, fills, copies and the bitmap cache. Windows Server
  2016 to 2025 open ([the RDP interop report](reports/m2.md)); `salsa rdp probe NAME` checks a
  host before users meet it, and writes a
  readiness report and a PNG of its desktop. See [`homelab.md`](homelab.md)'s "RDP
  desktops".
- **The keyboard and the clipboard** work on both: composed text (an IME, an emoji
  picker, dead keys) reaches a desktop; an RDP desktop whose layout isn't known is typed in
  translated mode, so any local keyboard types what its keys say (a layout chosen in
  Preferences sends scancodes); the session's menu
  sends Ctrl+Alt+Del, Win and Alt+Tab, and Ctrl+Alt+Shift+Enter gives the keyboard back to the
  page. The clipboard carries text both ways, and on RDP HTML and images (sanitized and
  bounded in the gateway's RDP process), by a per-target policy (`salsa target add --clipboard
  both|to-remote|from-remote|off --clipboard-max-bytes N --clipboard-formats text-html-image`),
  and each transfer is an audit entry with its formats that never holds the content. See [`homelab.md`](homelab.md)'s
  "Keyboard and clipboard".
- **Keyboard layouts and full screen**: an RDP desktop connects with your keyboard's
  layout (detected in Chrome and Edge, or chosen in Preferences' Keyboard layout: eight
  layouts, Japanese JIS among them) and is typed as physical keys, or in translated mode where
  no layout is known; the lock keys are synchronized; AltGr works on Windows browsers; Cmd can
  go as Ctrl (on by default on a Mac). The toolbar's Full screen locks the keyboard, so Alt+Tab,
  the Windows key, Esc and Ctrl+W reach the desktop, and the session menu's Paste from this
  computer pastes where the browser's chord can't.
- **Sound**: an RDP desktop's sound plays in the browser, as Opus, over WebTransport
  datagrams with a copy of each frame before (or over the WebSocket), with Mute sound in the
  session's menu, and Preferences' Sound in new desktops. Pointer motion rides datagrams too, so a lost packet holds up no click or key.
  See [`homelab.md`](homelab.md)'s "Sound".
- **HiDPI and resizing**: an RDP desktop is asked for at the panel's size in device
  pixels, with the screen's scale (Windows draws at 200% on a Mac's screen), shown one device
  pixel a pixel, and follows the window and full screen through RDP's Display Control channel.
  See [`homelab.md`](homelab.md)'s "Display size and HiDPI".
- **Desktops reach the browser as AV1 video**, a VNC desktop by default and an RDP one
  where the browser can't take passthrough or with `?egress=v`: two sandboxed
  processes per session, `salsa frame` and `salsa encode`, turn the desktop into video that the
  browser decodes with WebCodecs; `?egress=rects` gives the lossless rectangles instead. See
  [`homelab.md`](homelab.md)'s "Video (V)".
- **The vault** holds the secrets sessions use: sudo passwords and targets' login passwords.
  `salsa secret set NAME --target TARGET [--target TARGET]… [--replace] [--typeable]` reads the value from
  stdin, and only from there (typed with echo off at a terminal; 8–1024 bytes of UTF-8, with
  no NUL, CR or LF, or from 1 byte for vnc and rdp targets alone), `salsa secret list [--json]` shows names, targets and when each was set,
  never a value, and `salsa secret remove NAME` deletes one. A secret is sent only to the
  targets it is bound to. The vault is `<state>/keys/vault/`, one file per secret (0600, in
  the 0700 `keys/`, beside the CA's key), and only the keys process reads it: back `keys/`
  up, and keep it private. The files aren't encrypted at rest yet. A change reaches the next
  session, and a sudo job reads its secret when it starts. The earlier dev secret file,
  `[secrets]`, is gone: `salsa serve` refuses it. A secret set `--typeable` is one an agent's
  desktop act may type into a field once a person confirms it (`type_secret`), each value once;
  `salsa secret list` shows it `typed` until it has a new value. See
  [`homelab.md`](homelab.md)'s "`type_secret`".
- **Passwords:** a target names its account's password with `password_ref = "NAME"` in
  `--dev`'s `[[target]]` tables, or `salsa target add … --password-ref NAME`: a vault secret
  bound to it. Sessions try the certificate first, then the password when the target asks for
  one. It reaches only the session's adapter, never the browser, an agent or a log.
- **One-time codes:** a target that asks questions after the certificate (keyboard-interactive,
  such as OpenSSH's `AuthenticationMethods publickey,keyboard-interactive`) shows them in a
  dialog in the browser, the target's text set as text, masked where the target says so. The
  answers go back to the target and are never logged. A prompt waits `[ssh]
  prompt_timeout_s` seconds (5–600, default 60) for its answer, then the session fails with
  `auth_timeout`; a wrong answer is `auth_failed`. Agent sessions never answer prompts: such a
  target refuses them with `auth_failed`, naming keyboard-interactive.
- **Recordings:** every terminal session is recorded at its source, its adapter, into the
  state directory's `spool/` (0700): one file per session, `ID.rec` (0600), named by the
  session's id. A recording holds the output the target sent, before the browser's view is
  made from it, the session's resizes, the lines a slow viewer skipped, and its start and
  end; with `[recording] input = true`, also what the controller typed, redacting input the
  target didn't echo (a password at a no-echo prompt). It is sealed in segments with
  AES-256-GCM under a key made for that recording, which the keys process wraps with the
  **recording key**, `<state>/keys/recording.key`: back `keys/` up with the spool, or no
  recording can be read. Segments are hash-chained and fdatasync'd as they are written.
  `[recording]` sets the policy, in both modes:

  ```toml
  [recording]
  mode = "best_effort"      # or "fail_closed": input freezes at freeze_after_s of spool lag,
                            # and the session ends at twice that
  input = false             # record what the controller types, redacting what isn't echoed
  freeze_after_s = 30       # 5–300: fail_closed freezes input at 30 s, and ends at 60 s
  auditor_role = "auditor"  # login mode: users with this role may play every recording
  agent_rate = "paced"      # or "full_rate": an agent's RDP desktop no one watches records
                            # about 2 frames a second outside its calls; full_rate under
                            # fail_closed unless set
  ```

  Redaction is a heuristic: typed text counts as echoed when the output that follows holds
  its characters in order (after an Enter, only when they come next, before a new line). A key's
  release, which the kitty keyboard protocol reports, follows its press. The
  page lists the recordings you may play (yours, or every one for an auditor; every one in
  `--dev`), and `Play` opens a player with speed, seeking and a download of the asciicast v2
  file. `salsa recording list [--json]`, `salsa recording
  verify ID [--json]` and `salsa recording export ID [--format cast|jsonl]` read the spool
  on the gateway, while `salsa serve` runs or not. `verify` catches a changed, removed,
  reordered or added segment, and a changed header; once a recording's segments are
  anchored (below), it also catches the recording cut at a segment boundary, or rewritten
  by someone who holds `keys/`, and so does the player. Recordings aren't uploaded or
  deleted yet: the spool grows, and deleting a recording by hand now reads as tampering
  (`salsa anchor verify` names it). The format is in
  [`crates/salsa-rec/README.md`](../crates/salsa-rec/README.md).
- **Agent recordings:** every agent session is recorded the same way, by its adapter, into
  the same spool (kind `agent`). It holds every REST and MCP call made on the session and the
  reply the agent got, byte-exact (but for a live view's ticket calls, whose replies hold a
  ticket): the method, path, `traceparent` header and request body,
  and the reply's status, `Content-Type` and body, an MCP stream's progress notifications
  included (no other header, so never a token or proof). It also holds each job's output,
  whole (read back from the target's spool when the job outruns its stream), masked as
  results mask it, so no vault value that Salsa masks reaches a recording; fs content and tty
  screens are recorded as the agent saw them, which isn't masked. Under `[recording] mode =
  "fail_closed"`, while the recording is `freeze_after_s` behind, the session's actions
  (`shell_run`, `shell_write` with `chars`, `eof` or `signal`, `fs_write`, `act`) are refused
  with `recording_behind` (503, retryable; an MCP tool error), never run later, while reads and
  polls carry on; at twice that the session ends. Agent recordings play in the same player
  as a transcript (each command and what it printed, each file read or written, and why a call
  failed), and verify and export as terminal recordings do.
- **The history view:** when a slow browser can't keep up with a flood, the server skips
  lines and the terminal shows a faint `--- N lines skipped ---` marker in their place. In a
  live session, clicking the marker (Shift-click while a program tracks the mouse) opens a
  panel with those N lines, a thousand at a time: the session's own adapter rebuilds them by
  replaying the session's recording (the API's `recording_lines`, `GET
  /api/v1/recordings/ID/lines?first=F&count=C`, with the player's access rules). Once the
  session has ended, its recording's player shows every line.
- **Anchors:** every 5 s, when something changed, the server anchors it: each recording's
  newest durable segment, and the audit log's newest entry, as the leaves of a Merkle root.
  Each anchor is signed by the **anchor key**, `<state>/keys/anchor.key`, which only the
  keys process holds, and names the hash of the anchor before it. They are appended to
  `<state>/anchors/anchors.jsonl`. Back `keys/anchor.key` up with `keys/recording.key`:
  replacing it makes every earlier anchor fail verification. Because someone with the
  node's keys could also rewrite the anchors, each anchor goes to every **witness**, off the
  gateway, in order, with retries:

  ```toml
  [[witness]]
  name = "usb"                                 # ^[a-z0-9][a-z0-9-]{0,62}$, at most 8 witnesses
  kind = "file"
  path = "/media/witness/salsa-anchors.jsonl"  # absolute, on another disk or host

  [[witness]]
  name = "siem"
  kind = "webhook"
  url = "https://siem.example.com/salsa/anchors"  # each anchor POSTed as JSON; any 2xx
  ca_file = "siem-ca.pem"                         # optional, besides the web PKI's roots
  ```

  A witness that is down never touches sessions: anchors wait for it, and `salsa anchor
  status [--json]` reports how far behind it is. `salsa anchor verify [--witness FILE]
  [--json]` checks the log's chain, signatures and roots, every recording its leaves name,
  and the audit log's anchored heads; with a witness's copy, it also catches a local log
  that was rolled back or remade. What isn't caught: the last few seconds before an anchor,
  and an attacker who controls the witness too. A damaged anchor log stops `salsa serve`;
  move it aside to start a new one ([`homelab.md`](homelab.md) says more).
- **The audit log**, in `salsa.db`, is hash-chained and anchored with the recordings: sessions
  opened and closed (terminal and agent), recordings played and exported, and changes made
  through the CLIs (targets, role grants, service principals, MCP clients and vault secrets,
  never a secret's value), users' consents to MCP clients and their revocations, every agent
  policy decision (`policy.decided`, with the SHA-256 of the policy that made it), every
  confirmation (`approval.decided`), every change of an agent session's input lease
  (`session.lease`: a pause, take-over or hand-back, and an agent's own request for a person
  and its expiry), every such request with its reason (`session.human_request`), every kill
  and lift of an agent (`agent.killed`, `agent.lifted`) and every stop of a person's agents when an admin turns them off or removes them (`agent.stopped`), and every clipboard transfer of a desktop session, by its direction and
  size and never its text (`clipboard.transferred`, `clipboard.blocked`), each with who did
  it (`cli:UID` for a CLI). `salsa audit list [--limit N]
  [--json]` shows it, and `salsa audit verify [--json]` catches an entry edited, removed or
  rewritten after the fact.
- **`salsa user`** grants roles by verified email: `salsa user grant EMAIL ROLE…`,
  `salsa user revoke EMAIL ROLE…` and `salsa user list [--json]`. `salsa user link [EMAIL]
  --public-url URL` prints a link that adds a passkey to a local account.
- They all take `--state-dir DIR` (else `$SALSA_STATE_DIR`, else `salsa serve`'s default),
  and a change reaches a running server at its next request.
- Without `--dev`, `salsa serve` needs `--public-url` (the URL browsers use, whose host is a
  name, not an IP address) and an `[oidc]` table in `--config`: the provider's `issuer`,
  `client_id` and `client_secret_file`. The provider's redirect URI is
  `PUBLIC_URL/auth/oidc/callback`. It may `--listen` on any address, while `--dev` stays on
  loopback.
- **`[tls]`** (`cert_file` and `key_file`, the key with mode 0600) serves your own
  certificate instead of the self-signed one, in either mode.
- **Tickets:** the sign-in authorizes launches, not SWP. Opening a target, joining a session
  or resuming one after a drop calls the API's `launch_create` (`POST /api/v1/launches`),
  which answers a one-time code. The page
  redeems it at `/api/ticket` with the public half of its own non-extractable P-256 key, and
  gets a ticket for that one attachment, valid for 60 s and one use, never put in a URL. A
  new WebSocket carries it in `Hello`, and signs the edge's `Challenge` before `Welcome`.
  `salsa-dev ticket` runs each step by hand. A live view in an MCP host gets a ticket of
  its own kind (`view`) from the MCP tool `live_view_ticket` instead, good only at
  `/swp/live`. See [the protocol reference](../crates/salsa-proto/README.md) §7.
- **Passkeys:** signed in, the app's Preferences list your passkeys, add one (`Add a passkey`,
  within 10 minutes of signing in) and remove them; signed out, `Sign in with a passkey` signs in
  without the identity provider.
- **Agents:** `salsa exec`, `salsa job`, `salsa fs` and `salsa mcp` use the agent API
  (`/api/v1` and `/mcp`, in both modes) as a service principal, on the targets of its roles
  (under `--dev`, as the dev principal `dev`, on every target).
  `salsa principal keygen ci.pem >ci.jwk` makes a P-256 key (mode 0600) and prints its
  public JWK, and `salsa principal add ci --jwk ci.jwk --role ops` registers it
  (`salsa principal list` and `salsa principal remove` manage them). The CLIs read an agent
  file, `{"url", "principal", "key_file", "ca_file"}`, named by `--agent-file` or
  `$SALSA_AGENT_FILE`. Under `--dev` they need neither: at every start the server makes a
  new key for its dev principal and writes `dev-agent.json` and `dev-agent-key.pem` (both
  0600) to its state directory, where the CLIs find them. Each run gets a 10-minute access
  token from `POST /oauth/token` (`private_key_jwt` and a DPoP proof) and signs a fresh DPoP
  proof for every request. `salsa-dev agent` makes each step by hand, and `api/openapi.json`
  describes it all. `salsa exec --sudo --sudo-secret-ref NAME` answers sudo's password prompt
  with a vault secret bound to the target. Over MCP, a session belongs to its principal and to
  the **run** that opened it: a `run_id` of `RUN/LANE` names run RUN, and only calls in that
  run reach the handle (no `run_id`, or one without `/`, is the unnamed run, where every REST
  call is). Subagents that share a run's handle each take a `RUN/LANE` of their own, and run
  side by side; a run's name isn't a secret, so use an unguessable one such as a UUID. A
  **job** belongs to the principal, run and target of the session that started it, as the
  store records, across sessions and restarts: anyone else gets `not_found` for it.
- **Agents drive desktops**: on a `vnc` or `rdp` target an agent's `session_open`
  returns the screen as a PNG, `observe` shows it again (a region, unchanged frames left out)
  and `act` clicks, drags, scrolls, presses keys and types, then returns the screen; the
  policy decides each as `observe`, `pointer` or `keyboard`. See
  [`homelab.md`](homelab.md)'s "Agents on desktops".
- **People watch agents and take over**: the app's Inbox lists each of your
  agents' live sessions; Watch shows a desktop live (with the agent's pointer) or a tty job's
  terminal, and Take over, Pause and Hand back move the input lease, as an agent's own
  `request_human` does when it asks for a person. That stops the agent's calls
  (`control_revoked`, `paused`) until `wait_event` says `lease_returned`: after a hand-back,
  or when a request no one took runs out while its own pause still holds (under a person's
  earlier pause, the session stays paused until their hand-back). See
  [`homelab.md`](homelab.md)'s "Watching and taking over".
- **Hosted MCP clients:** in login mode Salsa is the OAuth authorization server for MCP hosts
  such as claude.ai and Claude Code, which log in as the user who consents. Add
  `PUBLIC_URL/mcp` as an HTTP MCP server: its 401 points the host at Salsa's metadata
  (`/.well-known/oauth-protected-resource/mcp` and `/.well-known/oauth-authorization-server`).
  A host registers through its **Client ID Metadata Document** (CIMD), an HTTPS URL that
  Salsa fetches each time a user opens its request; an app without one is pre-registered with
  **`salsa client add NAME --redirect-uri URI [--display-name TEXT]`** (`salsa client list
  [--json]` and `salsa client remove CLIENT_ID` manage them; removing one revokes its grants).
  The user signs in and sees a **consent** page: the app's name, where its identity comes
  from, where it returns (with a warning for `localhost`), and the targets it will use, as
  them; Allow or Deny. The consent is kept per user and app, and **Connected apps** in
  the app's **Your agents** (`/app/me/agents`) lists and revokes it. The app gets **10-minute Bearer tokens** valid only at
  `PUBLIC_URL/mcp`, from an authorization code with PKCE, and a **refresh token that
  rotates** at each use; a code or refresh token used twice revokes the consent. The app acts
  as the principal **`mc-…/for:u-…`**: its user's targets, read at every request, but never
  `sudo_secret_ref` nor `type_secret` (a `forbidden` tool error); its sessions, recordings and certificates'
  key IDs (`agent:mc-…/for:u-…/s:…`) name both, and no other app or user can drive its
  handles. The consent page has a box per target: unchecking some **narrows the app** to the
  rest (Connected apps shows `· only …`), and the app's next session follows a new consent;
  its rights are always the user's targets ∩ the consent's. The CIMD fetches go only through the **dialer's egress**: it resolves the name,
  refuses any address in RFC 6890's special-use ranges (private, loopback, link-local, CGNAT,
  documentation, multicast…), the clouds' metadata services and Salsa's own listener, follows
  no redirect, reads at most 5 KB within 5 s, and dials one host at most 20 times a minute.
  `[oauth] cimd = false` refuses CIMD clients, and `[oauth] ca_file` trusts more CAs for the
  fetches. `--dev` has none of it. See [`homelab.md`](homelab.md).
- **Connector tokens:** for API-side MCP connectors that send a static token (the Anthropic
  MCP connector, OpenAI's hosted MCP), a signed-in user clicks **New connector token** in the app's
  **Your agents**, picks a name, the tools (shell_run, shell_write, fs_read, fs_write,
  wait_event) and targets, and a life of 1, 8 or **at most 24 hours**, and copies the
  `salsa_ct_…` token, which the app shows once. It works only at `PUBLIC_URL/mcp` (its
  audience), as the principal **`ct-…/for:u-…`**: the user's targets ∩ the token's, only its
  tools (`tools/list` lists those, and any other is `forbidden`), never `sudo_secret_ref` nor `type_secret`.
  Salsa stores only its SHA-256 and checks it at every request, so it survives restarts, and
  **Revoke** ends it at once, closing its sessions. Login mode only; see
  [`homelab.md`](homelab.md).
- **Agent policy and confirmations:** every agent call that acts on a target is one of nine
  **action classes**, `session.open`, `shell.run`, `secret.sudo` (a sudo job), `shell.write`
  (input or a signal to a job), `file.read` and `file.write`, and on a desktop `observe`,
  `pointer` and `keyboard`, decided by a
  [Cedar](https://www.cedarpolicy.com/) policy over the agent (its kind, name, user and
  assurance), the target (its kind and **tags**) and the call (the command, path, secret,
  signal, tty): allow, deny, or **hold** for confirmation, when a permit annotated
  `@hold("confirm")` allows it. The **built-in policy** allows everything an agent's rights
  allow, and holds commands, sudo, input, file writes and a desktop's pointer and keyboard on
  targets tagged `prod`.
  `salsa policy schema` prints what a decision knows, `salsa policy show [--built-in]
  [--json]` the policy in force, `salsa policy check FILE` checks one, and `salsa policy set
  FILE` stores it as the next version, from the next decision, without a restart. A held call
  waits for the **user the agent acts for** (a hosted client's or a connector token's user;
  in `--dev`, the dev user): an MCP client that can ask gets a URL to the confirmation in the
  app (`PUBLIC_URL/app/confirmations/ap-…`, through sign-in when you're signed out) or a
  yes/no form, and any other gets `approval_required`, waits with `wait_event (approval_id)`
  and calls again. The app's **Inbox** (in its navigation, with a count of what waits for you,
  wherever you are in the app) lists the actions waiting for you, with Confirm and Decline,
  and your agents' open sessions, each with Watch; the API has them as `approval_list`,
  `approval_decide` and `agent_session_list`. A link `PUBLIC_URL/?confirm=ap-…` that the old
  page gave out opens the same confirmation in the app.
  A confirmed call runs once. A service principal acts for no one, and REST can't ask,
  so their held calls are `policy_denied`, as is anything the policy denies. Every decision is
  in the audit log with the policy's hash. See [`homelab.md`](homelab.md).
- **Kill switch and limits:** a person stops an agent at once. The app's **Your agents**
  (`/app/me/agents`) lists the agents that act for you (the apps you granted and your connector tokens; in
  `--dev`, `dev`), each with its open sessions and running jobs, and **Kill**; an admin
  kills any agent with `salsa agent kill ID [--reason TEXT]` (ID is `dev`, `sp-…`,
  `mc-…/for:u-…` or `ct-…/for:u-…`), and lists the kills in force with `salsa agent killed
  [--json]`. Within 2 s the agent's sessions close, every job it has running on a target gets
  TERM, then KILL a second later, by **process group**, its calls in flight end, and every
  later call is refused, first, with **`agent_killed`** (MCP's tool error, REST's 403, `salsa
  exec`'s exit 125) until a person **lifts** it: **Lift the kill** in Your agents for your own kills,
  `salsa agent lift ID` for any. Nothing restarts. A kill can't stop a process that left its
  job's process group (`setsid`, a daemon), nor a sudo job's root command that ignores TERM.
  Kills live in `salsa.db`: they survive restarts, a kill made while `salsa serve` is down is
  enforced when it starts, and a target that can't be reached within 10 s is reported as
  unreached. **`[limits]`** gives every agent the same budgets: `calls_per_minute` (1200 by
  default), open `sessions` (40) and running or queued `jobs` (64), and an agent run's longest
  wait for a change (`run_wait_s`, a week), and how long a run asks its LLM provider again after a
  rate limit, an overload or a connection that failed (`run_provider_wait_s`, 10 minutes), and how long a person's run stays
  put on an action nobody confirmed in time (`run_unanswered_s`, a day). A call over one is
  **`rate_limited`**, runs nothing, and says when to retry: MCP's `retry_after` and `limit`,
  REST's 429 with `Retry-After`. Kills and lifts are audited. See
  [`homelab.md`](homelab.md).
- **When the server can't read its revocations:** it knows how old its last good reading of
  the kill log is. Once that is older than `[outage] stale_after_s` (5 minutes) it is
  **fenced**: it opens, resumes and joins no session until the log is read again. Sessions run
  on until the lease runs out (`lease_s`, 4 hours); with `locking = "fail_closed"` their input
  freezes at once and they end at twice `stale_after_s`. See the operator's guide, [When the
  server can't read its revocations](guides/operator.md#when-the-server-cant-read-its-revocations).
- **Sandboxes and uids:** every process of `salsa serve` runs in a sandbox cut to what it does
  (seccomp and Landlock). The supervisor's profile covers the whole tree: no process may run a
  program but `salsa`, make a device node, FIFO, socket file or symlink, bind a TCP port,
  ptrace, mount, or open a raw or unusual socket. Then the keys process opens no socket and
  reads only `keys/vault/`; the edge can't read `keys/` or `tls/`; the dialer reads only
  `salsa.db` and the resolver's files; adapters read no file. Each logs `sandbox applied
  process=P profile=DIGEST landlock=full … seccomp=on`, and `salsa-dev sandbox PROCESS …`
  applies the same profile to itself and tries one thing (`read PATH`, `exec PATH`,
  `socket KIND`, …), so you can check what each may do. Unprivileged, every process shares
  your uid (`compartments off`). Run as root with **`[compartments]`** (`user`, the account
  the keys process, the edge and the dialer run as, and `adapter_uids`, a range such as
  `200000-209999`), the supervisor keeps only `CAP_SETUID`, `CAP_SETGID` and `CAP_KILL` and
  each adapter runs as a uid of its own; root without `[compartments]` is refused. In a
  delegated cgroup, **`[cgroups.terminal]`** and **`[cgroups.agent]`** (`memory_max_mib`,
  `pids_max`, `cpu_percent`; 128 or 256 MiB, 32 tasks and one CPU by default) limit each
  session's adapter, and one that runs out of memory is killed alone (`adapter killed by the
  OOM killer`). `salsa-dev bench density` measures PSS per session and CPU per Gbps relayed.
  See [`homelab.md`](homelab.md), with a systemd unit.
- **On a home or lab network,** see [`homelab.md`](homelab.md): single-domain
  mode, what it gives up, setting up `[tls]`, `--listen` and `--public-url`, passkeys,
  agents, hosted MCP clients, connector tokens, the agent policy and confirmations, stopping
  and limiting agents, sandboxes, uids and cgroups, and what the dialer refuses.

## Checking your work

- `just check`: formatting, clippy (`-D warnings`) and the TypeScript typecheck.
- `just test`: the Rust tests (cargo-nextest) and the web unit tests (`node --test`). A Rust
  test that runs for 180 s is ended and fails as `TIMEOUT` (`.config/nextest.toml`).
- `just e2e`: builds the server and the web client, then runs the Playwright suite. Extra
  arguments go to Playwright, as in `just e2e --repeat-each=3`.
- `just gate`: the gate, every check your change affects, which is the bar it must clear before
  it merges (`just gate --all`: every check, the deep ones too). See
  [Developing Salsa](development.md#the-checks).
- `just fmt` formats the Rust code, and `just` lists every recipe.

## Notes

- Flakes only see files that git tracks, so `git add` a new file before `nix develop` needs it.
- Install web dependencies only with `npm ci --ignore-scripts` (the recipes do), never with a
  plain `npm install`.
- The layout: `crates/salsa` (the `salsa` binary), `crates/salsa-control` (the store, the
  inventory, users and sign-in), `crates/salsa-proto` (the wire protocol;
  its [README](../crates/salsa-proto/README.md) is the protocol reference), `crates/salsa-edge`
  (the HTTPS and WSS front door, which spawns one adapter per session), `crates/salsa-adapter`
  (the per-session process that holds the session's key and certificate and speaks SSH),
  `crates/salsa-keys` (the keys process, which alone holds the SSH user CA),
  `crates/salsa-rec` (the recording format, its verifier and exports),
  `crates/salsa-ipc` (the messages between Salsa's processes), `crates/salsa-sandbox` (what every
  process's sandbox shares: the steps, the profile's digest and its log line),
  `crates/salsa-dev` (developer probes, benches and test environments, such as
  `salsa-dev probe term`, `salsa-dev ticket`, `salsa-dev sandbox` and `salsa-dev bench ssh`),
  `crates/salsa-devkit` (the part of those that needs no edge: the SWP client, tickets and the
  test servers, which the edge's own tests use),
  `web/` (the TypeScript client) and `testdata/swp/vectors.json` (the golden vectors that keep
  the Rust and TypeScript codecs identical).

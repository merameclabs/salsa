# The quick start on a fresh machine

README.md's quick start, followed in November 2026 on a machine that had nothing of Salsa's on it,
from its one command to a terminal in the browser, with Salsa on plain `http://localhost` and no
certificate to trust.

- **The machine:** a fresh AWS `t4g.medium` running Ubuntu 24.04.5, aarch64, with AppArmor's
  `apparmor_restrict_unprivileged_userns = 1`, sshd taking passwords, and an empty home. The user
  `salsa` has sudo without a password.
- **The files:** `tools/quick-start/bundle.sh`'s three (the script, the release binary and its
  checksum), served on the machine's own 127.0.0.1 by `python3 -m http.server`. That URL took the
  place of the README's GitHub one, and `SALSA_PORT` gave a port other than 8443. Nothing else
  differed from the README.
- **The browser:** on another computer: Chromium in a context that refuses certificate errors, a
  virtual passkey authenticator, and the `ssh -N -L PORT:127.0.0.1:PORT salsa@HOST` the command
  printed.

## What happened, and when

| Time | Step |
|---|---|
| 0 s | `curl -fsSL …/quick-start.sh \| SALSA_PORT=60159 sh` typed in an SSH session on the machine |
| 1.1 s | It printed its steps: downloaded and checked (25 MB), installed in `~/.salsa`, the AppArmor profile loaded with sudo, `salsa serve` on `http://localhost:60159`, the tunnel to type on another computer, the first-run link, and this machine's SSH server's values (`127.0.0.1`, 22, `salsa`, its ed25519 pin) |
| 8 s | The tunnel up on the other computer; the first-run page open with no certificate warning, a secure context (`window.isSecureContext` true) |
| 26 s | Step 1: signed in as the first admin, with a passkey |
| 64 s | Step 2: `this-machine` saved, the password through New secret |
| 65 s | Step 3: its terminal open |
| 77 s | `uname -a; whoami` ran on the machine |

**77 s from the command to the first session's command run**, by the wall clock of the shell that
drove it. The browser's steps were typed by a script one command at a time, pauses
included, so the time is mostly that pace; a person reading and typing takes a few minutes. The
session went over a WebSocket (`ws://`, Details: Transport WSS): the tunnel carries no UDP.

Then:

- **Ctrl-C** in the SSH session stopped Salsa and printed the command that starts it again, with
  `--public-url http://localhost:60159`.
- **The command again** downloaded and installed the binary over the old one, asked for no sudo (the
  profile was unchanged), and offered sign-in with the passkey in place of the first-run link. The
  browser, still on the page, was signed in: its `salsa_session` cookie kept.

## What the walk didn't cover

- **Other browsers and systems:** Firefox and WebKit (Playwright's Linux builds)
  sign in on `http://localhost` in `app-quick-start-http.spec.ts`; Safari on macOS, and a browser
  on Windows through its own `ssh -L`, weren't walked.
- **WebTransport through the tunnel:** `ssh -L` carries TCP alone, so a browser on another
  computer gets the session over a WebSocket. On the machine itself, WebTransport is offered as
  ever.
- **x86_64:** the walk's bundle was aarch64. The script takes x86_64 too, from a release that
  carries its bundle.
- **sudo with a password:** the walk's user needs none. The script runs `sudo install` and `sudo
  apparmor_parser` from a `curl | sh`, whose stdin is the pipe; sudo reads its password from the
  terminal.

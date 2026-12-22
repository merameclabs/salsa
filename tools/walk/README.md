# The browser walk

`walk` tries the app as a person does, in one real browser driven through a WebDriver server,
against one Salsa server, and records what worked. `local` runs it on your own machine, in the harness's
browsers, against a Salsa it starts for itself. The walks made in people's browsers on real
systems (Chrome, Edge and Firefox on Windows, Safari on a Mac) are the table in
[docs/reports/browser-matrix.md](../../docs/reports/browser-matrix.md).

## On your own machine

In the harness's browsers (Playwright's Chromium and Firefox), against a signed-in Salsa the
command starts for itself. Half a minute, after the build. Run it when you change what the walk
clicks through (the shell, the navigation, a panel, a test id it names) or the walk itself; a
person's browser on a real system shows what this can't.

    nix develop -c just walk                      # builds web/dist and the server, walks in both, prints the table
    nix develop -c just walk --browser chromium --steps sign_in,ssh,agent   # what the check browsers.walk runs
    nix develop -c just walk --out ~/scratch/my-walk --keep                 # the records there; the server's logs kept
    nix develop -c just walk --browser chromium --steps sign_in,ssh --transport wss   # every session on ?transport=wss
    nix develop -c just walk --store postgres     # the walk's server on a throwaway Postgres ([store] url), not salsa.db
    nix develop -c just walk --nodes 3 --store postgres  # …as three nodes behind a front at its URL (cluster.walk)

It prints each step as it goes, then the records' table (`walk table`'s), and exits 1 when a step
failed. The records are `chromium.json` and `firefox.json` in `--out` (by default
`~/scratch/browsers/local-STAMP/`, which its last line names), a failed step's screenshot beside
them (`chromium/STEP.png`); after a failure it also keeps, and names, the directory with the
server's, the hosts' and the driver's logs: each host's own logs too, copied before it stops
(`vnc-x11vnc.log`, `rdp-shadow.log`, `sshd-sshd.log`), and `vm-pauses.log`, the host's whole-VM
pauses while it ran (`tools/vm-pauses`), whose overlap with the walk it prints. (Under a check, the
run's own `logs/vm-pauses.log` has them, and the failed line's log names them.) `just walk` builds first because the walk serves
`web/dist`: `tools/walk/local` alone walks whatever was built last. It serves a copy of
`web/dist` taken as it starts, so a `just web-build` or a dev recipe's build meanwhile can't 404 it.
- **`GATE_TURN` is an optional hook:** when it names a lock's command (`tools/checks/turn`), the walk
  takes that lock as `just e2e` does, so that two browser runs don't load one machine at once; with
  none, nothing is taken.

- **What it starts** (`local`), all on free ports and gone when it ends, however it ends (Ctrl-C,
  SIGTERM): the test IdP, a test sshd, a VNC and an RDP desktop (`salsa-dev testenv`), `salsa serve`
  in login mode on a state directory of its own, and the walk's model (below). So it runs beside
  `just dev-login`. The targets are walk-ssh, walk-vnc and walk-rdp,
  for the role lab; frank@example.test signs in (admin and lab), and bob@example.test is the
  person whose roles the admin changes.
- **The driver** (`driver.mjs`) is a WebDriver server over Playwright's browsers, so `walk run`
  is unchanged: `--browser chromium` or `firefox`, and `--webdriver` its URL. It serves what the
  walk's client calls, and answers anything else `unknown command` by name: a step that needs
  more (a wheel, a second window) gets it added there, with a test in `driver_test.py`. That file
  also tries the walk's page scripts (`FIND`, `DEEP`, a click, a fill, a choice) on a page with
  Salsa's kind of CSP and shadow roots two deep, in both browsers, in ten seconds and with no
  server: `python3 -I tools/walk/driver_test.py` (the checks `walk-driver.chromium` and
  `.firefox`). `driver-BROWSER.log`, kept with a failed walk's server logs, has the page's
  console, its workers' and its uncaught errors, each timed; `local --debug-driver` adds a line per
  WebDriver command.
- **Firefox runs headed, on an Xvfb of the walk's** (`xvfb-firefox`, never the machine's own
  display), in the page's desktop mode as a person's Firefox is (`tools/harness/firefox-media.mjs`):
  WebGL2 drawn by Mesa's llvmpipe, from the dev shell, with `webgl.force-enabled` (its blocklist
  refuses llvmpipe), and WebCodecs' H.264 by the dev shell's libavcodec on its library path. Without
  either the page asks an RDP target for rects, which the server refuses (`egress_unsupported`);
  headless Firefox has no GL at all.
- **What it skips, and says so** in the table (`skipped`, with the reason as a note): nothing now.
  `SKIPPED` in `local` is the list, and `walk run --skip STEP=WHY` what it passes. Edge, Safari, a
  real GPU, Windows' clipboard and keyboard need a real system.
- **Where it differs from a person's browsers:** no GPU (Chromium draws WebGL2 with SwiftShader,
  headless; Firefox with llvmpipe, headed); the server's certificate is self-signed and accepted, so Chromium's sessions take
  WSS, not WebTransport; a click waits up to a second for its element to be shown and uncovered
  before it answers `element click intercepted`. The record's `system` says where it ran, so
  such a record isn't one for `docs/reports/browser-matrix.json`.
- **The check.** `browsers.walk` (`checks/browsers/gate.sh`) runs sign_in, ssh and agent in
  Chromium before a merge, for a change to `web/app/src`, `web/packages/elements/src` or these
  files: about 5 s on a quiet machine. A step that no longer finds its element fails it, and the failed line's scratch
  (`<run>/tmp/browsers/`) has the record, the screenshot and the logs. The whole walk, every step
  in both browsers, is `browsers.walk.all`: a deep line, run on main with every check (`just gate --all`, and by
  `just gate --only browsers.walk.all`), with its scratch in the same place when it fails.
  Between those, the other steps run when you run `just walk`.

## The walk

    python3 -I tools/walk/walk run --server https://HOST:8443 --webdriver http://127.0.0.1:PORT \
      --browser chrome|edge|firefox|safari --user ADMIN-EMAIL --password-file F \
      --connection HOST,22,USER,SHA256:PIN --provider-url http://127.0.0.1:PORT --provider-key-file F \
      [--system "Windows Server 2025 (10.0.26100.1)"] [--steps sign_in,ssh,…] [--out RECORD.json] \
      [--session-file F]
    python3 -I tools/walk/walk table RECORD.json… [--combined OUT.json]   # the docs' table

`--browser chromium` is Playwright's, behind `driver.mjs` ("On your own machine"), and `--skip STEP=WHY`
(repeatable) leaves a step out and puts the reason in the record and its table.
`--transport webtransport|wss` loads the app with that
`?transport=` once signed in, so every session takes that transport with no race and no fallback;
the record keeps it (`transport`) and its column's head says it.

`walk table` reads a record `run` wrote, or a list of them (`docs/reports/browser-matrix.json`), and
`--combined` writes all it read as one list. One record per browser: a later one replaces an
earlier one of the same browser, in its place. A new browser's column (or a browser walked again)
is its record added to the docs' list:

    python3 -I tools/walk/walk table docs/reports/browser-matrix.json safari.json \
      --combined docs/reports/browser-matrix.json

**Stopping a walk.** Ctrl-C, SIGTERM or SIGHUP (`kill -TERM -- -PGID` on `walk`) ends the walk's
browser session before it exits (143 for SIGTERM). geckodriver allows one session, so a session
left open refuses every later Firefox walk (*Session is already started*). A walk killed outright
(SIGKILL) can't end it: with `--session-file F`, the next walk given F ends it first, unless the walk F names is still running: then it is refused. Without one, the
walk's first line names the session: `DELETE /session/ID` to the driver ends it.

Any server and any WebDriver server will do: the walk needs only that the server's identity
provider signs the admin in with a username and password form (Cognito's, or the test IdP's, Dex's), and that
the server has the targets it opens (`--ssh`, `--vnc` and `--rdp`, `pair-ssh`, `pair-vnc` and
`pair-rdp` by default, for the role `--role`, `lab`). Its steps, each recorded with what it saw, a
failure's screenshot beside the record, and the walk goes on:

| Step | What it does |
|---|---|
| `sign_in` | Home, *Sign in with your identity provider*, the provider's form, back signed in |
| `ssh` | Opens the SSH target from home and types `echo walk-$((A+B))` (shifted keys too); the output is on the screen |
| `copy` | Selects that output with the mouse; this computer's paste keys paste it into a field of the page |
| `paste` | Copies a word on this computer (a field of the page, Ctrl+C); `echo ` and the paste keys in the terminal echo it |
| `vnc`, `rdp` | Opens the desktop; its first picture; types (the keys sent), pastes with the paste keys (the text sent) and drags (the button held from the press to the release); the session's Details show its transport, egress and display, and it shows no error |
| `fullscreen` | The RDP desktop's Full screen; in full screen (the keyboard lock noted); the escape chord leaves it |
| `recording` | Closes the SSH session; Recordings, its row, Play at 16×; the player ends showing the output |
| `admin_target` | Connections, Add, an SSH connection (`--connection`), saved; on home; deleted |
| `admin_roles` | Users, `--person` (who must have signed in once), a role added, saved, there after a reload; taken back |
| `agent` | The walk's LLM provider set up if missing (`--provider-url`); Agent on the VNC desktop, a task, Start; after its screenshot, Pause, Take over (typed into the desktop), Hand back, Stop |

The record also says which path each session took: the transport (`webtransport` or `wss`, as the
session's Details say), and on a desktop how the picture came (`v`, `passthrough` or `rects`), the
browser's desktop mode (WebCodecs H.264, WebGL2, the WASM codecs) and WebGL's renderer.

Every step leaves the server as it found it (the connection deleted, the role taken back, the run
stopped), so the walk runs again, in another browser or the same. `test_walk.py` (the check
`browsers.unit`) holds its pure parts, its WebDriver client against a fake driver, and that every test
id it uses is still in `web/app/src`; `test_local.py`, there too, `local`'s arguments and that it
stops what it started. That a step still finds its element is `browsers.walk` ("On your own machine").

### The walk's model

The agent step needs an LLM provider that answers as the walk expects: `checks/app/vendor.py` with a
transcript of pairs, a screenshot and then the end, the end held for 300 s
(`--hold 2N+1:/nonexistent/walk`). The run pauses, is taken over and is stopped while the second answer is
held. Salsa refuses a provider's `http` URL unless it is loopback, and its dialer refuses loopback
unless `[dialer] allow_loopback = true`: a server walked with the model on its own host needs
that in its `salsa.toml`.

# Developing Salsa

How to build, run and check Salsa from a checkout. [Development recipes](dev-recipes.md) walks
through the dev recipes and every setting they take; this page is the map: the dev shell, the
recipes, the checks a change must pass, where things live, and the rules the repository holds.

## The dev shell

Everything runs inside a Nix dev shell (`flake.nix`) that pins the toolchain: Rust (the version in
`rust-toolchain.toml`), Node, Playwright and its browsers, cargo-nextest, cargo-deny, `just` and
the rest. You need Nix with flakes enabled, and optionally [direnv](https://direnv.net/).

```sh
direnv allow      # once: direnv then enters the shell whenever you cd in (.envrc: `use flake`)
nix develop       # or enter it by hand
```

- Flakes only see files that git tracks: `git add` a new file before `nix develop` needs it.
- After a change to `flake.nix` or `flake.lock`, enter the shell again (`direnv reload`).
- Web dependencies are installed only with `npm ci --ignore-scripts`, which the recipes do
  (`just web-install`). Never run a plain `npm install`.

**What a first build takes: about 30 GB of disk.** The dev shell is 10 GB of it, unpacked. Nix
downloads most of the shell (2.3 GB from its public cache, and the Rust toolchain) and compiles two
programs with this repository's patches, FreeRDP and Kerberos; how long that takes wasn't timed. With
the shell there, on a 7-core aarch64 machine with 24 GB of memory that was doing other work too, the
first `just dev` served after 6 minutes and the next one after 9 seconds. After `just check` and `just
test` the checkout held 19 GB, nearly all of it `target/`, and `~/.cargo` and `~/.cache` 1.4 GB.

## Building and running

`just` lists every recipe, and each recipe's comment in the `justfile` says what it starts and
which `SALSA_DEV_*` settings it reads. Each prints the URL it serves and the state directory it
uses.

| Recipe | What it does |
|---|---|
| `just dev` | Builds the web client and runs `salsa serve --dev` on <https://127.0.0.1:8443>: no sign-in, a self-signed certificate |
| `just dev-ssh` | `dev` with throwaway test hosts as targets: an sshd (`dev-ssh`, and `prod-ssh` tagged `prod`), VNC desktops (`dev-vnc`…), RDP desktops (`dev-rdp`…) and WebSocket targets |
| `just dev-embed` | `dev-ssh` with the embed kit's plain, React and iframe example hosts (`web/examples/`) |
| `just dev-login` | Login mode at <https://localhost:8444>: sign-in through a test OIDC provider, roles |
| `just dev-lan` | Login mode on `0.0.0.0`, with its own certificate and passkeys, at `https://salsa.test:8445` |
| `just dev-cluster` | Several nodes of `dev-ssh` (`--login`: of `dev-login`) on one store, behind a round-robin front |
| `just dev-restart` | Restarts the server of a running `dev-ssh` or `dev-embed` on the same state, its test hosts kept |
| `just release` | Builds the web client, then the one-file release binary that carries it |
| `just demo`, `just demo-first-run` | The vision demo on the release binary, in login mode, at <https://localhost:8446> |
| `just demo-local` | Salsa with this machine as its targets (`self-ssh`, `self-vnc`, `self-rdp`), at <https://127.0.0.1:8447>: [the agents' guide](guides/agents.md) |
| `just bundle`, `just image` | The quick start's tarball and the container image, from the release binary |
| `just client-windows`, `just client-downloads DIR` | The Salsa client's builds |
| `just packages` | `@salsa/client`, `@salsa/elements`, `@salsa/api` and `@salsa/sdk` as npm tarballs and the Python SDK as a wheel, in `target/packages/`: what a release has |
| `just sdk-gen` | Regenerates the REST clients (Python and TypeScript) from `api/openapi.json` |
| `just notices` | Writes `THIRD-PARTY-NOTICES` again from the lockfiles (`tools/notices/generate.py`) |
| `just web-build`, `just fmt` | Builds the web client into `web/dist`; formats the Rust code |

**The video codec's build.** Every recipe builds Salsa as it ships: desktops' video is AV1,
encoded with libaom, which the `libaom-sys` crate compiles from source with CMake (and nasm on
x86_64; the dev shell has both). That adds about 68 s to a clean build. Salsa's own H.264
(OpenH264 compiled from source: an H.264 encoder for V, and `salsa frame`'s decoder for an RDP
host's AVC) is a cargo feature, off by default, that no recipe and no shipped build turns on:

```sh
cargo build -p salsa --features h264
```

`tools/checks/h264-build.sh` builds that variant (`salsa` and `salsa-dev`, release) into
`target/h264`, beside the build that ships, for the deep checks of what only it does.

The dev recipes keep their state under `${XDG_STATE_HOME:-$HOME/.local/state}/` (`salsa/` for
`just dev` and `dev-ssh`). To run two checkouts side by side, set `SALSA_SLOT=N` in the second:
its recipes listen 100 × N above the usual ports and keep their state in directories of their own
(`salsa-slotN`).

[`tools/harness/README.md`](../tools/harness/README.md) describes the test hosts, how to add a
target of your own, and the tools for driving the app without a screen (a virtual display, a
browser, terminals).

## The checks

A change is finished when its checks pass. From quickest to widest:

```sh
just check                 # cargo fmt --check, clippy with -D warnings, the TypeScript typecheck
just test                  # the Rust tests (cargo-nextest, no retries) and the web unit tests
just e2e                   # builds the server and the web client, then runs the Playwright suite
just e2e app-live.spec.ts  # extra arguments go to Playwright: one spec file, -g 'a title', --repeat-each=3
just sdk-test              # the Python SDK: the generated client is current, ruff, mypy, pytest
just gate                  # the gate: every check the change affects
just gate --plan           # what that would run, without running it
just gate --only NAME      # one check by its name, such as 12.tickets.handshake (e2e.changed: with --base REF)
just gate --all            # every check, the deep ones too
just gate --list           # every check and its areas
```

**The gate** is the bar. It is made of named checks, and they live in three places:

| Checks | Where | Named |
|---|---|---|
| The global bar (formatting, lints, every Rust test, the web unit tests, `cargo deny`) and the numbered black-box checks and measures, each directory one part of Salsa in the order it was built | `checks/NN-<name>/gate.sh`, with their scripts beside each | `NN.<line>` |
| Black-box checks by area (`app`, `desktop`, `docs`, `embed`, `cluster`…) | `checks/<area>/gate.sh` | `<area>.<line>` |
| The browser end-to-end suite | `web/tests/e2e/*.spec.ts` | `e2e` |

A gate file is a list of `check`, `measure`, `budget` and `metric` lines
(`tools/checks/gatelib.sh` defines them): a check passes when its command exits 0, and a measure
prints numbers that `metric` lines hold to limits. New checks go in `checks/<area>/gate.sh`.
[`checks/README.md`](../checks/README.md) has the details: how a change is mapped to the checks it
affects, which checks are quick and which are deep, and where a run's logs are.

Other things worth knowing:

- A Rust test that runs for 180 s is ended and fails as `TIMEOUT` (`.config/nextest.toml`).
- `just test` and `just gate` keep the tests' temporary files in RAM (`/dev/shm`): on a disk that
  something else keeps busy, a test waits for its writes until a time limit ends it. `just test`
  uses the ordinary temporary directory when less than 2,000 MB are free, and its first line says which.
- `just e2e` keeps each run (its output, the servers' logs, a failed test's trace) in
  `web/e2e-runs/`.
- `just walk` runs the browser walk (sign in, a terminal, an agent run…) in Chromium
  and Firefox in about half a minute ([`tools/walk/README.md`](../tools/walk/README.md)).
- `just bundle-size` shows where each bundle budget stands; `just guide-shots` retakes the
  guides' pictures; `just fuzz TARGET` fuzzes one of the parsers
  ([`crates/salsa-fuzz/README.md`](../crates/salsa-fuzz/README.md)); `just scale` writes the scale
  report.
- The docs are checked too (`checks/docs/gate.sh`): the parity table names tests that exist, the
  guides' curl examples match `api/openapi.json`, the reports' numbers are those of their
  recorded runs.
- `just docs` serves the documentation site (`site/`: VitePress over `docs/`) as you edit, and
  `just docs-build` builds it as CI does: the build fails on a link to a page, an anchor or a file
  that isn't there.

## The layout

| Path | What is there |
|---|---|
| `crates/` | The Rust workspace. `salsa` is the binary; `salsa-edge` the HTTPS, WSS and WebTransport front door, built on `salsa-config` (the `--config` file and the rules its tables hold), `salsa-ledger` (what a node keeps and sends away: the store's connections, the keys process's client, the audit log, recordings' anchors and upload, the SIEM, its certificate) and `salsa-session` (one session below its hub: its processes, certificates and recording); `salsa-dialer` the process that opens connections to targets; `salsa-control` the store, inventory, users and sign-in; `salsa-adapter` the per-session process; `salsa-keys` the keys process; `salsa-supervisor`, `salsa-ipc` and `salsa-sandbox` the process tree, its messages and its sandboxes; `salsa-proto` the wire protocol ([its README](../crates/salsa-proto/README.md) is the protocol reference); `salsa-term`, `salsa-frame`, `salsa-encode`, `salsa-codecs`, `salsa-h264` and `salsa-broker` terminals and media; `salsa-rec` recordings; `salsa-web` the web client built into the binary; `salsa-notices` the licence and third-party notices built into the programs (`salsa licences`, `/licences/`); `salsa-client` the downloadable client; `salsa-dev` and `salsa-devkit` developer probes, benches and test environments; `salsa-fuzz` the fuzz targets |
| `web/` | The TypeScript side: `app/` (the web application), `packages/` (`@salsa/client`, `@salsa/elements`, `@salsa/api`, `@salsa/sdk`), `examples/` (the embed kit's example hosts), `tests/e2e/` (the Playwright suite) |
| `sdk/python/` | The Python SDK |
| `api/` | The contracts: `openapi.json` and the MCP tools' schemas. The REST clients are generated from them (`just sdk-gen`) |
| `testdata/` | Golden vectors that the Rust and TypeScript codecs both read |
| `checks/` | The gate's checks: `NN-<name>/` and `<area>/`, each with its `gate.sh` |
| `tools/` | `checks/` (the gate's machinery), `harness/` (driving Salsa without a screen), `walk/` (the browser walk), `container/`, `quick-start/` and `client/` (packaging), `notices/` (the third-party notices the packages carry) |
| `bench/` | The benchmark beside Apache Guacamole: both products on the same targets behind a shaped network link, and the browser that opens their sessions ([its README](../bench/README.md)). It has a dev shell of its own, `nix develop .#bench` |
| `licences/` | Licence texts that go with what Salsa ships and are in no package's own files: those of the libraries beside the binary, and the standard texts `THIRD-PARTY-NOTICES` falls back to |
| `vendor/` | Vendored crates with a backported fix, and `salsa-aom` (Salsa's safe encoder over libaom, which calls C), outside the workspace; each one's `SALSA.md` says what changed and why |
| `flake.nix`, `nix/` | The dev shell, and the patches its test servers (FreeRDP's shadow server, MIT's KDC) are built with |
| `docs/` | [`PLAN.md`](PLAN.md) (architecture), [`design/`](design/), [`guides/`](guides/README.md) (users, administrators, operators, agents, embedders), [`homelab.md`](homelab.md), [`reports/`](reports/) (measured results) |
| `site/` | The documentation site: VitePress over `docs/` (`just docs`) |

## The rules

- **Never weaken the bar.** Don't delete, skip, rename or loosen a test, a check or a limit to
  make a change pass. A check that is wrong is fixed where it is, with the reason.
- **No retries.** The Rust tests run with `--retries 0` and Playwright with `retries: 0`
  (`forbidOnly` too): a test that fails once has failed. A flaky test is a defect to find, and a
  timeout is a limit, not a number to raise.
- **`unsafe` is forbidden** across the workspace (`unsafe_code = "forbid"` in `Cargo.toml`), and
  clippy runs with `-D warnings`.
- **Dependencies are held by `cargo deny`** (`deny.toml`): advisories, yanked crates, licences and
  sources. An exception there carries its reason. The npm packages' licences are held to the same
  list, from every `package-lock.json` (`checks/crates/npm-licences.py`).
- **The notices follow the lockfiles.** `THIRD-PARTY-NOTICES` has the copyright notices and
  licence texts of every work the server, the web client and `salsa-client` are built from, and
  every artifact carries it, and the programs have it built in (`salsa licences`, the server's
  `/licences/`). After a change to `Cargo.lock` or `web/package-lock.json`, write it
  again with `just notices` and commit it: `crates.notices` fails while it is stale, and on a
  dependency whose licence text it can't find. The libraries shipped beside the binary (the
  image's store paths, the tarball's `lib/`) have their texts in `licences/`
  ([its README](../licences/README.md)); `just image` and `just bundle` refuse a library, or a
  version of one, that has none there.
- **Builds are `--locked`.** Change `Cargo.lock` and `web/package-lock.json` on purpose, and never
  let an install script run.
- **The contract comes first.** A change to the REST API changes `api/openapi.json`, and the
  generated clients follow it (`just sdk-gen`); don't edit the generated files by hand.
- **The docs keep up.** A change to what a person or an agent sees updates the guide that
  describes it; the docs' checks hold several of them to the code.
- **[`VISION.md`](../VISION.md) is the project's vision.** It says what Salsa is for and what
  comes first. Read it before proposing work; a change to it is the maintainers' to make.

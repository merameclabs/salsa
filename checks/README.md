# Salsa's checks

`just gate` runs Salsa's checks: the bar a change must clear. This page is for someone changing
Salsa: what the checks are, which of them a change runs, where a failed run's logs are, and how to
add one. [Developing Salsa](../docs/development.md#the-checks) has the short version.

`tools/checks/discover.py` lists the checks, `tools/checks/areas.toml` maps paths to areas, and
`tools/checks/run` is the runner.

```sh
just gate                       # the checks that this checkout's change affects
just gate --plan                # what that would run, without running it
just gate --only 12.tickets.handshake
just gate --all                 # every check, the deep ones and the measures too
just gate --list                # every check's name (about 900)
```

Run them in the dev shell (`nix develop`); outside it, `just gate` enters it for the run.

## What the checks are

| Checks | Where they are | Named |
|---|---|---|
| The global bar: formatting, lints, every Rust test, the web unit tests | Gate 00, `checks/00-walking-skeleton/gate.sh` | `00.<line>` |
| The browser end-to-end suite, each test three times, no retries (deep) | `web/tests/e2e/*.spec.ts`, run by `tools/checks/e2e.sh` | `e2e` |
| The spec files a change adds or edits, and the tests of the others that pin what it changes (`tools/checks/e2e_pins.py`), each test once | the same, run by `e2e.sh changed` | `e2e.changed` |
| No route of the app scrolls sideways or overflows at 1280 or 768: `app-overflow.spec.ts` once, for every change to the app | `checks/app/overflow.sh` | `app.overflow` |
| The black-box checks and measures of the numbered gates, 01 to 57: one for each stage Salsa was first built in, in order | `checks/NN-<name>/gate.sh`, its scripts beside it | `NN.<line>` |
| The black-box checks of an area of the code; where new checks go | `checks/<area>/gate.sh`, its scripts beside it | `<area>.<line>` |
| That every gate and spec file has an area, `gates.toml` names only checks and settings, and a line that reads the tests' list or report is named for it | `tools/checks/discover.py --lint` | `map.lint` |

A gate file is a list of `check`, `measure`, `budget` and `metric` lines
(`tools/checks/gatelib.sh`). Each `check`, `measure` and `budget` line is one check, run by
`tools/checks/gate-line.sh`.

## Which checks a change runs

- **By area.** A change runs the checks of the areas its paths are in (`tools/checks/areas.toml`;
  a numbered gate's areas are in `tools/checks/gates.toml`, an area gate's are its directory's name
  and its `# areas:` line). A path in no area runs every check, so a gap in the map costs time, never
  safety. The change is the working tree against where it left main (the merge base with
  `origin/main`, or `main`), uncommitted and untracked files included.
- **Two tiers.** A change waits only for checks that are quick: 10 seconds or less, typically
  (`[checks] merge_seconds`), or with a `ceiling` of their own when a change can't do without
  them (the Rust tests, clippy). The rest are deep (`[deep]` in `gates.toml`, every measure, the
  whole browser suite): `just gate --all` runs them. Run that before a release, and on main on a
  schedule; what fails there was merged by a change whose own checks passed.
- **A deep check runs before a merge all the same** for the change that adds it or edits its
  command (it can't merge having never passed), for a change to its `merge_paths` (`gates.toml`:
  `06.openapi.live` for `api/openapi.json`), and when its scripts pin a JSON key or a value that
  the change alters (`tools/checks/deep_pins.py`, at most three).
- **Of the browser suite,** a change runs the spec files it adds or edits and the tests of the
  others that pin what it changes (`tools/checks/e2e_pins.py`), each once. The whole suite, each
  test three times, is deep.
- **Setup steps** (the builds, the Rust tests' list, the web unit tests' report) run first,
  whenever a check that needs one is to run.
- **Salsa's own H.264 is a second build.** It is a cargo feature, `h264`, that no shipped build
  has, and the checks run the build that ships. What only a build with the feature does (`salsa
  frame`'s decoding of an RDP host's AVC, the OpenH264 encoder's Rust tests, the e2e tests on the
  `video` server) runs against `tools/checks/h264-build.sh`'s, in `target/h264`: gate 36's step
  `36.build.h264`, which its deep lines and the whole browser suite need. A change waits for that
  build only when it edits one of those lines, or when a test it runs is on that server.
  `desktop.h264.feature` holds, before every merge, that the shipped builds don't have the feature.

`tools/checks/discover.py`'s text has the rules in full, and `just gate --plan` says what they
come to for a change.

`tools/checks/line NAME` runs and times one gate line (old against new with `--at`), and
`tools/checks/line --plan` runs the plan's lines that need no build, in seconds, before a first
`just gate`. `tools/checks/passes NAME` lists a check's last passes and what the machine was doing
during each.

## Where a run's files are

A run's directory is `target/gate/checks/<time>-<commit or dirty>/` (`GATE_STATE` names another
place than `target/gate`; `just gate` ends with the path). Nothing prunes it: delete old runs when
they are in the way.

- `logs/NAME.log`: each check's output. For a gate's line it ends with the line's own logs.
- `logs/vm-pauses.log`: on a virtual machine, each time the host stopped the whole VM while the
  run's checks ran, and the stretches the machine ran slow or part of it stood still
  (`tools/vm-pauses`). A failed line's or e2e try's log ends with those that overlapped it, or
  says none did: a check that fails in such a pause leaves nothing else to show it.
- `tmp/<gate>/`: the scratch (`$GATE_TMP`) of that gate's **failed** lines, and of what runs alone
  (the measures). A check's scratch is in RAM while it runs (`<run>/scratch/<gate>/` points
  there) and is deleted when the line passes: a disk can stall for seconds while a build flushes,
  and a check that syncs a write there fails a time limit for no
  fault of the code. `gate-line.sh` has the rules, and the `scratch.*` checks hold them.
  `GATE_KEEP_TMP=1 just gate --only NAME` keeps a passing line's scratch too, to compare a pass
  with a failure.
- `tmp/e2e/try-N/`: what Playwright kept of the e2e check's try N when it failed (each failed
  test's `error-context.md`, its `trace.zip`, what it saved with `testInfo.outputPath`). The
  failed try's log ends with that directory and the failed tests' names; a try that passes leaves
  nothing. `npx playwright show-trace` opens a trace.
- `summary.json`: the run's results. Each is also a line of `target/gate/results.jsonl`.

`just e2e` keeps the same of each of its runs in `web/e2e-runs/STAMP/` (`tools/e2e-run/e2e-run`):
its output, Playwright's `test-results/`, its `vm-pauses.log`. The newest 5 runs are kept.

## What a check is run with

`GATE_ROOT` (the checkout), `GATE_SCOPE` (`merge`, `main` for `--all`, `only`), `GATE_CHANGED` (a
file of the change's paths), `GATE_AREAS`, `GATE_CHECK` (its name), `GATE_RUN_DIR` and
`GATE_RUN_LOGS` (the run's directory and its `logs/`), and a `TMPDIR` of the run's own. A gate's
line has `REPO_ROOT`, `GATE_DIR` (its gate's directory) and `GATE_TMP` (its scratch) too:
`tools/checks/gatelib.sh` lists them.

Two more are yours to set. `SALSA_SLOT=N`, in a second checkout of the repository, moves every
port a recipe or a tool listens on 100 × N up and gives its state directories a `-slotN` suffix,
so that two checkouts run side by side. `GATE_TURN` names a command that serializes heavy runs
(`just gate`, `just e2e`, a browser walk, a measure) on a machine several checkouts share;
`tools/checks/turn` says what it is given. Unset, nothing waits for anything.

## Room in the app's size budgets

`53.bundle` fails at a limit and says nothing before, so two changes that each had room can merge
side by side and leave main over it. Room is made by a change of its own, before the change that
needs it:

- **`just bundle-size`** (`web/scripts/bundle-size.mjs`, seconds) shows each budget's size and
  room (53.bundle's, and 52.bundle's: the packages' and the WebAssembly), `NEAR` on one with
  under 2% of its limit left, and what each counts: its files and their largest modules (`--all`:
  all of them). `--against REV` says where a change's bytes went.
- **`53.bundle.room`** (`web/scripts/bundle-room.mjs`) fails the change that takes a budget from
  2% of room or more to under it, with the bytes it uses. The change makes the room, or records
  who will: a line `#ISSUE makes-room: KEY` in `web/bundle-room.txt` answers for that budget. A
  budget that was NEAR on main already isn't the change's, and passes.
- **`53.bundle.once`** (`checks/53-the-app-shell-design-system/bundle-once.sh`) fails the change that puts a module of
  over 0.5 kB in two of the app's chunks, naming it and the chunks. A module that has to stay in
  two is named in the script, with the reason.
- `checks/bundle-room/` holds both tools' tests. The limits are in gate 53's `metric bundle`
  lines: raising one is a decision, not a fix.

## Adding a check

- **A unit or integration test:** beside the code. `00.rust.test` and `00.web.unit` run them.
  A Rust test that runs for 180 s is ended and fails (`.config/nextest.toml`).
- **An end-to-end test:** a spec file in `web/tests/e2e/`. Name it so that an area's globs claim
  it (`app-*`, `desktop*`, `terminal*`), or add it to an area's paths. `map.lint` fails otherwise.
  A change runs it once; the whole suite runs it three times, with every other spec file. So run
  it three times yourself (`just e2e FILE --repeat-each=3`): a test that fails one time in three
  is a failure of the next run of every check.
- **A black-box check:** a line in `checks/<area>/gate.sh`, with its script beside it:

  ```bash
  #!/usr/bin/env bash
  # areas: recording        (more areas than the directory's name, if it has them)
  source "$REPO_ROOT/tools/checks/gatelib.sh"
  C="$GATE_DIR"
  export SALSA_BIN="$REPO_ROOT/target/release/salsa" SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"
  check retention.expires --timeout 300 -- bash "$C/expires.sh"
  ```

  The lines of one gate file run in order, one at a time; gate files run side by side. So a
  check must hold up beside other gates' checks: take a free port, and wait with a deadline.
  What the line needs of its own is an entry in `tools/checks/gates.toml`,
  `[lines."<area>.<line>"]`, and no edit to `discover.py`: `areas` beyond the gate's, `build =
  false` (it runs no release binary, and `tools/checks/line --plan` runs it before a first `just
  gate`), `ceiling = SECONDS` (it typically takes over 10 s and a change can't do without it: say
  why beside it), `serial = true` (it can't run beside other checks, so it runs alone after
  them), `needs = ["<area>.<line>"]` (it runs what that `check` line of its gate, above it,
  built: the line named becomes a setup step), `needs = ["00.web.install"]` (it runs tsc or
  Playwright from `node_modules`, and no release binary). One that takes over 10 s and can wait
  for a run of every check goes in `[deep]` there.
  A line that requires Rust tests is `check WHAT.tests-required -- bash "$C0/require-rust-tests.sh" TEST…`,
  written so (not inside a `bash -c`): `discover.py` then gives it the step that lists the tests.
  One that requires web unit tests is `check WHAT.web.unit-required -- bash "$C0/require-web-tests.sh"
  "FILE: TITLE"…` (FILE is the test file's name, or its path under web/), and reads the run's one
  run of them. The names end so, each line reads one of the two, and both stay above the gate's
  measures: `map.lint` fails the change that adds one otherwise, and says what to rename it to.
- **A performance limit:** a `measure` line and its `metric` lines, in the same file. Only a run
  of every check has it, and the change that adds it (or edits its command or a metric), once.
- **A size limit** (a bundle's bytes, or anything else that is the same on every run of the same
  code): a `budget` line and its `metric` lines. It is a measure that runs before a merge, so it
  must time nothing and read only what the build left.
- **A new file of the checks' own tooling** (`tools/checks/`): give it an area in
  `tools/checks/areas.toml` (`core`, if it decides which checks run and how). `map.lint` says so.

## The places a change of contract touches

A change that adds an API operation, bumps the store's schema, adds an IPC variant or changes what
the shell polls touches these places. Each is a second copy kept on purpose, so that such a change
has to say so; the check that fails when one is missed is beside it. What a check can read from
the one source, it reads: the list holds only what stays a copy.

- **Bumps the store's schema** (`crates/salsa-control/src/store.rs`): a migration, which takes
  no number of its own. It is a file, `crates/salsa-control/src/store/migrations/NAME.sql`,
  named by what it adds (`agent_claims`, its comment at its head), and one line at the end of
  `MIGRATIONS`: `migration!("NAME"),`. Its version is its place in the list, which the runner
  writes: the SQL writes no `user_version`, and a test that needs the store just before it asks
  `store::version_of("NAME") - 1` (`sqlite_at(&conn, …)` makes a SQLite store at a version,
  `Store::set_version` lowers one on either store), a gate line `tools/checks/schema_version.py
  --of NAME`. So two changes that each add one conflict at the two lists' last lines only: keep
  both, main's first, and nothing else changes. `SCHEMA_V1` to `SCHEMA_V45` (`NUMBERED`)
  are from before and keep their numbers. `store.versions` refuses a migration after them named
  or written by its number, and a test or gate line that writes a later version by number (it
  says the name to ask for). `SCHEMA_VERSION` is the list's length: the Rust tests use it, and
  the gate scripts that compare a store with it (gates 11, 13, 14, 17, 21, 22 and 40) read it, and
  the tables, from `tools/checks/schema_version.py` (`schema.helper` fails when store.rs no longer
  has that shape; a change to store.rs or the helper runs those lines and it before it merges,
  area `schema`). The table list of `store_creates_and_migrates_schema`, in store.rs
  (`00.rust.test`), is the one copy: its tests' `TABLES`, which the Postgres tests below count
  their tables by too. A new column of `targets` changes the column lists of `11.store.migrate`,
  `14.static.gone`, `21.policy.cli` and `40.krb.targets` (some read them by position from the
  end).
  **And its Postgres half:** the same change written for Postgres, `NAME.postgres.sql` beside it
  (a text column `COLLATE "C"`, `BIGINT` for `INTEGER`, `BYTEA` for `BLOB`: the head of
  `crates/salsa-control/src/store/postgres.rs` says how SQLite's schema reads there), and
  `migration!("NAME", postgres),` at the end of that file's `MIGRATIONS`. The build fails while
  the two lists differ in length, `store.seam` says which migration has one half only (or the
  lists in two orders) before anything compiles, and `schema_is_the_same_on_both_stores`
  (`00.rust.test`) compares what the two leave: tables, columns in order, keys, defaults, indexes.
  **And it keeps the salsa before it running:** while a cluster is
  upgraded node by node, the nodes not yet upgraded run on the store the first upgraded one
  migrated, two adjoining versions on one store (the store keeps the oldest version it takes, the
  one it was at before the upgrade). So a migration adds: tables, columns that may be NULL or have
  a default, indexes, data, and a unique index or a constraint (UNIQUE, CHECK, a key) on a
  table of its own alone. What it would remove or change (a table, a column, an index, a name, a
  column's type, NOT NULL, a default) the older salsa may still read, so it goes in three steps:
  a change stops reading and writing it; a migration merges after that change (any migration); then
  a later migration removes it, its first line `-- removes what no salsa since NAME reads`, NAME
  that migration, in both halves. The store it is applied to
  takes no salsa older than NAME's version (store.rs, `REMOVES`), so an upgrade from one older
  is refused while a node of it runs, saying which to upgrade first. `store.rolling`
  (`checks/store/rolling.py`) fails a migration after store.rs's `ROLLING_AFTER` that breaks the
  rule, saying it; those up to it are from before, and each takes its own version's salsa alone.
- **Writes SQL in a store module** (`crates/salsa-control/src/*.rs`): through `crate::db`, the
  seam, never rusqlite or a Postgres client (`store.seam`). One dialect, SQLite's, kept to what
  both stores mean alike: `crates/salsa-control/src/db/mod.rs` lists what to mind, and
  `db/translate.rs` what the seam spells for Postgres. Every test of salsa-control runs on both
  stores with nothing written for it: `every_test_of_this_crate_passes_on_postgres`
  (`00.rust.test`) runs the crate's test binary again on a throwaway Postgres, where a store a
  test opens by its directory is a schema of that server. To see one fail there:
  `nix develop -c tools/pg-scratch run -- cargo nextest run -p salsa-control NAME`. A test of
  what only a SQLite file has (an older version made by hand, the file's mode) opens it with
  `Store::open_sqlite`, or makes its `salsa.db` first: a directory that holds one is a SQLite
  store on any run.
- **Adds an API operation** (`api/openapi.json`, served by `crates/salsa-edge`):
  - the contract: the operation, and in `info.description` the codes' list and the
    **Conventions.** paragraph when it follows them (`06.openapi.valid`);
  - gate 06's `openapi.py` (`checks/06-interactive-jobs/`): `OPERATIONS` (its statuses), `BODIES`, `REQUEST_SCHEMAS` and
    `RESPONSE_SCHEMAS`, `PROBLEM`, `SECURITY`, a flow that reaches each status, and `limited`
    (`06.openapi.valid`; the flows are `06.openapi.live`, which a change to the contract runs
    before it merges, about 20 s);
  - the path and operation counts in `crates/salsa-edge/src/api.rs`'s tests (`00.rust.test`);
  - the clients generated from it, `just sdk-gen` (`48.sdk.generated`, `53.api.generated`). A
    merge regenerates them itself when the spec merges cleanly (`tools/merge-sdk`, `merge-sdk.unit`);
  - a route outside `/api/v1` with no token or session: gate 10's `routes.sh` (`10.auth.routes`),
    and for an `/auth/` route gate 53's `rules.py` (`53.app.rules`);
  - the API's version, `info.version`: the first addition since the last release needs a new one,
    and a breaking change a new minor one before 1.0.0 (`embed.stability.released`, which prints
    what changed and the version it wants; `api/released/README.md` says what to raise). Never
    `stability.py record`: that says a release was made.
- **Changes what a package exports** (`web/packages/*/api/*.api.d.ts`, `npm --prefix web run
  api`): the same check holds the two packages' one version to it, and the same README says where
  that version is written.
- **Adds an IPC variant** (`crates/salsa-ipc`): append it to its enum (postcard numbers variants
  in order), bump the channel's version constant with a line in its doc, and the version's one
  pin in `ipc_channels_check_versions` (`00.rust.test`). The tests' stand-ins in Python take their
  tags from `salsa_ipc::tag`, so nothing else changes.
- **Changes what the app calls** (an operation the shell polls, or a page's first load): the exact
  lists of operations the contract walks reach, in `web/tests/e2e/app-contract.spec.ts` and
  `app-workspace.spec.ts`. They are in the deep `e2e` run, and a change runs a spec file only
  when it edits it, so run them: `just e2e app-contract.spec.ts app-workspace.spec.ts`.

#!/usr/bin/env bash
# The embed area's black-box checks (checks/README.md): the embed kit.
# areas: embed docs
# (docs: the embedder's guide, docs/guides/embedding.md, whose snippets this file checks.)
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"

# The embed kit's required Rust tests (they run in 00.rust.test): an embedder's backend, a
# service principal with DPoP, starts, follows and stops runs of its own with its roles' providers
# and targets; a person's run is 404 to it, and its to her; it plays its runs' recordings; a kill
# of it stops them. Its e2e tests are embed-kit.spec.ts.
check kit.tests-required -- bash "$C0/require-rust-tests.sh" a_service_principal_runs_agents_of_its_own

# The tests of the guide's own checks (snippets.py, shots.py, theme.py): a snippet that differs
# from its file, or names none, fails. Every test_*.py beside this file but test_stability.py:
# stability.breaks, below, is that file's line, and runs with this one (they are one gate's). Run
# here too, it would be 3.6 of this line's 3.8 s, twice in every run; a test file added here is this
# line's without a word.
check guide.unit --timeout 60 -- bash -c '
  cd "$1" || exit 2
  tests=()
  for f in test_*.py; do [[ $f == test_stability.py ]] || tests+=("${f%.py}"); done
  exec python3 -m unittest "${tests[@]}"' guide.unit "$C"
# The embedder's guide: every code block is a run of the lines of the file it names, so the e2e
# tests that run the plain example run the guide's code.
check guide.snippets --timeout 60 -- python3 -I "$C/snippets.py"
# The same, black-box in login mode (runs.sh): a service principal's providers are its roles'; its
# run, held on a prod target, is 404 to a person and decided in place by the principal; a person's
# run is 404 to it; and it stops its own.
check kit.runs --timeout 600 -- bash "$C/runs.sh"
# The iframe page (frame.sh): /embed/frame's frame-ancestors are the origins [embed] lists, exactly,
# and 'none' without it; every other page's are 'none'; /swp/embed refuses another origin's upgrade,
# and every one without [embed].
check frame.ancestors --timeout 120 -- bash "$C/frame.sh"
# The guide's pictures (shots.py): each is a file, and a test takes it (guideShot in
# web/tests/e2e/embed-shots.ts), so that `just guide-shots` takes it again.
check guide.shots --timeout 60 -- python3 -I "$C/shots.py"
# Watching an embedder's agent, and a kill (watch.sh), black-box in login mode: a service
# principal's view ticket for its run's desktop joins it from the listed origin as a viewer, and is
# refused from Salsa's own; another principal's run's desktop is not_found to it; a kill of it ends
# its open embed sessions (revoked), its run's session, and refuses its tickets, while another
# principal's run goes on.
check kit.watch --timeout 600 -- bash "$C/watch.sh"
# Its Rust tests: who may mint a view, a view's slot at the connection, the kill's end of the
# principal's embed sessions, and its tickets minted before the kill attaching nothing after it.
check watch.tests-required -- bash "$C0/require-rust-tests.sh" \
  an_embed_view_is_minted_only_for_a_desktop_the_principals_agent_drives \
  an_embed_view_watches_a_desktop_its_agent_drives a_kill_of_the_principal_ends_its_open_embed_sessions \
  a_killed_embedders_tickets_attach_nothing
# Theming (theme.py): every custom property the elements' code reads is in the guide's "Theming"
# table, and each the table lists is read. Its own tests run in guide.unit.
check guide.theme --timeout 60 -- python3 -I "$C/theme.py"
# The elements beyond the viewer (surface.py): <salsa-targets>, <salsa-recordings>,
# <salsa-confirmations> and <salsa-agent> are in @salsa/elements' API report with their host
# functions, and so is the entry @salsa/elements/lists; what <salsa-agent> gained for the app's
# panel is in the report and named in the package's README. Their e2e tests are
# embed-elements.spec.ts.
check elements.surface --timeout 60 -- python3 -I "$C/surface.py"
# The embedder's users and the events stream (events.sh), black-box in login mode: a ticket for a
# host's user with a role opens a target the role has, and reaches none outside it (not_found); a
# role the service principal may not grant is forbidden. The principal follows its events
# (embed_events) through its embed session's start and end, its run's session, a pending
# confirmation it decides and the run's states to done; another principal's are never in it. Across
# a restart, an `after` from before it says missed, skips no new event, and has the sessions open
# now.
check kit.events --timeout 600 -- bash "$C/events.sh"
# Its Rust tests: who may grant which role, and what a role reaches; the stream's owner, order, wait
# and what it missed (a restart's too); the sessions open now; and a run's states reaching it.
check events.tests-required -- bash "$C0/require-rust-tests.sh" \
  an_embedders_user_reaches_only_their_roles_targets an_embedder_follows_its_own_events \
  an_owner_reads_its_own_events_after_a_seq what_was_dropped_or_lost_to_a_restart_is_missed \
  a_runs_states_reach_its_owners_stream an_after_from_before_a_restart_misses_nothing_new \
  a_follower_that_starts_or_missed_gets_the_open_sessions
# Everything the app does, headless: a walk of every call the app makes
# (web/scripts/app-operations.ts) finds each one's operation in api/openapi.json, and fails on one
# the contract doesn't have; each takes DPoP, for an embedder's backend, or its HEADLESS entry says
# why the backend needn't. The one the guide's <salsa-agent> source needed, agent_session_lease,
# takes DPoP for the principal's runs' sessions (its Rust test).
# (Named as test_discover.py asks of a line that reads the web unit tests' report, and below of
# one that reads the Rust tests' list.)
check headless.web.unit-required -- bash "$C0/require-web-tests.sh" \
  "app-operations.test.ts: an app call that names an operation the contract doesn't have fails, with where it is" \
  "app-operations.test.ts: the app: every call it makes is an operation of the contract, and an embedder's backend makes it with DPoP or needn't"
check headless.lease.tests-required -- bash "$C0/require-rust-tests.sh" an_embedder_pauses_and_hands_back_its_runs_sessions
# The packages as tarballs (packages.sh): web/scripts/pack-packages.mjs packs @salsa/client,
# @salsa/elements and @salsa/api; installed from the tarballs alone into an empty project (offline,
# from an empty cache), they are the three packages and nothing else, each with its licence, the
# notices of what it bundles, and the files a session or a backend loads as built; a typed host and
# the plain example type-check against them with the packages' declarations checked too, and the
# example's pages build; a typed backend on Node (backend.ts) lists targets through @salsa/api with
# a fetch that adds DPoP headers, type-checked and then run against a stand-in that checks each
# proof. @salsa/client's notices name every crate cargo tree links into the codecs' WebAssembly,
# each with its licence's text, and Ghostty (packages/notices.mjs); and the Rust standard library
# that WebAssembly links, held to the toolchain's sysroot (each crate at the version its rlib
# names), and Zig's and Unicode's works in ghostty-vt.wasm. The script's own tests are
# pack-packages.test.ts.
check packages.install --timeout 300 -- bash "$C/packages.sh"
check packages.web.unit-required -- bash "$C0/require-web-tests.sh" \
  "pack-packages.test.ts: a published manifest: no dependency a host would have to fetch, nothing of the workspace, no internal entry" \
  "pack-packages.test.ts: a manifest is refused for a dependency that is neither bundled nor packed, a loose range, or an export outside dist/" \
  "pack-packages.test.ts: @salsa/api's published manifest: the exports of its publishConfig, in dist/, not its workspace's sources; its version the API's" \
  "pack-packages.test.ts: every dependency a workspace manifest names is bundled with a notice, or is the other package" \
  "pack-packages.test.ts: the notices of a package that carries no work of others say so" \
  "pack-packages.test.ts: the notices name each work, its version and licence, where it is, and carry the licence whole" \
  "pack-packages.test.ts: a crate's licence text: the first of a choice that ships, every part of an AND, read by what the text says" \
  "pack-packages.test.ts: the pack fails for a crate linked into the codecs with no licence text, naming it" \
  "pack-packages.test.ts: @salsa/client's notices take in the codecs' crates and Ghostty, pinned to the ghostty-web that builds it" \
  "pack-packages.test.ts: the Rust standard library's notices: the pack fails on a rustc they aren't of, or a standard library with a crate they don't name" \
  "pack-packages.test.ts: a tarball carries the declarations its entries reach, and no others"
# Stability (stability.py): what a host depends on (the packages' API reports, api/openapi.json)
# against the last release (api/released/), by the rule of the guide's "Versions and what stays
# stable": a breaking change needs a new major version (before 1.0.0, a new minor one), an addition
# a new version. It passes on a tree whose versions fit what changed, and whose @salsa/api has the
# API's version (`just sdk-gen` writes it).
check stability.released --timeout 120 -- python3 -I "$C/stability.py"
# Its tests (test_stability.py, which this line alone runs): what is breaking in a report and in the
# contract; the version rule; and, on a copy of this tree, the check failing on a removed export
# (TicketError) and a removed operation (embed_ticket) until the version says it breaks, and on an
# API version @salsa/api doesn't have until `api-version` writes it.
check stability.breaks --timeout 120 -- python3 -m unittest discover -s "$C" -p 'test_stability.py'
# A recording read from a host's page with a playback grant (playback.sh), black-box in --dev: CORS
# on a recording's records and cast for the origin [embed] lists and no other, and a grant for one
# recording refused for another. Its Rust test, through the router; its e2e test is
# embed-kit.spec.ts's first (the plain example plays a recording by a grant, none of its bytes
# through the backend).
check kit.playback --timeout 120 -- bash "$C/playback.sh"
check playback.tests-required -- bash "$C0/require-rust-tests.sh" a_playback_grant_reads_its_recording_alone_from_a_listed_origin

#!/usr/bin/env bash
# Gate 52: Embeddable viewer: the client library and its elements. Run with
# `just gate`. Line types: tools/checks/gatelib.sh.
# - Gate 00 installs and builds the web workspace (the two packages' dist/ first, then the
#   page), type-checks and unit-tests it, builds the release binaries and runs the whole e2e suite
#   three times: the page's tests through @salsa/client, and embed.spec.ts and embed-perf.spec.ts
#   against the plain example on a second origin.
# - This gate checks the packages (their layout, what each part of web/ imports, their dist/, their
#   API reports), that Salsa's page runs on the package, and embed
#   tickets and the origin rule black-box; it measures an embedded session's first picture and the
#   bundles' sizes.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# Required tests exist as real tests that aren't ignored. They run in gate 00's rust.test, web.unit
# and e2e checks.
check tests.required -- bash "$C0/require-rust-tests.sh" \
  embed_config_takes_exact_origins_and_principal_names \
  an_embed_ticket_carries_its_principal_user_and_key an_embed_claim_is_refused_on_join_and_view_tickets \
  a_listed_origin_takes_only_embed_tickets an_embed_ticket_is_refused_from_any_other_origin \
  embed_tickets_are_minted_only_for_listed_principals \
  an_embed_resume_for_another_user_or_principal_is_not_found \
  an_embed_session_records_its_user_in_the_audit_and_the_recording
check web.unit-required -- bash "$C/web-unit-required.sh"
check e2e.required -- bash "$C/e2e-required.sh"

# The two packages: the workspace and each package.json; what web/src, each package and the
# example may import; every web unit test file run; each package type-checked with its own
# tsconfig; their dist/ files; the API reports current and declaring the public surface.
check packages.layout -- python3 -I "$C/packages.py" layout
check packages.imports -- python3 -I "$C/packages.py" imports
check packages.units -- python3 -I "$C/packages.py" units
check packages.typecheck -- bash -c 'npm --prefix web -w @salsa/client run typecheck && npm --prefix web -w @salsa/elements run typecheck'
check packages.dist -- python3 -I "$C/packages.py" dist
check api.reports -- bash "$C/api.sh"

# Salsa's page runs on the package: the app makes no worker or WebAssembly module, the packages
# call none of Salsa's HTTP paths.
check page.uses-client -- python3 -I "$C/page.py" uses-client

# Embed tickets and the origin rule, black-box in --dev and login mode.
check embed.origins --timeout 600 -- bash "$C/origins.sh"

# The room the bundles' budgets have left (`budget bundle`, below, has the limits): a change that
# takes one from 2% of its limit or more to under it is told here, before it merges, with the bytes it
# uses, unless a line of web/bundle-room.txt says who makes the room (`makes-room: KEY`), as 53.bundle.room tells
# the app's (web/scripts/bundle-room.mjs says why and how; checks/bundle-room/ has its tests).
# elements_js_kb stood 3 bytes under its 36 kB with nothing said. Before the measure, since
# a check after a measure is main's alone.
check bundle.room --timeout 300 -- node "$REPO_ROOT/web/scripts/bundle-room.mjs" --packages

# An embedded session's first picture: 22 connects of each element on the plain example, the first
# two left out, every CPU kept awake. The plan's T4 is a LAN target on the lab rig; these are the
# reference machine's limits.
measure embed --timeout 600 -- bash "$C/embed-perf.sh"
metric embed embed_ssh_ready_p50 .ssh_ready_ms.p50 le 250 ms "T4: SSH < 0.5 s (LAN, p50); connect() to salsa-ready (the first paint), the ticket from the example's backend; expected about 140 ms (gate 51's click to first paint, 128 ms, and the backend's call)"
metric embed embed_ssh_ready_p95 .ssh_ready_ms.p95 le 500 ms "T4: SSH < 0.5 s (LAN, p50)"
metric embed embed_vnc_ready_p50 .vnc_ready_ms.p50 le 750 ms "T4: time to first frame, whose desktop figure is RDP's < 1.5 s (LAN, p50); the page's own VNC first frame stays at gates 24 and 25's 500 ms, and this adds the backend's ticket call and a new session's workers. connect() to salsa-ready (the first present) of a 1024x768 vnc testenv; expected about 380 ms (gate 25's v_first_frame_p50, 366 ms)"
metric embed embed_vnc_ready_p95 .vnc_ready_ms.p95 le 1500 ms "T4, as above"
metric embed embed_samples .samples ge 40 connects "20 of each element"

# The bundles, gzip -9, in kB. Sizes don't vary between runs, so these are budgets over today's,
# and a `budget` line: it runs before a merge, so the change that grows a bundle past its limit is
# the one told. The two JavaScript limits were 320 while each bundle carried ghostty-web's unused
# base64 copy of its WebAssembly (165 kB gzipped); the builds leave it out now
# (web/scripts/ghostty-wasm.ts), and the limits came down by 170 with it.
budget bundle -- bash "$C/bundle.sh"
metric bundle client_js_kb .client_js_kb le 150 kB "@salsa/client's dist JavaScript, ghostty-web and fzstd included; 96 without ghostty-web's embedded WebAssembly (261 with it)"
metric bundle client_wasm_kb .client_wasm_kb le 220 kB "its two WebAssembly modules: 218, the codecs' without its name section; 9 of them are the packed display stream's zstd decoder and the run-length Planar one"
# elements_js_kb was 30 while salsa-elements.js imported the lists from salsa-lists.js: it is one
# self-contained file, with its own copy of the lists that salsa-lists.js has, and the two files
# came to 33.2 (24.4 and 8.8) where they were about 25.5 importing one from the other. The
# packages' build minifies the shadow roots' styles, as the app's does (35.95 to 35.05).
# At this limit? Importing ./salsa-lists.js again would take the two from 36.0 to about 28.6 (measured).
# It costs a host its one file: it must serve both, side by side and of one version, or no element is
# defined. That is a promise to embedders (the package's README, docs/guides/embedding.md), kept
# until a feature needs the room. A part of the agent loaded when used makes none: every file counts.
metric bundle elements_js_kb .elements_js_kb le 36 kB "@salsa/elements' dist JavaScript, both files (salsa-elements.js, which has the lists too, and salsa-lists.js), without @salsa/client"
# The old page's JavaScript (page_js_kb, 150 kB) went with the page; the app's has gate 53's
# budgets (53.bundle).
metric bundle page_wasm_kb .page_wasm_kb le 220 kB "Salsa's page's WebAssembly, the app's (its client assets): 218"

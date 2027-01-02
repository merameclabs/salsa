#!/usr/bin/env bash
# Gate 53: The app: shell, design system and sign-in. Run with `just gate`. Line
# types: tools/checks/gatelib.sh.
# - Gate 00 installs and builds the web workspace (the packages' dist/, the old page, the
#   live view, then the app into web/dist/app), type-checks and unit-tests it (the app's and
#   @salsa/api's tests included), builds the release binaries, and runs the whole e2e suite three
#   times: the old page's tests unchanged, and the app's app-*.spec.ts.
# - Gate 06's openapi.valid and openapi.live check the five new operations with the agent API's.
# - This gate checks the app's layout and serving, the sign-in's return_to, the session scheme and
#   the API's conventions black-box, the generated client, the product rules and the messages lint;
#   it measures the app's home and a terminal's first picture, and the app's bundles.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# Required tests exist as real tests that aren't ignored. They run in gate 00's rust.test, web.unit
# and e2e checks.
check tests.required -- bash "$C0/require-rust-tests.sh" \
  the_conventions_operations_answer_problem_details \
  a_browser_session_reaches_only_the_operations_that_name_it \
  me_describes_the_caller target_list_filters_and_pages_with_a_cursor \
  target_get_hides_what_the_caller_may_not_use a_launch_and_its_redeem_hand_off_a_ticket \
  the_app_is_served_at_app_with_deep_links oidc_return_to_brings_the_browser_back_to_the_app
check web.unit-required -- bash "$C/web-unit-required.sh"
check e2e.required -- bash "$C/e2e-required.sh"

# The app's files, @salsa/api's package, the workspace's scripts, exact versions and licences, and
# web-app.md's sections.
check app.layout -- python3 -I "$C/layout.py"

# Serving the app at /app/ and the sign-in's return_to, black-box in --dev and in login mode with
# the test IdP.
check app.serve --timeout 600 -- bash "$C/serve.sh"

# The session scheme and the launch's hand-off, black-box: a signed-in browser in login mode, and
# --dev's browser.
check api.session --timeout 600 -- bash "$C/session.sh"

# The API's conventions: every operation whose errors are problem details follows them, in the
# document; and paging, filters and errors on a --dev server with 60 more targets.
check api.conventions --timeout 600 -- bash "$C/conventions.sh"

# @salsa/api is the generator's output for api/openapi.json.
check api.generated -- python3 -I "$REPO_ROOT/sdk/python/gen.py" --check --lang typescript \
  "$REPO_ROOT/api/openapi.json" "$REPO_ROOT/web/packages/api/src/api.ts"

# The product rules, statically; the e2e test app-contract.spec.ts checks every request of a full
# walk.
check app.rules -- python3 -I "$C/rules.py"

# Messages: the lint passes on the app, and fails on each of its rules in a fixture.
check app.messages -- bash "$C/messages.sh"

# The room the app's budgets have left (`budget bundle`, below, has the limits): a change that takes
# one from 2% of its limit or more to under it is told here, before it merges, with the bytes it uses
# (main's web/, at `git merge-base`, is built in the scratch to compare), unless a line of
# web/bundle-room.txt says who makes the room (`makes-room: KEY`). web/scripts/bundle-room.mjs says why and how;
# checks/bundle-room/ has its tests. It is here, not beside the budget, because a check after a
# measure is main's alone.
check bundle.room --timeout 300 -- node "$REPO_ROOT/web/scripts/bundle-room.mjs"

# No module of over 0.5 kB is in two of the app's chunks (ui.ts was, in two dist files of
# @salsa/elements, and Vite's preload helper, 3.5 kB of app_js_kb between them, and nothing
# failed). `just bundle-size --json` on this build says so. Before the measure, as bundle.room is.
check bundle.once --timeout 300 -- bash "$C/bundle-once.sh"

# The app's build leaves the elements' English words out (1.6 kB of app_js_kb):
# web/vite.app.config.ts defines __SALSA_ELEMENTS_WORDS__ false, and no chunk of web/dist/app still
# asks for it. Before the measure, as bundle.room is.
check bundle.words --timeout 60 -- bash "$C/bundle-words.sh"

# The app's build leaves <salsa-confirmations> out, which it never shows (1.0 kB of app_js_kb):
# web/vite.app.config.ts defines __SALSA_ELEMENTS_CONFIRMATIONS__ false, and no chunk of
# web/dist/app names it or the tag.
check bundle.confirmations --timeout 60 -- bash "$C/bundle-confirmations.sh"

# The app's home and a terminal's first picture (the @app-perf test), 22 of each, the first two
# left out, every CPU kept awake. T4 is a LAN target on the lab rig; these are the reference
# machine's limits.
measure app --timeout 900 -- bash "$C/app-perf.sh"
metric app app_home_ready_p50 .home_ready_ms.p50 le 400 ms "none: the app's shell; navigation to /app/ until home's first list renders; expected about 150 ms"
metric app app_home_ready_p95 .home_ready_ms.p95 le 800 ms "none: the app's shell"
metric app app_ssh_open_p50 .ssh_open_ms.p50 le 400 ms "T4: SSH < 0.5 s (LAN, p50); a click on a target until salsa-ready (the first paint); expected about 200 ms (gate 52's embedded terminal, 140 ms, with target_get and the lazy chunk)"
metric app app_ssh_open_p95 .ssh_open_ms.p95 le 800 ms "T4: SSH < 0.5 s (LAN, p50)"
metric app app_samples .samples ge 40 samples "20 of each"

# The app's bundles, gzip -9, in kB. Sizes don't vary between runs, so these are budgets, and a
# `budget` line: it runs before a merge, so the change that grows the app past a limit is the
# one told (as a measure it ran on main alone, and app_js_kb passed 300 unseen).
# app_js_kb's limit was 300 while the session's chunk carried ghostty-web's unused base64 copy of
# its WebAssembly (165 kB gzipped); the client's build leaves it out now
# (web/scripts/ghostty-wasm.ts), and the limit came down by 100: the app's own code, 17 kB when
# the limit was set, is 83 with the views added since. `bundle.room`, above, tells the change that
# leaves one of these under 2% of room.
# The catalogue's words load with the views that use them (web/scripts/catalogue-split.ts), so the
# entry keeps only its own (58.98 to 43.39 kB). app_js_kb's limit was raised to 230, then to 250,
# to 260 and to 280, each once no more room was found that changes nothing a person sees, and to 350
# when file transfers came, with room for what comes next: the app's whole JavaScript grows with each feature, and the entry's is the budget a person feels, which stays at
# 60.
budget bundle -- bash "$C/bundle.sh"
metric bundle app_entry_js_kb .app_entry_js_kb le 60 kB "the JavaScript /app/ loads before any session (its module, its modulepreloads and their static imports); 44 with the views added since (Preact's 5, the shell, home and sign-in were 15); 60.0 before, 54.3 with the views a first paint doesn't need in chunks of their own, 43.4 with their words in those chunks too; \`just bundle-size\` lists its largest modules"
metric bundle app_js_kb .app_js_kb le 350 kB "all of the app's JavaScript but the client's assets; 142: the session chunk carries @salsa/client (59 kB without ghostty-web's embedded WebAssembly), the app's own code is 83; the limit was raised from 200 to 230, to 250, to 260, to 280 and to 350: the whole grows with each feature, and app_entry_js_kb is the budget held tight"
metric bundle app_css_kb .app_css_kb le 16 kB "the app's CSS; expected under 6"

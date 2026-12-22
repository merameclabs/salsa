#!/usr/bin/env bash
# The tools that show and hold the room of the bundles' budgets (53.bundle's limits, and
# 52.bundle's): web/scripts/bundle-room.mjs, which is gate 53's line `bundle.room` and gate 52's (a
# change that takes one of the bundles' budgets under 2% of room is told before it merges), and `just bundle-size`
# (web/scripts/bundle-size.mjs), on the build as it is, with where a change's bytes went. They run for a change to the scripts or to how web/ is built (the area
# `bundle-room`), not for every change to the app. And that the build itself, run again on the same
# code, leaves web/dist as it was.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"

# What bundle-room.mjs decides, and the whole check on a small repository of its own: the change
# that takes the budget under 2% told with its bytes, a line of web/bundle-room.txt answering for
# it, main measured from its commit, what can't be measured.
check unit --timeout 120 -- node --test "$REPO_ROOT/web/scripts/bundle-room.test.mjs"

# This checkout's web/, built in the scratch the way bundle.room builds main's, has
# web/dist/app's sizes to the byte: the build's steps changed without bundle-room.mjs otherwise.
check self --timeout 300 -- node "$REPO_ROOT/web/scripts/bundle-room.mjs" --self

# `just bundle-size` on this build: every budget a merge holds (53.bundle's and 52.bundle's, the
# packages' too) with its gate's limit, its gate's size and the files that size counts, to the
# byte; app_js_kb's files are web/dist/app's, and each package's dist file is opened into its
# sources (how a module in two chunks shows); `--against HEAD` differs in nothing when web/ is
# HEAD's; and with a budget over its limit the command says by how much and exits 1.
check size --timeout 300 -- bash "$C/size.sh"

# `just bundle-size --against REV` says where a change's bytes went: a module added to a copy of
# this checkout's web/ (built in the scratch, as `self` builds it) is named with its gzipped size
# under the budgets that count it, and nothing else is listed, though the two trees are built in
# two places.
check against --timeout 300 -- node "$C/against.mjs"

# `npm run build`'s last step (web/scripts/build-dist.mjs), run again on what 00.web.build just
# built, writes and removes nothing in web/dist, every mtime as it was: a cargo build that embeds
# web/dist then compiles nothing.
check dist.unchanged --timeout 120 -- bash "$C/dist-unchanged.sh"

#!/usr/bin/env bash
# The crates' graph, where it costs every build: what an edit in the edge has to wait for. A change
# to a crate's manifest runs it, in two seconds.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"

# No crate that salsa-dev's library is built from has a dependency of any kind on salsa-dev (its
# tests take salsa-devkit instead), and salsa-devkit's tree has no salsa-edge.
check dev-deps -- bash "$C/dev-deps.sh"

# A test that a doc names by its crate (`cargo test -p CRATE … NAME`, `CRATE`'s `NAME`) is in that
# crate: moved to another, cargo would run none and pass.
check named-tests -- python3 -I "$C/named-tests.py"

# One build of each crate, whatever packages a cargo command names: crates/salsa-workspace-hack is
# up to date, and every crate outside the workspace has the same features in each member's build
# as in the workspace's (hack.py says what it cost before).
check hack --timeout 120 -- python3 -I "$C/hack.py"

# The npm packages' licences, as `cargo deny` holds the crates': every package of every
# package-lock.json is under a licence deny.toml allows, and what isn't development-only under a
# narrower list (npm-licences.py). It reads the lockfiles alone. A change to one, or to deny.toml,
# runs it. Its own tests first.
check npm-licences.unit --timeout 60 -- python3 -m unittest discover -s "$C" -p 'test_*.py'
check npm-licences --timeout 10 -- python3 -I "$C/npm-licences.py"

# THIRD-PARTY-NOTICES, which every artifact carries: the notices and licence texts of every work
# the server, the web client and salsa-client are built from. It is what tools/notices/generate.py
# writes from Cargo.lock, web/package-lock.json and the packages' own licence files: a change to a
# lockfile that isn't followed by `just notices` fails here, and so does a crate under a licence
# the generator has no text for. Its own tests first. About 2 s.
check notices.unit --timeout 60 -- python3 -m unittest discover -s "$REPO_ROOT/tools/notices" -p 'test_*.py'
check notices --timeout 120 -- python3 -I "$REPO_ROOT/tools/notices/generate.py" --check

# The libraries shipped beside the salsa binary (the image's store paths, the tarball's lib/):
# licences/libraries.toml names the texts licences/ has, and nothing else is there. The bundlers
# hold the artifacts to it (container.start, container.tarball).
check notices.libraries --timeout 10 -- python3 -I "$REPO_ROOT/tools/notices/libraries.py" --check

#!/usr/bin/env bash
# Salsa on several nodes, and still on one. Salsa scales out to thousands of machines and stays
# simple to deploy small, both as other changes merge: a feature that keeps something only in one
# edge's memory works on one server and breaks on three, and every other check runs one server.
# areas: store
# (`cluster` is the gate's own area: the nodes, their row and beat, tools/harness/cluster. `store`:
# the seam to the store, whose change could make one server on SQLite need more.)
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
export SALSA_BIN="$REPO_ROOT/target/release/salsa" SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# The small deployment: one `salsa serve` as the quick start starts it, with no config, no Postgres
# anywhere it could find one, and no join, is one server on salsa.db, of salsa's own processes only,
# and needs nothing else (small.py says each thing it fails on). About 2 s: before every merge that
# touches the nodes or the store. The quick start itself is app-quick-start.spec.ts, in the e2e
# suite.
check small --timeout 60 -- python3 -I "$C/small.py"

# The whole browser walk (browsers.walk.all's steps, in Chromium and Firefox) on three nodes of one
# instance on Postgres, behind a front at the public URL that sends each new connection to the next
# node (`just walk --nodes 3 --store postgres`). A failed step's lines name the nodes the front sent
# its connections to while it ran. Deep: main's, once a day.
check walk --timeout 900 -- python3 -I "$REPO_ROOT/tools/walk/local" --nodes 3 --store postgres --out "$GATE_TMP/walk"

# The e2e specs of what a person does in the app, on three nodes on Postgres (e2e.sh has which and
# why). Deep and serial: main's, once a day, as the e2e suite runs.
check e2e --timeout 2400 -- bash "$C/e2e.sh"

# Nine of those tests, once each. Deep, but run before a merge that changes what a session, a run or
# a person's lists cross nodes by (its merge_paths in tools/checks/gates.toml).
check e2e.quick --timeout 300 -- bash "$C/e2e.sh" quick

#!/usr/bin/env bash
# The TypeScript SDK's checks (@salsa/sdk, web/packages/sdk), as gate 48 holds the Python SDK's:
# its tests, its tarball, and its example against a real server. Its unit tests run in gate 00's
# web.unit, its typecheck in web.typecheck.
# areas: sdk mcp
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa" SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# Its required tests (on a stand-in server, src/fake-salsa.ts): the agent file found as salsa exec
# finds it, DPoP proofs, tokens, errors, REST's Salsa-Resumed, MCP's headers and meta, and the
# Desktop's step, call_id, confirmations, stale acts, the lease, a stop part-way, the split and a
# JPEG screen's type.
check ts.web.unit-required -- bash "$C0/require-web-tests.sh" \
  "core.test.ts: the agent file is found as salsa exec finds it" \
  "core.test.ts: DPoP proofs follow RFC 9449" \
  "core.test.ts: tokens are reused and renewed" \
  "core.test.ts: errors carry code, retryable and retry-after" \
  "core.test.ts: the key, tokens and proofs never show in an inspection or an error" \
  "core.test.ts: REST reports resumed" \
  "core.test.ts: MCP requests carry the protocol headers and meta" \
  "desktop.test.ts: acts carry the step and call_id" \
  "desktop.test.ts: held acts wait for a decision and run once" \
  "desktop.test.ts: stale acts return the new screen" \
  "desktop.test.ts: a take-over waits for the hand-back" \
  "desktop.test.ts: long turns split within the act limits" \
  "desktop.test.ts: an act Salsa stopped part-way says what ran and why" \
  "desktop.test.ts: a screen over max_bytes as a PNG comes as a JPEG" \
  "pack-packages.test.ts: @salsa/sdk's published manifest: the exports of its publishConfig, in dist/, and @salsa/api at exactly its version"
# The tarball (package.sh): with @salsa/api's alone, into an empty project; the example
# type-checks against what it installs, and the installed module runs on a stand-in.
check ts.package --timeout 120 -- bash "$C/package.sh"
# The example, black-box, as --dev's agent (demo.sh): a job over REST, a click and typing over
# MCP that reach the desktop; and without the agent file's ca_file, the certificate isn't trusted.
check ts.demo --timeout 300 -- bash "$C/demo.sh"

#!/usr/bin/env bash
# Gate 12: the named web unit test (node --test) ran and passed, and wasn't skipped: a commented-out
# or skipped test doesn't count. Gate 00's require-web-tests.sh reads them from the check run's one
# run of the web unit tests (the setup step `00.web.unit.junit`). A file is named by its name, or by
# its path under web/.
# The client's modules moved into web/packages/client: a file named by its name is found in either
# place.
exec bash "$REPO_ROOT/checks/00-walking-skeleton/require-web-tests.sh" \
  "pop.test.ts: the PoP input, the thumbprint and the signature check agree with testdata/swp/pop.json"

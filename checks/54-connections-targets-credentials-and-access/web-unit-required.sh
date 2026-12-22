#!/usr/bin/env bash
# Gate 54: the named web unit tests (node --test) ran and passed, and weren't skipped: a
# commented-out or skipped test doesn't count. Gate 00's require-web-tests.sh reads them from the
# check run's one run of the web unit tests (the setup step `00.web.unit.junit`). A file is named by
# its name, or by its path under web/.
exec bash "$REPO_ROOT/checks/00-walking-skeleton/require-web-tests.sh" \
  "app/src/admin/schema-form.test.ts: the form model covers every member of TargetSettingsSchema, and each has a label" \
  "app/src/admin/schema-form.test.ts: a document round-trips through the form model, and a variant's switch keeps the members it shares" \
  "app/src/admin/schema-form.test.ts: a field error finds its field by pointer, or the nearest ancestor that has one" \
  "packages/api/src/index.test.ts: header parameters are sent as headers, and a 201 is read as a 200 is"

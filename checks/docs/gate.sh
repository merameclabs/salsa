#!/usr/bin/env bash
# The docs' own checks (checks/README.md).
# areas: web rust gate-app gate-desktop embed
# (Its table names tests in web/, crates/ and the gates: a change that renames or removes one runs
# it before it merges. `embed`: api/openapi.json, which the docs' curl examples are read against.)
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"

# The own tests of parity.py (a "has" row that names no test, or a test that doesn't exist, fails)
# and of ui-words.py (a doc that names the old page's words fails).
check parity.unit --timeout 60 -- python3 -m unittest discover -s "$C" -p 'test_*.py'
# The parity table (docs/guacamole-parity.md): every row one of the three answers, every "has" row
# naming tests that exist, every "item" row the work that will bring it.
check parity.table --timeout 120 -- python3 -I "$C/parity.py"
# The side-by-side measures (docs/reports/guacamole-measures.md): its numbers are those of the
# recorded run beside it, which names the commit and both products' versions. Its own tests run in
# parity.unit.
check measures --timeout 60 -- python3 -I "$C/measures.py" check
# The README links the user's and the administrator's guides, and each is there.
check guides.linked --timeout 10 -- bash -c 'for g in user admin; do
  grep -qF "](docs/guides/$g.md)" "$REPO_ROOT/README.md" || { echo "README.md does not link docs/guides/$g.md"; exit 1; }
  test -f "$REPO_ROOT/docs/guides/$g.md" || { echo "docs/guides/$g.md is missing"; exit 1; }
done'
# The living docs name what the app shows, not the old page's status bar, boxes and lowercase items.
# Its own tests run in parity.unit, which reads this directory.
check ui-words --timeout 60 -- python3 -I "$C/ui-words.py"
# The Product milestone's report (docs/reports/product.md) names each of its gate highlights' checks
# and tests, each one existing and not skipped, and every picture it shows is there. Its own tests
# run in parity.unit.
check product.report --timeout 120 -- python3 -I "$C/product-report.py"
# The administrator's guide lists only what the audit log holds: each kind of its Audit log's list
# names, in brackets, a family or an action of the server's (audit.rs's Event::action), and a
# sign-in isn't one. Its own tests run in parity.unit.
check guides.audit --timeout 10 -- python3 -I "$C/audit-words.py"
# The VNC docs keep up with the encodings: each encoding that draws which rfb.rs's SetEncodings asks
# for, a person's or an agent's, is listed as working in README.md's VNC desktops and
# docs/homelab.md's What works, and not as one that doesn't yet.
check vnc.encodings --timeout 10 -- python3 -I "$C/vnc-docs.py"
# The scale-out's design and PLAN.md say the same: the design opens with "Several nodes", its §1 to
# §6 keeping the numbers they are cited by; each of its points names the work that builds it;
# §2, §3 and §5 are in the new terms; and PLAN.md's deployment shapes, Scale, Phase 2 and glossary
# agree. Its own tests run in parity.unit.
check design.nodes --timeout 10 -- python3 -I "$C/several-nodes.py"
# The living docs' curl examples of the API run as written (a PUT and a DELETE of a template once
# sent no precondition, and answered 428): each names an operation of api/openapi.json, and sends
# If-Match or If-None-Match where the operation answers 428. Its own tests run in parity.unit.
check api.examples --timeout 10 -- python3 -I "$C/api-examples.py"

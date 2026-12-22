#!/usr/bin/env bash
# Gate 03 (black box): an esctest subset through a real 80x25 session.
#   - Each of the 65 classes below runs in its own esctest invocation, after a RIS, so that state
#     one class leaks (DECSASD survives DECSTR in libghostty-vt) can't poison the next.
#   - The tests that fail must be exactly those in testdata/term/esctest-expected.tsv, each with a
#     valid category and a reason.
#   - At least 300 tests must pass, including every test of Salsa's own answers (MUST_PASS).
# Excluded classes: VT420 rectangle and column operations (DECBI, DECCRA, DECDC, DECERA, DECFI,
# DECFRA, DECIC, DECSERA), window operations (XtermWinops), VT420 status reports (DECDSR) and
# 8-bit controls (S8C1T).
set -euo pipefail
source "$GATE_DIR/lib.sh"
trap cleanup EXIT

esc="${ESCTEST_DIR:-}/esctest"
[[ -f $esc/esctest.py ]] || fail "\$ESCTEST_DIR/esctest/esctest.py is missing (the dev shell sets ESCTEST_DIR)"
python=$(command -v python3) || fail "python3 is not on PATH"
expected=testdata/term/esctest-expected.tsv
[[ -f $expected ]] || fail "$expected is missing"

CLASSES=(APCTests BSTests CBTTests CHATests CHTTests CNLTests CPLTests CRTests CUBTests CUDTests
  CUFTests CUPTests CUUTests ChangeColorTests ChangeDynamicColorTests ChangeSpecialColorTests
  DA2Tests DATests DCHTests DCSTests DECALNTests DECIDTests DECRCTests DECRQMTests DECRQSSTests
  DECSCLTests DECSEDTests DECSELTests DECSETTests DECSETTiteInhibitTests DECSTBMTests DECSTRTests
  DLTests ECHTests EDTests ELTests FFTests HPATests HPRTests HTSTests HVPTests ICHTests ILTests
  INDTests LFTests ManipulateSelectionDataTests NELTests PMTests REPTests RISTests RITests RMTests
  ResetColorTests ResetSpecialColorTests SCORCTests SDTests SMTests SMTitleTests SOSTests SUTests
  TBCTests VPATests VPRTests VTTests XtermSaveTests)
((${#CLASSES[@]} == 65)) || fail "the class list has ${#CLASSES[@]} entries, not 65"

out="$GATE_TMP/esctest"
logs="$out/logs"
mkdir -p "$logs"
runner="$out/run.sh"
{
  echo '#!/usr/bin/env bash'
  echo "cd $(printf '%q' "$esc") || exit 1"
  echo "for c in ${CLASSES[*]}; do"
  echo "  printf '\\033c'"
  echo "  $(printf '%q' "$python") esctest.py --expected-terminal=xterm --xterm-checksum=334 \\"
  echo "    --max-vt-level=4 --timeout=2 --no-print-logs --logfile=$(printf '%q' "$logs")/\$c.log \\"
  echo "    --include=\"^\$c\\.\""
  echo "done"
  echo "stty sane"
  echo "printf '\\033c'"
  echo "echo ESCTEST-ALL-DONE"
} >"$runner"

start_env
python3 - "$out/script.jsonl" "$runner" <<'PY'
import json
import sys

steps = [
    {"wait_prompt": True, "timeout_ms": 15000},
    {"type": f"bash {sys.argv[2]}\r"},
    {"wait": "ESCTEST-ALL-DONE", "timeout_ms": 800000},
    {"quiet_ms": 300},
]
with open(sys.argv[1], "w") as f:
    for s in steps:
        f.write(json.dumps(s) + "\n")
PY
run_script "$out/script.jsonl" "$out" 80x25

python3 - "$logs" "$expected" "${CLASSES[@]}" <<'PY'
import pathlib
import re
import sys

logs, expected, classes = pathlib.Path(sys.argv[1]), sys.argv[2], sys.argv[3:]
MUST_PASS = [
    "DECRQSSTests.test_DECRQSS_SGR", "DECRQSSTests.test_DECRQSS_DECSCUSR",
    "DECRQSSTests.test_DECRQSS_DECSTBM", "DECRQSSTests.test_DECRQSS_DECSLRM",
    "DECRQMTests.test_DECRQM_ANSI_IRM", "DECRQMTests.test_DECRQM_ANSI_KAM",
    "DECRQMTests.test_DECRQM_ANSI_LNM", "DECRQMTests.test_DECRQM_ANSI_SRM",
    "DECSETTests.test_DECSET_DECOM_DECRQCRA",
]
FLOOR = 300
CATEGORIES = {"engine", "unsupported", "policy", "xterm"}
problems = []
outcome = {}
for cls in classes:
    log = logs / f"{cls}.log"
    if not log.exists():
        problems.append(f"{cls}: esctest wrote no log; the run didn't complete")
        continue
    text = log.read_text(errors="replace").split("\n")
    if not any(re.match(r"\*\*\* \d+ tests? passed", l) for l in text):
        problems.append(f"{cls}: the log has no summary line; esctest stopped early")
    current = None
    for line in text:
        m = re.match(r"Run test: (\S+)", line)
        if m:
            current = m.group(1)
            outcome[current] = "?"
            continue
        if current is None:
            continue
        if line.startswith("Passed."):
            outcome[current] = "passed"
        elif line.startswith("Fails as expected"):
            outcome[current] = "known"
        elif line.startswith("Skipped because"):
            outcome[current] = "skipped"
        elif re.match(r"\*\*\* TEST \S+ FAILED", line):
            outcome[current] = "failed"
unknown = sorted(n for n, o in outcome.items() if o == "?")
if unknown:
    problems.append("tests with no outcome in the logs: " + ", ".join(unknown[:10]))
failed = {n for n, o in outcome.items() if o == "failed"}
passed = {n for n, o in outcome.items() if o == "passed"}

listed = {}
for number, line in enumerate(open(expected, encoding="utf-8"), 1):
    line = line.rstrip("\n")
    if not line.strip() or line.lstrip().startswith("#"):
        continue
    fields = line.split("\t")
    if len(fields) != 3:
        problems.append(f"{expected}:{number}: want name<TAB>category<TAB>reason")
        continue
    name, category, reason = fields
    if name in listed:
        problems.append(f"{expected}:{number}: {name} is listed twice")
    if category not in CATEGORIES:
        problems.append(f"{expected}:{number}: category {category!r} isn't one of {sorted(CATEGORIES)}")
    if len(reason.strip()) < 10:
        problems.append(f"{expected}:{number}: {name} needs a reason (at least 10 characters)")
    listed[name] = category
for name in MUST_PASS:
    if name in listed:
        problems.append(f"{name} tests Salsa's own answers, so it can't be an expected failure")
    if outcome.get(name) != "passed":
        problems.append(f"{name} must pass; its outcome is {outcome.get(name, 'missing')}")
unexpected = sorted(failed - listed.keys())
stale = sorted(n for n in listed if n not in failed)
if unexpected:
    problems.append(f"{len(unexpected)} failures aren't in {expected}: " + ", ".join(unexpected[:15]))
if stale:
    problems.append(f"{len(stale)} entries in {expected} didn't fail: " + ", ".join(stale[:15]))
if len(passed) < FLOOR:
    problems.append(f"{len(passed)} tests passed; the floor is {FLOOR}")
counts = {o: sum(1 for v in outcome.values() if v == o) for o in ("passed", "known", "skipped", "failed")}
summary = (f"{len(outcome)} tests in {len(classes)} classes: {counts['passed']} passed, "
           f"{counts['known']} known bugs, {counts['skipped']} skipped, {counts['failed']} failed")
if problems:
    sys.exit("FAIL: " + summary + "\n  " + "\n  ".join(problems))
by_category = {}
for name in failed:
    by_category[listed[name]] = by_category.get(listed[name], 0) + 1
print("ok: " + summary + "; failures by category: " + str(dict(sorted(by_category.items()))))
PY

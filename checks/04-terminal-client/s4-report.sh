#!/usr/bin/env bash
# Gate 04: the S4 report has every section, a recommendation and a commit that exists, and its
# fuzzing numbers are this gate run's. The fuzz is deterministic, so they must be equal. Runs
# after the gate's `fuzz` measurement, whose JSON it reads.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
f=docs/reports/s4-terminal.md
[[ -f $f ]] || fail "$f is missing"
for h in '# S4: terminal engine pair' '## Recommendation' '## Differential fuzzing' \
  '## Grapheme clustering (mode 2027)' '## Conformance: vttest and esctest' '## Query coverage' \
  '## T3: echo latency' '## Screen reader' '## Engine findings' '## Known differences'; do
  grep -qxF -- "$h" "$f" || fail "$f has no heading line '$h'"
done
grep -qE '^\*\*Recommendation:\*\* (keep libghostty-vt \+ ghostty-web|fall back to alacritty_terminal \+ xterm\.js)' "$f" ||
  fail "$f needs '**Recommendation:** keep libghostty-vt + ghostty-web' or '... fall back to alacritty_terminal + xterm.js'"
sha=$(sed -nE 's/^\*\*Measured at:\*\* `?([0-9a-f]{7,40})`?.*/\1/p' "$f" | head -n 1)
[[ -n $sha ]] || fail "$f needs a '**Measured at:** <commit>' line"
# In this repository, or of the history before it was published (tools/checks/recorded_commit.py).
git cat-file -e "$sha^{commit}" 2>/dev/null || python3 -I tools/checks/recorded_commit.py "$sha" >/dev/null 2>&1 ||
  fail "the report's commit $sha isn't in this repository"

num() { # LABEL: the number after '**LABEL:** ', without thousands separators
  sed -nE "s/^\*\*$1:\*\* ([0-9][0-9,]*).*/\1/p" "$f" | head -n 1 | tr -d ,
}
cases=$(num Cases)
divergent=$(num 'Divergent cases')
[[ -n $cases && -n $divergent ]] ||
  fail "the fuzzing section needs '**Cases:** N' and '**Divergent cases:** N' lines"
((cases >= 100000)) || fail "the report cites $cases cases; S4 needs at least 100,000"

m="$GATE_LOGDIR/$GATE_ID.fuzz.json"
[[ -s $m ]] || fail "this gate run has no fuzz measurement ($m)"
got_cases=$(jq -r .main.cases "$m")
got_divergent=$(jq -r .main.divergent_cases "$m")
[[ $cases == "$got_cases" && $divergent == "$got_divergent" ]] ||
  fail "the report says $cases cases and $divergent divergent; this run measured $got_cases and $got_divergent"
echo "ok: $f measured at $sha, $cases cases, $divergent divergent"

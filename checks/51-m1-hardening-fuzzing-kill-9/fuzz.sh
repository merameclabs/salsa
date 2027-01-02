#!/usr/bin/env bash
# Gate 51's fuzz checks: `fuzz.sh isolated|corpus|check|build|smoke|rate`.
# - isolated: salsa-fuzz and libfuzzer-sys are in neither shipped binary's tree; deny.toml allows
#   NCSA in one exception, for libfuzzer-sys alone; salsa-fuzz's manifest is cargo fuzz's.
# - corpus: each target's committed corpus and regressions: counts, sizes, names, 10 MiB in all.
# - check: the cargo fuzz build's quick part, before a merge: the five targets type-checked with
#   its flags and build scripts (cargo fuzz check), with the tree unchanged.
# - build: the cargo fuzz build (target/fuzz, ReleaseSafe libghostty-vt), with the tree unchanged.
# - smoke: each target 30 s over its committed corpus and regressions, one at a time: exit 0, every
#   committed input run, no artifact, the tree unchanged.
# - rate: the smoke's runs again, alone on main, printing each target's executions as JSON
#   for the measure's floor of 2,000 in 30 s.
set -euo pipefail
ROOT="$(git rev-parse --show-toplevel)"
cd "$ROOT"
FUZZ=crates/salsa-fuzz
TARGETS=(swp vt rfb gfx rdpdr)
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
min_corpus() {
  case "$1" in
    swp) echo 50 ;;
    *) echo 5 ;;
  esac
}

isolated() {
  local tree
  tree=$(cargo tree -p salsa -p salsa-dev -e normal,build --locked --prefix none) ||
    fail "cargo tree of salsa and salsa-dev failed"
  for crate in salsa-fuzz libfuzzer-sys; do
    if grep -qE "^$crate v" <<<"$tree"; then
      fail "$crate is in a shipped binary's dependency tree"
    fi
  done
  python3 -I - "$FUZZ/Cargo.toml" deny.toml <<'PY'
import sys, tomllib
manifest = tomllib.load(open(sys.argv[1], "rb"))
deny = tomllib.load(open(sys.argv[2], "rb"))
problems = []
if manifest.get("lints") != {"workspace": True}:
    problems.append("salsa-fuzz's [lints] isn't `workspace = true`")
if manifest.get("package", {}).get("metadata", {}).get("cargo-fuzz") is not True:
    problems.append("salsa-fuzz has no package.metadata.cargo-fuzz = true")
bins = {b["name"]: b for b in manifest.get("bin", [])}
for name in ["swp", "vt", "rfb", "gfx"]:
    b = bins.get(name)
    if b is None:
        problems.append(f"no [[bin]] {name}")
    elif b.get("path") != f"fuzz_targets/{name}.rs" or b.get("test") is not False:
        problems.append(f"[[bin]] {name}: path fuzz_targets/{name}.rs and test = false wanted")
licenses = deny.get("licenses", {})
if "NCSA" in licenses.get("allow", []):
    problems.append("deny.toml's [licenses] allow lists NCSA")
ncsa = [e for e in licenses.get("exceptions", []) if "NCSA" in e.get("allow", [])]
if [(e.get("crate", e.get("name")), e.get("allow")) for e in ncsa] != [("libfuzzer-sys", ["NCSA"])]:
    problems.append(f"NCSA must be allowed in one exception, for libfuzzer-sys alone: {ncsa}")
for p in problems:
    print("FAIL:", p, file=sys.stderr)
sys.exit(1 if problems else 0)
PY
  echo "ok: salsa-fuzz and libfuzzer-sys outside salsa and salsa-dev; NCSA for libfuzzer-sys alone"
}

corpus() {
  local total=0 target dir max n bytes f name
  for target in "${TARGETS[@]}"; do
    max=$(bash "$FUZZ/fuzz.sh" max-len "$target")
    for dir in "$FUZZ/corpus/$target" "$FUZZ/regressions/$target"; do
      [[ -d $dir ]] || fail "$dir is missing"
    done
    n=$(git ls-files "$FUZZ/corpus/$target" | wc -l)
    ((n >= $(min_corpus "$target"))) ||
      fail "$target: $n committed corpus files, fewer than $(min_corpus "$target")"
    while read -r bytes f; do
      ((bytes <= max)) || fail "$f: $bytes bytes, over $target's -max_len $max"
      total=$((total + bytes))
    done < <(git ls-files -z "$FUZZ/corpus/$target" "$FUZZ/regressions/$target" |
      xargs -0 -r stat -c '%s %n')
    echo "$target: $n corpus files, $(git ls-files "$FUZZ/regressions/$target" | grep -vc '/\.gitkeep$' || true) regressions"
  done
  while IFS= read -r f; do
    name=$(basename "$f")
    case "$name" in
      crash-* | timeout-* | oom-* | leak-* | slow-unit-*) fail "$f is named as libFuzzer names an artifact" ;;
    esac
  done < <(git ls-files "$FUZZ/corpus" "$FUZZ/regressions")
  ((total <= 10 * 1024 * 1024)) || fail "corpus and regressions hold $total bytes, over 10 MiB"
  echo "ok: $total bytes in all"
}

unchanged() {
  local dirty
  dirty=$(git status --porcelain -- Cargo.lock "$FUZZ")
  [[ -z $dirty ]] || fail "the tree changed: $dirty"
}

check() {
  bash "$FUZZ/fuzz.sh" check || fail "cargo fuzz check failed"
  unchanged
  echo "ok: five fuzz targets type-check as cargo fuzz builds them"
}

build() {
  bash "$FUZZ/fuzz.sh" build || fail "cargo fuzz build failed"
  local target bin
  for target in "${TARGETS[@]}"; do
    bin=$(bash "$FUZZ/fuzz.sh" bin "$target")
    [[ -x $bin ]] || fail "no binary $bin"
  done
  unchanged
  echo "ok: five fuzz binaries built"
}

# fuzz_each MODE: each target 30 s over its committed corpus and regressions, one at a time. Each
# must exit 0, run every committed input (libFuzzer runs them all before it looks at the clock, so
# this holds however loaded the machine is), and leave no artifact; then the tree must be
# unchanged. MODE `smoke` prints each target's executions; MODE `rate` prints them as one JSON
# object, {"swp": N, ...}, for the measure that holds them to the floor of 2,000 in 30 s. That
# floor is a rate: it belongs to a measure, which runs alone, not to a check that runs beside
# others (on unchanged code, vt ran from 1,497 to 4,215 in 30 s as the machine's load varied).
fuzz_each() {
  local mode=$1 target bin scratch artifacts log units inited rates=()
  local tmp="${GATE_TMP:-$(mktemp -d)}/fuzz-$mode"
  for target in "${TARGETS[@]}"; do
    bin=$(bash "$FUZZ/fuzz.sh" bin "$target")
    [[ -x $bin ]] || fail "no binary $bin: run the build check first"
    scratch="$tmp/$target/corpus"
    artifacts="$tmp/$target/artifacts"
    log="$tmp/$target/log"
    mkdir -p "$scratch" "$artifacts"
    # The scratch directory first: libFuzzer writes new inputs to the first it is given.
    # shellcheck disable=SC2046
    if ! "$bin" $(bash "$FUZZ/fuzz.sh" flags "$target" "$artifacts") \
      -max_total_time=30 -print_final_stats=1 \
      "$scratch" "$FUZZ/corpus/$target" "$FUZZ/regressions/$target" >"$log" 2>&1; then
      tail -40 "$log" >&2
      fail "$target exited non-zero"
    fi
    units=$(sed -n 's/^stat::number_of_executed_units: *//p' "$log" | tail -1)
    [[ -n $units ]] || fail "$target printed no stat::number_of_executed_units"
    # `#N INITED`: libFuzzer ran its N initial inputs (the committed ones and an empty one).
    inited=$(sed -n 's/^#\([0-9]*\)[[:space:]]*INITED.*/\1/p' "$log" | head -1)
    [[ -n $inited ]] || fail "$target never finished running its committed inputs (no INITED line)"
    ((units >= inited)) || fail "$target ran $units inputs, fewer than its $inited initial ones"
    if [[ -n $(ls -A "$artifacts") ]]; then
      fail "$target left artifacts: $(ls "$artifacts")"
    fi
    if [[ $mode == rate ]]; then
      echo "$target: $units executions in 30 s, no finding" >&2
      rates+=("\"$target\": $units")
    else
      echo "$target: $units executions in 30 s, $inited of them initial, no finding"
    fi
    rm -rf "$scratch"
  done
  unchanged
  if [[ $mode == rate ]]; then
    (IFS=,; echo "{${rates[*]}}")
  else
    echo "ok"
  fi
}

case "${1:-}" in
  isolated) isolated ;;
  corpus) corpus ;;
  check) check ;;
  build) build ;;
  smoke) fuzz_each smoke ;;
  rate) fuzz_each rate ;;
  *) fail "usage: fuzz.sh isolated|corpus|check|build|smoke|rate" ;;
esac

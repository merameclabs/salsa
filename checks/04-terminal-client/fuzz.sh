#!/usr/bin/env bash
# Gate 04 (S4): differential fuzzing. 100,000 seeded cases, in eight shards (seed mod 8) so that
# the generators and harnesses keep the machine's cores busy, go through the gateway engine and
# the diff encoder (`salsa-dev fuzz term`) into ghostty-web's own WASM terminal in Node
# (web/tests/fuzz/ghostty-web.ts). Alongside them, 10,000 cases run with grapheme clustering on
# in both (evidence only), and 200 self-test cases whose expected screens are corrupted, which
# the harness must catch. Prints one JSON object:
# {"main": <the eight shards merged>, "mode2027": <report>, "self_test": <report>}.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
DEV=${SALSA_DEV_BIN:-$REPO_ROOT/target/release/salsa-dev}
[[ -x $DEV ]] || fail "$DEV is missing (gate 00's build.release check builds it)"
HARNESS="$REPO_ROOT/web/tests/fuzz/ghostty-web.ts"
[[ -f $HARNESS ]] || fail "$HARNESS is missing"
out="$GATE_TMP/fuzz"
mkdir -p "$out"

# run NAME FUZZ_ARGS...: one generator piped into one harness; the report goes to NAME.json.
run() {
  local name=$1 rc
  shift
  set +e
  "$DEV" fuzz term "$@" 2>"$out/$name.gen.log" | node "$HARNESS" --out "$out/$name.json" \
    2>"$out/$name.log"
  rc=("${PIPESTATUS[@]}")
  set -e
  if ((rc[0] != 0)); then
    tail -n 20 "$out/$name.gen.log" >&2
    fail "salsa-dev fuzz term $* exited ${rc[0]}"
  fi
  if ((rc[1] != 0)); then
    tail -n 20 "$out/$name.log" >&2
    fail "the ghostty-web harness exited ${rc[1]} on $name"
  fi
  [[ -s $out/$name.json ]] || fail "the harness wrote no report for $name"
  echo "$name: $(jq -c '{cases, divergent_cases, crashes, subset_violations}' "$out/$name.json")" >&2
}

SHARDS=8
pids=()
reports=()
for ((i = 0; i < SHARDS; i++)); do
  run "shard$i" --cases 100000 --shard "$i/$SHARDS" &
  pids+=("$!")
  reports+=("$out/shard$i.json")
done
run mode2027 --cases 10000 --mode2027 on &
pids+=("$!")
run self --cases 200 --self-test &
pids+=("$!")
for pid in "${pids[@]}"; do
  wait "$pid" || fail "a fuzz run failed (logs in $out)"
done

jq -s --argjson n "$SHARDS" '
  def add_numbers($acc; $r):
    reduce ($r | to_entries[] | select(.value | type == "number")) as $e
      ($acc; .[$e.key] = ((.[$e.key] // 0) + $e.value));
  {
    main: (reduce .[0:$n][] as $r ({};
      add_numbers(.; $r)
      | .by_kind = add_numbers(.by_kind // {}; $r.by_kind)
      | .divergent_seeds = ((.divergent_seeds // []) + $r.divergent_seeds)[0:100]
      | .examples = ((.examples // []) + $r.examples)[0:20])),
    mode2027: .[$n],
    self_test: .[$n + 1]
  }' "${reports[@]}" "$out/mode2027.json" "$out/self.json"

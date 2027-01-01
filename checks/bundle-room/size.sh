#!/usr/bin/env bash
# bundle-room.size: `just bundle-size --json --against HEAD` on the build as it is
# (web/scripts/bundle-size.mjs; its parts are bundle-size.unit's): every budget a merge holds, the
# packages' with the app's, each with the limit of its gate's line, the size its gate's bundle.sh
# prints and the files that size counts, to the byte; and what differs from HEAD, which is nothing
# when web/ is HEAD's. A size over its limit is 53.bundle's or 52.bundle's to fail, not this line's;
# that the command says so and exits 1 is its second run's, with one limit turned down (over.mjs).
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
cd "$REPO_ROOT"
# The second run (a budget over its limit, at the end) reads the same build and nothing of the
# first's: it runs beside the first, and what it said is read where it is checked.
over_pid=
over=$(mktemp "${GATE_TMP:-${TMPDIR:-/tmp}}/bundle-size-over.XXXXXX")
trap '[[ -z $over_pid ]] || kill "$over_pid" 2>/dev/null; rm -f "$over"' EXIT
node "$REPO_ROOT/checks/bundle-room/over.mjs" elements_js_kb >"$over" &
over_pid=$!
out=$(node web/scripts/bundle-size.mjs --json --against HEAD) || [[ $(jq -r '.ok' <<<"$out" 2>/dev/null) == false ]] ||
  fail "node web/scripts/bundle-size.mjs --json --against HEAD failed"
# Every budget of the two gates, the app's and then the packages'.
keys=$(jq -r '[.budget[].key] | join(" ")' <<<"$out")
[[ $keys == "app_entry_js_kb app_js_kb app_css_kb client_js_kb client_wasm_kb elements_js_kb page_wasm_kb" ]] ||
  fail "the budgets aren't 53.bundle's three and 52.bundle's four: $keys"
# Each has what it counts: files, and (but for WebAssembly) modules.
jq -e '[.budget[].field] as $fields | all($fields[]; . as $f | $ARGS.named.out.parts[$f] | (.files | length) >= 1 and (($f | endswith("_wasm_kb")) or (.modules | length) >= 1))' \
  --argjson out "$out" <<<"$out" >/dev/null || fail "a budget has no files or no modules: $(jq -c '.parts | map_values({files: (.files | length), modules: (.modules | length)})' <<<"$out")"
# A budget's limit is its gate's own line, and its size what its gate's bundle.sh prints here.
for gate in 53-the-app-shell-design-system 52-embeddable-viewer-the-client-library; do
  measured=$(bash "checks/$gate/bundle.sh" 2>/dev/null) || fail "checks/$gate/bundle.sh failed"
  lines=0
  while read -r key field limit; do
    lines=$((lines + 1))
    [[ $(jq -r --arg k "$key" '.budget[] | select(.key == $k) | .limit' <<<"$out") == "$limit" ]] ||
      fail "$key's limit isn't its gate's ($limit, checks/$gate/gate.sh): $(jq -c --arg k "$key" '.budget[] | select(.key == $k)' <<<"$out")"
    jq -e --arg f "$field" --argjson m "$measured" '.sizes[$f] == $m[$f]' <<<"$out" >/dev/null ||
      fail "$key isn't what its gate's bundle.sh prints: $(jq -c --arg f "$field" '.sizes[$f]' <<<"$out"), not $(jq -c --arg f "$field" '.[$f]' <<<"$measured")"
  done < <(sed -n 's/^metric bundle \([a-z_]*\) \.\([a-z_]*\) le \([0-9.]*\) kB .*/\1 \2 \3/p' "checks/$gate/gate.sh")
  ((lines == $(jq --argjson m "$measured" '$m | length' <<<"$out"))) ||
    fail "checks/$gate/gate.sh has $lines \`metric bundle KEY .FIELD le N kB\` lines for the $(jq --argjson m "$measured" '$m | length' <<<"$out") sizes its bundle.sh prints"
done
# The files a budget lists are what its size counts, to the byte (gzip -9 of each, as bundle.sh's).
uneven=$(jq -r '. as $o | [.budget[] | .field as $f | select(($o.parts[$f].files | map(.gzip) | add) != ($o.sizes[$f] * 1000 | round)) | "\(.key): its files are \($o.parts[$f].files | map(.gzip) | add) bytes, its size \($o.sizes[$f]) kB"] | join("; ")' <<<"$out")
[[ -z $uneven ]] || fail "a budget's files aren't what its size counts: $uneven"
# A package's files are its dist/*.js, its modules the sources they were built from.
for kind in client:client_js_kb elements:elements_js_kb; do
  which=${kind%%:*} field=${kind##*:}
  disk=$(printf '%s\n' web/packages/"$which"/dist/*.js | sed 's,^web/,,' | sort)
  listed=$(jq -r --arg f "$field" '.parts[$f].files[].file' <<<"$out" | sort)
  [[ $disk == "$listed" ]] || fail "$field's files aren't web/packages/$which/dist/*.js: $(diff <(echo "$disk") <(echo "$listed") | tr '\n' ' ')"
  jq -e --arg f "$field" --arg src "packages/$which/src/" '.parts[$f].modules | any(.id | startswith($src))' <<<"$out" >/dev/null ||
    fail "$field lists no module of packages/$which/src"
done
# app_js_kb's files are web/dist/app's (bundle.sh's own list), and the CSS's.
for kind in js:app_js_kb css:app_css_kb; do
  ext=${kind%%:*} field=${kind##*:}
  disk=$(cd web/dist/app && printf '%s\n' assets/*."$ext" | sort)
  listed=$(jq -r --arg f "$field" '.parts[$f].files[].file' <<<"$out" | sort)
  [[ $disk == "$listed" ]] || fail "$field's files aren't web/dist/app/assets/*.$ext: $(diff <(echo "$disk") <(echo "$listed") | tr '\n' ' ')"
done
# No module is a package's dist file: each is opened into the sources it was built from.
closed=$(jq -r '[.parts[].modules[].id | select(test("(^|/)packages/[^/]+/dist/[^/]+\\.js$"))] | unique | join(", ")' <<<"$out")
[[ -z $closed ]] || fail "a package's dist file is listed as one module, not opened into its sources: $closed"
jq -e '.parts.app_js_kb.modules | any(.via != null)' <<<"$out" >/dev/null ||
  echo "note: no chunk of the app carries a package's dist file"
# What is in two chunks is a list, each with its copies; the entry's modules are among the app's.
jq -e '(.twice | type) == "array" and all(.twice[]; (.copies | length) >= 2 and .extra >= 0)' <<<"$out" >/dev/null || fail "twice isn't a list of modules with two copies or more"
jq -e '[.parts.app_js_kb.modules[] | [.id, .chunk]] as $all | all(.parts.app_entry_js_kb.modules[]; [.id, .chunk] as $m | $all | index([$m]) != null)' <<<"$out" >/dev/null ||
  fail "a module of the entry isn't among app_js_kb's"
# --against HEAD: the commit is HEAD, every budget has what it was and is, and with web/ as HEAD has
# it (a merge's run) nothing differs.
head=$(git rev-parse HEAD)
jq -e --arg head "$head" '.against.commit == $head and ([.against.budgets[].key] == [.budget[].key]) and all(.against.budgets[]; (.was | type) == "number" and (.now | type) == "number")' <<<"$out" >/dev/null ||
  fail "--against HEAD doesn't give each budget's size at HEAD ($head) and now: $(jq -c '.against | {commit, budgets: [.budgets[]? | {key, was, now}]}' <<<"$out")"
if git diff --quiet HEAD -- web ':(exclude)web/tests' && [[ -z $(git status --porcelain -- web ':(exclude)web/tests') ]]; then
  jq -e 'all(.against.budgets[]; .was == .now and .files == [] and .modules == [])' <<<"$out" >/dev/null ||
    fail "web/ is HEAD's, and --against HEAD says something differs: $(jq -c '[.against.budgets[] | select(.was != .now or .files != [] or .modules != [])]' <<<"$out")"
fi
# A budget over its limit (a package's, with its limit turned down to a byte under its size): its
# line says by how much, every budget still has its line, and the command exits 1.
code=0
wait "$over_pid" || code=$?
over_pid=
said=$(<"$over")
grep -Eq '^elements_js_kb +[0-9.]+ kB of [0-9.]+ kB: OVER by 0\.001 kB$' <<<"$said" ||
  fail "with elements_js_kb's limit a byte under its size, its line doesn't say OVER by 0.001 kB: $(grep '^elements_js_kb ' <<<"$said" || tail -5 <<<"$said")"
((code == 1)) || fail "with elements_js_kb over its limit, the command exited $code, not 1"
[[ $(grep -Ec '^[a-z_]+ +[0-9.]+ kB of [0-9.]+ kB: ([0-9.]+ kB of room|OVER by )' <<<"$said") -eq 7 ]] ||
  fail "the command doesn't print a line for each of the seven budgets: $(grep -E '^[a-z_]+ +[0-9.]+ kB of' <<<"$said")"
grep -Eq '^client_js_kb +[0-9.]+ kB of [0-9.]+ kB: ' <<<"$said" || fail "client_js_kb has no line"
echo "ok: $(jq -r '[.budget[] | "\(.key) \(.field as $f | $ARGS.named.out.parts[$f] | "\(.files | length) files, \(.modules | length) modules")"] | join("; ")' --argjson out "$out" <<<"$out"); in two chunks: $(jq -r '.twice | length' <<<"$out")"

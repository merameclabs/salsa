#!/usr/bin/env bash
# sdk.ts.package: @salsa/sdk, the TypeScript SDK, installed from its tarball alone (with
# @salsa/api's, which it depends on) into an empty project, is what an agent's code on Node needs,
# as gate 48's wheel check holds the Python SDK's.
#
#   bash checks/sdk/package.sh          (after `npm --prefix web run build`)
#
# 1. `web/scripts/pack-packages.mjs OUT api sdk` makes the two tarballs from the built dist/, the
#    SDK's with the version of the release it is in ($SALSA_VERSION).
# 2. An empty project (checks/sdk/package/) gets them with `npm install --offline` and a cache of
#    its own, which starts empty: a dependency the tarballs don't bring fails the install. Its
#    node_modules then holds @salsa/api and @salsa/sdk and nothing else.
# 3. @salsa/sdk's manifest: its version, exports in dist/, @salsa/api at exactly the API's version;
#    no source or test in it; its module imports only @salsa/api and Node's own modules.
# 4. The SDK's example (web/packages/sdk/examples/desktop.ts) type-checks against the installed
#    declarations (`nodenext`, Node's types, `skipLibCheck` off).
# 5. run.mjs runs the installed JavaScript against a stand-in for Salsa that checks each proof,
#    finding the agent file through $SALSA_AGENT_FILE.
#
# The compiler and Node's types are the repository's (web/node_modules; the types by a link
# outside node_modules): the project installs nothing but the tarballs.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
repo=$(cd "$(dirname "$0")/../.." && pwd)
here=$repo/checks/sdk/package
bin=$repo/web/node_modules/.bin
if [[ -n ${GATE_TMP:-} ]]; then
  tmp=$GATE_TMP/sdk-package
  rm -rf "$tmp"
  mkdir -p "$tmp"
else
  tmp=$(mktemp -d "${TMPDIR:-/tmp}/salsa-sdk-package.XXXXXX")
  trap 'rm -rf "$tmp"' EXIT
fi
tarballs=$tmp/tarballs
host=$tmp/agent

# 1. The tarballs.
release=0.2.0-dev.25
SALSA_VERSION=$release node "$repo/web/scripts/pack-packages.mjs" "$tarballs" api sdk >"$tmp/pack.log" 2>&1 ||
  { cat "$tmp/pack.log" >&2; fail "the packages didn't pack (is web/ built? npm --prefix web run build)"; }
shopt -s nullglob
api=("$tarballs"/salsa-api-*.tgz)
sdk=("$tarballs"/salsa-sdk-*.tgz)
shopt -u nullglob
[[ ${#api[@]} -eq 1 && ${#sdk[@]} -eq 1 ]] || fail "$tarballs doesn't hold one tarball of each package: $(ls "$tarballs")"
# The README's install line names the files a release has.
line=$(grep '^npm install "\$base' "$repo/web/packages/sdk/README.md") || fail "web/packages/sdk/README.md has no install line"
named=$(v=$release base=B bash -c "npm() { shift; echo \"\$*\"; }; $line")
[[ $named == "B/${api[0]##*/} B/${sdk[0]##*/}" ]] ||
  fail "web/packages/sdk/README.md's install line names $named, not ${api[0]##*/} and ${sdk[0]##*/}"

# 2. The empty project, and the install.
mkdir -p "$host"
cp "$here"/package.json "$here"/tsconfig.json "$here"/run.mjs "$host"/
cp "$repo"/web/packages/sdk/examples/desktop.ts "$host"/
cd "$host"
npm install --offline --ignore-scripts --no-audit --no-fund --cache "$tmp/npm-cache" "${api[0]}" "${sdk[0]}" >"$tmp/install.log" 2>&1 ||
  { cat "$tmp/install.log" >&2; fail "npm install from the two tarballs alone failed"; }
installed=$(cd node_modules && find . -mindepth 1 -maxdepth 2 \( -type d -o -type l \) ! -name '.*' | sort | tr '\n' ' ')
[[ $installed == "./@salsa ./@salsa/api ./@salsa/sdk " ]] || fail "node_modules holds more than the two packages: $installed"

# 3. What @salsa/sdk is.
dir=node_modules/@salsa/sdk
for file in package.json README.md LICENSE.md THIRD-PARTY-NOTICES.md dist/salsa-sdk.js dist/types/index.d.ts; do
  [[ -s $dir/$file ]] || fail "@salsa/sdk has no $file"
done
node - "$dir" "$repo" "$release" <<'EOF' || fail "@salsa/sdk's manifest isn't a published one"
const [dir, repo, release] = process.argv.slice(2);
const fs = require('node:fs');
const path = require('node:path');
const m = JSON.parse(fs.readFileSync(path.join(dir, 'package.json'), 'utf8'));
const api = JSON.parse(fs.readFileSync(path.join(repo, 'api/openapi.json'), 'utf8')).info.version;
const wrong = [];
if (m.name !== '@salsa/sdk' || m.version !== release) wrong.push(`it is ${m.name} ${m.version}, not @salsa/sdk ${release}`);
for (const key of ['private', 'scripts', 'devDependencies']) if (key in m) wrong.push(`it has ${key}`);
if (JSON.stringify(m.dependencies) !== JSON.stringify({ '@salsa/api': api })) wrong.push(`its dependencies are ${JSON.stringify(m.dependencies)}, not @salsa/api ${api} (the API's version)`);
if (JSON.stringify(m.exports) !== JSON.stringify({ '.': { types: './dist/types/index.d.ts', import: './dist/salsa-sdk.js' } })) wrong.push(`its exports are ${JSON.stringify(m.exports)}`);
for (const line of wrong) console.error(`FAIL: @salsa/sdk's package.json: ${line}`);
process.exit(wrong.length > 0 ? 1 : 0);
EOF
extra=$(find "$dir" \( -name '*.test.*' -o -name 'fake-salsa*' -o -name '*.ts' ! -name '*.d.ts' -o -path "$dir/src" -o -path "$dir/examples" \) | head -5)
[[ -z $extra ]] || fail "@salsa/sdk carries sources, tests or examples: $extra"
# The built file, but for the version it says, once.
[[ $(grep -oF "$release" "$dir/dist/salsa-sdk.js" | wc -l) == 1 ]] || fail "dist/salsa-sdk.js doesn't say its version $release once"
tree=$(jq -r .version "$repo/web/packages/sdk/package.json")
sed "s/$release/$tree/" "$dir/dist/salsa-sdk.js" | cmp -s "$repo/web/packages/sdk/dist/salsa-sdk.js" - || fail "@salsa/sdk's dist/salsa-sdk.js isn't the built file"
imports=$(grep -oE '(^|[;}])import[^;]*from"[^"]+"' "$dir/dist/salsa-sdk.js" | sed -E 's/.*from"([^"]+)"/\1/' | sort -u | tr '\n' ' ')
for spec in $imports; do
  [[ $spec == @salsa/api || $spec == node:* ]] || fail "dist/salsa-sdk.js imports $spec: only @salsa/api and node: modules are installed"
done
[[ $imports == *@salsa/api* ]] || fail "dist/salsa-sdk.js doesn't import @salsa/api (it found: $imports)"

# 4. The example, type-checked against the installed declarations.
mkdir -p types
ln -s "$repo/web/node_modules/@types/node" types/node
"$bin/tsc" -p tsconfig.json >"$tmp/tsc.log" 2>&1 ||
  { cat "$tmp/tsc.log" >&2; fail "the SDK's example doesn't type-check against the installed packages"; }
"$bin/tsc" -p tsconfig.json --listFilesOnly >"$tmp/tsc-files.log" 2>&1 || fail "tsc --listFilesOnly failed: $(tail -3 "$tmp/tsc-files.log")"
for entry in sdk/dist/types/index.d.ts api/dist/types/index.d.ts; do
  grep -qF "$host/node_modules/@salsa/$entry" "$tmp/tsc-files.log" || fail "the example was checked without @salsa/$entry"
done

# 5. Run, on a stand-in for Salsa.
node run.mjs || fail "@salsa/sdk doesn't run as installed"
echo "ok: @salsa/sdk $(node -p "require('./$dir/package.json').version") installs from its tarball beside @salsa/api's alone; its example type-checks against them, and it runs"

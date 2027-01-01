#!/usr/bin/env bash
# embed.packages.install: the three packages, installed from their tarballs alone into an empty
# project, are what a host needs: its page's code type-checks and builds, and its backend's
# (@salsa/api) type-checks and runs on Node.
#
#   bash checks/embed/packages.sh          (after `npm --prefix web run build`)
#
# 1. `web/scripts/pack-packages.mjs` makes the tarballs from the packages' built dist/.
# 2. An empty project (checks/embed/packages/: a manifest with no dependency) gets them with
#    `npm install --offline` and a cache of its own, which starts empty: a dependency that the
#    tarballs don't bring fails the install, since nothing can be fetched. Its node_modules then
#    holds @salsa/client, @salsa/elements and @salsa/api and nothing else.
# 3. What each installed package has: its licence, the notices of what it bundles (ghostty-web's
#    and fzstd's licences in @salsa/client, with Ghostty's, Zig's and Unicode's, and every crate
#    `cargo tree` links into the codecs' WebAssembly and the Rust standard library it links,
#    packages/notices.mjs; Lucide's in @salsa/elements; @salsa/api's says
#    it carries none), its README, the files its `exports` name, every file a session or a backend
#    loads (byte for byte the built ones), and no source, test or script. @salsa/api's version is
#    the API's (api/openapi.json's info.version), the others' the packages' one.
# 4. Type-checked with the packages' own declarations checked too (`skipLibCheck` off): host.ts, a
#    typed host (strict), and the plain example's two scripts as JavaScript is checked; and
#    backend.ts, a backend on Node (`nodenext`, Node's types) that lists targets through @salsa/api
#    with a fetch that adds DPoP headers. Then backend.ts runs (run-backend.mjs) on the built
#    JavaScript, against a stand-in for Salsa that checks each request's proof.
# 5. Built: the plain example's two pages bundled by Vite from the installed packages (no import
#    by a bare name is left), and the client's workers and WebAssembly copied to where the pages'
#    `assets` say (/vendor/client/).
#
# The compiler, the bundler and Node's types are the repository's (web/node_modules; the types by
# a link outside node_modules, types/node): the project installs nothing but the tarballs.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
repo=$(cd "$(dirname "$0")/../.." && pwd)
here=$repo/checks/embed/packages
example=$repo/web/examples/plain
bin=$repo/web/node_modules/.bin
if [[ -n ${GATE_TMP:-} ]]; then
  tmp=$GATE_TMP/packages
  rm -rf "$tmp"
  mkdir -p "$tmp"
else
  tmp=$(mktemp -d "${TMPDIR:-/tmp}/salsa-packages.XXXXXX")
  trap 'rm -rf "$tmp"' EXIT
fi
tarballs=$tmp/tarballs
host=$tmp/host

# 1. The tarballs.
node "$repo/web/scripts/pack-packages.mjs" "$tarballs" || fail "the packages didn't pack"
shopt -s nullglob
client=("$tarballs"/salsa-client-*.tgz)
elements=("$tarballs"/salsa-elements-*.tgz)
api=("$tarballs"/salsa-api-*.tgz)
shopt -u nullglob
[[ ${#client[@]} -eq 1 && ${#elements[@]} -eq 1 && ${#api[@]} -eq 1 ]] || fail "$tarballs doesn't hold one tarball of each package: $(ls "$tarballs")"

# 2. The empty project, and the install.
mkdir -p "$host"
cp "$here"/package.json "$here"/tsconfig.json "$here"/tsconfig.example.json "$here"/vite.config.js "$here"/host.ts "$host"/
cp "$here"/tsconfig.backend.json "$here"/backend.ts "$here"/run-backend.mjs "$host"/
cp "$example"/index.html "$example"/elements.html "$example"/host.js "$example"/elements.js "$example"/host.css "$host"/
cd "$host"
npm install --offline --ignore-scripts --no-audit --no-fund --cache "$tmp/npm-cache" "${client[0]}" "${elements[0]}" "${api[0]}" >"$tmp/install.log" 2>&1 ||
  { cat "$tmp/install.log" >&2; fail "npm install from the tarballs alone failed"; }
installed=$(cd node_modules && find . -mindepth 1 -maxdepth 2 \( -type d -o -type l \) ! -name '.*' | sort | tr '\n' ' ')
[[ $installed == "./@salsa ./@salsa/api ./@salsa/client ./@salsa/elements " ]] || fail "node_modules holds more than the three packages: $installed"

# 3. What each installed package has.
version=$(node -p "require('$repo/web/packages/client/package.json').version")
api_version=$(node -p "require('$repo/api/openapi.json').info.version")
for pkg in client elements api; do
  dir=node_modules/@salsa/$pkg
  for file in package.json README.md LICENSE.md THIRD-PARTY-NOTICES.md dist/types/index.d.ts; do
    [[ -s $dir/$file ]] || fail "@salsa/$pkg has no $file"
  done
  want=$version
  [[ $pkg != api ]] || want=$api_version
  node - "$dir" "$pkg" "$want" "$version" <<'EOF' || fail "@salsa/$pkg's manifest isn't a published one"
const [dir, pkg, version, client] = process.argv.slice(2);
const fs = require('node:fs');
const path = require('node:path');
const m = JSON.parse(fs.readFileSync(path.join(dir, 'package.json'), 'utf8'));
const wrong = [];
if (m.name !== `@salsa/${pkg}` || m.version !== version) wrong.push(`it is ${m.name} ${m.version}, not @salsa/${pkg} ${version}`);
for (const key of ['private', 'scripts', 'devDependencies', 'engines']) if (key in m) wrong.push(`it has ${key}`);
if (typeof m.license !== 'string' || m.license === '') wrong.push('it names no licence');
const want = pkg === 'elements' ? { '@salsa/client': client } : {};
if (JSON.stringify(m.dependencies ?? {}) !== JSON.stringify(want)) wrong.push(`its dependencies are ${JSON.stringify(m.dependencies ?? {})}, not ${JSON.stringify(want)}`);
const targets = (v) => (typeof v === 'string' ? [v] : Object.values(v).flatMap(targets));
for (const [entry, target] of Object.entries(m.exports ?? {})) {
  if (entry.includes('internal')) wrong.push(`it exports ${entry}`);
  for (const file of targets(target)) if (!fs.existsSync(path.join(dir, file))) wrong.push(`exports[${entry}] names ${file}, which isn't in the package`);
}
if (m.exports?.['.']?.types === undefined || m.exports?.['.']?.import === undefined) wrong.push("exports['.'] lacks types or import");
for (const line of wrong) console.error(`FAIL: @salsa/${pkg}'s package.json: ${line}`);
process.exit(wrong.length > 0 ? 1 : 0);
EOF
  extra=$(find "$dir" \( -name '*.test.*' -o -name '*.ts' ! -name '*.d.ts' -o -path "$dir/src" -o -name 'internal*' \) | head -5)
  [[ -z $extra ]] || fail "@salsa/$pkg carries sources, tests or Salsa's internals: $extra"
  # Every file a session or a backend loads is the built one.
  built=$repo/web/packages/$pkg/dist
  compared=0
  for file in "$built"/*.js "$built"/*.wasm; do
    [[ -e $file ]] || continue
    compared=$((compared + 1))
    cmp -s "$file" "$dir/dist/$(basename "$file")" || fail "@salsa/$pkg's dist/$(basename "$file") isn't the built file"
  done
  ((compared >= 1)) || fail "$built holds no built .js file to compare @salsa/$pkg's with"
done
for bundled in "ghostty-web" "fzstd" "MIT License" "Permission is hereby granted"; do
  grep -qF "$bundled" node_modules/@salsa/client/THIRD-PARTY-NOTICES.md || fail "@salsa/client's notices lack: $bundled"
done
for bundled in "Lucide" "ISC License" "Permission to use, copy, modify"; do
  grep -qF "$bundled" node_modules/@salsa/elements/THIRD-PARTY-NOTICES.md || fail "@salsa/elements' notices lack: $bundled"
done
# The codecs' WebAssembly: every crate cargo tree links into it, and Ghostty (notices.mjs).
(cd "$repo" && cargo tree -p salsa-codecs --target wasm32-unknown-unknown -e normal --prefix depth --format '{p}' --offline --locked) >"$tmp/tree.txt" 2>"$tmp/tree.log" ||
  { cat "$tmp/tree.log" >&2; fail "cargo tree failed for salsa-codecs"; }
# And the Rust standard library it links, from the toolchain's sysroot for the target.
rustc_version=$(rustc -V | awk '{print $2}')
sysroot_lib=$(rustc --print sysroot)/lib/rustlib/wasm32-unknown-unknown/lib
[[ -n $rustc_version && -d $sysroot_lib ]] || fail "rustc has no standard library for wasm32-unknown-unknown ($sysroot_lib)"
node "$here/notices.mjs" "$tmp/tree.txt" node_modules/@salsa/client/THIRD-PARTY-NOTICES.md "$repo" "$sysroot_lib" "$rustc_version" ||
  fail "@salsa/client's notices don't hold the crates and the Rust standard library linked into dist/salsa_codecs_bg.wasm, or what dist/ghostty-vt.wasm links"
grep -qF "carry no work of others" node_modules/@salsa/api/THIRD-PARTY-NOTICES.md || fail "@salsa/api's notices don't say it carries no work of others"
grep -qF "Business Source License 1.1" node_modules/@salsa/client/LICENSE.md || fail "@salsa/client's LICENSE.md doesn't name Salsa's licence"
for pkg in elements api; do
  cmp -s node_modules/@salsa/client/LICENSE.md node_modules/@salsa/$pkg/LICENSE.md || fail "@salsa/$pkg's LICENSE.md isn't @salsa/client's"
done

# 4. Type-checked: the typed host, strictly; then the plain example's scripts.
"$bin/tsc" -p tsconfig.json >"$tmp/tsc-host.log" 2>&1 ||
  { cat "$tmp/tsc-host.log" >&2; fail "host.ts doesn't type-check against the installed packages"; }
"$bin/tsc" -p tsconfig.example.json >"$tmp/tsc-example.log" 2>&1 ||
  { cat "$tmp/tsc-example.log" >&2; fail "the plain example doesn't type-check against the installed packages"; }
# Against the packages' declarations, not as modules of no known type.
"$bin/tsc" -p tsconfig.example.json --listFilesOnly >"$tmp/tsc-files.log" 2>&1 || fail "tsc --listFilesOnly failed: $(tail -3 "$tmp/tsc-files.log")"
for entry in client/dist/types/index.d.ts elements/dist/types/index.d.ts; do
  grep -qF "$host/node_modules/@salsa/$entry" "$tmp/tsc-files.log" || fail "the plain example was checked without @salsa/$entry"
done
# The backend: on Node, with Node's types; against @salsa/api's declarations; then run.
mkdir types
ln -s "$repo/web/node_modules/@types/node" types/node
"$bin/tsc" -p tsconfig.backend.json >"$tmp/tsc-backend.log" 2>&1 ||
  { cat "$tmp/tsc-backend.log" >&2; fail "backend.ts doesn't type-check against the installed @salsa/api"; }
"$bin/tsc" -p tsconfig.backend.json --listFilesOnly >"$tmp/tsc-backend-files.log" 2>&1 || fail "tsc --listFilesOnly failed: $(tail -3 "$tmp/tsc-backend-files.log")"
grep -qF "$host/node_modules/@salsa/api/dist/types/index.d.ts" "$tmp/tsc-backend-files.log" || fail "backend.ts was checked without @salsa/api/dist/types/index.d.ts"
node run-backend.mjs || fail "backend.ts doesn't run against the installed @salsa/api"

# 5. Built.
"$bin/vite" build --logLevel warn >"$tmp/build.log" 2>&1 ||
  { cat "$tmp/build.log" >&2; fail "the plain example doesn't build against the installed packages"; }
for page in index.html elements.html; do
  [[ -s dist/$page ]] || fail "the build left no dist/$page"
  grep -qE '<script type="module"[^>]* src="/assets/[^"]+\.js"' "dist/$page" || fail "dist/$page loads no built script"
done
bare=$(grep -lE "(from|import)\s*[\"']@salsa/" dist/assets/*.js || true)
[[ -z $bare ]] || fail "a built script still imports a package by name: $bare"
grep -q 'salsa-terminal' dist/assets/*.js || fail "the built scripts don't carry the elements"
mkdir -p dist/vendor/client
cp node_modules/@salsa/client/dist/*.js node_modules/@salsa/client/dist/*.wasm dist/vendor/client/
for asset in net-worker.js display-worker.js codec-worker.js audio-worklet.js ghostty-vt.wasm salsa_codecs_bg.wasm; do
  [[ -s dist/vendor/client/$asset ]] || fail "the installed @salsa/client has no dist/$asset for the pages' assets"
done
echo "ok: @salsa/client and @salsa/elements $version and @salsa/api $api_version install from their tarballs alone; host.ts and the plain example type-check and build against them, and backend.ts type-checks and runs"

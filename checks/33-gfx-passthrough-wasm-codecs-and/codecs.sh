#!/usr/bin/env bash
# Gate 33: the WASM codecs as built and served.
# - The wasm-bindgen CLI is the version Cargo.lock pins for the wasm-bindgen crate: the glue and the
#   module only work together.
# - crates/salsa-codecs pins ironrdp-graphics and ironrdp-pdu exactly as salsa frame and the adapter
#   do, and wasm-bindgen exactly, and inherits the workspace's lints (unsafe forbidden).
# - web/dist/app/assets/ holds exactly one salsa_codecs_bg.wasm, in the client's assets
#   (client-HASH/): it compiles, its target_features section names simd128, and it exports its API.
# - The release binary, run without --web-root, serves that file as application/wasm, byte for byte.
set -euo pipefail
source "$REPO_ROOT/checks/00-walking-skeleton/lib.sh"
W=$(mktemp -d "${GATE_TMP:-/tmp}/phase33-codecs.XXXXXX")
SERVE=""
# shellcheck disable=SC2329  # the EXIT trap calls it
cleanup() {
  if [[ -n $SERVE ]]; then kill -TERM "$SERVE" 2>/dev/null || true; wait "$SERVE" 2>/dev/null || true; fi
  rm -rf "$W"
}
trap cleanup EXIT

# --- The CLI and the lock -------------------------------------------------------------------------------
command -v wasm-bindgen >/dev/null || fail "wasm-bindgen isn't on PATH: the dev shell's flake provides it"
cli=$(wasm-bindgen --version | awk '{ print $2 }')
lock=$(python3 -I - <<'PY'
import tomllib
pkgs = [p for p in tomllib.load(open("Cargo.lock", "rb"))["package"] if p["name"] == "wasm-bindgen"]
print(" ".join(sorted({p["version"] for p in pkgs})))
PY
)
[[ -n $lock ]] || fail "Cargo.lock has no wasm-bindgen package"
[[ $lock == "$cli" ]] || fail "the wasm-bindgen CLI is $cli, but Cargo.lock pins the crate at $lock"

# --- The crate's pins -----------------------------------------------------------------------------------
python3 -I - <<'PY' || exit 1
import sys
import tomllib

def deps(path):
    t = tomllib.load(open(path, "rb"))
    out = {}
    for k, v in t.get("dependencies", {}).items():
        out[k] = v if isinstance(v, str) else v.get("version", "workspace" if v.get("workspace") else "")
    return t, out

codecs, cd = deps("crates/salsa-codecs/Cargo.toml")
_, fd = deps("crates/salsa-frame/Cargo.toml")
_, ad = deps("crates/salsa-adapter/Cargo.toml")
problems = []
if codecs.get("lints", {}).get("workspace") is not True:
    problems.append("crates/salsa-codecs doesn't set [lints] workspace = true")
for name in ("ironrdp-graphics", "ironrdp-pdu"):
    want = ad.get(name)
    if not want or not want.startswith("="):
        problems.append(f"the adapter doesn't pin {name} with =")
    elif cd.get(name) != want:
        problems.append(f"salsa-codecs has {name} {cd.get(name)!r}, the adapter {want!r}")
if cd.get("ironrdp-graphics") != fd.get("ironrdp-graphics"):
    problems.append(f"salsa-codecs and salsa frame differ on ironrdp-graphics: {cd.get('ironrdp-graphics')!r}, {fd.get('ironrdp-graphics')!r}")
wb = cd.get("wasm-bindgen")
if wb == "workspace":
    root = tomllib.load(open("Cargo.toml", "rb"))
    wb = root["workspace"]["dependencies"].get("wasm-bindgen")
    wb = wb if isinstance(wb, str) else (wb or {}).get("version")
if not wb or not str(wb).startswith("="):
    problems.append(f"wasm-bindgen isn't pinned with = for salsa-codecs: {wb!r}")
if problems:
    sys.exit("FAIL: " + "; ".join(problems))
PY

# --- The built module -----------------------------------------------------------------------------------
shopt -s nullglob
mods=(web/dist/app/assets/client-*/salsa_codecs_bg.wasm web/dist/assets/salsa_codecs_bg*.wasm web/dist/app/assets/salsa_codecs_bg*.wasm)
shopt -u nullglob
((${#mods[@]} == 1)) || fail "web/dist holds ${#mods[@]} salsa_codecs_bg wasm files (${mods[*]}), want exactly 1, in app/assets/client-HASH/ (web.build makes it)"
[[ ${mods[0]} == web/dist/app/assets/client-*/salsa_codecs_bg.wasm ]] || fail "the codecs are at ${mods[0]}, not in the app's client assets"
mod=${mods[0]}
node - "$mod" <<'JS' || fail "the built module: see above"
const fs = require('node:fs');
const file = process.argv[2];
const m = new WebAssembly.Module(fs.readFileSync(file));
const features = WebAssembly.Module.customSections(m, 'target_features')
  .map((s) => Buffer.from(s).toString('latin1')).join('');
if (!features.includes('simd128')) {
  console.error(`FAIL: ${file} wasn't built with simd128 (its target_features: ${JSON.stringify(features)})`);
  process.exit(1);
}
const names = WebAssembly.Module.exports(m).map((e) => e.name);
const want = ['decoders_new', 'decoders_decode', 'progressive_split', 'progressivetiles_new',
  'progressivetiles_begin_frame', 'progressivetiles_end_frame', 'progressivetiles_delete_surface',
  'progressivetiles_decode'];
const missing = want.filter((n) => !names.includes(n));
if (missing.length) {
  console.error(`FAIL: ${file} lacks the exports ${missing.join(', ')} (it has ${names.join(', ')})`);
  process.exit(1);
}
JS

# --- Served by the release binary, built in -------------------------------------------------------------
[[ -x $SALSA_BIN ]] || fail "$SALSA_BIN is missing (the build.release check builds it)"
state=$(mktemp -d "$W/state.XXXXXX")
: >"$W/serve.out"
"$SALSA_BIN" serve --dev --listen 127.0.0.1:0 --state-dir "$state" >"$W/serve.out" 2>"$W/serve.err" </dev/null &
SERVE=$!
url=""
for ((i = 0; i < 1000; i++)); do
  url=$(jq -r 'select(.event? == "listening") | .url' "$W/serve.out" 2>/dev/null | head -n 1)
  [[ -n $url ]] && break
  alive "$SERVE" || fail "salsa serve without --web-root exited: $(tail -c 600 "$W/serve.err")"
  sleep 0.01
done
[[ -n $url ]] || fail "salsa serve printed no startup line within 10 s"
name=${mod#web/dist/}
code=$(curl -sS -k -o "$W/served.wasm" -D "$W/served.h" -w '%{http_code}' "$url/$name") || fail "curl $url/$name failed"
[[ $code == 200 ]] || fail "GET /$name: HTTP $code"
grep -iq '^content-type: application/wasm' "$W/served.h" || fail "GET /$name isn't application/wasm: $(cat "$W/served.h")"
cmp -s "$W/served.wasm" "$mod" || fail "the binary serves another $name than web/dist holds"
echo ok

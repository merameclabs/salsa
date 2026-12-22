#!/usr/bin/env bash
# Gate 32: the release binary carries its web client. Black-box:
# - the release salsa, hard-linked alone into an empty directory, says so in `salsa version`, with
#   web/dist's count of files and bytes;
# - `salsa serve --dev` from an empty working directory, with a state directory that doesn't exist
#   yet and no --web-root, serves the web application's web/dist/app/index.html at /app/ and at
#   its deep links, and each file under web/dist/app/assets at /app/assets/PATH, byte for byte, with
#   their types, Cache-Control and the security headers; / sends the browser to /app/; HEAD works;
#   nothing else of web/dist, and no path out of it, is reachable; it warns of no web root; the
#   working directory stays empty; it stops cleanly;
# - the edge's sandbox without --web-root can't read web/dist, and with it can (gate 23's tool);
# - --web-root DIR still serves DIR, and only DIR, with the same headers, and serves a rebuild
#   into DIR (web/scripts/sync-dir.mjs, as `npm run build` does it) without a restart.
set -euo pipefail
source "$REPO_ROOT/checks/00-walking-skeleton/lib.sh"
DEV=${SALSA_DEV_BIN:-$REPO_ROOT/target/release/salsa-dev}
DIST=$REPO_ROOT/web/dist
W=$(mktemp -d "${GATE_TMP:-/tmp}/phase32-package.XXXXXX")
BIN=$W/bin/salsa
SALSA_PID=""

stop() { # fails unless salsa serve exits 0 within 2 s of SIGTERM
  local pid=$SALSA_PID t0 rc=0
  [[ -n $pid ]] || return 0
  SALSA_PID=""
  t0=$(mono_ms)
  kill -TERM "$pid" 2>/dev/null || return 0
  while alive "$pid" && (($(mono_since "$t0") < 2000)); do sleep 0.01; done
  if alive "$pid"; then
    kill -KILL "$pid" 2>/dev/null
    wait "$pid" 2>/dev/null || true
    fail "salsa serve was still running 2 s after SIGTERM"
  fi
  wait "$pid" || rc=$?
  ((rc == 0)) || fail "salsa serve exited $rc after SIGTERM: $(tail -c 600 "$ERR")"
}
cleanup() {
  if [[ -n $SALSA_PID ]]; then kill -KILL "$SALSA_PID" 2>/dev/null || true; fi
  rm -f "$BIN"
}
trap cleanup EXIT

[[ -x $SALSA_BIN ]] || fail "$SALSA_BIN is missing (the build.release check builds it)"
[[ -f $DIST/app/index.html ]] || fail "$DIST/app/index.html is missing (the web.build check builds it)"
[[ ! -e $DIST/index.html && ! -e $DIST/assets ]] ||
  fail "web/dist holds the old page's index.html or assets/: the build empties web/dist first"
mkdir -p "$W/bin" "$W/run"
# A hard link: the gate's directory is on target/'s filesystem, and the binary is hundreds of MB.
ln "$SALSA_BIN" "$BIN" 2>/dev/null || cp "$SALSA_BIN" "$BIN"

# 1. salsa version.
n=$(find "$DIST" -type f | wc -l)
bytes=$(find "$DIST" -type f -printf '%s\n' | awk '{ s += $1 } END { print s + 0 }')
"$BIN" version >"$W/version.out" </dev/null || fail "salsa version failed"
want="web client: built in ($n files, $bytes bytes)"
[[ $(sed -n 2p "$W/version.out") == "$want" ]] ||
  fail "salsa version's second line: want '$want', got: $(cat "$W/version.out")"
echo "ok: salsa version says '$want'"

# serve_alone STATE [ARGS...]: salsa serve --dev from the empty $W/run, as the linked binary.
serve_alone() {
  local state=$1 line="" i
  shift
  OUT=$W/$(basename "$state").out
  ERR=$W/$(basename "$state").err
  : >"$OUT"
  : >"$ERR"
  (cd "$W/run" && exec "$BIN" serve --dev --listen 127.0.0.1:0 --state-dir "$state" "$@") >"$OUT" 2>"$ERR" </dev/null &
  SALSA_PID=$!
  for ((i = 0; i < 1500; i++)); do
    line=$(jq -cR 'fromjson? | select(.event? == "listening")' "$OUT" 2>/dev/null | head -n 1)
    [[ -n $line ]] && break
    alive "$SALSA_PID" || fail "salsa serve exited before listening: $(tail -c 800 "$ERR")"
    sleep 0.01
  done
  [[ -n $line ]] || fail "salsa serve printed no startup line within 15 s"
  URL=$(jq -r .url <<<"$line")
}

get() { # PATH NAME: GET PATH's status; its body and headers in $W/NAME.body and .headers
  curl -sk --path-as-is -o "$W/$2.body" -D "$W/$2.headers" -w '%{http_code}' "$URL$1"
}
hdr() { # NAME HEADER: the header's value, trimmed
  grep -i "^$2:" "$W/$1.headers" | head -n 1 | cut -d: -f2- | tr -d '\r' | sed -E 's/^ +//; s/ +$//'
}
type_of() { # PATH: the Content-Type for its extension
  case $1 in
    *.html) echo 'text/html; charset=utf-8' ;;
    *.js | *.mjs) echo 'text/javascript; charset=utf-8' ;;
    *.css) echo 'text/css; charset=utf-8' ;;
    *.wasm) echo 'application/wasm' ;;
    *.json | *.map) echo 'application/json' ;;
    *.webmanifest) echo 'application/manifest+json' ;;
    *.svg) echo 'image/svg+xml' ;;
    *.png) echo 'image/png' ;;
    *.ico) echo 'image/x-icon' ;;
    *.woff2) echo 'font/woff2' ;;
    *.txt) echo 'text/plain; charset=utf-8' ;;
    *) echo 'application/octet-stream' ;;
  esac
}
secure() { # NAME: the security headers every response carries
  local csp
  csp=$(hdr "$1" content-security-policy)
  [[ $csp == *"default-src 'self'"* && $csp == *"frame-ancestors 'none'"* ]] || fail "$1: Content-Security-Policy is '$csp'"
  [[ $(hdr "$1" x-content-type-options) == nosniff ]] || fail "$1: no X-Content-Type-Options: nosniff"
  [[ $(hdr "$1" referrer-policy) == no-referrer ]] || fail "$1: no Referrer-Policy: no-referrer"
  [[ $(hdr "$1" cross-origin-opener-policy) == same-origin ]] || fail "$1: no Cross-Origin-Opener-Policy: same-origin"
  [[ $(hdr "$1" cross-origin-embedder-policy) == require-corp ]] || fail "$1: no Cross-Origin-Embedder-Policy: require-corp"
}
served() { # PATH FILE NAME CACHE [media]: PATH answers FILE's bytes, with its type (with
  # `media`, only its media type, before any `;`: --web-root's ServeDir sends no charset) and
  # Cache-Control CACHE
  local path=$1 file=$2 name=$3 cache=$4 mode=${5:-exact} code got want
  code=$(get "$path" "$name")
  [[ $code == 200 ]] || fail "GET $path: $code, want 200"
  cmp -s "$file" "$W/$name.body" || fail "GET $path isn't ${file#"$REPO_ROOT"/} byte for byte"
  got=$(hdr "$name" content-type)
  want=$(type_of "$file")
  if [[ $mode == media ]]; then got=${got%%;*} want=${want%%;*}; fi
  [[ $got == "$want" ]] || fail "GET $path: Content-Type '$(hdr "$name" content-type)', want '$want'"
  [[ $(hdr "$name" cache-control) == "$cache" ]] ||
    fail "GET $path: Cache-Control '$(hdr "$name" cache-control)', want '$cache'"
  secure "$name"
}
IMMUTABLE='public, max-age=31536000, immutable'

# 2. The built-in client, with no web root anywhere in reach.
serve_alone "$W/state"
# The root sends the browser to the app.
code=$(get / root)
[[ $code == 303 && $(hdr root location) == /app/ ]] || fail "GET /: $code to '$(hdr root location)', want 303 to /app/"
[[ -z $(hdr root cache-control) ]] || fail "GET /: Cache-Control '$(hdr root cache-control)' on a redirect"
secure root
k=0
while IFS= read -r -d '' f; do
  rel=${f#"$DIST"/}
  case $rel in
    app/assets/*)
      served "/$rel" "$f" "asset$k" "$IMMUTABLE"
      k=$((k + 1))
      ;;
    app/index.html)
      # The application's page at /app/ and at every deep link under it.
      served /app/ "$f" app-index no-cache
      served /app/targets/dev-ssh "$f" app-deep no-cache
      ;;
    app/frame.html)
      # The iframe page at /embed/frame; at /app/frame.html, as at any deep link under /app/, the
      # application's page.
      served /embed/frame "$f" app-frame no-cache
      served /app/frame.html "$DIST/app/index.html" app-frame-deep no-cache
      ;;
    app/sw.js)
      # The app's service worker, fetched again each time, as the page is.
      served /app/sw.js "$f" app-sw no-cache
      ;;
    app/manifest.webmanifest)
      # The app's manifest, fetched again each time, as the page is.
      served /app/manifest.webmanifest "$f" app-manifest no-cache
      ;;
    app/icons/*)
      # Its icons (the manifest's and the Home Screen's), at their fixed names.
      served "/$rel" "$f" "icon-${rel##*/}" no-cache
      ;;
    *)
      code=$(get "/$rel" "other$k")
      [[ $code == 404 ]] || fail "GET /$rel (web/dist's top-level $rel): $code, want 404: only /app/ and /app/assets/ are served"
      ;;
  esac
done < <(find "$DIST" -type f -print0)
((k > 0)) || fail "web/dist/app/assets has no files"
read -r code size < <(curl -sk -I -o /dev/null -D "$W/head.headers" -w '%{http_code} %{size_download}\n' "$URL/app/")
[[ $code == 200 ]] || fail "HEAD /app/: $code, want 200"
[[ $(hdr head content-length) == "$(stat -c %s "$DIST/app/index.html")" ]] ||
  fail "HEAD /app/: Content-Length '$(hdr head content-length)', want $(stat -c %s "$DIST/app/index.html")"
((size == 0)) || fail "HEAD /app/ sent a body of $size bytes"
asset=$(find "$DIST/app/assets" -type f -name '*.js' | head -n 1)
for path in /index.html /assets/ /assets/no-such-file.js "/assets/${asset#"$DIST"/app/assets/}" /assets/../index.html \
  /assets/%2e%2e/index.html /assets/..%2Findex.html /web/dist/index.html "/${asset#"$DIST"/}x" \
  /app/assets/ /app/assets/no-such-file.js /app/assets/../index.html /app/assets/..%2Findex.html \
  /app/assets/../../app/index.html /app/assets/%2e%2e/%2e%2e/mcp-app/live-view.html; do
  code=$(get "$path" miss)
  [[ $code == 404 ]] || fail "GET $path: $code, want 404"
done
if grep -qiE 'no web client|web root has no index' "$ERR"; then
  fail "salsa serve warned of its web client: $(grep -iE 'no web client|web root has no index' "$ERR" | head -n 2)"
fi
[[ -z $(ls -A "$W/run") ]] || fail "salsa serve wrote into its working directory: $(ls -A "$W/run")"
stop
echo "ok: salsa serve, alone and with no --web-root, serves web/dist's $((k + 1)) files byte for byte, with their types and caching"

# 3. The edge's sandbox reads no web root unless it is given one (gate 23's salsa-dev sandbox).
"$DEV" sandbox edge --state-dir "$W/state" --dev read "$DIST/app/index.html" >"$W/sb1.json" 2>"$W/sb1.err" </dev/null ||
  fail "salsa-dev sandbox edge read (no --web-root) exited non-zero: $(tail -c 400 "$W/sb1.err")"
jq -e '.ok == false and .errno == "EACCES"' "$W/sb1.json" >/dev/null ||
  fail "the edge's sandbox without --web-root reads web/dist: $(head -c 400 "$W/sb1.json")"
"$DEV" sandbox edge --state-dir "$W/state" --dev --web-root "$DIST" read "$DIST/app/index.html" >"$W/sb2.json" 2>"$W/sb2.err" </dev/null ||
  fail "salsa-dev sandbox edge --web-root read exited non-zero: $(tail -c 400 "$W/sb2.err")"
jq -e '.ok == true' "$W/sb2.json" >/dev/null || fail "the edge's sandbox with --web-root can't read it: $(head -c 400 "$W/sb2.json")"
echo "ok: the edge's sandbox reads web/dist only when --web-root names it"

# 4. --web-root still serves a directory instead (for developing the web client).
O=$W/override
mkdir -p "$O/app/assets"
printf '<!doctype html><div data-testid="app">override-%s</div>\n' "$RANDOM$RANDOM" >"$O/app/index.html"
printf 'export const x = %s;\n' "$RANDOM" >"$O/app/assets/x.js"
serve_alone "$W/state2" --web-root "$O"
code=$(get / o-root)
[[ $code == 303 && $(hdr o-root location) == /app/ ]] || fail "with --web-root, GET /: $code to '$(hdr o-root location)', want 303 to /app/"
served /app/ "$O/app/index.html" o-index no-cache media
served /app/assets/x.js "$O/app/assets/x.js" o-asset "$IMMUTABLE" media
code=$(get "/${asset#"$DIST"/}" o-miss)
[[ $code == 404 ]] || fail "with --web-root, the built-in ${asset#"$DIST"/} answered $code, want 404"
# A rebuild while it runs is served: `npm run build` builds beside its web root and syncs the root
# from that with web/scripts/sync-dir.mjs, and the edge's Landlock rule is on the directory's inode,
# so the script must change the directory in place, never delete and remake it.
N=$W/rebuilt
mkdir -p "$N/app/assets"
printf '<!doctype html><div data-testid="app">rebuilt-%s</div>\n' "$RANDOM$RANDOM" >"$N/app/index.html"
printf 'export const y = %s;\n' "$RANDOM" >"$N/app/assets/y.js"
inode=$(stat -c %i "$O")
node "$REPO_ROOT/web/scripts/sync-dir.mjs" "$N" "$O" >/dev/null ||
  fail "web/scripts/sync-dir.mjs $N $O exited non-zero"
[[ -d $O && $(stat -c %i "$O") == "$inode" ]] || fail "web/scripts/sync-dir.mjs didn't leave $O there (the same directory)"
diff -r "$N" "$O" >/dev/null || fail "web/scripts/sync-dir.mjs didn't make $O hold what $N holds: $(diff -r "$N" "$O" | head -5)"
served /app/ "$O/app/index.html" o-rebuilt no-cache media
served /app/assets/y.js "$O/app/assets/y.js" o-rebuilt-asset "$IMMUTABLE" media
code=$(get /app/assets/x.js o-gone)
[[ $code == 404 ]] || fail "with --web-root, after the rebuild the old build's x.js answered $code, want 404"
stop
echo "ok: --web-root DIR serves DIR's client instead, with the same headers, and a rebuild into it while it runs"

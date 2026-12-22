#!/usr/bin/env bash
# Gate 00 black-box checks of `salsa serve --dev`: the startup line, routes, security headers (the
# app's page's), the first-frame deadline on /swp, and graceful shutdown.
set -euo pipefail
source "$REPO_ROOT/checks/00-walking-skeleton/lib.sh"
trap salsa_stop EXIT
salsa_start
T=$SALSA_STATE

# The server's root opens the web application (old-page-removed: the old page it served went), whose
# page holds the element the app mounts in.
read -r code location < <(curl -sk -o /dev/null -w '%{http_code} %{redirect_url}\n' "$SALSA_URL/")
[[ $code == 303 && $location == "$SALSA_URL/app/" ]] || fail "GET / returned $code to '$location', want 303 to /app/"
code=$(curl -sk -o "$T/index.html" -D "$T/index.headers" -w '%{http_code}' "$SALSA_URL/app/")
[[ $code == 200 ]] || fail "GET /app/ returned $code"
grep -q '<div id="app"></div>' "$T/index.html" || fail 'GET /app/ has no element with id="app"'
if tr -d '\n' <"$T/index.html" | grep -Eq '<script[^>]*>[^<]*[^[:space:]<][^<]*</script>'; then
  fail "index.html contains an inline script"
fi

header() { grep -i "^$1:" "$T/index.headers" | head -n 1 | cut -d: -f2- | tr -d '\r'; }
csp=$(header content-security-policy)
for want in "default-src 'self'" "object-src 'none'" "frame-ancestors 'none'" "base-uri 'none'"; do
  [[ $csp == *"$want"* ]] || fail "Content-Security-Policy lacks $want (got: $csp)"
done
# Exact keywords: 'wasm-unsafe-eval' is allowed (the terminal needs it for WebAssembly).
[[ $csp != *"'unsafe-inline'"* && $csp != *"'unsafe-eval'"* ]] ||
  fail "Content-Security-Policy allows 'unsafe-inline' or 'unsafe-eval'"
[[ $(header x-content-type-options) == *nosniff* ]] || fail "X-Content-Type-Options: nosniff is missing"
[[ $(header referrer-policy) == *no-referrer* ]] || fail "Referrer-Policy: no-referrer is missing"

[[ $(curl -sk "$SALSA_URL/healthz") == ok ]] || fail "/healthz did not return ok"
code=$(curl -sk -o /dev/null -w '%{http_code}' "$SALSA_URL/no-such-page")
[[ $code == 404 ]] || fail "an unknown path returned $code, want 404"

# A WebSocket that never sends Hello is closed at the 5 s first-frame deadline. Process
# substitution keeps `sleep` out of the timing.
start=$(stamp)
timeout 9 websocat -k -b -E "$SALSA_SWP" >/dev/null 2>&1 < <(sleep 10) || true
elapsed=$(awk -v us="$(us_since "$start")" 'BEGIN { printf "%.2f", us / 1e6 }')
awk -v e="$elapsed" 'BEGIN { exit !(e >= 4.5 && e <= 6.5) }' ||
  fail "an idle SWP connection was closed after $elapsed s; want about 5 s (4.5–6.5)"

trap - EXIT
salsa_stop || fail "salsa serve didn't shut down cleanly within 2 s of SIGTERM"
echo "ok"

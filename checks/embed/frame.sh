#!/usr/bin/env bash
# The iframe page, black-box on `salsa serve --dev` with the built web client: /embed/frame may be
# framed by the origins `[embed] origins` lists and no other (`frame-ancestors` names exactly them),
# every other page by none (`frame-ancestors 'none'`), and without [embed] the frame by none either.
# Its connection, /swp/embed, refuses another origin's upgrade, and without [embed] every upgrade.
set -euo pipefail
source "$REPO_ROOT/checks/10-identity/lib.sh"
trap 'salsa_stop || true' EXIT
[[ -f $REPO_ROOT/web/dist/app/frame.html ]] || fail "web/dist/app/frame.html is missing (00.web.build makes it)"

LISTED='http://localhost:8453 https://portal.example.com'
csp_of() { # PATH: the page's Content-Security-Policy
  curl -sk -o /dev/null -D "$W/h" "$SALSA_URL$1" || fail "GET $1 failed"
  tr -d '\r' <"$W/h" | sed -n 's/^content-security-policy: //Ip' | head -1
}
ancestors() { # PATH: its frame-ancestors' sources
  csp_of "$1" | tr ';' '\n' | sed -n 's/^ *frame-ancestors //p'
}
upgrade() { # PATH ORIGIN: the status of a WebSocket upgrade of PATH from ORIGIN, over HTTP/1.1 as a
  # browser's is (the edge offers HTTP/2 too, with no WebSocket over it)
  curl -sk --http1.1 -o /dev/null -w '%{http_code}' --max-time 5 "$SALSA_URL$1" -H 'Connection: Upgrade' \
    -H 'Upgrade: websocket' -H 'Sec-WebSocket-Version: 13' -H 'Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==' \
    -H "Origin: $2" || true
}

# With [embed]: the frame names the listed origins, exactly, and nothing else.
STATE=$W/listed
printf '[embed]\norigins = ["http://localhost:8453", "https://portal.example.com"]\nprincipals = ["dev"]\n' >"$W/listed.toml"
dev_start "$W/listed.toml"
got=$(ancestors /embed/frame)
[[ $got == "$LISTED" ]] || fail "/embed/frame's frame-ancestors is '$got', want '$LISTED'"
curl -sk "$SALSA_URL/embed/frame" | grep -q '<script type="module"' || fail "/embed/frame isn't the frame's page"
# The rest of the policy is every page's.
frame=$(csp_of /embed/frame)
page=$(csp_of /)
[[ ${frame/"frame-ancestors $LISTED"/"frame-ancestors 'none'"} == "$page" ]] ||
  fail "/embed/frame's policy differs from every page's in more than frame-ancestors: '$frame' vs '$page'"
for path in / /app/ /healthz /version /api/v1/targets; do
  got=$(ancestors "$path")
  [[ $got == "'none'" ]] || fail "$path's frame-ancestors is '$got', want 'none'"
done
# Its connection: another origin, a look-alike of a listed one, or null, is refused at the upgrade.
for origin in https://evil.example http://localhost:8454 null; do
  status=$(upgrade /swp/embed "$origin")
  [[ $status == 403 ]] || fail "/swp/embed from $origin answered $status, want 403"
done
salsa_stop

# Without [embed]: nothing frames it, and its connection is refused.
STATE=$W/bare
: >"$W/bare.toml"
dev_start "$W/bare.toml"
got=$(ancestors /embed/frame)
[[ $got == "'none'" ]] || fail "without [embed], /embed/frame's frame-ancestors is '$got', want 'none'"
status=$(upgrade /swp/embed "${SALSA_URL%/}")
[[ $status == 404 ]] || fail "without [embed], /swp/embed answered $status, want 404"
echo "ok: /embed/frame is framed by [embed] origins alone; every other page by none"

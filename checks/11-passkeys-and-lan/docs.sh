#!/usr/bin/env bash
# Gate 11: the homelab docs. docs/homelab.md has the five sections, and names the keys, flags and
# commands a homelab needs; the README links it and docs/dev-recipes.md names `just dev-lan`.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
D=$REPO_ROOT/docs/homelab.md
[[ -f $D ]] || fail "docs/homelab.md doesn't exist"
for h in "## Single-domain mode" "## What it gives up" "## Setting it up" "## Passkeys" "## What Salsa won't connect to"; do
  grep -qxF "$h" "$D" || fail "docs/homelab.md has no line '$h'"
done
for term in '[tls]' cert_file key_file --listen --public-url allow_loopback __Host- 'salsa target add' \
  'salsa user grant' 'salsa user revoke'; do
  grep -qF -- "$term" "$D" || fail "docs/homelab.md doesn't mention $term"
done
grep -qF 'docs/homelab.md' "$REPO_ROOT/README.md" || fail "README.md doesn't link docs/homelab.md"
grep -qF 'just dev-lan' "$REPO_ROOT/docs/dev-recipes.md" || fail "docs/dev-recipes.md doesn't mention just dev-lan"
echo ok

#!/usr/bin/env bash
# Gate 11: the passkey dependency and its advisory exception.
# - webauthn-rs is the workspace dependency `{ version = "0.6.2", default-features = false, features
#   = ["conditional-ui"] }`, salsa-control is the only workspace crate that names it, and it
#   resolves with exactly those features and `danger-allow-state-serialisation`, which salsa-control
#   adds: a ceremony's state is held in the store between its two requests, which may reach two
#   nodes of a cluster. The store is the server's; the state is never given to the browser, which is
#   the danger that feature's name warns of. No other `danger-` feature.
# - deny.toml ignores exactly two advisories, each with a reason: RUSTSEC-2023-0071 (rsa, below),
#   and RUSTSEC-2026-0543, the notice that chrono is unmaintained (no vulnerability, no patched
#   version). Anything more, or less, fails.
# - chrono reaches the tree only through cedar-policy-core: that is its one dependent, and the
#   supervisor's and the adapter's trees don't have it.
# - rsa, that advisory's crate, reaches the tree only through webauthn-rs: its dependent is
#   crypto-glue, whose dependents are webauthn-rs's own crates. It also reaches the adapter through
#   IronRDP's sspi and picky (with winscard, sspi's), which parse RDP's certificates; the adapter
#   holds no RSA private key (an RDP login is a password's, by Kerberos or NTLM: never a smart
#   card's). rsa's dependents are exactly
#   crypto-glue, picky, sspi and winscard, and the last three's dependents are IronRDP's own.
# - The supervisor's normal tree has neither webauthn-rs nor rsa; the adapter's has no webauthn-rs.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}

python3 -I - "$REPO_ROOT/Cargo.toml" "$REPO_ROOT/deny.toml" <<'PY'
import sys
import tomllib

cargo = tomllib.load(open(sys.argv[1], "rb"))
dep = cargo.get("workspace", {}).get("dependencies", {}).get("webauthn-rs")
want = {"version": "0.6.2", "default-features": False, "features": ["conditional-ui"]}
if dep != want:
    sys.exit(f"FAIL: [workspace.dependencies] webauthn-rs is {dep!r}, want {want!r}")
deny = tomllib.load(open(sys.argv[2], "rb"))
ignore = deny.get("advisories", {}).get("ignore", [])
ok = (
    len(ignore) == 2
    and all(isinstance(i, dict) and str(i.get("reason", "")).strip() != "" for i in ignore)
    and [i.get("id") for i in ignore] == ["RUSTSEC-2023-0071", "RUSTSEC-2026-0543"]
)
if not ok:
    sys.exit(f"FAIL: deny.toml's [advisories] ignore is {ignore!r}; want RUSTSEC-2023-0071 and "
             "RUSTSEC-2026-0543 alone, in that order, each with a reason")
PY

users=$(cargo metadata --format-version 1 --locked --no-deps |
  jq -r '.packages[] | select(any(.dependencies[]; .name == "webauthn-rs")) | .name' | sort -u)
[[ $users == salsa-control ]] || fail "the workspace crates that name webauthn-rs are '${users//$'\n'/, }'; want salsa-control"

features=$(cargo metadata --format-version 1 --locked |
  jq -c '[.resolve.nodes[] | select(.id | test("[#/]webauthn-rs@")) | .features] | first')
[[ $features == '["conditional-ui","danger-allow-state-serialisation"]' ]] ||
  fail "webauthn-rs resolves with the features $features; want [\"conditional-ui\",\"danger-allow-state-serialisation\"]"

# Not salsa-workspace-hack: it names every dependency that the workspace's crates would else build
# with different features (checks/crates/hack.py), rsa among them, and holds no code that could
# use one (that check holds its lib.rs empty). A crate that depends on it can't name rsa: only
# its own manifest gives it that, and such a crate is listed here as rsa's dependent like any other.
dependents() { # CRATE: the crates that depend on CRATE directly, by name
  cargo tree --locked -i "$1" -e normal --depth 1 --prefix none --format '{p}' |
    awk -v c="$1" '$1 != c && $1 != "salsa-workspace-hack" { print $1 }' | sort -u
}
rsa=$(dependents rsa) || fail "cargo tree -i rsa failed: is webauthn-rs in the tree?"
[[ $rsa == $'crypto-glue\npicky\nsspi\nwinscard' ]] ||
  fail "rsa's dependents are '${rsa//$'\n'/, }'; want crypto-glue (webauthn-rs), and picky, sspi and winscard (IronRDP)"
# IronRDP's route: sspi, picky and winscard depend on each other and on nothing outside IronRDP.
for c in sspi picky winscard; do
  while read -r d; do
    [[ $d == sspi || $d == picky || $d == winscard || $d == ironrdp-connector ]] ||
      fail "$c (and with it rsa) is a dependency of $d, outside IronRDP's connector"
  done <<<"$(dependents "$c")"
done
glue=$(dependents crypto-glue) || fail "cargo tree -i crypto-glue failed"
[[ -n $glue ]] || fail "crypto-glue has no dependents"
while read -r c; do
  [[ $c == webauthn-rs-core || $c == webauthn-attestation-ca ]] ||
    fail "crypto-glue (and with it rsa) is a dependency of $c, outside webauthn-rs"
done <<<"$glue"

# RUSTSEC-2026-0543: chrono is Cedar's alone.
chrono=$(dependents chrono) || fail "cargo tree -i chrono failed: if chrono left the tree, remove RUSTSEC-2026-0543 from deny.toml and this check's lines for it"
[[ $chrono == cedar-policy-core ]] ||
  fail "chrono's dependents are '${chrono//$'\n'/, }'; want cedar-policy-core alone"

for crate in salsa-supervisor salsa-adapter; do
  tree=$(cargo tree --locked -p "$crate" -e normal --prefix none --format '{p}' | awk '{ print $1 }' | sort -u)
  bads=(webauthn-rs webauthn-rs-core crypto-glue chrono)
  # The adapter speaks RDP: rsa reaches it through sspi, picky and winscard alone.
  if [[ $crate == salsa-supervisor ]]; then bads+=(rsa); fi
  for bad in "${bads[@]}"; do
    if grep -qxF "$bad" <<<"$tree"; then fail "$crate's dependency tree contains $bad"; fi
  done
done
echo ok

#!/usr/bin/env bash
# The first page of the targets' lists on an instance of thousands. Login mode with the test IdP
# (gate 19's set-up), then `salsa-dev seed` into the running server's store: 5,000 targets in 50
# roles, 500 people, alice able to use 3,000 and carol an admin. Each of GET /api/v1/targets (alice)
# and GET /api/v1/admin/targets (carol), with no filter, with `q=zz-4999` and with `kind=rdp`, asked
# 20 times on one connection after a first that isn't counted: the answers checked once, and each
# one's median and slowest time printed as one JSON object.
set -euo pipefail
source "$REPO_ROOT/checks/19-mcp-authorization-server/lib.sh"
trap cleanup19 EXIT

N=20
oauth_env
"$SALSA_DEV_BIN" seed --state-dir "$STATE" --targets 5000 --roles 50 --people 500 \
  --usable alice@example.test=3000 >"$W/seed.json" 2>"$W/seed.err" ||
  fail "salsa-dev seed failed: $(tail -c 600 "$W/seed.err")"
jq -e '.usable["alice@example.test"].targets == 3000' "$W/seed.json" >/dev/null ||
  fail "the seed didn't give alice 3,000 targets: $(head -c 600 "$W/seed.json")"
tcli grant-carol user grant carol@example.test admin
want_rc grant-carol 0
cookie_of alice@example.test
ALICE=$COOKIE
cookie_of carol@example.test
CAROL=$COOKIE

# NAME COOKIE PATH CHECK: PATH asked once and checked by the jq filter CHECK, then N + 1 times on
# one connection, each one's time in ms (the first, the connection's, not counted) in $W/NAME.ms.
timed() {
  local name=$1 cookie=$2 path=$3 check=$4 urls=() i
  curl -sS --cacert "$CA" -H "Cookie: __Host-salsa_session=$cookie" -H 'Sec-Fetch-Site: same-origin' \
    -o "$W/$name.json" -w '%{http_code}' "$PUBLIC$path" >"$W/$name.status" || fail "curl $path failed"
  [[ $(cat "$W/$name.status") == 200 ]] || fail "$path answered $(cat "$W/$name.status"): $(head -c 400 "$W/$name.json")"
  jq -e "$check" "$W/$name.json" >/dev/null || fail "$path: $check: $(head -c 600 "$W/$name.json")"
  for ((i = 0; i <= N; i++)); do urls+=(-o /dev/null "$PUBLIC$path"); done
  curl -sS --cacert "$CA" -H "Cookie: __Host-salsa_session=$cookie" -H 'Sec-Fetch-Site: same-origin' \
    -w '%{http_code} %{time_total}\n' "${urls[@]}" >"$W/$name.times" || fail "curl $path x$N failed"
  awk '$1 != 200 { exit 1 }' "$W/$name.times" || fail "$path: not every answer was 200: $(sort <"$W/$name.times" | uniq -c | head)"
  tail -n +2 "$W/$name.times" | awk '{ printf "%.3f\n", $2 * 1000 }' | sort -n >"$W/$name.ms"
}

timed targets "$ALICE" '/api/v1/targets?limit=50' \
  '(.items | length) == 50 and .next_cursor != null and any(.items[]; .name == "zz-0020")'
timed targets_q "$ALICE" '/api/v1/targets?limit=50&q=zz-4999' \
  '[.items[].name] == ["zz-4999"] and .next_cursor == null'
timed targets_kind "$ALICE" '/api/v1/targets?limit=50&kind=rdp' \
  '(.items | length) == 50 and all(.items[]; .kind == "rdp")'
timed admin "$CAROL" '/api/v1/admin/targets?limit=50' \
  '(.items | length) == 50 and .next_cursor != null'
timed admin_q "$CAROL" '/api/v1/admin/targets?limit=50&q=zz-4999' \
  '[.items[].settings.name] == ["zz-4999"]'
timed admin_kind "$CAROL" '/api/v1/admin/targets?limit=50&kind=rdp' \
  '(.items | length) == 50 and all(.items[]; .settings.kind == "rdp")'

for name in targets targets_q targets_kind admin admin_q admin_kind; do
  jq -s --arg n "$name" '{($n): {samples: length, p50: .[(length * 0.5 | floor)], max: .[-1]}}' "$W/$name.ms"
done | jq -s 'add'

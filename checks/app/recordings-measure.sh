#!/usr/bin/env bash
# The recordings' index: the first page of the recordings' list on an instance of 50,000 recordings.
# Login mode with the test IdP (gate 19's set-up), then `salsa-dev seed --recordings` into the
# running server's state directory: 50,000 terminal recordings of 5,000 targets by 500 people, each
# a small file in its spool and a row in the recordings' index, and carol an admin, who reads every
# one. Besides them, 300,000 recordings by agent runs, each a run of its own acting for one of the
# people, of the same targets, a minute apart up to now (`--run-recordings`: rows alone, on a node
# no one reaches), so that the search's names would grow with the runs if it kept them. GET
# /api/v1/recordings with no filter, with `q` (a rare target; a person, by the email the list names
# them by) and with `target`, each asked 20 times on one connection after a first that isn't
# counted: the answers checked once, and each one's median and slowest time printed as one JSON
# object.
set -euo pipefail
source "$REPO_ROOT/checks/19-mcp-authorization-server/lib.sh"
trap cleanup19 EXIT

N=20
oauth_env
"$SALSA_DEV_BIN" seed --state-dir "$STATE" --targets 5000 --roles 50 --people 500 --recordings 50000 \
  --run-recordings 300000 >"$W/seed.json" 2>"$W/seed.err" ||
  fail "salsa-dev seed failed: $(tail -c 600 "$W/seed.err")"
jq -e '.recordings == 50000 and .run_recordings == 300000' "$W/seed.json" >/dev/null ||
  fail "the seed didn't index 50,000 recordings and 300,000 by runs: $(head -c 600 "$W/seed.json")"
tcli grant-carol user grant carol@example.test admin
want_rc grant-carol 0
cookie_of carol@example.test
CAROL=$COOKIE

# NAME PATH CHECK: PATH asked once and checked by the jq filter CHECK, then N + 1 times on one
# connection, each one's time in ms (the first, the connection's, not counted) in $W/NAME.ms.
timed() {
  local name=$1 path=$2 check=$3 urls=() i
  curl -sS --cacert "$CA" -H "Cookie: __Host-salsa_session=$CAROL" -H 'Sec-Fetch-Site: same-origin' \
    -o "$W/$name.json" -w '%{http_code}' "$PUBLIC$path" >"$W/$name.status" || fail "curl $path failed"
  [[ $(cat "$W/$name.status") == 200 ]] || fail "$path answered $(cat "$W/$name.status"): $(head -c 400 "$W/$name.json")"
  jq -e "$check" "$W/$name.json" >/dev/null || fail "$path: $check: $(head -c 600 "$W/$name.json")"
  for ((i = 0; i <= N; i++)); do urls+=(-o /dev/null "$PUBLIC$path"); done
  curl -sS --cacert "$CA" -H "Cookie: __Host-salsa_session=$CAROL" -H 'Sec-Fetch-Site: same-origin' \
    -w '%{http_code} %{time_total}\n' "${urls[@]}" >"$W/$name.times" || fail "curl $path x$N failed"
  awk '$1 != 200 { exit 1 }' "$W/$name.times" || fail "$path: not every answer was 200: $(sort <"$W/$name.times" | uniq -c | head)"
  tail -n +2 "$W/$name.times" | awk '{ printf "%.3f\n", $2 * 1000 }' | sort -n >"$W/$name.ms"
}

# The newest is the seed's last: s-5eed and 49,999 in 20 hex digits (the runs' newest is 30 s older).
timed page '/api/v1/recordings?limit=50' \
  '(.items | length) == 50 and .next_cursor != null and .items[0].id == "s-5eed0000000000000000c34f"
   and .items[0].state == "complete"'
# A target's 10 by people and 60 by runs.
timed q '/api/v1/recordings?limit=100&q=zz-4999' \
  '(.items | length) == 70 and all(.items[]; .target == "zz-4999") and .next_cursor == null
   and ([.items[] | select(.principal | startswith("ru-"))] | length) == 60'
# A person's 100 and their runs' 600, by either name.
timed who '/api/v1/recordings?limit=50&q=PERSON-0042%40seed' \
  '(.items | length) == 50 and .next_cursor != null
   and all(.items[]; .who == "person-0042@seed.test" or .who == "Agent run for person-0042@seed.test")
   and any(.items[]; .who == "Agent run for person-0042@seed.test")'
timed target '/api/v1/recordings?limit=50&target=zz-0042' \
  '(.items | length) == 50 and all(.items[]; .target == "zz-0042")'

for name in page q who target; do
  jq -s --arg n "$name" '{($n): {samples: length, p50: .[(length * 0.5 | floor)], max: .[-1]}}' "$W/$name.ms"
done | jq -s 'add'

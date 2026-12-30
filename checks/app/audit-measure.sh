#!/usr/bin/env bash
# The audit log's first page with each filter, on a log of two million entries, and a store from
# before the log's keys brought up to them. `salsa-dev seed --audit 2000000` makes the log in a new
# state directory (every other entry a session.opened, ten by one actor, a second apart up to now),
# then login mode with the test IdP (gate 19's set-up) serves it. GET /api/v1/audit (carol, an
# admin), its first page (50) with a subject, the actor of ten, the action of a million, the family
# `session`, a `since`, an `until`, and the actor with the action: each asked 20 times on one
# connection after a first that isn't counted, the answers checked once. Then a restart, timed; the
# store lowered to the version before the keys (their table gone), as an older build left it; a
# start on it, timed, less the backup of the store it keeps first, which is timed by itself; the time
# until the log is ready for its filters, which the server logs; `salsa audit verify` and the last
# entry's hash, the same before and after; and the actor with the action
# once more. Prints each time as one JSON object.
set -euo pipefail
source "$REPO_ROOT/checks/19-mcp-authorization-server/lib.sh"
trap cleanup19 EXIT

N=20 ENTRIES=${AUDIT_ENTRIES:-2000000}
seed_start=$(mono_ms)
"$SALSA_DEV_BIN" seed --state-dir "$STATE" --targets 0 --roles 1 --people 0 --real 0 \
  --audit "$ENTRIES" >"$W/seed.json" 2>"$W/seed.err" ||
  fail "salsa-dev seed failed: $(tail -c 600 "$W/seed.err")"
seed_ms=$(mono_since "$seed_start")
jq -e --argjson n "$ENTRIES" '.audit.entries == $n and .audit.few_entries == 10' "$W/seed.json" >/dev/null ||
  fail "the seed didn't append $ENTRIES entries: $(head -c 600 "$W/seed.json")"
FEW=$(jq -r .audit.few "$W/seed.json")
SUBJECT=$(jq -r .audit.subject "$W/seed.json")
FIRST=$(jq -r .audit.first_at "$W/seed.json")
LAST=$(jq -r .audit.last_at "$W/seed.json")
# The middle of the seeded entries' time: since it, half of them; before it, the other half.
MIDDLE=$(date -u -d "@$((($(date -u -d "$FIRST" +%s) + $(date -u -d "$LAST" +%s)) / 2))" +%Y-%m-%dT%H:%M:%SZ)
oauth_env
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

A=/api/v1/audit
timed subject "$A?subject=$SUBJECT" \
  "(.items | length) == 2 and all(.items[]; .subject == \"$SUBJECT\")"
timed actor "$A?actor=$FEW" \
  "(.items | length) == 10 and .next_cursor == null and all(.items[]; .actor == \"$FEW\")"
timed action "$A?action=session.opened" \
  '(.items | length) == 50 and .next_cursor != null and all(.items[]; .action == "session.opened")'
timed family "$A?action=session" \
  '(.items | length) == 50 and .next_cursor != null and all(.items[]; .action | startswith("session."))'
timed since "$A?since=$MIDDLE" \
  "(.items | length) == 50 and .next_cursor != null and all(.items[]; .at >= \"$MIDDLE\")"
timed until "$A?until=$MIDDLE" \
  "(.items | length) == 50 and .next_cursor != null and all(.items[]; .at < \"$MIDDLE\")"
timed actor_action "$A?actor=$FEW&action=session.opened" \
  "(.items | length) == 10 and all(.items[]; .actor == \"$FEW\" and .action == \"session.opened\")"

# The newest entry's seq and hash, read from the file.
last_entry() {
  python3 -I - "$STATE/salsa.db" <<'PY'
import sqlite3, sys
c = sqlite3.connect(f"file:{sys.argv[1]}?mode=ro", uri=True)
print("%d %s" % c.execute("SELECT seq, hex(hash) FROM audit ORDER BY seq DESC LIMIT 1").fetchone())
PY
}
# NAME: `salsa audit verify` passes, through the last entry: that entry's seq and hash in $W/NAME.
verified() {
  "$SALSA_BIN" audit verify --state-dir "$STATE" --json >"$W/$1.verify" 2>&1 ||
    fail "salsa audit verify ($1) failed: $(head -c 600 "$W/$1.verify")"
  last_entry >"$W/$1.last"
  jq -e --argjson seq "$(cut -d' ' -f1 "$W/$1.last")" '.ok and .last_seq == $seq' "$W/$1.verify" >/dev/null ||
    fail "salsa audit verify ($1): $(cat "$W/$1.verify") against $(cat "$W/$1.last")"
}

# A start of the server on the log, its keys ready: the usual.
start=$(mono_ms)
oauth_restart
usual_start_ms=$(mono_since "$start")
# The store as an older build left it: no keys, the version before them.
salsa_stop || fail "salsa serve didn't stop cleanly"
verified before
before=$(python3 -I "$REPO_ROOT/tools/checks/schema_version.py" --of audit_keys)
python3 -I - "$STATE/salsa.db" "$((before - 1))" <<'PY'
import sqlite3, sys
c = sqlite3.connect(sys.argv[1])
c.execute("DROP TABLE audit_keys")
c.execute("PRAGMA user_version = %d" % int(sys.argv[2]))
c.commit()
PY
# The 10 s that _await_startup gives a start begin once the backup is kept: a slow disk's time for it
# isn't a start that hangs. The backup itself has 5 min, so that one that never ends is told.
eval "$(declare -f _await_startup | sed '1s/_await_startup/_await_the_rest/')"
_await_startup() {
  local end=$(($(mono_ms) + 300000))
  until grep -q 'the store moves from schema version' "$SALSA_STATE/stderr" || ! alive "$SALSA_PID"; do
    (($(mono_ms) < end)) || fail "keeping the backup didn't end in 5 min: $(tail -c 600 "$SALSA_STATE/stderr")"
    sleep 0.01
  done
  _await_the_rest "$@"
}
start=$(mono_ms)
login_start "$W/salsa.toml"
upgrade_whole_ms=$(mono_since "$start")
# The backup of the store that such a start keeps first, by the server's own time of it, is taken off
# the start and given as a figure of its own (.upgrade.copy_ms): the limit is on the rest. This store
# does move, so a start that doesn't say so, once, fails.
copy_ms=$(sed -n 's/^.* the store moves from schema version .*; keeping it took \([0-9]*\) ms$/\1/p' "$STATE/stderr")
[[ $copy_ms =~ ^[0-9]+$ ]] || fail "the start doesn't say, once, how long keeping the backup took: $(tail -c 600 "$STATE/stderr")"
((copy_ms <= upgrade_whole_ms)) || fail "the backup took $copy_ms ms of a start of $upgrade_whole_ms ms"
upgrade_start_ms=$((upgrade_whole_ms - copy_ms))
# The keys filled in the background: the server says how long it took.
deadline=$(($(mono_ms) + 600000))
until grep -q 'the audit log is ready for its filters' "$STATE/stderr"; do
  (($(mono_ms) < deadline)) || fail "the audit log wasn't ready for its filters in 10 min: $(tail -c 600 "$STATE/stderr")"
  sleep 0.5
done
fill_ms=$(grep 'the audit log is ready for its filters' "$STATE/stderr" | grep -o 'ms=[0-9]*' | head -n 1 | cut -d= -f2)
[[ -n $fill_ms ]] || fail "the server's line says no ms: $(grep 'ready for its filters' "$STATE/stderr")"
verified after
cmp -s "$W/before.last" "$W/after.last" ||
  fail "the last entry changed in the upgrade: $(cat "$W/before.last") then $(cat "$W/after.last")"
timed upgraded "$A?actor=$FEW&action=session.opened" \
  "(.items | length) == 10 and all(.items[]; .actor == \"$FEW\" and .action == \"session.opened\")"

for name in subject actor action family since until actor_action upgraded; do
  jq -s --arg n "$name" '{($n): {samples: length, p50: .[(length * 0.5 | floor)], max: .[-1]}}' "$W/$name.ms"
done | jq -s --argjson seed "$seed_ms" --argjson n "$ENTRIES" --argjson usual "$usual_start_ms" \
  --argjson start "$upgrade_start_ms" --argjson copy "$copy_ms" --argjson whole "$upgrade_whole_ms" --argjson fill "$fill_ms" \
  'add + {seed: {entries: $n, ms: $seed}, upgrade: {usual_start_ms: $usual, start_ms: $start, copy_ms: $copy, whole_ms: $whole, fill_ms: $fill}}'

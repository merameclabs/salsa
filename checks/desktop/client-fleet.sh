#!/usr/bin/env bash
# Enrolment keys at the scale of a floor, black-box: with one key, 200 computers enrol into floor-3,
# each through the build's `salsa-client enrol URL --key KEY` (the same command, `--name pc-N`
# standing for each computer's host name), 8 at a time, then link with `salsa-client run`. Each is
# the target pc-N with its shell pc-N-shell in floor-3, all 200 clients connected (the admin API's
# page of floor-3, read in pages); a person's terminal and desktop open on one of them, picked at
# random. Then a 201st is refused at the key's cap (13).
set -euo pipefail
source "$REPO_ROOT/checks/24-vnc-desktop/lib.sh"
CLIENT_BIN=${SALSA_CLIENT_BIN:-$REPO_ROOT/target/release/salsa-client}
N=${FLEET_CLIENTS:-200}
PIDS=()
cleanup_fleet() {
  local p
  for p in "${PIDS[@]}"; do kill -TERM "$p" 2>/dev/null || true; done
  cleanup24
}
trap cleanup_fleet EXIT
[[ -x $CLIENT_BIN ]] || fail "$CLIENT_BIN is missing (the build.release check builds it)"

sshd_start
salsa_start
pin=$(grep -o 'self-signed certificate sha256=[0-9a-f]*' "$SALSA_STATE/stderr" | head -n 1 | sed 's/.*=//')
[[ ${#pin} == 64 ]] || fail "no certificate pin in the server's log"
admin() { curl -sfk -H 'Sec-Fetch-Site: same-origin' -H "Origin: $SALSA_URL" "$SALSA_URL/api/v1/admin/$1"; }
"$SALSA_BIN" target key add floor-3 --offers both --shell-user "$SSHD_USER" --cap "$N" \
  --per-minute 10000 --state-dir "$SALSA_STATE" >"$W/key.txt"
KEY=$(head -n 1 "$W/key.txt")
mkdir -p "$W/c" "$W/p"

# Enrol: the same command on every computer, but for its name (as its host name would differ).
export CLIENT_BIN SALSA_URL KEY pin SSHD_PORT SSHD_HOSTKEY W
enrol_one() {
  "$CLIENT_BIN" enrol "$SALSA_URL" --key "$KEY" --pin "$pin" --name "PC-$1.corp.example" \
    --vnc test-pattern --ssh "127.0.0.1:$SSHD_PORT" --host-key "$SSHD_HOSTKEY" \
    --principals "$W/p/$1" --config "$W/c/$1.json" --no-run >"$W/c/$1.out" 2>"$W/c/$1.err" </dev/null ||
    echo "$1 $?" >>"$W/failed"
}
export -f enrol_one
seq 0 $((N - 1)) | xargs -P 8 -I{} bash -c 'enrol_one {}'
[[ ! -s $W/failed ]] || fail "enrolments failed: $(head -n 5 "$W/failed"): $(cat "$W/c/$(head -n 1 "$W/failed" | cut -d' ' -f1).err")"
for ((i = 0; i < N; i++)); do
  grep -q "as the target pc-$i " "$W/c/$i.out" || fail "computer $i: $(cat "$W/c/$i.out")"
done
# The sshd's principals: each computer wrote its own file, as each has its own sshd.
cat "$W"/p/* >>"$SSHD_PRINCIPALS"
[[ $(grep -c -- '-shell/' "$SSHD_PRINCIPALS") -ge $N ]] || fail "principals: $(wc -l <"$SSHD_PRINCIPALS")"

# Link: each computer's client runs.
for ((i = 0; i < N; i++)); do
  "$CLIENT_BIN" run --config "$W/c/$i.json" >"$W/c/$i.run" 2>&1 </dev/null &
  PIDS+=("$!")
done
# The admin API's floor-3, read a page at a time: every computer and its shell, every client
# connected.
floor() {
  local cursor="" page
  : >"$W/floor.jsonl"
  while :; do
    page=$(admin "targets?group=floor-3&limit=200${cursor:+&cursor=$cursor}") || return 1
    jq -c '.items[] | {name: .settings.name, group, connected: .client.connected}' <<<"$page" >>"$W/floor.jsonl"
    cursor=$(jq -r '.next_cursor // empty' <<<"$page")
    [[ -n $cursor ]] || break
  done
}
all_connected() {
  floor || return 1
  [[ $(jq -s '[.[] | select(.connected == true and .group == "floor-3")] | length' "$W/floor.jsonl") == "$N" ]]
}
wait_for 60 all_connected ||
  fail "of $N clients, connected: $(jq -s '[.[] | select(.connected == true)] | length' "$W/floor.jsonl")"
[[ $(jq -s "[.[] | select(.name | test(\"^pc-[0-9]+-shell$\"))] | length" "$W/floor.jsonl") == "$N" ]] ||
  fail "floor-3's shells: $(jq -s length "$W/floor.jsonl") targets"

# One of them, at random: its terminal and its desktop.
pick=$((RANDOM % N))
"$DEV" probe term --url "$SALSA_SWP" --insecure --target "pc-$pick-shell" --cmd 'printf "X-%s\n" DONE' \
  --dump-diffs "$W/term.diffs" >"$W/term.out" 2>"$W/term.err" </dev/null ||
  fail "the terminal on pc-$pick-shell failed: $(tail -c 600 "$W/term.err")"
grep -q 'X-DONE' "$W/term.diffs" || fail "the terminal on pc-$pick-shell showed: $(tail -c 300 "$W/term.diffs")"
desktop D "pc-$pick" --hold-ms 100
((RC == 0)) && jq -e '.error == null and .frames >= 1' "$W/D.json" >/dev/null ||
  fail "the desktop on pc-$pick ($RC): $(tail -c 300 "$W/D.err")"

# The key's cap holds.
RC=0
"$CLIENT_BIN" enrol "$SALSA_URL" --key "$KEY" --pin "$pin" --name pc-extra --vnc test-pattern \
  --ssh "127.0.0.1:$SSHD_PORT" --host-key "$SSHD_HOSTKEY" --config "$W/extra.json" --no-run \
  >"$W/extra.out" 2>"$W/extra.err" </dev/null || RC=$?
((RC == 13)) || fail "the $((N + 1))th computer ($RC): $(cat "$W/extra.err")"
echo "ok: $N computers enrolled with one key into floor-3, each linked, pc-$pick opened"

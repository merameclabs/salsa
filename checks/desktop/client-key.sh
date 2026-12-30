#!/usr/bin/env bash
# Enrolment keys, black-box: one key, the same command on each computer, the build's `salsa-client`
# and `salsa target key`.
# - `salsa target key add floor-3 --offers both --shell-user USER` prints the key and the command.
# - A computer enrols with it (`--vnc test-pattern`, the test sshd as `--ssh`, its host key pin,
#   `--principals` the test sshd's file): it is the target named from its name, its shell
#   NAME-shell, both in floor-3, its client connected (the admin API); a person's terminal reaches
#   the sshd through it and its desktop opens.
# - Two computers of one name (`--name`, as `PC-B.corp`) get pc-b and pc-b-2; `pc_b` is refused on
#   the computer, exit 15, with nothing sent. The same command run again on a computer enrolled
#   sends nothing and keeps its target (exit 0, no pc-b-3).
# - `--ssh off` with a key that offers both enrols the computer's desktop alone; a key that offers
#   only the shell refuses it (16).
# - Refusals, each its own exit code and message: no such key 10, a revoked key 11, an ended key
#   12, a key at its cap 13, its rate (with --wait 0) 14, a host key that can't be read 16.
#   A key that offers the desktop alone saves no sshd, given one: the client offers what it does.
#   Revoking the key cuts off nothing it enrolled: the computer's desktop still opens.
# - A key with --admit: the computer waits (salsa target waiting), its desktop opens for nobody
#   (target_unreachable, its message `waiting`, SWP §7a), admitted it opens; another refused is gone, and its client exits 3.
# - The audit log has each enrolment with its key.
set -euo pipefail
source "$REPO_ROOT/checks/24-vnc-desktop/lib.sh"
CLIENT_BIN=${SALSA_CLIENT_BIN:-$REPO_ROOT/target/release/salsa-client}
CLIENTS=()
cleanup_keys() {
  local p
  for p in "${CLIENTS[@]}"; do kill -TERM "$p" 2>/dev/null || true; done
  cleanup24
}
trap cleanup_keys EXIT
[[ -x $CLIENT_BIN ]] || fail "$CLIENT_BIN is missing (the build.release check builds it)"

sshd_start
salsa_start
pin=$(grep -o 'self-signed certificate sha256=[0-9a-f]*' "$SALSA_STATE/stderr" | head -n 1 | sed 's/.*=//')
[[ ${#pin} == 64 ]] || fail "no certificate pin in the server's log"
salsa() { "$SALSA_BIN" target "$@" --state-dir "$SALSA_STATE"; }
admin() { curl -sfk -H 'Sec-Fetch-Site: same-origin' -H "Origin: $SALSA_URL" "$SALSA_URL/api/v1/admin/$1"; }
# enrol NAME KEY [ARGS...]: one computer named NAME, --no-run unless ARGS run it; sets RC.
enrol() {
  local name=$1 key=$2
  shift 2
  RC=0
  "$CLIENT_BIN" enrol "$SALSA_URL" --key "$key" --pin "$pin" --name "$name" --vnc test-pattern \
    --ssh off --config "$W/$name.json" --no-run "$@" >"$W/$name.out" 2>"$W/$name.err" </dev/null || RC=$?
}
key_of() { head -n 1 "$W/$1.key"; }
id_of() { grep -o 'The key ek-[0-9a-f]*' "$W/$1.key" | sed 's/The key //'; }

# The key, and its command.
salsa key add floor-3 --offers both --shell-user "$SSHD_USER" --cap 4 >"$W/k1.key"
grep -q '^sek_' "$W/k1.key" && grep -qxF "  ./salsa-client enrol $SALSA_URL --key $(key_of k1) --pin $pin" "$W/k1.key" ||
  fail "salsa target key add printed: $(cat "$W/k1.key")"
K1=$(key_of k1)

# A computer with its desktop and its shell, from one enrolment.
"$CLIENT_BIN" enrol "$SALSA_URL" --key "$K1" --pin "$pin" --name PC-A.corp.example --vnc test-pattern \
  --ssh "127.0.0.1:$SSHD_PORT" --host-key "$SSHD_HOSTKEY" --principals "$SSHD_PRINCIPALS" \
  --config "$W/a.json" >"$W/a.out" 2>"$W/a.err" </dev/null &
CLIENTS+=("$!")
A=$!
connected() { grep -q 'connected to' "$W/a.out"; }
wait_for 15 connected || fail "the client didn't connect: $(cat "$W/a.out" "$W/a.err" | tail -c 600)"
grep -q 'enrolled PC-A.corp.example as the target pc-a ' "$W/a.out" &&
  grep -q "added pc-a-shell/$SSHD_USER in $SSHD_PRINCIPALS" "$W/a.out" ||
  fail "the client said: $(cat "$W/a.out")"
grep -qxF "pc-a-shell/$SSHD_USER" "$SSHD_PRINCIPALS" || fail "no principal for pc-a-shell"
in_floor() { admin "targets/$1" | jq -e --arg g floor-3 '.group == $g' >/dev/null; }
in_floor pc-a && in_floor pc-a-shell || fail "pc-a: $(admin targets/pc-a | jq -c '{group, client}')"
client_connected() { admin targets/pc-a | jq -e '.client.connected == true and .client.hostname == "PC-A.corp.example"' >/dev/null; }
wait_for 10 client_connected || fail "pc-a's client: $(admin targets/pc-a | jq -c .client)"
"$DEV" probe term --url "$SALSA_SWP" --insecure --target pc-a-shell --cmd 'printf "X-%s\n" DONE' \
  --dump-diffs "$W/term.diffs" >"$W/term.out" 2>"$W/term.err" </dev/null ||
  fail "the terminal on pc-a-shell failed: $(tail -c 600 "$W/term.err")"
grep -q 'X-DONE' "$W/term.diffs" || fail "the terminal on pc-a-shell showed: $(tail -c 300 "$W/term.diffs")"
desktop D1 pc-a --hold-ms 100
((RC == 0)) && jq -e '.error == null and .frames >= 1' "$W/D1.json" >/dev/null ||
  fail "the desktop on pc-a ($RC): $(tail -c 300 "$W/D1.err") $(head -c 300 "$W/D1.json")"

# Two computers of one name; one whose name can't be a target's, refused before it is sent.
salsa key add floor-3 --cap 2 >"$W/k2.key"
K2=$(key_of k2)
enrol PC-B.corp "$K2"
((RC == 0)) && grep -q 'as the target pc-b ' "$W/PC-B.corp.out" || fail "PC-B ($RC): $(cat "$W/PC-B.corp.out" "$W/PC-B.corp.err")"
# The second PC-B is another computer, with an enrolment file of its own.
mv "$W/PC-B.corp.out" "$W/b1.out"
mv "$W/PC-B.corp.json" "$W/b1.json"
enrol PC-B.corp "$K2"
((RC == 0)) && grep -q 'as the target pc-b-2 ' "$W/PC-B.corp.out" || fail "the second PC-B ($RC): $(cat "$W/PC-B.corp.out" "$W/PC-B.corp.err")"
# The same command run again on that computer sends nothing (the key, at its cap, would refuse
# it 13) and keeps the target it is: no pc-b-3.
enrol PC-B.corp "$K2"
((RC == 0)) && grep -q 'enrolled already, as the target pc-b-2 ' "$W/PC-B.corp.out" &&
  ! admin targets/pc-b-3 >/dev/null || fail "PC-B enrolled again ($RC): $(cat "$W/PC-B.corp.out" "$W/PC-B.corp.err")"
enrol pc_b "$K2"
((RC == 15)) && grep -q "can't name a target in Salsa" "$W/pc_b.err" || fail "pc_b ($RC): $(cat "$W/pc_b.err")"
# At its cap: 13.
enrol pc-c "$K2"
((RC == 13)) && grep -q 'as many computers as it may (its cap, 2)' "$W/pc-c.err" || fail "a full key ($RC): $(cat "$W/pc-c.err")"
# No such key: 10.
enrol pc-c sek_nothing
((RC == 10)) && grep -q "isn't valid" "$W/pc-c.err" || fail "no such key ($RC): $(cat "$W/pc-c.err")"
# A host key that can't be read, for a key that offers the shell: 16, before anything is sent.
enrol pc-c "$K1" --ssh 127.0.0.1:22 --host-key "$W/none.pub"
((RC == 16)) && grep -q -- '--host-key' "$W/pc-c.err" || fail "no host key ($RC): $(cat "$W/pc-c.err")"
# --ssh off (a computer with no sshd) with a key that offers both: its desktop alone, in floor-3.
enrol pc-h "$K1"
((RC == 0)) && grep -q 'as the target pc-h ' "$W/pc-h.out" && ! grep -q 'its shell is' "$W/pc-h.out" &&
  in_floor pc-h && ! admin targets/pc-h-shell >/dev/null ||
  fail "pc-h with --ssh off ($RC): $(cat "$W/pc-h.out" "$W/pc-h.err")"
# A key that offers only the shell refuses it: 16, saying why.
salsa key add floor-3 --offers shell --shell-user "$SSHD_USER" >"$W/k6.key"
enrol pc-i "$(key_of k6)"
((RC == 16)) && grep -q 'offers only this computer.s shell' "$W/pc-i.err" || fail "a shell key with --ssh off ($RC): $(cat "$W/pc-i.err")"
# Its rate: 14, at once with --wait 0.
salsa key add floor-3 --per-minute 1 >"$W/k3.key"
# Its computer offers only what the key does: a desktop key's client, given an sshd, saves none.
enrol pc-d "$(key_of k3)" --ssh "127.0.0.1:$SSHD_PORT" --host-key "$SSHD_HOSTKEY"
((RC == 0)) && jq -e '.ssh == "off"' "$W/pc-d.json" >/dev/null || fail "pc-d ($RC): $(cat "$W/pc-d.err") $(jq -c "del(.token)" "$W/pc-d.json")"
enrol pc-e "$(key_of k3)" --wait 0
((RC == 14)) && grep -q 'this minute' "$W/pc-e.err" || fail "the key's rate ($RC): $(cat "$W/pc-e.err")"
# An ended key: 12.
salsa key add floor-3 --expires 1s >"$W/k4.key"
ended() { salsa key list --json | jq -e --arg id "$(id_of k4)" '.keys[] | select(.id == $id) | .live == false' >/dev/null; }
wait_for 5 ended || fail "the key didn't end: $(salsa key list --json)"
enrol pc-f "$(key_of k4)"
((RC == 12)) && grep -q 'has ended' "$W/pc-f.err" || fail "an ended key ($RC): $(cat "$W/pc-f.err")"
# Revoked: 11; what it enrolled stays.
salsa key revoke "$(id_of k1)" >/dev/null
enrol pc-g "$K1" --ssh off
((RC == 11)) && grep -q 'was revoked' "$W/pc-g.err" || fail "a revoked key ($RC): $(cat "$W/pc-g.err")"
alive "$A" || fail "pc-a's client stopped when its key was revoked: $(tail -c 300 "$W/a.err")"
desktop D2 pc-a --hold-ms 100
((RC == 0)) || fail "pc-a's desktop after its key was revoked ($RC): $(tail -c 300 "$W/D2.err")"
salsa key list >"$W/keys.txt"
grep -Eq "^$(id_of k1)  floor-3  both  2/4 enrolled  revoked " "$W/keys.txt" || fail "salsa target key list: $(cat "$W/keys.txt")"

# Admission: waits, opens for nobody; admitted, opens; refused, gone, and its client stops.
[[ $(salsa waiting) == 'no computer waits for an admin' ]] || fail "salsa target waiting, none waiting: $(salsa waiting)"
salsa key add floor-3 --admit >"$W/k5.key"
for name in pc-w pc-x; do
  "$CLIENT_BIN" enrol "$SALSA_URL" --key "$(key_of k5)" --pin "$pin" --name "$name" --vnc test-pattern \
    --ssh off --config "$W/$name.json" >"$W/$name.out" 2>"$W/$name.err" </dev/null &
  CLIENTS+=("$!")
done
X=$!
both() { grep -q 'connected to' "$W/pc-w.out" && grep -q 'connected to' "$W/pc-x.out"; }
wait_for 15 both || fail "the waiting clients didn't connect: $(tail -c 300 "$W/pc-w.err" "$W/pc-x.err")"
grep -q 'waits for an admin' "$W/pc-w.out" || fail "pc-w said: $(cat "$W/pc-w.out")"
salsa waiting --json | jq -e '[.waiting[].name] == ["pc-w", "pc-x"]' >/dev/null || fail "waiting: $(salsa waiting --json)"
desktop D3 pc-w --hold-ms 100
# The person is told why (SWP §7a's `waiting`), not a dial's causes.
((RC != 0)) && jq -e '.error == "target_unreachable" and .error_message == "waiting"' "$W/D3.json" >/dev/null &&
  grep -q 'pc-w waits for an admin to admit it' "$SALSA_STATE/stderr" ||
  fail "pc-w opened while it waits ($RC): $(head -c 300 "$W/D3.json")"
salsa admit pc-w >/dev/null
in_floor pc-w || fail "pc-w admitted: $(admin targets/pc-w | jq -c .group)"
desktop D4 pc-w --hold-ms 100
((RC == 0)) || fail "pc-w admitted didn't open ($RC): $(tail -c 300 "$W/D4.err")"
salsa refuse pc-x >/dev/null
gone() { ! alive "$X"; }
wait_for 10 gone || fail "pc-x's client didn't stop when refused"
RC=0
wait "$X" || RC=$?
((RC == 3)) || fail "pc-x's client exited $RC, not 3: $(tail -c 300 "$W/pc-x.err")"
admin targets/pc-x >/dev/null && fail "pc-x is still a target"

# The audit log: each enrolment with its key.
"$SALSA_BIN" audit list --limit 0 --json --state-dir "$SALSA_STATE" >"$W/audit.json"
jq -e --arg k "$(id_of k1)" '[.entries[] | select(.action == "client.enrolled" and .subject == "pc-a"
  and .detail.key == $k and .detail.shell == "pc-a-shell")] | length == 1' "$W/audit.json" >/dev/null ||
  fail "the audit log's enrolments: $(jq -c '[.entries[] | select(.action | startswith("client"))]' "$W/audit.json" | tail -c 600)"
jq -e '[.entries[] | .action] | (index("client_key.made") != null and index("client_key.revoked") != null
  and index("client.admitted") != null and index("client.refused") != null)' "$W/audit.json" >/dev/null ||
  fail "the audit log's keys and admissions: $(jq -c '[.entries[].action]' "$W/audit.json" | tail -c 600)"
echo "ok: one key enrolled pc-a with its shell, told two PC-Bs apart, refused each way, admitted and refused"

#!/usr/bin/env bash
# The Salsa client updates itself from its server, black-box: three computers enrolled with a key,
# each running its own copy of an older build (the build's salsa-client with bytes after its end,
# which change its SHA-256 and nothing it does).
# - Each client says its build as it links: `salsa target updates show --json` counts 3 on it.
# - Updates off (the default): a new build in [client] downloads is offered to none.
# - Unsigned, with updates on: the first computers offered it refuse it and say so, each stays on
#   its build, and the build is halted (`show` names it and the computer).
# - Signed by another instance's key (its .sig replaced): refused the same way, saying the
#   signature isn't the server's build key's.
# - A new build that can't link (a stand-in that exits at its start), signed: the computers it was
#   offered to try it, go back to their own build and link again within two minutes, the server
#   halts it, and the third computer is never offered it.
# - The real new build, signed (`salsa target updates sign`), updates on: every computer runs it
#   (its program's file is the new build, and its link says so), within two minutes; one with a
#   desktop session open fetches it, keeps the session to its end (no frame lost, no error), and
#   takes it after.
# - With fifty simulated computers beside them (`salsa-dev fleet --build`), all 53 are on the new
#   build within ten minutes of `set on`.
# - A share: at `set 10%` a newer build goes to five of the 53 and no more, and `set 20%` moves it
#   on to ten.
# - Off takes an offer back: a computer that fetched a build and waits for its desktop session to
#   end drops it when updates are turned off, and runs on as it is after the session; on again, it
#   takes it. The build is put in as the operator's guide says: signed where it was built, its
#   .sig copied in, then the build.
# - The audit log has the admin's choices and each halted build.
# - The builds that came with the salsa (`share/salsa-client` beside its `bin`, as the container
#   image and the quick start have them), with no [client] downloads: nobody signs them, and a
#   client on an older build takes the new one once updates are on, and not before. With a .sig
#   of the admin's own beside it that doesn't hold, the admin's stands: the build is refused.
set -euo pipefail
source "$REPO_ROOT/checks/24-vnc-desktop/lib.sh"
CLIENT_BIN=${SALSA_CLIENT_BIN:-$REPO_ROOT/target/release/salsa-client}
CLIENTS=()
cleanup_update() {
  local p
  for p in "${CLIENTS[@]}"; do kill -TERM "$p" 2>/dev/null || true; done
  cleanup24
}
trap cleanup_update EXIT
[[ -x $CLIENT_BIN ]] || fail "$CLIENT_BIN is missing (the build.release check builds it)"

arch=$(uname -m)
file=salsa-client-linux-$arch
mkdir -p "$W/downloads"
# build NAME MARK: the build's client with MARK after its end, at $W/NAME.
build() { cp "$CLIENT_BIN" "$W/$1" && printf '\n%s\n' "$2" >>"$W/$1" && chmod 0755 "$W/$1"; }
sha() { sha256sum "$1" | cut -d' ' -f1; }
build old salsa-client-update-check-old
build new salsa-client-update-check-new
build newer salsa-client-update-check-newer
OLD=$(sha "$W/old") NEW=$(sha "$W/new") NEWER=$(sha "$W/newer")
printf '[client]\ndownloads = "%s"\n' "$W/downloads" >"$W/salsa.toml"

salsa_start --config "$W/salsa.toml"
pin=$(grep -o 'self-signed certificate sha256=[0-9a-f]*' "$SALSA_STATE/stderr" | head -n 1 | sed 's/.*=//')
[[ ${#pin} == 64 ]] || fail "no certificate pin in the server's log"
updates() { "$SALSA_BIN" target updates "$@" --state-dir "$SALSA_STATE"; }
"$SALSA_BIN" target key add fleet --cap 60 --per-minute 600 --state-dir "$SALSA_STATE" >"$W/key"
KEY=$(head -n 1 "$W/key")

# Three computers, each with its own copy of the old build.
for c in c1 c2 c3; do
  mkdir -p "$W/$c"
  cp "$W/old" "$W/$c/salsa-client"
  "$W/$c/salsa-client" enrol "$SALSA_URL" --key "$KEY" --pin "$pin" --name "$c" --vnc test-pattern \
    --ssh off --config "$W/$c.json" >"$W/$c.out" 2>"$W/$c.err" </dev/null &
  CLIENTS+=("$!")
done
said() { cat "$W/$1.out" "$W/$1.err" | grep -c "$2" || true; } # NAME TEXT: how many lines say it
fleet_on() { # BUILD COUNT: COUNT computers' links said BUILD
  updates show --json | jq -e --arg b "$1" --argjson n "$2" '[.builds[] | select(.build == $b) | .count] | add == $n' >/dev/null
}
wait_for 20 fleet_on "$OLD" 3 || fail "the clients' builds: $(updates show --json) $(tail -c 300 "$W/c1.err")"
updates show | grep -qx "updates: off" || fail "updates aren't off by default: $(updates show)"

# Off: a build in downloads is offered to none.
cp "$W/new" "$W/downloads/$file"
sleep 12
for c in c1 c2 c3; do
  (($(said $c 'offers the build') == 0)) || fail "$c was offered a build with updates off: $(cat "$W/$c.out")"
done

# Unsigned, on: refused, the computers stay, the build halted.
updates set on >/dev/null
halted() { updates show --json | jq -e --arg b "$1" '.halted.build == $b' >/dev/null; }
wait_for 30 halted "$NEW" || fail "the unsigned build wasn't halted: $(updates show) $(cat "$W/c1.err" "$W/c2.err" "$W/c3.err" | tail -c 800)"
refusals=$(cat "$W"/c?.err | grep -c "refused the build $NEW .*isn't signed" || true)
((refusals >= 1)) || fail "no client said it refused the unsigned build: $(cat "$W"/c?.err | tail -c 800)"
for c in c1 c2 c3; do
  [[ $(sha "$W/$c/salsa-client") == "$OLD" ]] || fail "$c's program changed with an unsigned build"
done
wait_for 20 fleet_on "$OLD" 3 || fail "the clients didn't link again on their build: $(updates show --json)"

# Signed by another instance's key: refused, saying so.
"$SALSA_BIN" target updates sign "$W/downloads/$file" --state-dir "$SALSA_STATE" >"$W/sign.out"
grep -q "signed $file ($NEW)" "$W/sign.out" || fail "salsa target updates sign said: $(cat "$W/sign.out")"
mkdir -p "$W/other/keys"
python3 -I -c 'import base64, os; print(base64.urlsafe_b64encode(os.urandom(32)).decode().rstrip("="))' \
  >"$W/other/keys/instance.key"
chmod 0600 "$W/other/keys/instance.key"
mkdir -p "$W/elsewhere"
cp "$W/new" "$W/elsewhere/$file"
"$SALSA_BIN" target updates sign "$W/elsewhere/$file" --state-dir "$W/other" >/dev/null
cp "$W/elsewhere/$file.sig" "$W/downloads/$file.sig"
updates set on >/dev/null
# The halt is lifted, then the build halted again, by a refusal of its signature.
wait_for 30 halted "$NEW" || fail "the build signed elsewhere wasn't halted: $(updates show)"
wait_for 30 eval 'cat "$W"/c?.err | grep -q "refused the build $NEW .*isn.t the server.s build key.s"' ||
  fail "no client refused the build signed elsewhere: $(cat "$W"/c?.err | tail -c 800)"
for c in c1 c2 c3; do
  [[ $(sha "$W/$c/salsa-client") == "$OLD" ]] || fail "$c's program changed with a build signed elsewhere"
done

# A new build that can't link: a stand-in that exits at its start, signed.
rm -f "$W/downloads/$file.sig"
printf '#!/bin/sh\necho "the stand-in exits" >&2\nexit 1\n' >"$W/downloads/$file"
chmod 0755 "$W/downloads/$file"
BAD=$(sha "$W/downloads/$file")
"$SALSA_BIN" target updates sign "$W/downloads/$file" --state-dir "$SALSA_STATE" >/dev/null
updates set on >/dev/null
t0=$(mono_ms)
wait_for 60 halted "$BAD" || fail "the stand-in wasn't halted: $(updates show) $(cat "$W"/c?.err | tail -c 800)"
linked() { # NAME: its client's link is open
  curl -sfk -H 'Sec-Fetch-Site: same-origin' -H "Origin: $SALSA_URL" "$SALSA_URL/api/v1/admin/targets/$1" |
    jq -e '.client.connected == true' >/dev/null
}
all_linked() { linked c1 && linked c2 && linked c3; }
wait_for 120 all_linked || fail "the clients aren't linked again: $(cat "$W"/c?.err | tail -c 800)"
fleet_on "$OLD" 3 || fail "the clients aren't back on their build: $(updates show --json)"
(($(mono_since "$t0") <= 120000)) || fail "the clients took more than two minutes to come back"
tried=0
for c in c1 c2 c3; do
  [[ $(sha "$W/$c/salsa-client") == "$OLD" ]] || fail "$c's program is the stand-in"
  n=$(said $c "the build $BAD didn't take: it didn't link: it exited")
  tried=$((tried + (n > 0 ? 1 : 0)))
done
((tried >= 1 && tried <= 2)) || fail "$tried computers tried the stand-in (two at most, the rest never offered it)"
updates show | grep -q "^halted: $BAD (c[123] couldn't take it" || fail "show doesn't say the halted build: $(updates show)"

# Fifty simulated computers join the three, on the old build (`salsa-dev fleet --build`, which
# checks an offered build as the client does, and takes it).
"$DEV" fleet --url "$SALSA_URL" --key "$KEY" --clients 50 --prefix sim --build "$OLD" --every 2 \
  >"$W/fleet.jsonl" 2>"$W/fleet.err" </dev/null &
CLIENTS+=("$!")
wait_for 60 fleet_on "$OLD" 53 || fail "the fleet didn't link: $(updates show --json) $(tail -n 1 "$W/fleet.jsonl")"

# The real new build, signed, with c1's desktop open meanwhile.
cp "$W/new" "$W/downloads/$file"
"$SALSA_BIN" target updates sign "$W/downloads/$file" --state-dir "$SALSA_STATE" >/dev/null
hold_desktop D1 c1 25000
updates set on >/dev/null
t0=$(mono_ms)
others_on() { [[ $(sha "$W/c2/salsa-client") == "$NEW" && $(sha "$W/c3/salsa-client") == "$NEW" ]]; }
wait_for 120 others_on || fail "c2 and c3 didn't take the new build: $(updates show) $(tail -c 600 "$W/c2.err")"
[[ $(sha "$W/c1/salsa-client") == "$OLD" ]] || fail "c1 took the new build under its open session"
wait "$D1_PROBE" || fail "c1's desktop session failed: $(tail -c 600 "$W/D1.err")"
jq -e '.error == null and .frames >= 1' "$W/D1.json" >/dev/null || fail "c1's desktop session: $(head -c 400 "$W/D1.json")"
wait_for 60 eval '[[ $(sha "$W/c1/salsa-client") == "$NEW" ]]' || fail "c1 didn't take the new build after its session"
wait_for 600 fleet_on "$NEW" 53 || fail "the fleet's links don't say the new build: $(updates show --json) $(tail -n 1 "$W/fleet.jsonl")"
took=$(mono_since "$t0")
((took <= 600000)) || fail "the fleet took more than ten minutes"
sleep 3
jq -se 'last | .refused == 0 and .updated >= 50' "$W/fleet.jsonl" >/dev/null ||
  fail "the simulated computers: $(tail -n 1 "$W/fleet.jsonl")"
grep -q "the build $NEW is fetched; it is tried once no session is open" "$W/c1.out" ||
  fail "c1 didn't wait for its session: $(tail -c 600 "$W/c1.out")"

# A share: at 10% of 53, five computers at most take the newer build, until 20% moves it on to ten.
on_newer() { updates show --json | jq --arg b "$NEWER" '[.builds[] | select(.build == $b) | .count] | add // 0'; }
updates set 10% >/dev/null
cp "$W/newer" "$W/downloads/$file"
"$SALSA_BIN" target updates sign "$W/downloads/$file" --state-dir "$SALSA_STATE" >/dev/null
wait_for 120 fleet_on "$NEWER" 5 || fail "five computers didn't take the newer build at 10%: $(updates show --json)"
sleep 12
(($(on_newer) == 5)) || fail "more than 10% took the newer build: $(updates show --json)"
updates set 20% >/dev/null
wait_for 120 fleet_on "$NEWER" 10 || fail "ten computers didn't take the newer build at 20%: $(updates show --json)"
sleep 12
(($(on_newer) == 10)) || fail "more than 20% took the newer build: $(updates show --json)"

# Off takes the offer back from a computer that holds the build for its session's end.
build newest salsa-client-update-check-newest
NEWEST=$(sha "$W/newest")
mkdir -p "$W/built"
cp "$W/newest" "$W/built/$file"
"$SALSA_BIN" target updates sign "$W/built/$file" --state-dir "$SALSA_STATE" >/dev/null
C1=$(sha "$W/c1/salsa-client")
hold_desktop D2 c1 60000
cp "$W/built/$file.sig" "$W/downloads/"
cp "$W/built/$file" "$W/downloads/"
updates set on >/dev/null
t0=$(mono_ms)
wait_for 45 eval 'grep -q "the build $NEWEST is fetched; it is tried once no session is open" "$W/c1.out"' ||
  fail "c1 didn't fetch the newest build under its session: $(tail -c 600 "$W/c1.out")"
updates set off >/dev/null
wait_for 20 eval 'grep -q "took back its offer of the build $NEWEST" "$W/c1.out"' ||
  fail "c1 wasn't told the offer was taken back: $(tail -c 600 "$W/c1.out")"
echo "c1 held the build $(($(mono_since "$t0") / 1000)) s into its 60 s session, then dropped it" >&2
wait "$D2_PROBE" || fail "c1's desktop session failed: $(tail -c 600 "$W/D2.err")"
jq -e '.error == null and .frames >= 1' "$W/D2.json" >/dev/null || fail "c1's desktop session: $(head -c 400 "$W/D2.json")"
sleep 5
[[ $(sha "$W/c1/salsa-client") == "$C1" ]] || fail "c1 took the build after updates were turned off"
(($(said c1 "trying the build $NEWEST") == 0)) || fail "c1 tried the build after updates were turned off: $(tail -c 600 "$W/c1.out")"
linked c1 || fail "c1 isn't linked after its session: $(tail -c 600 "$W/c1.err")"
# On again: offered it once more, idle now, it takes it.
updates set on >/dev/null
wait_for 60 eval '[[ $(sha "$W/c1/salsa-client") == "$NEWEST" ]]' ||
  fail "c1 didn't take the build when updates were on again: $(tail -c 600 "$W/c1.out")"

"$SALSA_BIN" audit list --limit 0 --json --state-dir "$SALSA_STATE" >"$W/audit.json"
jq -e '[.entries[] | .action] | (index("client_updates.set") != null and index("client.update_failed") != null)' \
  "$W/audit.json" >/dev/null || fail "the audit log's updates: $(jq -c '[.entries[].action]' "$W/audit.json" | tail -c 600)"

# The builds that came with the salsa: nobody signs them.
salsa_stop
mkdir -p "$W/came/bin" "$W/came/share/salsa-client" "$W/c4"
cp "$SALSA_BIN" "$W/came/bin/salsa"
cp "$W/new" "$W/came/share/salsa-client/$file"
SALSA_BIN=$W/came/bin/salsa
salsa_start # with no --config: the builds that came with it all the same
pin=$(grep -o 'self-signed certificate sha256=[0-9a-f]*' "$SALSA_STATE/stderr" | head -n 1 | sed 's/.*=//')
"$SALSA_BIN" target key add came --state-dir "$SALSA_STATE" >"$W/key4"
cp "$W/old" "$W/c4/salsa-client"
"$W/c4/salsa-client" enrol "$SALSA_URL" --key "$(head -n 1 "$W/key4")" --pin "$pin" --name c4 --vnc test-pattern \
  --ssh off --config "$W/c4.json" >"$W/c4.out" 2>"$W/c4.err" </dev/null &
CLIENTS+=("$!")
wait_for 20 fleet_on "$OLD" 1 || fail "c4 didn't link: $(updates show --json) $(tail -c 300 "$W/c4.err")"
sleep 12
(($(said c4 'offers the build') == 0)) || fail "c4 was offered the build that came with salsa with updates off"
updates set on >/dev/null
wait_for 60 eval '[[ $(sha "$W/c4/salsa-client") == "$NEW" ]]' ||
  fail "c4 didn't take the build that came with salsa: $(updates show) $(tail -c 600 "$W/c4.err")"
wait_for 30 fleet_on "$NEW" 1 || fail "c4's link doesn't say the new build: $(updates show --json)"
[[ ! -e $W/came/share/salsa-client/$file.sig ]] || fail "a signature was written beside the builds that came with salsa"
# A signature the admin put beside such a build stands, though it is another instance's: the next
# release's build, there as salsa starts again (it would sign it, had it none).
salsa_stop
echo '# no [client] table, as the image has it' >"$W/came/salsa.toml"
cp "$W/elsewhere/$file.sig" "$W/came/share/salsa-client/$file.sig"
cp "$W/newer" "$W/came/share/salsa-client/$file"
SALSA_KEEP_STATE=1 SALSA_LISTEN=${SALSA_URL#https://} salsa_start --config "$W/came/salsa.toml"
wait_for 60 halted "$NEWER" || fail "the build with the admin's own bad signature wasn't halted: $(updates show)"
[[ $(sha "$W/c4/salsa-client") == "$NEW" ]] || fail "c4 took a build whose signature doesn't hold"

echo "ok: three clients refused an unsigned build and one signed elsewhere, came back from one that can't link; with fifty simulated, all took the signed one (one after its session) in $((took / 1000)) s; 10% and 20% held; off took back a build held for a session's end; the build that came with salsa needed no signing"

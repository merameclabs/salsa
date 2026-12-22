#!/usr/bin/env bash
# tools/pg-scratch, the throwaway Postgres the store's tests run on (and the dev recipes' and the
# harness's, when they run Salsa on Postgres): it starts a server that answers at the URL it
# gives, as the role that needs no password and as the one that logs in with SCRAM; `run` exits
# with its command's status; and whichever way it ends, it leaves no process, no directory and no
# socket behind.
set -euo pipefail
# mono_ms: the machine's clock, which a pause of the VM doesn't run down.
source "$REPO_ROOT/checks/00-walking-skeleton/lib.sh"
PG="$REPO_ROOT/tools/pg-scratch"
T=$(mktemp -d "${GATE_TMP:-${TMPDIR:-/tmp}}/pg-scratch-check.XXXXXX")
trap 'rm -rf "$T"' EXIT

# The servers this user runs, by their data directories under $T.
servers() { pgrep -u "$(id -u)" -a postgres 2>/dev/null | grep -F -- "-D $T/" || true; }

# run: the command gets the two URLs, both answer, and its status is run's.
out=$("$PG" run "$T/one" -- bash -c '
  set -e
  [[ $SALSA_TEST_POSTGRES == postgres://salsa@* ]]
  psql "$SALSA_TEST_POSTGRES" -XAt -c "SELECT current_user, current_database(), current_setting(\$\$server_encoding\$\$)"
  psql "$SALSA_TEST_POSTGRES_SCRAM" -XAt -c "SELECT current_user"
  psql "$SALSA_TEST_POSTGRES" -XAt -c "SELECT rolpassword LIKE \$\$SCRAM-SHA-256%\$\$ FROM pg_authid WHERE rolname = \$\$scram\$\$"
  psql "$SALSA_TEST_POSTGRES" -XAt -c "SELECT datlocprovider, datlocale FROM pg_database WHERE datname = current_database()"
  psql "$SALSA_TEST_POSTGRES" -XAt -c "SHOW listen_addresses"
  psql "$SALSA_TEST_POSTGRES_PLAIN" -XAt -c "SELECT current_database(), count(*) FROM pg_tables WHERE schemaname = \$\$public\$\$"
') || fail "run: the command failed: $out"
want=$'salsa|salsa|UTF8\nscram\nt\ni|en-US\n\nsalsa_plain|0\n'
[[ "$out"$'\n' == "$want" ]] || fail "run: the server answered $(printf '%q' "$out"), want $(printf '%q' "$want")"
[[ ! -e $T/one ]] || fail "run left $T/one"
[[ -z $(servers) ]] || fail "run left a server: $(servers)"

# The password is asked for: the SCRAM role with a wrong one is refused.
"$PG" run "$T/pw" -- bash -c 'bad=${SALSA_TEST_POSTGRES_SCRAM/scram-secret/wrong}; ! psql "$bad" -XAt -c "SELECT 1" 2>/dev/null' ||
  fail "the role scram logged in with a wrong password"

# Its status is the command's; a directory of its own making is removed too.
set +e
TMPDIR=$T "$PG" run -- bash -c 'exit 3'
status=$?
set -e
((status == 3)) || fail "run exited $status, want its command's 3"
[[ -z $(find "$T" -mindepth 1 -maxdepth 1) ]] || fail "run left $(find "$T" -mindepth 1 -maxdepth 1)"
[[ -z $(servers) ]] || fail "run left a server: $(servers)"

# Ended from outside while its command runs: the server goes with it.
"$PG" run "$T/ended" -- sleep 600 &
runner=$!
began=$(mono_ms)
until [[ -n $(servers) ]]; do
  (($(mono_since "$began") < 30000)) || fail "run started no server in 30 s"
  sleep 0.1
done
kill -TERM "$runner"
wait "$runner" && fail "run exited 0 after SIGTERM"
began=$(mono_ms)
while [[ -n $(servers) || -e $T/ended ]]; do
  (($(mono_since "$began") < 30000)) || fail "30 s after SIGTERM: $(servers) $(command ls -d "$T/ended" 2>/dev/null)"
  sleep 0.1
done

# start, url and stop: the server outlives the command that started it, and stop --rm ends it.
url=$("$PG" start "$T/kept")
[[ $url == postgres://salsa@* && $("$PG" url "$T/kept") == "$url" ]] || fail "start printed $url, url $("$PG" url "$T/kept")"
[[ $(psql "$url" -XAt -c "SELECT 6 * 7") == 42 ]] || fail "the started server doesn't answer at $url"
[[ $("$PG" start "$T/kept") == "$url" ]] || fail "a second start gave another URL"
# A run in that directory is refused, with why, and the server it didn't start goes on answering.
if refused=$("$PG" run "$T/kept" -- true 2>&1); then fail "a run in a started server's directory ran"; fi
[[ $refused == *"has a server already"* ]] || fail "the run was refused with: $refused"
[[ $(psql "$url" -XAt -c "SELECT 6 * 7") == 42 ]] || fail "the refused run ended the server it found"
"$PG" stop "$T/kept" --rm
[[ ! -e $T/kept ]] || fail "stop --rm left $T/kept"
[[ -z $(servers) ]] || fail "stop left a server: $(servers)"
"$PG" url "$T/kept" 2>/dev/null && fail "url answered for a server that is gone"

# A directory that holds what pg-scratch didn't make is refused, by run, start and stop --rm, and
# keeps its files: those remove the directory they are given.
mine=$T/mine
mkdir -p "$mine" && echo keep >"$mine/notes"
for verb in "run $mine -- true" "start $mine" "stop $mine --rm"; do
  # shellcheck disable=SC2086
  if refused=$("$PG" $verb 2>&1); then fail "pg-scratch $verb ran in a directory of someone else's"; fi
  [[ $refused == *"didn't make (notes)"* ]] || fail "pg-scratch $verb was refused with: $refused"
  [[ $(cat "$mine/notes" 2>/dev/null) == keep ]] || fail "pg-scratch $verb took $mine/notes"
done

# A socket's path is at most 107 bytes: a directory too deep for one gets its socket under /tmp,
# and that goes too.
deep=$T/$(printf 'd%.0s' {1..90})
sockets=$("$PG" run "$deep" -- bash -c 'u=${SALSA_TEST_POSTGRES#postgres://salsa@}; u=${u%/salsa}; printf "%s" "${u//%2F//}"; psql "$SALSA_TEST_POSTGRES" -XAt -c "SELECT 1" >/dev/null')
[[ $sockets == /tmp/pg-scratch-* ]] || fail "a deep directory's socket is at $sockets"
[[ ! -e $sockets && ! -e $deep ]] || fail "run left $sockets or $deep"

# --tls: also on TCP, with TLS and a certificate for localhost that its own CA signed; over TCP a
# login is SCRAM over TLS, and the certificate names no other host.
out=$("$PG" run "$T/tls" --tls -- bash -c '
  set -e
  [[ $SALSA_TEST_POSTGRES_TLS == postgres://scram:scram-secret@localhost:*/salsa\?sslmode=verify-full ]]
  ca="sslrootcert=$SALSA_TEST_POSTGRES_CA"
  psql "$SALSA_TEST_POSTGRES_TLS&$ca" -XAt -c "SELECT current_user, ssl FROM pg_stat_ssl WHERE pid = pg_backend_pid()"
  psql "$SALSA_TEST_POSTGRES" -XAt -c "SELECT 1"
  ! psql "${SALSA_TEST_POSTGRES_TLS/verify-full/disable}" -XAt -c "SELECT 1" 2>/dev/null
  ! psql "${SALSA_TEST_POSTGRES_TLS/@localhost:/@127.0.0.1:}&$ca" -XAt -c "SELECT 1" 2>/dev/null
') || fail "run --tls: the command failed: $out"
[[ $out == $'scram|t\n1' ]] || fail "run --tls: the server answered $(printf '%q' "$out")"
[[ ! -e $T/tls && -z $(servers) ]] || fail "run --tls left $T/tls or a server: $(servers)"
# start --tls: the TCP URL, the role salsa's password in DIR/password (0600), the CA in
# DIR/tls/ca.pem; a start without --tls is refused while it runs.
url=$("$PG" start "$T/tlskept" --tls)
[[ $url == postgres://salsa@localhost:*/salsa\?sslmode=verify-full ]] || fail "start --tls printed $url"
[[ $(stat -c %a "$T/tlskept/password") == 600 ]] || fail "DIR/password isn't 0600"
answer=$(PGPASSWORD=$(cat "$T/tlskept/password") psql "$url&sslrootcert=$T/tlskept/tls/ca.pem" -XAt -c "SELECT ssl FROM pg_stat_ssl WHERE pid = pg_backend_pid()")
[[ $answer == t ]] || fail "start --tls: $url answered $answer"
if refused=$("$PG" start "$T/tlskept" 2>&1); then fail "a start without --tls ran beside one with it"; fi
[[ $refused == *"started with --tls"* ]] || fail "the start without --tls was refused with: $refused"
"$PG" stop "$T/tlskept" --rm
[[ ! -e $T/tlskept && -z $(servers) ]] || fail "stop --rm left $T/tlskept or a server: $(servers)"
echo ok

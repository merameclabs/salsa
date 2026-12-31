#!/usr/bin/env bash
# Gate 07: the sudo secret never appears in outputs or logs. The fake sudo echoes the secret it
# reads into the job's output, which the gateway must mask in every window (offsets unchanged),
# hold back while only part of it has arrived, and mask again from a new session after an adapter
# kill. Nothing is written before the prompt, and the secret is in no process's arguments or
# environment (the fake sudo's /proc scan), no spool file but `out`, no API response, no CLI
# output, and no line of the server's debug log.
set -euo pipefail
source "$GATE_DIR/lib.sh"
trap 'fs_cleanup; jobs_cleanup' EXIT
export RUST_LOG=debug
sudo_env echo
open_session
mkdir -p "$W/responses"
n=0
keep() { n=$((n + 1)); cp "$RESP" "$W/responses/$n.json"; } # every API response is scanned at the end

# masked OUT: OUT with every occurrence of the secret as '*'s, on stdout. Python reads the secret
# from its file, so it is never an argument.
masked() {
  python3 -I - "$SECRET_FILE" "$1" <<'EOF'
import sys
secret = open(sys.argv[1], "rb").read().rstrip(b"\n")
data = open(sys.argv[2], "rb").read()
sys.stdout.buffer.write(data.replace(secret, b"*" * len(secret)))
EOF
}

# The fake echoes the secret after it matched, then the command prints "after".
cli e1 exec --json --sudo --sudo-secret-ref dev-sudo --no-login --yield-ms 15000 dev-ssh -- 'echo after'
want_rc e1 0
J=$(jq -r .job "$W/e1.out")
OUT=$SPOOL/$J/out
grep -qFf "$SECRET_FILE" "$OUT" || fail "the fake sudo didn't echo the secret into the spool, so this check proves nothing"
masked "$OUT" >"$W/masked"
grep -qx '\*\{24\}' "$W/masked" || fail "the masked output has no line of 24 '*': $(cat "$W/masked")"
jq -j .head "$W/e1.out" >"$W/e1.head"
cmp -s "$W/e1.head" "$W/masked" || fail "salsa exec showed $(cat "$W/e1.head"), want $(cat "$W/masked")"

# Every window, at every offset: whole, and cut to 6 + 6 bytes (max_output_tokens 3). That is
# 2 × (size + 1) requests, about 160, each with a DPoP proof of its own (one token for all). The
# job has ended, so its output no longer changes and the order of the reads doesn't matter: one
# curl sends them 8 at a time, and one pass of Python compares every answer with the masked
# output. One after another, with a curl and five small processes each, they took most of this
# check's time: the server takes about 20 ms to answer each.
size=$(wc -c <"$OUT")
URL=$API/sessions/$H/jobs/$J
auth_headers POST "$URL"
token=$(sed -n 's/^Authorization: DPoP //p' "$W/auth.h" | tr -d '\r')
mkdir -p "$W/windows"
{
  printf 'silent\nshow-error\nparallel\nparallel-max = 8\n'
  for ((k = 0; k <= size; k++)); do
    for max in 50000 3; do
      "$DEV" agent headers --agent-file "$AGENT_FILE" --method POST --url "$URL" --token "$token" \
        >"$W/windows/$k.$max.h" || fail "salsa-dev agent headers failed for the window from offset $k"
      if ((k + max != 50000)); then printf 'next\n'; fi # between two requests
      printf 'url = "%s"\nrequest = "POST"\ninsecure\nheader = "@%s"\n' "$URL" "$W/windows/$k.$max.h"
      printf 'header = "Content-Type: application/json"\n'
      printf 'data-binary = "{\\"offset\\":%d,\\"yield_ms\\":0,\\"max_output_tokens\\":%d}"\n' "$k" "$max"
      printf 'output = "%s"\nwrite-out = "%%{http_code} %%{filename_effective}\\n"\n' "$W/responses/w$k.$max.json"
    done
  done
} >"$W/windows.curl"
curl -K "$W/windows.curl" >"$W/windows.codes" || fail "curl of the windows of job $J failed"
python3 -I - "$W/masked" "$W/windows.codes" "$W/responses" "$W/windows.err" <<'EOF' || fail "$(cat "$W/windows.err")"
import json, sys
masked = open(sys.argv[1], "rb").read()
size = len(masked)
def fail(why):
    open(sys.argv[4], "w").write(why)
    sys.exit(1)
# Each line is "STATUS FILE", in the order the answers came.
status = dict(reversed(line.split(" ", 1)) for line in open(sys.argv[2]).read().splitlines())
def field(k, mx, name):
    path = f"{sys.argv[3]}/w{k}.{mx}.json"
    if status.get(path) != "200":
        fail(f"the window from offset {k} (max_output_tokens {mx}): HTTP {status.get(path)}, want 200: "
             f"{open(path, 'rb').read(400) if path in status else 'curl never answered'}")
    body = open(path, "rb").read()
    value = json.loads(body).get(name)
    if not isinstance(value, str):
        fail(f"the window from offset {k} (max_output_tokens {mx}) has no {name}: {body[:400]!r}")
    return value.encode()
if len(status) != 2 * (size + 1):
    fail(f"curl answered {len(status)} of the {2 * (size + 1)} window requests")
for k in range(size + 1):
    want = masked[k:]
    if (got := field(k, 50000, "head")) != want:
        fail(f"the window from offset {k}: {got!r}, want {want!r}")
    if size - k <= 12:
        if (got := field(k, 3, "head")) != want:
            fail(f"the short window from offset {k}: {got!r}, want {want!r}")
    else:
        if (got := field(k, 3, "head")) != want[:6]:
            fail(f"the head from offset {k}: {got!r}, want {want[:6]!r}")
        if (got := field(k, 3, "tail")) != masked[-6:]:
            fail(f"the tail from offset {k}: {got!r}, want {masked[-6:]!r}")
EOF

# A secret printed in two halves, 1 s apart: no window of the running job shows the first half.
fake_mode echo-split
head -c 12 "$SECRET_FILE" >"$W/half"
cli e2 exec --json --sudo --sudo-secret-ref dev-sudo --no-login --yield-ms 0 dev-ssh -- 'sleep 2; echo after'
want_rc e2 75
J2=$(jq -r .job "$W/e2.out")
deadline=$(($(mono_ms) + 20 * 1000))
while :; do
  api POST "/sessions/$H/jobs/$J2" '{"yield_ms":0}'
  expect 200
  keep
  if grep -qFf "$W/half" "$RESP"; then fail "a running job's window showed half of the secret: $(cat "$RESP")"; fi
  [[ $(jq -r .status "$RESP") == running ]] || break
  (($(mono_ms) <= deadline)) || fail "the split-echo job still runs after 20 s"
  sleep 0.1
done
masked "$SPOOL/$J2/out" >"$W/masked2"
jq -j .head "$RESP" >"$W/got"
cmp -s "$W/got" "$W/masked2" || fail "the split-echo job's final output: $(cat "$W/got")"

# After a kill -9 of the adapter, a new session masks the same output.
pkill -KILL -P "$SALSA_PID" -f 'salsa adapter'
wait_for 3 adapters_are 0 || fail "the adapter survived kill -9"
open_session '{"target":"dev-ssh","open_key":"after-kill"}'
api POST "/sessions/$H/jobs/$J" '{"yield_ms":0}'
expect 200
keep
jq -j .head "$RESP" >"$W/got"
cmp -s "$W/got" "$W/masked" || fail "a new session's window: $(cat "$W/got")"

# The fake sudo saw nothing before its prompt, and found the secret in no process's arguments or
# environment.
# (Assigned first: a fake_pid that failed inside the loop's word list would leave it no pid to read.)
PID1=$(fake_pid "$J")
PID2=$(fake_pid "$J2")
[[ -n $PID1 && -n $PID2 ]] || fail "a fake sudo left no pid: '$PID1', '$PID2'"
for pid in "$PID1" "$PID2"; do
  events=$(fake_events "$pid" | tr '\n' ' ')
  [[ $events == *match* ]] || fail "the fake sudo (pid $pid) never matched: $events"
  [[ $events != *early* ]] || fail "the gateway wrote the secret before the prompt: $events"
  [[ $events != *leak* ]] || fail "the secret was in a process's arguments or environment: $events"
done

# The secret is in no spool file but `out`, no API response, no CLI output and no log line.
while IFS= read -r f; do
  [[ $f == */out ]] || fail "the spool file $f holds the secret"
done < <(grep -rl -D skip -Ff "$SECRET_FILE" "$SPOOL" || true)
if grep -lFf "$SECRET_FILE" "$W"/responses/*.json "$W"/*.out "$W"/*.err 2>/dev/null; then
  fail "an API response or a CLI output holds the secret"
fi
grep -q 'DEBUG' "$SALSA_STATE/stderr" || fail "the server logged no DEBUG lines, so RUST_LOG=debug didn't apply"
if grep -qFf "$SECRET_FILE" "$SALSA_STATE/stderr" "$SALSA_STATE/stdout"; then fail "the server's log holds the secret"; fi
echo ok

#!/usr/bin/env bash
# Gate 07 measurements, each timed around the process or the API call:
# - 50 warm `salsa fs read` runs of a 4 KiB file;
# - 30 warm `salsa fs edit` runs, alternating two edits of a 4 KiB file;
# - the median of 5 fs_read calls (limit 1 MiB) on a 16 MiB file, read whole and hashed;
# - 30 warm `salsa exec --sudo --sudo-secret-ref dev-sudo` runs of `true`, with the fake sudo in
#   quick mode.
# Prints one JSON object on stdout; everything else goes to stderr.
set -euo pipefail
exec 3>&1 1>&2
source "$GATE_DIR/lib.sh"
trap 'fs_cleanup; jobs_cleanup' EXIT
sudo_env quick
open_session

pct() { # P VALUES...: the nearest-rank percentile, microseconds in, milliseconds out
  local p=$1
  shift
  printf '%s\n' "$@" | sort -n | awk -v p="$p" '{ a[NR] = $1 }
    END { i = int(p / 100 * NR); if (i < p / 100 * NR) i++; if (i < 1) i = 1; printf "%.3f", a[i] / 1000 }'
}

# timed NAME WANT ARGS...: runs the CLI; sets US to its wall time in microseconds.
timed() {
  local name=$1 want=$2 t0
  shift 2
  t0=$(stamp)
  cli "$name" "$@"
  took_us "$t0"
  want_rc "$name" "$want"
}

head -c 4096 /dev/urandom | base64 -w 76 | head -c 4096 >"$FS/small.txt"
timed warm 0 fs read "dev-ssh:$FS/small.txt"
read_us=()
for _ in $(seq 50); do
  timed r 0 fs read "dev-ssh:$FS/small.txt"
  read_us+=("$US")
done

{ printf 'mode = alpha\n'; head -c 4000 /dev/zero | tr '\0' x; printf '\n'; } >"$FS/edit.txt"
edit_us=()
for i in $(seq 30); do
  if ((i % 2)); then from=alpha to=beta; else from=beta to=alpha; fi
  timed e 0 fs edit --if-match "$(sha "$FS/edit.txt")" --old "mode = $from" --new "mode = $to" "dev-ssh:$FS/edit.txt"
  edit_us+=("$US")
done

head -c 16777216 /dev/urandom >"$FS/s16.bin"
big_us=()
for _ in $(seq 5); do
  t0=$(stamp)
  fs_read "{\"path\":\"$FS/s16.bin\",\"limit\":1048576}"
  took_us "$t0"
  expect 200
  jq -e --arg sha "$(sha "$FS/s16.bin")" '.sha256 == $sha and .next_offset == 1048576' "$RESP" >/dev/null ||
    fail "the 16 MiB read: $(head -c 300 "$RESP")"
  big_us+=("$US")
done

timed swarm 0 exec --sudo --sudo-secret-ref dev-sudo --no-login dev-ssh -- true
sudo_us=()
for _ in $(seq 30); do
  timed s 0 exec --sudo --sudo-secret-ref dev-sudo --no-login dev-ssh -- true
  sudo_us+=("$US")
done

jq -n --arg r50 "$(pct 50 "${read_us[@]}")" --arg r95 "$(pct 95 "${read_us[@]}")" \
  --arg e50 "$(pct 50 "${edit_us[@]}")" --arg big "$(pct 50 "${big_us[@]}")" \
  --arg s50 "$(pct 50 "${sudo_us[@]}")" --arg s95 "$(pct 95 "${sudo_us[@]}")" \
  '{read_ms: {p50: ($r50 | tonumber), p95: ($r95 | tonumber), n: 50},
    edit_ms: {p50: ($e50 | tonumber), n: 30},
    read_16mib_ms: ($big | tonumber),
    sudo_exec_ms: {p50: ($s50 | tonumber), p95: ($s95 | tonumber), n: 30}}' >&3

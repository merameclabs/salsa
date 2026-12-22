#!/usr/bin/env bash
# Gate 05 measurements: a warm trivial `salsa exec` (50 runs on an open session, after a warm-up),
# a cold one (10 runs, each after deleting every session), and the exec adapter's PSS. Each run is
# timed around the CLI process. Prints one JSON object on stdout; everything else goes to stderr.
set -euo pipefail
exec 3>&1 1>&2
source "$GATE_DIR/lib.sh"
trap jobs_cleanup EXIT
jobs_env

run_once() { # sets US to the run's wall time in microseconds
  local t0
  t0=$(stamp)
  "$SALSA_BIN" exec dev-ssh -- true >/dev/null 2>"$W/run.err" </dev/null || fail "salsa exec failed: $(cat "$W/run.err")"
  took_us "$t0"
}

pct() { # P VALUES...: the nearest-rank percentile, microseconds in, milliseconds out
  local p=$1
  shift
  printf '%s\n' "$@" | sort -n | awk -v p="$p" '{ a[NR] = $1 }
    END { i = int(p / 100 * NR); if (i < p / 100 * NR) i++; if (i < 1) i = 1; printf "%.3f", a[i] / 1000 }'
}

run_once
warm=()
for _ in $(seq 50); do
  run_once
  warm+=("$US")
done

cold=()
for _ in $(seq 10); do
  api GET /sessions
  for h in $(jq -r '.sessions[].handle' "$RESP"); do
    api DELETE "/sessions/$h"
    expect 204
  done
  wait_for 3 adapters_are 0 || fail "deleted sessions left adapters running"
  run_once
  cold+=("$US")
done

pids=$(pgrep -P "$SALSA_PID" -f 'salsa adapter' || true)
[[ $(wc -w <<<"$pids") == 1 ]] || fail "expected one adapter, found: $pids"
# The adapter is sandboxed and not dumpable, so its /proc/PID/smaps_rollup is hidden:
# it reports its own PSS in its dev stats, by the session id on its command line.
sid=$(tr '\0' '\n' <"/proc/$pids/cmdline" | sed -n '/^--session$/{n;p;}')
pss_kb=$(curl -sSk "$SALSA_URL/api/dev/sessions/$sid/stats" | jq -er .pss_kb) ||
  fail "no pss_kb in the adapter's dev stats (session $sid)"

jq -n --arg w50 "$(pct 50 "${warm[@]}")" --arg w95 "$(pct 95 "${warm[@]}")" --arg wmax "$(pct 100 "${warm[@]}")" \
  --arg c50 "$(pct 50 "${cold[@]}")" --arg cmax "$(pct 100 "${cold[@]}")" --arg pss "$pss_kb" \
  '{warm_ms: {p50: ($w50 | tonumber), p95: ($w95 | tonumber), max: ($wmax | tonumber), n: 50},
    cold_ms: {p50: ($c50 | tonumber), max: ($cmax | tonumber), n: 10},
    adapter_pss_mb: (($pss | tonumber) / 1024)}' >&3

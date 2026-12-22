#!/usr/bin/env bash
# Gate 14's measure: the keys process's memory. salsa serve --dev with [ssh] cert_ttl_s = 6 and 20
# agent sessions open for 7 s, so each has renewed. The keys process isn't dumpable, so its
# smaps_rollup can't be read: VmRSS, from /proc/PID/status, which overstates PSS by its shared
# pages. Prints {"keys_rss_mb", "sessions", "certificates"}.
set -euo pipefail
source "$REPO_ROOT/checks/14-ssh-certificates-and-host-trust/lib.sh"
trap cleanup14 EXIT

sshd_up a
allow a dev-ssh
{
  printf '[ssh]\ncert_ttl_s = 6\n\n'
  ttable dev-ssh a pin
} >"$W/dev.toml"
devserve "$W/dev" "$W/dev.toml" >&2
trust a "$W/dev"
for i in $(seq 20); do
  rest "o$i" POST /sessions "{\"target\":\"dev-ssh\",\"open_key\":\"perf-$i\"}" >&2
  [[ $HTTP_STATUS == 201 ]] || fail "session $i: HTTP $HTTP_STATUS: $(head -c 300 "$W/o$i.body")"
done
sleep 7
K=""
while read -r p; do
  cmdline=$(tr '\0' ' ' <"/proc/$p/cmdline" 2>/dev/null || true)
  if [[ $cmdline == "salsa keys "* ]]; then K=$p; fi
done < <(cat /proc/"$SALSA_PID"/task/*/children 2>/dev/null | tr ' ' '\n' | grep -v '^$')
[[ -n $K ]] || fail "salsa serve has no keys child"
rss=$(awk '$1 == "VmRSS:" { print $2 }' "/proc/$K/status")
certs=$(loglines 'ssh certificate issued' | wc -l)
renewals=$(loglines 'ssh certificate issued' | jq -s '[.[] | select(.renewal)] | length')
((renewals >= 20)) || fail "only $renewals renewals in 7 s across 20 sessions"
jq -n --argjson kb "$rss" --argjson c "$certs" '{keys_rss_mb: ($kb / 1024), sessions: 20, certificates: $c}'

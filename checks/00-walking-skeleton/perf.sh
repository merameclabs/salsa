#!/usr/bin/env bash
# Gate 00 measurements. Prints one JSON object on stdout; everything else goes to stderr.
set -euo pipefail
source "$REPO_ROOT/checks/00-walking-skeleton/lib.sh"
DEV=${SALSA_DEV_BIN:-$REPO_ROOT/target/release/salsa-dev}
[[ -x $DEV ]] || fail "$DEV is missing (the build.release check builds it)"
trap salsa_stop EXIT

startups=()
for _ in 1 2 3; do
  salsa_start >&2
  startups+=("$SALSA_STARTUP_S")
  salsa_stop >&2 || fail "salsa serve didn't stop cleanly"
done
startup=$(printf '%s\n' "${startups[@]}" | sort -g | sed -n 2p)

# The measured server reads its binary from the disk, as a server started after a boot does: its
# pages leave the page cache first (written back, then dropped). How many pages of the binary each
# process maps depends on how they came into the cache: read in at a fault, about 39.3 MB;
# just written by the linker, as the build has just done, 40.1 MB; copied by
# cp, 46–48 MB, the cache's large folios each mapped whole. That is the cache's history, not the
# server's.
python3 -I -c '
import os, sys
fd = os.open(sys.argv[1], os.O_RDONLY)
os.fsync(fd)
os.posix_fadvise(fd, 0, 0, os.POSIX_FADV_DONTNEED)' "$SALSA_BIN"
# A connection needs a ticket, which names a target: hello.toml's, which is never opened.
salsa_start --config "$REPO_ROOT/checks/00-walking-skeleton/hello.toml" >&2
probe=$("$DEV" probe hello --url "$SALSA_SWP" --insecure --target hello --count 200 --json)
# The idle server is salsa serve and its children (the edge, the dialer and the keys
# process). The keys process isn't dumpable (its /proc files aren't the user's), so its
# smaps_rollup can't be read: it counts with its VmRSS, which overstates its PSS by its shared
# pages.
pss_kb=0
for pid in "$SALSA_PID" $(cat /proc/"$SALSA_PID"/task/*/children 2>/dev/null); do
  if [[ $(stat -c %u "/proc/$pid/status") == "$(id -u)" ]]; then
    kb=$(awk '/^Pss:/ { print $2 }' "/proc/$pid/smaps_rollup")
    # No malloc heap on a transparent huge page (glibc.malloc.hugetlb=0, which salsa serve runs
    # itself again with, and gives its children): serve's was 1.8 MB of the idle server's, in a
    # third of its starts.
    huge=$(awk '/^AnonHugePages:/ { print $2 }' "/proc/$pid/smaps_rollup")
    [[ $huge == 0 ]] || fail "$(tr '\0' ' ' <"/proc/$pid/cmdline")holds ${huge:-?} kB of huge pages"
  else
    kb=$(awk '$1 == "VmRSS:" { print $2 }' "/proc/$pid/status")
  fi
  pss_kb=$((pss_kb + kb))
done
jq -n --argjson probe "$probe" --arg startup "$startup" --arg pss "$pss_kb" \
  '{startup_s: ($startup | tonumber), hello: $probe.rtt_ms, idle_pss_mb: (($pss | tonumber) / 1024)}'

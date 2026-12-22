#!/usr/bin/env bash
# Gate 49: `salsa gpu check` and `salsa gpu bench` on the reference machine.
# - `check --backend software --json`: exit 0, ok, backend software, color bt601-limited, layers 2,
#   and the nine checks in order, each ok.
# - `check --backend nvenc --device 15 --json` (the reference machine has no NVIDIA driver; none
#   has a 16th GPU): exit 2, ok false, `unavailable` naming libcuda.so.1, libnvidia-encode.so.1 or
#   the device.
# - `bench --backend software --streams 2 --size 640x360 --fps 15 --seconds 3 --content office
#   --idr-every 15 --json`: exit 0, the documented keys, kept_up true, units 2, IDRs counted.
# - `bench --backend software --streams 2 --content noise`: exit 2 (clap's usage error).
# - what [gpu] refuses, refused as a usage error (exit 2): a device out of range, no streams,
#   --preset or --driver-dir with the software backend, and a --driver-dir that [gpu] driver_dir
#   would refuse (relative, a file, no libcuda.so.1, a libc.so.6).
set -euo pipefail
source "$REPO_ROOT/checks/00-walking-skeleton/lib.sh"
W=$(mktemp -d "${GATE_TMP:-/tmp}/phase49-tools.XXXXXX")

rc=0
"$SALSA_BIN" gpu check --backend software --json >"$W/check.json" 2>"$W/check.err" || rc=$?
((rc == 0)) || fail "salsa gpu check --backend software exited $rc: $(tail -c 600 "$W/check.err") $(head -c 600 "$W/check.json")"
jq -e '.ok == true and .backend == "software" and .color == "bt601-limited" and .layers == 2
    and ([.checks[].name] == ["load", "caps", "zeroing", "colour", "stream", "keyframe", "layers", "cap", "refine"])
    and all(.checks[]; .ok == true and (.detail | type == "string"))' "$W/check.json" >/dev/null ||
  fail "salsa gpu check --backend software: $(head -c 1500 "$W/check.json")"
echo "ok: the software backend passes every check"

rc=0
"$SALSA_BIN" gpu check --backend nvenc --device 15 --json >"$W/nvenc.json" 2>"$W/nvenc.err" || rc=$?
((rc == 2)) || fail "salsa gpu check --backend nvenc --device 15 exited $rc, want 2: $(head -c 600 "$W/nvenc.json") $(tail -c 300 "$W/nvenc.err")"
jq -e '.ok == false and (.unavailable | test("libcuda\\.so\\.1|libnvidia-encode\\.so\\.1|device"))' "$W/nvenc.json" >/dev/null ||
  fail "salsa gpu check --backend nvenc --device 15: $(head -c 600 "$W/nvenc.json")"
echo "ok: nvenc without a driver or a device is unavailable, and says why"

rc=0
"$SALSA_BIN" gpu bench --backend software --streams 2 --size 640x360 --fps 15 --seconds 3 --content office \
  --idr-every 15 --json >"$W/bench.json" 2>"$W/bench.err" || rc=$?
((rc == 0)) || fail "salsa gpu bench exited $rc: $(tail -c 600 "$W/bench.err")"
jq -e '.backend == "software" and .streams == 2 and .size == [640, 360] and .fps == 15 and .seconds == 3
    and .content == "office" and .kept_up == true and .units == 2
    and (.fps_achieved.min | type == "number") and (.fps_achieved.p50 | type == "number")
    and (.encode_ms.p50 | type == "number") and (.encode_ms.p95 | type == "number")
    and (.kbps.p50 | type == "number") and .idr.n >= 2 and .idr.bytes_p50 > 0
    and (.idr.encode_ms_p50 | type == "number")' "$W/bench.json" >/dev/null ||
  fail "salsa gpu bench: $(head -c 1200 "$W/bench.json")"
echo "ok: the bench runs two office streams at 15 fps and keeps up"

rc=0
"$SALSA_BIN" gpu bench --backend software --streams 2 --content noise >/dev/null 2>"$W/usage.err" || rc=$?
((rc == 2)) || fail "salsa gpu bench --content noise exited $rc, want 2 (a usage error)"

# The tools refuse what [gpu] refuses, rather than ignore it: a device out
# of 0-15, no streams, and an nvenc-only option with the software backend.
for args in "check --backend software --device 16" "bench --backend software --streams 0" \
  "check --backend software --preset p4" "bench --backend software --streams 1 --preset p1" \
  "check --backend software --driver-dir $W"; do
  rc=0
  # shellcheck disable=SC2086 # the words of $args are the arguments
  "$SALSA_BIN" gpu $args >"$W/refused.out" 2>"$W/refused.err" || rc=$?
  ((rc == 2)) || fail "salsa gpu $args exited $rc, want 2 (refused): $(head -c 300 "$W/refused.out") $(tail -c 300 "$W/refused.err")"
done

# --driver-dir is checked as [gpu] driver_dir is, before salsa runs itself again with it as
# LD_LIBRARY_PATH (a directory holding libc.so.6, as Ubuntu's /usr/lib/x86_64-linux-gnu does,
# crashed the loader with exit 127): a relative path, a file, a directory without libcuda.so.1, and
# one holding libc.so.6 beside it. Each is a usage error (exit 2) with [gpu]'s message, and nothing
# runs.
mkdir -p "$W/nolib" "$W/withlibc"
: >"$W/afile"
: >"$W/withlibc/libcuda.so.1"
: >"$W/withlibc/libc.so.6"
for case in "relative|is \"relative\"; it must be an absolute path to a directory" \
  "$W/afile|is \"$W/afile\"; it must be an absolute path to a directory" \
  "$W/nolib|$W/nolib holds no libcuda.so.1" \
  "$W/withlibc|$W/withlibc holds libc.so.6: it must hold the NVIDIA driver's libraries alone"; do
  dir=${case%%|*} want="salsa gpu: --driver-dir ${case#*|}"
  for tool in "check --json" "bench --streams 1 --json"; do
    rc=0
    # shellcheck disable=SC2086 # the words of $tool are the arguments
    "$SALSA_BIN" gpu $tool --driver-dir "$dir" >"$W/dd.out" 2>"$W/dd.err" || rc=$?
    ((rc == 2)) || fail "salsa gpu $tool --driver-dir $dir exited $rc, want 2 (refused): $(tail -c 300 "$W/dd.err")"
    grep -qxF "$want" "$W/dd.err" || fail "salsa gpu $tool --driver-dir $dir said: $(tail -c 300 "$W/dd.err"), want: $want"
    [[ ! -s "$W/dd.out" ]] || fail "salsa gpu $tool --driver-dir $dir ran: $(head -c 300 "$W/dd.out")"
  done
done
echo "ok: the tools refuse what [gpu] refuses, --driver-dir's four cases included"

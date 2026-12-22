#!/usr/bin/env bash
# desktop.readiness-lab.fails: how rdp-readiness-lab.sh fails when a host's probes don't store what
# gate 42's matrix predicts, with a `salsa` that fakes `rdp probe` (no lab, no build; under a
# second). Each run must exit 1 with its reason on stderr, never in silence: a probe that stores
# nothing (a host not ready, a certificate pin that doesn't match) names that probe and what it
# printed on stderr, as Video and as Text; and a stored line that isn't the cell's, what it stored,
# what was wanted and how its report says the probe ended.
set -euo pipefail
T=$(mktemp -d "${GATE_TMP:-/tmp}/readiness-lab-fails.XXXXXX")
trap 'rm -rf "$T"' EXIT
fail() {
  echo "desktop.readiness-lab.fails: $*" >&2
  exit 1
}

# A state directory as the lab's matrix leaves one (the script only copies it).
mkdir -p "$T/state"
: >"$T/state/salsa.db"
# `salsa rdp probe CELL ... --out DIR ...`, by FAKE_PROBE: `none` stores nothing and fails to
# connect; `text-none` stores server2016's line as Video, and nothing as Text (its report ended
# closed); `wrong` stores, as Text, a reset Windows never makes.
cat >"$T/salsa" <<'FAKE'
#!/usr/bin/env bash
[[ $1 == rdp && $2 == probe ]] || { echo "fake salsa: $*" >&2; exit 2; }
cell=$3 out="" video=0
while [[ $# -gt 0 ]]; do
  case $1 in
    --out) out=$2; shift ;;
    --profile) [[ $2 == video ]] && video=1; shift ;;
  esac
  shift
done
mkdir -p "$out"
good="video allowed, no H.264 seen; epoch as text: no in-channel reset; epoch as video: no in-channel reset"
echo "probing $cell"
case $FAKE_PROBE in
  none)
    echo "error: connecting to $cell: Connection refused (os error 111)" >&2
    exit 1 ;;
  text-none)
    if ((video)); then echo "stored for $cell: $good"; exit 0; fi
    echo '{"ended": "closed", "epoch": null}' >"$out/report.json"
    echo "error: $cell closed the connection" >&2
    exit 1 ;;
  wrong)
    if ((video)); then echo "stored for $cell: $good"; exit 0; fi
    echo '{"ended": "time", "epoch": {"answer": "reset"}}' >"$out/report.json"
    echo "stored for $cell: video allowed, no H.264 seen; epoch as text: reset in-channel; epoch as video: no in-channel reset" ;;
esac
FAKE
chmod +x "$T/salsa"

# Runs the script on server2016 with FAKE_PROBE=$1; it must exit 1 with each of the rest on stderr.
fails_with() { # MODE TEXT...
  local mode=$1 code=0 text
  shift
  FAKE_PROBE=$mode SALSA_BIN="$T/salsa" SALSA_DEV_BIN="$T/salsa" timeout 60 \
    bash "$REPO_ROOT/checks/desktop/rdp-readiness-lab.sh" "$T/state" server2016 \
    >"$T/$mode.out" 2>"$T/$mode.err" </dev/null || code=$?
  [[ $code == 1 ]] || fail "$mode: exit $code, want 1: $(tail -c 600 "$T/$mode.err")"
  for text in "$@"; do
    grep -qF -- "$text" "$T/$mode.err" ||
      fail "$mode: stderr doesn't say '$text': '$(tail -c 600 "$T/$mode.err")'"
  done
}
fails_with none "FAIL: server2016's Video probe stored nothing" "Connection refused (os error 111)"
fails_with text-none "FAIL: server2016's Text probe stored nothing" "server2016 closed the connection"
fails_with wrong "FAIL: server2016 stored 'video allowed, no H.264 seen; epoch as text: reset in-channel;" \
  "want /video allowed, no H.264 seen; epoch as text: no in-channel reset;" '{"ended":"time","epoch":{"answer":"reset"}}'
echo "desktop.readiness-lab.fails: ok"

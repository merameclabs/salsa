#!/usr/bin/env bash
# Gate 39: how long a resize takes (`measure resize`). On a
# `testenv rdp --resize`, over WebTransport, `probe desktop --resize-wait` sends 20 Resizes,
# alternating 1280x720@100 and 1600x900@100, each once the one before has been shown: first with
# --egress passthrough, then with --egress v. A sample is a `resizes` entry's shown_ms - sent_ms; the
# first two of each run are left out. Every CPU is kept awake (tools/keep-awake: the shadow
# server's capture loop sleeps between frames, README §11). Prints one JSON object on stdout;
# everything else goes to stderr.
set -euo pipefail
exec 3>&1 1>&2
source "$REPO_ROOT/checks/39-display-control-and-hidpi/lib.sh"
trap 'let_sleep; cleanup38' EXIT
rdp_start R --resize
rdp_toml dev-rdp "$R_PORT" "$R_CERT" dev-rdp-pw "$R_USER" >"$W/salsa.toml"
salsa_start --config "$W/salsa.toml"
secret dev-rdp-pw dev-rdp "$R_PASSWORD"
keep_awake

steps=()
for ((i = 0; i < 10; i++)); do steps+=(--resize 1280x720@100 --resize 1600x900@100); done
for egress in passthrough v; do
  desktop "run-$egress" dev-rdp --transport webtransport --egress "$egress" --size 1024x768 \
    --resize-wait "${steps[@]}"
  ((RC == 0)) || fail "the $egress run failed ($RC): $(tail -c 600 "$W/run-$egress.err")"
  jq -e '.resizes | length == 20 and all(.[]; .shown_ms | type == "number")' "$W/run-$egress.json" \
    >/dev/null || fail "the $egress run's resizes weren't all shown: $(jq -c .resizes "$W/run-$egress.json")"
done
let_sleep
python3 -I - "$W/run-passthrough.json" "$W/run-v.json" >&3 <<'PY'
import json, sys

def stats(path):
    rs = json.load(open(path))["resizes"][2:]
    ms = sorted(r["shown_ms"] - r["sent_ms"] for r in rs)
    pick = lambda q: ms[min(len(ms) - 1, int(q * len(ms)))]
    return {"n": len(ms), "p50": pick(0.5), "p95": pick(0.95), "max": ms[-1]}

pt, v = stats(sys.argv[1]), stats(sys.argv[2])
print(json.dumps({"passthrough": pt, "v": v, "samples": pt["n"] + v["n"]}))
PY

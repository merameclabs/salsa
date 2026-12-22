#!/usr/bin/env bash
# T9 on the reference machine (t9.py says what it measures): $T9_SESSIONS (6 by default) agents' rdp
# desktops on FreeRDP's shadow server at 1280 x 800, each with a ticker xterm drawing 4 times a
# second, each agent observing every 3 s and acting every 9 s, for $T9_SECONDS (60) s: once under
# `[recording] agent_rate = "paced"` (the ack floor), once under "full_rate". Every CPU is kept
# awake (tools/keep-awake) through each of the two, started for each: it ends after 300 s, and 200
# sessions (the lab's run, its density script with `--measure t9`) take that long to set up.
# One JSON object: {"paced": {...}, "full_rate": {...}, "floor_ratio"}, the first two t9.py's.
#
# A shadow server's desktop costs four times the CPU of Salsa's session on it, so 200 of them
# don't fit beside Salsa on 16 vCPU. Then another machine serves them:
# - T9_SERVE=FILE there starts the desktops alone, writes FILE (a line each: {"port",
#   "cert_sha256", "user", "password"}; each listens on 127.0.0.1, so that machine forwards the
#   ports) and waits for SIGTERM;
# - T9_DESKTOPS=FILE here takes its desktops from FILE's lines, each with a "host" added, and
#   starts none: `desktop_cores_per_session` is then null. T9_FULL_RATE_SESSIONS=M then holds the
#   full-rate run to the first M of them, when the other machine can't draw them all at full
#   rate (a desktop takes 0.8 of a core there, six times what it takes under the floor): hosts
#   short of CPU draw less, and Salsa's full-rate CPU would read low.
set -euo pipefail
source "$REPO_ROOT/checks/43-settling-steps-and-staleness-on/lib.sh"
TICKERS=()
cleanup_t9() {
  local p
  for p in "${TICKERS[@]}"; do kill -TERM "$p" 2>/dev/null || true; done
  cleanup43
}
trap cleanup_t9 EXIT
N=${T9_SESSIONS:-6}
SECONDS_=${T9_SECONDS:-60}

targets=() passwords=()
toml=$'[limits]\nsessions = 1000\ncalls_per_minute = 100000\n\n[budget]\ndesktops = 1000\n\n'
if [[ -n ${T9_DESKTOPS:-} ]]; then
  N=$(jq -s length "$T9_DESKTOPS")
  ((N > 0)) || fail "$T9_DESKTOPS names no desktop"
  FULL=${T9_FULL_RATE_SESSIONS:-$N}
  [[ $FULL =~ ^[1-9][0-9]*$ ]] || fail "T9_FULL_RATE_SESSIONS=$FULL isn't a count"
  ((FULL <= N)) || fail "T9_FULL_RATE_SESSIONS=$FULL is over $T9_DESKTOPS' $N desktops"
  for ((i = 1; i <= N; i++)); do
    d=$(sed -n "${i}p" "$T9_DESKTOPS")
    jq -e '(.host | test("^[0-9a-z.-]+$")) and (.port | type == "number") and (.cert_sha256 | test("^[0-9a-f]{64}$"))
      and (.user | test("^[a-z0-9]+$")) and (.password | type == "string")' <<<"$d" >/dev/null ||
      fail "$T9_DESKTOPS line $i isn't a desktop: {host, port, cert_sha256, user, password}"
    toml+="$(rdp_toml "t9-$i" "$(jq -r .port <<<"$d")" "$(jq -r .cert_sha256 <<<"$d")" "t9-$i-pw" "$(jq -r .user <<<"$d")" |
      sed "s/^host = .*/host = \"$(jq -r .host <<<"$d")\"/")"$'\n\n'
    targets+=("t9-$i")
    passwords+=("$(jq -r .password <<<"$d")")
  done
else
  [[ -z ${T9_FULL_RATE_SESSIONS:-} ]] || fail "T9_FULL_RATE_SESSIONS is for T9_DESKTOPS' desktops"
  FULL=$N
  for ((i = 1; i <= N; i++)); do
    rdp_start "R$i" --size 1280x800
    port="R${i}_PORT" cert="R${i}_CERT" user="R${i}_USER" display="R${i}_DISPLAY" pw="R${i}_PASSWORD"
    toml+="$(rdp_toml "t9-$i" "${!port}" "${!cert}" "t9-$i-pw" "${!user}")"$'\n'
    targets+=("t9-$i")
    passwords+=("${!pw}")
    # The desktop's own change, 4 times a second, which no call of the agent's causes. wall clock:
    # the ticker prints the time only so that each line differs; nothing reads it.
    env -u WAYLAND_DISPLAY -u XDG_SESSION_TYPE -u XAUTHORITY DISPLAY="${!display}" \
      xterm -geometry 30x4+1000+0 -e bash --noprofile --norc -c 'while :; do date +%T.%N; sleep 0.25; done' \
      >/dev/null 2>&1 &
    TICKERS+=("$!")
    if [[ -n ${T9_SERVE:-} ]]; then
      jq -cn --argjson port "${!port}" --arg cert "${!cert}" --arg user "${!user}" --arg password "${!pw}" \
        '{port: $port, cert_sha256: $cert, user: $user, password: $password}' >>"$W/serve.jsonl"
    fi
  done >&2
fi
if [[ -n ${T9_SERVE:-} ]]; then
  (umask 077 && cp "$W/serve.jsonl" "$T9_SERVE.part") && mv "$T9_SERVE.part" "$T9_SERVE"
  echo "t9.sh: $N desktops serve; their list is $T9_SERVE" >&2
  # Until SIGTERM (the EXIT trap then stops the desktops): a sleep in the background, so that
  # the signal isn't held until it ends.
  trap 'exit 0' TERM INT
  sleep infinity &
  wait $!
fi

run() { # RATE SESSIONS: the first SESSIONS of the targets
  {
    printf '%s[recording]\nagent_rate = "%s"\n' "$toml" "$1" >"$W/salsa-$1.toml"
    salsa_start --config "$W/salsa-$1.toml"
    serve_env
    keep_awake
    for ((i = 1; i <= N; i++)); do
      secret "t9-$i-pw" "t9-$i" "${passwords[i - 1]}"
    done
  } >&2
  SALSA_URL=$SALSA_URL SALSA_BIN=$SALSA_BIN SALSA_PID=$SALSA_PID python3 -I "$REPO_ROOT/checks/desktop/t9.py" \
    --state "$SALSA_STATE" --targets "$(IFS=,; echo "${targets[*]:0:$2}")" --seconds "$SECONDS_" \
    --desktops "$(IFS=,; echo "${RDP_ENVS[*]:-},${TICKERS[*]:-}")" \
    >"$W/t9-$1.json" 2>"$W/t9-$1.err" || fail "t9.py under $1: $(tail -c 2500 "$W/t9-$1.err")"
  let_sleep
  salsa_stop >&2
}
run paced "$N"
run full_rate "$FULL"
# floor_ratio: the host's frames under the floor over those at full rate (the acts' windows, at
# full rate, count in both).
jq -n --slurpfile p "$W/t9-paced.json" --slurpfile f "$W/t9-full_rate.json" \
  '{paced: $p[0], full_rate: $f[0], floor_ratio: (($p[0].host_fps / $f[0].host_fps) * 1000 | round / 1000)}'

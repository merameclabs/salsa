#!/usr/bin/env bash
# Gate 49: `[gpu]`'s refusals, and a broker that can't serve.
# 1. Refusals: salsa serve exits 1 with each message, before it prints a startup line. In login mode
#    (--public-url, no --dev), `backend = "software"` is refused before anything else about the
#    config.
# 2. `backend = "nvenc"` with `device = 15`, which no machine here has (the reference machine has
#    no NVIDIA driver at all): salsa serve starts anyway; its log has `gpu broker unavailable: …;
#    desktops encode in software`, naming libcuda.so.1, libnvidia-encode.so.1 or the device; no
#    `salsa broker` stays; a person's desktop opens over V with its own `salsa encode`, BT.709 at
#    full range.
set -euo pipefail
source "$REPO_ROOT/checks/49-gpu-encode-broker/lib.sh"
trap cleanup49 EXIT

# --- 1. Refusals -----------------------------------------------------------------------------------------
refused() { # TOML MESSAGE [login]
  local f=$W/refused.toml st rc=0
  local -a mode=(--dev)
  if [[ ${3:-} == login ]]; then mode=(--public-url https://localhost:8444); fi
  printf '%s\n' "$1" >"$f"
  st=$(mktemp -d "$W/refused-state.XXXXXX")
  timeout 20 "$SALSA_BIN" serve "${mode[@]}" --listen 127.0.0.1:0 --state-dir "$st" --web-root "$REPO_ROOT/web/dist" \
    --config "$f" >"$W/refused.out" 2>"$W/refused.err" </dev/null || rc=$?
  ((rc == 1)) || fail "with $(tr '\n' ' ' <"$f"): salsa serve exited $rc, want 1. stderr: $(tail -c 400 "$W/refused.err")"
  grep -qxF "salsa serve: $2" "$W/refused.err" ||
    fail "with $(tr '\n' ' ' <"$f"): no line 'salsa serve: $2'. stderr: $(tail -c 600 "$W/refused.err")"
  [[ ! -s $W/refused.out ]] || fail "salsa serve printed a startup line before refusing: $(head -c 200 "$W/refused.out")"
}
EMPTY=$W/empty-driver
mkdir -p "$EMPTY"
WITHLIBC=$W/libc-driver
mkdir -p "$WITHLIBC"
: >"$WITHLIBC/libcuda.so.1"
: >"$WITHLIBC/libc.so.6"
refused $'[gpu]\ndevice = 0' '[gpu] needs backend: "nvenc" or "software"'
refused $'[gpu]\nbackend = "cuda"' '[gpu] backend is "cuda"; it must be "nvenc" or "software"'
refused $'[gpu]\nbackend = "software"' '[gpu] backend = "software" is a stand-in for tests, and needs --dev' login
refused $'[gpu]\nbackend = "nvenc"\ndevice = 16' '[gpu] device is 16; it must be an integer from 0 to 15'
refused $'[gpu]\nbackend = "software"\nsessions = 0' '[gpu] sessions is 0; it must be an integer from 1 to 1024'
refused $'[gpu]\nbackend = "nvenc"\npreset = "p8"' '[gpu] preset is "p8"; it must be "p1" to "p7"'
refused $'[gpu]\nbackend = "nvenc"\ndriver_dir = "lib"' '[gpu] driver_dir is "lib"; it must be an absolute path to a directory'
refused "$(printf '[gpu]\nbackend = "nvenc"\ndriver_dir = "%s"' "$EMPTY")" "[gpu] driver_dir $EMPTY holds no libcuda.so.1"
refused "$(printf '[gpu]\nbackend = "nvenc"\ndriver_dir = "%s"' "$WITHLIBC")" \
  "[gpu] driver_dir $WITHLIBC holds libc.so.6: it must hold the NVIDIA driver's libraries alone"
refused $'[gpu]\nbackend = "software"\npreset = "p1"' '[gpu] preset and driver_dir apply to backend = "nvenc"'
refused $'[gpu]\nbackend = "software"\nengines = 2' '[gpu] has no key engines'
refused $'[cgroups.desktop]\npids_max = 32' '[cgroups] has no class desktop: terminal, agent, full, lean, frame, encode or broker'
refused $'[cgroups.broker]\nmemory_max_mib = 8' '[cgroups.broker] memory_max_mib is 8; it must be an integer from 16 to 65536'
echo "ok: refusals"

# --- 2. A broker that can't serve -----------------------------------------------------------------
vnc_start A --size 1024x768
CFG=$W/salsa.toml
{
  printf '[gpu]\nbackend = "nvenc"\ndevice = 15\n\n'
  video_toml dev-vnc "$A_PORT"
} >"$CFG"
salsa_start --config "$CFG"
serve_env
log_has 'gpu broker unavailable' '(libcuda\.so\.1|libnvidia-encode\.so\.1|device)' 'desktops encode in software' ||
  fail "no 'gpu broker unavailable: …; desktops encode in software' line naming the driver or the device: $(grep -i 'gpu broker' "$SALSA_STATE/stderr" | head -n 5)"
no_broker() { [[ -z $(brokers) ]]; }
wait_for 5 no_broker || fail "a 'salsa broker' is still running: $(brokers | paste -sd' ')"
hold_desktop D dev-vnc 8000 --egress v
wait_for 5 encode_of "$D_SID" || fail "the desktop $D_SID has no 'salsa encode' of its own"
flowing() { stats_at d "$D_SID" && enc d '.frames > 0'; }
wait_for 10 flowing || fail "the desktop got no access unit: $(jq -c .video.encode "$W/d.json" | head -c 600)"
enc d '.encoder.kind == "process" and .color == "bt709-full"' ||
  fail "the desktop's encoder stats: $(jq -c .video.encode "$W/d.json" | head -c 600)"
probe_done D 30 || fail "the desktop probe didn't end"
jq -e '.closed == "client_closed" and .egress == "v" and .color == "bt709-full"' "$W/D.json" >/dev/null ||
  fail "the desktop probe's outcome: $(head -c 600 "$W/D.json")"
echo ok

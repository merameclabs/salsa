#!/usr/bin/env bash
# Gate 47's measure: opens and resumes over WebSocket, on the reference machine, with
# every CPU kept awake (tools/keep-awake). Release builds; salsa serve --dev; targets behind
# `testenv wsproxy` in front of websocat --binary (the test sshd) and websockify (a 1024x768 vnc
# testenv). Each sample is one MCP call's time as desk.py measures it (`ms`).
# - ssh_open_ms: 20 session_open calls on ssh-ws, each a new open_key, closed after.
# - exec_warm_ms: 50 shell_run of `true` (login false) on one open ssh-ws session.
# - vnc_open_ms: 12 session_open calls on vnc-ws, closed after.
# - resume_vnc_ms: 10 observe calls on a vnc-ws session suspended after its 1 s idle_ttl_ms, each
#   after its `suspending it` line.
# - resume_ssh_ms: 10 shell_run calls on an ssh-ws session suspended the same way.
# Prints {"ssh_open_ms", "exec_warm_ms", "vnc_open_ms", "resume_vnc_ms", "resume_ssh_ms": {"p50",
# "p95", "n"}, "samples"} on stdout; everything else goes to files or stderr.
set -euo pipefail
source "$REPO_ROOT/checks/47-ephemeral-targets-rfb-ssh-over/lib.sh"
trap 'let_sleep; cleanup47' EXIT

sshd_start
vnc_start V
websockify_start WV "$V_PORT"
websocat_start WS "$SSHD_PORT"
wsproxy_start PV --to "127.0.0.1:$WV_PORT"
wsproxy_start PS --to "127.0.0.1:$WS_PORT"
sshd_allow ssh-ws
toml=$(
  printf '[[target]]\nname = "vnc-ws"\nkind = "vnc"\nurl = "wss://127.0.0.1:%s/websockify"\ncert_sha256 = "%s"\n\n' "$PV_PORT" "$PV_PIN"
  printf '[[target]]\nname = "ssh-ws"\nkind = "ssh"\nurl = "wss://127.0.0.1:%s/"\nuser = "%s"\nhost_key_sha256 = "%s"\ncert_sha256 = "%s"\n\n' \
    "$PS_PORT" "$SSHD_USER" "$SSHD_HOSTKEY" "$PS_PIN"
)
ws_env "$toml"
keep_awake
j() { jq -cn "$@"; }
ms() { jq -er .ms "$W/$1.json"; }
for f in ssh_open exec_warm vnc_open resume_vnc resume_ssh; do : >"$W/$f"; done

# Warm up: one of each, not counted.
call w1 session_open '{"target": "ssh-ws", "open_key": "warm-ssh"}'
ok w1
call w2 session_open '{"target": "vnc-ws", "open_key": "warm-vnc"}'
ok w2
for n in w1 w2; do call "$n-c" session_close "$(j --arg h "$(jq -r .sc.handle "$W/$n.json")" '{handle: $h}')"; done

for ((i = 1; i <= 20; i++)); do
  call so session_open "$(j --arg k "p-ssh-$i" '{target: "ssh-ws", open_key: $k}')"
  ok so
  ms so >>"$W/ssh_open"
  call sc session_close "$(j --arg h "$(jq -r .sc.handle "$W/so.json")" '{handle: $h}')"
done

call eo session_open '{"target": "ssh-ws", "open_key": "p-exec"}'
ok eo
HE=$(jq -er .sc.handle "$W/eo.json")
for ((i = 1; i <= 50; i++)); do
  call ex shell_run "$(j --arg h "$HE" '{handle: $h, cmd: "true", login: false}')"
  ok ex
  ms ex >>"$W/exec_warm"
done

for ((i = 1; i <= 12; i++)); do
  call vo session_open "$(j --arg k "p-vnc-$i" '{target: "vnc-ws", open_key: $k}')"
  ok vo
  ms vo >>"$W/vnc_open"
  call vc session_close "$(j --arg h "$(jq -r .sc.handle "$W/vo.json")" '{handle: $h}')"
done

call rv session_open '{"target": "vnc-ws", "open_key": "p-rv", "idle_ttl_ms": 1000}'
ok rv
HV=$(jq -er .sc.handle "$W/rv.json")
call rs session_open '{"target": "ssh-ws", "open_key": "p-rs", "idle_ttl_ms": 1000}'
ok rs
HS=$(jq -er .sc.handle "$W/rs.json")
for ((i = 1; i <= 10; i++)); do
  wait_for 20 suspended "$HV" "$i" || fail "$HV didn't suspend ($i)"
  call ov observe "$(j --arg h "$HV" '{handle: $h}')"
  ok ov
  jq -e '.sc.resumed == true' "$W/ov.json" >/dev/null || fail "observe $i on the suspended desktop didn't resume it"
  ms ov >>"$W/resume_vnc"
  wait_for 20 suspended "$HS" "$i" || fail "$HS didn't suspend ($i)"
  call os shell_run "$(j --arg h "$HS" '{handle: $h, cmd: "true", login: false}')"
  ok os
  jq -e '.sc.resumed == true' "$W/os.json" >/dev/null || fail "shell_run $i on the suspended ssh session didn't resume it"
  ms os >>"$W/resume_ssh"
done
let_sleep

python3 -I - "$W" <<'EOF'
import json, math, pathlib, sys
w = pathlib.Path(sys.argv[1])
out = {}
for name in ["ssh_open", "exec_warm", "vnc_open", "resume_vnc", "resume_ssh"]:
    xs = sorted(float(x) for x in (w / name).read_text().split())
    def q(p):
        return xs[min(len(xs) - 1, max(0, math.ceil(p * len(xs)) - 1))]
    out[name + "_ms"] = {"p50": q(0.5), "p95": q(0.95), "n": len(xs)}
out["samples"] = min(v["n"] for v in out.values())
print(json.dumps(out))
EOF

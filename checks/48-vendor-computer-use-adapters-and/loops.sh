#!/usr/bin/env bash
# shellcheck disable=SC2154  # NAME_PORT, NAME_LOG and the like come from the helpers' printf -v
# Gate 48: each vendor's example loop, replayed by the fake vendor (vendor.py) through the vendor's
# pinned SDK, against `salsa serve --dev` and gate 30's fake desktop (1920x1080; the examples' image
# profile is 1366x768). loops.py reads the fake vendor's log (what the SDK sent), the example's
# --json output and the desktop's input log.
#
#   loops.sh claude    the toolset transcript, then the computer_20251124 one
#   loops.sh lease     the session paused before the turn's answer, then handed back
#   loops.sh openai    shell through SalsaMCPServer (session_open, shell_run on dev-ssh), then a
#                      computer_call
#   loops.sh gemini    two norm1000 calls in one step
#   loops.sh confirm   an OpenAI safety check and a Gemini require_confirmation, each confirmed
#                      and then declined through the contract's approval_decide
#                      (POST /api/v1/me/approvals/{id}, as --dev's browser), and then confirmed
#                      while the session is paused, and handed back (the act never ran,
#                      so no check is acknowledged)
set -euo pipefail
source "$REPO_ROOT/checks/48-vendor-computer-use-adapters-and/lib.sh"
trap cleanup48 EXIT

MODE=${1:?usage: loops.sh claude|lease|openai|gemini|confirm}
export ANTHROPIC_API_KEY=replay OPENAI_API_KEY=replay GEMINI_API_KEY=replay
# The screenshots' size: the examples' 1366x768 profile fits the 1920x1080 screen, keeping its
# aspect, as 1365x768 (salsa_ipc::frame::fit).
GEOM=(--screen 1920x1080 --image 1365x768)

desktop_env() {
  fake_start fake
  desk_env "$(fake_toml fake "$fake_PORT")"
}

run_ok() { # NAME
  [[ $RC == 0 ]] || fail "the example $1 exited $RC; stdout: $(tail -c 800 "$W/$1.out"); stderr: $(tail -c 800 "$W/$1.err")"
}

case $MODE in
  claude)
    desktop_env
    for tx in claude-toolset claude-20251124; do
      name=${tx//-/_}
      vendor_start "v_$name" "$TX/$tx.json"
      mark=$(events_mark fake)
      tool=computer_toolset_20260801
      if [[ $tx == claude-20251124 ]]; then tool=computer_20251124; fi
      example "$name" claude_desktop.py --target fake --tool "$tool" \
        --vendor-url "http://127.0.0.1:$(cat "$W/v_$name.vport")" "Type salsa in the window"
      run_ok "$name"
      loops_py "$tx" --vlog "$W/v_$name.vlog" --out "$W/$name.out" --events "$fake_EVENTS" --from "$mark" "${GEOM[@]}"
    done
    ;;

  lease)
    desktop_env
    vendor_start v "$TX/claude-lease.json" --hold "0:$W/go"
    mark=$(events_mark fake)
    example_bg ex claude_desktop.py --target fake --vendor-url "http://127.0.0.1:$v_PORT" "Type salsa in the window"
    H=$(out_line ex '.opened' | jq -r .opened)
    lease paused "$H" pause
    [[ $HTTP_STATUS == 200 ]] || fail "pause $H: HTTP $HTTP_STATUS: $(head -c 300 "$RESP")"
    touch "$W/go"
    out_line ex '.waiting == "lease" and .code == "paused"' >/dev/null
    held=$(events_mark fake)
    lease back "$H" hand_back
    [[ $HTTP_STATUS == 200 ]] || fail "hand_back $H: HTTP $HTTP_STATUS: $(head -c 300 "$RESP")"
    example_wait ex
    run_ok ex
    loops_py lease --vlog "$v_LOG" --out "$W/ex.out" --events "$fake_EVENTS" --from "$mark" --held "$held" "${GEOM[@]}"
    ;;

  openai)
    sshd_start
    fake_start fake
    # $(…) drops target_toml's closing blank line, so the two tables are joined with one.
    ws_env "$(target_toml dev-ssh "$SSHD_PORT" "$SSHD_HOSTKEY")"$'\n\n'"$(fake_toml fake "$fake_PORT")"
    vendor_start v "$TX/openai-mcp.json"
    mark=$(events_mark fake)
    example ex openai_desktop.py --target fake --model gpt-replay --vendor-url "http://127.0.0.1:$v_PORT/v1" \
      "Run echo salsa-mcp on dev-ssh, then type salsa in the window"
    run_ok ex
    loops_py openai --vlog "$v_LOG" --out "$W/ex.out" --events "$fake_EVENTS" --from "$mark" "${GEOM[@]}"
    ;;

  gemini)
    desktop_env
    vendor_start v "$TX/gemini.json"
    mark=$(events_mark fake)
    example ex gemini_desktop.py --target fake --vendor-url "http://127.0.0.1:$v_PORT" "Type salsa in the window"
    run_ok ex
    loops_py gemini --vlog "$v_LOG" --out "$W/ex.out" --events "$fake_EVENTS" --from "$mark" "${GEOM[@]}"
    ;;

  confirm)
    desktop_env
    for vendor in openai gemini; do
      for decision in confirm decline paused; do
        name="${vendor}_$decision"
        vendor_start "v_$name" "$TX/$vendor-safety.json"
        vport=$(cat "$W/v_$name.vport")
        mark=$(events_mark fake)
        if [[ $vendor == openai ]]; then
          example_bg "$name" openai_desktop.py --target fake --model gpt-replay \
            --vendor-url "http://127.0.0.1:$vport/v1" "Type salsa in the window"
        else
          example_bg "$name" gemini_desktop.py --target fake --vendor-url "http://127.0.0.1:$vport" \
            "Type salsa in the window"
        fi
        AP=$(out_line "$name" '.waiting == "approval"' | jq -r .id)
        held=$(events_mark fake)
        if [[ $decision == paused ]]; then
          H=$(out_line "$name" '.opened' | jq -r .opened)
          lease paused "$H" pause
          [[ $HTTP_STATUS == 200 ]] || fail "pause $H: HTTP $HTTP_STATUS: $(head -c 300 "$RESP")"
        fi
        verdict=$decision
        if [[ $decision == paused ]]; then verdict=confirm; fi
        page POST "/api/v1/me/approvals/$AP" "$(jq -nc --arg d "$verdict" '{decision: $d}')"
        [[ $HTTP_STATUS == 200 ]] || fail "$verdict $AP: HTTP $HTTP_STATUS: $(head -c 300 "$RESP")"
        if [[ $decision == paused ]]; then
          out_line "$name" '.waiting == "lease" and .code == "paused"' >/dev/null
          lease back "$H" hand_back
          [[ $HTTP_STATUS == 200 ]] || fail "hand_back $H: HTTP $HTTP_STATUS: $(head -c 300 "$RESP")"
        fi
        example_wait "$name"
        if [[ $decision == confirm || ($decision == paused && $vendor == gemini) ]]; then
          run_ok "$name"
        else
          [[ $RC == 1 ]] || fail "the $decision example $name exited $RC, want 1: $(tail -c 600 "$W/$name.err")"
        fi
        loops_py "$vendor-$decision" --vlog "$W/v_$name.vlog" --out "$W/$name.out" --events "$fake_EVENTS" \
          --from "$mark" --held "$held" "${GEOM[@]}"
      done
    done
    ;;

  *) fail "unknown mode $MODE" ;;
esac
echo "ok: loops $MODE"

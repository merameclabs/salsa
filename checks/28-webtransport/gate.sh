#!/usr/bin/env bash
# Gate 28: WebTransport and transport tuning. Run with `just gate`. Line types:
# tools/checks/gatelib.sh.
# - Gate 00 builds the release binaries and runs every Rust, web and e2e test, the new ones included
#   (the e2e suite three times, now under the page's race).
# - This gate adds required-test lists, and black-box checks of the QUIC endpoint from outside
#   (its socket, its certificate read with openssl, the flag's three modes), of the ticketed
#   handshake over WebTransport, and of terminals and desktops over it, with the dev client.
# - Its measures are the dev client over WebTransport beside gate 00's, 02's and 12's limits for
#   WSS; the race and the fallback's cost in Chromium; and both transports on a link emulated with
#   netem.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# Required tests exist as real tests that aren't ignored or skipped. They run in gate 00's
# rust.test, web.unit and e2e checks; these lines stop them from being deleted, renamed or ignored.
check tests.required -- bash "$C0/require-rust-tests.sh" wt_certificate_is_short_lived_and_rotates \
  wt_session_requests_are_checked wt_handshake_binds_the_transport wt_frames_ride_their_streams \
  wt_bulk_stream_does_not_block_the_main_stream wt_close_codes_cross wt_resume_crosses_transports \
  wt_dev_latency_delays_what_the_server_sends startup_line_has_the_documented_shape
check web.unit-required -- bash "$C/web-unit-required.sh"
check e2e.required -- bash "$C/e2e-required.sh"

# Black-box behaviour.
check wt.deps -- bash "$C/deps.sh"
check wt.endpoint -- bash "$C/endpoint.sh"
check wt.handshake -- bash "$C/handshake.sh"
check wt.sessions -- bash "$C/sessions.sh"

# Performance on the reference machine. The dev client over WebTransport, held to the limits WSS
# has.
measure wt --timeout 600 -- bash "$C/perf.sh"
metric wt wt_ping_p50 .ping_ms.p50 le 2.0 ms "T1: gateway-added p50 < 0.5 ms (lab rig); gate 00's hello_rtt_p50 limit for WSS"
metric wt wt_ping_p95 .ping_ms.p95 le 5.0 ms "T1: gateway-added p99 < 2 ms (lab rig); gate 00's hello_rtt_p95 limit for WSS"
metric wt wt_connect_p50 .connect_ms.p50 le 20 ms "T4: SSH < 0.5 s on a LAN; every open pays it. WSS's limit is 10 (gate 12); QUIC adds a handshake. Expected under 10"
metric wt wt_connect_p95 .connect_ms.p95 le 40 ms "T4, as above"
metric wt wt_echo_p50 .echo_ms.p50 le 3.0 ms "T3: RTT + 2 ms; gate 02's echo_p50 limit for WSS"
metric wt wt_echo_p95 .echo_ms.p95 le 6.0 ms "T3; gate 02's echo_p95 limit for WSS"
metric wt wt_ctrl_c_p95 .ctrl_c_ms.p95 le 1000 ms "Ctrl-C works under floods; gate 02's limit for WSS"

# The race in Chromium: 20 opens under it, 10 forced to each transport, and 10 where UDP is dropped.
measure browser --timeout 600 -- bash "$C/browser-perf.sh"
metric browser race_webtransport .race.webtransport ge 20 opens "D5: WebTransport where it works: of 20 opens under the race. Its handshake takes about 15 ms against the race's 250"
metric browser wt_browser_open_p50 .open_ms.webtransport.p50 le 300 ms "T4: SSH < 0.5 s on a LAN; gate 01's open_p50 limit"
metric browser fallback_added_min .fallback_added_ms ge 200 ms "transport.md §3: WSS starts 250 ms after WebTransport, not before. Expected 250"
metric browser fallback_added_max .fallback_added_ms le 450 ms "transport.md §3: a dropped UDP path costs the 250 ms and little more. Expected 250"

# Both transports on a 40 ms link that loses one packet in a hundred (netem, in a namespace).
measure lossy --timeout 300 -- bash "$C/lossy.sh"
metric lossy lossy_wt_ping_p50 .webtransport.p50 le 60 ms "S3: WebTransport against WSS on an emulated link (its matrix is gate 42's). Expected 42"
metric lossy lossy_wss_ping_p50 .wss.p50 le 60 ms "S3, as above. Expected 42"

#!/usr/bin/env bash
# Gate 40: Kerberos-first RDP credentials. Run with `just gate`. Line types:
# tools/checks/gatelib.sh.
# - Gate 00 builds the release binaries and runs every Rust, web and e2e test, the new ones
#   included (the e2e suite three times).
# - This gate adds required-test lists, Kerberos's crates and the dev shell's realm (MIT's KDC and
#   FreeRDP's acceptor, each with its stand-in patch), and black-box checks with the
#   CLI and the dev client: the login fields, Kerberos through the KDC proxy and over TCP, no
#   fallback to NTLM, the failures, Restricted Admin, agents, the probe's refusal, and the person's
#   own account.
# - Its measure times a Kerberos login through the KDC proxy (T4).
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# Required tests exist as real tests that aren't ignored or skipped. They run in gate 00's
# rust.test and e2e checks; these lines stop them from being deleted, renamed or ignored.
check tests.required -- bash "$C0/require-rust-tests.sh" \
  rdp_targets_log_in_with_kerberos_unless_they_opt_in_to_ntlm \
  rdp_kerberos_targets_need_a_realm_a_kdc_and_a_dns_name \
  rdp_prompt_targets_take_no_user_or_password_ref \
  rdp_logon_defaults_to_restricted_admin_for_vaulted_kerberos_and_delegate_otherwise \
  schema_12_reads_earlier_rdp_targets_as_ntlm_vault_delegate \
  dialer_dials_a_targets_kdc_within_policy_and_pins_it \
  dialer_refuses_a_kdc_dial_for_a_target_that_names_none \
  rdp_prompt_targets_open_without_the_vault_and_refuse_agents \
  session_opened_records_the_account_an_rdp_session_logged_in_as \
  rdp_config_carries_no_password \
  rdp_kerberos_negotiates_kerberos_alone_with_the_targets_kdc_and_spn \
  rdp_restricted_admin_asks_in_the_x224_request_and_sends_no_password \
  rdp_restricted_admin_fails_closed_when_the_host_does_not_offer_it \
  kdc_client_sends_only_to_the_targets_kdc_and_bounds_each_exchange \
  kdc_client_posts_kdc_proxy_messages_to_a_pinned_proxy \
  rdp_login_failures_map_to_their_codes \
  rdp_sign_in_prompt_asks_for_user_and_password_and_checks_the_realm \
  rdp_credentials_are_zeroized_after_credssp_and_never_printed \
  kdc_proxy_relays_a_kerberos_message_and_its_answer
check e2e.required -- bash "$C/e2e-required.sh"

# Kerberos's crate (sspi, through ironrdp-connector), and the dev shell's realm: the two stand-in
# patches, SALSA_KDC_BIN and the patched shadow server.
check krb.deps -- bash "$C/deps.sh"

# Black-box behaviour.
check krb.targets -- bash "$C/targets.sh"
check krb.login -- bash "$C/login.sh"
check krb.prompt -- bash "$C/prompt.sh"

# Performance on the reference machine: a Kerberos login through the KDC proxy, every CPU kept
# awake.
measure krb --timeout 900 -- bash "$C/krb-perf.sh"
metric krb krb_first_frame_p50 .first_frame_ms.p50 le 400 ms "T4: RDP with Kerberos NLA < 1.5 s (LAN, p50). From Open to the first frame through the KDC proxy. Expected about 100-200: gate 26's NTLM first frame, about 70 ms (its rdp_first_frame_p50 measures 66-79), plus three KDC exchanges through the dialer, each a TLS handshake to the proxy and its hop to the KDC"
metric krb krb_first_frame_p95 .first_frame_ms.p95 le 800 ms "T4, as above"
metric krb krb_credssp_p50 .credssp_ms.p50 le 200 ms "T4's share: from the TLS handshake's end to CredSSP's end, the KDC exchanges included. Expected about 30-100: three KDC exchanges through the proxy and CredSSP's round trips (80-100 ms was a whole connection in a debug build)"
metric krb krb_samples .samples ge 20 count "Kerberos opens timed, the first two left out"

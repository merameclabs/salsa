#!/usr/bin/env bash
# Gate 15: Keyboard-interactive and vaulted credentials. Run with `just gate`.
# - Gate 00 builds the release binaries and runs every Rust, web and e2e test, this gate's included.
# - This gate adds:
#   - required-test lists and the SWP vectors;
#   - black-box checks of the vault and `salsa secret`, sudo secrets from the vault, vaulted
#     passwords and keyboard-interactive prompts on a russh test server (`salsa-dev testenv
#     authsshd`), and where secrets may appear;
#   - open-time limits for prompted and password logins.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# Required tests exist as real tests that aren't ignored. They run in gate 00's rust.test and e2e
# checks; these lines stop them from being deleted, renamed or ignored. The last ten are earlier
# gates' tests that the vault and prompts changed.
check tests.required -- bash "$C0/require-rust-tests.sh" file_secret_store_keeps_secrets \
  keys_service_releases_bound_secrets auth_answer_debug_hides_answers auth_chain_tries_each_method_once \
  prompts_are_sanitized_and_bounded auth_answers_reach_only_the_open_prompt sessions_take_secrets_from_the_vault \
  authsshd_follows_its_accounts keyboard_interactive_prompts_reach_the_controller \
  vaulted_password_logs_in_after_the_certificate \
  config_sudo_and_secrets secrets_stay_out_of_debug_output api_validates_sudo_fields \
  sudo_script_builds_the_command_line config_rejects_unknown_keys config_ssh_table \
  keys_service_answers_over_its_channel inventory_validates_targets inventory_provisions_dev_targets \
  store_creates_and_migrates_schema
check e2e.required -- bash "$C/e2e-required.sh"

# New protocol messages have golden vectors: at least 6 more valid and 14 more invalid.
check swp.vectors -- bash "$C0/vectors-cover.sh" --min-total 176 --min-invalid 90 0:AuthPrompt 0:AuthAnswer

# Black-box behaviour, from the scripts beside this file.
check vault.store -- bash "$C/vault.sh"
check vault.sudo -- bash "$C/sudo.sh"
check auth.password -- bash "$C/password.sh"
check auth.prompts -- bash "$C/prompts.sh"
check secrets.hygiene -- bash "$C/hygiene.sh"

# Performance on the reference machine: opens that need more than the certificate.
measure auth --timeout 600 -- bash "$C/perf.sh"
metric auth kbd_open_p50 .kbd_open_ms.p50 le 150 ms "T4: SSH open < 0.5 s on a LAN; one prompt answered at once, after the certificate's refusal (expected about 50 ms)"
metric auth password_open_p50 .password_open_ms.p50 le 150 ms "T4: SSH open < 0.5 s on a LAN; the vault read, the certificate's refusal, then the password (expected about 45 ms)"

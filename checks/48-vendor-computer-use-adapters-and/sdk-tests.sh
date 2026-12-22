#!/usr/bin/env bash
# Gate 48: pytest over sdk/python/tests passes with nothing
# skipped, xfailed or erroring, and every required test ran and passed. A parametrized test counts
# by its base name.
set -euo pipefail
source "$REPO_ROOT/checks/00-walking-skeleton/lib.sh"
W=$(mktemp -d "${GATE_TMP:-/tmp}/phase48-pytest.XXXXXX")
trap 'rm -rf "$W"' EXIT

REQUIRED=(
  test_agent_file_is_found_as_salsa_exec_finds_it test_dpop_proofs_follow_rfc_9449
  test_tokens_are_reused_and_renewed test_errors_carry_code_retryable_and_retry_after
  test_the_generated_client_covers_every_operation test_rest_reports_resumed
  test_rest_waits_for_the_lease_and_asks_for_a_person
  test_mcp_requests_carry_the_protocol_headers_and_meta test_acts_carry_the_step_and_call_id
  test_held_acts_wait_for_a_decision_and_run_once test_stale_acts_return_the_new_screen
  test_a_take_over_waits_for_the_hand_back test_long_turns_split_within_the_act_limits
  test_vendor_key_names_map_to_salsa_keys
  test_claude_params_for_both_tool_shapes test_claude_turn_is_one_act
  test_claude_members_map_to_salsa_actions test_claude_results_echo_toolset_name_and_halt
  test_claude_images_fit_the_model_limits test_claude_history_is_never_pruned
  test_claude_transcripts_replay_through_the_sdk
  test_openai_computer_flushes_one_act_per_call test_openai_safety_checks_hold_the_act
  test_openai_mcp_server_serves_shell_and_files test_openai_transcripts_replay_through_the_agents_sdk
  test_gemini_tool_is_the_desktop_environment test_gemini_calls_map_to_norm1000_actions
  test_gemini_safety_decisions_hold_the_act test_gemini_results_carry_the_screen
  test_gemini_transcripts_replay_through_the_genai_sdk
)

cd "$REPO_ROOT/sdk/python"
# Each test file is a pytest of its own, side by side: most of one run is importing the three
# vendors' SDKs, which one file each needs, and a run of them all one after another took longer
# than a check that runs at every merge may (11 s). The files are those pytest collects under
# tests/ (its python_files: test_*.py and *_test.py), and every test still runs once.
mapfile -t FILES < <(find tests -name __pycache__ -prune -o -type f \( -name 'test_*.py' -o -name '*_test.py' \) -print | sort)
[[ ${#FILES[@]} -gt 0 ]] || fail "no test files under sdk/python/tests"
pids=()
for i in "${!FILES[@]}"; do
  # No retries, no plugins from the environment; xfail strict, so an unexpected pass fails too.
  PYTEST_DISABLE_PLUGIN_AUTOLOAD=1 python3 -m pytest -q -p no:cacheprovider -o xfail_strict=true \
    --junitxml="$W/junit.$i.xml" "${FILES[$i]}" >"$W/pytest.$i.out" 2>&1 &
  pids+=($!)
done
failed=()
for i in "${!FILES[@]}"; do
  rc=0
  wait "${pids[$i]}" || rc=$?
  if [[ $rc != 0 ]]; then
    tail -n 30 "$W/pytest.$i.out"
    failed+=("${FILES[$i]}: pytest exited $rc")
  else
    tail -n 1 "$W/pytest.$i.out" | sed "s|^|${FILES[$i]}: |"
  fi
done
[[ ${#failed[@]} == 0 ]] || fail "${failed[*]}"
python3 -I - "${#FILES[@]}" "$W" "${REQUIRED[@]}" <<'PY'
import sys
import xml.etree.ElementTree as ET

files, where = int(sys.argv[1]), sys.argv[2]
cases = [c for i in range(files) for c in ET.parse(f"{where}/junit.{i}.xml").getroot().iter("testcase")]
passed, bad = set(), []
for c in cases:
    name = c.get("name", "").split("[", 1)[0]
    kinds = [child.tag for child in c if child.tag in ("skipped", "failure", "error")]
    if kinds:
        bad.append(f"{c.get('classname')}::{c.get('name')}: {', '.join(kinds)}")
    else:
        passed.add(name)
missing = [n for n in sys.argv[3:] if n not in passed]
for b in bad:
    print(f"FAIL: {b}")
for m in missing:
    print(f"FAIL: the required test {m} didn't run and pass")
if bad or missing:
    sys.exit(1)
print(f"ok: {len(passed)} tests passed in {files} files, none skipped; the {len(sys.argv) - 3} required ones among them")
PY

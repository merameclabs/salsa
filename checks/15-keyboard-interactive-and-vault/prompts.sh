#!/usr/bin/env bash
# Gate 15: keyboard-interactive through SWP, black-box, with `salsa-dev probe term` and `salsa-dev
# testenv authsshd`, under `[ssh] prompt_timeout_s = 5`.
# - A round's name, instruction, prompts and echo flags reach the opener exactly; the answers open
#   the session; the authsshd saw the certificate first; the relay's log lines.
# - Two rounds, with an empty round between them that the adapter answers itself.
# - The certificate accepted in part, then a prompt.
# - A wrong answer: auth_failed. No answer: auth_timeout 5–8 s after the prompt, and the authsshd
#   sees the disconnect. A wrong count: no_prompt, then auth_timeout.
# - The opener drops at the prompt: the authsshd sees the disconnect, and no adapter is left.
# - 9 prompts: auth_failed, nothing relayed. Control characters removed.
# - Agent sessions: 502 auth_failed naming keyboard-interactive, salsa exec exits 125, and the
#   authsshd saw no keyboard-interactive attempt.
# - No answer in any log.
set -euo pipefail
source "$REPO_ROOT/checks/15-keyboard-interactive-and-vault/lib.sh"
trap cleanup14 EXIT

for v in code pin a1 a2 wrong; do new_value "$W/$v" 12; done
IFS= read -r CODE <"$W/code"
IFS= read -r PIN <"$W/pin"
IFS= read -r A1 <"$W/a1"
IFS= read -r A2 <"$W/a2"
IFS= read -r WRONG <"$W/wrong"
jq -n --rawfile code "$W/code" --rawfile pin "$W/pin" --rawfile a1 "$W/a1" --rawfile a2 "$W/a2" '
  def v: rtrimstr("\n");
  {accounts: [
    {user: "otp", methods: ["keyboard-interactive"],
     rounds: [{name: "Salsa test", instruction: "Line one\nLine two", prompts: [
       {prompt: "Verification code: ", echo: true, answer: ($code | v)},
       {prompt: "PIN: ", echo: false, answer: ($pin | v)}]}]},
    {user: "two", methods: ["keyboard-interactive"],
     rounds: [{prompts: [{prompt: "First: ", echo: false, answer: ($a1 | v)}]},
              {prompts: []},
              {prompts: [{prompt: "Second: ", echo: false, answer: ($a2 | v)}]}]},
    {user: "mfa", methods: ["publickey", "keyboard-interactive"],
     rounds: [{prompts: [{prompt: "One-time code: ", echo: false, answer: ($code | v)}]}]},
    {user: "big", methods: ["keyboard-interactive"],
     rounds: [{prompts: [range(9) | {prompt: "Q\(.): ", echo: false, answer: "a"}]}]},
    {user: "ctl", methods: ["keyboard-interactive"],
     rounds: [{name: "Na\u0007me\nX", instruction: "Line\u001b[31m\u0085 one\nTab\there\u007f",
               prompts: [{prompt: "Co\u0000de\u009b\n: ", echo: false, answer: ($code | v)}]}]}
  ]}' >"$W/accounts.json"
auth_up K "$W/accounts.json"
{
  printf '[ssh]\nprompt_timeout_s = 5\n\n'
  atable kbd-otp K otp
  atable kbd-two K two
  atable kbd-mfa K mfa
  atable kbd-big K big
  atable kbd-ctl K ctl
} >"$W/dev.toml"
devserve "$W/dev" "$W/dev.toml"
auth_trust K "$STATE"
auth_allow K kbd-mfa/mfa

# The events authsshd K saw on its newest connection, as [["method", "result"], …].
last_auth() {
  local c
  c=$(conns K)
  auth_lines K "select(.event == \"auth\" and .conn == $c) | [.method, .result]" | jq -sc .
}

# One round, answered: the opener sees it exactly, and the session opens.
mark
answers "$W/otp.ans" "$CODE,$PIN"
pt otp --target kbd-otp --answers "$W/otp.ans" --prompts-out "$W/otp.trace"
want_pt otp 0
jq -e '.exit_status == 0' "$W/otp.out" >/dev/null || fail "kbd-otp's session: $(cat "$W/otp.out")"
[[ $(trace otp '.type' | jq -sc .) == '["AuthPrompt","AuthAnswer","Opened"]' ]] ||
  fail "kbd-otp's control messages: $(trace otp)"
trace otp 'select(.type == "AuthPrompt")' | jq -e '.round == 1 and .name == "Salsa test"
    and .instruction == "Line one\nLine two" and .prompts == ["Verification code: ", "PIN: "]
    and .echo == [true, false]' >/dev/null || fail "kbd-otp's AuthPrompt: $(trace otp 'select(.type == "AuthPrompt")')"
trace otp 'select(.type == "AuthAnswer")' | jq -e '.round == 1 and .answers == 2' >/dev/null ||
  fail "the probe's AuthAnswer: $(trace otp 'select(.type == "AuthAnswer")')"
[[ $(last_auth) == '[["publickey","refused"],["keyboard-interactive","prompted"],["keyboard-interactive","accepted"]]' ]] ||
  fail "authsshd saw $(last_auth) for kbd-otp"
since_has 'auth prompt relayed' 'round="?1"?( |$)' 'prompts="?2"?( |$)' 'echo="?10"?( |$)' ||
  fail "no 'auth prompt relayed' line with round 1, prompts 2 and echo 10"
since_has 'auth answer relayed' 'round="?1"?( |$)' 'answers="?2"?( |$)' ||
  fail "no 'auth answer relayed' line with round 1 and answers 2"
since_has 'auth method' 'method="?keyboard-interactive"?( |$)' 'result="?success"?( |$)' ||
  fail "no 'auth method' line for keyboard-interactive's success"

# Two rounds, and an empty one between them that the adapter answers itself.
answers "$W/two.ans" "$A1" "$A2"
pt two --target kbd-two --answers "$W/two.ans" --prompts-out "$W/two.trace"
want_pt two 0
[[ $(trace two 'select(.type == "AuthPrompt") | [.round, .prompts]' | jq -sc .) == '[[1,["First: "]],[2,["Second: "]]]' ]] ||
  fail "kbd-two's rounds: $(trace two)"
[[ $(last_auth) == '[["publickey","refused"],["keyboard-interactive","prompted"],["keyboard-interactive","prompted"],["keyboard-interactive","prompted"],["keyboard-interactive","accepted"]]' ]] ||
  fail "authsshd saw $(last_auth) for kbd-two: three rounds, the empty one answered by the adapter"

# The certificate accepted in part, then a prompt.
mark
answers "$W/mfa.ans" "$CODE"
pt mfa --target kbd-mfa --answers "$W/mfa.ans" --prompts-out "$W/mfa.trace"
want_pt mfa 0
[[ $(last_auth) == '[["publickey","partial"],["keyboard-interactive","prompted"],["keyboard-interactive","accepted"]]' ]] ||
  fail "authsshd saw $(last_auth) for kbd-mfa"
auth_lines K "select(.event == \"auth\" and .conn == $(conns K) and .method == \"publickey\") | .key_id" |
  grep -q '^"user:dev/s:s-[0-9a-f]\{24\}"$' || fail "kbd-mfa's certificate has no user:dev/s:… key ID"
since_has 'auth method' 'method="?publickey"?( |$)' 'result="?partial"?( |$)' ||
  fail "no 'auth method' line for the certificate's partial success"

# A wrong answer.
answers "$W/wrong.ans" "$WRONG,$PIN"
pt wrong --target kbd-otp --answers "$W/wrong.ans" --expect-error auth_failed
want_pt wrong 0
[[ $(last_auth) == '[["publickey","refused"],["keyboard-interactive","prompted"],["keyboard-interactive","refused"]]' ]] ||
  fail "authsshd saw $(last_auth) for a wrong answer"

# No answer: auth_timeout, 5–8 s after the prompt, and the authsshd sees the disconnect.
mark
pt late --target kbd-otp --prompts-out "$W/late.trace" --expect-error auth_timeout
want_pt late 0
t_prompt=$(trace late 'select(.type == "AuthPrompt") | .t_ms')
t_error=$(trace late 'select(.type == "Error" and .code == "auth_timeout") | .t_ms')
[[ -n $t_prompt && -n $t_error ]] || fail "the late trace lacks the prompt or the auth_timeout: $(trace late)"
waited=$((t_error - t_prompt))
((waited >= 4500 && waited <= 8000)) || fail "auth_timeout came $waited ms after the prompt; want 5 s (4.5–8)"
late_conn=$(conns K)
gone() { [[ -n $(auth_lines K "select(.event == \"disconnect\" and .conn == $late_conn)") ]]; }
until_ok 3 gone || fail "the authsshd saw no disconnect after the timeout"
since_has 'auth prompt timed out' 'round="?1"?( |$)' 'timeout_s="?5"?( |$)' ||
  fail "no 'auth prompt timed out' line with round 1 and timeout_s 5"

# A wrong count: no_prompt, the prompt still outstanding, then auth_timeout.
answers "$W/count.ans" "$CODE"
pt count --target kbd-otp --answers "$W/count.ans" --prompts-out "$W/count.trace" --expect-error auth_timeout
want_pt count 0
[[ $(trace count '[.type, .code // null]' | jq -sc .) == '[["AuthPrompt",null],["AuthAnswer",null],["Error","no_prompt"],["Error","auth_timeout"]]' ]] ||
  fail "a wrong count of answers: $(trace count)"

# The opener drops at the prompt: the session ends, and its adapter with it.
pt drop --target kbd-otp --drop-at-prompt
want_pt drop 0
jq -e '.dropped_at_round == 1' "$W/drop.out" >/dev/null || fail "--drop-at-prompt printed $(cat "$W/drop.out")"
drop_conn=$(conns K)
dropped() { [[ -n $(auth_lines K "select(.event == \"disconnect\" and .conn == $drop_conn)") && $(n_adapters) == 0 ]]; }
until_ok 3 dropped || fail "3 s after the opener dropped, the authsshd's connection or an adapter is still there"

# Too many prompts: auth_failed, and nothing relayed.
mark
pt big --target kbd-big --prompts-out "$W/big.trace" --expect-error auth_failed
want_pt big 0
[[ -z $(trace big 'select(.type == "AuthPrompt")') ]] || fail "a round of 9 prompts was relayed"
until_ok 5 since_has "breaks Salsa's limits" || fail "no failure message about the limits"

# Control characters removed; the instruction keeps its newline and tab.
answers "$W/ctl.ans" "$CODE"
pt ctl --target kbd-ctl --answers "$W/ctl.ans" --prompts-out "$W/ctl.trace"
want_pt ctl 0
trace ctl 'select(.type == "AuthPrompt")' | jq -e '.name == "NameX" and .instruction == "Line[31m one\nTab\there"
    and .prompts == ["Code: "]' >/dev/null || fail "the sanitized prompt: $(trace ctl 'select(.type == "AuthPrompt")')"

# Agent sessions don't answer prompts.
before=$(conns K)
rest agent POST /sessions '{"target":"kbd-otp"}'
[[ $HTTP_STATUS == 502 ]] || fail "an agent session on kbd-otp: HTTP $HTTP_STATUS, want 502"
api_error agent auth_failed
jq -e '.error.message | contains("keyboard-interactive needs a person")' "$W/agent.body" >/dev/null ||
  fail "the agent's refusal: $(jq -r .error.message "$W/agent.body")"
(($(conns K) == before + 1)) || fail "the agent session made $(($(conns K) - before)) connections, want 1"
[[ $(last_auth) == '[["publickey","refused"]]' ]] || fail "an agent session tried $(last_auth); want only the certificate"
acli exec "$AF" exec kbd-otp -- true
want_rc exec 125
grep -q auth_failed "$W/exec.err" || fail "salsa exec kbd-otp: $(cat "$W/exec.err")"

# No answer anywhere: the server's log, the probe's output, the authsshd's logs.
salsa_stop || fail "salsa serve didn't stop cleanly"
no_values "$LOG_FILE" "$STATE/stdout" "$W"/*.out "$W"/*.err "$W"/*.trace "$W"/*.body "$(aj K auth_log)" "$(aj K log_file)"
echo ok

#!/usr/bin/env bash
# Gate 40: the person's own account, black-box, on the dev shell's realm, with `[ssh]
# prompt_timeout_s = 5`.
# - A prompt target asks one round, User (echoed) and Password (not), with its instruction; answered
#   `alice`, it opens as alice@SALSA.TEST with delegate; the audit's session.opened names the
#   account; the serve log relays the prompt and never holds the password.
# - `alice@salsa.test` opens as alice@SALSA.TEST. Another realm, a wrong password and no answer fail
#   (auth_failed, auth_failed, auth_timeout), the other realm before any request to the KDC.
# - An ntlm prompt target asks without a realm, and opens with the server's NTLM account.
# - Agents can't open a prompt target (REST: 400 invalid_request), and `salsa rdp probe` refuses it.
set -euo pipefail
source "$REPO_ROOT/checks/40-kerberos-first-rdp-credentials/lib.sh"
trap cleanup40 EXIT

new_pw ALICE
kdc_start K --account "alice=$W/ALICE.pw"
rdp_start A --kerberos "$K_OUT"
{
  printf '[ssh]\nprompt_timeout_s = 5\n\n'
  krb_rdp_toml ask "$A_PORT" "$A_CERT" 'credentials = "prompt"' 'realm = "SALSA.TEST"' "kdc = \"$K_PROXY\"" \
    "kdc_cert_sha256 = \"$K_PROXY_CERT\""
  krb_rdp_toml ask-ntlm "$A_PORT" "$A_CERT" 'credentials = "prompt"' 'auth = "ntlm"'
} >"$W/salsa.toml"
salsa_start --config "$W/salsa.toml"

answers() { # NAME USER PASSWORD: writes $W/NAME.answers, one round of two answers
  jq -n --arg u "$2" --arg p "$3" '[[$u, $p]]' >"$W/$1.answers"
}

# --- Opening with the person's account ----------------------------------------------------------------
answers alice alice "$ALICE_PW"
hold_desktop alice ask 2000 --answers "$W/alice.answers" --prompts-out "$W/alice.prompts"
ALICE_SID=$(sid_of alice)
dev_stats "$ALICE_SID" "$W/alice-stats.json"
jq -e '.login.mechanism == "kerberos" and .login.logon == "delegate" and .login.account == "alice@SALSA.TEST"' \
  "$W/alice-stats.json" >/dev/null || fail "ask's login: $(jq -c .login "$W/alice-stats.json")"
probe_done alice 15 || fail "ask's probe didn't end"
jq -e '.error == null and .frames >= 1' "$W/alice.json" >/dev/null || fail "ask didn't open: $(cat "$W/alice.json")"
jq -se '[.[] | select(.type == "AuthPrompt")] | length == 1 and .[0].round == 1
    and .[0].prompts == ["User", "Password"] and .[0].echo == [true, false]
    and .[0].instruction == "Your account for localhost (SALSA.TEST)"' "$W/alice.prompts" >/dev/null ||
  fail "ask's prompt: $(cat "$W/alice.prompts")"
log_has 'auth prompt relayed' || fail "the serve log has no 'auth prompt relayed'"
log_has 'rdp login' 'account="?alice@SALSA\.TEST' 'logon="?delegate' || fail "no 'rdp login' line for alice@SALSA.TEST"
for f in "$SALSA_STATE/stderr" "$SALSA_STATE/stdout" "$W/alice-stats.json" "$W/alice.prompts"; do
  if grep -qF -- "$ALICE_PW" "$f"; then fail "$f holds alice's password"; fi
done
cli audit audit list --json --limit 0 --state-dir "$SALSA_STATE"
want_rc audit 0
jq -e --arg s "$ALICE_SID" '[.entries[] | select(.action == "session.opened" and .subject == $s)] | length == 1
    and .[0].detail.ssh_user == "alice@SALSA.TEST" and .[0].detail.target == "ask"' "$W/audit.out" >/dev/null ||
  fail "session.opened for ask: $(jq -c --arg s "$ALICE_SID" '[.entries[] | select(.subject == $s)]' "$W/audit.out")"
answers upper alice@salsa.test "$ALICE_PW"
hold_desktop upper ask 1500 --answers "$W/upper.answers"
dev_stats "$(sid_of upper)" "$W/upper-stats.json"
jq -e '.login.account == "alice@SALSA.TEST"' "$W/upper-stats.json" >/dev/null ||
  fail "alice@salsa.test's account: $(jq -c .login "$W/upper-stats.json")"
probe_done upper 15 || fail "the second ask's probe didn't end"
echo "ok: a person signs in with their own account"

# --- Failures ----------------------------------------------------------------------------------------
refused_with() { # NAME TARGET CODE [ARGS...]
  local name=$1 target=$2 code=$3
  shift 3
  desktop "$name" "$target" --expect-error "$code" "$@"
  [[ $RC == 0 ]] || fail "$target ($name): the open didn't fail with $code: $(cat "$W/$name.json") $(tail -c 400 "$W/$name.err")"
  wait_for 5 no_session_left || fail "$target ($name): the refused session's processes are still running"
}
as_before=$(count_in "$K_LOG" 'AS_REQ')
answers other alice@OTHER.TEST "$ALICE_PW"
refused_with other ask auth_failed --answers "$W/other.answers"
[[ $(count_in "$K_LOG" 'AS_REQ') == "$as_before" ]] || fail "a user of another realm reached the KDC"
answers wrong alice "not-$ALICE_PW"
refused_with wrong ask auth_failed --answers "$W/wrong.answers"
t0=$(stamp)
refused_with silent ask auth_timeout
(($(ms_since "$t0") >= 4000)) || fail "the unanswered prompt failed after $(ms_since "$t0") ms, before its 5 s"
echo "ok: another realm, a wrong password, and no answer"

# --- An ntlm prompt target ------------------------------------------------------------------------------
answers sam "$A_USER" "$A_PASSWORD"
hold_desktop sam ask-ntlm 1500 --answers "$W/sam.answers" --prompts-out "$W/sam.prompts"
dev_stats "$(sid_of sam)" "$W/sam-stats.json"
jq -e --arg a "$A_USER" '.login.mechanism == "ntlm" and .login.logon == "delegate" and .login.account == $a' \
  "$W/sam-stats.json" >/dev/null || fail "ask-ntlm's login: $(jq -c .login "$W/sam-stats.json")"
jq -se '[.[] | select(.type == "AuthPrompt")] | .[0].instruction == "Your account for localhost"' "$W/sam.prompts" >/dev/null ||
  fail "ask-ntlm's prompt: $(cat "$W/sam.prompts")"
probe_done sam 15 || fail "ask-ntlm's probe didn't end"
echo "ok: an ntlm prompt target"

# --- Agents, and the probe ------------------------------------------------------------------------------
serve_env
api POST /sessions '{"target":"ask","open_key":"ask-agent"}'
expect 400 invalid_request false
jq -e '.error.message | contains("asks the person who opens it")' "$RESP" >/dev/null ||
  fail "an agent's open of ask: $(head -c 400 "$RESP")"
cli probe rdp probe ask --seconds 1 --out "$W/probe-out" --state-dir "$SALSA_STATE"
want_rc probe 1
grep -qF 'asks the person who opens it' "$W/probe.err" || fail "salsa rdp probe on a prompt target: $(cat "$W/probe.err")"
echo ok

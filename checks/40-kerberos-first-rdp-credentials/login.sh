#!/usr/bin/env bash
# Gate 40: Kerberos-first RDP logins, black-box, on the dev shell's realm: testenv kdc (MIT's KDC
# with its patch, and its KDC proxy) and testenv rdp --kerberos (the shadow server with the
# Kerberos patch, a keytab for TERMSRV/localhost, and its SAM file, so that it would also take
# NTLM).
# - Kerberos through the KDC proxy, with the default logon (restricted-admin): it opens; the dev
#   stats' login; the KDC's log has the TGT and the TERMSRV/localhost ticket; the proxy's log has
#   requests; the serve log has `rdp login`; the password is in neither the log nor the stats.
# - Kerberos over TCP with --logon delegate: it opens, and nothing went through the proxy.
# - No fallback: a closed KDC port fails target_unreachable, though the same server opens for an
#   ntlm target.
# - A wrong password: auth_failed, PREAUTH_FAILED at the KDC. A wrong proxy pin:
#   certificate_mismatch. A KDC at Salsa's own listener: target_denied (the dialer's salsa rule).
# - A host that refuses Restricted Admin: target_unsupported; the same host opens with delegate.
#   Restricted Admin over NTLM opens.
# - An agent opens the Kerberos vault target. `salsa rdp probe` refuses it (not yet supported), and audits
#   nothing.
# - The KDC stopped alone (`kdc_pid`; the host's KDC stays up, as a domain member keeps its DC):
#   the proxy target fails target_unreachable naming the proxy and its 503, and the ntlm target on
#   the same server still opens.
# - No session process is left after a failure.
set -euo pipefail
source "$REPO_ROOT/checks/40-kerberos-first-rdp-credentials/lib.sh"
trap cleanup40 EXIT

new_pw SALSA
kdc_start K --account "salsa=$W/SALSA.pw"
rdp_start A --kerberos "$K_OUT"
rdp_start B --kerberos "$K_OUT" --no-restricted-admin
jq -e '.kerberos == true and .spn == "TERMSRV/localhost" and .restricted_admin == true and .gfx_reset == true' "$A_OUT" >/dev/null ||
  fail "testenv rdp --kerberos's JSON: $(cat "$A_OUT")"
jq -e '.kerberos == true and .restricted_admin == false' "$B_OUT" >/dev/null ||
  fail "testenv rdp --kerberos --no-restricted-admin's JSON: $(cat "$B_OUT")"

PORT=$(held_port)
closed_port CLOSED
WRONG_PIN=$(printf '%s' "$K_PROXY_CERT" | tr '0-9a-f' '1-9a-f0')
KRB=('user = "salsa"' 'realm = "SALSA.TEST"')
PROXY=("kdc = \"$K_PROXY\"" "kdc_cert_sha256 = \"$K_PROXY_CERT\"")
{
  krb_rdp_toml krb "$A_PORT" "$A_CERT" "${KRB[@]}" 'password_ref = "salsa-pw"' "${PROXY[@]}"
  krb_rdp_toml krb-tcp "$A_PORT" "$A_CERT" "${KRB[@]}" 'password_ref = "salsa-pw"' "kdc = \"$K_KDC\"" 'logon = "delegate"'
  krb_rdp_toml krb-dead "$A_PORT" "$A_CERT" "${KRB[@]}" 'password_ref = "salsa-pw"' "kdc = \"tcp://127.0.0.1:$CLOSED\""
  krb_rdp_toml krb-badpw "$A_PORT" "$A_CERT" "${KRB[@]}" 'password_ref = "bad-pw"' "${PROXY[@]}"
  krb_rdp_toml krb-badpin "$A_PORT" "$A_CERT" "${KRB[@]}" 'password_ref = "salsa-pw"' "kdc = \"$K_PROXY\"" \
    "kdc_cert_sha256 = \"$WRONG_PIN\""
  krb_rdp_toml krb-own "$A_PORT" "$A_CERT" "${KRB[@]}" 'password_ref = "salsa-pw"' "kdc = \"tcp://127.0.0.1:$PORT\""
  krb_rdp_toml krb-ra-no "$B_PORT" "$B_CERT" "${KRB[@]}" 'password_ref = "salsa-pw"' "${PROXY[@]}"
  krb_rdp_toml krb-del "$B_PORT" "$B_CERT" "${KRB[@]}" 'password_ref = "salsa-pw"' "${PROXY[@]}" 'logon = "delegate"'
  krb_rdp_toml ntlm "$A_PORT" "$A_CERT" "user = \"$A_USER\"" 'password_ref = "sam-pw"' 'auth = "ntlm"'
  krb_rdp_toml ntlm-ra "$A_PORT" "$A_CERT" "user = \"$A_USER\"" 'password_ref = "sam-pw"' 'auth = "ntlm"' \
    'logon = "restricted-admin"'
} >"$W/salsa.toml"
SALSA_LISTEN=127.0.0.1:$PORT salsa_start --config "$W/salsa.toml"
secret_for salsa-pw "$SALSA_PW" krb krb-tcp krb-dead krb-badpin krb-own krb-ra-no krb-del
secret_for bad-pw "not-$SALSA_PW" krb-badpw
secret_for sam-pw "$A_PASSWORD" ntlm ntlm-ra

login_is() { # NAME MECHANISM LOGON ACCOUNT: the held session NAME's dev stats' login
  local sid_var="${1}_SID"
  dev_stats "${!sid_var}" "$W/$1-stats.json"
  jq -e --arg m "$2" --arg l "$3" --arg a "$4" '.login.mechanism == $m and .login.logon == $l
      and .login.account == $a and (.login.credssp_ms | type == "number")
      and (.login.kdc_requests | type == "number")' "$W/$1-stats.json" >/dev/null ||
    fail "$1's dev stats' login: $(jq -c .login "$W/$1-stats.json"), want $2, $3, $4"
}
# A held session is read while it is open (its dev stats), then ended: the probe's hold ends once
# NAME.end exists (--end-file), and its 10 s are only the limit for a slow machine. Waiting the
# three holds out (3, 2 and 2 s) was most of the check's 10 s.
held() { # NAME TARGET
  hold_desktop "$1" "$2" 10000 --end-file "$W/$1.end"
}
release() { # NAME: ends the held session NAME and waits for its probe
  : >"$W/$1.end"
  probe_done "$1" 15 || fail "$1's probe didn't end"
}
opened() { # NAME: the probe NAME ended with frames and no error
  jq -e '.error == null and .frames >= 1' "$W/$1.json" >/dev/null ||
    fail "$1 didn't open: $(cat "$W/$1.json") $(tail -c 600 "$W/$1.err")"
}
refused() { # NAME TARGET CODE
  desktop "$1" "$2" --expect-error "$3"
  [[ $RC == 0 ]] || fail "$2: the open didn't fail with $3: $(cat "$W/$1.json") $(tail -c 400 "$W/$1.err")"
  wait_for 5 no_session_left || fail "$2: the refused session's processes are still running"
}

# --- Kerberos through the KDC proxy, Restricted Admin by default --------------------------------------
proxy_before=$(count_in "$K_PROXY_LOG" 'kdc-proxy: ')
held krb krb
login_is krb kerberos restricted-admin salsa@SALSA.TEST
jq -e '.login.kdc_requests >= 2' "$W/krb-stats.json" >/dev/null || fail "krb's kdc_requests: $(jq -c .login "$W/krb-stats.json")"
release krb
opened krb
grep -F 'ISSUE' "$K_LOG" | grep -qF 'salsa@SALSA.TEST for krbtgt/SALSA.TEST@SALSA.TEST' ||
  fail "the KDC's log has no TGT issued to salsa: $(tail -n 8 "$K_LOG")"
grep -F 'TGS_REQ' "$K_LOG" | grep -F 'ISSUE' | grep -qF 'salsa@SALSA.TEST for TERMSRV/localhost@SALSA.TEST' ||
  fail "the KDC's log has no TERMSRV/localhost ticket for salsa: $(tail -n 8 "$K_LOG")"
(($(count_in "$K_PROXY_LOG" 'kdc-proxy: ') > proxy_before)) || fail "the KDC proxy's log has no request: $(tail -n 5 "$K_PROXY_LOG")"
log_has 'rdp login' 'mechanism="?kerberos' 'logon="?restricted-admin' 'account="?salsa@SALSA\.TEST' ||
  fail "no 'rdp login' line with mechanism kerberos, logon restricted-admin and account salsa@SALSA.TEST"
for f in "$SALSA_STATE/stderr" "$SALSA_STATE/stdout" "$W/krb-stats.json" "$K_PROXY_LOG" "$K_LOG"; do
  if grep -qF -- "$SALSA_PW" "$f"; then fail "$f holds the password"; fi
done
echo "ok: Kerberos through the KDC proxy, with Restricted Admin"

# --- Kerberos over TCP, delegating ---------------------------------------------------------------------
proxy_before=$(count_in "$K_PROXY_LOG" 'kdc-proxy: ')
held tcp krb-tcp
login_is tcp kerberos delegate salsa@SALSA.TEST
release tcp
opened tcp
[[ $(count_in "$K_PROXY_LOG" 'kdc-proxy: ') == "$proxy_before" ]] || fail "krb-tcp's login went through the KDC proxy"
echo "ok: Kerberos over TCP, delegating"

# --- No fallback to NTLM -------------------------------------------------------------------------------
refused dead krb-dead target_unreachable
log_has 'session failed' 'target_unreachable' "127\.0\.0\.1:$CLOSED" || fail "krb-dead's failure doesn't name its KDC"
desktop ntlm ntlm
[[ $RC == 0 ]] || fail "the ntlm target on the same server didn't open: $(tail -c 600 "$W/ntlm.err")"
opened ntlm
echo "ok: a Kerberos target whose KDC is down fails, though its server takes NTLM"

# --- Refusals ------------------------------------------------------------------------------------------
refused badpw krb-badpw auth_failed
grep -qF 'PREAUTH_FAILED' "$K_LOG" || fail "the KDC's log has no PREAUTH_FAILED for the wrong password"
refused badpin krb-badpin certificate_mismatch
log_has 'KDC proxy' "$K_PROXY_CERT" || fail "no log line names the KDC proxy and the certificate it presented ($K_PROXY_CERT)"
refused own krb-own target_denied
log_has 'dial denied' 'rule="?salsa' || fail "the dialer logged no 'dial denied' with rule salsa for krb-own's KDC"
refused ra-no krb-ra-no target_unsupported
log_has 'session failed' 'Restricted Admin' || fail "krb-ra-no's failure doesn't name Restricted Admin"
desktop del krb-del
[[ $RC == 0 ]] || fail "krb-del didn't open on the host that refuses Restricted Admin: $(tail -c 600 "$W/del.err")"
opened del
echo "ok: a wrong password, a wrong proxy pin, a denied KDC, and a host that refuses Restricted Admin"

# --- Restricted Admin over NTLM -----------------------------------------------------------------------
held nra ntlm-ra
login_is nra ntlm restricted-admin "$A_USER"
release nra
opened nra
echo "ok: Restricted Admin over NTLM"

# --- An agent, and the probe ----------------------------------------------------------------------------
serve_env
api POST /sessions '{"target":"krb","open_key":"krb-agent"}'
expect 201
api DELETE "/sessions/$(jq -r .handle "$RESP")"
expect 204
cli probe rdp probe krb --seconds 1 --out "$W/probe-out" --state-dir "$SALSA_STATE"
want_rc probe 1
# The message says what the probe lacks.
grep -qF 'logs in with Kerberos' "$W/probe.err" && grep -qF "its sandbox can't reach the KDC" "$W/probe.err" ||
  fail "salsa rdp probe on a Kerberos target: $(cat "$W/probe.err")"
cli audit audit list --json --limit 0 --state-dir "$SALSA_STATE"
want_rc audit 0
jq -e '[.entries[] | select(.action == "target.probed")] | length == 0' "$W/audit.out" >/dev/null ||
  fail "the refused probe wrote target.probed"

# --- The KDC stopped ------------------------------------------------------------------------------------
kdc_stopped() { ! alive "$K_KDC_PID"; }
kill "$K_KDC_PID"
wait_for 5 kdc_stopped || fail "the KDC ($K_KDC_PID) didn't stop"
refused kdc-down krb target_unreachable
log_has 'session failed' 'target_unreachable' "$K_PROXY" '503' ||
  fail "krb's failure with its KDC stopped doesn't name the KDC proxy and its 503"
desktop ntlm2 ntlm
[[ $RC == 0 ]] || fail "the ntlm target didn't open with the KDC stopped: $(tail -c 600 "$W/ntlm2.err")"
opened ntlm2
echo ok

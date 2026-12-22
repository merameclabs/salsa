#!/usr/bin/env bash
# VNC VeNCrypt, black-box, against TigerVNC (`salsa-dev testenv vnc --server tigervnc --security
# …`, each with a fresh self-signed certificate) through `salsa-dev probe desktop`:
# - X509Vnc and X509None open a 1024x768 desktop and draw, pinned to the testenv's certificate;
#   the adapter's `vnc connected` names the sub-type. Over X509Vnc, the picture the gateway
#   composes equals the X server's own screenshot (xwd), byte for byte.
# - A wrong pin is certificate_mismatch, and so is no pin on a server that offers only X.509
#   VeNCrypt; each names the certificate the server presented, which is the testenv's. A wrong
#   password inside TLS is auth_failed.
# - A target that names the testenv's CA (cert_ca) in place of a pin opens over X509Vnc at
#   localhost, the name the CA signed the certificate for; at 127.0.0.1, which the certificate
#   doesn't name, and with another testenv's CA (of the same name: an impostor), it is
#   certificate_mismatch, the log saying why.
# - TLSVnc alone (TigerVNC's default, anonymous TLS, which rustls doesn't speak) is
#   target_unsupported, pinned or not.
# - X509Plain: TigerVNC checks its users through PAM's `vnc` service, which the reference machine
#   hasn't, so the user and password reach the server inside TLS and are refused: auth_failed, as
#   Plain's refusal. A Plain server that takes them is the adapter's test (rfb_vencrypt_x509).
set -euo pipefail
source "$REPO_ROOT/checks/26-rdp-desktop/lib.sh"
trap cleanup26 EXIT

PW=$(head -c 30 /dev/urandom | base64 | tr -dc 'A-Za-z0-9' | head -c 8)
[[ ${#PW} == 8 ]] || fail "couldn't make a password"
(
  umask 077
  printf '%s\n' "$PW" >"$W/vnc-password"
)

vnc_start V --server tigervnc --security x509vnc --password-file "$W/vnc-password"
vnc_start N --server tigervnc --security x509none
vnc_start P --server tigervnc --security x509plain
vnc_start A --server tigervnc --security tlsvnc --password-file "$W/vnc-password"
for env in V N P; do
  out_var="${env}_OUT"
  jq -e '.server == "tigervnc" and (.security | startswith("x509"))
      and (.cert_sha256 | type == "string" and test("^[0-9a-f]{64}$"))' "${!out_var}" >/dev/null ||
    fail "testenv $env's JSON: $(cat "${!out_var}")"
  dir_var="${env}_DIR"
  [[ $(stat -c %a "${!dir_var}/x509-key.pem") == 600 ]] || fail "testenv $env's key isn't 0600"
done
jq -e '.security == "tlsvnc" and .cert_sha256 == null and .cert_ca == null' "$A_OUT" >/dev/null || fail "testenv A's JSON: $(cat "$A_OUT")"
V_CERT=$(jq -r .cert_sha256 "$V_OUT")
N_CERT=$(jq -r .cert_sha256 "$N_OUT")
P_CERT=$(jq -r .cert_sha256 "$P_OUT")
[[ $V_CERT != "$N_CERT" ]] || fail "two testenvs have one certificate"
V_CA=$(jq -r .cert_ca "$V_OUT")
N_CA=$(jq -r .cert_ca "$N_OUT")
grep -q 'BEGIN CERTIFICATE' "$V_CA" || fail "testenv V's CA file: $V_CA"
cmp -s "$V_CA" "$N_CA" && fail "two testenvs have one CA"

pinned() { # NAME PORT PIN [PASSWORD_REF [USER]]
  vnc_toml "$1" "$2" "${4:-}" | sed '/^$/d'
  if [[ -n ${5:-} ]]; then printf 'user = "%s"\n' "$5"; fi
  if [[ -n $3 ]]; then printf 'cert_sha256 = "%s"\n' "$3"; fi
  printf '\n'
}
by_ca() { # NAME HOST PORT CA_FILE: an X509Vnc target whose CA checks its certificate
  printf '[[target]]\nname = "%s"\nkind = "vnc"\nhost = "%s"\nport = %s\npassword_ref = "%s-password"\n' \
    "$1" "$2" "$3" "$1"
  printf "cert_ca = '''\n%s\n'''\n\n" "$(cat "$4")"
}
{
  pinned x509vnc "$V_PORT" "$V_CERT" x509vnc-password
  pinned x509none "$N_PORT" "$N_CERT"
  pinned wrong-pin "$V_PORT" "$N_CERT" wrong-pin-password
  pinned no-pin "$V_PORT" "" no-pin-password
  pinned wrong-password "$V_PORT" "$V_CERT" wrong-password
  pinned plain "$P_PORT" "$P_CERT" plain-password "$USER"
  pinned tlsvnc "$A_PORT" "$V_CERT" tlsvnc-password
  pinned tlsvnc-unpinned "$A_PORT" "" tlsvnc-unpinned-password
  by_ca ca localhost "$V_PORT" "$V_CA"
  by_ca ca-wrong-name 127.0.0.1 "$V_PORT" "$V_CA"
  by_ca ca-other localhost "$V_PORT" "$N_CA"
} >"$W/salsa.toml"
salsa_start --config "$W/salsa.toml"
for t in x509vnc wrong-pin no-pin tlsvnc tlsvnc-unpinned ca ca-wrong-name ca-other; do secret "$t-password" "$t" "$PW"; done
secret wrong-password wrong-password "wrong-pw"
secret plain-password plain "not-the-password"

opened() { # NAME SECURITY
  local name=$1 sid
  [[ $RC == 0 ]] || fail "$name: the probe exited $RC: $(tail -c 600 "$W/$name.err")"
  jq -e '.error == null and (.first_frame_ms | type == "number" and . <= 5000) and .surface == [1024, 768]
      and .frames >= 1 and .closed == "client_closed"' \
    "$W/$name.json" >/dev/null || fail "$name: $(cat "$W/$name.json")"
  sid=$(jq -r .session_id "$W/$name.json")
  log_has 'vnc connected' "$(regex_quote "$sid")" "security=\"?$2\"?( |$)" 'rfb="?3\.8"?( |$)' ||
    fail "$name: no 'vnc connected' line with $sid and security=$2"
}
refused() { # NAME CODE
  [[ $RC == 0 ]] || fail "$1: the probe exited $RC, want the open refused with $2: $(cat "$W/$1.json") $(tail -c 600 "$W/$1.err")"
  jq -e --arg c "$2" '.error == $c and .session_id == null' "$W/$1.json" >/dev/null || fail "$1: $(cat "$W/$1.json"), want error $2"
}

desktop x509vnc x509vnc
opened x509vnc x509vnc
desktop x509none x509none
opened x509none x509none

# The certificate's refusals name what the server presented: the testenv's own.
desktop wrong-pin wrong-pin --expect-error certificate_mismatch
refused wrong-pin certificate_mismatch
log_has "isn't the target's pin: it presented $V_CERT" || fail "wrong-pin: the log doesn't name the presented certificate"
desktop no-pin no-pin --expect-error certificate_mismatch
refused no-pin certificate_mismatch
log_has "the target has no cert_sha256 or cert_ca. It presented $V_CERT" || fail "no-pin: the log doesn't name the presented certificate"
desktop wrong-password wrong-password --expect-error auth_failed
refused wrong-password auth_failed
desktop tlsvnc tlsvnc --expect-error target_unsupported
refused tlsvnc target_unsupported
desktop tlsvnc-unpinned tlsvnc-unpinned --expect-error target_unsupported
refused tlsvnc-unpinned target_unsupported
log_has 'anonymous, with no certificate to check' || fail "tlsvnc: the refusal doesn't say why"
desktop plain plain --expect-error auth_failed
refused plain auth_failed
log_has 'VeNCrypt Plain authentication failed' || fail "plain: not Plain's refusal"

# By the testenv's CA, in place of a pin: the name it signed the certificate for, and no other;
# its CA, and no other.
desktop ca ca
opened ca x509vnc
desktop ca-wrong-name ca-wrong-name --expect-error certificate_mismatch
refused ca-wrong-name certificate_mismatch
log_has "doesn't verify by the target's CA \\(cert_ca\\) for 127\\.0\\.0\\.1: NotValidForName" ||
  fail "ca-wrong-name: the log doesn't say the certificate isn't for 127.0.0.1"
desktop ca-other ca-other --expect-error certificate_mismatch
refused ca-other certificate_mismatch
# The testenvs' CAs share a name: the other one's signature is what fails.
log_has "doesn't verify by the target's CA \\(cert_ca\\) for localhost: BadSignature" ||
  fail "ca-other: the log doesn't say another CA (of the same name) signed the certificate"

# Over X509Vnc, the picture through the TLS relay is the X screen's.
x11 V xdotool mousemove 300 200
x11 V xdotool type --delay 10 "echo vencrypt-$(printf '%s' {a..z})"
x11 V xdotool key Return
hold_desktop HV x509vnc 30000 --egress v
wait_for 15 same_picture V "$HV_SID" ||
  fail "x509vnc: the gateway's picture ($(picture V "$HV_SID" || echo none)) isn't the X screen ($(xwd_rgb V))"
kill -TERM "$HV_PROBE" 2>/dev/null || true
echo "VNC VeNCrypt: TigerVNC over X509Vnc (its picture xwd's) and X509None, pinned; a wrong pin and none refused naming the certificate; by its CA, opened at the name it signed for and refused at another or with another CA; TLSVnc refused; X509Plain's refusal Plain's"

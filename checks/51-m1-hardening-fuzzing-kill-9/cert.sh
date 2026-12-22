#!/usr/bin/env bash
# Gate 51: the self-signed HTTPS certificate, black-box, on fresh state directories, through
# `openssl s_client` and `openssl x509`:
# 1. New: the served certificate is tls/cert.pem; notBefore between 2 h ago and now; notAfter −
#    notBefore = 397 days; SANs localhost, 127.0.0.1 and ::1; extended key usage TLS Web Server
#    Authentication; key usage Digital Signature; tls/key.pem mode 0600; the log has `self-signed
#    certificate` with that sha256 and not_after.
# 2. Kept: a second start serves the same certificate, and so does one over a planted P-256
#    certificate for the same names valid 60 days.
# 3. Renewed, `expiring`: over a planted certificate valid 10 days, and one that expired
#    yesterday, a start serves a new one as in 1, logs `renewed the self-signed certificate` with
#    reason expiring and the planted one's old_sha256, and the files on disk are the new ones.
# 4. Renewed, `no_expiry`: the same over a planted certificate valid 100 years.
set -euo pipefail
# shellcheck source=../00-walking-skeleton/lib.sh
source "$REPO_ROOT/checks/00-walking-skeleton/lib.sh"
W=$(mktemp -d "${GATE_TMP:-/tmp}/cert.XXXXXX")
trap 'salsa_stop || true' EXIT

# The certificate the server at SALSA_URL serves, as PEM.
served() {
  local port=${SALSA_URL##*:}
  openssl s_client -connect "127.0.0.1:$port" -servername localhost </dev/null 2>/dev/null |
    openssl x509 -outform PEM
}
sha() { openssl x509 -noout -fingerprint -sha256 | sed 's/.*=//; s/://g' | tr 'A-F' 'a-f'; }
epoch() { date -u -d "$(openssl x509 -noout "-$1" | sed 's/^[^=]*=//')" +%s; }

# Starts salsa serve on DIR (made fresh unless it holds a planted certificate).
start_on() { # DIR
  SALSA_STATE=$1
  SALSA_KEEP_STATE=1 salsa_start
}

# The newest log line whose message is MESSAGE has these key=value fields.
logged() { # MESSAGE KEY=VALUE...
  local message=$1 line kv
  shift
  line=$(grep -E ": ${message}( |$)" "$SALSA_STATE/stderr" | tail -n 1 || true)
  [[ -n $line ]] || fail "no '$message' line in salsa serve's log"
  for kv in "$@"; do
    grep -qE "${kv%%=*}=\"?${kv#*=}\"?( |$)" <<<"$line" ||
      fail "'$message' doesn't log $kv: $line"
  done
}

# Checks that the server on SALSA_STATE serves a new certificate as it should be made, and that
# it is the one on disk. Prints its SHA-256.
check_new() { # WHAT
  local what=$1 pem nb na now sha text
  pem=$(served)
  [[ -n $pem ]] || fail "$what: no certificate served"
  [[ $pem == "$(openssl x509 -in "$SALSA_STATE/tls/cert.pem" -outform PEM)" ]] ||
    fail "$what: the served certificate isn't tls/cert.pem"
  nb=$(epoch startdate <<<"$pem")
  na=$(epoch enddate <<<"$pem")
  now=$(date -u +%s) # wall clock: a certificate's times are on it
  ((nb <= now && nb >= now - 7200)) || fail "$what: notBefore is $((now - nb)) s ago, want 0-7200"
  ((na - nb == 397 * 86400)) || fail "$what: valid $(((na - nb) / 86400)) days, want 397"
  text=$(openssl x509 -noout -text <<<"$pem")
  grep -A1 'Subject Alternative Name' <<<"$text" | tail -n 1 | tr -d ' ' |
    grep -qx 'DNS:localhost,IPAddress:127.0.0.1,IPAddress:0:0:0:0:0:0:0:1' ||
    fail "$what: SANs $(grep -A1 'Subject Alternative Name' <<<"$text" | tail -n 1)"
  grep -A1 'Extended Key Usage' <<<"$text" | tail -n 1 | grep -qx ' *TLS Web Server Authentication' ||
    fail "$what: extended key usage $(grep -A1 'Extended Key Usage' <<<"$text" | tail -n 1)"
  grep -A1 'X509v3 Key Usage' <<<"$text" | tail -n 1 | grep -qx ' *Digital Signature' ||
    fail "$what: key usage $(grep -A1 'X509v3 Key Usage' <<<"$text" | tail -n 1)"
  [[ $(stat -c %a "$SALSA_STATE/tls/key.pem") == 600 ]] ||
    fail "$what: tls/key.pem is mode $(stat -c %a "$SALSA_STATE/tls/key.pem")"
  sha=$(sha <<<"$pem")
  logged "self-signed certificate" "sha256=$sha" "not_after=$(date -u -d "@$na" +%Y-%m-%dT%H:%M:%SZ)"
  echo "$sha"
}

# Plants a P-256 certificate for the dev certificate's names in DIR/tls, with openssl req's
# validity arguments.
plant() { # DIR ARGS...
  local dir=$1
  shift
  mkdir -p "$dir/tls"
  chmod 700 "$dir" "$dir/tls"
  openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -subj /CN=planted \
    -addext 'subjectAltName=DNS:localhost,IP:127.0.0.1,IP:::1' \
    -keyout "$dir/tls/key.pem" -out "$dir/tls/cert.pem" "$@" 2>/dev/null
  chmod 600 "$dir/tls/key.pem"
  sha <"$dir/tls/cert.pem"
}

# 1. New.
mkdir -m 700 "$W/new"
start_on "$W/new"
first=$(check_new new)
salsa_stop
echo "ok: a new certificate, valid 397 days, for serverAuth"

# 2. Kept: a second start, and a planted certificate with 60 days left.
start_on "$W/new"
[[ $(served | sha) == "$first" ]] || fail "a second start served another certificate"
salsa_stop
planted=$(plant "$W/sixty" -days 60)
start_on "$W/sixty"
[[ $(served | sha) == "$planted" ]] || fail "a planted certificate with 60 days left wasn't kept"
logged "self-signed certificate" "sha256=$planted"
! grep -qF "renewed the self-signed certificate" "$SALSA_STATE/stderr" ||
  fail "a certificate with 60 days left was renewed"
salsa_stop
echo "ok: kept on a second start, and with 60 days left"

# 3 and 4. Renewed.
renewed() { # NAME REASON OLD_SHA
  start_on "$W/$1"
  local sha
  sha=$(check_new "$1")
  [[ $sha != "$3" ]] || fail "$1: the planted certificate was served"
  logged "renewed the self-signed certificate" "reason=$2" "old_sha256=$3" "sha256=$sha"
  salsa_stop
}
yesterday=$(date -u -d '1 day ago' +%Y%m%d%H%M%SZ)
long_ago=$(date -u -d '30 days ago' +%Y%m%d%H%M%SZ)
renewed ten expiring "$(plant "$W/ten" -days 10)"
renewed expired expiring "$(plant "$W/expired" -not_before "$long_ago" -not_after "$yesterday")"
echo "ok: renewed when 10 days remain and when expired (expiring)"
renewed century no_expiry "$(plant "$W/century" -days 36500)"
echo "ok: renewed when valid 100 years (no_expiry)"

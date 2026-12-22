#!/usr/bin/env bash
# private-ca.sh DIR: a CA of a check's own, as a company's gateway has, and a server certificate it
# signed for 127.0.0.1 and localhost, for checks/app/vendor.py's --tls-cert: DIR/ca.pem (the CA's
# certificate, what a provider is given), DIR/cert.pem and DIR/key.pem (the server's). Valid for two
# days, from now. openssl, the dev shell's.
set -euo pipefail
d=${1:?usage: private-ca.sh DIR}
mkdir -p "$d"
ec=(-newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes)
openssl req -x509 "${ec[@]}" -keyout "$d/ca.key" -out "$d/ca.pem" -days 2 -subj "/CN=Salsa check private CA $RANDOM" \
  -addext basicConstraints=critical,CA:TRUE -addext keyUsage=critical,keyCertSign,cRLSign 2>/dev/null
openssl req "${ec[@]}" -keyout "$d/key.pem" -out "$d/server.csr" -subj "/CN=127.0.0.1" 2>/dev/null
printf 'subjectAltName=IP:127.0.0.1,DNS:localhost\nbasicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\nextendedKeyUsage=serverAuth\n' >"$d/server.ext"
openssl x509 -req -in "$d/server.csr" -CA "$d/ca.pem" -CAkey "$d/ca.key" -CAcreateserial -days 2 \
  -extfile "$d/server.ext" -out "$d/cert.pem" 2>/dev/null
rm -f "$d/server.csr" "$d/server.ext" "$d/ca.srl" "$d/ca.key"

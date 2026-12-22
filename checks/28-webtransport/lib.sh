# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Gate 28's helpers. Source this after a lib that brings gate 01's (`fail`, `alive`, `salsa_start`,
# DEV), such as gate 12's or gate 25's: it adds to either, and sources neither.
#
#   wt_url [STDOUT]           the "webtransport" member of a server's startup line ("" for null);
#                             STDOUT defaults to $SALSA_STATE/stdout
#   url_port URL              a URL's port
#   quic_cert PORT FILE       the certificate the QUIC endpoint on 127.0.0.1:PORT serves, as PEM in
#                             FILE, read with `openssl s_client -quic`; false if none
#                             came within 5 s
#   tcp_cert PORT FILE        the same for the HTTPS listener on 127.0.0.1:PORT
#   pem_sha256 FILE           a PEM certificate's SHA-256 (of its DER), in lowercase hex
#   pem_seconds FILE          prints "VALIDITY LEFT": notAfter - notBefore, and notAfter - now, in
#                             seconds
#   udp_inodes PORT           the inodes of the UDP sockets bound to PORT (/proc/net/udp and udp6)
#   holds PID                 true if PID holds a socket whose inode is on stdin
#   kids PID                  PID's direct children, one per line
#   tkt NAME SUB ARGS...      `salsa-dev ticket SUB --insecure ARGS`: its JSON in $WT/NAME.json,
#                             stderr in $WT/NAME.err; fails unless it exits 0 with JSON
#   issue NAME KEY URL TARGET launch then redeem at URL for TARGET with the key file KEY: sets
#                             TICKET, EDGE and HASH (the first offered certificate hash, or "")
#   want NAME FILTER [WHAT]   fails unless jq -e FILTER holds on $WT/NAME.json
WT=$(mktemp -d "${GATE_TMP:-/tmp}/phase28.XXXXXX")
TICKET=""
EDGE=""
HASH=""

command -v openssl >/dev/null || fail "no openssl: run the gate inside nix develop"

wt_url() { # [STDOUT]
  jq -rR 'fromjson? | select(.event? == "listening") | .webtransport // ""' "${1:-$SALSA_STATE/stdout}" | head -n 1
}

url_port() { # URL
  local rest=${1#*://}
  rest=${rest%%/*}
  echo "${rest##*:}"
}

quic_cert() { # PORT FILE
  timeout 5 openssl s_client -quic -alpn h3 -connect "127.0.0.1:$1" </dev/null 2>/dev/null |
    openssl x509 -outform PEM -out "$2" 2>/dev/null
}

tcp_cert() { # PORT FILE
  timeout 5 openssl s_client -connect "127.0.0.1:$1" -servername localhost </dev/null 2>/dev/null |
    openssl x509 -outform PEM -out "$2" 2>/dev/null
}

pem_sha256() { # FILE
  openssl x509 -in "$1" -outform DER | sha256sum | cut -d' ' -f1
}

pem_seconds() { # FILE
  local from to
  from=$(date -u -d "$(openssl x509 -in "$1" -noout -startdate | cut -d= -f2)" +%s)
  to=$(date -u -d "$(openssl x509 -in "$1" -noout -enddate | cut -d= -f2)" +%s)
  echo "$((to - from)) $((to - $(date -u +%s)))" # wall clock: a certificate's times are on it
}

udp_inodes() { # PORT
  local hex
  hex=$(printf '%04X' "$1")
  awk -v port="$hex" 'FNR > 1 { split($2, l, ":"); if (l[2] == port) print $(NF - 3) }' \
    /proc/net/udp /proc/net/udp6 2>/dev/null
}

holds() { # PID
  local want mine f l
  want=$(cat)
  mine=$(for f in /proc/"$1"/fd/*; do
    l=$(readlink "$f" 2>/dev/null) || continue
    if [[ $l == socket:\[*\] ]]; then
      l=${l#socket:[}
      echo "${l%]}"
    fi
  done)
  [[ -n $want && -n $mine ]] || return 1
  grep -qxF -f <(printf '%s\n' "$want") <<<"$mine"
}

kids() { # PID
  cat /proc/"$1"/task/*/children 2>/dev/null | tr ' ' '\n' | sed '/^$/d'
}

tkt() { # NAME SUB ARGS...
  local name=$1 sub=$2 rc=0
  shift 2
  "$DEV" ticket "$sub" --insecure "$@" >"$WT/$name.json" 2>"$WT/$name.err" </dev/null || rc=$?
  ((rc == 0)) || fail "salsa-dev ticket $sub ($name) exited $rc: $(tail -c 400 "$WT/$name.err")"
  jq -e . "$WT/$name.json" >/dev/null 2>&1 ||
    fail "salsa-dev ticket $sub ($name) printed no JSON: $(head -c 400 "$WT/$name.json")"
}

issue() { # NAME KEY URL TARGET
  local name=$1 key=$2 url=$3 target=$4 code
  tkt "$name-launch" launch --url "$url" --target "$target"
  code=$(jq -r 'if .status == 200 then .body.code else "" end' "$WT/$name-launch.json")
  [[ -n $code ]] || fail "launching $target at $url answered $(head -c 300 "$WT/$name-launch.json")"
  tkt "$name" redeem --url "$url" --code "$code" --key "$key"
  TICKET=$(jq -r 'if .status == 200 then .body.ticket else "" end' "$WT/$name.json")
  EDGE=$(jq -r 'if .status == 200 then .body.edge else "" end' "$WT/$name.json")
  HASH=$(jq -r '.body.webtransport.certificate_hashes[0]? // ""' "$WT/$name.json")
  [[ -n $TICKET ]] || fail "redeeming at $url answered $(head -c 300 "$WT/$name.json")"
}

want() { # NAME FILTER [WHAT]
  jq -e "$2" "$WT/$1.json" >/dev/null 2>&1 || fail "${3:-$1}: want $2, got $(head -c 600 "$WT/$1.json")"
}

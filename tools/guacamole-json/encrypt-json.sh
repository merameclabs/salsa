#!/usr/bin/env bash
# Guacamole's encrypted JSON, made as its manual's "Encrypted JSON authentication" makes it:
# HMAC-SHA256 of the JSON under the key, its 32 bytes before the JSON, the whole encrypted with
# AES-128-CBC under the same key and an IV of zeros, then base64 on one line.
#
#   tools/guacamole-json/encrypt-json.sh KEY FILE
#
# KEY is the key's 32 hex digits ([guacamole_json] secret_key_file holds the same), FILE the JSON.
# Salsa's tests make their blobs with it, so what they post is what an application that follows
# the manual posts.
set -euo pipefail
if [ $# -ne 2 ]; then
    echo "usage: $0 KEY FILE" >&2
    exit 2
fi
KEY="$1"
FILENAME="$2"
sign() {
    openssl dgst -sha256 -mac HMAC -macopt hexkey:"$KEY" -binary "$1"
}
encrypt() {
    openssl enc -aes-128-cbc -K "$KEY" -iv "00000000000000000000000000000000"
}
cat <(sign "$FILENAME") "$FILENAME" | encrypt | base64 -w0

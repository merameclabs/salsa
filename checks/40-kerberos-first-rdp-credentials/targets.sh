#!/usr/bin/env bash
# Gate 40: an rdp target's login fields, black-box.
# - `salsa target add --kind rdp`: Kerberos by default, through a KDC proxy (a pin) or a KDC over
#   TCP; an address with --spn-host; NTLM by opt-in; a prompt target with no user or vault secret;
#   the logon's defaults (restricted-admin for vaulted Kerberos, delegate otherwise). Each row as
#   `target list --json` shows it, exactly.
# - Each refusal: its exit status (2 for a missing required flag, 1 otherwise), its message, and
#   an inventory left unchanged. The seven flags on ssh and vnc targets.
# - --dev's config: the same keys, a good config served, and refusals naming the target and key.
# - The audit's target.added carries `rdp` for an rdp target alone.
# - Schema 12: the targets table's seven new columns, and an older database's rdp row read as
#   ntlm, vault and delegate after the upgrade.
set -euo pipefail
source "$REPO_ROOT/checks/40-kerberos-first-rdp-credentials/lib.sh"
trap cleanup40 EXIT
# The store's version as the build knows it: tools/checks/schema_version.py reads it from
# store.rs, so a new version is no edit here.
STORE_VERSION=$(python3 -I "$REPO_ROOT/tools/checks/schema_version.py")
export STORE_VERSION

CERT=0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef
KPIN=fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210
PIN="SHA256:R5rP/6FhSz8C0UPf7ZfNM2/KxLPVSQBgzSlJvvO4kIg"

# --- The CLI: rows ------------------------------------------------------------------------------------
STATE=$W/cli
row() { # NAME: the target's row in $W/list.out, compact
  jq -c --arg n "$1" '.targets[] | select(.name == $n)' "$W/list.out"
}
want_row() { # NAME JQ-OBJECT: the row equals the object (key order aside)
  jq -e --arg n "$1" --arg c "$CERT" --arg k "$KPIN" ".targets[] | select(.name == \$n) == $2" "$W/list.out" >/dev/null ||
    fail "$1's row: $(row "$1"), want $2"
}
cli k target add k --kind rdp --host dc.corp.example --port 3389 --user alice --password-ref k-pw \
  --cert-sha256 "$CERT" --realm corp.example --kdc https://kdc.corp.example/KdcProxy --kdc-cert-sha256 "$KPIN" \
  --state-dir "$STATE"
want_rc k 0
cli t target add t --kind rdp --host 10.0.0.9 --port 3389 --user bob@CORP.EXAMPLE --password-ref t-pw \
  --cert-sha256 "$CERT" --realm CORP.EXAMPLE --kdc tcp://10.0.0.2 --spn-host host9.corp.example --logon delegate \
  --state-dir "$STATE"
want_rc t 0
cli n target add n --kind rdp --host 10.0.0.7 --port 3389 --user 'CORP\alice' --password-ref n-pw \
  --cert-sha256 "$CERT" --auth ntlm --state-dir "$STATE"
want_rc n 0
cli nra target add nra --kind rdp --host 10.0.0.7 --port 3390 --user alice --password-ref n-pw \
  --cert-sha256 "$CERT" --auth ntlm --logon restricted-admin --state-dir "$STATE"
want_rc nra 0
cli p target add p --kind rdp --host host8.corp.example --port 3389 --cert-sha256 "$CERT" \
  --credentials prompt --realm CORP.EXAMPLE --kdc tcp://kdc.corp.example:88 --state-dir "$STATE"
want_rc p 0
cli s target add s --host 10.0.0.5 --port 22 --user alice --host-key "$PIN" --state-dir "$STATE"
want_rc s 0
cli list target list --json --state-dir "$STATE"
want_rc list 0
COMMON='"kind": "rdp", "principal": null, "host_key_sha256": null, "host_ca": null, "max_sessions": null,
  "sudo_path": null, "osc52": null, "osc8_schemes": null, "roles": [], "tags": [], "source": "cli",
  "cert_sha256": $c, "clipboard": "both", "clipboard_max_bytes": 1048576, "audio": "on",
  "url": null, "headers": null, "owner": null, "expires_at": null'
want_row k "{\"name\": \"k\", $COMMON, \"host\": \"dc.corp.example\", \"port\": 3389, \"user\": \"alice\",
  \"password_ref\": \"k-pw\", \"auth\": \"kerberos\", \"kdc\": \"https://kdc.corp.example/KdcProxy\",
  \"kdc_cert_sha256\": \$k, \"realm\": \"CORP.EXAMPLE\", \"spn_host\": null, \"credentials\": \"vault\",
  \"logon\": \"restricted-admin\"}"
want_row t "{\"name\": \"t\", $COMMON, \"host\": \"10.0.0.9\", \"port\": 3389, \"user\": \"bob@CORP.EXAMPLE\",
  \"password_ref\": \"t-pw\", \"auth\": \"kerberos\", \"kdc\": \"tcp://10.0.0.2\", \"kdc_cert_sha256\": null,
  \"realm\": \"CORP.EXAMPLE\", \"spn_host\": \"host9.corp.example\", \"credentials\": \"vault\", \"logon\": \"delegate\"}"
want_row n "{\"name\": \"n\", $COMMON, \"host\": \"10.0.0.7\", \"port\": 3389, \"user\": \"CORP\\\\alice\",
  \"password_ref\": \"n-pw\", \"auth\": \"ntlm\", \"kdc\": null, \"kdc_cert_sha256\": null, \"realm\": null,
  \"spn_host\": null, \"credentials\": \"vault\", \"logon\": \"delegate\"}"
jq -e '.targets[] | select(.name == "nra") | .auth == "ntlm" and .logon == "restricted-admin"' "$W/list.out" >/dev/null ||
  fail "nra's row: $(row nra)"
want_row p "{\"name\": \"p\", $COMMON, \"host\": \"host8.corp.example\", \"port\": 3389, \"user\": null,
  \"password_ref\": null, \"auth\": \"kerberos\", \"kdc\": \"tcp://kdc.corp.example:88\", \"kdc_cert_sha256\": null,
  \"realm\": \"CORP.EXAMPLE\", \"spn_host\": null, \"credentials\": \"prompt\", \"logon\": \"delegate\"}"
jq -e '.targets[] | select(.name == "s") | [.auth, .kdc, .kdc_cert_sha256, .realm, .spn_host, .credentials, .logon]
    == [null, null, null, null, null, null, null]' "$W/list.out" >/dev/null ||
  fail "an ssh row's login fields aren't all null: $(row s)"
echo "ok: rows (kerberos through a proxy and over tcp, ntlm, a prompt target, an ssh target)"

# --- The CLI: refusals ----------------------------------------------------------------------------------
listed() { "$SALSA_BIN" target list --json --state-dir "$STATE" 2>/dev/null | jq -cS .; }
before=$(listed)
krb() { # NAME EXTRA...: an rdp add of r9 with a user, a vault secret and a pin, and EXTRA
  local name=$1
  shift
  cli "$name" target add r9 --kind rdp --host host9.corp.example --port 3389 --user alice --password-ref r9-pw \
    --cert-sha256 "$CERT" "$@" --state-dir "$STATE"
}
refused() { # NAME STATUS TEXT
  want_rc "$1" "$2"
  grep -q '^salsa target: ' "$W/$1.err" || fail "$1: stderr doesn't start 'salsa target: ': $(cat "$W/$1.err")"
  grep -qF -- "$3" "$W/$1.err" || fail "$1: stderr doesn't say '$3': $(cat "$W/$1.err")"
  [[ $(listed) == "$before" ]] || fail "$1: a refused add changed the inventory"
}
GOOD_KDC=(--realm CORP.EXAMPLE --kdc tcp://kdc.corp.example)
krb no-kdc
refused no-kdc 2 'it needs --realm and --kdc'
krb no-realm --kdc tcp://kdc.corp.example
refused no-realm 2 'it needs --realm and --kdc'
krb no-pin --realm CORP.EXAMPLE --kdc https://kdc.corp.example/KdcProxy
refused no-pin 2 'needs --kdc-cert-sha256'
krb tcp-pin "${GOOD_KDC[@]}" --kdc-cert-sha256 "$KPIN"
refused tcp-pin 1 '--kdc-cert-sha256 is for a KDC proxy'
for flag in --realm --kdc --kdc-cert-sha256 --spn-host; do
  case $flag in
    --realm) value=CORP.EXAMPLE ;;
    --kdc) value=tcp://kdc.corp.example ;;
    --kdc-cert-sha256) value=$KPIN ;;
    --spn-host) value=host9.corp.example ;;
  esac
  krb "ntlm$flag" --auth ntlm "$flag" "$value"
  refused "ntlm$flag" 1 "$flag is for kerberos targets"
done
i=0
for bad in udp://kdc.corp.example http://kdc.corp.example/KdcProxy https://kdc.corp.example \
  tcp://u@kdc.corp.example tcp://kdc.corp.example:0 'tcp://kdc.corp.example?x=1' 'not a url'; do
  i=$((i + 1))
  krb "bad-kdc-$i" --realm CORP.EXAMPLE --kdc "$bad"
  refused "bad-kdc-$i" 1 '--kdc must be tcp://HOST[:PORT] or https://HOST[:PORT]/PATH'
done
i=0
for bad in 'corp example' .corp.example corp.example. 'corp_example'; do
  i=$((i + 1))
  krb "bad-realm-$i" --realm "$bad" --kdc tcp://kdc.corp.example
  refused "bad-realm-$i" 1 '--realm must be a Kerberos realm'
done
cli ip-host target add r9 --kind rdp --host 10.0.0.9 --port 3389 --user alice --password-ref r9-pw \
  --cert-sha256 "$CERT" "${GOOD_KDC[@]}" --state-dir "$STATE"
refused ip-host 1 '--host is an address, so give --spn-host'
krb ip-spn "${GOOD_KDC[@]}" --spn-host 10.0.0.1
refused ip-spn 1 '--spn-host must be a DNS name'
for pair in "other|alice@OTHER.EXAMPLE" "netbios|CORP\\alice"; do
  cli "user-${pair%%|*}" target add r9 --kind rdp --host host9.corp.example --port 3389 --user "${pair#*|}" \
    --password-ref r9-pw --cert-sha256 "$CERT" "${GOOD_KDC[@]}" --state-dir "$STATE"
  refused "user-${pair%%|*}" 1 "a kerberos target's --user is USER or USER@REALM"
done
cli prompt-user target add r9 --kind rdp --host host9.corp.example --port 3389 --user alice --cert-sha256 "$CERT" \
  --credentials prompt "${GOOD_KDC[@]}" --state-dir "$STATE"
refused prompt-user 1 '--user is for vaulted credentials'
cli prompt-ref target add r9 --kind rdp --host host9.corp.example --port 3389 --password-ref r9-pw \
  --cert-sha256 "$CERT" --credentials prompt "${GOOD_KDC[@]}" --state-dir "$STATE"
refused prompt-ref 1 '--password-ref is for vaulted credentials'
for pair in "--auth|basic|--auth must be kerberos, ntlm or tls" "--credentials|ask|--credentials must be vault or prompt" \
  "--logon|full|--logon must be delegate or restricted-admin"; do
  IFS='|' read -r flag value text <<<"$pair"
  krb "enum$flag" "${GOOD_KDC[@]}" "$flag" "$value"
  refused "enum$flag" 1 "$text"
done
for pair in "--auth|ntlm" "--realm|CORP.EXAMPLE" "--kdc|tcp://kdc.corp.example" "--kdc-cert-sha256|$KPIN" \
  "--spn-host|h.corp.example" "--credentials|prompt" "--logon|delegate"; do
  flag=${pair%%|*}
  cli "ssh$flag" target add s9 --host 10.0.0.5 --port 22 --user alice --host-key "$PIN" "$flag" "${pair#*|}" \
    --state-dir "$STATE"
  refused "ssh$flag" 1 "$flag is for rdp targets"
  cli "vnc$flag" target add v9 --kind vnc --host 10.0.0.5 --port 5900 "$flag" "${pair#*|}" --state-dir "$STATE"
  refused "vnc$flag" 1 "$flag is for rdp targets"
done
echo "ok: the CLI's refusals"

# --- The audit ------------------------------------------------------------------------------------------
cli audit audit list --json --limit 0 --state-dir "$STATE"
want_rc audit 0
jq -e --arg k "$KPIN" '[.entries[] | select(.action == "target.added" and .subject == "k")] | length == 1
    and .[0].detail.rdp == {"auth": "kerberos", "realm": "CORP.EXAMPLE", "kdc": "https://kdc.corp.example/KdcProxy",
      "kdc_cert_sha256": $k, "spn_host": null, "credentials": "vault", "logon": "restricted-admin"}' \
  "$W/audit.out" >/dev/null ||
  fail "target.added for k: $(jq -c '[.entries[] | select(.subject == "k")]' "$W/audit.out")"
jq -e '[.entries[] | select(.action == "target.added" and .subject == "s")] | length == 1
    and (.[0].detail | has("rdp") | not)' "$W/audit.out" >/dev/null ||
  fail "target.added for the ssh target carries rdp: $(jq -c '[.entries[] | select(.subject == "s")]' "$W/audit.out")"

# --- Schema 12 ------------------------------------------------------------------------------------------
python3 -I - "$STATE/salsa.db" <<'PY'
import os
import sqlite3
import sys

c = sqlite3.connect(sys.argv[1])
cols = [r[1] for r in c.execute("PRAGMA table_info(targets)")]
want = ["rdp_auth", "rdp_kdc", "rdp_kdc_cert_sha256", "rdp_realm", "rdp_spn_host", "rdp_credentials", "rdp_logon"]
# Version 13 adds five columns after them.
if cols[-12:-5] != want:
    sys.exit(f"FAIL: the targets table's columns before version 13's five are {cols[-12:-5]}, want {want}")
v = c.execute("PRAGMA user_version").fetchone()[0]
# Version 14 adds the open_sessions table, version 15 the preferences table, and
# the versions after them to the build's add tables, and no column of targets.
want = int(os.environ["STORE_VERSION"])
if v != want:
    sys.exit(f"FAIL: user_version is {v}, want {want}")
row = c.execute("SELECT rdp_auth, rdp_realm, rdp_credentials, rdp_logon FROM targets WHERE name = 'k'").fetchone()
if row != ("kerberos", "CORP.EXAMPLE", "vault", "restricted-admin"):
    sys.exit(f"FAIL: k's stored login is {row}")
PY

# An older database: version 11's table (this build's, less the seven columns and version 13's five)
# with an rdp row, read by this build's CLI, which upgrades it.
OLD=$W/old
cli old-add target add old --kind rdp --host 10.0.0.4 --port 3389 --user alice --password-ref old-pw \
  --cert-sha256 "$CERT" --realm CORP.EXAMPLE --kdc tcp://kdc.corp.example --spn-host old.corp.example \
  --state-dir "$OLD"
want_rc old-add 0
python3 -I - "$OLD/salsa.db" <<'PY'
import sqlite3
import sys

c = sqlite3.connect(sys.argv[1])
for col in ["rdp_auth", "rdp_kdc", "rdp_kdc_cert_sha256", "rdp_realm", "rdp_spn_host", "rdp_credentials", "rdp_logon",
            "ws_url", "ws_headers", "ws_cert_sha256", "owner", "expires_at"]:
    c.execute(f"ALTER TABLE targets DROP COLUMN {col}")
c.execute("PRAGMA user_version = 11")
c.commit()
PY
# A command that writes upgrades it (a list leaves the store as it is: gate 11's store.sh).
cli old-write target remove not-there --state-dir "$OLD"
want_rc old-write 1
cli old-list target list --json --state-dir "$OLD"
want_rc old-list 0
jq -e '.targets[] | select(.name == "old") | [.auth, .credentials, .logon, .kdc, .realm] == ["ntlm", "vault", "delegate", null, null]' \
  "$W/old-list.out" >/dev/null || fail "an older database's rdp row after the upgrade: $(cat "$W/old-list.out")"
python3 -I -c 'import sqlite3, sys; c = sqlite3.connect(sys.argv[1]); v = c.execute("PRAGMA user_version").fetchone()[0]; sys.exit(0 if v == int(sys.argv[2]) else f"FAIL: upgraded to {v}, want {sys.argv[2]}")' \
  "$OLD/salsa.db" "$STORE_VERSION"
echo "ok: schema 16, and an older rdp row reads as ntlm, vault and delegate"

# --- --dev's config -------------------------------------------------------------------------------------
serve_rc() { # NAME ARGS...: salsa serve --dev for at most 10 s; it must not start
  local name=$1
  shift
  RC=0
  timeout 10 "$SALSA_BIN" serve --dev --listen 127.0.0.1:0 --state-dir "$W/st-$name" \
    --web-root "$REPO_ROOT/web/dist" "$@" >"$W/$name.out" 2>"$W/$name.err" </dev/null || RC=$?
  if grep -q '"event":"listening"' "$W/$name.out"; then fail "$name: salsa serve started: $(cat "$W/$name.out")"; fi
}
bad_config() { # NAME TEXT CONFIG: refused with exit 1, stderr naming TEXT and the target
  local name=$1 text=$2
  printf '%s' "$3" >"$W/$name.toml"
  serve_rc "$name" --config "$W/$name.toml"
  [[ $RC == 1 ]] || fail "$name: salsa serve exited $RC, want 1: $(tail -c 400 "$W/$name.err")"
  grep -qF -- "$text" "$W/$name.err" || fail "$name: stderr doesn't mention '$text': $(tail -c 400 "$W/$name.err")"
  grep -qF 'target "r"' "$W/$name.err" || grep -qF 'target "s"' "$W/$name.err" ||
    fail "$name: the refusal doesn't name the target: $(tail -c 400 "$W/$name.err")"
}
R_HEAD=$'[[target]]\nname = "r"\nkind = "rdp"\nhost = "host9.corp.example"\nport = 3389\n'"cert_sha256 = \"$CERT\""$'\nuser = "alice"\npassword_ref = "r-pw"\n'
bad_config cfg-no-kdc 'needs realm and kdc' "$R_HEAD"
bad_config cfg-no-pin 'kdc_cert_sha256' "$R_HEAD"$'realm = "CORP.EXAMPLE"\nkdc = "https://kdc.corp.example/KdcProxy"\n'
bad_config cfg-bad-kdc 'kdc must be' "$R_HEAD"$'realm = "CORP.EXAMPLE"\nkdc = "udp://kdc.corp.example"\n'
bad_config cfg-ntlm-realm 'realm is for kerberos targets' "$R_HEAD"$'auth = "ntlm"\nrealm = "CORP.EXAMPLE"\n'
bad_config cfg-prompt-user 'user is for vaulted credentials' "$R_HEAD"$'credentials = "prompt"\nrealm = "CORP.EXAMPLE"\nkdc = "tcp://kdc.corp.example"\n'
bad_config cfg-logon 'logon must be' "$R_HEAD"$'realm = "CORP.EXAMPLE"\nkdc = "tcp://kdc.corp.example"\nlogon = "full"\n'
bad_config cfg-ssh-auth 'auth is for rdp targets' \
  "$(printf '[[target]]\nname = "s"\nkind = "ssh"\nhost = "127.0.0.1"\nport = 22\nuser = "alice"\nhost_key_sha256 = "%s"\nauth = "ntlm"\n' "$PIN")"
{
  krb_rdp_toml k 3389 "$CERT" 'user = "alice"' 'password_ref = "k-pw"' 'realm = "corp.example"' \
    'kdc = "https://kdc.corp.example/KdcProxy"' "kdc_cert_sha256 = \"$KPIN\""
  krb_rdp_toml p 3390 "$CERT" 'credentials = "prompt"' 'realm = "CORP.EXAMPLE"' 'kdc = "tcp://kdc.corp.example"'
  krb_rdp_toml n 3391 "$CERT" 'user = "salsa"' 'password_ref = "n-pw"' 'auth = "ntlm"'
} >"$W/good.toml"
salsa_start --config "$W/good.toml"
cli config-list target list --json --state-dir "$SALSA_STATE"
want_rc config-list 0
jq -e --arg k "$KPIN" '[.targets[] | select(.source == "config") | {name, auth, realm, kdc, kdc_cert_sha256, credentials, logon, user}]
    == [{"name": "k", "auth": "kerberos", "realm": "CORP.EXAMPLE", "kdc": "https://kdc.corp.example/KdcProxy",
         "kdc_cert_sha256": $k, "credentials": "vault", "logon": "restricted-admin", "user": "alice"},
        {"name": "n", "auth": "ntlm", "realm": null, "kdc": null, "kdc_cert_sha256": null, "credentials": "vault",
         "logon": "delegate", "user": "salsa"},
        {"name": "p", "auth": "kerberos", "realm": "CORP.EXAMPLE", "kdc": "tcp://kdc.corp.example", "kdc_cert_sha256": null,
         "credentials": "prompt", "logon": "delegate", "user": null}]' "$W/config-list.out" >/dev/null ||
  fail "the config's rdp targets as listed: $(cat "$W/config-list.out")"
salsa_stop || fail "salsa serve didn't stop cleanly"
echo ok

#!/usr/bin/env bash
# Gate 26: rdp targets, black-box.
# - --dev's config: an rdp target missing each required key is refused naming it; an SSH-only key
#   is refused; a bad user or cert_sha256 is refused naming the key; cert_sha256 on an ssh target is
#   refused (on a vnc target it is the VNC server's pin, for VeNCrypt). A good config serves the
#   contract's target_list with kind rdp, and lists the row with its pin.
# - `salsa target add --kind rdp`: its JSON row (user as given, the pin in lowercase without
#   colons, cert_sha256 null on other kinds); each SSH-only flag refused (exit 1, nothing written);
#   --cert-sha256 on an ssh target refused (a vnc target's, with VeNCrypt, is its server's); bad
#   --user and --cert-sha256 refused naming the flag; each missing required flag a usage error
#   (exit 2).
# - The targets table keeps its columns: the pin lives in host_key_sha256.
set -euo pipefail
source "$REPO_ROOT/checks/26-rdp-desktop/lib.sh"
trap cleanup26 EXIT

PIN="SHA256:R5rP/6FhSz8C0UPf7ZfNM2/KxLPVSQBgzSlJvvO4kIg"
CERT=0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef
CERT_COLONS=$(sed 's/../&:/g; s/:$//' <<<"${CERT^^}") # 01:23:…:EF, as FreeRDP prints it

serve_rc() { # NAME ARGS...: salsa serve --dev for at most 10 s; it must not start
  local name=$1
  shift
  RC=0
  timeout 10 "$SALSA_BIN" serve --dev --listen 127.0.0.1:0 --state-dir "$W/st-$name" \
    --web-root "$REPO_ROOT/web/dist" "$@" >"$W/$name.out" 2>"$W/$name.err" </dev/null || RC=$?
  if grep -q '"event":"listening"' "$W/$name.out"; then fail "$name: salsa serve started: $(cat "$W/$name.out")"; fi
}
bad_config() { # NAME TEXT CONFIG...: refused with exit 1, stderr naming TEXT and the target
  local name=$1 text=$2
  shift 2
  printf '%s' "$*" >"$W/$name.toml"
  serve_rc "$name" --config "$W/$name.toml"
  [[ $RC == 1 ]] || fail "$name: salsa serve exited $RC, want 1: $(tail -c 400 "$W/$name.err")"
  grep -qF -- "$text" "$W/$name.err" || fail "$name: stderr doesn't mention '$text': $(tail -c 400 "$W/$name.err")"
  grep -qF 'target "r"' "$W/$name.err" || grep -qF 'target "v"' "$W/$name.err" ||
    fail "$name: the refusal doesn't name the target: $(tail -c 400 "$W/$name.err")"
}

RDP_KEYS='an rdp target takes host, port, user, password_ref, cert_sha256 and tags'
line() { printf '%s = %s\n' "$1" "$2"; }
rdp_lines() { # every key of a good rdp target except $1
  printf '[[target]]\nname = "r"\nkind = "rdp"\n'
  [[ $1 == host ]] || line host '"127.0.0.1"'
  [[ $1 == port ]] || line port 3389
  [[ $1 == user ]] || line user '"CORP\\alice"'
  [[ $1 == password_ref ]] || line password_ref '"r-pw"'
  [[ $1 == cert_sha256 ]] || line cert_sha256 "\"$CERT\""
  line auth '"ntlm"' # NTLM is an opt-in
}

# --- The config's refusals -------------------------------------------------------------------------
for key in host port user password_ref cert_sha256; do
  bad_config "missing-$key" "needs $key" "$(rdp_lines "$key")"
  grep -qF "$RDP_KEYS" "$W/missing-$key.err" || fail "missing-$key: the refusal doesn't list an rdp target's keys"
done
for pair in "host_key_sha256|host_key_sha256 = \"$PIN\"" "max_sessions|max_sessions = 4" \
  "sudo_path|sudo_path = \"/usr/bin/sudo\""; do
  key=${pair%%|*}
  bad_config "ssh-only-$key" "$key is for ssh targets" "$(rdp_lines none)"$'\n'"${pair#*|}"$'\n'
  grep -qF "$RDP_KEYS" "$W/ssh-only-$key.err" || fail "ssh-only-$key: the refusal doesn't list an rdp target's keys"
done
bad_config bad-user user "$(rdp_lines user)"$'\nuser = "a\\\\b\\\\c"\n'
bad_config bad-cert cert_sha256 "$(rdp_lines cert_sha256)"$'\ncert_sha256 = "abc"\n'
bad_config ssh-cert 'cert_sha256 is for rdp and vnc targets' \
  $'[[target]]\nname = "v"\nkind = "ssh"\nhost = "127.0.0.1"\nport = 22\nuser = "u"\n'"host_key_sha256 = \"$PIN\""$'\n'"cert_sha256 = \"$CERT\""$'\n'

# --- A good config -----------------------------------------------------------------------------------
{
  rdp_lines none
  printf 'tags = ["lab"]\n\n'
  vnc_toml v 5999
} >"$W/good.toml"
salsa_start --config "$W/good.toml"
curl -sSk -o "$W/targets.json" "$SALSA_URL/api/v1/targets" || fail "GET /api/v1/targets failed"
jq -e '.items == [{"name": "r", "kind": "rdp", "host": "127.0.0.1", "group": null}, {"name": "v", "kind": "vnc", "host": "127.0.0.1", "group": null}] and .next_cursor == null' "$W/targets.json" >/dev/null ||
  fail "target_list: $(cat "$W/targets.json"), want r (rdp) and v (vnc)"
cli config-list target list --json --state-dir "$SALSA_STATE"
want_rc config-list 0
jq -e --arg c "$CERT" '.targets[] | select(.name == "r") == {"name": "r", "kind": "rdp", "host": "127.0.0.1",
    "port": 3389, "user": "CORP\\alice", "principal": null, "host_key_sha256": null, "host_ca": null,
    "max_sessions": null, "sudo_path": null, "password_ref": "r-pw", "osc52": null, "osc8_schemes": null,
    "roles": [], "tags": ["lab"], "source": "config", "cert_sha256": $c, "clipboard": "both",
    "clipboard_max_bytes": 1048576, "audio": "on", "auth": "ntlm", "kdc": null,
    "kdc_cert_sha256": null, "realm": null, "spn_host": null, "credentials": "vault", "logon": "delegate",
    "url": null, "headers": null, "owner": null, "expires_at": null}' "$W/config-list.out" >/dev/null ||
  fail "the config's rdp target as listed: $(cat "$W/config-list.out")"
jq -e '.targets[] | select(.name == "v") | .cert_sha256 == null' "$W/config-list.out" >/dev/null ||
  fail "a vnc row's cert_sha256 isn't null: $(cat "$W/config-list.out")"
salsa_stop || fail "salsa serve didn't stop cleanly"

# --- The CLI -----------------------------------------------------------------------------------------
STATE=$W/cli
listed() { cli list target list --json --state-dir "$STATE" && jq -c '[.targets[] | [.name, .kind]]' "$W/list.out"; }
cli add-r target add r2 --kind rdp --host 10.0.0.5 --port 3390 --user 'alice@corp.example' --password-ref r2-pw \
  --cert-sha256 "$CERT_COLONS" --auth ntlm --role ops --tag lab --state-dir "$STATE"
want_rc add-r 0
[[ $(cat "$W/add-r.out") == "added target r2" ]] || fail "add printed '$(cat "$W/add-r.out")'"
cli list target list --json --state-dir "$STATE"
want_rc list 0
jq -e --arg c "$CERT" '.targets == [{"name": "r2", "kind": "rdp", "host": "10.0.0.5", "port": 3390,
    "user": "alice@corp.example", "principal": null, "host_key_sha256": null, "host_ca": null,
    "max_sessions": null, "sudo_path": null, "password_ref": "r2-pw", "osc52": null, "osc8_schemes": null,
    "roles": ["ops"], "tags": ["lab"], "source": "cli", "cert_sha256": $c, "clipboard": "both",
    "clipboard_max_bytes": 1048576, "audio": "on", "auth": "ntlm", "kdc": null,
    "kdc_cert_sha256": null, "realm": null, "spn_host": null, "credentials": "vault", "logon": "delegate",
    "url": null, "headers": null, "owner": null, "expires_at": null}]' "$W/list.out" >/dev/null ||
  fail "target list --json: $(cat "$W/list.out")"
cli table target list --state-dir "$STATE"
want_rc table 0
grep -E '^r2 ' "$W/table.out" | grep -qF 'alice@corp.example' ||
  fail "the table's r2 row doesn't show its user: $(cat "$W/table.out")"

before=$(listed)
RDP_FLAGS='--host, --port, --user, --password-ref, --cert-sha256, --role and --tag'
rdp_add() { # NAME EXTRA...: an otherwise good rdp add of r3
  local name=$1
  shift
  cli "$name" target add r3 --kind rdp --host 10.0.0.7 --port 3389 --user u --password-ref r3-pw \
    --cert-sha256 "$CERT" "$@" --state-dir "$STATE"
}
for pair in "--host-key|$PIN" "--max-sessions|4" "--sudo-path|/usr/bin/sudo" "--osc52|deny" "--osc8-scheme|https"; do
  flag=${pair%%|*}
  rdp_add "bad$flag" "$flag" "${pair#*|}"
  want_rc "bad$flag" 1
  grep -q '^salsa target: ' "$W/bad$flag.err" || fail "$flag: stderr doesn't start 'salsa target: ': $(cat "$W/bad$flag.err")"
  grep -qF -- "$flag is for ssh targets" "$W/bad$flag.err" || fail "$flag: the refusal doesn't name it: $(cat "$W/bad$flag.err")"
  grep -qF -- "$RDP_FLAGS" "$W/bad$flag.err" || fail "$flag: the refusal doesn't list an rdp target's flags: $(cat "$W/bad$flag.err")"
  [[ $(listed) == "$before" ]] || fail "$flag: a refused add changed the inventory"
done
cli ssh-cert target add v3 --host 10.0.0.7 --port 22 --user u --host-key "$PIN" --cert-sha256 "$CERT" --state-dir "$STATE"
want_rc ssh-cert 1
grep -qF -- '--cert-sha256 is for rdp and vnc targets' "$W/ssh-cert.err" || fail "--cert-sha256 on ssh: $(cat "$W/ssh-cert.err")"
for pair in "user|a\\b\\c" "user|\\alice" "user|" "cert|${CERT:0:62}" "cert|${CERT:0:63}g"; do
  what=${pair%%|*}
  value=${pair#*|}
  if [[ $what == user ]]; then
    cli bad-user target add r3 --kind rdp --host 10.0.0.7 --port 3389 --user "$value" --password-ref r3-pw \
      --cert-sha256 "$CERT" --state-dir "$STATE"
    want_rc bad-user 1
    grep -qF -- '--user must be' "$W/bad-user.err" || fail "--user '$value': $(cat "$W/bad-user.err")"
  else
    cli bad-cert target add r3 --kind rdp --host 10.0.0.7 --port 3389 --user u --password-ref r3-pw \
      --cert-sha256 "$value" --state-dir "$STATE"
    want_rc bad-cert 1
    grep -qF -- "--cert-sha256 must be the certificate's SHA-256" "$W/bad-cert.err" ||
      fail "--cert-sha256 '$value': $(cat "$W/bad-cert.err")"
  fi
done
cli no-user target add r3 --kind rdp --host 10.0.0.7 --port 3389 --password-ref p --cert-sha256 "$CERT" --state-dir "$STATE"
want_rc no-user 2
cli no-ref target add r3 --kind rdp --host 10.0.0.7 --port 3389 --user u --cert-sha256 "$CERT" --state-dir "$STATE"
want_rc no-ref 2
cli no-cert target add r3 --kind rdp --host 10.0.0.7 --port 3389 --user u --password-ref p --state-dir "$STATE"
want_rc no-cert 2
[[ $(listed) == "$before" ]] || fail "a refused add changed the inventory"

# The pin is stored in the host_key_sha256 column: there is no column of its own for it. Then come
# two columns, the clipboard policy, seven more, an rdp target's login fields, and five more,
# WebSocket and sandbox targets'.
python3 -I - "$STATE/salsa.db" "$CERT" <<'PY'
import sqlite3
import sys

c = sqlite3.connect(sys.argv[1])
cols = [r[1] for r in c.execute("PRAGMA table_info(targets)")]
want = ["name", "kind", "host", "port", "user", "host_key_sha256", "max_sessions", "sudo_path", "osc52",
        "osc8_schemes", "source", "created_at", "updated_at", "host_ca", "password_ref", "tags",
        "clipboard", "clipboard_max_bytes", "rdp_auth", "rdp_kdc", "rdp_kdc_cert_sha256", "rdp_realm",
        "rdp_spn_host", "rdp_credentials", "rdp_logon", "ws_url", "ws_headers", "ws_cert_sha256", "owner",
        "expires_at"]
if cols != want:
    sys.exit(f"targets' columns are {cols}, want {want}")
row = c.execute("SELECT kind, user, host_key_sha256, host_ca FROM targets WHERE name = 'r2'").fetchone()
if row != ("rdp", "alice@corp.example", sys.argv[2], ""):
    sys.exit(f"r2's row is {row}")
PY
echo ok

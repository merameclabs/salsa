#!/usr/bin/env bash
# Gate 24: vnc targets, black-box.
# - --dev's config: a vnc target with an SSH-only key, or a bad password_ref, or no port, is refused
#   naming the key; an ssh target without user is refused; an rdp target with only a host and a port
#   is refused (because it lacks user, password_ref and cert_sha256, naming rdp). A good config
#   serves the contract's target_list with kind vnc, and lists the target with the SSH-only keys
#   null (and cert_sha256 null). For VNC's Apple Remote Desktop authentication, a vnc target takes
#   user, which needs password_ref, from the config and from the CLI.
# - `salsa target add --kind vnc`: its JSON and table rows; each SSH-only flag refused (exit 1,
#   `salsa target: FLAG is for ssh targets`, nothing written); --kind rdp without --user,
#   --password-ref and --cert-sha256 and an ssh target without --user exit 2; --replace
#   turns an ssh target into a vnc one.
set -euo pipefail
source "$REPO_ROOT/checks/24-vnc-desktop/lib.sh"
trap cleanup24 EXIT

PIN="SHA256:R5rP/6FhSz8C0UPf7ZfNM2/KxLPVSQBgzSlJvvO4kIg"

# serve_rc NAME ARGS...: salsa serve --dev with ARGS for at most 10 s; RC is its status, and it
# must not have started.
serve_rc() {
  local name=$1
  shift
  RC=0
  timeout 10 "$SALSA_BIN" serve --dev --listen 127.0.0.1:0 --state-dir "$W/st-$name" \
    --web-root "$REPO_ROOT/web/dist" "$@" >"$W/$name.out" 2>"$W/$name.err" </dev/null || RC=$?
  if grep -q '"event":"listening"' "$W/$name.out"; then fail "$name: salsa serve started: $(cat "$W/$name.out")"; fi
}
want_err() { # NAME RC TEXT
  [[ $RC == "$2" ]] || fail "$1: salsa serve exited $RC, want $2. stderr: $(tail -c 400 "$W/$1.err")"
  grep -qF -- "$3" "$W/$1.err" || fail "$1: stderr doesn't mention '$3': $(tail -c 400 "$W/$1.err")"
}

VNC_HEAD=$'[[target]]\nname = "v"\nkind = "vnc"\nhost = "127.0.0.1"\nport = 5999\n'

# --- The config's refusals -------------------------------------------------------------------------
bad_config() { # NAME WANT TEXT
  printf '%s' "$3" >"$W/$1.toml"
  serve_rc "$1" --config "$W/$1.toml"
  want_err "$1" 1 "$2"
}
for pair in "host_key_sha256|host_key_sha256 = \"$PIN\"" \
  "host_ca|host_ca = \"ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIDvJ7zBHQ/WZUNvyK40kqkDdFH3XvDpYBDzaV4LQ8Ksj\"" \
  "max_sessions|max_sessions = 4" "sudo_path|sudo_path = \"/usr/bin/sudo\"" \
  "private_key_file|private_key_file = \"/k\""; do
  key=${pair%%|*}
  bad_config "vnc-$key" "$key is for ssh targets" "$VNC_HEAD${pair#*|}"$'\n'
  grep -qF 'a vnc target takes host, port, user, password_ref, cert_sha256 and tags' "$W/vnc-$key.err" ||
    fail "vnc-$key: the refusal doesn't list a vnc target's keys: $(tail -c 400 "$W/vnc-$key.err")"
  grep -qF 'target "v"' "$W/vnc-$key.err" || fail "vnc-$key: the refusal doesn't name the target: $(tail -c 400 "$W/vnc-$key.err")"
done
bad_config vnc-terminal "terminal is for ssh targets" "$VNC_HEAD"$'\n[target.terminal]\nosc52 = "deny"\n'
bad_config vnc-ref password_ref "$VNC_HEAD"$'password_ref = "Bad_Ref"\n'
# A user is for Apple Remote Desktop authentication (macOS), which sends it with the password.
bad_config vnc-user 'user needs password_ref' "$VNC_HEAD"$'user = "u"\n'
bad_config vnc-port port $'[[target]]\nname = "v"\nkind = "vnc"\nhost = "127.0.0.1"\n'
bad_config ssh-user 'needs user' "$(printf '[[target]]\nname = "s"\nkind = "ssh"\nhost = "127.0.0.1"\nport = 22\nhost_key_sha256 = "%s"\n' "$PIN")"
bad_config rdp rdp $'[[target]]\nname = "r"\nkind = "rdp"\nhost = "127.0.0.1"\nport = 3389\n'

# --- A good config -----------------------------------------------------------------------------------
{
  vnc_toml v 5999
  printf 'password_ref = "v-pw"\ntags = ["lab"]\n\n'
  printf '[[target]]\nname = "s"\nkind = "ssh"\nhost = "127.0.0.1"\nport = 22\nuser = "u"\nhost_key_sha256 = "%s"\n' "$PIN"
} >"$W/good.toml"
salsa_start --config "$W/good.toml"
curl -sSk -o "$W/targets.json" "$SALSA_URL/api/v1/targets" || fail "GET /api/v1/targets failed"
jq -e '.items == [{"name": "s", "kind": "ssh", "host": "127.0.0.1", "group": null}, {"name": "v", "kind": "vnc", "host": "127.0.0.1", "group": null}] and .next_cursor == null' "$W/targets.json" >/dev/null ||
  fail "target_list: $(cat "$W/targets.json"), want s (ssh) and v (vnc)"
cli config-list target list --json --state-dir "$SALSA_STATE"
want_rc config-list 0
jq -e '.targets[] | select(.name == "v") == {"name": "v", "kind": "vnc", "host": "127.0.0.1", "port": 5999,
    "user": null, "principal": null, "host_key_sha256": null, "host_ca": null, "max_sessions": null,
    "sudo_path": null, "password_ref": "v-pw", "osc52": null, "osc8_schemes": null, "roles": [],
    "tags": ["lab"], "source": "config", "cert_sha256": null, "clipboard": "both",
    "clipboard_max_bytes": 1048576, "audio": null, "auth": null, "kdc": null,
    "kdc_cert_sha256": null, "realm": null, "spn_host": null, "credentials": null, "logon": null,
    "url": null, "headers": null, "owner": null, "expires_at": null}' "$W/config-list.out" >/dev/null ||
  fail "the config's vnc target as listed: $(cat "$W/config-list.out")"
salsa_stop || fail "salsa serve didn't stop cleanly"

# --- The CLI -----------------------------------------------------------------------------------------
STATE=$W/cli
listed() { cli list target list --json --state-dir "$STATE" && jq -c '[.targets[] | [.name, .kind]]' "$W/list.out"; }
cli add-v2 target add v2 --kind vnc --host 10.0.0.5 --port 5901 --password-ref v2-pw --role ops --tag lab \
  --state-dir "$STATE"
want_rc add-v2 0
[[ $(cat "$W/add-v2.out") == "added target v2" ]] || fail "add printed '$(cat "$W/add-v2.out")'"
cli list target list --json --state-dir "$STATE"
want_rc list 0
jq -e '.targets == [{"name": "v2", "kind": "vnc", "host": "10.0.0.5", "port": 5901, "user": null,
    "principal": null, "host_key_sha256": null, "host_ca": null, "max_sessions": null, "sudo_path": null,
    "password_ref": "v2-pw", "osc52": null, "osc8_schemes": null, "roles": ["ops"], "tags": ["lab"],
    "source": "cli", "cert_sha256": null, "clipboard": "both", "clipboard_max_bytes": 1048576, "audio": null, "auth": null, "kdc": null,
    "kdc_cert_sha256": null, "realm": null, "spn_host": null, "credentials": null, "logon": null,
    "url": null, "headers": null, "owner": null, "expires_at": null}]' "$W/list.out" >/dev/null ||
  fail "target list --json: $(cat "$W/list.out")"
cli table target list --state-dir "$STATE"
want_rc table 0
awk '$1 == "v2" && $3 == "-" && $4 == "-" { found = 1 } END { exit !found }' "$W/table.out" ||
  fail "the table's v2 row should show - for USER and PRINCIPAL: $(cat "$W/table.out")"

before=$(listed)
cp "$REPO_ROOT/checks/24-vnc-desktop/lib.sh" "$W/not-a-ca.pub" # any file: refused before it is read
for pair in "--host-key|$PIN" "--host-ca|$W/not-a-ca.pub" "--max-sessions|4" "--sudo-path|/usr/bin/sudo" \
  "--osc52|deny" "--osc8-scheme|https"; do
  flag=${pair%%|*}
  cli "bad$flag" target add v3 --kind vnc --host 10.0.0.7 --port 5900 "$flag" "${pair#*|}" --state-dir "$STATE"
  want_rc "bad$flag" 1
  grep -q '^salsa target: ' "$W/bad$flag.err" || fail "$flag: stderr doesn't start 'salsa target: ': $(cat "$W/bad$flag.err")"
  grep -qF -- "$flag is for ssh targets" "$W/bad$flag.err" || fail "$flag: the refusal doesn't name it: $(cat "$W/bad$flag.err")"
  grep -qF -- '--host, --port, --user, --password-ref, --cert-sha256, --role and --tag' "$W/bad$flag.err" ||
    fail "$flag: the refusal doesn't list a vnc target's flags: $(cat "$W/bad$flag.err")"
  [[ $(listed) == "$before" ]] || fail "$flag: a refused add changed the inventory"
done
cli bad-user target add v3 --kind vnc --host 10.0.0.7 --port 5900 --user u --state-dir "$STATE"
want_rc bad-user 1
grep -qF -- '--user needs --password-ref' "$W/bad-user.err" || fail "a vnc target's --user without --password-ref: $(cat "$W/bad-user.err")"
cli empty-user target add v3 --kind vnc --host 10.0.0.7 --port 5900 --user "" --password-ref v3-pw --state-dir "$STATE"
want_rc empty-user 1
grep -qF -- '--user is ""; it must be 1 to 63 bytes' "$W/empty-user.err" ||
  fail "a vnc target's empty --user: $(cat "$W/empty-user.err")"
cli bad-port target add v3 --kind vnc --host 10.0.0.7 --port 0 --state-dir "$STATE"
want_rc bad-port 1
grep -qF -- --port "$W/bad-port.err" || fail "a vnc target's bad --port: $(cat "$W/bad-port.err")"
cli bad-ref target add v3 --kind vnc --host 10.0.0.7 --port 5900 --password-ref Bad_Ref --state-dir "$STATE"
want_rc bad-ref 1
grep -qF -- --password-ref "$W/bad-ref.err" || fail "a vnc target's bad --password-ref: $(cat "$W/bad-ref.err")"
cli rdp target add r --kind rdp --host 10.0.0.8 --port 3389 --state-dir "$STATE"
want_rc rdp 2
cli no-user target add s --host 10.0.0.9 --port 22 --host-key "$PIN" --state-dir "$STATE"
want_rc no-user 2
[[ $(listed) == "$before" ]] || fail "a refused add changed the inventory"

# A vnc target with a user (Apple Remote Desktop): listed with it, and no principal.
cli add-mac target add mac --kind vnc --host 10.0.0.12 --port 5900 --user "Ada Example" --password-ref mac-pw \
  --state-dir "$STATE"
want_rc add-mac 0
cli list target list --json --state-dir "$STATE"
jq -e '.targets[] | select(.name == "mac") | .user == "Ada Example" and .principal == null
    and .password_ref == "mac-pw"' "$W/list.out" >/dev/null || fail "the vnc target with a user: $(cat "$W/list.out")"

# A vnc target with its server's certificate pin (VNC VeNCrypt): listed lowercased; a bad one refused.
CERT=$(printf '0123456789abcdef%.0s' 1 2 3 4)
cli add-tls target add tls --kind vnc --host 10.0.0.13 --port 5901 --password-ref tls-pw \
  --cert-sha256 "${CERT^^}" --state-dir "$STATE"
want_rc add-tls 0
cli list target list --json --state-dir "$STATE"
jq -e --arg c "$CERT" '.targets[] | select(.name == "tls") | .cert_sha256 == $c and .host_key_sha256 == null' \
  "$W/list.out" >/dev/null || fail "the vnc target with a pin: $(cat "$W/list.out")"
cli bad-pin target add v3 --kind vnc --host 10.0.0.7 --port 5900 --cert-sha256 abc --state-dir "$STATE"
want_rc bad-pin 1
grep -qF -- "--cert-sha256 must be the certificate's SHA-256" "$W/bad-pin.err" ||
  fail "a vnc target's bad --cert-sha256: $(cat "$W/bad-pin.err")"

# --replace from ssh to vnc.
cli add-a target add a --host 10.0.0.10 --port 22 --user alice --host-key "$PIN" --role ops --state-dir "$STATE"
want_rc add-a 0
cli replace target add a --kind vnc --host 10.0.0.11 --port 5900 --role lab --replace --state-dir "$STATE"
want_rc replace 0
[[ $(cat "$W/replace.out") == "replaced target a" ]] || fail "--replace printed '$(cat "$W/replace.out")'"
cli list target list --json --state-dir "$STATE"
jq -e '.targets[] | select(.name == "a") | .kind == "vnc" and .host == "10.0.0.11" and .port == 5900
    and .user == null and .principal == null and .host_key_sha256 == null and .roles == ["lab"]' \
  "$W/list.out" >/dev/null || fail "after --replace: $(cat "$W/list.out")"
echo ok

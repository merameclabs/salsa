#!/usr/bin/env bash
# Gate 29: a desktop target's clipboard policy, black-box, through the CLI and the dev config.
# - salsa target add: --clipboard and --clipboard-max-bytes on vnc and rdp targets, their defaults,
#   and both as null for an ssh target, in `target list --json`.
# - Refused on an ssh target (exit 1, naming the flag); a policy that isn't one of the four, and a
#   size of 0 or over 1 MiB, are usage errors (exit 2). A refused add changes nothing.
# - target.added's audit detail carries the policy.
# - The config: both keys on a vnc and an rdp target, as listed; refused on an ssh target; a bad
#   policy and a bad size refused, naming the key.
# The store's upgrade to version 11 is gate 11's store.sh, and the Rust test
# store_migrates_v10_targets_to_clipboard_both.
set -euo pipefail
source "$REPO_ROOT/checks/29-keyboard-and-clipboard-basics/lib.sh"
trap cleanup29 EXIT

PIN="SHA256:R5rP/6FhSz8C0UPf7ZfNM2/KxLPVSQBgzSlJvvO4kIg"
CERT=$(printf '%064d' 0)
STATE=$W/inventory
listed() { "$SALSA_BIN" target list --json --state-dir "$STATE" 2>/dev/null | jq -cS .; }
policy_of() { # FILE NAME: the target's [clipboard, clipboard_max_bytes]
  jq -c --arg n "$2" '.targets[] | select(.name == $n) | [.clipboard, .clipboard_max_bytes]' "$1"
}

# --- The CLI ------------------------------------------------------------------------------------------
cli v-default target add v-default --kind vnc --host 10.0.0.5 --port 5900 --state-dir "$STATE"
want_rc v-default 0
cli v-narrow target add v-narrow --kind vnc --host 10.0.0.5 --port 5901 --clipboard to-remote \
  --clipboard-max-bytes 4096 --state-dir "$STATE"
want_rc v-narrow 0
cli r-off target add r-off --kind rdp --host 10.0.0.6 --port 3389 --user alice --password-ref r-off-pw \
  --cert-sha256 "$CERT" --auth ntlm --clipboard off --state-dir "$STATE"
want_rc r-off 0
cli r-from target add r-from --kind rdp --host 10.0.0.6 --port 3390 --user alice --password-ref r-from-pw \
  --cert-sha256 "$CERT" --auth ntlm --clipboard from-remote --clipboard-max-bytes 1048576 --state-dir "$STATE"
want_rc r-from 0
cli s target add s --host 10.0.0.7 --port 22 --user alice --host-key "$PIN" --state-dir "$STATE"
want_rc s 0
cli list target list --json --state-dir "$STATE"
want_rc list 0
[[ $(policy_of "$W/list.out" v-default) == '["both",1048576]' ]] || fail "v-default's policy: $(policy_of "$W/list.out" v-default)"
[[ $(policy_of "$W/list.out" v-narrow) == '["to-remote",4096]' ]] || fail "v-narrow's policy: $(policy_of "$W/list.out" v-narrow)"
[[ $(policy_of "$W/list.out" r-off) == '["off",1048576]' ]] || fail "r-off's policy: $(policy_of "$W/list.out" r-off)"
[[ $(policy_of "$W/list.out" r-from) == '["from-remote",1048576]' ]] || fail "r-from's policy: $(policy_of "$W/list.out" r-from)"
[[ $(policy_of "$W/list.out" s) == '[null,null]' ]] || fail "an ssh target's policy isn't null: $(policy_of "$W/list.out" s)"
jq -e '.targets[] | select(.name == "s") | has("clipboard") and has("clipboard_max_bytes")' "$W/list.out" >/dev/null ||
  fail "an ssh target's object lacks the two members: $(cat "$W/list.out")"

# Refusals: nothing changes.
before=$(listed)
for pair in "--clipboard|both" "--clipboard-max-bytes|4096"; do
  flag=${pair%%|*}
  cli "ssh$flag" target add s2 --host 10.0.0.8 --port 22 --user alice --host-key "$PIN" "$flag" "${pair#*|}" --state-dir "$STATE"
  want_rc "ssh$flag" 1
  grep -q '^salsa target: ' "$W/ssh$flag.err" || fail "$flag on ssh: stderr doesn't start 'salsa target: ': $(cat "$W/ssh$flag.err")"
  grep -qF -- "$flag is for vnc and rdp targets" "$W/ssh$flag.err" || fail "$flag on ssh: $(cat "$W/ssh$flag.err")"
done
for pair in "--clipboard|sideways" "--clipboard-max-bytes|0" "--clipboard-max-bytes|1048577" "--clipboard-max-bytes|many"; do
  flag=${pair%%|*}
  cli usage target add v3 --kind vnc --host 10.0.0.9 --port 5900 "$flag" "${pair#*|}" --state-dir "$STATE"
  want_rc usage 2
  grep -qF -- "$flag" "$W/usage.err" || fail "$flag ${pair#*|}: the usage error doesn't name the flag: $(cat "$W/usage.err")"
done
[[ $(listed) == "$before" ]] || fail "a refused add changed the inventory"

# The audit entry.
cli audit audit list --json --limit 0 --state-dir "$STATE"
want_rc audit 0
jq -e '[.entries[] | select(.action == "target.added" and .subject == "v-narrow")] | length == 1
    and .[0].detail.clipboard == "to-remote" and .[0].detail.clipboard_max_bytes == 4096' "$W/audit.out" >/dev/null ||
  fail "target.added for v-narrow: $(jq -c '[.entries[] | select(.subject == "v-narrow")]' "$W/audit.out")"
jq -e '[.entries[] | select(.action == "target.added" and .subject == "s")] | length == 1
    and (.[0].detail | (has("clipboard") | not) or .clipboard == null)' "$W/audit.out" >/dev/null ||
  fail "target.added for the ssh target carries a clipboard policy: $(jq -c '[.entries[] | select(.subject == "s")]' "$W/audit.out")"

# --- The config ---------------------------------------------------------------------------------------
serve_rc() { # NAME ARGS...: salsa serve --dev for at most 10 s; RC is its status, and it must not have started
  local name=$1
  shift
  RC=0
  timeout 10 "$SALSA_BIN" serve --dev --listen 127.0.0.1:0 --state-dir "$W/st-$name" \
    --web-root "$REPO_ROOT/web/dist" "$@" >"$W/$name.out" 2>"$W/$name.err" </dev/null || RC=$?
  if grep -q '"event":"listening"' "$W/$name.out"; then fail "$name: salsa serve started: $(cat "$W/$name.out")"; fi
}
bad_config() { # NAME TEXT... (each must be in stderr) -- reads the config on stdin
  local name=$1 text
  shift
  cat >"$W/$name.toml"
  serve_rc "$name" --config "$W/$name.toml"
  [[ $RC == 1 ]] || fail "$name: salsa serve exited $RC, want 1. stderr: $(tail -c 400 "$W/$name.err")"
  for text in "$@"; do
    grep -qF -- "$text" "$W/$name.err" || fail "$name: stderr doesn't mention '$text': $(tail -c 400 "$W/$name.err")"
  done
}
bad_config ssh-clipboard 'target "s"' 'clipboard is for vnc and rdp targets' <<EOF2
[[target]]
name = "s"
kind = "ssh"
host = "127.0.0.1"
port = 22
user = "u"
host_key_sha256 = "$PIN"
clipboard = "both"
EOF2
bad_config ssh-max 'target "s"' 'clipboard_max_bytes is for vnc and rdp targets' <<EOF2
[[target]]
name = "s"
kind = "ssh"
host = "127.0.0.1"
port = 22
user = "u"
host_key_sha256 = "$PIN"
clipboard_max_bytes = 4096
EOF2
bad_config vnc-policy clipboard < <(clip_toml v 5999 sideways)
bad_config vnc-zero clipboard_max_bytes < <(clip_toml v 5999 both 0)
bad_config vnc-big clipboard_max_bytes < <(clip_toml v 5999 both 1048577)

{
  clip_toml v 5999 from-remote 2048
  vnc_toml w 5998
  rdp_toml r 3389 "$CERT" r-pw alice
  # Still inside r's table: a blank line doesn't end a TOML table.
  printf 'clipboard = "to-remote"\n\n'
} >"$W/good.toml"
salsa_start --config "$W/good.toml"
cli config-list target list --json --state-dir "$SALSA_STATE"
want_rc config-list 0
[[ $(policy_of "$W/config-list.out" v) == '["from-remote",2048]' ]] || fail "the config's v: $(policy_of "$W/config-list.out" v)"
[[ $(policy_of "$W/config-list.out" w) == '["both",1048576]' ]] || fail "the config's w (defaults): $(policy_of "$W/config-list.out" w)"
[[ $(policy_of "$W/config-list.out" r) == '["to-remote",1048576]' ]] || fail "the config's r: $(policy_of "$W/config-list.out" r)"
salsa_stop || fail "salsa serve didn't stop cleanly"
echo ok

# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Gate 29's helpers, on top of gate 26's (rdp testenvs), which sit on gates 25's, 24's (vnc
# testenvs, `x11`, desktop probes), 09's and 05's:
#
#   clip_toml NAME PORT POLICY [MAX]   a [[target]] table of kind vnc on 127.0.0.1:PORT with
#                                      clipboard = POLICY, and clipboard_max_bytes = MAX if given
#   x_get NAME [SELECTION]             the testenv's X selection (default clipboard), raw bytes;
#                                      nothing when no client owns it
#   x_holds NAME TEXT [SELECTION]      true when the selection is exactly TEXT
#   x_set NAME PRINTF_FORMAT           makes xclip the owner of the testenv's CLIPBOARD, holding
#                                      what `printf FORMAT` prints (so \351 is one Latin-1 byte)
#   audit_entries FILE                 the audit log as JSON in FILE ({"entries": [...]}), in order
#   clip_entries FILE SESSION          the session's clipboard.* entries, as a compact JSON list of
#                                      [action, direction, bytes, reason]
#   cleanup29                          the EXIT trap: the xclips, then gate 26's cleanup
source "$REPO_ROOT/checks/26-rdp-desktop/lib.sh"

command -v xclip >/dev/null || fail "xclip isn't on PATH: the dev shell provides it"
XCLIPS=()

clip_toml() { # NAME PORT POLICY [MAX]
  printf '[[target]]\nname = "%s"\nkind = "vnc"\nhost = "127.0.0.1"\nport = %s\nclipboard = "%s"\n' "$1" "$2" "$3"
  if [[ -n ${4:-} ]]; then printf 'clipboard_max_bytes = %s\n' "$4"; fi
  printf '\n'
}

x_get() { # NAME [SELECTION]
  x11 "$1" timeout 5 xclip -o -selection "${2:-clipboard}" 2>/dev/null || true
}

x_holds() { # NAME TEXT [SELECTION]
  [[ $(x_get "$1" "${3:-clipboard}") == "$2" ]]
}

x_set() { # NAME PRINTF_FORMAT
  # xclip stays in the foreground (-quiet), as the selection's owner, until another client takes
  # the selection or cleanup29 kills it.
  # shellcheck disable=SC2059  # the format is the caller's, on purpose
  printf "$2" >"$W/x-set.bytes"
  x11 "$1" xclip -quiet -i -selection clipboard <"$W/x-set.bytes" >/dev/null 2>&1 &
  XCLIPS+=("$!")
}

audit_entries() { # FILE
  "$SALSA_BIN" audit list --json --limit 0 --state-dir "$SALSA_STATE" >"$1" 2>"$1.err" ||
    fail "salsa audit list: $(head -c 400 "$1.err")"
}

clip_entries() { # FILE SESSION
  jq -c --arg s "$2" '[.entries[] | select(.subject == $s and (.action | startswith("clipboard.")))
    | [.action, .detail.direction, .detail.bytes, (.detail.reason // null)]]' "$1"
}

cleanup29() {
  local p
  for p in "${XCLIPS[@]}"; do kill "$p" 2>/dev/null || true; done
  cleanup26
}

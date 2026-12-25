#!/usr/bin/env bash
# The Windows client's download: tools/client/bundle.sh serves a Windows build as it is only when it
# is an x86-64 PE program of salsa-client's that imports Windows' own DLLs alone, so that it runs on
# a stock Windows. On stand-ins (fake_pe.py), as no check here cross-builds the client:
# - one importing kernel32.dll and the UCRT's api-ms-win-crt-* becomes
#   DIR/salsa-client-windows-x86_64.exe, byte for byte, readable by all (0644), with the
#   repository's LICENSE, NOTICE and THIRD-PARTY-NOTICES beside it;
# - one importing vcruntime140.dll (the Visual C++ runtime, which a stock Windows lacks) is refused
#   with that DLL's name, and so are a 32-bit x86 program and one that isn't salsa-client: none
#   leaves a file in DIR.
set -euo pipefail
C=$(dirname "$0")
W=$(mktemp -d "${GATE_TMP:-/tmp}/client-pe.XXXXXX")
trap 'rm -rf "$W"' EXIT
fail() {
  echo "client-pe: $*" >&2
  exit 1
}
pe() { python3 -I "$C/fake_pe.py" "$@"; }
bundle() { "$REPO_ROOT/tools/client/bundle.sh" --bin "$1" --out "$2"; }

pe "$W/good.exe" --imports KERNEL32.dll,api-ms-win-crt-runtime-l1-1-0.dll,ws2_32.dll
bundle "$W/good.exe" "$W/out" >"$W/good.log" 2>&1 || fail "refused a build of Windows' own DLLs: $(cat "$W/good.log")"
cmp -s "$W/good.exe" "$W/out/salsa-client-windows-x86_64.exe" || fail "the download isn't the build, byte for byte"
[[ $(stat -c %a "$W/out/salsa-client-windows-x86_64.exe") == 644 ]] || fail "the download isn't 0644"
for f in LICENSE NOTICE THIRD-PARTY-NOTICES; do
  cmp -s "$REPO_ROOT/$f" "$W/out/$f" || fail "the repository's $f isn't beside the download"
done

refused() { # NAME WANT FAKE_PE_ARGS…: bundle.sh refuses it, saying WANT, and writes nothing.
  local name=$1 want=$2
  shift 2
  pe "$W/$name.exe" "$@"
  if bundle "$W/$name.exe" "$W/$name" >"$W/$name.log" 2>&1; then
    fail "bundled $name: $(cat "$W/$name.log")"
  fi
  grep -qF "$want" "$W/$name.log" || fail "$name refused without '$want': $(cat "$W/$name.log")"
  [[ -z $(find "$W/$name" -type f 2>/dev/null) ]] || fail "$name left a file: $(find "$W/$name" -type f)"
}
refused vcruntime 'imports vcruntime140.dll' --imports kernel32.dll,VCRUNTIME140.dll
refused x86 "isn't an x86-64 Windows program" --imports kernel32.dll --machine 0x14c
refused other "isn't salsa-client" --imports kernel32.dll --no-marker
echo "client-pe: ok"

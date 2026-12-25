#!/usr/bin/env bash
# The Salsa client's download: what `[client] downloads` serves at
# `/download/salsa-client-linux-ARCH`, for a computer that runs no Nix.
#
#   tools/client/bundle.sh --bin SALSA_CLIENT --out DIR
#
# Writes DIR/salsa-client-linux-ARCH: SALSA_CLIENT stripped, with the distributions' own ELF
# interpreter (/lib/ld-linux-aarch64.so.1, /lib64/ld-linux-x86-64.so.2) and no RUNPATH. It needs
# only what every glibc distribution has: libc, libm and libgcc_s, glibc 2.34 or newer (Ubuntu
# 22.04, Debian 12, RHEL 9 and Amazon Linux 2023 on), which the script checks. The architecture is
# the one SALSA_CLIENT was built for. Other files in DIR are left as they are, so one DIR holds each
# architecture's build. Needs objcopy, patchelf and readelf (the dev shell has them).
#
# A Windows build (`cargo zigbuild --target x86_64-pc-windows-gnu`, which
# `just client-windows` runs) becomes DIR/salsa-client-windows-x86_64.exe as it is, once the script
# has checked that it is an x86-64 PE program that imports Windows' own DLLs alone (the UCRT's
# `api-ms-win-*` sets among them: Windows 10, Server 2016 and newer), so that it runs on a stock
# Windows with nothing installed (tools/client/pe-imports.py reads its imports).
#
# Beside a build it writes DIR/LICENSE, DIR/NOTICE and DIR/THIRD-PARTY-NOTICES, the repository's:
# the licence the client is under, whose work it carries, and the notices and licence texts of
# every work it is built from. The server serves the builds alone (`/download/salsa-client-…`);
# the three files are for whoever holds or passes on the directory.
set -euo pipefail
die() {
  echo "client bundle: $*" >&2
  exit 2
}
BIN="" OUT=""
HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
notices() {
  install -m 0644 "$HERE/../../LICENSE" "$HERE/../../NOTICE" "$HERE/../../THIRD-PARTY-NOTICES" "$OUT/"
}
while (($# > 0)); do
  case $1 in
    --bin) BIN=${2:-}; shift 2 || die "--bin takes a file" ;;
    --out) OUT=${2:-}; shift 2 || die "--out takes a directory" ;;
    *) die "usage: tools/client/bundle.sh --bin SALSA_CLIENT --out DIR" ;;
  esac
done
[[ -n $BIN && -n $OUT ]] || die "usage: tools/client/bundle.sh --bin SALSA_CLIENT --out DIR"
[[ -f $BIN ]] || die "$BIN isn't a file"

if [[ $(head -c 2 "$BIN") == MZ ]]; then
  imports=$(python3 -I "$(dirname "$0")/pe-imports.py" "$BIN") || die "$BIN isn't an x86-64 Windows program"
  for dll in $imports; do
    case $dll in
      api-ms-win-*.dll | advapi32.dll | bcrypt.dll | bcryptprimitives.dll | combase.dll | d3d11.dll | \
        dwmapi.dll | dxgi.dll | gdi32.dll | kernel32.dll | ntdll.dll | ole32.dll | oleaut32.dll | \
        psapi.dll | rpcrt4.dll | shell32.dll | user32.dll | userenv.dll | version.dll | ws2_32.dll | \
        wtsapi32.dll) ;;
      *) die "$BIN imports $dll, which isn't Windows' own (it imports: $(echo $imports))" ;;
    esac
  done
  grep -qaF 'salsa-client: lets a Salsa server reach' "$BIN" || die "$BIN isn't salsa-client"
  mkdir -p "$OUT"
  file=$OUT/salsa-client-windows-x86_64.exe
  tmp=$(mktemp "$OUT/.salsa-client.XXXXXX")
  trap 'rm -f "$tmp"' EXIT
  cp "$BIN" "$tmp"
  chmod 0644 "$tmp"
  mv -f "$tmp" "$file"
  trap - EXIT
  notices
  echo "client bundle: $file ($(du -h "$file" | cut -f1), Windows' own DLLs alone)"
  exit 0
fi

[[ -x $BIN ]] || die "$BIN isn't an executable file"
"$BIN" --help 2>&1 | grep -q '^salsa-client:' || die "$BIN isn't salsa-client"

case $(readelf -h "$BIN" | sed -n 's/^ *Machine: *//p') in
  AArch64) arch=aarch64 interp=/lib/ld-linux-aarch64.so.1 ;;
  "Advanced Micro Devices X86-64") arch=x86_64 interp=/lib64/ld-linux-x86-64.so.2 ;;
  *) die "$BIN is for an architecture the client's downloads don't take" ;;
esac

# The libraries it may need: those of every glibc distribution.
needed=$(readelf -d "$BIN" | sed -n 's/.*(NEEDED).*\[\(.*\)\]$/\1/p' | sort | tr '\n' ' ')
for lib in $needed; do
  case $lib in
    libc.so.6 | libm.so.6 | libgcc_s.so.1 | ld-linux-aarch64.so.1 | ld-linux-x86-64.so.2) ;;
    *) die "$BIN needs $lib, which a distribution may not have (it needs: $needed)" ;;
  esac
done
# The newest glibc version it needs. A version all of whose references are weak (`Flags: WEAK` in
# its version needs: std's `pidfd_spawnp@GLIBC_2.39`, which it looks for and does without when a
# process is spawned) isn't needed: the loader runs the program on a glibc without it.
newest=$(readelf -V "$BIN" | sed -n 's/.*Name: GLIBC_\([0-9][0-9.]*\) *Flags: none.*/\1/p' | sort -uV | tail -n 1)
[[ -n $newest ]] || die "$BIN asks for no glibc version: is it dynamically linked?"
if [[ $(printf '%s\n2.34\n' "$newest" | sort -V | tail -n 1) != 2.34 ]]; then
  die "$BIN needs glibc $newest, newer than the 2.34 the downloads promise"
fi

mkdir -p "$OUT"
file=$OUT/salsa-client-linux-$arch
tmp=$(mktemp "$OUT/.salsa-client.XXXXXX")
trap 'rm -f "$tmp"' EXIT
objcopy --strip-all "$BIN" "$tmp"
patchelf --set-interpreter "$interp" --remove-rpath "$tmp"
chmod 0755 "$tmp"
# Nothing of the Nix store is left for the loader to look up.
if readelf -d -l "$tmp" | grep -q /nix/store; then
  die "the bundle still names /nix/store"
fi
mv -f "$tmp" "$file"
trap - EXIT
notices
echo "client bundle: $file ($(du -h "$file" | cut -f1), glibc $newest or newer)"

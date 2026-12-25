#!/usr/bin/env bash
# The quick start's files (README, "Quick start"): what its one command downloads.
#
#   tools/quick-start/bundle.sh --bin SALSA --out DIR [--url BASE]
#
# Writes into DIR, which it empties first:
# - salsa-linux-ARCH.tar.gz: salsa/bin/salsa, SALSA without its debug info, whose ELF interpreter is
#   the distributions' own (/lib/ld-linux-aarch64.so.1, /lib64/ld-linux-x86-64.so.2) and whose
#   RUNPATH is $ORIGIN/../lib; and salsa/lib/, the libstdc++.so.6 and libgcc_s.so.1 it was linked
#   with (from its RUNPATH), with the same RUNPATH. So it needs only the host's glibc, 2.39 or newer
#   (what the Nix store's glibc built it to ask for), and nothing of Nix's. And salsa/LICENSE,
#   salsa/NOTICE and salsa/THIRD-PARTY-NOTICES, the repository's (Salsa's licence, whose work the
#   binary and salsa/lib/ carry, and the notices and licence texts of every work the binary is built
#   from), and salsa/licences/: the licence texts of the two libraries of salsa/lib/, with a README
#   that says where their source is (tools/notices/libraries.py).
# - SHA256SUMS: the tarball's sha256, as sha256sum writes it.
# - quick-start.sh: tools/quick-start/quick-start.sh, with BASE as the place it downloads from
#   (default: the repository's newest release on GitHub, where the files are published).
#
# The architecture is the one SALSA was built for: a bundle is made where its binary was built.
# Needs objcopy, patchelf, readelf and sha256sum (the dev shell has them).
set -euo pipefail
die() {
  echo "bundle: $*" >&2
  exit 2
}
BIN="" OUT="" URL="https://github.com/merameclabs/salsa/releases/latest/download"
while (($# > 0)); do
  case $1 in
    --bin) BIN=${2:-}; shift 2 || die "--bin takes a file" ;;
    --out) OUT=${2:-}; shift 2 || die "--out takes a directory" ;;
    --url) URL=${2:-}; shift 2 || die "--url takes a URL" ;;
    *) die "usage: tools/quick-start/bundle.sh --bin SALSA --out DIR [--url BASE]" ;;
  esac
done
[[ -n $BIN && -n $OUT ]] || die "usage: tools/quick-start/bundle.sh --bin SALSA --out DIR [--url BASE]"
[[ -x $BIN && -f $BIN ]] || die "$BIN isn't an executable file"
# Plain characters alone: the URL goes into a sed replacement and into quick-start.sh's
# ${SALSA_DOWNLOAD:-…}, where $, `, |, & or } would be code.
[[ $URL =~ ^https?://[A-Za-z0-9._~:/@%+,=-]+$ ]] || die "--url $URL isn't an http(s) URL of plain characters"
HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
web=$("$BIN" version </dev/null | sed -n 2p)
[[ $web == "web client: built in"* ]] || die "$BIN has no web client built in ($web): build it with just release"

case $(readelf -h "$BIN" | sed -n 's/^ *Machine: *//p') in
  AArch64) arch=aarch64 interp=/lib/ld-linux-aarch64.so.1 ;;
  "Advanced Micro Devices X86-64") arch=x86_64 interp=/lib64/ld-linux-x86-64.so.2 ;;
  *) die "$BIN is for an architecture the quick start doesn't take" ;;
esac

rm -rf "$OUT"
mkdir -p "$OUT/salsa/bin" "$OUT/salsa/lib"
objcopy --strip-debug "$BIN" "$OUT/salsa/bin/salsa"
# The C++ runtime it was linked with, found through its own RUNPATH.
runpath=$(readelf -d "$BIN" | sed -n 's/.*(RUNPATH).*\[\(.*\)\]$/\1/p')
stores=()
for lib in libstdc++.so.6 libgcc_s.so.1; do
  found=""
  IFS=: read -ra dirs <<<"$runpath"
  for d in "${dirs[@]}"; do
    if [[ -e $d/$lib ]]; then found=$d/$lib; break; fi
  done
  [[ -n $found ]] || die "$lib isn't in $BIN's RUNPATH ($runpath)"
  cp -L "$found" "$OUT/salsa/lib/$lib"
  stores+=("$(readlink -f "$found")")
  chmod 0644 "$OUT/salsa/lib/$lib"
  patchelf --set-rpath '$ORIGIN' "$OUT/salsa/lib/$lib"
done
patchelf --set-interpreter "$interp" --set-rpath '$ORIGIN/../lib' "$OUT/salsa/bin/salsa"
# Nothing of the Nix store is left for the loader to look up.
if readelf -d -l "$OUT/salsa/bin/salsa" "$OUT/salsa/lib/"* | grep -q /nix/store; then
  die "a file of the bundle still names /nix/store"
fi

# The licence the binary is under, and the notice of the works of others it carries.
cp "$HERE/../../LICENSE" "$HERE/../../NOTICE" "$HERE/../../THIRD-PARTY-NOTICES" "$OUT/salsa/"
chmod 0644 "$OUT/salsa/LICENSE" "$OUT/salsa/NOTICE" "$OUT/salsa/THIRD-PARTY-NOTICES"
# The two libraries' own licences, in full, and where their source is: they are GCC's, which asks
# for both with every copy. A library the texts aren't of stops the bundle.
python3 -I "$HERE/../notices/libraries.py" --out "$OUT/salsa/licences" --holds \
  "This bundle holds, in lib/ beside the salsa binary (bin/salsa), two files of the GCC runtime libraries below: libstdc++.so.6 and libgcc_s.so.1. Each is the file nixpkgs built but for its RUNPATH, which is set to \$ORIGIN (patchelf --set-rpath '\$ORIGIN') so that it is loaded from this directory and not from a Nix store." \
  "${stores[@]}" >/dev/null || die "the libraries of salsa/lib have no licence texts to ship"

tarball=salsa-linux-$arch.tar.gz
tar -C "$OUT" --owner=0 --group=0 --numeric-owner -czf "$OUT/$tarball" salsa
rm -rf "$OUT/salsa"
(cd "$OUT" && sha256sum "$tarball" >SHA256SUMS)
sed "s|@SALSA_DOWNLOAD@|$URL|" "$HERE/quick-start.sh" >"$OUT/quick-start.sh"
grep -qF "$URL" "$OUT/quick-start.sh" || die "quick-start.sh has no @SALSA_DOWNLOAD@ to set"
echo "bundle: $OUT/$tarball ($(du -h "$OUT/$tarball" | cut -f1)), SHA256SUMS and quick-start.sh, for $URL"

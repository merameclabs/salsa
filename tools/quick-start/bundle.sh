#!/usr/bin/env bash
# The quick start's files (README, "Quick start"): what its one command downloads.
#
#   tools/quick-start/bundle.sh --bin SALSA --out DIR [--url BASE] [--clients DIR]
#
# Writes into DIR, which it empties first:
# - salsa-linux-ARCH.tar.gz: salsa/bin/salsa, SALSA without its debug info, whose ELF interpreter is
#   the distributions' own (/lib/ld-linux-aarch64.so.1, /lib64/ld-linux-x86-64.so.2) and whose
#   RUNPATH is $ORIGIN/../lib; and salsa/lib/, the libraries it loads that aren't glibc's (what
#   its NEEDED entries name, and theirs: libgcc_s.so.1, and libstdc++.so.6 when a build links
#   it), from its RUNPATH, with the same RUNPATH. So it needs only the host's glibc, 2.39 or newer
#   (what the Nix store's glibc built it to ask for), and nothing of Nix's. And salsa/LICENSE,
#   salsa/NOTICE and salsa/THIRD-PARTY-NOTICES, the repository's (Salsa's licence, whose work the
#   binary and salsa/lib/ carry, and the notices and licence texts of every work the binary is built
#   from), and salsa/licences/: the licence texts of the libraries of salsa/lib/, with a README
#   that says where their source is (tools/notices/libraries.py). With --clients, the Salsa client's
#   builds in that DIR (`just client-downloads`) too, as salsa/share/salsa-client/, which the binary
#   offers for download.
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
BIN="" OUT="" CLIENTS="" URL="https://github.com/merameclabs/salsa/releases/latest/download"
while (($# > 0)); do
  case $1 in
    --bin) BIN=${2:-}; shift 2 || die "--bin takes a file" ;;
    --out) OUT=${2:-}; shift 2 || die "--out takes a directory" ;;
    --url) URL=${2:-}; shift 2 || die "--url takes a URL" ;;
    --clients) CLIENTS=${2:-}; shift 2 || die "--clients takes a directory" ;;
    *) die "usage: tools/quick-start/bundle.sh --bin SALSA --out DIR [--url BASE] [--clients DIR]" ;;
  esac
done
[[ -n $BIN && -n $OUT ]] || die "usage: tools/quick-start/bundle.sh --bin SALSA --out DIR [--url BASE] [--clients DIR]"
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
# The libraries it loads that a distribution may lack: each one the binary NEEDs, and each those
# need in turn, but glibc's own, which the host has; found through the binary's own RUNPATH. What
# it doesn't load isn't shipped (libstdc++, where no C++ runtime is linked).
runpath=$(readelf -d "$BIN" | sed -n 's/.*(RUNPATH).*\[\(.*\)\]$/\1/p')
IFS=: read -ra dirs <<<"$runpath"
needed() { readelf -d "$1" | sed -n 's/.*(NEEDED).*\[\(.*\)\]$/\1/p'; }
stores=() shipped=()
queue=("$BIN")
while ((${#queue[@]} > 0)); do
  file=${queue[0]}
  queue=("${queue[@]:1}")
  for lib in $(needed "$file"); do
    case $lib in
      libc.so.6 | libm.so.6 | libdl.so.2 | libpthread.so.0 | librt.so.1 | libresolv.so.2 | libutil.so.1 | ld-linux-*.so.*) continue ;;
    esac
    [[ ! -e $OUT/salsa/lib/$lib ]] || continue
    found=""
    for d in "${dirs[@]}"; do
      if [[ -e $d/$lib ]]; then found=$d/$lib; break; fi
    done
    [[ -n $found ]] || die "$lib, which $(basename "$file") needs, isn't in $BIN's RUNPATH ($runpath)"
    cp -L "$found" "$OUT/salsa/lib/$lib"
    stores+=("$(readlink -f "$found")")
    shipped+=("$lib")
    chmod 0644 "$OUT/salsa/lib/$lib"
    patchelf --set-rpath '$ORIGIN' "$OUT/salsa/lib/$lib"
    queue+=("$OUT/salsa/lib/$lib")
  done
done
((${#shipped[@]} > 0)) || die "$BIN needs no library beside glibc's: is it the release build?"
patchelf --set-interpreter "$interp" --set-rpath '$ORIGIN/../lib' "$OUT/salsa/bin/salsa"
# Nothing of the Nix store is left for the loader to look up.
if readelf -d -l "$OUT/salsa/bin/salsa" "$OUT/salsa/lib/"* | grep -q /nix/store; then
  die "a file of the bundle still names /nix/store"
fi

if [[ -n $CLIENTS ]]; then
  mkdir -p "$OUT/salsa/share/salsa-client"
  cp "$CLIENTS"/salsa-client-* "$OUT/salsa/share/salsa-client/" || die "$CLIENTS has no build of the client"
fi

# The licence the binary is under, and the notice of the works of others it carries.
cp "$HERE/../../LICENSE" "$HERE/../../NOTICE" "$HERE/../../THIRD-PARTY-NOTICES" "$OUT/salsa/"
chmod 0644 "$OUT/salsa/LICENSE" "$OUT/salsa/NOTICE" "$OUT/salsa/THIRD-PARTY-NOTICES"
# The libraries' own licences, in full, and where their source is: GCC's ask for both with every
# copy. A library the texts aren't of stops the bundle.
names=$(printf '%s, ' "${shipped[@]}")
python3 -I "$HERE/../notices/libraries.py" --out "$OUT/salsa/licences" --holds \
  "This bundle holds, in lib/ beside the salsa binary (bin/salsa), these files of the libraries below, which the binary loads: ${names%, }. Each is the file nixpkgs built but for its RUNPATH, which is set to \$ORIGIN (patchelf --set-rpath '\$ORIGIN') so that it is loaded from this directory and not from a Nix store." \
  "${stores[@]}" >/dev/null || die "the libraries of salsa/lib have no licence texts to ship"

tarball=salsa-linux-$arch.tar.gz
tar -C "$OUT" --owner=0 --group=0 --numeric-owner -czf "$OUT/$tarball" salsa
rm -rf "$OUT/salsa"
(cd "$OUT" && sha256sum "$tarball" >SHA256SUMS)
sed "s|@SALSA_DOWNLOAD@|$URL|" "$HERE/quick-start.sh" >"$OUT/quick-start.sh"
grep -qF "$URL" "$OUT/quick-start.sh" || die "quick-start.sh has no @SALSA_DOWNLOAD@ to set"
echo "bundle: $OUT/$tarball ($(du -h "$OUT/$tarball" | cut -f1)), SHA256SUMS and quick-start.sh, for $URL"

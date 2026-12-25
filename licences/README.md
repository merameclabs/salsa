# Licence texts that go with what Salsa ships

Texts that are not in a crate's or an npm package's own files, kept here so that an artifact can
carry them. Each is the file of the release named, byte for byte. [`NOTICE`](../NOTICE) says in
prose whose work Salsa carries; [`THIRD-PARTY-NOTICES`](../THIRD-PARTY-NOTICES) has the notices and
texts of what the programs are built from.

## The libraries beside the salsa binary

The container image is made of Nix store paths, and the quick start's tarball holds two files of
one. [`libraries.toml`](libraries.toml) names each library: the store paths it is, its version,
its licence, its texts here, the release it was built from and the nixpkgs expression that built
it. `tools/notices/libraries.py` gives an artifact the texts of the libraries it holds, in a
`licences/` directory of its own, with a README that names each one's source and the nixpkgs
commit (`flake.lock`'s). It refuses a store path that no entry matches, and one of another
version: `just image` and `just bundle` fail until the library is named and its release's texts
are here.

| Directory | From |
|---|---|
| `gcc-16.2.0/` | `gcc-16.2.0.tar.xz` (nixpkgs' `gcc.cc.src`): `COPYING3`, `COPYING.RUNTIME`, `COPYING.LIB`, and `libsanitizer/LICENSE.TXT` as `libsanitizer-LICENSE.TXT` |
| `glibc-2.44/` | `glibc-2.44.tar.xz` (`glibc.src`): `COPYING.LESSERv2` (which its `COPYING.LIB` links to), `COPYINGv2`, `LICENSES` |
| `zlib-1.3.2/` | `zlib-1.3.2.tar.gz` (`zlib.src`): `LICENSE` |
| `libidn2-2.3.8/` | `libidn2-2.3.8.tar.gz` (the URL and hash of nixpkgs' `libidn2`): `COPYING`, `COPYING.LESSERv3`, `COPYINGv2`, `COPYING.unicode` |
| `libunistring-1.4.2/` | `libunistring-1.4.2.tar.gz` (`libunistring.src`): `COPYING`, `COPYING.LIB` |
| `nss-3.131.1/` | NSS at the tag `NSS_3_131_1_RTM`, whose `certdata.txt` nixpkgs' `cacert` is made from: `COPYING` |

After a change to `flake.lock` that brings another version of one (the bundlers say which):

```sh
nix build --no-link --print-out-paths --inputs-from . nixpkgs#glibc.src   # the release's tarball
tar -xf TARBALL --wildcards '*/COPYING*' '*/LICENSES'                     # its licence files
```

Put them in a directory named for the version, take the old one out, and give `libraries.toml` the
version, the directory and the release's address. Read the release's own statement of its licences
(its `README`, `COPYING` or `LICENSES`) for what changed: the table's `licence` and `holds` are
written by hand. `python3 -I tools/notices/libraries.py --check` holds the table to the
directories.

## What the programs are built from, where its package has no text

`tools/notices/generate.py` reads these for `THIRD-PARTY-NOTICES`:

| Directory | From |
|---|---|
| `spdx/` | The standard texts of the SPDX licence list, version 3.29.0 (`text/ID.txt` of <https://github.com/spdx/license-list-data>), for a crate whose package has no text of the licence its manifest names |
| `simdutf-5.2.8/`, `highway-1.2.0/` | The two C++ libraries Ghostty's terminal emulator is built with: `LICENSE-MIT` and `LICENSE-APACHE` of simdutf at `v5.2.8`, `LICENSE` and `LICENSE-BSD3` of google/highway at commit `66486a10623fa0d72fe91260f96c892e41aceb06` (the one Ghostty's `pkg/highway` pins) |
| `zig-0.17.0/` | What Zig builds into a Windows program it links (`just client-windows`): `lib/zig/libc/mingw/COPYING` as `mingw-w64-COPYING` and `lib/zig/libunwind/LICENSE.TXT` as `libunwind-LICENSE.TXT`, from the store path of the Zig that nixpkgs' cargo-zigbuild runs (0.17.0; not the dev shell's `zig`, which builds Ghostty), and `LICENSE`, Zig's own, from its tag `0.17.0` (<https://codeberg.org/ziglang/zig>) |

The generator stops when it needs a text that isn't here, and says which.

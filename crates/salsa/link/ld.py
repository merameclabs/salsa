#!/usr/bin/env python3
"""The salsa binary's linker: lld, with the functions the idle server runs laid out together.

build.rs makes the C compiler driver run this as its `ld.mold` (build.rs says why that name). It
links twice with the arguments it was given and the lld it finds where the driver looks for one:
once without debug info to read the binary's function names, then with those names in the order
that idle-order.txt gives (`--symbol-ordering-file`).

idle-order.txt holds no symbol names, because each one carries its crate's hash, which changes
with Cargo.lock, the profile and the build's settings. Each line is a function's key: 16 hex
digits of the SHA-256 of its demangled name without the hashes (`salsa_edge::hub::Hub::new`,
generics and closures written out). tools/idle-order writes it (its docstring says when).

Anything wrong with the ordering itself (no nm, no c++filt) links without it and says so: the
binary is the same, only its layout differs.
"""

import hashlib
import os
import re
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.realpath(__file__))
ORDER = os.path.join(HERE, "idle-order.txt")
HASHES = re.compile(r"\[[0-9a-f]+\]")


def key(demangled):
    """A function's key: hash-free, so the same function has the same key in every build."""
    return hashlib.sha256(HASHES.sub("", demangled).encode()).hexdigest()[:16]


def real_lld(own_dir):
    """The lld the driver would have run: the first ld.lld on its program path, then PATH."""
    dirs = os.environ.get("COMPILER_PATH", "").split(":") + os.environ.get("PATH", "").split(":")
    for d in dirs:
        if not d or os.path.realpath(d) == own_dir:
            continue
        candidate = os.path.join(d, "ld.lld")
        if os.access(candidate, os.X_OK):
            return candidate
    return None


def ordered(names, demangled, order):
    """The symbol names in the order the keys give: every symbol with a key, the key's place."""
    rank = {k: i for i, k in enumerate(order)}
    placed = [(rank[k], i, n) for i, (n, d) in enumerate(zip(names, demangled)) if (k := key(d)) in rank]
    return [n for _, _, n in sorted(placed)]


def functions(binary):
    """The names of the functions the binary defines, and each one demangled."""
    listed = subprocess.run(
        ["nm", "--defined-only", "--format=posix", binary], capture_output=True, text=True, check=True
    ).stdout
    names = [f[0] for f in (line.split(" ") for line in listed.splitlines()) if len(f) > 1 and f[1] in "tTwW"]
    demangled = subprocess.run(
        ["c++filt"], input="\n".join(names) + "\n", capture_output=True, text=True, check=True
    ).stdout.split("\n")[: len(names)]
    return names, demangled


def main(args):
    own_dir = os.path.dirname(os.path.abspath(sys.argv[0]))
    lld = real_lld(own_dir)
    if lld is None:
        sys.exit("salsa's linker: no ld.lld on the compiler's program path or PATH")
    try:
        order = open(ORDER).read().split()
        with tempfile.TemporaryDirectory(dir=own_dir) as tmp:
            first = os.path.join(tmp, "salsa")
            # The last -o wins in lld.
            subprocess.run([lld, *args, "--strip-debug", "-o", first], check=True)
            names, demangled = functions(first)
            symbols = ordered(names, demangled, order)
            listing = os.path.join(own_dir, "symbol-order.txt")
            with open(listing, "w") as f:
                f.write("\n".join(symbols) + "\n")
    except subprocess.CalledProcessError as e:
        if os.path.basename(str(e.cmd[0])) == os.path.basename(lld):
            sys.exit(e.returncode)
        print(f"salsa's linker: linking without the idle order ({e})", file=sys.stderr)
        os.execv(lld, [lld, *args])
    except OSError as e:
        print(f"salsa's linker: linking without the idle order ({e})", file=sys.stderr)
        os.execv(lld, [lld, *args])
    os.execv(lld, [lld, *args, f"--symbol-ordering-file={listing}", "--no-warn-symbol-ordering"])


if __name__ == "__main__":
    main(sys.argv[1:])

"""The DLLs a Windows program imports, one per line, lowercased.

    python3 -I tools/client/pe-imports.py PROGRAM.exe

Reads the PE's import directory, as `objdump -p` would on a machine whose binutils know PE (not
every Linux's do). Exits 2 when the file isn't an x86-64 PE program.
"""

import struct
import sys


def imports(data: bytes) -> list[str]:
    if data[:2] != b"MZ":
        raise ValueError("no MZ header")
    pe = struct.unpack_from("<I", data, 0x3C)[0]
    if data[pe : pe + 4] != b"PE\0\0":
        raise ValueError("no PE header")
    machine, sections, _, _, _, opt_size, _ = struct.unpack_from("<HHIIIHH", data, pe + 4)
    if machine != 0x8664:
        raise ValueError(f"machine {machine:#x}, not x86-64")
    opt = pe + 24
    if struct.unpack_from("<H", data, opt)[0] != 0x20B:
        raise ValueError("not PE32+")
    # PE32+: the data directories start at 112; the import table is the second.
    import_rva, _ = struct.unpack_from("<II", data, opt + 112 + 8)
    table = opt + opt_size
    spans = []
    for i in range(sections):
        _, vsize, va, rawsize, rawptr = struct.unpack_from("<8sIIII", data, table + 40 * i)
        spans.append((va, max(vsize, rawsize), rawptr))

    def offset(rva: int) -> int:
        for va, size, raw in spans:
            if va <= rva < va + size:
                return rva - va + raw
        raise ValueError(f"RVA {rva:#x} is in no section")

    names = []
    at = offset(import_rva) if import_rva else None
    while at is not None:
        entry = struct.unpack_from("<IIIII", data, at)
        if entry == (0, 0, 0, 0, 0):
            break
        name_at = offset(entry[3])
        names.append(data[name_at : data.index(b"\0", name_at)].decode("ascii").lower())
        at += 20
    return names


def main() -> int:
    if len(sys.argv) != 2:
        print("usage: pe-imports.py PROGRAM.exe", file=sys.stderr)
        return 2
    try:
        with open(sys.argv[1], "rb") as f:
            names = imports(f.read())
    except (OSError, ValueError, struct.error) as e:
        print(f"pe-imports: {sys.argv[1]}: {e}", file=sys.stderr)
        return 2
    for name in sorted(set(names)):
        print(name)
    return 0


if __name__ == "__main__":
    sys.exit(main())

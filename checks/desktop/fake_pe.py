"""A stand-in for a Windows build of salsa-client, for client-pe.sh: the smallest PE32+ program
that tools/client/pe-imports.py and bundle.sh read, with the imports it is given.

    python3 -I fake_pe.py OUT --imports A.dll,B.dll [--machine 0x8664] [--no-marker]

One section, at file offset 0x200 and RVA 0x1000, holds the import descriptors, the DLLs' names
and, unless `--no-marker`, the words of salsa-client's --help that bundle.sh looks for. Nothing
in it runs.
"""

import argparse
import struct

MARKER = b"salsa-client: lets a Salsa server reach"
SECTION_RVA, SECTION_AT = 0x1000, 0x200


def program(imports: list[str], machine: int, marker: bool) -> bytes:
    # The section: a descriptor per DLL and a null one, then the names, then the marker.
    names_at = 20 * (len(imports) + 1)
    descriptors, names = b"", b""
    for dll in imports:
        name_rva = SECTION_RVA + names_at + len(names)
        descriptors += struct.pack("<IIIII", 0, 0, 0, name_rva, 0)
        names += dll.encode("ascii") + b"\0"
    section = descriptors + bytes(20) + names + (MARKER + b"\0" if marker else b"")

    opt_size = 112 + 16 * 8
    opt = bytearray(opt_size)
    struct.pack_into("<H", opt, 0, 0x20B)
    struct.pack_into("<II", opt, 112 + 8, SECTION_RVA, len(descriptors) + 20)
    coff = struct.pack("<HHIIIHH", machine, 1, 0, 0, 0, opt_size, 0x22)
    table = struct.pack("<8sIIII12xI", b".idata", len(section), SECTION_RVA, len(section), SECTION_AT, 0)

    head = bytearray(0x40)
    head[:2] = b"MZ"
    struct.pack_into("<I", head, 0x3C, 0x40)
    head += b"PE\0\0" + coff + opt + table
    assert len(head) <= SECTION_AT
    return bytes(head) + bytes(SECTION_AT - len(head)) + section


def main() -> None:
    p = argparse.ArgumentParser()
    p.add_argument("out")
    p.add_argument("--imports", required=True)
    p.add_argument("--machine", default="0x8664")
    p.add_argument("--no-marker", action="store_true")
    a = p.parse_args()
    with open(a.out, "wb") as f:
        f.write(program(a.imports.split(","), int(a.machine, 0), not a.no_marker))


if __name__ == "__main__":
    main()

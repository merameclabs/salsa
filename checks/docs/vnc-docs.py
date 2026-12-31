#!/usr/bin/env python3
"""The VNC docs list as working each encoding the adapter asks a server for.

    vnc-docs.py [ROOT]     checks README.md and docs/desktops.md against rfb.rs; exits 1 with each fault

The encodings that draw (Raw, CopyRect, ZRLE, Tight…) are read from rfb.rs's SetEncodings, a
person's and an agent's. Each must be named where README.md's "VNC desktops" and docs/desktops.md's
"What works" list what works, and must not be named bare in what they say doesn't yet: a part of
one is (`Tight's JPEG`).
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

# The RFB encodings that carry pixels, by number (rfbproto's).
DRAWING = {0: "Raw", 1: "CopyRect", 2: "RRE", 5: "Hextile", 7: "Tight", 16: "ZRLE", 21: "JPEG"}


def asked(rfb: str) -> set[str]:
    """The drawing encodings in rfb.rs's SET_ENCODINGS and PERSON_ENCODINGS."""
    names = set()
    for const in ("SET_ENCODINGS", "PERSON_ENCODINGS"):
        m = re.search(rf"pub const {const}: \[u8; \d+\] = \[(.*?)\];", rfb, re.S)
        if not m:
            raise SystemExit(f"rfb.rs: no {const}")
        data = bytes(int(b, 0) for b in re.findall(r"0x[0-9a-fA-F]+|\d+", m.group(1)))
        for i in range(4, len(data), 4):
            n = int.from_bytes(data[i : i + 4], "big", signed=True)
            if n in DRAWING:
                names.add(DRAWING[n])
    return names


def named(name: str, text: str) -> bool:
    """Whether text names the encoding, or a part of it (`Tight's lossless forms`)."""
    return re.search(rf"\b{name}\b", text) is not None


def bare(name: str, text: str) -> bool:
    """Whether text names the encoding itself, not a part of it (`Tight's JPEG`)."""
    return re.search(rf"\b{name}\b(?!'s)", text) is not None


def faults(root: Path) -> list[str]:
    names = asked((root / "crates/salsa-adapter/src/vnc/rfb.rs").read_text())
    out = []

    readme = (root / "README.md").read_text()
    m = re.search(r"\*\*VNC desktops\*\*(.*?)\*\*RDP desktops\*\*", readme, re.S)
    if not m:
        return ["README.md: no **VNC desktops** paragraph before **RDP desktops**"]
    para = " ".join(m.group(1).split())
    m = re.search(r";([^;]*) don't yet", para)
    if not m:
        return ["README.md: the VNC desktops paragraph has no '…; X, Y don't yet'"]
    works, not_yet = para[: m.start()], m.group(1)
    for name in sorted(names):
        if not named(name, works):
            out.append(f"README.md: VNC desktops doesn't list {name} as working")
        if bare(name, not_yet):
            out.append(f"README.md: VNC desktops says {name} doesn't work yet")

    homelab = (root / "docs/desktops.md").read_text()
    section = r"\n## VNC desktops\n.*?"
    m = re.search(section + r"\*\*What works:\*\*(.*?)\*\*What doesn't yet:\*\*(.*?)\n\n", homelab, re.S)
    if not m:
        return out + ["docs/desktops.md: no ## VNC desktops, its **What works:** then **What doesn't yet:**"]
    works, not_yet = m.group(1), m.group(2)
    for name in sorted(names):
        if not named(name, works):
            out.append(f"docs/desktops.md: VNC's What works doesn't list {name}")
        if bare(name, not_yet):
            out.append(f"docs/desktops.md: VNC's What doesn't yet names {name}")
    return out


def main() -> int:
    root = Path(sys.argv[1]) if len(sys.argv) > 1 else Path(__file__).resolve().parents[2]
    found = faults(root)
    for f in found:
        print(f)
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main())

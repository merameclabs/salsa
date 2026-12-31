"""vnc-docs.py's own tests: the VNC docs list as working what rfb.rs asks a server for.

    python3 -m unittest discover -s checks/docs -p 'test_*.py'
"""

from __future__ import annotations

import importlib.util
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("vnc_docs", HERE / "vnc-docs.py")
assert spec is not None and spec.loader is not None
vnc_docs = importlib.util.module_from_spec(spec)
spec.loader.exec_module(vnc_docs)

# An agent's: ZRLE, CopyRect, Raw, Cursor (-239). A person's: Tight first, then the same.
RFB = """
pub const SET_ENCODINGS: [u8; 20] = [
    2, 0, 0, 4, 0, 0, 0, 16, 0, 0, 0, 1, 0, 0, 0, 0, 0xff, 0xff, 0xff, 0x11,
];
pub const PERSON_ENCODINGS: [u8; 24] = [
    2, 0, 0, 5, 0, 0, 0, 7, 0, 0, 0, 16, 0, 0, 0, 1, 0, 0, 0, 0, 0xff, 0xff, 0xff, 0x11,
];
"""

README_STALE = """\
   - **VNC desktops**: ZRLE, Raw and CopyRect updates work, with x11vnc; Tight,
     VeNCrypt and scaling don't yet.
   - **RDP desktops** work too.
"""
README_NOW = """\
   - **VNC desktops**: Tight's lossless forms, ZRLE, Raw and CopyRect updates work,
     with x11vnc; Tight's JPEG, VeNCrypt and scaling don't yet.
   - **RDP desktops** work too.
"""
HOMELAB_STALE = """\
## VNC desktops

**What works:**
- ZRLE. Raw and CopyRect too;

**What doesn't yet:** Tight (a server without ZRLE sends every pixel), VeNCrypt.

### Video (V)
"""
HOMELAB_NOW = """\
## VNC desktops

**What works:**
- Tight's lossless forms, and ZRLE. Raw and CopyRect too;

**What doesn't yet:** Tight's JPEG, VeNCrypt.

### Video (V)
"""


def faults(readme: str, homelab: str) -> list[str]:
    with tempfile.TemporaryDirectory() as d:
        root = Path(d)
        (root / "crates/salsa-adapter/src/vnc").mkdir(parents=True)
        (root / "crates/salsa-adapter/src/vnc/rfb.rs").write_text(RFB)
        (root / "docs").mkdir()
        (root / "README.md").write_text(readme)
        (root / "docs/desktops.md").write_text("# Homelab\n\n" + homelab)
        return vnc_docs.faults(root)


class Faults(unittest.TestCase):
    def test_the_docs_as_verify_found_them_fail(self):
        # Tight asked for and decoded, the docs saying it doesn't work.
        found = faults(README_STALE, HOMELAB_STALE)
        self.assertIn("README.md: VNC desktops says Tight doesn't work yet", found)
        self.assertIn("README.md: VNC desktops doesn't list Tight as working", found)
        self.assertIn("docs/desktops.md: VNC's What doesn't yet names Tight", found)
        self.assertIn("docs/desktops.md: VNC's What works doesn't list Tight", found)

    def test_a_part_still_to_come_passes(self):
        self.assertEqual(faults(README_NOW, HOMELAB_NOW), [])

    def test_an_encoding_not_asked_for_may_be_absent(self):
        # Hextile isn't asked for: the docs needn't name it, and may say it doesn't work.
        readme = README_NOW.replace("VeNCrypt and", "Hextile, VeNCrypt and")
        self.assertEqual(faults(readme, HOMELAB_NOW), [])

    def test_the_repositorys_docs_pass(self):
        self.assertEqual(vnc_docs.faults(HERE.parents[1]), [])


if __name__ == "__main__":
    unittest.main()

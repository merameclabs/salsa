"""The salsa binary's link order (crates/salsa/build.rs): the linker and the tool that writes its file.

tools/idle-order writes crates/salsa/link/idle-order.txt as keys of the functions the idle server
ran; crates/salsa/link/ld.py finds the binary's symbols by the same keys. If the two computed a key
differently, nothing would match: the binary would link as before, its layout unordered, and only
00.perf's idle_pss on main would show it, days later.
"""

import importlib.machinery
import importlib.util
import os
import stat
import tempfile
import unittest

REPO = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))


def load(name, path):
    loader = importlib.machinery.SourceFileLoader(name, path)
    spec = importlib.util.spec_from_loader(name, loader)
    module = importlib.util.module_from_spec(spec)
    loader.exec_module(module)
    return module


ld = load("salsa_ld", os.path.join(REPO, "crates", "salsa", "link", "ld.py"))
idle_order = load("idle_order", os.path.join(REPO, "tools", "idle-order"))

# A v0-mangled Rust symbol demangled (c++filt): crate hashes in brackets, generics written out.
BUILD_A = "<salsa_edge[1a2b3c4d5e6f7a8b]::hub::Hub as core[9f8e7d6c5b4a3210]::ops::drop::Drop>::drop"
BUILD_B = "<salsa_edge[0123456789abcdef]::hub::Hub as core[fedcba9876543210]::ops::drop::Drop>::drop"


class Keys(unittest.TestCase):
    def test_a_function_has_one_key_whatever_its_crates_hashes(self):
        self.assertEqual(ld.key(BUILD_A), ld.key(BUILD_B))
        self.assertNotEqual(ld.key(BUILD_A), ld.key(BUILD_A.replace("drop", "clone")))

    def test_idle_order_writes_the_keys_the_linker_reads(self):
        # idle-order demangles (stripping the hashes) and then hashes: as ld.key does in one step.
        stripped = idle_order.HASHES.sub("", BUILD_A)
        written = idle_order.hashlib.sha256(stripped.encode()).hexdigest()[:16]
        self.assertEqual(written, ld.key(BUILD_B))

    def test_symbols_come_in_the_files_order_and_unknown_ones_are_left_out(self):
        names = ["_Rhot2", "_Rcold", "_Rhot1"]
        demangled = ["second[aa]", "cold[bb]", "first[cc]"]
        order = [ld.key("first"), ld.key("second")]
        self.assertEqual(ld.ordered(names, demangled, order), ["_Rhot1", "_Rhot2"])

    def test_the_order_groups_functions_by_the_processes_that_ran_them(self):
        # Two processes ran `both`, one ran `edge_only`: the shared one comes first, whatever the
        # binary's own order.
        names = ["edge_only[11]", "both[22]"]
        ran = {"edge": ["edge_only[11]", "both[22]"], "serve": ["both[22]"]}
        original = idle_order.demangle
        idle_order.demangle = lambda hot: [idle_order.HASHES.sub("", n) for n in hot]
        try:
            keys = idle_order.order(names, ran)
        finally:
            idle_order.demangle = original
        self.assertEqual(keys, [ld.key("both"), ld.key("edge_only")])


class Linker(unittest.TestCase):
    def test_the_real_lld_is_never_the_linkers_own_directory(self):
        with tempfile.TemporaryDirectory() as own, tempfile.TemporaryDirectory() as other:
            for d in (own, other):
                path = os.path.join(d, "ld.lld")
                with open(path, "w") as f:
                    f.write("#!/bin/sh\n")
                os.chmod(path, 0o755)
            saved = dict(os.environ)
            try:
                os.environ["COMPILER_PATH"] = f"{own}:{other}"
                os.environ["PATH"] = ""
                self.assertEqual(ld.real_lld(os.path.realpath(own)), os.path.join(other, "ld.lld"))
            finally:
                os.environ.clear()
                os.environ.update(saved)

    def test_the_linker_is_executable(self):
        # The C compiler driver looks for it as `ld.mold` with X_OK: not executable, it finds
        # nothing and every release link fails with collect2's "cannot find 'ld'".
        mode = os.stat(os.path.join(REPO, "crates", "salsa", "link", "ld.py")).st_mode
        self.assertTrue(mode & stat.S_IXUSR)

    def test_the_order_file_is_keys(self):
        with open(os.path.join(REPO, "crates", "salsa", "link", "idle-order.txt")) as f:
            keys = f.read().split()
        self.assertGreater(len(keys), 1000)
        self.assertEqual(len(keys), len(set(keys)))
        self.assertTrue(all(len(k) == 16 and int(k, 16) >= 0 for k in keys))


if __name__ == "__main__":
    unittest.main()

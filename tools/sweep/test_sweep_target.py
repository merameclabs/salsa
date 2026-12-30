"""tools/sweep's own tests, on a made-up target/. checks/sweep/gate.sh runs them.

    python3 -m unittest discover -s tools/sweep -p 'test_*.py'
"""
from __future__ import annotations

import fcntl
import hashlib
import importlib.machinery
import importlib.util
import json
import os
import re
import select
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
import zlib
from pathlib import Path

SWEEP = Path(__file__).resolve().parent / "sweep-target"
DAY = 86400
NOW = time.time()


def load(path: Path):
    """A tool with no .py to its name, as a module."""
    loader = importlib.machinery.SourceFileLoader(path.name.replace("-", "_"), str(path))
    module = importlib.util.module_from_spec(importlib.util.spec_from_loader(loader.name, loader))
    loader.exec_module(module)
    return module


sweep_target = load(SWEEP)


class Built:
    """A unit as cargo records it, made by `SweepTarget.unit`."""

    def __init__(self, home: Path, hash_: str, dep: list):
        self.home, self.hash, self.dep = home, hash_, dep


class SweepTarget(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.target = Path(self.tmp.name) / "target"

    def tearDown(self):
        self.tmp.cleanup()

    def file(self, rel: str, age_days: float, size: int = 4096, exe: bool = False) -> Path:
        path = self.target / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(b"x" * size)
        if exe:
            path.chmod(0o755)
        os.utime(path, (NOW - age_days * DAY, NOW - age_days * DAY))
        return path

    def cache(self, rel: str, age_days: float) -> Path:
        path = self.target / rel
        self.file(f"{rel}/s-1/work.bin", age_days)
        os.utime(path, (NOW - age_days * DAY, NOW - age_days * DAY))
        return path

    def unit(self, pkg: str, tag: str, name: str, age_days: float, reads: tuple[Built, ...] = (), *,
             profile: str = "debug", features: str = "[]", path: int = 1, mode: int = 7, failed: bool = False) -> Built:
        """What cargo writes for a unit it built: `.fingerprint/PKG-HASH/NAME` (its fingerprint) and
        `NAME.json` (how it was built, and the fingerprints of what it was built from). `tag` tells
        one build of it from another: its hash and its fingerprint come from it."""
        hash_ = hashlib.sha256(f"{pkg}/{name}/{tag}".encode()).hexdigest()[:16]
        print_ = int(hashlib.sha256(f"print/{pkg}/{name}/{tag}".encode()).hexdigest()[:16], 16)
        home = self.target / profile / ".fingerprint" / f"{pkg}-{hash_}"
        record = {"rustc": 1, "features": features, "declared_features": "[]", "target": zlib.crc32(name.encode()),
                  "profile": mode, "path": path, "deps": [u.dep for u in reads],
                  "local": [{"CheckDepInfo": {"dep_info": f"{profile}/.fingerprint/{pkg}-{hash_}/dep-{name}"}}],
                  "rustflags": [], "config": 2, "compile_kind": 0}
        home.mkdir(parents=True, exist_ok=True)
        files = [(home / f"{name}.json", json.dumps(record))]
        if not failed:
            files.append((home / name, print_.to_bytes(8, "little").hex()))
        for file, text in files:
            file.write_text(text)
            os.utime(file, (NOW - age_days * DAY, NOW - age_days * DAY))
        return Built(home, hash_, [zlib.crc32(pkg.encode()), name.rpartition("-")[2], False, print_])

    def a_lib(self, pkg: str, tag: str, age_days: float, reads: tuple[Built, ...] = (), **how) -> tuple[Built, Path]:
        """A library's unit and its rlib of 1 MB."""
        u = self.unit(pkg, tag, f"lib-{pkg}", age_days, reads, **how)
        return u, self.file(f"{how.get('profile', 'debug')}/deps/lib{pkg}-{u.hash}.rlib", age_days, size=1_000_000)

    def a_test(self, pkg: str, tag: str, name: str, age_days: float, reads: tuple[Built, ...]) -> tuple[Built, Path]:
        """An integration test's unit and its binary of 1 MB."""
        u = self.unit(pkg, tag, f"test-integration-test-{name}", age_days, reads)
        return u, self.file(f"debug/deps/{name}-{u.hash}", age_days, size=1_000_000, exe=True)

    def unread(self) -> set[str]:
        """What the sweep's rule would remove, as paths under target/."""
        files, dirs, _ = sweep_target.unread(self.target)
        return {str(p.relative_to(self.target)) for p in files + dirs}

    def sweep(self, *args: str) -> str:
        proc = subprocess.run([sys.executable, "-I", str(SWEEP), *args, str(self.target)],
                              capture_output=True, text=True, check=True)
        return proc.stdout.strip()

    def test_old_copies_of_a_binary_go_and_what_one_build_made_stays(self):
        newest = self.file("debug/deps/salsa-1111111111111111", 0, exe=True)
        sibling = self.file("debug/deps/salsa-2222222222222222", 0.2, exe=True)  # 5 hours: the same change
        old = self.file("debug/deps/salsa-3333333333333333", 3, exe=True)
        old_info = self.file("debug/deps/salsa-3333333333333333.d", 3)
        alone = self.file("debug/deps/desktop-4444444444444444", 30, exe=True)  # the only one of its name
        fuzz = self.file("fuzz/x86_64-unknown-linux-gnu/release/deps/frame-5555555555555555", 9, exe=True)
        fuzz_new = self.file("fuzz/x86_64-unknown-linux-gnu/release/deps/frame-6666666666666666", 0, exe=True)
        said = self.sweep()
        self.assertTrue(newest.exists() and sibling.exists() and alone.exists() and fuzz_new.exists())
        self.assertFalse(old.exists() or old_info.exists() or fuzz.exists())
        self.assertIn("2 stale test binaries", said)

    def test_libraries_are_left_to_the_cap(self):
        rlibs = [self.file(f"debug/deps/libsalsa_edge-{c * 16}.rlib", age) for c, age in (("a", 0), ("b", 20))]
        self.file("debug/deps/salsa_macros-cccccccccccccccc.so", 20, exe=True)
        self.sweep()
        self.assertTrue(all(p.exists() for p in rlibs))
        self.assertTrue((self.target / "debug/deps/salsa_macros-cccccccccccccccc.so").exists())

    def test_old_incremental_caches_go(self):
        keep = self.cache("debug/incremental/salsa_edge-0abc", 0)
        go = self.cache("debug/incremental/salsa_edge-1def", 5)
        other = self.cache("debug/incremental/salsa_term-2ghi", 40)
        self.assertIn("1 stale incremental caches", self.sweep())
        self.assertTrue(keep.exists() and other.exists())
        self.assertFalse(go.exists())

    def test_the_checks_incremental_release_caches_go_too(self):
        # 00.build.release is incremental before a merge: its caches are release/incremental/.
        keep = self.cache("release/incremental/salsa_edge-0abc", 0)
        go = self.cache("release/incremental/salsa_edge-1def", 2)
        debug = self.cache("debug/incremental/salsa_edge-2ghi", 2)  # the newest of its own profile
        self.assertIn("1 stale incremental caches", self.sweep())
        self.assertTrue(keep.exists() and debug.exists())
        self.assertFalse(go.exists())

    def test_over_the_cap_target_goes_whole(self):
        self.file("debug/deps/libbig-aaaaaaaaaaaaaaaa.rlib", 0, size=3_000_000)
        said = self.sweep("--cap-gb", "0.001")
        self.assertFalse(self.target.exists())
        self.assertIn("over the 0.001 GB cap", said)

    def test_over_the_cap_every_copy_but_the_newest_of_its_name_goes_first(self):
        # Three builds of one crate within the hour, as three cargo commands that name other
        # packages leave them: none is stale by its age.
        lib = self.file("debug/deps/libbig-aaaaaaaaaaaaaaaa.rlib", 0, size=1_000_000)
        newest = self.file("debug/deps/edge-1111111111111111", 0, size=1_000_000, exe=True)
        older = [self.file(f"debug/deps/edge-{c * 16}", age, size=1_000_000, exe=True) for c, age in (("2", 0.01), ("3", 0.02))]
        info = self.file("debug/deps/edge-2222222222222222.d", 0.01)
        only = self.file("debug/deps/term-4444444444444444", 0.02, size=1_000_000, exe=True)
        keep = self.cache("debug/incremental/salsa_edge-0abc", 0)
        go = self.cache("debug/incremental/salsa_edge-1def", 0.015)
        self.assertIn("nothing stale", self.sweep())  # under the cap, they all stay
        said = self.sweep("--cap-gb", "0.0035", "--dry-run")
        self.assertIn("would free", said)
        self.assertTrue(all(p.exists() for p in older))
        # The oldest first, and only until target/ is under its cap: one binary is enough for 4.5 MB.
        said = self.sweep("--cap-gb", "0.0045")
        self.assertIn("freed 0.0 GB, older copies too; 0.0 GB left; ", said)
        self.assertRegex(said, r"; \d+ GB free on the disk: unread ")
        self.assertIn("older copies 0.0 GB (1 binaries, 0 caches)", said)
        self.assertTrue(older[0].exists() and info.exists() and go.exists())
        self.assertFalse(older[1].exists())
        said = self.sweep("--cap-gb", "0.0035")
        self.assertIn("older copies 0.0 GB (1 binaries, 1 caches)", said)
        self.assertIn("over the 0.0035 GB cap", said)
        self.assertNotIn("every cache", said)
        self.assertTrue(lib.exists() and newest.exists() and only.exists() and keep.exists())
        self.assertFalse(any(p.exists() for p in older) or info.exists() or go.exists())

    def test_over_the_cap_the_incremental_caches_go_first_and_the_rest_stays(self):
        lib = self.file("debug/deps/libbig-aaaaaaaaaaaaaaaa.rlib", 0, size=1_000_000)
        current = self.cache("debug/incremental/salsa_edge-0abc", 0)
        self.file("debug/incremental/salsa_edge-0abc/s-1/big.bin", 0, size=3_000_000)
        release = self.cache("release/incremental/salsa_edge-1def", 0)
        said = self.sweep("--cap-gb", "0.002", "--dry-run")
        self.assertIn("would free", said)
        self.assertIn("every incremental cache too", said)
        self.assertTrue(current.exists())
        said = self.sweep("--cap-gb", "0.002")
        self.assertIn("every incremental cache too", said)
        self.assertIn("every cache 0.0 GB", said)
        self.assertIn("over the 0.002 GB cap", said)
        self.assertIn("the next compile of each crate is a full one", said)
        self.assertTrue(lib.exists())
        self.assertFalse(current.exists() or release.exists())
        self.assertIn("nothing stale", self.sweep("--cap-gb", "0.002"))

    def test_over_the_cap_without_them_it_goes_whole(self):
        self.file("debug/deps/libbig-aaaaaaaaaaaaaaaa.rlib", 0, size=3_000_000)
        self.cache("debug/incremental/salsa_edge-0abc", 0)
        said = self.sweep("--cap-gb", "0.002")
        self.assertFalse(self.target.exists())
        self.assertIn("the next build is a full one", said)

    def test_the_gates_runs_stay_when_the_rest_goes(self):
        lib = self.file("debug/deps/libbig-aaaaaaaaaaaaaaaa.rlib", 0, size=3_000_000)
        note = self.file("CACHEDIR.TAG", 0)
        log = self.file("gate/checks/20261229-1/logs/00.target.sweep.log", 0)
        said = self.sweep("--cap-gb", "0.002")
        self.assertIn("all of it: the next build is a full one", said)
        self.assertTrue(log.exists())
        self.assertFalse(lib.exists() or note.exists())

    def test_over_the_cap_what_the_newest_builds_dont_read_goes_first_and_nothing_is_built_again(self):
        # Two builds of the workspace, as a change to Cargo.lock leaves them: tokio with another
        # feature is a new hash for everything above it, and libc below it is the same unit in both.
        libc, libc_rlib = self.a_lib("libc", "", 0.1)
        kept, gone = [libc_rlib, libc.home], []
        for tag, age, features, into in (("old", 0.1, '["rt"]', gone), ("new", 0, '["fs", "rt"]', kept)):
            tokio, tokio_rlib = self.a_lib("tokio", tag, age, (libc,), features=features)
            script = self.unit("edge", tag, "build-script-build-script-build", age, (tokio,))
            ran = self.unit("edge", tag, "run-build-script-build-script-build", age, (script,))
            edge, edge_rlib = self.a_lib("edge", tag, age + 9 / DAY, (tokio, ran))
            unit_tests = self.unit("edge", tag, "test-lib-edge", age, (tokio, ran))
            audit, audit_exe = self.a_test("edge", tag, "audit", age, (edge, tokio))
            into += [tokio_rlib, edge_rlib, audit_exe, tokio.home, script.home, ran.home, edge.home, audit.home,
                     self.file(f"debug/deps/libtokio-{tokio.hash}.rmeta", age),
                     self.file(f"debug/deps/audit-{audit.hash}.d", age),
                     self.file(f"debug/deps/edge-{unit_tests.hash}", age, exe=True),
                     self.file(f"debug/build/edge-{script.hash}/build_script_build-{script.hash}", age, exe=True),
                     self.file(f"debug/build/edge-{ran.hash}/out/made.rs", age).parent.parent,
                     # The crate's library and its unit tests have an incremental cache each,
                     # written seconds before cargo wrote the unit's fingerprint.
                     self.cache(f"debug/incremental/edge-{tag}lib", age + 12 / DAY),
                     self.cache(f"debug/incremental/edge-{tag}tests", age + 2 / DAY)]
        kept.append(self.cache("debug/incremental/edge-failed", 0.09))  # no unit was built then: not judged
        self.assertIn("nothing stale", self.sweep())  # under the cap, both builds stay
        for dry in (("--dry-run",), ()):
            said = self.sweep("--cap-gb", "0.0045", *dry)
            self.assertIn(("would free" if dry else "freed") + " 0.0 GB that the newest builds don't read; 0.0 GB left; ", said)
            self.assertIn("unread 0.0 GB (6 units)", said)
            self.assertIn("over the 0.0045 GB cap", said)
            self.assertNotIn("older copies", said)
            self.assertEqual([p for p in kept if not p.exists()], [])
            self.assertEqual([p for p in gone if p.exists() != bool(dry)], [])
        self.assertIn("nothing stale", self.sweep("--cap-gb", "0.0045"))

    def test_a_test_that_is_no_more_goes_with_the_build_it_was_of(self):
        # The older build's test `removed` has no newer one of its name (the test was removed
        # since), and would hold that build's libraries. It shares them with a test that was built
        # again, and the hack it reads was built again more than 6 hours after it.
        names = lambda *paths: {str(p.relative_to(self.target)) for p in paths}
        for age, left_over in ((0.2, False), (0.3, True)):  # 4.8 hours, which a long change takes; 7.2
            shutil.rmtree(self.target, ignore_errors=True)
            proto, proto_rlib = self.a_lib("proto", "", 3)
            vectors, vectors_exe = self.a_test("proto", "", "vectors", 3, (proto,))  # old, and of no other build
            old_hack, old_rlib = self.a_lib("hack", "old", age, features='["a"]')
            old_edge, old_edge_rlib = self.a_lib("edge", "old", age, (old_hack,))
            removed, removed_exe = self.a_test("edge", "old", "removed", age, (old_edge,))
            self.assertEqual(self.unread(), set())  # the only build there is
            hack, rlib = self.a_lib("hack", "new", 0)
            edge, edge_rlib = self.a_lib("edge", "new", 0, (hack,))
            self.assertEqual(self.unread(), set())  # a library alone replaces no test
            old_audit, old_audit_exe = self.a_test("edge", "old", "audit", age, (old_edge,))
            audit, audit_exe = self.a_test("edge", "new", "audit", 0, (edge,))
            # Within the 6 hours it may be the other of two builds that take turns: it holds its
            # libraries, and the replaced test beside it needs nothing but itself.
            self.assertEqual(self.unread(), names(old_audit_exe, old_audit.home, old_rlib, old_edge_rlib, removed_exe,
                                                  old_hack.home, old_edge.home, removed.home) if left_over else set())

    def test_a_test_below_the_change_stays_though_clippy_built_its_build_script_since(self):
        # A dependency more for edge is a new hash for edge and its tests, and none for term below
        # it. term's test shares term's build script with edge's replaced test, and clippy has
        # built that script under its own hash since: one build under two hashes, not a newer copy.
        names = lambda *paths: {str(p.relative_to(self.target)) for p in paths}
        built = {}
        for tag, age, mode in (("tests", 0.5, 7), ("clippy", 0.2, 8)):
            script = self.unit("term", tag, "build-script-build-script-build", age)
            ran = self.unit("term", tag, "run-build-script-build-script-build", age, (script,))
            built[tag] = self.a_lib("term", tag, age, (ran,), mode=mode)[0], ran
        term, ran = built["tests"]
        scroll, scroll_exe = self.a_test("term", "tests", "scroll", 0.5, (term, ran))
        self.unit("term", "clippy", "test-integration-test-scroll", 0.2, built["clippy"], mode=8)
        old_edge, old_rlib = self.a_lib("edge", "old", 0.45, (term,))
        old_audit, old_exe = self.a_test("edge", "old", "audit", 0.45, (old_edge, term))
        url, _ = self.a_lib("url", "", 0)
        edge, _ = self.a_lib("edge", "new", 0, (term, url))
        self.a_test("edge", "new", "audit", 0, (edge, term))
        self.assertEqual(self.unread(), names(old_rlib, old_exe, old_edge.home, old_audit.home))
        self.assertTrue(scroll_exe.exists())

    def test_a_build_that_came_back_stays(self):
        # A branch's Cargo.lock, then main's again: the first build's hashes are asked for
        # once more, and what cargo built again of it is newer than the build between.
        names = lambda *paths: {str(p.relative_to(self.target)) for p in paths}
        made = {}
        for tag, age, features in (("first", 0.6, '["a"]'), ("between", 0.3, '["a", "b"]')):
            hack, hack_rlib = self.a_lib("hack", tag, age, features=features)
            edge, edge_rlib = self.a_lib("edge", tag, age, (hack,))
            audit, audit_exe = self.a_test("edge", tag, "audit", age, (edge,))
            other, other_exe = self.a_test("edge", tag, "other", age, (edge,))
            made[tag] = hack, edge, audit, other, hack_rlib, edge_rlib, audit_exe, other_exe
        hack, edge, audit, other, *files = made["first"]
        self.a_test("edge", "first", "audit", 0, (edge,))  # the same hash: cargo found the rest fresh
        # Nothing of the first goes, its test that cargo found fresh either. Nor of the build
        # between yet: its other test is the newest of its name and holds its libraries, so its
        # replaced test needs nothing but itself.
        self.assertEqual(self.unread(), set())
        # Once the other test is built again too, the build between has no root left.
        self.a_test("edge", "first", "other", 0, (edge,))
        self.assertEqual(self.unread(), names(*made["between"][4:], *(u.home for u in made["between"][:4])))

    def test_two_builds_that_take_turns_both_stay(self):
        # The tests' build has salsa-control's `test-support` and a dev recipe's has not: edge is
        # built for each, and `salsa` too (cargo builds it for the tests that run it, and records
        # none of them as built from it). Neither is the other's replacement, whichever is newer.
        names = lambda *paths: {str(p.relative_to(self.target)) for p in paths}
        hack, _ = self.a_lib("hack", "", 1)
        for tests_age, recipe_age in ((0.02, 0), (0, 0.02)):
            control, _ = self.a_lib("control", "tests", tests_age, (hack,), features='["test-support"]')
            edge, _ = self.a_lib("edge", "tests", tests_age, (control,))
            self.a_test("edge", "tests", "audit", tests_age, (edge,))
            salsa = self.unit("salsa", "tests", "bin-salsa", tests_age, (edge,))
            control2, control2_rlib = self.a_lib("control", "recipe", recipe_age, (hack,))
            edge2, edge2_rlib = self.a_lib("edge", "recipe", recipe_age, (control2,))
            salsa2 = self.unit("salsa", "recipe", "bin-salsa", recipe_age, (edge2,))
            # The recipe's binary, built before the tests', goes with the two libraries only it reads.
            self.assertEqual(self.unread(), names(salsa2.home, edge2.home, control2.home, edge2_rlib, control2_rlib)
                             if recipe_age else set())

    def test_two_versions_of_a_crate_that_one_build_reads_both_stay(self):
        syn1, syn1_rlib = self.a_lib("syn", "1", 2, path=1)
        syn2, syn2_rlib = self.a_lib("syn", "2", 0, path=2)  # another version is another source path
        derive, _ = self.a_lib("derive", "", 2, (syn1,))
        self.a_test("edge", "", "audit", 0, (derive, syn2))
        self.assertEqual(self.unread(), set())

    def test_clippys_build_of_a_build_script_is_not_a_newer_copy_of_the_tests(self):
        # Clippy builds a workspace crate's build script under another hash than the tests' build
        # does, in the same way from the same units: the tests, built before it, are still current.
        cc, _ = self.a_lib("cc", "", 1)
        for tag, age, mode in (("tests", 0.02, 7), ("clippy", 0.01, 8)):
            script = self.unit("term", tag, "build-script-build-script-build", age, (cc,))
            ran = self.unit("term", tag, "run-build-script-build-script-build", age, (script,))
            term, _ = self.a_lib("term", tag, age, (ran,), mode=mode)
            self.unit("term", tag, "test-integration-test-scroll", age, (term, ran), mode=mode)
        self.assertEqual(self.unread(), set())
        # The tests built again, from a build script built from another cc: the first build of
        # them goes. Clippy's stays: nothing has checked the crate again since.
        cc2, _ = self.a_lib("cc", "2", 0, features='["parallel"]')
        script = self.unit("term", "again", "build-script-build-script-build", 0, (cc2,))
        ran = self.unit("term", "again", "run-build-script-build-script-build", 0, (script,))
        term, _ = self.a_lib("term", "again", 0, (ran,))
        self.unit("term", "again", "test-integration-test-scroll", 0, (term, ran))
        gone = {Path(p).name for p in self.unread() if ".fingerprint" in p}
        self.assertEqual(gone, {f"term-{hashlib.sha256(f'term/{name}/tests'.encode()).hexdigest()[:16]}" for name in (
            "build-script-build-script-build", "run-build-script-build-script-build", "lib-term",
            "test-integration-test-scroll")})

    def test_a_unit_whose_build_failed_keeps_what_it_was_built_from(self):
        # Cargo removes a unit's fingerprint before it builds it again: after a compile error its
        # record is left alone, and what it was built from is what the next try reads.
        hack, rlib = self.a_lib("hack", "", 0.2)
        failed = self.unit("edge", "", "lib-edge", 0.1, (hack,), failed=True)
        self.assertEqual(self.unread(), set())
        self.assertTrue(failed.home.is_dir() and rlib.exists())

    def test_fingerprints_that_arent_cargos_leave_that_step_out(self):
        older = self.file("debug/deps/edge-2222222222222222", 0.01, size=3_000_000, exe=True)
        newest = self.file("debug/deps/edge-1111111111111111", 0, size=1_000_000, exe=True)
        hack, _ = self.a_lib("hack", "", 0)
        (hack.home / "lib-hack.json").write_text("{}")
        said = self.sweep("--cap-gb", "0.003")
        self.assertIn("unread: cargo's fingerprints aren't read (KeyError: 'target')", said)
        self.assertIn("older copies 0.0 GB (1 binaries", said)
        self.assertTrue(newest.exists() and hack.home.is_dir())
        self.assertFalse(older.exists())
        # Nor when most of what the units were built from is no unit it finds.
        shutil.rmtree(self.target)
        for n in range(3):
            self.unit("edge", str(n), f"test-integration-test-t{n}", 0, (Built(self.target, "", [n, "lost", False, n]),))
        with self.assertRaisesRegex(sweep_target.Unreadable, "3 of 3 units"):
            sweep_target.unread(self.target)

    def test_nothing_goes_while_cargo_builds(self):
        old = self.file("debug/deps/salsa-3333333333333333", 3, exe=True)
        self.file("debug/deps/salsa-1111111111111111", 0, exe=True)
        self.file("debug/deps/libbig-aaaaaaaaaaaaaaaa.rlib", 0, size=3_000_000)
        lock = self.file("release/.cargo-lock", 0, size=0)
        with open(lock) as f:
            fcntl.flock(f, fcntl.LOCK_SH)  # as a build holds it
            said = self.sweep("--cap-gb", "0.001")
            self.assertIn("cargo is building in it (release/.cargo-lock is held): nothing swept", said)
            self.assertTrue(old.exists())
        self.assertIn("over the 0.001 GB cap", self.sweep("--cap-gb", "0.001"))
        self.assertFalse(self.target.exists())

    def test_a_dry_run_removes_nothing(self):
        old = self.file("debug/deps/salsa-3333333333333333", 3, exe=True)
        self.file("debug/deps/salsa-1111111111111111", 0, exe=True)
        self.assertIn("would free", self.sweep("--dry-run", "--cap-gb", "0.000001"))
        self.assertTrue(old.exists())

    def test_nothing_to_do(self):
        self.file("debug/deps/salsa-1111111111111111", 0, exe=True)
        self.assertIn("nothing stale", self.sweep())
        shutil.rmtree(self.target)  # not os.removedirs: it goes on up, through an empty TMPDIR too
        self.assertIn("none yet", self.sweep())


class OnCargo(unittest.TestCase):
    """The rule on what cargo itself writes: it reads cargo's own records (`.fingerprint/`), which
    no document promises. A cargo that writes them otherwise fails here, not in a checkout at work."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.ws, self.target = Path(self.tmp.name) / "ws", Path(self.tmp.name) / "target"
        package = '[package]\nname = "{}"\nversion = "0.1.0"\nedition = "2021"\n[lib]\ntest = false\ndoctest = false\n'
        for rel, text in {
            "Cargo.toml": '[workspace]\nresolver = "2"\nmembers = ["extra", "low", "top"]\n',
            "extra/Cargo.toml": package.format("extra"),
            "extra/src/lib.rs": "pub fn extra() -> u32 {\n    0\n}\n",
            "low/Cargo.toml": package.format("low"),
            "low/build.rs": "fn main() {}\n",
            "low/src/lib.rs": "pub fn low() -> u32 {\n    1\n}\n",
            "low/tests/lowest.rs": "#[test]\nfn lowest() {\n    assert_eq!(low::low(), 1);\n}\n",
            "top/Cargo.toml": package.format("top") + '[dependencies]\nlow = { path = "../low" }\n',
            "top/src/lib.rs": "pub fn top() -> u32 {\n    low::low()\n}\n",
            "top/tests/it.rs": "#[test]\nfn it() {\n    assert_eq!(top::top(), 1);\n}\n",
        }.items():
            (self.ws / rel).parent.mkdir(parents=True, exist_ok=True)
            (self.ws / rel).write_text(text)

    def tearDown(self):
        self.tmp.cleanup()

    def env(self) -> dict[str, str]:
        """Cargo's environment, as nothing outside the workspace sets it up."""
        drop = ("CARGO_BUILD_", "CARGO_PROFILE_", "CARGO_TARGET_", "CARGO_ENCODED_RUSTFLAGS", "CARGO_INCREMENTAL",
                "RUSTFLAGS", "RUSTC_WRAPPER", "RUSTC_WORKSPACE_WRAPPER")
        env = {k: v for k, v in os.environ.items() if not k.startswith(drop)}
        return env | {"CARGO_TARGET_DIR": str(self.target), "CARGO_PROFILE_DEV_DEBUG": "0", "CARGO_TERM_COLOR": "never"}

    def cargo(self, *args: str) -> str:
        """Runs cargo on the workspace, as nothing outside it sets it up, and returns what it said."""
        if not shutil.which("cargo"):
            self.fail("no cargo: run these in the dev shell (nix develop -c …)")
        proc = subprocess.run(["cargo", *args, "--offline"], cwd=self.ws, env=self.env(), capture_output=True, text=True)
        self.assertEqual(proc.returncode, 0, proc.stderr)
        return proc.stderr

    def count(self, rel: str, name: str) -> int:
        """How many builds of NAME have something in target/REL: `NAME-HASH`, with or without an extension."""
        return len({p.name[len(name) + 1:].partition(".")[0] for p in (self.target / rel).glob(f"{name}-*")})

    def test_after_the_sweep_cargo_builds_nothing_again(self):
        # The tests' build, then clippy's, as the checks before a merge build debug/ (without their
        # --all-targets: fewer compiles, and the same build script of low's twice, since clippy
        # builds it under a hash of its own).
        self.assertIn("Compiling low v0.1.0", self.cargo("test", "--no-run"))
        self.assertIn("Checking top v0.1.0", self.cargo("clippy"))
        # A dependency more for top is a new hash for top and its test and none for low, as a
        # change to one crate's manifest is on a branch: the first build of top stays beside the second.
        manifest = self.ws / "top/Cargo.toml"
        manifest.write_text(manifest.read_text() + 'extra = { path = "../extra" }\n')
        again = self.cargo("test", "--no-run") + self.cargo("clippy")
        self.assertIn("Compiling top v0.1.0", again)
        self.assertNotIn("Compiling low", again)
        counts = lambda: [self.count("debug/deps", "libtop"), self.count("debug/deps", "it"),
                          self.count("debug/incremental", "top"), self.count("debug/deps", "liblow"),
                          self.count("debug/deps", "lowest"), self.count("debug/build", "low")]
        # top: the tests' library and clippy's check of it, twice each, and two tests. low: its
        # library and clippy's check, its test, and its build script built and run for each of the two.
        self.assertEqual(counts(), [4, 2, 4, 2, 1, 4])
        cap = (sweep_target.size(self.target) - 4096) / 1e9
        said = subprocess.run([sys.executable, "-I", str(SWEEP), "--cap-gb", repr(cap), str(self.target)],
                              capture_output=True, text=True, check=True).stdout
        self.assertIn("that the newest builds don't read", said)
        self.assertNotIn("older copies", said)
        # The first build of top went, with its incremental caches, and all of low's stayed: its
        # test too, which was built before clippy built its build script.
        self.assertEqual(counts(), [2, 1, 2, 2, 1, 4])
        # And what is left is whole: neither command compiles or checks a crate again.
        again = self.cargo("test", "--no-run") + self.cargo("clippy")
        self.assertNotRegex(again, r"Compiling|Checking|Running")
        self.assertEqual(again.count("Finished"), 2)

    def test_cargo_waits_for_the_sweep(self):
        # The sweep holds the locks that cargo takes to build, by their names in each build directory.
        self.cargo("test", "--no-run")
        self.assertEqual(sorted(p.name for p in (self.target / "debug").glob(".cargo*lock")), sorted(sweep_target.LOCKS))
        held, busy = sweep_target.hold(self.target)
        self.assertEqual(busy, "")
        with subprocess.Popen(["cargo", "test", "--no-run", "--offline"], cwd=self.ws, env=self.env(),
                              stderr=subprocess.PIPE, text=True) as proc:
            try:
                said, deadline = "", time.monotonic() + 60
                while "Blocking waiting for file lock" not in said and proc.poll() is None and time.monotonic() < deadline:
                    if select.select([proc.stderr], [], [], 1)[0]:
                        said += proc.stderr.readline()
                # Cargo waits, and doesn't go on until the sweep lets go.
                self.assertIn("Blocking waiting for file lock", said)
                self.assertIsNone(proc.poll())
            except BaseException:
                proc.kill()  # not left building in the directory that tearDown removes
                raise
            finally:
                for fd in held:
                    os.close(fd)
            self.assertEqual(proc.wait(timeout=120), 0, said + proc.stderr.read())


if __name__ == "__main__":
    unittest.main()

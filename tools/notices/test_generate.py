"""Tests of tools/notices/generate.py: licence expressions, and which licence a text is."""

import importlib.util
import sys
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("generate", HERE / "generate.py")
generate = importlib.util.module_from_spec(spec)
sys.modules["generate"] = generate
spec.loader.exec_module(generate)

ROOT = HERE.parents[1]
MIT = (ROOT / "licences/spdx/MIT.txt").read_text()
APACHE = (ROOT / "licences/spdx/Apache-2.0.txt").read_text()


class Expressions(unittest.TestCase):
    def test_a_choice_is_met_by_either_and_a_conjunction_by_both(self):
        tree = generate.parse("(MIT OR Apache-2.0) AND Unicode-3.0")
        self.assertEqual(generate.ids(tree), ["MIT", "Apache-2.0", "Unicode-3.0"])
        self.assertTrue(generate.met(tree, {"MIT", "Unicode-3.0"}))
        self.assertTrue(generate.met(tree, {"Apache-2.0", "Unicode-3.0"}))
        self.assertFalse(generate.met(tree, {"MIT", "Apache-2.0"}))
        self.assertFalse(generate.met(tree, {"Unicode-3.0"}))

    def test_the_old_slash_is_a_choice(self):
        self.assertEqual(generate.parse("MIT/Apache-2.0"), ("OR", ["MIT", "Apache-2.0"]))

    def test_an_exception_makes_a_licence_of_its_own(self):
        tree = generate.parse("Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT")
        self.assertEqual(generate.ids(tree), ["Apache-2.0 WITH LLVM-exception", "Apache-2.0", "MIT"])

    def test_what_is_no_expression_is_refused(self):
        for bad in ("", "MIT OR", "(MIT", "MIT Apache-2.0", "OR MIT"):
            with self.assertRaises(ValueError, msg=bad):
                generate.parse(bad)


class Texts(unittest.TestCase):
    def test_the_standard_texts_are_what_they_are(self):
        self.assertEqual(generate.licences_of(MIT), {"MIT"})
        self.assertEqual(generate.licences_of(APACHE), {"Apache-2.0"})
        for name in ("MPL-2.0", "BSD-2-Clause"):
            self.assertEqual(generate.licences_of((ROOT / f"licences/spdx/{name}.txt").read_text()), {name})

    def test_a_text_kept_as_a_comment_is_still_its_licence(self):
        commented = "\n".join("// " + line for line in MIT.splitlines())
        self.assertEqual(generate.licences_of(commented), {"MIT"})

    def test_a_readme_is_no_licence(self):
        self.assertEqual(generate.licences_of("Licensed under MIT or Apache-2.0, at your option."), set())

    def test_three_clauses_are_not_two(self):
        three = (ROOT / "licences/highway-1.2.0/LICENSE-BSD3").read_text()
        self.assertEqual(generate.licences_of(three), {"BSD-3-Clause"})


class Works(unittest.TestCase):
    def test_a_crate_with_no_text_is_given_the_standard_one_and_reported(self):
        import tempfile

        with tempfile.TemporaryDirectory(dir=ROOT / "target" if (ROOT / "target").is_dir() else None) as tmp:
            pkg = {
                "name": "bare",
                "version": "1.0.0",
                "license": "MIT OR Apache-2.0",
                "authors": ["A. Person <a@example.test>"],
                "manifest_path": str(Path(tmp) / "Cargo.toml"),
                "source": "registry+https://github.com/rust-lang/crates.io-index",
            }
            fallbacks: list[str] = []
            work = generate.crate_work(pkg, {generate.SERVER}, fallbacks)
            self.assertEqual(len(fallbacks), 1)
            self.assertIn("A. Person", work["note"])
            self.assertEqual({generate.licences_of(text).pop() for _, text in work["texts"]}, {"MIT", "Apache-2.0"})
            # With its own text, that text is kept whole and nothing stands in.
            (Path(tmp) / "LICENSE-MIT").write_text("Copyright (c) 2020 A. Person\n\n" + MIT.split("\n", 3)[3])
            fallbacks = []
            work = generate.crate_work(pkg, {generate.SERVER}, fallbacks)
            self.assertEqual(fallbacks, [])
            self.assertIsNone(work["note"])
            self.assertEqual([name for name, _ in work["texts"]], ["LICENSE-MIT"])
            self.assertTrue(work["texts"][0][1].startswith("Copyright (c) 2020 A. Person"))

    def test_each_text_is_written_once_whole(self):
        works = [
            {"name": n, "version": "1.0.0", "licence": "MIT", "from": "x", "where": {generate.SERVER}, "texts": [("LICENSE", MIT)], "note": None, "kind": "crate"}
            for n in ("a", "b")
        ]
        text = generate.render(works, [])
        self.assertEqual(text.count(MIT.rstrip("\n")), 1)
        self.assertIn("For: a 1.0.0 (LICENSE); b 1.0.0 (LICENSE)", text)
        self.assertIn("- a 1.0.0. MIT. [1]", text)


if __name__ == "__main__":
    unittest.main()

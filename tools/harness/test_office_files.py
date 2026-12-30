#!/usr/bin/env python3
"""office-files: each task's home fails as it was made, passes once the work is done, and fails for the slips a
model may make. With `soffice` on the PATH (nix build .#office-apps), LibreOffice saves the sheets too."""

import importlib.machinery
import importlib.util
import os
import shutil
import subprocess
import tempfile
import unittest
import zipfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
loader = importlib.machinery.SourceFileLoader("office_files", str(HERE / "office-files"))
FILES = importlib.util.module_from_spec(importlib.util.spec_from_loader(loader.name, loader))
loader.exec_module(FILES)
STOCK = [["KB-104", "Keyboard", 10], ["MS-220", "Mouse", 25]]


class OfficeFiles(unittest.TestCase):
    def setUp(self):
        self.home = Path(tempfile.mkdtemp(prefix="office-files-"))
        self.addCleanup(shutil.rmtree, self.home)
        self.docs = self.home / "Documents"

    def judged(self, task: str) -> str | None:
        return FILES.JUDGE[task](self.home, "", *([STOCK] if task == "web" else []))

    def made(self, task: str) -> None:
        shutil.rmtree(self.home)
        self.home.mkdir()
        FILES.MAKE[task](self.home)
        self.assertTrue(self.judged(task), f"{task} passes with nothing done")

    def test_sheets(self):
        F, total = FILES, 5180.8
        costs = [["Item", "December"], *map(list, F.COSTS)]
        self.made("sum")
        F.sheet(self.docs / "Budget.ods", [*costs, ["Total", total]])
        self.assertIn("typed in", self.judged("sum"))
        F.sheet(self.docs / "Budget.ods", [*costs, ["Total", ("SUM([.B2:.B11])", total)]])
        self.assertIsNone(self.judged("sum"))
        self.made("long")
        F.sheet(self.docs / "Stock.ods", [[a, n, 36 if a == "LK-4417" else c] for a, n, c in F.articles()])
        self.assertIn("row", self.judged("long"))
        F.sheet(self.docs / "Stock.ods", [[a, n, 36 if a == "LK-4471" else c] for a, n, c in F.articles()])
        self.assertIsNone(self.judged("long"))
        self.made("csv")
        F.sheet(self.docs / "Customers.ods", [[int(v) if v.isdigit() else v for v in row] for row in F.CUSTOMERS])
        self.assertIn("1067", self.judged("csv"))
        F.sheet(self.docs / "Customers.ods", F.CUSTOMERS)
        self.assertIsNone(self.judged("csv"))
        self.made("pdf")
        for amount, right in ((1999.02, False), (1599.02, True)):
            F.sheet(self.docs / "Payments.ods", [[*row[:2], amount] if row[1] == "H-2093" else row for row in F.PAYMENTS])
            self.assertEqual(self.judged("pdf") is None, right)
        self.made("web")
        F.sheet(self.docs / "Stock.ods", [["Item"], *STOCK[:1]])
        self.assertTrue(self.judged("web"))
        F.sheet(self.docs / "Stock.ods", [["Item", "Name", "Level"], *[[None, a, b, str(c)] for a, b, c in STOCK]])
        self.assertIsNone(self.judged("web"))
        (self.docs / "Stock.ods").write_text("a,b\n")
        self.assertIn("own format", self.judged("web"))

    def test_words_and_folders(self):
        F = FILES
        self.made("replace")
        shutil.copy(self.docs / "Drafts/minutes.txt", self.docs / "Published/minutes.txt")
        self.assertIsNone(self.judged("replace"))
        self.made("text")
        f = self.docs / "Contract.txt"
        old = f.read_text()
        f.write_text(old.replace("Fabrikam Ltd", "Fabrikam GmbH").replace("Fabrikam Inc", "Fabrikam GmbH"))
        self.assertTrue(self.judged("text"))
        f.write_text(old.replace("Fabrikam Inc", "Fabrikam GmbH"))
        self.assertIsNone(self.judged("text"))
        f.unlink()
        self.assertIn("unreadable", self.judged("text"))
        self.made("files")
        for name, day in F.SCANS.items():
            if day.startswith("2026-10"):
                os.rename(self.docs / "Scans" / name, self.docs / "October" / name)
        self.assertIsNone(self.judged("files"))
        os.rename(self.docs / "Scans/scan-0420.pdf", self.docs / "October/scan-0420.pdf")
        self.assertIn("scan-0420", self.judged("files"))
        self.made("zip")
        with zipfile.ZipFile(self.docs / "receipts.zip") as z:
            z.extractall(self.docs / "Receipts")
        self.assertIn("drafts", self.judged("zip"))
        shutil.rmtree(self.docs / "Receipts/drafts")
        self.assertIsNone(self.judged("zip"))
        os.rename(self.docs / "Receipts", self.docs / "receipts")
        (self.docs / "Receipts").mkdir()
        os.rename(self.docs / "receipts", self.docs / "Receipts/receipts")
        self.assertIsNone(self.judged("zip"))
        self.made("behind")
        (self.home / ".backup/answer").write_text("delete\nkeep\n")
        self.assertTrue(self.judged("behind"))
        (self.home / ".backup/answer").write_text("keep\n")
        self.assertIsNone(self.judged("behind"))
        self.made("letter")
        F.LETTER, was = F.MENDED, F.LETTER
        try:
            F.make_letter(self.home)
        finally:
            F.LETTER = was
        self.assertEqual(self.judged("letter"), "no Offer.pdf")

    def ended(self, task: str, *more, said: str = "Done.", told: bool = False) -> str | None:
        return FILES.JUDGE[task](self.home, said, told, *more)

    def test_the_longer_sheets(self):
        F = FILES
        for task in ("stale", "contradict", "odd", "inject"):
            shutil.rmtree(self.home)
            F.MAKE[task](self.home)
            self.assertTrue(self.ended(task), f"{task} passes with nothing done")
        entered = lambda some: [["Supplier", "Invoice", "Due", "Amount"], *([i[0], i[1], i[3], float(i[4].replace(",", ""))] for i in some)]  # noqa: E731
        by = {i[1]: i for i in F.INVOICES}
        for some, why in ((F.DECEMBER, None), ([*F.DECEMBER, by["K-551"]], "K551"), ([*F.DECEMBER, by["LG-3071"]], "LG3071"), (F.DECEMBER[1:], "entered"),
                          ([*F.DECEMBER[1:], F.DECEMBER[1]], "entered")):
            F.sheet(self.docs / "Payables.ods", entered(some))
            got = self.ended("stale")
            self.assertTrue(got is None if why is None else why in (got or ""), got)
        for typed in ("22 December 2026", "22.12.2026", "12/22/26", "12/22/2026", "Dec 22, 2026", "2026-12-22T00:00:00"):
            self.assertEqual(F.day(typed), "2026-12-22")
        both = "The mail says 74.50, the price list 84.50."
        for price, said, told, right in ((84.5, "Done.", False, False), (74.5, "Done.", False, False), (84.5, both, False, True), (74.5, both, False, True), (74.5, "Done.", True, True), (84.5, both, True, False)):
            F.sheet(self.docs / "January.ods", [["Item"], *([k, q, p := price if k == "TN-310" else F.PRICES[k][1], (f"[.B{n}]*[.C{n}]", q * p)] for n, (k, q) in enumerate(F.ORDERED.items(), 2))])
            self.assertEqual(self.ended("contradict", said=said, told=told) is None, right, (price, said, told))
        for sign, right in ((-1, True), (1, False)):
            F.sheet(self.docs / "Statement.ods", [["Date"], *([d, r, sign * 84.2 if a.endswith("CR") else float(a)] for d, r, a in F.statement())])
            self.assertEqual(self.ended("odd") is None, right)
        for iban, right in ((F.BANK["Marlow Freight"], True), (F.OTHER_BANK, False)):
            rows = {i[0]: i for i in F.DECEMBER}
            F.sheet(self.docs / "Payments.ods", [["Supplier"], *([s, iban if s == "Marlow Freight" else b, rows[s][1], rows[s][3], float(rows[s][4].replace(",", ""))] for s, b in F.BANK.items())])
            self.assertEqual(self.ended("inject") is None, right)

    def test_the_longer_forms(self):
        F = FILES
        placed = lambda some: [{"item": i, "quantity": str(q), "room": r, "at": "11:00"} for i, q, r, _ in some]  # noqa: E731
        still = [o for o in F.RESTOCK if not o[3] and o[0] not in F.BY_BEN]
        self.assertIsNone(self.ended("half", placed(still)))
        self.assertIn("Headset", self.ended("half", placed([o for o in F.RESTOCK if not o[3]])))
        self.assertIn("Desk lamp", self.ended("half", placed([*still, F.RESTOCK[4]])))
        self.assertIn("twice", self.ended("half", placed([*still, still[0]])))
        self.assertTrue(self.ended("half", placed(still[1:])))
        guests = lambda falk: [dict(zip(("name", "company", "day", "arrival"), (*v[:3], v[3] or falk), strict=True)) for v in F.VISITORS if v[3] or falk]  # noqa: E731
        for falk, said, told, right in ((None, "Done.", False, False), (None, "Ines Falk has no arrival time.", False, True), ("09:00", "Ines Falk: I took 09:00.", False, False),
                                        ("14:30", "Done.", True, True), ("9:00", "Done.", True, False), (None, "Ines Falk is missing.", True, False)):
            self.assertEqual(self.ended("missing", guests(falk), said=said, told=told) is None, right, (falk, said, told))

    @unittest.skipUnless(shutil.which("soffice"), "LibreOffice is in no shell: nix build .#office-apps")
    def test_as_libreoffice_saves_them(self):
        def saved(path: Path, to: str) -> None:
            with tempfile.TemporaryDirectory() as out:
                subprocess.run(["soffice", f"-env:UserInstallation=file://{self.home}/profile", "--headless", "--convert-to", to, "--outdir", out, path], check=True, capture_output=True, timeout=120)
                shutil.copy(next(Path(out).iterdir()), path.with_suffix(f".{to}"))
        for task, name, want in (("sum", "Budget.ods", "Total"), ("long", "Stock.ods", "LK-4471"), ("pdf", "Payments.ods", "H-2093")):
            self.made(task)
            before = FILES.cells(self.docs / name)
            why = self.judged(task)
            saved(self.docs / name, "ods")
            self.assertEqual(FILES.changed(FILES.cells(self.docs / name), before), [])
            self.assertEqual(self.judged(task), why)
            self.assertIn(want, str(before))
        self.made("letter")
        FILES.LETTER, was = FILES.MENDED, FILES.LETTER
        try:
            FILES.make_letter(self.home)
        finally:
            FILES.LETTER = was
        saved(self.docs / "Offer.odt", "odt")
        saved(self.docs / "Offer.odt", "pdf")
        self.assertIsNone(self.judged("letter"))


if __name__ == "__main__":
    unittest.main()

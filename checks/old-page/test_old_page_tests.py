"""old-page-tests.py's own tests: what makes it fail, without Playwright or the suite.

    python3 -I -m unittest discover -s checks/old-page -p 'test_*.py'
"""

from __future__ import annotations

import contextlib
import importlib.util
import io
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

_spec = importlib.util.spec_from_file_location("old_page_tests", Path(__file__).resolve().parent / "old-page-tests.py")
assert _spec is not None and _spec.loader is not None
check = importlib.util.module_from_spec(_spec)
sys.modules[_spec.name] = check  # its dataclasses look their module up
_spec.loader.exec_module(check)

IDS = {"conn-status", "terminal"}
PREFIXES = {"target-"}


class PageLeft(unittest.TestCase):
    """The old page's files, and its hook in a test, are gone and stay gone."""

    def left(self, files: dict[str, str]) -> list[str]:
        with tempfile.TemporaryDirectory() as d:
            web = Path(d) / "web"
            for name, text in files.items():
                (web / name).parent.mkdir(parents=True, exist_ok=True)
                (web / name).write_text(text)
            return check.page_left(web)

    def test_the_lite_viewer_and_the_app_s_tests_are_no_fault(self) -> None:
        self.assertEqual(
            self.left({
                "live-view.html": "",
                "src/live-view/main.ts": "",
                "tests/e2e/x.spec.ts": "// the old page's `window.__salsaTest` once\nwindow.__salsaAppTest.of();\n",
            }),
            [],
        )

    def test_the_page_or_a_source_of_it(self) -> None:
        self.assertEqual(len(self.left({"index.html": "<div data-testid=app></div>"})), 1)
        self.assertEqual(len(self.left({"src/main.ts": ""})), 1)
        self.assertEqual(len(self.left({"src/x/test-hook.ts": ""})), 1)

    def test_a_test_that_names_its_hook(self) -> None:
        self.assertEqual(len(self.left({"tests/e2e/helpers.ts": "page.evaluate(() => window.__salsaTest.stats());"})), 1)
        self.assertEqual(len(self.left({"tests/demo/vision.spec.ts": "window.__salsaTest.terminalText()"})), 1)

    def test_the_real_tree(self) -> None:
        self.assertEqual(check.page_left(check.WEB), [])


class Ids(unittest.TestCase):
    def test_the_kept_list_less_what_the_app_names(self) -> None:
        with tempfile.TemporaryDirectory() as d:
            listed = Path(d) / "ids.txt"
            # app-session-terminal is the app's own, so it isn't the old page's.
            listed.write_text("# header\nconn-status\napp-session-terminal\n\ntarget-*\n")
            with mock.patch.object(check, "IDS", listed):
                ids, prefixes = check.old_page_ids()
        self.assertEqual((ids, prefixes), ({"conn-status"}, {"target-"}))

    def test_the_real_list(self) -> None:
        ids, prefixes = check.old_page_ids()
        self.assertIn("conn-status", ids)
        self.assertEqual(prefixes, {"confirm-", "target-"})


class Faults(unittest.TestCase):
    def faults(self, text: str) -> list[str]:
        return check.own_faults(text, IDS, PREFIXES)

    def test_the_app_is_no_fault(self) -> None:
        text = """
          await page.goto(appUrl('targets/dev-ssh'));
          await page.goto(appUrl('?transport=wss', blackholeUrl()));
          await page.getByTestId('app-session-terminal').click();
          await page.getByTestId(`app-target-${name}`).click();
          window.__salsaAppTest.of().terminalText();
        """
        self.assertEqual(self.faults(text), [])

    def test_the_old_hook(self) -> None:
        self.assertEqual(len(self.faults("page.evaluate(() => window.__salsaTest.stats())")), 1)

    def test_an_old_test_id(self) -> None:
        self.assertEqual(len(self.faults("page.getByTestId('conn-status')")), 1)
        self.assertEqual(len(self.faults("""page.locator('[data-testid="terminal"] canvas')""")), 1)

    def test_an_old_made_test_id(self) -> None:
        self.assertEqual(len(self.faults("page.getByTestId(`target-${name}`)")), 1)

    def test_a_server_root(self) -> None:
        self.assertEqual(len(self.faults("await page.goto(salsaUrl());")), 1)
        self.assertEqual(len(self.faults("await page.goto(`${blackholeUrl()}/x`);")), 1)
        self.assertEqual(len(self.faults("await page.goto(process.env['SALSA_URL']!);")), 1)
        self.assertEqual(len(self.faults("await page.goto(process.env.SALSA_LOGIN_URL);")), 1)

    def test_an_old_query(self) -> None:
        self.assertEqual(len(self.faults("const u = `${salsaUrl()}/?join=${id}`;")), 1)

    def test_a_root_carried_to_a_goto(self) -> None:
        # `const u = salsaUrl(); await page.goto(u)` once passed.
        for text in [
            "const u = salsaUrl();\nawait page.goto(u);",
            "let u;\nu = blackholeUrl();\nconst v = u;\nawait page.goto(v);",
            "function home() { return salsaUrl(); }\nawait page.goto(home());",
            "async function at(page, base = salsaUrl()) { await page.goto(base); }",
            "async function at(page, base: string = salsaUrl()) { await page.goto(base); }",
            "await page.goto(true ? salsaUrl() + '/' : '');",
            "const u = salsaUrl();\nawait page.goto(c ? u : '');",
            "const where = { url: salsaUrl() };",
            # The server's own routes are whitelisted by name, not by a prefix of one.
            "await page.goto(`${salsaUrl()}/authority`);",
            "await page.goto(`${salsaUrl()}/mcp-old`);",
            "await page.goto(`${salsaUrl()}/?play=x`);",
        ]:
            with self.subTest(text=text):
                self.assertGreaterEqual(len(self.faults(text)), 1)

    def test_the_app_s_uses_of_a_root(self) -> None:
        text = """
          export function appUrl(path = '', base = salsaUrl()): string {
            return `${base}/app/${path}`;
          }
          export async function openTarget(page: Page, name: string, query = '', base = salsaUrl()) {
            await page.goto(appUrl(`targets/${name}${query}`, base));
          }
          export async function openAppShell(page: Page, query = '', base = salsaUrl()) {
            await openTarget(page, 'dev-ssh', query, base);
          }
          const api = await page.request.get(`${salsaUrl()}/api/targets`);
          await context.grantPermissions(['clipboard-read'], { origin: salsaUrl() });
          const logout = page.waitForResponse(`${loginUrl()}/auth/logout`);
          const authorize = `${loginUrl()}/oauth/authorize?${query}`;
          const mcp = await page.request.post(`${loginUrl()}/mcp`, {});
          await page.goto(appUrl('', blackholeUrl()));
          const root = loginUrl();
          await expect(page).toHaveURL(`${root}/app/`);
          // await page.goto(salsaUrl());  a comment opens no page
        """
        self.assertEqual(self.faults(text), [])

    def test_skips(self) -> None:
        for line in [
            "test.skip('x', f)",
            "test.fixme(true)",
            "test.describe.only('x')",
            "it.fail()",
            # Skips at run time once passed.
            "test.info().skip();",
            "testInfo.skip(true, 'later');",
            "testInfo?.fixme();",
            "const later = test.skip;",
            "testInfo['skip']();",
            "const { skip } = testInfo;",
            "const {\n  fixme,\n} = test.info();",
        ]:
            with self.subTest(line=line):
                self.assertRegex(line, check.SKIPS)
        for line in ["test.setTimeout(1)", "test.slow()", "expect(x).toBe('skip')", "const { skipped } = s;", "{ only: 1 }"]:
            with self.subTest(line=line):
                self.assertNotRegex(line, check.SKIPS)


class Imports(unittest.TestCase):
    def test_every_way_to_import_a_helper(self) -> None:
        text = """
          import { expect, test } from '@playwright/test';
          import { a, b as c, type T } from './one.ts';
          import * as h from "./two";
          import d, { e } from './three.js';
          import { f } from './other.spec.ts';
          export * from './four.ts';
          const m = await import('./five.ts');
        """
        imp = check.imports(text)
        self.assertEqual(imp.names, {"a": ("one.ts", "a"), "c": ("one.ts", "b"), "T": ("one.ts", "T"), "e": ("three.ts", "e")})
        self.assertEqual(imp.spaces, {"h": "two.ts", "d": "three.ts"})
        self.assertEqual(imp.stars, ["four.ts"])
        self.assertEqual(imp.whole, {"five.ts"})


class Helpers(unittest.TestCase):
    BODIES = {
        "a.ts": {
            "open": "export async function open(page) { await shell(page); }\n",
            "clean": "export async function clean(page) { await page.goto(appUrl()); }\n",
        },
        "b.ts": {
            "shell": "export async function shell(page) { await page.goto(salsaUrl()); }\n",
            "HOME": "export const HOME = salsaUrl();\n",
            "salsaUrl": "export function salsaUrl(): string {\n  const url = process.env['SALSA_URL'];\n  return url;\n}\n",
        },
        "c.ts": {"later": "export async function later(page) { const b = await import('./b.ts'); await b.shell(page); }\n"},
    }
    TAKEN = {
        "a.ts": check.Imports(names={"shell": ("b.ts", "shell")}),
        "b.ts": check.Imports(),
        "c.ts": check.Imports(),
        "d.ts": check.Imports(stars=["a.ts"]),
    }

    def faults(self, spec_text: str) -> list[str]:
        with tempfile.TemporaryDirectory() as d:
            spec = Path(d) / "x.spec.ts"
            spec.write_text(spec_text)
            return check.opens_old_page(spec, IDS, PREFIXES, (self.BODIES, self.TAKEN))

    def test_a_helper_that_opens_the_old_page_is_the_spec_s_fault(self) -> None:
        faults = self.faults("import { open } from './a.ts';\ntest('t', async ({ page }) => { await open(page); });\n")
        self.assertEqual(len(faults), 1)
        self.assertIn("through shell (b.ts: shell)", faults[0])
        self.assertEqual(self.faults("import { clean } from './a.ts';\n"), [])

    def test_a_root_helper_s_own_body_is_no_fault(self) -> None:
        self.assertEqual(self.faults("import { salsaUrl } from './b.ts';\nconst r = await page.request.get(`${salsaUrl()}/api/x`);\n"), [])

    def test_every_way_to_reach_a_helper(self) -> None:
        # `import * as h from './helpers.ts'` and `h.openShell(page)` once passed.
        for text in [
            "import * as h from './a.ts';\nawait h.open(page);\n",
            "import * as h from './a.ts';\nconst { open } = h;\n",
            "import h from './a.ts';\nawait h.open(page);\n",
            "import { open as o } from './a';\nawait o(page);\n",
            "const m = await import('./a.ts');\nawait m.open(page);\n",
            "import { open } from './d.ts';\n",
            "import { later } from './c.ts';\n",
            "import { HOME } from './b.ts';\nawait page.goto(HOME);\n",
        ]:
            with self.subTest(text=text):
                self.assertGreaterEqual(len(self.faults(text)), 1)
        self.assertEqual(self.faults("import * as h from './a.ts';\nawait h.clean(page);\n"), [])


class Main(unittest.TestCase):
    """main() over a list and a suite of the test's own."""

    def run_main(self, listed: str, suite: dict[str, list[dict]], spec: str = "") -> tuple[int, str]:
        with tempfile.TemporaryDirectory() as d:
            e2e = Path(d)
            (e2e / "x.spec.ts").write_text(spec)
            (e2e / "list.txt").write_text(listed)
            err = io.StringIO()
            with (
                mock.patch.multiple(
                    check,
                    LIST=e2e / "list.txt",
                    E2E=e2e,
                    suite=lambda: suite,
                    old_page_ids=lambda: (IDS, PREFIXES),
                    helpers=lambda: ({}, {}),
                ),
                contextlib.redirect_stderr(err),
                contextlib.redirect_stdout(io.StringIO()),
            ):
                code = check.main()
            return code, err.getvalue()

    @staticmethod
    def entry(title: str, status: str = "passed", annotations: list[str] | None = None) -> dict:
        return {"title": title, "status": status, "annotations": annotations or []}

    def test_all_there(self) -> None:
        code, err = self.run_main("# h\nx.spec.ts\n  one\n", {"x.spec.ts": [self.entry("one")]})
        self.assertEqual((code, err), (0, ""))

    def test_a_gone_test(self) -> None:
        code, err = self.run_main("x.spec.ts\n  one\n  two\n", {"x.spec.ts": [self.entry("one")]})
        self.assertEqual(code, 1)
        self.assertIn("'two' is gone", err)

    def test_a_skipped_test(self) -> None:
        for t in [self.entry("one", "skipped"), self.entry("one", annotations=["fixme"])]:
            code, err = self.run_main("x.spec.ts\n  one\n", {"x.spec.ts": [t]})
            self.assertEqual(code, 1)
            self.assertIn("is skipped", err)

    def test_a_skip_in_the_source(self) -> None:
        for spec in [
            "test.skip(true, 'later');\n",
            # Playwright's list expects these to pass, and the run reports them skipped.
            "test('one', async ({ page }) => {\n  test.info().skip();\n});\n",
            "test('one', async ({ page }, testInfo) => {\n  testInfo.skip(true, 'later');\n});\n",
        ]:
            with self.subTest(spec=spec):
                code, err = self.run_main("x.spec.ts\n  one\n", {"x.spec.ts": [self.entry("one")]}, spec)
                self.assertEqual(code, 1)
                self.assertIn("skips or focuses", err)

    def test_a_moved_file_on_the_old_page(self) -> None:
        suite = {"x.spec.ts": [self.entry("one")]}
        code, err = self.run_main("x.spec.ts moved\n  one\n", suite, "await page.goto(salsaUrl());\n")
        self.assertEqual(code, 1)
        self.assertIn("is marked moved, but opens the old page", err)
        self.assertEqual(self.run_main("x.spec.ts\n  one\n", suite, "await page.goto(salsaUrl());\n")[0], 0)

    def test_a_never_old_page_file_on_the_old_page(self) -> None:
        # A file marked as never having opened the old page is held to the moved files' rule.
        suite = {"x.spec.ts": [self.entry("one")]}
        code, err = self.run_main("x.spec.ts never-old-page\n  one\n", suite, "await page.goto(salsaUrl());\n")
        self.assertEqual(code, 1)
        self.assertIn("is marked never-old-page, but opens the old page", err)
        code, _ = self.run_main("x.spec.ts never-old-page\n  one\n", suite, "await page.goto(env('SALSA_EMBED_HOST_URL'));\n")
        self.assertEqual(code, 0)

    def test_write(self) -> None:
        # A regex named ROOT once shadowed the repository's path, and --write crashed
        # after writing the list. It writes the suite's old-page files (not the app's), keeps the
        # list's header and the files marked moved, says what it wrote and exits 0.
        self.assertIsInstance(check.ROOT, Path)
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            listed = root / "checks" / "old-page" / "list.txt"
            listed.parent.mkdir(parents=True)
            listed.write_text("# the header\n# kept\n\nw.spec.ts never-old-page\n  host\nx.spec.ts moved\n  one\ny.spec.ts\n  old\n")
            suite = {
                "w.spec.ts": [self.entry("host")],
                "x.spec.ts": [self.entry("one"), self.entry("two")],
                "y.spec.ts": [self.entry("new")],
                "app-z.spec.ts": [self.entry("the app's")],
            }
            out = io.StringIO()
            with (
                mock.patch.multiple(check, ROOT=root, LIST=listed, suite=lambda: suite),
                mock.patch.object(sys, "argv", ["old-page-tests.py", "--write"]),
                contextlib.redirect_stdout(out),
            ):
                code = check.main()
            self.assertEqual(code, 0)
            self.assertEqual(out.getvalue(), "wrote checks/old-page/list.txt\n")
            self.assertEqual(
                listed.read_text(),
                "# the header\n# kept\n\nw.spec.ts never-old-page\n  host\nx.spec.ts moved\n  one\n  two\ny.spec.ts\n  new\n",
            )

    def test_a_bad_line_or_no_list(self) -> None:
        with self.assertRaises(SystemExit):
            self.run_main("x.spec.ts gone\n", {})
        with self.assertRaises(SystemExit):
            self.run_main("x.spec.ts moved never-old-page\n", {})
        # With no list, the check fails: it doesn't pass with nothing listed.
        with tempfile.TemporaryDirectory() as d, mock.patch.multiple(check, LIST=Path(d) / "none.txt", suite=lambda: {}):
            with self.assertRaises(FileNotFoundError):
                check.main()

if __name__ == "__main__":
    unittest.main()

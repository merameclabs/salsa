"""e2e_pins.py's rules: which tests of the spec files a change doesn't edit pin what it changes.

Run: python3 -m unittest discover -s tools/checks -p 'test_e2e_pins.py' (the line scratch.e2e-pins).
"""

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import e2e_pins as P  # noqa: E402

FIXTURES = Path(__file__).resolve().parent / "testdata/pins/e2e"


def diff(path: str, *lines: str) -> str:
    """A diff of one hunk of `path` from its lines, each with its tag (' ', '-' or '+')."""
    return "\n".join([f"diff --git a/{path} b/{path}", f"--- a/{path}", f"+++ b/{path}", "@@ -1 +1 @@", *lines]) + "\n"


def spec(*body: str) -> str:
    return "\n".join(body) + "\n"


KEYS = spec(
    "test('home lists the targets', async () => {});",
    "",
    "test('each target is a name and a kind', async ({ request }) => {",
    "  const item = await (await request.get('/api/v1/targets')).json();",
    "  expect(Object.keys(item).sort()).toEqual(['kind', 'name']);",
    "});",
)


def never(_: str) -> bool:
    return False


class H264(unittest.TestCase):
    """Which picks need the build with Salsa's own H.264: a minutes' build no other test waits for."""

    FILE = spec(
        "import { env } from './desktop-helpers.ts';",
        "test('a recording plays', async () => {});",
        "test('an H.264 recording plays', async () => {",
        "  env('SALSA_E2E_VIDEO_STATE');",
        "});",
    )

    def test_the_test_that_uses_it_and_the_whole_file_do(self):
        self.assertTrue(P.needs_h264(self.FILE, 3))
        self.assertTrue(P.needs_h264(self.FILE, None))
        self.assertFalse(P.needs_h264(self.FILE, 2))

    def test_what_stands_outside_every_test_counts_for_each(self):
        for outside in ("const bin = () => h264DevBin();", "test.beforeEach(() => env('SALSA_VIDEO_URL'));"):
            self.assertTrue(P.needs_h264(self.FILE.replace("import { env } from './desktop-helpers.ts';", outside), 2), outside)

    def test_a_describe_counts_for_the_tests_in_it(self):
        text = spec("test.describe('video', () => {", "  test.beforeEach(() => env('SALSA_E2E_VIDEO_STATE'));",
                    "  test('a', async () => {});", "});")
        self.assertTrue(P.needs_h264(text, 3))
        self.assertTrue(P.needs_h264(spec("test.describe('d', () => {", "  test('a', async () => {});",
                                          "  test('b', async () => h264DevBin());", "});"), 1))

    def test_a_line_that_is_no_test_s_is_the_whole_file(self):
        self.assertTrue(P.needs_h264(self.FILE, 1))

    def test_the_playback_spec_s_h264_test_alone_needs_it(self):
        text = (Path(__file__).resolve().parents[2] / "web/tests/e2e/desktop-playback.spec.ts").read_text()
        need = [text.splitlines()[n - 1] for _, _, n in P.test_spans(text) if P.needs_h264(text, n)]
        self.assertEqual(need, ["test('an H.264 recording plays back with its colours', async ({ page }) => {"])


class Strings(unittest.TestCase):
    def test_a_line_s_strings_by_its_language(self):
        self.assertEqual(P.strings_of("a.ts", "f('a', \"b\", `c${x}d`) // 'e'"), ["a", "b", "c", "d"])
        self.assertEqual(P.strings_of("a.rs", "let c = 'x'; json!({\"name\": n}) // \"no\""), ["name"])
        self.assertEqual(P.strings_of("a.ts", "  // a comment's 'words'"), [])
        self.assertEqual(P.strings_of("a.sh", "x == 'a' # don't"), ["a"])
        self.assertEqual(P.strings_of("a.ts", "it's a 'b'"), ["s a "])  # words: no harm, no name

    def test_an_object_s_keys_are_no_list_s_names(self):
        self.assertEqual(P.names("a.json", ['{"name": "dev-ssh", "kind": "ssh"}']), ["dev-ssh", "ssh"])
        self.assertEqual(P.names("a.json", ['"required": ["name", "kind"]']), ["name", "kind"])

    def test_an_added_line_that_looks_like_a_header_is_the_hunk_s(self):
        d = diff("a.sql", "+++ b/elsewhere", '+"host"') + diff("b.rs", '+"kind"')
        self.assertEqual([(h.path, h.added) for h in P.hunks_of(d)],
                         [("a.sql", ["++ b/elsewhere", '"host"']), ("b.rs", ['"kind"'])])

    def test_a_list_s_items_beside_its_changed_line_are_near_it(self):
        h = P.hunks_of(diff("a.rs", " const TOOLS = [", '     "ask_person",', '     "wait_for",', '+    "message_person",',
                            ' ];', ' let x = "far";'))[0]
        self.assertEqual(P.names("a.rs", h.near()), ["ask_person", "wait_for", "message_person"])


class Lists(unittest.TestCase):
    def test_a_spec_s_list_of_the_names_a_change_adds_to_is_picked_at_its_test(self):
        d = diff("api/openapi.json", '-"required": ["name", "kind"]', '+"required": ["name", "kind", "host"]')
        picks = P.select(d, {"web/tests/e2e/app-home.spec.ts": KEYS}, never)
        self.assertEqual([(p.spec, p.line) for p in picks], [("web/tests/e2e/app-home.spec.ts", 3)])
        self.assertIn("pins a list api/openapi.json changes (host)", picks[0].why)
        self.assertEqual(P.targets(picks), ["tests/e2e/app-home.spec.ts:3"])

    def test_one_name_added_on_a_line_of_its_own(self):
        d = diff("crates/a/src/runs.rs", '     "kind",', '+    "host",', '     "name",')
        self.assertEqual(len(P.select(d, {"web/tests/e2e/a.spec.ts": KEYS}, never)), 1)

    def test_no_pick_when_the_names_stay_or_are_keys_or_few(self):
        specs = {"web/tests/e2e/a.spec.ts": KEYS}
        for d in [
            diff("a.ts", "-f(['kind', 'name']);", "+g(['kind', 'name']);"),  # the same names
            diff("a.json", '-{"kind": 1, "name": 2}', '+{"kind": 1, "name": 2, "host": 3}'),  # keys
            diff("a.ts", "-x(['kind']);", "+x(['kind', 'host']);"),  # one of the list's two
            diff("web/tests/e2e/b.spec.ts", "-x(['kind', 'name']);", "+x(['kind', 'name', 'host']);"),  # a spec's own
            diff("README.md", "-`['kind', 'name']`", "+`['kind', 'name', 'host']`"),  # a doc
        ]:
            self.assertEqual(P.select(d, specs, never), [], d)

    def test_a_list_outside_every_test_picks_the_whole_file(self):
        text = spec("const KEYS = ['kind', 'name'];", "test('x', () => {});")
        d = diff("a.rs", '-["name", "kind"]', '+["name", "kind", "host"]')
        picks = P.select(d, {"web/tests/e2e/a.spec.ts": text}, never)
        self.assertEqual(P.targets(picks), ["tests/e2e/a.spec.ts"])


class Family(unittest.TestCase):
    MENU = spec(
        "test('the menu', async ({ page }) => {",
        "  expect(items).toEqual(['app-session-menu-paste', 'app-session-menu-share', 'app-session-menu-teach', 'app-session-close']);",
        "});",
    )

    def test_a_spec_s_list_of_the_family_a_change_adds_a_name_to(self):
        d = diff("web/app/src/workspace/session.tsx", "     items.push(teach);",
                 "+    items.push({ testId: 'app-session-menu-pointer-lock', onSelect });")
        picks = P.select(d, {"web/tests/e2e/a.spec.ts": self.MENU}, never)
        self.assertEqual(P.targets(picks), ["tests/e2e/a.spec.ts:1"])
        self.assertEqual(picks[0].why, "family: web/tests/e2e/a.spec.ts:2 lists the app-session-menu-* names, "
                                       "and the change adds app-session-menu-pointer-lock")

    def test_not_a_list_that_has_it_too_few_a_short_prefix_a_move_or_not_the_product(self):
        specs = {"web/tests/e2e/a.spec.ts": self.MENU,
                 "web/tests/e2e/b.spec.ts": spec("test('b', () => { expect(x).toEqual(['app-session-menu-paste', 'app-session-menu-share']); });"),
                 "web/tests/e2e/c.spec.ts": spec("test('c', () => { expect(x).toEqual(['app-a', 'app-b', 'app-c']); });")}
        for d in [
            diff("web/app/src/s.tsx", "+  'app-session-menu-paste',"),  # the list has it
            diff("web/app/src/s.tsx", "-  'app-session-menu-old',", "+  'app-session-menu-new',") +  # a move
            diff("web/app/src/t.tsx", "-  'app-session-menu-new',"),
            diff("web/app/src/s.tsx", "+  'app-d',"),  # app- is under 8 characters
            diff("web/app/src/s.tsx", "-  'app-session-menu-copy',", "+  'app-session-menu-copy', 'x',"),  # the hunk had it
            diff("web/tests/e2e/helpers.ts", "+  'app-session-menu-new',"),  # a test's own
            diff("docs/a.md", "+ `'app-session-menu-new'`"),
        ]:
            self.assertEqual(P.select(d, specs, never), [], d)

    def test_half_of_the_list_and_three_at_least(self):
        self.assertEqual(P.family_prefixes("app-session-menu-pointer-lock"),
                         ["app-session-menu-pointer-", "app-session-menu-", "app-session-"])
        self.assertTrue(P.family_of(["ab-x", "ab-y", "ab-z", "c", "d", "e"], "ab-"))
        self.assertFalse(P.family_of(["ab-x", "ab-y", "ab-z", "c", "d", "e", "f"], "ab-"))
        self.assertFalse(P.family_of(["ab-x", "ab-y"], "ab-"))


class Operations(unittest.TestCase):
    """api/openapi.json's operations whose answer a change alters, and the tests that call them."""

    @staticmethod
    def api(delete="204", user_props=("id",), word="Removed.", error="Problem"):
        resp = {"description": word}
        if delete != "204":
            resp["content"] = {"application/json": {"schema": {"$ref": "#/components/schemas/User"}}}
        return P.json.dumps({"paths": {
            "/admin/users/{id}": {
                "get": {"operationId": "admin_user_get", "responses": {"200": {"content": {"application/json": {
                    "schema": {"$ref": "#/components/schemas/User"}}}}}},
                "delete": {"operationId": "admin_user_delete", "responses": {
                    delete: resp, "404": {"content": {"application/json": {"schema": {"$ref": f"#/components/schemas/{error}"}}}}}},
            }},
            "components": {"schemas": {"User": {"type": "object", "properties": {k: {"type": "string"} for k in user_props}},
                                       "Problem": {"type": "object"}, "Problem2": {"type": "string"}}}})

    SPEC = spec(
        "test('removes', async ({ page }) => {",
        "  const gone = page.waitForResponse((r) => r.request().method() === 'DELETE' && r.url().startsWith(`${url}/api/v1/admin/users/`));",
        "  expect((await gone).status()).toBe(204);",
        "});",
        "test('reads', async ({ request }) => {",
        "  expect((await request.get(`/api/v1/admin/users/${id}`)).ok()).toBe(true);",
        "});",
        "test('client', async () => { await api.adminUserDelete(id); });",
        "test('words', async () => { expect(x).toContain('admin/users is a page'); });",
    )

    def picks(self, old, new):
        return P.targets(P.select("", {"web/tests/e2e/a.spec.ts": self.SPEC}, never, [P.OPENAPI], (old, new)))

    def test_a_status_the_change_alters_picks_the_tests_that_call_it_by_its_method(self):
        self.assertEqual(self.picks(self.api(), self.api(delete="200")), ["tests/e2e/a.spec.ts:1", "tests/e2e/a.spec.ts:8"])

    def test_a_body_s_schema_by_its_name_not_a_member_it_gains(self):
        old = self.api()
        new = old.replace('"#/components/schemas/User"}}}}}}', '"#/components/schemas/Problem2"}}}}}}', 1)
        self.assertEqual(self.picks(old, new), ["tests/e2e/a.spec.ts:5"])
        self.assertEqual(self.picks(old, self.api(user_props=("id", "unreached"))), [])

    def test_not_its_words_nor_an_error_s_body(self):
        self.assertEqual(self.picks(self.api(), self.api(word="Gone.")), [])
        self.assertEqual(self.picks(self.api(), self.api(error="Problem2")), [])
        self.assertEqual(self.picks(self.api(), "{not json"), [])

    def test_an_error_it_answers_no_more_not_one_it_adds(self):
        old = self.api()
        doc = P.json.loads(old)
        doc["paths"]["/admin/users/{id}"]["delete"]["responses"]["503"] = {}
        self.assertEqual(self.picks(old, P.json.dumps(doc)), [])
        self.assertEqual(self.picks(P.json.dumps(doc), old), ["tests/e2e/a.spec.ts:1", "tests/e2e/a.spec.ts:8"])

    def test_an_inline_body_s_member_named_like_a_word_is_the_schema_s(self):
        def api(props):
            return P.json.dumps({"paths": {"/admin/users/{id}": {"get": {"operationId": "admin_user_get", "responses": {
                "200": {"content": {"application/json": {"schema": {"properties": {k: {} for k in props}}}}}}}}}})
        self.assertEqual(self.picks(api(("id", "title")), api(("id",))), ["tests/e2e/a.spec.ts:5"])

    def test_a_path_s_string_whole_from_the_root_or_to_its_last_parameter(self):
        pat = P.path_pattern("/admin/users/{id}")
        for s in ["'/api/v1/admin/users/x'", "`${url}/api/v1/admin/users/${u.id}`", "'/admin/users/x?y=1'",
                  "`${url}/api/v1/admin/users/`", "'http://h/api/v1/admin/users/1'"]:
            self.assertTrue(pat.search(s), s)
        for s in ["'/admin/users/x/roles'", "'/app/admin/users/x'", "'/api/v1/admin/users'", "'admin/users/x'"]:
            self.assertFalse(pat.search(s), s)


class Gone(unittest.TestCase):
    TEXT = spec("test('the panel says it', async ({ page }) => {",
                "  await expect(row).toHaveText('Failed: policy_denied');",
                "  // 'Retry later' was the old words",
                "});")

    def test_a_string_the_product_no_longer_has_picks_the_test_that_expects_it(self):
        d = diff("web/app/src/panel.tsx", "-  return `Failed: ${code}`;", "+  return t('step.failed', { code });",
                 "-  const later = 'Retry later';")
        gone = {"Failed: ": False}
        picks = P.select(d, {"web/tests/e2e/a.spec.ts": self.TEXT}, lambda s: gone.get(s, True))
        self.assertEqual([(p.line, p.why.split(" expects ")[1]) for p in picks], [(1, "'Failed: ', which the change removes")])

    def test_not_when_a_source_still_has_it_or_a_test_or_doc_removed_it(self):
        specs = {"web/tests/e2e/a.spec.ts": self.TEXT}
        self.assertEqual(P.select(diff("web/app/src/panel.tsx", "-  'Failed: '"), specs, lambda s: True), [])
        for path in ("checks/app/runs.sh", "web/tests/e2e/helpers.ts", "docs/a.md", "crates/a/src/x_tests.rs", "crates/a/tests/t.rs"):
            self.assertEqual(P.select(diff(path, "-  'Failed: '"), specs, never), [], path)


class Modules(unittest.TestCase):
    def test_a_spec_that_calls_the_module_by_its_name(self):
        text = spec("async function round(page) {", "  return (await typeahead(page)).stats;", "}",
                    "test('a', async ({ page }) => {", "  await round(page);", "});",
                    "test('b', async ({ page }) => {", "  expect(castEngine(page)).toBe(1);", "});")
        d = diff("web/packages/client/src/typeahead.ts", "+  numbers(): boolean {") + \
            diff("web/packages/client/src/player/cast-engine.ts", "-  x();", "+  y();")
        picks = P.select(d, {"web/tests/e2e/s4-perf.spec.ts": text}, never)
        self.assertEqual(P.targets(picks), ["tests/e2e/s4-perf.spec.ts"])  # round() is outside the tests
        self.assertEqual(sorted(p.why.split("`")[1] for p in picks), ["cast-engine", "typeahead"])

    def test_not_a_word_too_common_a_short_one_a_mention_or_a_unit_test(self):
        calls = spec("test('a', async ({ page }) => {", "  await terminal(page); // typeahead(page)", "});")
        specs = {f"web/tests/e2e/{n}.spec.ts": calls for n in "abcd"}
        for path in ("web/packages/client/src/terminal.ts", "web/app/src/api.ts", "web/packages/client/src/typeahead.ts",
                     "web/packages/client/src/terminal.test.ts", "crates/a/src/terminal.rs"):
            self.assertEqual(P.select(diff(path, "+x"), specs, never), [], path)


class Place(unittest.TestCase):
    def test_the_innermost_test_that_holds_it_past_strings_regexes_and_comments(self):
        text = spec(
            "test.describe('group (of two', () => {",  # a paren in a string
            "  test('one', async () => {",
            "    expect(x).toMatch(/\\(not a paren/);",
            "    const s = `a ${f(')')} b`; // )",
            "    HERE",
            "  });",
            "  HERE2",
            "});",
            "function helper() { HERE3 }",
        )
        self.assertEqual(P.place(text, text.index("HERE")), 2)
        self.assertEqual(P.place(text, text.index("HERE2")), 1)
        self.assertIsNone(P.place(text, text.index("HERE3")))

    def test_a_whole_file_takes_the_place_of_its_tests(self):
        picks = [P.Pick("web/tests/e2e/a.spec.ts", 3, ""), P.Pick("web/tests/e2e/a.spec.ts", None, ""),
                 P.Pick("web/tests/e2e/b.spec.ts", 7, ""), P.Pick("web/tests/e2e/b.spec.ts", 7, "")]
        self.assertEqual(P.targets(picks), ["tests/e2e/a.spec.ts", "tests/e2e/b.spec.ts:7"])


class Pictures(unittest.TestCase):
    GUIDES = spec(
        "test('the guides walked', async ({ page }) => {",
        "  await guideShot(page, 'admin-first-run.png');",
        "  await guideShot(page, 'admin-user.png');",
        "});",
        "test('no picture', async () => { /* guideShot(page) in a comment */ });",
    )

    def test_a_change_to_what_the_app_draws_picks_each_test_that_takes_a_picture(self):
        for path in ("web/app/src/admin/user.tsx", "web/app/src/messages/en.ts", "web/app/src/theme.css",
                     "web/packages/elements/src/agent.ts"):
            picks = P.select("", {"web/tests/e2e/app-guides.spec.ts": self.GUIDES}, never, [path])
            self.assertEqual(P.targets(picks), ["tests/e2e/app-guides.spec.ts:1"], path)
            self.assertIn(f"pictures: web/tests/e2e/app-guides.spec.ts:2 takes a guide's picture of what {path} draws",
                          [p.why for p in picks])

    def test_not_a_unit_test_another_package_or_the_server(self):
        for path in ("web/app/src/admin/user.test.ts", "web/packages/client/src/net/link.ts",
                     "crates/salsa-edge/src/app_api.rs", "docs/guides/admin.md"):
            self.assertEqual(P.select("", {"web/tests/e2e/app-guides.spec.ts": self.GUIDES}, never, [path]), [], path)

    GALLERY = spec(
        "test('the gallery', async ({ page }) => {",
        "  for (const theme of ['light', 'dark']) {",
        "    await expect(page).toHaveScreenshot(`gallery-${theme}.png`, { fullPage: true });",
        "    await expect(page)",
        "      .toHaveScreenshot('again.png');",
        "  }",
        "});",
        "test('a picture of its own', async ({ page }) => { await page.screenshot(); toHaveScreenshot(page); });",
        "test('in a comment', async () => { /* expect(page).toHaveScreenshot() */ });",
    )

    def test_a_change_to_what_the_app_draws_picks_each_test_that_compares_a_screenshot_with_its_baseline(self):
        path = "web/app/src/shell.tsx"
        picks = P.select("", {"web/tests/e2e/app-gallery.spec.ts": self.GALLERY}, never, [path])
        self.assertEqual(P.targets(picks), ["tests/e2e/app-gallery.spec.ts:1"])
        self.assertEqual([p.why for p in picks], [
            f"pictures: web/tests/e2e/app-gallery.spec.ts:3 compares a screenshot with its baseline of what {path} draws"])
        self.assertEqual(P.select("", {"web/tests/e2e/app-gallery.spec.ts": self.GALLERY}, never,
                                  ["web/packages/client/src/net/link.ts"]), [])


class Keyboard(unittest.TestCase):
    """A focusable control the change adds, and the tests that walk past it with Tab."""

    BAR = [
        '<div data-testid="app-bar">',
        '  <button data-testid="app-bar-far" />',
        '  <button data-testid="app-bar-before-2" />',
        '  <Button testId="app-bar-agent">Agent</Button>',
        '  <button',
        '    type="button"',
        '    data-testid="app-bar-full"',
        '  />',
        '  <a href="x" data-testid={`app-bar-item-${n}`}>x</a>',
        '  <p data-testid="app-bar-far-after" />',
        '</div>',
    ]
    WALKS = spec(
        "async function pressTo(page, key, id) { await page.keyboard.press(key); }",
        "test('from Full screen back to Agent', async ({ page }) => {",
        "  await expect(page.getByTestId('app-bar-full')).toBeFocused();",
        "  await page.keyboard.press('Shift+Tab');",
        "});",
        "test('Agent clicked, no keys', async ({ page }) => {",
        "  await page.getByTestId('app-bar-agent').click();",
        "});",
        "test('a walk elsewhere', async ({ page }) => {",
        "  await page.keyboard.press('Tab');",
        "  await page.getByTestId('app-bar-far').click();",
        "});",
        "test('by a helper', async ({ page }) => {",
        "  await pressTo(page, 'Tab', 'app-bar-item-2');",
        "});",
        "test('keys typed into a desktop', async ({ page }) => {",
        "  await xdo(['key', 'Tab']);",
        "  await page.getByTestId('app-bar-full').click();",
        "});",
    )

    def added(self, path: str, at: int, *new: str) -> tuple[str, dict]:
        """A diff that adds the lines `new` to BAR before its line `at` (1-based), and the file after it."""
        after = [*self.BAR[:at - 1], *new, *self.BAR[at - 1:]]
        lines = [f" {t}" for t in self.BAR[:at - 1]] + [f"+{t}" for t in new] + [f" {t}" for t in self.BAR[at - 1:]]
        return diff(path, *lines), {path: "\n".join(after) + "\n"}

    def picks(self, d: str, files: dict, specs: dict | None = None) -> list:
        return P.select(d, specs or {"web/tests/e2e/a.spec.ts": self.WALKS}, never, None, None, files.get)

    def test_a_control_put_between_two_picks_the_tests_that_walk_past_its_neighbours_with_tab(self):
        path = "web/app/src/workspace/bar.tsx"
        d, files = self.added(path, 5, '  <button data-testid="app-bar-ask">Ask</button>')
        picks = self.picks(d, files)
        self.assertEqual(P.targets(picks), ["tests/e2e/a.spec.ts:2", "tests/e2e/a.spec.ts:13"])
        self.assertEqual(picks[0].why, "keyboard: web/tests/e2e/a.spec.ts:4 walks with Tab past app-bar-full, beside the "
                                       f"control {path}:5 adds")
        self.assertIn("past app-bar-item-, beside", picks[1].why)  # a template's start: a family of ids

    def test_the_elements_too_and_the_neighbours_alone(self):
        path = "web/packages/elements/src/bar.ts"
        d, files = self.added(path, 2, "  const x = document.createElement('button');")
        # Its neighbours after it are app-bar-far and app-bar-before-2: the walk elsewhere passes the first.
        self.assertEqual(P.targets(self.picks(d, files)), ["tests/e2e/a.spec.ts:9"])
        # After Agent, app-bar-far is the third before it: not a neighbour, and the walk elsewhere stays out.
        d, files = self.added(path, 5, "  <input data-testid='app-bar-name' />")
        self.assertEqual(P.targets(self.picks(d, files)), ["tests/e2e/a.spec.ts:2", "tests/e2e/a.spec.ts:13"])

    def test_not_a_line_re_indented_a_comment_a_unit_test_the_server_or_no_control(self):
        path = "web/app/src/workspace/bar.tsx"
        lines = [f" {t}" for t in self.BAR[:4]] + ["-<button", "+  <button"] + [f" {t}" for t in self.BAR[5:]]
        self.assertEqual(self.picks(diff(path, *lines), {path: "\n".join(self.BAR)}), [])
        for p, line in [(path, "  // a <button> here, one day"), (path, "  <span data-testid='app-bar-note' />"),
                        ("web/app/src/workspace/bar.test.ts", "  <button />"), ("crates/a/src/bar.rs", "  <button />")]:
            d, files = self.added(p, 5, line)
            self.assertEqual(self.picks(d, files), [], (p, line))

    def test_a_walk_in_a_helper_outside_every_test_is_its_callers(self):
        helper = spec(
            "async function down(page) {",
            "  await page.getByTestId('app-bar-full').focus();",
            "  await page.keyboard.press('Tab');",
            "}",
            "test('calls it', async ({ page }) => { await down(page); });",
            "test('does not', async ({ page }) => { await page.getByTestId('app-bar-full').click(); });",
        )
        path = "web/app/src/workspace/bar.tsx"
        d, files = self.added(path, 5, "  <button>Ask</button>")
        self.assertEqual(P.targets(self.picks(d, files, {"web/tests/e2e/h.spec.ts": helper})), ["tests/e2e/h.spec.ts:5"])


class Failed(unittest.TestCase):
    """The spec files whose tests failed in a Playwright run, from its log (e2e.sh's rerun)."""

    RUN = "\n".join([
        "  ✘   3 [chromium] › tests/e2e/b.spec.ts:7:1 › one (1.0s)",
        "  1) [chromium] › tests/e2e/b.spec.ts:7:1 › one",
        "    Error: expected",
        "",
        "  3 failed",
        "    [chromium] › tests/e2e/b.spec.ts:7:1 › one @app ",
        "    [chromium] › tests/e2e/a.spec.ts:3:1 › two @app ",
        "    [chromium] › tests/e2e/b.spec.ts:7:1 › one @app ",
        "  1770 passed (32.8m)",
        "",
        "== e2e: try 1 failed (exit 1).",
    ])

    def test_each_failed_spec_file_once_in_its_order(self):
        self.assertEqual(P.failed(self.RUN), ["tests/e2e/b.spec.ts", "tests/e2e/a.spec.ts"])

    def test_nothing_when_the_log_can_t_say_every_failed_test(self):
        cases = {
            "no summary": "Error in global setup\n",
            "nothing failed": "  12 passed (3.0s)\n",
            "an error outside the tests": self.RUN.replace("  1770 passed", "  1 error was not a part of any test, see above for details\n  1770 passed"),
            "tests that didn't run": self.RUN.replace("  1770 passed", "  40 did not run\n  1770 passed"),
            "interrupted": self.RUN.replace("  1770 passed", "  1 interrupted\n    [chromium] › tests/e2e/c.spec.ts:1:1 › x\n  1770 passed"),
            "a count its lines don't match": self.RUN.replace("  3 failed", "  4 failed"),
        }
        for why, log in cases.items():
            self.assertEqual(P.failed(log), [], why)

    def test_a_red_run_of_main(self):
        """The real summary of a red run of main, as Playwright 1.64 writes it."""
        log = "\n".join([
            "  3 failed",
            "    [chromium] › tests/e2e/app-guides.spec.ts:95:1 › the guides walked: an admin sets up a new server from "
            "first run, and a person uses it @app ",
            "    [chromium] › tests/e2e/app-guides.spec.ts:95:1 › the guides walked: an admin sets up a new server from "
            "first run, and a person uses it @app ",
            "    [chromium] › tests/e2e/app-guides.spec.ts:95:1 › the guides walked: an admin sets up a new server from "
            "first run, and a person uses it @app ",
            "  1770 passed (32.8m)",
        ])
        self.assertEqual(P.failed(log), ["tests/e2e/app-guides.spec.ts"])


def recorded(case: str, source: bool = True, still=None) -> list:
    """What `select` says of a recorded change (testdata/pins/README.md): the change's diff and
    paths, the spec files it didn't edit, the changed sources it read, and the API before and
    after it, each as the rules were given them when the change merged."""
    d = FIXTURES / case
    text = lambda f: f.read_text() if f.is_file() else None  # noqa: E731
    changed = [p for p in (d / "changed.txt").read_text().split("\n") if p]
    specs = {P.SPEC_DIR + f.name[:-len(".txt")]: f.read_text() for f in sorted((d / "specs").glob("*.spec.ts.txt"))}
    if not specs or set(specs) & set(changed):
        raise AssertionError(f"{case}: its spec files are those the change didn't edit: {sorted(specs)}")
    asked = P.json.loads(text(d / "still-in.json") or "{}")  # a string it wasn't asked about then is a KeyError now
    api = (text(d / "openapi-before.json"), text(d / "openapi-after.json"))
    return P.select(text(d / "change.diff") or "", specs, still or asked.__getitem__, changed, api if any(api) else None,
                    (lambda path: text(d / "sources" / f"{path}.txt")) if source else None)


class Fixtures(unittest.TestCase):
    """A schema gains a required member, and the objects the specs write in its form."""

    SPEC = "web/tests/e2e/a.spec.ts"

    @staticmethod
    def api(*required):
        return P.json.dumps({"components": {"schemas": {"Run": {"type": "object", "required": list(required)}}}})

    def picks(self, body: str, new=("f",)):
        text = spec("test('one', async () => {});", "test('two', async () => {", f"  await answer({body});", "});")
        had = ("a", "b", "c", "d", "e")
        return P.by_fixtures((self.api(*had), self.api(*had, *new)), {self.SPEC: text})

    def test_an_object_of_that_form_without_the_new_member(self):
        picks = self.picks("{ a: 1, b: { f: 2 }, c: [{ f: 3 }], d, e: 'f: 4' }")  # f: another object's, or words
        self.assertEqual([(p.line, p.why) for p in picks], [(2, f"fixtures: {self.SPEC}:3 writes a Run without f")])

    def test_no_pick_when_it_has_it_or_may_or_is_another_s(self):
        for body in ("{ a, b, c, d, e, f: null }", "{ ...run, a, b, c, d, e }", "{ a, b, c, d }", "[a, b, c, d, e]"):
            self.assertEqual(self.picks(body), [], body)
        self.assertEqual(self.picks("{ a, b, c, d, e }", new=()), [])  # the schema gained nothing


class Recorded(unittest.TestCase):
    """The pins that failed only after their change merged, each from the change that broke it,
    recorded when it merged (testdata/pins/e2e/, a directory a change): the rules pick the test
    that failed."""

    CASES = {
        "target-keys-gained-host": "tests/e2e/terminal.spec.ts:10",  # target_list's keys gained host
        "player-hook-gained-selection": "tests/e2e/app-test-hook.spec.ts:151",  # the player hook gained selection()
        "typeahead-numbers-no-key-on-a-short-round-trip": "tests/e2e/s4-perf.spec.ts",
        "runner-tools-gained-message-person": "tests/e2e/app-runs-terminal-ask.spec.ts:47",  # the runner's tools
        # The guides' pictures, each stale after an edit of web/app/src.
        "guide-picture-ca-certificates-field": "tests/e2e/app-guides.spec.ts:98",  # admin-provider.png
        "guide-picture-connect-over-gained-salsa-client": "tests/e2e/app-guides.spec.ts:95",  # admin-new-target.png
        "guide-picture-roles-help-grew-a-line": "tests/e2e/app-guides.spec.ts:95",  # admin-new-target.png
        # The Session menu gained Pointer lock: desktop-keyboard pins its items at :441.
        "session-menu-gained-pointer-lock": "tests/e2e/desktop-keyboard.spec.ts:426",
        # The operations page put a link in the app's nav: the gallery's baselines.
        "gallery-nav-gained-operations-link": "tests/e2e/app-gallery.spec.ts:12",
    }

    def test_the_changes_that_broke_main(self):
        for case, want in self.CASES.items():
            self.assertIn(want, P.targets(recorded(case)), case)

    def test_the_user_removal_s_answer_against_the_spec_it_fixed(self):
        """Removing a person made DELETE /admin/users/{id} answer 200 and a UserRemoved, not 204;
        app-admin-roles.spec.ts:111 still asserted 204, which only a run of the whole suite caught.
        The change fixed the spec, so here the spec is as it was before it, and the change without it."""
        spec = "web/tests/e2e/app-admin-roles.spec.ts"
        picks = recorded("user-removal-answers-200-not-204", source=False, still=never)
        self.assertIn("tests/e2e/app-admin-roles.spec.ts:84", P.targets(picks))
        self.assertIn(f"operations: {spec}:109 calls DELETE /admin/users/{{id}} (admin_user_delete), whose answer the "
                      f"change alters", [p.why for p in picks])

    def test_a_run_a_spec_writes_that_lacks_what_a_run_came_to_require(self):
        """A run gained failed_step: the Runs list broke on app-runs-ended.spec.ts's own runs, made
        outside its tests, so the whole file is what runs; no other rule picks the test."""
        spec = "web/tests/e2e/app-runs-ended.spec.ts"
        picks = recorded("run-gained-failed-step", source=False, still=lambda _: True)
        self.assertIn("tests/e2e/app-runs-ended.spec.ts", P.targets(picks))
        self.assertIn(f"fixtures: {spec}:108 writes a Run without failed_step", [p.why for p in picks])

    def test_the_controls_that_reordered_the_keyboard_walks(self):
        """The walks that failed on main, each from the change whose control broke it: Ask between
        Agent and Full screen (three walks from Full screen back to Agent), Follow along after Take
        over (the marks' Tab from it to a mark's X), the hand's tip over the desktop's corner."""
        cases = {
            "keyboard-ask-between-agent-and-full-screen": [
                "tests/e2e/app-runs-keyboard.spec.ts:52", "tests/e2e/app-workspace-keyboard.spec.ts:43",
                "tests/e2e/app-workspace.spec.ts:91"],
            "keyboard-follow-along-after-take-over": ["tests/e2e/app-agent-marks.spec.ts:188"],
            "keyboard-hand-tip-over-the-desktop-corner": ["tests/e2e/app-agent-marks.spec.ts:188"],
        }
        for case, want in cases.items():
            picks = [p for p in recorded(case) if p.why.startswith("keyboard:")]
            for w in want:
                self.assertIn(w, P.targets(picks), case)


if __name__ == "__main__":
    unittest.main()

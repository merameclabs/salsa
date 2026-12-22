"""ui-words.py's own tests: a doc that names the old page's status bar, boxes or items fails.

    python3 -m unittest discover -s checks/docs -p 'test_*.py'
"""

from __future__ import annotations

import importlib.util
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("ui_words", HERE / "ui-words.py")
assert spec is not None and spec.loader is not None
ui_words = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ui_words)

GUIDE = Path("docs/homelab.md")
DESIGN = Path("crates/salsa-proto/README.md")


class Faults(unittest.TestCase):
    def test_the_old_page_s_words_fail_with_what_the_app_has(self):
        # Lines docs/homelab.md once had, each as it was.
        for line, instead in [
            ("Its status bar shows which: `transport: webtransport` or", "Details"),
            ("  session bar reads `egress: stills`. A watcher on V", "Details"),
            ("- **A line under the session bar says why** when a transfer is refused", "toast"),
            ("- **The page:** while actions wait for you, the main page's **Confirmations** box", "Inbox"),
            ("lists them in the Confirmations box and on the confirm page", "Inbox"),
            ("**From the page:** the main page's **Agents** box lists the agents", "Your agents"),
            ("- **`--dev`:** the dev agent's held calls wait for the dev page, which", "no sign-in"),
            ("  the **Keyboard** list in the status bar chooses", "Details"),
            ("layout (detected in Chrome and Edge, or chosen in the Keyboard list", "Preferences"),
            ("- **The Paste button** in the toolbar", "Paste from this computer"),
            ("with a Mute button that is remembered", "Mute sound"),
            ("  - **`?keyboard=physical`** in the page's address forces a mode", "Preferences"),
            ("  page asked for: `display: 2560x1600 at 200%`.", "Display: W × H"),
            ("    `keyboard: physical (de)`, `keyboard: physical`", "Keyboard: Physical"),
            ("  - `audio: playing`;", "Sound: Playing"),
            # The launch route's lines of docs/homelab.md and README.md, as they were.
            ("So the embed path and the page's never mix: nothing a person's cookie can mint (`/api/launch` and",
             "launch_create"),
            ("     or resuming one after a drop POSTs `/api/launch`, which answers a one-time code. The page",
             "launch_create"),
            # The approvals and agents routes' lines of docs/homelab.md, as they were.
            ("- `GET /api/agents/sessions`: `{\"sessions\": [SESSION…]}`, your agents' live sessions, newest",
             "agent_session_list"),
            ("- `POST /api/agents/sessions/{handle}/lease` with `{\"op\": \"pause\"}`, `{\"op\": \"hand_back\"}` or",
             "agent_session_lease"),
            ("  `curl -sk https://127.0.0.1:8443/api/approvals/A1 | jq -c .screen`", "approval_get"),
            ("  POST /api/agents/kill with {\"id\": ID}", "agent_kill"),
            # The recordings routes' lines of README.md and docs/homelab.md, as they were.
            ("     replaying the session's recording (`GET /api/recordings/ID/lines?first=F&count=C`, with the",
             "recording_lines"),
            ("first. The page fetches it from `GET /api/recordings/{id}/records[?from_ms=T]`, which verifies the",
             "recording_records"),
            # The passkey and OAuth routes, as the design doc and the code's comments named them.
            ("  `/api/passkeys…`, `/api/oauth/…`) are still served, since checks, the embed examples and",
             "passkey_list"),
            ("  `/api/passkeys…`, `/api/oauth/…`) are still served, since checks, the embed examples and",
             "connector_token_list"),
            ("- **Registering, listing and removing** (`login`): `/api/passkeys`, `register/start`,",
             "passkey_create"),
            ("  (`GET` and `POST /api/oauth/requests/{id}`) answer them each in its form;",
             "authorization_request_get"),
            ("  user: `GET` and `POST /api/oauth/connector-tokens`, `POST /api/oauth/connector-tokens/revoke`;",
             "connector_token_list"),
            ("`/api/oauth/grants` lists and revokes the user's grants.", "app_list"),
        ]:
            faults = ui_words.faults_in(GUIDE, line)
            self.assertTrue(faults, line)
            self.assertIn("docs/homelab.md:1:", faults[0])
            self.assertTrue(any(instead in f for f in faults), (line, faults))

    def test_what_the_app_shows_passes(self):
        text = "\n".join([
            "A session's details (its toolbar's **Details**) show which: `Transport: WebTransport`.",
            "The session's details read `Egress: Stills`, `Display: 2560 × 1600 at 200%`.",
            "- **A toast says why** when a transfer is refused.",
            "- **The app:** while actions wait for you, the **Inbox**'s **Confirmations** lists them",
            "**Keyboard layout** in the app's **Preferences** chooses between them.",
            "`https://HOST:PORT/app/?transport=wss` keeps the app on WSS.",
            "or resuming one after a drop calls the API's `launch_create` (`POST /api/v1/launches`),",
            "- `agent_session_list` (`GET /api/v1/me/agent-sessions`): `{\"items\": [SESSION…], \"next_cursor\"}`,",
            "`curl -sk https://127.0.0.1:8443/api/v1/me/approvals/A1 | jq -c .screen`",
            "`agent_kill` (`POST /api/v1/me/agents/{id}/kill`)",
            "replaying the session's recording (the API's `recording_lines`, `GET",
            "     /api/v1/recordings/ID/lines?first=F&count=C`, with the player's access rules).",
            "A person's passkeys are the API's `passkey_list` (`GET /api/v1/me/passkeys`), and their",
            "apps `app_list` (`/api/v1/me/apps`); a hosted client's link is `/oauth/authorize`.",
            "Sign in with a passkey through `/auth/passkey/start`.",
        ])
        self.assertEqual(ui_words.faults_in(GUIDE, text), [])

    def test_a_line_about_the_old_page_is_on_purpose(self):
        line = "  - **The old page's `?keyboard=physical`** is gone with it, as is its status bar."
        self.assertEqual(ui_words.faults_in(GUIDE, line), [])

    def test_a_protocol_doc_s_fields_are_not_the_status_bar_s_items(self):
        line = "  for `egress: rects`. A client resumes with `egress: passthrough`."
        self.assertEqual(ui_words.faults_in(DESIGN, line), [])
        # Its words for the page itself are still read.
        self.assertTrue(ui_words.faults_in(DESIGN, "the status bar's Keyboard list"))
        for path in ("README.md", "docs/agent-guide.md", "docs/guides/operator.md"):
            self.assertTrue(ui_words.faults_in(Path(path), line), path)

    def test_a_host_s_own_recordings_route_is_read_only_outside_the_host_docs(self):
        # The examples' backends serve `/api/recordings` of their own, which the embedding guide and
        # the elements' README show; anywhere else the path is the old page's.
        line = "recordings.source = (_, signal) => backend('/api/recordings', undefined, signal)"
        for host in ui_words.HOST_DOCS:
            self.assertEqual(ui_words.faults_in(Path(host), line), [], host)
        for path in ("README.md", "docs/design/web-app.md", "crates/salsa-rec/README.md"):
            faults = ui_words.faults_in(Path(path), line)
            self.assertTrue(any("recording_list" in f for f in faults), (path, faults))

    def test_each_line_is_named_once_per_old_word(self):
        faults = ui_words.faults_in(GUIDE, "ok\nthe status bar's `transport: wss`\nok")
        self.assertEqual(len(faults), 2)
        self.assertTrue(all(f.startswith("docs/homelab.md:2:") for f in faults))


class Main(unittest.TestCase):
    def test_the_living_docs_include_the_guides_and_leave_the_records(self):
        docs = {p.relative_to(ui_words.ROOT).as_posix() for p in ui_words.living_docs(ui_words.ROOT)}
        for doc in ("README.md", "docs/homelab.md", "docs/guides/operator.md",
                    "docs/guides/agents.md", "docs/design/web-app.md"):
            self.assertIn(doc, docs)
        self.assertFalse([d for d in docs if d.startswith("docs/reports/")])

    def test_a_file_with_the_old_words_exits_1(self):
        with tempfile.TemporaryDirectory() as tmp:
            bad = Path(tmp) / "bad.md"
            bad.write_text("Its session bar reads it.\n", encoding="utf-8")
            good = Path(tmp) / "good.md"
            good.write_text("Its details read it.\n", encoding="utf-8")
            self.assertEqual(ui_words.main([str(good)]), 0)
            self.assertEqual(ui_words.main([str(good), str(bad)]), 1)


if __name__ == "__main__":
    unittest.main()

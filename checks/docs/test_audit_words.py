"""audit-words.py's own tests: the admin guide's Audit log lists only what the server audits.

    python3 -m unittest discover -s checks/docs -p 'test_*.py'
"""

from __future__ import annotations

import importlib.util
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("audit_words", HERE / "audit-words.py")
assert spec is not None and spec.loader is not None
audit_words = importlib.util.module_from_spec(spec)
spec.loader.exec_module(audit_words)

ACTIONS = {"session.opened", "session.ended", "setup.completed", "role.granted", "agent.killed"}
WHAT = ("Find entries by **What** (an action such as `session.ended`, or a family such as "
        "`session`), **Who**.")


def guide(listed: str, what: str = WHAT) -> str:
    return (f"## Live sessions\n\nThe **Audit log** has everything the server audited, newest "
            f"first: {listed}. Each entry says when.\n{what}\n\n## Next\n")


class Faults(unittest.TestCase):
    def test_the_guide_as_verify_found_it_fails(self):
        # Sign-ins listed, which the server never audits.
        faults = audit_words.faults_in(
            guide("sign-ins and first run, roles granted, sessions opened and ended, kills"),
            ACTIONS)
        self.assertTrue(any("'sign-ins and first run'" in f for f in faults), faults)

    def test_sign_ins_fail_whatever_their_brackets_say(self):
        for listed in ("sign-ins and first run (`setup`)", "sign-ins (`session`)",
                       "logins (`role`)"):
            faults = audit_words.faults_in(guide(listed), ACTIONS)
            self.assertTrue(any("sign-in isn't audited" in f for f in faults), (listed, faults))

    def test_a_sign_in_passes_once_the_server_audits_one(self):
        faults = audit_words.faults_in(guide("sign-ins (`user`)"), ACTIONS | {"user.signed_in"})
        self.assertEqual(faults, [])

    def test_a_family_or_action_the_server_lacks_fails(self):
        faults = audit_words.faults_in(guide("first run (`setup`), sign-outs (`signout`)"), ACTIONS)
        self.assertEqual(len(faults), 1, faults)
        self.assertIn("`signout` is no action or family", faults[0])

    def test_what_s_examples_are_the_server_s(self):
        faults = audit_words.faults_in(
            guide("first run (`setup`)", WHAT.replace("session.ended", "session.finished")),
            ACTIONS)
        self.assertEqual(len(faults), 1, faults)
        self.assertIn("`session.finished`", faults[0])

    def test_the_server_s_kinds_pass(self):
        listed = ("first run (`setup.completed`), roles granted (`role`), sessions opened and "
                  "ended (`session`), agents' kills (`agent`, `session.ended`), and more")
        self.assertEqual(audit_words.faults_in(guide(listed), ACTIONS), [])

    def test_a_guide_without_the_paragraph_fails(self):
        self.assertTrue(audit_words.faults_in("## Audit\n\nNothing here.\n", ACTIONS))


class Actions(unittest.TestCase):
    def test_reads_event_action_s_names(self):
        rs = ('impl Event {\n    pub fn action(&self) -> &\'static str {\n        match self {\n'
              '            Self::SessionOpened { .. } => "session.opened",\n'
              '            Self::SecretRemoved => "secret.removed",\n        }\n    }\n\n'
              '    pub fn detail(&self) -> Value {\n        x => "not.an_action",\n    }\n}\n')
        self.assertEqual(audit_words.actions(rs), {"session.opened", "secret.removed"})

    def test_the_server_s_list_is_read(self):
        acts = audit_words.actions(audit_words.AUDIT_RS.read_text(encoding="utf-8"))
        self.assertIn("setup.completed", acts)
        self.assertIn("session.ended", acts)


if __name__ == "__main__":
    unittest.main()

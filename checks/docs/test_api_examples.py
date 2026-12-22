"""api-examples.py's own tests: the living docs' curl examples name operations, with preconditions.

    python3 -m unittest discover -s checks/docs -p 'test_*.py'
"""

from __future__ import annotations

import importlib.util
import json
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("api_examples", HERE / "api-examples.py")
assert spec is not None and spec.loader is not None
api_examples = importlib.util.module_from_spec(spec)
spec.loader.exec_module(api_examples)

CONTRACT = {
    "paths": {
        "/admin/targets/{name}/templates": {
            "get": {"operationId": "admin_field_template_list", "responses": {"200": {}}},
        },
        "/admin/targets/{name}/templates/{template}": {
            "parameters": [],
            "put": {"operationId": "admin_field_template_put", "responses": {"201": {}, "428": {}}},
            "delete": {"operationId": "admin_field_template_delete", "responses": {"428": {}}},
        },
    }
}

# docs/homelab.md's commands as they once were: run as written, each answered 428.
STALE = """\
  ```sh
  curl --json '{"approval": "ap-…"}' -X PUT …/api/v1/admin/targets/desk1/templates/login-otp
  ```
  ```sh
  curl -X DELETE …/api/v1/admin/targets/desk1/templates/login-otp
  ```
"""
NOW = """\
  ```sh
  curl --json '{"approval": "ap-…"}' -H 'If-None-Match: *' \\
    -X PUT …/api/v1/admin/targets/desk1/templates/login-otp
  ```
  `GET …/templates` lists them (`curl …/api/v1/admin/targets/desk1/templates`), and:

  ```sh
  curl -H 'If-Match: "…"' -X DELETE …/api/v1/admin/targets/desk1/templates/login-otp
  curl -s "$M/messages" | jq '.[] | .to'   # the server's, isn't the API's: not read
  ```
"""


def check(homelab: str) -> list[str]:
    with tempfile.TemporaryDirectory() as d:
        root = Path(d)
        (root / "api").mkdir()
        (root / "api/openapi.json").write_text(json.dumps(CONTRACT))
        (root / "docs").mkdir()
        (root / "docs/homelab.md").write_text(homelab)
        return api_examples.faults(root)


class ApiExamples(unittest.TestCase):
    def test_an_edit_without_its_precondition_is_named(self) -> None:
        found = check(STALE)
        self.assertEqual(len(found), 2, found)
        self.assertIn("docs/homelab.md:2: PUT /admin/targets/desk1/templates/login-otp", found[0])
        self.assertIn("admin_field_template_put", found[0])
        self.assertIn("docs/homelab.md:5: DELETE", found[1])

    def test_the_commands_with_their_preconditions_pass(self) -> None:
        self.assertEqual(check(NOW), [])

    def test_a_command_s_lines_are_one_command(self) -> None:
        self.assertEqual(
            api_examples.commands(NOW)[0],
            (2, "curl --json '{\"approval\": \"ap-…\"}' -H 'If-None-Match: *'  "
                "-X PUT …/api/v1/admin/targets/desk1/templates/login-otp"),
        )

    def test_a_path_the_contract_has_no_operation_for_is_named(self) -> None:
        found = check("`curl -X POST …/api/v1/admin/targets/desk1/templates`\n")
        self.assertEqual(
            found,
            ["docs/homelab.md:1: POST /admin/targets/desk1/templates is no operation of "
             "api/openapi.json"],
        )


if __name__ == "__main__":
    unittest.main()

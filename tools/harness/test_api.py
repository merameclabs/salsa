"""Tests of tools/harness/api against test_agent_run.py's stand-in for the server's API, --dev's or
a signed-in server's with its test IdP (checks/harness/gate.sh's `agent-run.unit` runs every
test_*.py here)."""

import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from test_agent_run import USERS, VIDEO, Api

HERE = Path(__file__).resolve().parent
API = HERE / "api"


# Two sessions open, newest first, as `live_session_list` answers them: an agent's desktop and a
# person's terminal; and a third, so that `api sessions` reads a second page.
LIVE = [
    {"id": "s-" + "a" * 24, "kind": "desktop", "target": "dev-vnc", "who": "dev", "handle": "sh-" + "1" * 24},
    {"id": "s-" + "b" * 24, "kind": "terminal", "target": "dev-ssh", "who": "bob@example.test", "handle": None},
    {"id": "s-" + "c" * 24, "kind": "desktop", "target": "dev-vnc", "who": "alice@example.test", "handle": None},
]

# A stand-in for `salsa-dev agent headers`: what it was asked, a line each, and the two headers.
FAKE_SALSA_DEV = """#!/bin/sh
printf '%s\\n' "$*" >> "$FAKE_LOG"
[ -n "$FAKE_FAIL" ] && { echo 'error: POST /oauth/token answered 401' >&2; exit 1; }
echo 'Authorization: DPoP tok-1'
echo 'DPoP: proof-1'
"""


class ApiTool(unittest.TestCase):
    def call(self, api: Api | None, *args: str, stdin: str | None = None, env: dict | None = None) -> subprocess.CompletedProcess:
        e = {k: v for k, v in os.environ.items() if k not in ("SALSA_SLOT", "SALSA_STATE_DIR", "SALSA_DEV_BIN")}
        url = ["--url", api.url] if api and not {"--agent", "--agent-file"} & set(args) else []
        return subprocess.run([sys.executable, "-I", str(API), *url, *args], capture_output=True, text=True,
                              env={**e, **(env or {})}, input=stdin, timeout=60)

    def agent(self, api: Api) -> dict:
        """A dev agent's state directory (dev-agent.json naming the stand-in) and a fake salsa-dev."""
        d = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, d)
        (d / "dev-agent.json").write_text(json.dumps({"url": api.url, "principal": "dev", "key_file": "k.pem"}))
        (d / "salsa-dev").write_text(FAKE_SALSA_DEV)
        (d / "salsa-dev").chmod(0o755)
        return {"SALSA_STATE_DIR": str(d), "SALSA_DEV_BIN": str(d / "salsa-dev"), "FAKE_LOG": str(d / "log")}

    def test_the_four_calls_sessions_and_an_agents_operations(self):
        # The calls four items couldn't make (a sessions list and its id, a DELETE, an admin POST,
        # a PUT that creates), on --dev's server.
        api = Api()
        self.addCleanup(api.close)
        api.live = [dict(s) for s in LIVE]
        # `api sessions`: each open session's id, kind, target, who and handle, over both pages.
        p = self.call(api, "sessions")
        self.assertEqual((p.returncode, p.stderr), (0, "3 open (ID KIND TARGET WHO HANDLE)\n"))
        self.assertEqual([line.split("\t") for line in p.stdout.splitlines()],
                         [[s["id"], s["kind"], s["target"], s["who"], s["handle"] or "-"] for s in LIVE])
        p = self.call(api, "sessions", "dev-ssh")
        self.assertEqual((p.returncode, p.stdout, p.stderr), (0, f"{LIVE[1]['id']}\tterminal\tdev-ssh\tbob@example.test\t-\n",
                                                              "1 open on dev-ssh (ID KIND TARGET WHO HANDLE)\n"))
        p = self.call(api, "sessions", "nope")
        self.assertEqual((p.returncode, p.stdout, p.stderr), (1, "", "0 open on nope (ID KIND TARGET WHO HANDLE)\n"))
        self.assertEqual({c[1] for c in api.calls}, {"/api/v1/live-sessions?limit=200", "/api/v1/live-sessions?limit=200&cursor=2"})
        # Its id names the session in --dev's own routes, taken as they are.
        sid = self.call(api, "sessions", "dev-vnc").stdout.split("\t")[0]
        p = self.call(api, "GET", f"/api/dev/sessions/{sid}/stats")
        self.assertEqual((p.returncode, p.stderr, json.loads(p.stdout)["frames"]), (0, "HTTP 200\n", 2))
        self.assertEqual(api.calls[-1][1], f"/api/dev/sessions/{sid}/stats")
        # An agent's operations, as the dev user: refused, and told the person's way and the agent's.
        p = self.call(api, "GET", "/sessions")
        self.assertEqual(p.returncode, 1)
        self.assertIn("HTTP 401 (GET /sessions (session_list) is an agent's operation, DPoP alone: a person's list "
                      "of the open sessions is `api sessions`", p.stderr)
        self.assertIn("api --agent GET /sessions)", p.stderr)
        p = self.call(api, "DELETE", f"/sessions/{LIVE[0]['handle']}")
        self.assertIn("an admin ends a session with POST /admin/live-sessions/ID/end", p.stderr)
        # As the dev agent they are made: its token and proof for that method and URL.
        env = self.agent(api)
        p = self.call(api, "--agent", "GET", "/sessions", env=env)
        self.assertEqual((p.returncode, p.stderr, json.loads(p.stdout)), (0, "HTTP 200\n", {"sessions": [
            {"handle": LIVE[0]["handle"], "target": "dev-vnc"}]}))
        sent = api.calls[-1][2]
        self.assertEqual((sent["authorization"], sent["dpop"]), ("DPoP tok-1", "proof-1"))
        self.assertNotIn("cookie", sent)
        p = self.call(api, "--agent", "DELETE", f"/sessions/{LIVE[0]['handle']}", env=env)
        self.assertEqual((p.returncode, p.stderr), (0, "HTTP 204\n"))
        asked = Path(env["FAKE_LOG"]).read_text().splitlines()
        self.assertEqual(asked[-1], f"agent headers --agent-file {env['SALSA_STATE_DIR']}/dev-agent.json --insecure "
                                    f"--method DELETE --url {api.url}/api/v1/sessions/{LIVE[0]['handle']}")
        # --agent-file names any agent's file.
        p = self.call(api, "--agent-file", f"{env['SALSA_STATE_DIR']}/dev-agent.json", "GET", "/sessions",
                      env={"SALSA_DEV_BIN": env["SALSA_DEV_BIN"], "FAKE_LOG": env["FAKE_LOG"]})
        self.assertEqual((p.returncode, p.stderr), (0, "HTTP 200\n"))
        # An admin ends a session, by the id `api sessions` printed.
        p = self.call(api, "POST", f"/admin/live-sessions/{LIVE[2]['id']}/end")
        self.assertEqual((p.returncode, p.stderr), (0, "HTTP 204\n"))
        self.assertEqual([s["id"] for s in api.live], [LIVE[1]["id"]])
        # An admin POST that is no operation: what the path and the one under it take.
        p = self.call(api, "POST", "/admin/targets", '{"name": "t1"}')
        self.assertEqual(p.returncode, 1)
        self.assertIn("HTTP 401 (POST /admin/targets is no operation of the API: /admin/targets takes GET; "
                      "/admin/targets/{name} takes DELETE, GET, PUT (a PUT of a new one, with -H 'If-None-Match: *')", p.stderr)
        # A PUT that creates: without a precondition 428, told which; with If-None-Match 201, then 412.
        p = self.call(api, "PUT", "/admin/targets/t1", '{"name": "t1"}')
        self.assertEqual(p.returncode, 1)
        self.assertIn("HTTP 428 (it wants a precondition: -H 'If-None-Match: *' to create", p.stderr)
        p = self.call(api, "-H", "If-None-Match: *", "PUT", "/admin/targets/t1", '{"name": "t1"}')
        self.assertEqual((p.returncode, p.stderr), (0, "HTTP 201\n"))
        self.assertEqual(self.call(api, "-H", "If-None-Match: *", "PUT", "/admin/targets/t1", "{}").stderr, "HTTP 412\n")

    def test_sessions_as_a_person_and_an_agent_that_cant_sign(self):
        api = Api(users=USERS)
        self.addCleanup(api.close)
        api.live = [dict(s) for s in LIVE]
        # The admin lists them, signed in; a person who isn't one is refused, its body JSON.
        p = self.call(api, "--as", "frank", "sessions", "dev-vnc")
        self.assertEqual((p.returncode, len(p.stdout.splitlines())), (0, 2))
        self.assertEqual(api.who(api.calls[-1]), "frank@example.test")
        p = self.call(api, "--as", "bob", "sessions")
        self.assertEqual((p.returncode, p.stderr, json.loads(p.stdout)["code"]), (1, "HTTP 403\n", "forbidden"))
        # A person's call of an agent's operation is told the person's way, not to sign in.
        p = self.call(api, "--as", "frank", "GET", "/sessions")
        self.assertIn("is an agent's operation", p.stderr)
        self.assertNotIn("wants a sign-in", p.stderr)
        # A salsa-dev that fails, or no agent file: exit 1, nothing sent, and why.
        env = self.agent(api)
        n = len(api.calls)
        p = self.call(api, "--agent", "GET", "/sessions", env={**env, "FAKE_FAIL": "1"})
        self.assertEqual(p.returncode, 1)
        self.assertIn("salsa-dev agent headers failed (1): error: POST /oauth/token answered 401", p.stderr)
        p = self.call(api, "--agent", "GET", "/sessions", env={**env, "SALSA_STATE_DIR": "/no/such/dir"})
        self.assertEqual(p.returncode, 1)
        self.assertIn("can't read the agent file /no/such/dir/dev-agent.json", p.stderr)
        self.assertIn("is `just dev-ssh` running with that state directory?", p.stderr)
        self.assertEqual(len(api.calls), n)
        # Two callers at once, or sessions with what it doesn't take: typed wrong.
        for args in (["--as", "bob", "--agent", "GET", "/me"], ["--agent", "sessions"], ["sessions", "a", "b"], ["GET"]):
            with self.subTest(args=args):
                self.assertEqual(self.call(api, *args, env=env).returncode, 2)
        self.assertEqual(len(api.calls), n)

    def test_as_a_person_on_a_signed_in_server(self):
        api = Api(users=USERS)
        self.addCleanup(api.close)
        p = self.call(api, "--as", "bob", "GET", "/me")
        self.assertEqual((p.returncode, p.stderr), (0, "HTTP 200\n"))
        self.assertEqual(json.loads(p.stdout), {"email": "bob@example.test", "roles": ["lab"], "admin": False})
        # As the app's own page calls, signed in as him; the full path is the same call.
        (method, path, headers, _), = api.calls
        self.assertEqual((method, path, api.who(api.calls[0])), ("GET", "/api/v1/me", "bob@example.test"))
        self.assertEqual((headers["sec-fetch-site"], headers["origin"]), ("same-origin", api.url))
        self.assertEqual(self.call(api, "--as", "bob@example.test", "get", "/api/v1/me").stdout, p.stdout)
        # What he may not do is answered, printed, and exits 1.
        p = self.call(api, "--as", "bob", "GET", "/admin/providers")
        self.assertEqual((p.returncode, p.stderr, json.loads(p.stdout)["code"]), (1, "HTTP 403\n", "forbidden"))
        # The admin may; no one at all is told how to sign in.
        self.assertEqual(self.call(api, "--as", "frank", "GET", "/admin/providers").returncode, 0)
        p = self.call(api, "GET", "/me")
        self.assertEqual(p.returncode, 1)
        self.assertIn("HTTP 401 (this server wants a sign-in: --as USER", p.stderr)

    def test_a_body_from_the_words_a_file_or_stdin_and_headers(self):
        api = Api(exists=True)
        self.addCleanup(api.close)
        body = {"base_url": "https://x", "pem": "-----BEGIN CERTIFICATE-----\n" + "A" * 200_000 + "\n"}
        with tempfile.NamedTemporaryFile("w", suffix=".json", delete=False) as f:
            json.dump(body, f)
        self.addCleanup(os.unlink, f.name)
        # --dev's user: a PUT of one that is there, with If-None-Match, is refused (409); without, it is replaced.
        p = self.call(api, "-H", "If-None-Match: *", "PUT", "/admin/providers/a", f"@{f.name}")
        self.assertEqual((p.returncode, p.stderr), (1, "HTTP 409\n"))
        self.assertEqual(self.call(api, "PUT", "/admin/providers/b", "-", stdin=json.dumps(body)).returncode, 0)
        self.assertEqual(self.call(api, "PUT", "/admin/providers/c", '{"base_url": "https://y"}').returncode, 0)
        sent = [(c[1], c[2].get("if-none-match"), c[2].get("content-type"), c[3]) for c in api.calls]
        self.assertEqual(sent, [("/api/v1/admin/providers/a", "*", "application/json", body),
                                ("/api/v1/admin/providers/b", None, "application/json", body),
                                ("/api/v1/admin/providers/c", None, "application/json", {"base_url": "https://y"})])
        self.assertEqual(api.calls[0][2].get("cookie"), None)  # --dev: no sign-in
        # A DELETE wants If-Match; -H gives it.
        self.assertEqual(self.call(api, "DELETE", "/admin/providers/c").stderr,
                         "HTTP 428 (it wants a precondition: -H 'If-Match: *', or the ETag a GET answered)\n")
        p = self.call(api, "-H", "If-Match: *", "DELETE", "/admin/providers/c")
        self.assertEqual((p.returncode, p.stdout, p.stderr), (0, "", "HTTP 204\n"))

    def test_a_body_that_isnt_json_is_written_as_it_came(self):
        # A video's bytes, unchanged: `api … > v.mp4` is the video, not its bytes decoded as text.
        api = Api()
        self.addCleanup(api.close)
        env = {k: v for k, v in os.environ.items() if k != "SALSA_SLOT"}
        p = subprocess.run([sys.executable, "-I", str(API), "--url", api.url, "GET", "/recordings/s-1/video"],
                           capture_output=True, env=env, timeout=60)
        self.assertEqual((p.returncode, p.stderr, p.stdout), (0, b"HTTP 200\n", VIDEO))

    def test_a_call_typed_wrong_sends_nothing(self):
        api = Api()
        self.addCleanup(api.close)
        for args, said in [
            (["FETCH", "/me"], "FETCH is no method"),
            (["GET", "me"], "PATH starts with /"),
            (["PUT", "/admin/providers/a", "{nope"], "the body isn't JSON"),
            (["PUT", "/admin/providers/a", "@/no/such/file"], "can't read the body's file"),
            (["-H", "If-Match", "PUT", "/admin/providers/a", "{}"], "-H takes 'NAME: VALUE'"),
        ]:
            with self.subTest(args=args):
                p = self.call(api, *args)
                self.assertEqual(p.returncode, 2, p.stderr)
                self.assertIn(said, p.stderr)
        self.assertEqual(api.calls, [])
        # No server there: exit 1, with the recipe to start.
        api.close()
        p = self.call(api, "GET", "/me")
        self.assertEqual(p.returncode, 1)
        self.assertIn("is `just dev-ssh` running", p.stderr)


if __name__ == "__main__":
    unittest.main()

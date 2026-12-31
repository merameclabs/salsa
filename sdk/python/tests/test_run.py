"""`Run`: a task started, followed, answered, and its result, on a scripted `/runs`."""

from __future__ import annotations

import json
from pathlib import Path
from typing import Any

import httpx
import pytest
from conftest import FakeSalsa

import salsa_sdk.run
from salsa_sdk import Salsa, SalsaError

ID = "ru-" + "0" * 24
APPROVAL = "ap-" + "1" * 24
NEXT = "ap-" + "2" * 24


class Script:
    """A run whose reads answer `steps` in turn: each the run's changed members and its new events
    (kind, text, detail), or a response to send in place of an answer. `posts` has what was sent."""

    def __init__(self, fake: FakeSalsa, *steps: Any) -> None:
        self.steps = list(steps)
        self.run: dict[str, Any] = {
            "id": ID,
            "state": "starting",
            "answer": None,
            "waiting": None,
            "summary": None,
        }
        self.events: list[dict[str, Any]] = []
        self.posts: list[tuple[str, Any]] = []
        # Each start's key, None for one without.
        self.keys: list[str | None] = []
        self.starts: list[httpx.Response] = []
        self.reads: list[dict[str, str]] = []
        self.answers: dict[str, httpx.Response] = {}
        fake.rest = self.rest

    def rest(self, request: httpx.Request) -> httpx.Response:
        path = request.url.path.removeprefix("/api/v1/runs").removeprefix(f"/{ID}")
        if request.method == "POST":
            body = json.loads(request.content or b"null")
            if path == "":
                self.keys.append(body.pop("start_key", None))
            self.posts.append((path, body))
            if path == "" and self.starts:
                return self.starts.pop(0)
            if path in self.answers:
                return self.answers[path]
            if path == "/done":
                self.run.update(state="done", answer=None, summary=self.run["answer"])
            return httpx.Response(200, json=self.run)
        if path in self.answers:
            return self.answers[path]
        query = dict(request.url.params)
        self.reads.append(query)
        if self.steps and "wait_ms" in query:
            step = self.steps.pop(0)
            if isinstance(step, httpx.Response):
                return step
            changed, events = step
            self.run.update(changed)
            for kind, text, detail in events:
                self.events.append(
                    {
                        "seq": len(self.events),
                        "at": "2026-12-28T00:00:00Z",
                        "kind": kind,
                        "text": text,
                        "detail": detail,
                    }
                )
        after = int(query.get("after", -1))
        new = [e for e in self.events if e["seq"] > after]
        return httpx.Response(200, json={"run": self.run, "events": new, "after": after})


ASKS: Any = (
    {"state": "asking", "answer": "Which one?"},
    [("model", "Which one?", {}), ("asking", "", {})],
)
HOLDS: Any = (
    {"state": "waiting", "answer": None, "waiting": APPROVAL},
    [("confirmation", "click Submit", {"approval": APPROVAL})],
)
ENDS: Any = (
    {"state": "done", "answer": None, "waiting": None, "summary": "Filed it."},
    [("ended", "Filed it.", {"state": "done"})],
)
BUSY = {"error": {"code": "busy", "message": "later", "retryable": True}}


@pytest.fixture
def salsa(fake: FakeSalsa, agent_file: Path, monkeypatch: pytest.MonkeyPatch) -> Salsa:
    monkeypatch.setattr(salsa_sdk.run.time, "sleep", lambda s: None)
    return fake.salsa(agent_file)


def test_a_question_and_a_confirmation_are_answered_and_the_result_returned(
    fake: FakeSalsa, salsa: Salsa
) -> None:
    script = Script(fake, ASKS, ({"state": "running", "answer": None}, []), HOLDS, ENDS)
    heard: list[str] = []
    run = salsa.start_run("File the report", target="desk-1")
    result = run.result(
        on_question=lambda text: f"{text} The second.",
        on_confirmation=lambda text: text == "click Submit",
        on_event=lambda event: heard.append(event["kind"]),
    )
    assert result == "Filed it."
    assert (run.state, run.ended) == ("done", True)
    assert heard == ["model", "asking", "confirmation", "ended"]
    assert script.posts == [
        ("", {"target": "desk-1", "task": "File the report"}),
        ("/messages", {"text": "Which one? The second."}),
        (f"/confirmations/{APPROVAL}", {"decision": "confirm"}),
    ]


def test_a_confirmation_that_is_cut_is_decided_on_the_whole_of_it(
    fake: FakeSalsa, salsa: Salsa
) -> None:
    detail = {"approval": APPROVAL, "cut": True}
    held: Any = (HOLDS[0], [("confirmation", "file.write: /etc/x on desk-1", detail)])
    script = Script(fake, held, ENDS)
    whole = "file.write: /etc/x on desk-1\nwrites 19 bytes:\nPermitRootLogin yes"
    path = f"/confirmations/{APPROVAL}"
    script.answers[path] = httpx.Response(200, json={"approval": APPROVAL, "text": whole})
    heard: list[str] = []
    run = salsa.start_run("x", target="desk-1")
    assert run.result(on_confirmation=lambda text: bool(heard.append(text))) == "Filed it."
    assert heard == [whole]
    assert script.posts[1:] == [(path, {"decision": "decline"})]
    # Gone before it was read: nothing is asked, and nothing decided.
    script = Script(fake, held, ENDS)
    gone = {"error": {"code": "not_found", "message": "no", "retryable": False}}
    script.answers[path] = httpx.Response(404, json=gone)
    assert salsa.start_run("x", target="desk-1").result(on_confirmation=heard.append) == "Filed it."  # type: ignore[arg-type]
    assert (heard, len(script.posts)) == ([whole], 1)


def test_what_no_handler_answers_is_raised_and_the_run_goes_on(
    fake: FakeSalsa, salsa: Salsa
) -> None:
    script = Script(fake, ASKS, ({}, []), HOLDS, ({}, []), ENDS)
    run = salsa.start_run("File the report", target=["desk-1", "web-1"], provider="claude")
    with pytest.raises(SalsaError, match="needs_reply: .*Which one\\?") as asked:
        run.result()
    assert asked.value.code == "needs_reply"
    run.reply("The second")
    with pytest.raises(SalsaError, match="needs_decision: .*click Submit") as held:
        run.result(on_question=lambda text: "again")
    assert held.value.data is not None
    run.decline(held.value.data["waiting"])
    assert run.result() == "Filed it."
    assert script.posts[0][1] == {
        "targets": ["desk-1", "web-1"],
        "task": "File the report",
        "provider": "claude",
    }
    # What was answered isn't asked again.
    assert script.posts[1:] == [
        ("/messages", {"text": "The second"}),
        (f"/confirmations/{APPROVAL}", {"decision": "decline"}),
    ]


def test_a_decision_is_for_the_action_that_was_shown_whatever_waits_by_then(
    fake: FakeSalsa, salsa: Salsa
) -> None:
    holds_next = ({"waiting": NEXT}, [("confirmation", "click Delete", {"approval": NEXT})])
    # A loop of one's own, which has read of the second action by the time the first is decided.
    script = Script(fake, HOLDS, holds_next)
    run = salsa.start_run("x", target="t")
    events = run.events()
    shown = next(events)
    next(events)
    assert run.info["waiting"] == NEXT
    run.confirm(shown)
    assert script.posts[1:] == [(f"/confirmations/{APPROVAL}", {"decision": "confirm"})]
    # And `result`, with a handler that reads on as it thinks.
    script = Script(fake, HOLDS, holds_next, ({}, []), ENDS)
    run = salsa.start_run("x", target="t")
    asked: list[str] = []

    def decide(text: str) -> bool:
        asked.append(text)
        if len(asked) == 1:
            next(run.events())
        return text == "click Submit"

    run.result(on_confirmation=decide)
    assert asked == ["click Submit", "click Delete"]
    assert script.posts[1:] == [
        (f"/confirmations/{APPROVAL}", {"decision": "confirm"}),
        (f"/confirmations/{NEXT}", {"decision": "decline"}),
    ]


def test_none_takes_what_the_agent_said_as_the_result(fake: FakeSalsa, salsa: Salsa) -> None:
    script = Script(fake, ASKS)
    assert salsa.start_run("Which?", target="t").result(on_question=lambda t: None) == "Which one?"
    assert script.posts[-1][0] == "/done"


def test_an_answer_too_late_is_no_failure(fake: FakeSalsa, salsa: Salsa) -> None:
    script = Script(fake, HOLDS, ENDS)
    stale = {"error": {"code": "stale", "message": "decided already", "retryable": False}}
    script.answers[f"/confirmations/{APPROVAL}"] = httpx.Response(412, json=stale)
    assert salsa.start_run("x", target="t").result(on_confirmation=lambda t: True) == "Filed it."


def test_reads_go_on_after_a_failure_that_may_pass(fake: FakeSalsa, salsa: Salsa) -> None:
    gone = {"error": {"code": "not_found", "message": "no run", "retryable": False}}
    script = Script(fake, httpx.Response(503, json=BUSY), httpx.Response(502, text="<html>"), ENDS)
    assert salsa.start_run("x", target="t").result() == "Filed it."
    script = Script(fake, httpx.Response(404, json=gone))
    with pytest.raises(SalsaError, match="not_found"):
        salsa.start_run("x", target="t").result()
    assert len(script.reads) == 1


NO_KEY = {
    "code": "invalid_request",
    "status": 400,
    "detail": "the request breaks a rule",
    "errors": [{"in": "body", "name": "/start_key", "detail": "isn't a member of RunRequest"}],
}


def test_a_start_with_no_answer_is_sent_again_with_its_key(fake: FakeSalsa, salsa: Salsa) -> None:
    script = Script(fake)
    script.starts = [httpx.Response(504, text="<html>"), httpx.Response(503, json=BUSY)]
    assert salsa.start_run("x", target="t").id == ID
    first = script.keys[0]
    assert first is not None and script.keys == [first] * 3
    assert script.posts == [("", {"target": "t", "task": "x"})] * 3
    # Another start is another run: its key is its own. One's own key is sent as it is.
    salsa.start_run("x", target="t")
    salsa.start_run("x", target="t", start_key="nightly-7")
    assert script.keys[3] not in (first, None)
    assert script.keys[4] == "nightly-7"
    # A refusal isn't sent again.
    other = {"error": {"code": "precondition_failed", "message": "no", "retryable": False}}
    script.starts = [httpx.Response(409, json=other)]
    with pytest.raises(SalsaError, match="precondition_failed"):
        salsa.start_run("x", target="t")
    assert len(script.keys) == 6


def test_a_server_from_before_keys_gets_a_start_without_one_unless_one_went_unanswered(
    fake: FakeSalsa, salsa: Salsa
) -> None:
    script = Script(fake)
    script.starts = [httpx.Response(400, json=NO_KEY)]
    assert salsa.start_run("x", target="t").id == ID
    assert script.keys[0] is not None and script.keys[1:] == [None]
    # An earlier try may have started it: that one's failure is raised, and nothing sent.
    script.starts = [httpx.Response(504, text="<html>"), httpx.Response(400, json=NO_KEY)]
    with pytest.raises(SalsaError) as raised:
        salsa.start_run("x", target="t")
    assert raised.value.status == 504
    assert len(script.keys) == 4
    # One's own key is never left out.
    script.starts = [httpx.Response(400, json=NO_KEY)]
    with pytest.raises(SalsaError) as raised:
        salsa.start_run("x", target="t", start_key="nightly-7")
    assert raised.value.status == 400


def test_a_run_that_does_not_end_done_raises_why(fake: FakeSalsa, salsa: Salsa) -> None:
    why = "the provider answered 401"
    failed = {"state": "failed", "summary": why, "ended_reason": "provider"}
    Script(fake, (failed, [("ended", why, {"state": "failed"})]))
    with pytest.raises(SalsaError) as raised:
        salsa.start_run("x", target="t").result()
    assert str(raised.value) == f"run_failed: {why}"
    assert raised.value.data is not None and raised.value.data["ended_reason"] == "provider"


def test_a_timeout_leaves_the_run_going_and_no_read_outlasts_it(
    fake: FakeSalsa, agent_file: Path
) -> None:
    script = Script(fake)
    run = fake.salsa(agent_file, timeout_s=10).start_run("x", target="t")
    with pytest.raises(SalsaError, match="timeout: run .* is still starting: it goes on"):
        run.result(timeout_s=0.05)
    assert all(int(r["wait_ms"]) <= 50 for r in script.reads)
    script.steps = [ENDS]
    assert run.result() == "Filed it."
    # And none outlasts the client's own timeout.
    assert int(script.reads[-1]["wait_ms"]) == 5000


def test_events_come_once_each_and_a_run_is_found_again(fake: FakeSalsa, salsa: Salsa) -> None:
    script = Script(fake, ASKS, ENDS)
    kinds = [event["kind"] for event in salsa.start_run("x", target="t").events()]
    assert kinds == ["model", "asking", "ended"]
    again = salsa.run(ID)
    assert (again.state, again.id) == ("done", ID)
    # Finding it reads no event; following it reads them all.
    assert int(script.reads[-1]["after"]) > 10**9
    assert [event["kind"] for event in again.events()] == kinds
    assert again.result() == "Filed it."

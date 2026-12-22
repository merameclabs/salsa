"""The Gemini adapter."""

from __future__ import annotations

import json
from pathlib import Path
from typing import Any

import httpx
from conftest import (
    WHY_STOPPED,
    FakeSalsa,
    ToolError,
    Vendor,
    desktop_server,
    observation,
    png,
    stop_acts,
)
from google import genai

from salsa_sdk.adapters import NOT_RUN_LEASE, NOT_RUN_STALE
from salsa_sdk.adapters.gemini import BLOCKED, HALT, TOO_MANY_CHECKS, GeminiComputer

TRANSCRIPTS = Path(__file__).parent / "transcripts" / "gemini"


def gemini(fake: FakeSalsa, agent_file: Path) -> GeminiComputer:
    desktop_server(fake)
    return GeminiComputer(fake.salsa(agent_file).open_desktop("fake"))


def fc(i: str, name: str, **args: Any) -> dict[str, Any]:
    return {"type": "function_call", "id": i, "name": name, "arguments": args}


def text_of(result: dict[str, Any]) -> Any:
    return [json.loads(p["text"]) for p in result["result"] if p["type"] == "text"]


def images(result: dict[str, Any]) -> int:
    return sum(1 for p in result["result"] if p["type"] == "image")


def test_gemini_tool_is_the_desktop_environment(agent_file: Path, fake: FakeSalsa) -> None:
    g = gemini(fake, agent_file)
    assert g.tool() == {"type": "computer_use", "environment": "desktop"}
    first = g.first_input("Type salsa")
    assert first[0] == {"type": "text", "text": "Type salsa"}
    assert first[1]["type"] == "image" and first[1]["mime_type"] == "image/png"
    assert fake.tool_calls("observe")[-1]["space"] == "image"


FUNCTIONS: list[tuple[str, dict[str, Any], list[dict[str, Any]]]] = [
    ("click", {"x": 1, "y": 2}, [{"type": "click", "x": 1, "y": 2, "button": "left"}]),
    (
        "double_click",
        {"x": 1, "y": 2},
        [{"type": "click", "x": 1, "y": 2, "button": "left", "count": 2}],
    ),
    (
        "triple_click",
        {"x": 1, "y": 2},
        [{"type": "click", "x": 1, "y": 2, "button": "left", "count": 3}],
    ),
    ("middle_click", {"x": 1, "y": 2}, [{"type": "click", "x": 1, "y": 2, "button": "middle"}]),
    ("right_click", {"x": 999, "y": 0}, [{"type": "click", "x": 999, "y": 0, "button": "right"}]),
    (
        "mouse_down",
        {"x": 3, "y": 4},
        [{"type": "move", "x": 3, "y": 4}, {"type": "down", "button": "left"}],
    ),
    (
        "mouse_up",
        {"x": 3, "y": 4},
        [{"type": "move", "x": 3, "y": 4}, {"type": "up", "button": "left"}],
    ),
    ("move", {"x": 5, "y": 6}, [{"type": "move", "x": 5, "y": 6}]),
    ("type", {"text": "salsa"}, [{"type": "type", "text": "salsa"}]),
    (
        "type",
        {"text": "salsa", "press_enter": True},
        [{"type": "type", "text": "salsa"}, {"type": "key", "keys": "return"}],
    ),
    (
        "drag_and_drop",
        {"start_x": 1, "start_y": 2, "end_x": 3, "end_y": 4},
        [{"type": "drag", "path": [{"x": 1, "y": 2}, {"x": 3, "y": 4}]}],
    ),
    ("wait", {}, [{"type": "wait", "ms": 1000}]),
    ("wait", {"seconds": 2.5}, [{"type": "wait", "ms": 2500}]),
    ("press_key", {"key": "Enter"}, [{"type": "key", "keys": "Enter"}]),
    ("press_key", {"key": "ArrowLeft"}, [{"type": "key", "keys": "left"}]),
    ("key_down", {"key": "Shift"}, [{"type": "key_down", "key": "Shift"}]),
    ("key_up", {"key": "Control_L"}, [{"type": "key_up", "key": "ctrl"}]),
    ("hotkey", {"keys": ["Control", "Shift", "t"]}, [{"type": "key", "keys": "Control+Shift+t"}]),
    (
        "scroll",
        {"x": 10, "y": 20, "direction": "down"},
        [{"type": "scroll", "x": 10, "y": 20, "dx": 0, "dy": 3}],
    ),
    (
        "scroll",
        {"x": 10, "y": 20, "direction": "up", "magnitude_in_pixels": 40},
        [{"type": "scroll", "x": 10, "y": 20, "dx": 0, "dy": -1}],
    ),
    (
        "scroll",
        {"x": 10, "y": 20, "direction": "left", "magnitude_in_pixels": 5000},
        [{"type": "scroll", "x": 10, "y": 20, "dx": -20, "dy": 0}],
    ),
    (
        "scroll",
        {"x": 10, "y": 20, "direction": "right", "magnitude_in_pixels": 449},
        [{"type": "scroll", "x": 10, "y": 20, "dx": 4, "dy": 0}],
    ),
]


def test_gemini_calls_map_to_norm1000_actions(agent_file: Path, fake: FakeSalsa) -> None:
    g = gemini(fake, agent_file)
    names = set()
    for name, args, want in FUNCTIONS:
        names.add(name)
        results = g.run([fc("fc_1", name, **args)])
        act = fake.tool_calls("act")[-1]
        assert act["actions"] == want, name
        assert act["space"] == "norm1000" and act["call_id"] == "fc_1"
        assert not results[0].get("is_error"), results[0]
    # take_screenshot: no act, an observe.
    before = len(fake.tool_calls("act"))
    r = g.run([fc("s", "take_screenshot")])
    assert len(fake.tool_calls("act")) == before and images(r[0]) == 1 and text_of(r[0]) == [{}]
    names.add("take_screenshot")
    assert len(names) == 17
    # One act for the step, with the first call's intent as the justification and its id.
    fake.calls.clear()
    g.run(
        [
            fc("fc/1 a", "click", x=500, y=500, intent="Focus the window." + "x" * 2000),
            {"type": "function_call", "id": "o", "name": "open_web_browser", "arguments": {}},
            {"type": "model_output", "content": []},
            fc("fc_2", "type", text="salsa", intent="Type."),
        ]
    )
    acts = fake.tool_calls("act")
    assert len(acts) == 1 and len(acts[0]["actions"]) == 2
    assert acts[0]["call_id"] == "fc-1-a"
    assert acts[0]["justification"].startswith("Focus the window.")
    assert len(acts[0]["justification"]) == 1000
    assert g.run([{"type": "model_output", "content": []}]) == [] and g.last_outcome == "none"


def test_gemini_safety_decisions_hold_the_act(agent_file: Path, fake: FakeSalsa) -> None:
    g = gemini(fake, agent_file)
    ran = fake.tools["act"]
    state = {"held": 0}

    def act(args: dict[str, Any]) -> Any:
        if args.get("model_safety") and state["held"] == 0:
            state["held"] = 1
            raise ToolError({"code": "approval_required", "approval": {"id": "ap-1", "url": "u"}})
        return ran(args)

    fake.tools["act"] = act
    fake.tools["wait_event"] = lambda a: {"event": "approval_decided"}
    explanation = "The model wants to type into a terminal."
    results = g.run(
        [
            fc(
                "fc_1",
                "click",
                x=500,
                y=500,
                safety_decision={"decision": "require_confirmation", "explanation": explanation},
            ),
            fc("fc_2", "type", text="salsa"),
        ]
    )
    acts = fake.tool_calls("act")
    assert len(acts) == 2 and acts[0] == acts[1]
    assert acts[0]["model_safety"] == [
        {"id": "fc_1", "code": "require_confirmation", "message": explanation}
    ]
    assert text_of(results[0]) == [{"safety_acknowledgement": True}]
    assert text_of(results[1]) == [{}]
    # Allowed: no hold. Any other decision: that call fails, the ones before it run.
    fake.calls.clear()
    results = g.run([fc("a", "click", x=1, y=1, safety_decision={"decision": "allowed"})])
    assert "model_safety" not in fake.tool_calls("act")[0] and text_of(results[0]) == [{}]
    fake.calls.clear()
    results = g.run(
        [
            fc("a", "click", x=1, y=1),
            fc("b", "type", text="x", safety_decision={"decision": "block"}),
            fc("c", "type", text="y"),
        ]
    )
    assert fake.tool_calls("act")[0]["actions"] == [
        {"type": "click", "x": 1, "y": 1, "button": "left"}
    ]
    assert not results[0].get("is_error")
    assert results[1]["is_error"] and text_of(results[1]) == [{"error": BLOCKED}]
    assert results[2]["is_error"] and text_of(results[2]) == [{"error": HALT}]
    # Declined: policy_denied raises, and nothing says it ran.
    state["held"] = 0

    def decline(args: dict[str, Any]) -> Any:
        if state["held"] == 0:
            state["held"] = 1
            raise ToolError({"code": "approval_required", "approval": {"id": "ap-2", "url": "u"}})
        raise ToolError({"code": "policy_denied", "message": "declined"})

    fake.tools["act"] = decline
    try:
        g.run([fc("d", "click", x=1, y=1, safety_decision={"decision": "require_confirmation"})])
    except Exception as e:  # noqa: BLE001
        assert getattr(e, "code", None) == "policy_denied"
    else:
        raise AssertionError("a declined act didn't raise")


def test_gemini_jpeg_screens_are_sent_as_jpegs(agent_file: Path, fake: FakeSalsa) -> None:
    # A busy screen whose PNG is over max_bytes comes as a JPEG: its parts name it so.
    desktop_server(fake, jpeg=True)
    g = GeminiComputer(fake.salsa(agent_file).open_desktop("fake"))
    first = g.first_input("Type salsa")
    assert first[1] == {
        "type": "image",
        "data": "/9j/4AAQSkZJRgABAQAAAQABAAD/2Q==",
        "mime_type": "image/jpeg",
    }
    results = g.run([fc("fc_1", "click", x=1, y=1)])
    parts = [p for p in results[0]["result"] if p["type"] == "image"]
    assert [p["mime_type"] for p in parts] == ["image/jpeg"]


def test_gemini_results_carry_the_screen(agent_file: Path, fake: FakeSalsa) -> None:
    g = gemini(fake, agent_file)
    results = g.run([fc("fc_1", "click", x=1, y=1), fc("fc_2", "type", text="x")])
    for r, (ident, name) in zip(results, [("fc_1", "click"), ("fc_2", "type")], strict=True):
        assert r["type"] == "function_result" and r["call_id"] == ident and r["name"] == name
        assert text_of(r) == [{}] and images(r) == 1 and "is_error" not in r
    img = [p for p in results[0]["result"] if p["type"] == "image"][0]
    assert img["mime_type"] == "image/png" and img["data"]
    # A function the desktop can't run: it fails, the rest halt.
    results = g.run([fc("a", "click", x=1000, y=1), fc("b", "type", text="x")])
    assert results[0]["is_error"] and "x must be 0 to 999" in text_of(results[0])[0]["error"]
    assert results[1]["is_error"] and text_of(results[1]) == [{"error": HALT}]
    # Salsa refuses the step: nothing ran.
    ran = fake.tools["act"]

    def refuse(args: dict[str, Any]) -> Any:
        raise ToolError({"code": "invalid_request", "message": "unknown key name"})

    fake.tools["act"] = refuse
    results = g.run([fc("a", "press_key", key="Hyper"), fc("b", "type", text="x")])
    assert text_of(results[0]) == [
        {"error": "Salsa refused this step's actions: invalid_request: unknown key name"}
    ]
    assert text_of(results[1]) == [{"error": HALT}] and g.last_outcome == "refused"

    # Stale and lease_returned: every call not run, with the screen now.
    def stale(args: dict[str, Any]) -> Any:
        raise ToolError(
            {"code": "stale_observation", "step": "0.6.0", "observation": observation()}, png()
        )

    fake.tools["act"] = stale
    results = g.run([fc("a", "click", x=1, y=1), fc("b", "type", text="x")])
    assert all(
        r["is_error"] and text_of(r) == [{"error": NOT_RUN_STALE}] and images(r) == 1
        for r in results
    )
    assert g.last_outcome == "stale"

    def taken(args: dict[str, Any]) -> Any:
        raise ToolError({"code": "control_revoked"})

    fake.tools["act"] = taken
    fake.tools["wait_event"] = lambda a: (
        {"event": "lease_returned", "step": "0.7.0", "observation": observation()},
        png(),
    )
    results = g.run([fc("a", "click", x=1, y=1)])
    assert results[0]["is_error"] and text_of(results[0]) == [{"error": NOT_RUN_LEASE}]
    assert g.last_outcome == "lease_returned"
    fake.tools["act"] = ran


def test_gemini_transcripts_replay_through_the_genai_sdk(agent_file: Path) -> None:
    paths = sorted(TRANSCRIPTS.glob("*.json"))
    assert len(paths) >= 2
    for path in paths:
        fake = FakeSalsa()
        g = gemini(fake, agent_file)
        ran = fake.tools["act"]

        def act(args: dict[str, Any], ran: Any = ran, fake: FakeSalsa = fake) -> Any:
            if args.get("model_safety") and not fake.tool_calls("wait_event"):
                raise ToolError(
                    {"code": "approval_required", "approval": {"id": "ap-1", "url": "u"}}
                )
            return ran(args)

        fake.tools["act"] = act
        fake.tools["wait_event"] = lambda a: {"event": "approval_decided"}
        vendor = Vendor(path)
        client = genai.Client(
            api_key="replay",
            http_options={
                "base_url": "http://vendor.test",
                "httpx_client": httpx.Client(transport=httpx.MockTransport(vendor.handler)),
            },
        )
        request: dict[str, Any] = {
            "model": "gemini-4-hydrogen",
            "input": g.first_input("Type salsa"),
            "tools": [g.tool()],
        }
        while True:
            interaction = client.interactions.create(**request)
            results = g.run(interaction.steps)
            if not results:
                break
            request["input"] = results
            request["previous_interaction_id"] = interaction.id
        assert len(vendor.sent) == len(vendor.exchanges)
        assert all(s["path"] == "/v1beta/interactions" for s in vendor.sent)
        assert vendor.sent[0]["body"]["tools"] == [
            {"type": "computer_use", "environment": "desktop"}
        ]
        for i, ex in enumerate(vendor.exchanges[:-1]):
            calls = [s for s in ex["response"]["steps"] if s["type"] == "function_call"]
            nxt = vendor.sent[i + 1]["body"]
            assert nxt["previous_interaction_id"] == ex["response"]["id"]
            got = [(r["type"], r["call_id"], r["name"]) for r in nxt["input"]]
            assert got == [("function_result", c["id"], c["name"]) for c in calls]
            for r in nxt["input"]:
                kinds = [p["type"] for p in r["result"]]
                assert kinds == ["text", "image"]


def test_gemini_never_acknowledges_a_check_no_person_saw(agent_file: Path, fake: FakeSalsa) -> None:
    """An act holds at most 8 checks; a ninth flagged call fails unsent, with the rest
    halted, and only the 8 a person confirmed are acknowledged."""
    g = gemini(fake, agent_file)
    confirm = {"decision": "require_confirmation", "explanation": "sure?"}
    calls = [fc(f"c{i}", "click", x=1, y=1, safety_decision=confirm) for i in range(9)]
    results = g.run(calls + [fc("z", "type", text="x")])
    (act,) = fake.tool_calls("act")
    assert len(act["model_safety"]) == 8 and len(act["actions"]) == 8
    assert all(text_of(r) == [{"safety_acknowledgement": True}] for r in results[:8])
    assert results[8]["is_error"] and text_of(results[8]) == [{"error": TOO_MANY_CHECKS}]
    assert results[9]["is_error"] and text_of(results[9]) == [{"error": HALT}]


def test_gemini_split_step_that_stops_reports_what_ran(agent_file: Path, fake: FakeSalsa) -> None:
    """When a later act of a split step doesn't run, the calls that ran keep their results."""
    g = gemini(fake, agent_file)
    ran = fake.tools["act"]
    n = {"i": 0}

    def second(args: dict[str, Any]) -> Any:
        n["i"] += 1
        if n["i"] == 2:
            raise ToolError(
                {"code": "stale_observation", "step": "0.7.0", "observation": observation()}, png()
            )
        return ran(args)

    fake.tools["act"] = second
    calls = [fc(f"k{i}", "press_key", key="a") for i in range(31)]
    calls += [fc("t", "type", text="hi", press_enter=True), fc("w", "wait", seconds=1)]
    results = g.run(calls)
    assert [len(a["actions"]) for a in fake.tool_calls("act")] == [32, 2]
    assert all(not r.get("is_error") and text_of(r) == [{}] for r in results[:31])
    assert results[31]["is_error"] and text_of(results[31])[0]["error"].startswith(
        "Partly run: Salsa ran the first 1 of this call's 2 actions"
    )
    assert text_of(results[32]) == [{"error": NOT_RUN_STALE}] and images(results[32]) == 1


def test_gemini_unrunnable_call_keeps_its_error_when_the_step_stops(
    agent_file: Path, fake: FakeSalsa
) -> None:
    """A step whose sent part comes back stale, lease_returned or refused still tells the call
    the adapter couldn't run why (it was never sent), and the calls after it the halt text."""
    g = gemini(fake, agent_file)
    ran = fake.tools["act"]
    calls = [
        fc("a", "type", text="x"),
        fc("b", "scroll", x=1, y=1, direction="sideways"),
        fc("c", "type", text="never"),
    ]

    def stale(args: dict[str, Any]) -> Any:
        raise ToolError(
            {"code": "stale_observation", "step": "0.4.0", "observation": observation()}, png()
        )

    def taken(args: dict[str, Any]) -> Any:
        raise ToolError({"code": "paused"})

    def refused(args: dict[str, Any]) -> Any:
        raise ToolError({"code": "out_of_bounds", "message": "no"})

    fake.tools["wait_event"] = lambda a: (
        {"event": "lease_returned", "step": "0.5.0", "observation": observation()},
        png(),
    )
    for act, first, outcome in (
        (stale, NOT_RUN_STALE, "stale"),
        (taken, NOT_RUN_LEASE, "lease_returned"),
        (refused, "Salsa refused this step's actions: out_of_bounds: no", "refused"),
    ):
        fake.calls.clear()
        fake.tools["act"] = act
        results = g.run(calls)
        assert len(fake.tool_calls("act")) == 1 and g.last_outcome == outcome
        assert all(r["is_error"] for r in results)
        assert text_of(results[0]) == [{"error": first}]
        assert text_of(results[1]) == [{"error": "direction must be up, down, left or right"}]
        assert text_of(results[2]) == [{"error": HALT}]
    fake.tools["act"] = ran


def test_gemini_calls_an_act_stopped_before_are_not_run(agent_file: Path, fake: FakeSalsa) -> None:
    """A step Salsa stops before its
    key (the window changed to one its policy holds) answers the click as done and the key as not
    run, with why and the screen now."""
    g = gemini(fake, agent_file)
    stop_acts(fake, 2)
    results = g.run(
        [
            fc("a", "click", x=10, y=10),
            fc("b", "wait", seconds=2),
            fc("c", "press_key", key="ctrl+Return"),
        ]
    )
    assert g.last_outcome == "stopped"
    assert text_of(results[0]) == [{}] and text_of(results[1]) == [{}]
    assert not results[0].get("is_error")
    assert results[2]["is_error"] and text_of(results[2]) == [
        {"error": f"Not run: {WHY_STOPPED}. This is the screen now."}
    ]
    assert images(results[2]) == 1

"""The Anthropic adapter."""

from __future__ import annotations

import copy
import json
from pathlib import Path
from typing import Any

import anthropic
import httpx2
import pytest
from conftest import (
    WHY_STOPPED,
    FakeSalsa,
    ToolError,
    desktop_server,
    observation,
    png,
    stop_acts,
)

from salsa_sdk import Desktop, SalsaError
from salsa_sdk.adapters import NOT_RUN_LEASE, NOT_RUN_STALE
from salsa_sdk.adapters.anthropic import HALT, MOUSE_DOWN_NOTE, ClaudeComputer

TRANSCRIPTS = Path(__file__).parent / "transcripts" / "anthropic"


def tu(i: str, name: str, inp: dict[str, Any], toolset: bool = True) -> dict[str, Any]:
    if toolset:
        return {"type": "tool_use", "id": i, "name": name, "toolset_name": "computer", "input": inp}
    return {"type": "tool_use", "id": i, "name": "computer", "input": {"action": name, **inp}}


def desk(fake: FakeSalsa, agent_file: Path, size: tuple[int, int] = (1365, 768)) -> Desktop:
    desktop_server(fake, *size)
    return fake.salsa(agent_file).open_desktop("fake")


def texts(result: dict[str, Any]) -> list[str]:
    return [b["text"] for b in result["content"] if b["type"] == "text"]


def images(result: dict[str, Any]) -> int:
    return sum(1 for b in result["content"] if b["type"] == "image")


def api_results(content: list[dict[str, Any]]) -> list[dict[str, Any]]:
    """The tool results of a user message's `content`, once it is one the Messages API takes:
    the results first, then any image (the screen after an errored result), and an errored result
    holding text alone ("all content must be type `text` if `is_error` is true", a 400)."""
    kinds = [b["type"] for b in content]
    n = kinds.count("tool_result")
    assert kinds[:n] == ["tool_result"] * n and all(k == "image" for k in kinds[n:]), kinds
    for b in content[:n]:
        if b.get("is_error"):
            assert all(x["type"] == "text" for x in b["content"]), b
    return content[:n]


def screen_after(content: list[dict[str, Any]]) -> int:
    """How many images follow the tool results of a user message's `content`."""
    return sum(1 for b in content if b["type"] == "image")


def test_claude_params_for_both_tool_shapes(agent_file: Path, fake: FakeSalsa) -> None:
    d = desk(fake, agent_file)
    clearing = {
        "edits": [
            {
                "type": "clear_tool_uses_20250919",
                "trigger": {"type": "input_tokens", "value": 100000},
                "keep": {"type": "tool_uses", "value": 3},
                "clear_at_least": {"type": "input_tokens", "value": 20000},
            }
        ]
    }
    assert ClaudeComputer(d).params() == {
        "tools": [{"type": "computer_toolset_20260801"}],
        "betas": ["context-management-2025-06-27"],
        "context_management": clearing,
    }
    assert ClaudeComputer(d, tool="computer_20251124").params() == {
        "tools": [
            {
                "type": "computer_20251124",
                "name": "computer",
                "display_width_px": 1365,
                "display_height_px": 768,
                "enable_zoom": True,
            }
        ],
        "betas": ["computer-use-2025-11-24", "context-management-2025-06-27"],
        "context_management": clearing,
    }
    p = ClaudeComputer(
        d, keep_tool_uses=5, trigger_input_tokens=50_000, clear_at_least_tokens=10_000
    ).params()
    edit = p["context_management"]["edits"][0]
    assert (edit["trigger"]["value"], edit["keep"]["value"], edit["clear_at_least"]["value"]) == (
        50_000,
        5,
        10_000,
    )
    assert ClaudeComputer(d, clear_tool_results=False).params() == {
        "tools": [{"type": "computer_toolset_20260801"}]
    }
    with pytest.raises(ValueError):
        ClaudeComputer(d, tool="computer_20250124")
    first = ClaudeComputer(d).first_screenshot()
    assert first["type"] == "image" and first["source"]["media_type"] == "image/png"


def image_blocks(v: Any) -> list[dict[str, Any]]:
    """Every image block in `v`, depth first."""
    if isinstance(v, list):
        return [b for x in v for b in image_blocks(x)]
    if isinstance(v, dict):
        own = [v] if v.get("type") == "image" else []
        return own + [b for x in v.values() for b in image_blocks(x)]
    return []


def test_claude_jpeg_screens_are_sent_as_jpegs(agent_file: Path, fake: FakeSalsa) -> None:
    # A busy screen whose PNG is over max_bytes comes as a JPEG: every image block names it so.
    desktop_server(fake, jpeg=True)
    cc = ClaudeComputer(fake.salsa(agent_file).open_desktop("fake"))
    first = cc.first_screenshot()
    assert first["source"] == {
        "type": "base64",
        "media_type": "image/jpeg",
        "data": "/9j/4AAQSkZJRgABAQAAAQABAAD/2Q==",
    }
    acted = cc.run([tu("a", "left_click", {"coordinate": [1, 2]})])
    seen = cc.run([tu("s", "screenshot", {})])
    zoomed = cc.run([tu("z", "zoom", {"region": [0, 0, 100, 100]})])
    blocks = image_blocks([acted, seen, zoomed])
    assert len(blocks) == 3, [acted, seen, zoomed]
    assert {b["source"]["media_type"] for b in blocks} == {"image/jpeg"}
    # A PNG's still say PNG.
    fake.tools.clear()
    desktop_server(fake)
    cc = ClaudeComputer(fake.salsa(agent_file).open_desktop("fake"))
    acted = cc.run([tu("a", "left_click", {"coordinate": [1, 2]})])
    assert [b["source"]["media_type"] for b in image_blocks(acted)] == ["image/png"]


def test_claude_turn_is_one_act(agent_file: Path, fake: FakeSalsa) -> None:
    d = desk(fake, agent_file)
    cc = ClaudeComputer(d)
    turn = [
        {"type": "text", "text": "Typing."},
        tu("toolu_01 A/b", "left_click", {"coordinate": [683, 384]}),
        tu("toolu_2", "type", {"text": "salsa"}),
        tu("toolu_3", "key", {"text": "Return"}),
        {"type": "tool_use", "id": "other", "name": "bash", "input": {"command": "ls"}},
        tu("toolu_4", "screenshot", {}),
    ]
    results = cc.run(turn)
    acts = fake.tool_calls("act")
    assert len(acts) == 1 and not fake.tool_calls("observe")
    assert acts[0]["call_id"] == "toolu_01-A-b" and acts[0]["step"] == "0.1.0"
    assert acts[0]["actions"] == [
        {"type": "click", "button": "left", "x": 683, "y": 384},
        {"type": "type", "text": "salsa"},
        {"type": "key", "keys": "Return"},
    ]
    assert [r["tool_use_id"] for r in results] == ["toolu_01 A/b", "toolu_2", "toolu_3", "toolu_4"]
    assert cc.last_outcome == "ran"
    # A screenshot alone, or cursor_position, needs no act.
    cc.run([tu("s", "screenshot", {})])
    cc.run([tu("c", "cursor_position", {})])
    assert len(fake.tool_calls("act")) == 1 and len(fake.tool_calls("observe")) == 1
    # A long id is cut to 120 characters.
    cc.run([tu("x" * 200, "type", {"text": "a"})])
    assert fake.tool_calls("act")[-1]["call_id"] == "x" * 120
    # No computer call: no results, and the turn's outcome is none.
    assert cc.run([{"type": "text", "text": "Done."}]) == [] and cc.last_outcome == "none"


MEMBERS: list[tuple[str, dict[str, Any], list[dict[str, Any]]]] = [
    ("left_click", {"coordinate": [1, 2]}, [{"type": "click", "button": "left", "x": 1, "y": 2}]),
    ("left_click", {}, [{"type": "click", "button": "left"}]),
    ("right_click", {"coordinate": [1, 2]}, [{"type": "click", "button": "right", "x": 1, "y": 2}]),
    (
        "middle_click",
        {"coordinate": [1, 2]},
        [{"type": "click", "button": "middle", "x": 1, "y": 2}],
    ),
    (
        "double_click",
        {"coordinate": [1, 2]},
        [{"type": "click", "button": "left", "count": 2, "x": 1, "y": 2}],
    ),
    (
        "triple_click",
        {"coordinate": [1, 2], "text": "ctrl+shift"},
        [
            {"type": "key_down", "key": "ctrl"},
            {"type": "key_down", "key": "shift"},
            {"type": "click", "button": "left", "count": 3, "x": 1, "y": 2},
            {"type": "key_up", "key": "shift"},
            {"type": "key_up", "key": "ctrl"},
        ],
    ),
    (
        "left_click_drag",
        {"start_coordinate": [1, 2], "coordinate": [3, 4], "text": "alt"},
        [
            {"type": "key_down", "key": "alt"},
            {"type": "drag", "path": [{"x": 1, "y": 2}, {"x": 3, "y": 4}]},
            {"type": "key_up", "key": "alt"},
        ],
    ),
    ("mouse_move", {"coordinate": [5, 6]}, [{"type": "move", "x": 5, "y": 6}]),
    ("left_mouse_down", {}, [{"type": "down", "button": "left"}]),
    ("left_mouse_up", {}, [{"type": "up", "button": "left"}]),
    (
        "scroll",
        {"scroll_direction": "up", "scroll_amount": 5, "coordinate": [7, 8]},
        [{"type": "scroll", "dx": 0, "dy": -5, "x": 7, "y": 8}],
    ),
    (
        "scroll",
        {"scroll_direction": "down", "scroll_amount": 50},
        [{"type": "scroll", "dx": 0, "dy": 20}],
    ),
    (
        "scroll",
        {"scroll_direction": "left", "scroll_amount": 0},
        [{"type": "scroll", "dx": -1, "dy": 0}],
    ),
    (
        "scroll",
        {"scroll_direction": "right", "scroll_amount": 2},
        [{"type": "scroll", "dx": 2, "dy": 0}],
    ),
    ("type", {"text": "héllo"}, [{"type": "type", "text": "héllo"}]),
    ("key", {"text": "ctrl+s"}, [{"type": "key", "keys": "ctrl+s"}]),
    ("key", {"text": "Page_Down", "repeat": 3}, [{"type": "key", "keys": "Page_Down"}] * 3),
    ("key", {"text": "ctrl++"}, [{"type": "key", "keys": "ctrl+plus"}]),
    (
        "hold_key",
        {"text": "shift", "duration": 1.5},
        [
            {"type": "key_down", "key": "shift"},
            {"type": "wait", "ms": 1500},
            {"type": "key_up", "key": "shift"},
        ],
    ),
    ("wait", {"duration": 2}, [{"type": "wait", "ms": 2000}]),
]


def test_claude_members_map_to_salsa_actions(agent_file: Path, fake: FakeSalsa) -> None:
    d = desk(fake, agent_file)
    cc = ClaudeComputer(d)
    for member, inp, want in MEMBERS:
        for toolset in (True, False):
            before = len(fake.tool_calls("act"))
            results = cc.run([tu("t1", member, inp, toolset)])
            acts = fake.tool_calls("act")
            assert len(acts) == before + 1, member
            assert acts[-1]["actions"] == want, (member, inp)
            assert results[0].get("is_error") is None, results
    # The members that observe instead: screenshot, zoom (a region of the image), cursor_position.
    fake.calls.clear()
    shot = cc.run([tu("z", "zoom", {"region": [100, 50, 300, 150]})])
    assert fake.tool_calls("observe")[-1]["region"] == {
        "x": 100,
        "y": 50,
        "width": 200,
        "height": 100,
    }
    assert images(shot[0]) == 1 and not fake.tool_calls("act")
    shot = cc.run([tu("s", "screenshot", {})])
    assert images(shot[0]) == 1 and len(fake.tool_calls("observe")) == 2
    cc.run([tu("m", "mouse_move", {"coordinate": [5, 6]})])
    fake.tools["observe"] = lambda a: (
        {**observation(cursor={"x": 5, "y": 6}), "step": "0.9.0"},
        png(),
    )
    cc.desktop.screenshot()
    pos = cc.run([tu("c", "cursor_position", {})])
    assert texts(pos[0]) == ["X=5, Y=6"]
    # A zoom after actions observes after the act.
    fake.calls.clear()
    cc.run(
        [tu("a", "left_click", {"coordinate": [1, 1]}), tu("b", "zoom", {"region": [0, 0, 10, 10]})]
    )
    assert [n for n, _ in fake.calls] == ["act", "observe"]


def test_claude_results_echo_toolset_name_and_halt(agent_file: Path, fake: FakeSalsa) -> None:
    d = desk(fake, agent_file)
    cc = ClaudeComputer(d)
    ok = cc.run([tu("a", "left_click", {"coordinate": [1, 1]}), tu("b", "type", {"text": "x"})])
    assert all(r["toolset_name"] == "computer" for r in ok)
    assert texts(ok[0]) == ["OK"] and texts(ok[1]) == ["OK"]
    # The act's screen as an extra image on the last result, since no screenshot ended the turn.
    assert images(ok[0]) == 0 and images(ok[1]) == 1
    old = cc.run(
        [tu("a", "left_click", {"coordinate": [1, 1]}, False), tu("b", "screenshot", {}, False)]
    )
    assert all("toolset_name" not in r for r in old)
    assert images(old[1]) == 1 and texts(old[1]) == []

    # left_mouse_down with no left_mouse_up after it: the note.
    held = cc.run([tu("d", "left_mouse_down", {}), tu("m", "mouse_move", {"coordinate": [2, 2]})])
    assert texts(held[0]) == [MOUSE_DOWN_NOTE]
    released = cc.run([tu("d", "left_mouse_down", {}), tu("u", "left_mouse_up", {})])
    assert texts(released[0]) == ["OK"]

    # A call that can't be translated: the calls before it run, it fails, the rest halt.
    fake.calls.clear()
    content = cc.run(
        [
            tu("a", "left_click", {"coordinate": [1, 1]}),
            tu("b", "navigate", {"url": "x"}),
            tu("c", "type", {"text": "never"}),
        ]
    )
    bad = api_results(content)
    # The act's screen follows the results: the last of them is an error.
    assert len(bad) == 3 and screen_after(content) == 1
    assert fake.tool_calls("act")[0]["actions"] == [
        {"type": "click", "button": "left", "x": 1, "y": 1}
    ]
    assert texts(bad[0]) == ["OK"] and not bad[0].get("is_error")
    assert bad[1]["is_error"] and "no computer action 'navigate'" in texts(bad[1])[0]
    assert bad[2]["is_error"] and texts(bad[2]) == [HALT] and cc.last_outcome == "refused"
    for why in (
        [tu("h", "hold_key", {"text": "shift", "duration": 30})],
        [tu("z", "zoom", {"region": [0, 0, 1366, 10]})],
        [tu("z", "zoom", {"region": [10, 10, 5, 20]})],
    ):
        fake.calls.clear()
        r = cc.run(why)
        assert r[0]["is_error"] and not fake.tool_calls("act") and not fake.tool_calls("observe")

    # Salsa refuses the model's mistake: nothing ran.
    acts = fake.tools["act"]

    def refuse(args: dict[str, Any]) -> Any:
        raise ToolError({"code": "out_of_bounds", "message": "x 5000 is outside the image"})

    fake.tools["act"] = refuse
    r = api_results(
        cc.run([tu("a", "left_click", {"coordinate": [5000, 1]}), tu("b", "type", {"text": "x"})])
    )
    assert len(r) == 2
    assert r[0]["is_error"] and texts(r[0]) == [
        "Salsa refused this turn's actions: out_of_bounds: x 5000 is outside the image"
    ]
    assert r[1]["is_error"] and texts(r[1]) == [HALT] and cc.last_outcome == "refused"

    # policy_denied raises; so does any other error.
    def deny(args: dict[str, Any]) -> Any:
        raise ToolError({"code": "policy_denied", "message": "no"})

    fake.tools["act"] = deny
    with pytest.raises(SalsaError, match="policy_denied"):
        cc.run([tu("a", "type", {"text": "x"})])

    # Stale and lease_returned: every call not run, the new screen on the last.
    def stale(args: dict[str, Any]) -> Any:
        raise ToolError(
            {"code": "stale_observation", "step": "0.4.0", "observation": observation()}, png()
        )

    fake.tools["act"] = stale
    c = cc.run([tu("a", "type", {"text": "x"}), tu("b", "screenshot", {})])
    r = api_results(c)
    assert len(r) == 2 and all(x["is_error"] and texts(x) == [NOT_RUN_STALE] for x in r)
    assert screen_after(c) == 1 and cc.last_outcome == "stale"

    def taken(args: dict[str, Any]) -> Any:
        raise ToolError({"code": "paused"})

    fake.tools["act"] = taken
    fake.tools["wait_event"] = lambda a: (
        {"event": "lease_returned", "step": "0.5.0", "observation": observation()},
        png(),
    )
    c = cc.run([tu("a", "type", {"text": "x"}), tu("b", "key", {"text": "Return"})])
    r = api_results(c)
    assert len(r) == 2 and all(
        x["is_error"] and texts(x) == [NOT_RUN_LEASE] and x["toolset_name"] == "computer" for x in r
    )
    assert screen_after(c) == 1 and cc.last_outcome == "lease_returned"
    fake.tools["act"] = acts


def test_claude_images_fit_the_model_limits(agent_file: Path, fake: FakeSalsa) -> None:
    for size, fits in [
        ((1365, 768), True),
        ((2000, 1000), True),
        ((2001, 1000), False),
        ((1000, 2001), False),
        ((1932, 1932), True),  # 69 × 69 = 4,761 visual tokens
        ((1960, 1932), False),  # 70 × 69 = 4,830 visual tokens
        ((1932, 1904), True),  # 69 × 68 = 4,692
    ]:
        fake = FakeSalsa()
        d = desk(fake, agent_file, size)
        if fits:
            ClaudeComputer(d)
        else:
            with pytest.raises(ValueError):
                ClaudeComputer(d)


def test_claude_history_is_never_pruned(agent_file: Path, fake: FakeSalsa) -> None:
    d = desk(fake, agent_file)
    cc = ClaudeComputer(d)
    messages: list[dict[str, Any]] = [{"role": "user", "content": [{"type": "text", "text": "go"}]}]
    for turn in range(30):
        content = [
            tu(f"t{turn}a", "left_click", {"coordinate": [1, 1]}),
            tu(f"t{turn}b", "screenshot", {}),
        ]
        messages.append({"role": "assistant", "content": content})
        before = copy.deepcopy(messages)
        results = cc.run(content)
        assert messages == before  # run changes nothing it was given
        messages.append({"role": "user", "content": results})
    assert len(messages) == 61
    # Every screenshot is still in the history: clearing is the server's, through params().
    shots = sum(images(r) for m in messages[2::2] for r in m["content"])
    assert shots == 30
    assert "context_management" in cc.params()


def refusal(body: dict[str, Any]) -> str | None:
    """What the Messages API says of a request whose `messages` hold an errored `tool_result`
    with anything but text in it (a 400, probed on the API in December 2026), as
    checks/app/vendor.py says it; None when it would take it."""
    for i, message in enumerate(body.get("messages") or []):
        content = message.get("content")
        for j, block in enumerate(content if isinstance(content, list) else []):
            if block.get("type") != "tool_result" or block.get("is_error") is not True:
                continue
            inner = block.get("content")
            if isinstance(inner, list) and any(b.get("type") != "text" for b in inner):
                return (
                    f"messages.{i}.content.{j}.tool_result: all content must be type `text` "
                    "if `is_error` is true"
                )
    return None


def replay(path: Path, cc: ClaudeComputer, tool: str) -> list[dict[str, Any]]:
    """Runs claude_desktop.py's loop over a transcript through the anthropic SDK: the requests
    the SDK sent. anthropic 1.8 sends with httpx2 (it refuses an httpx client), so the mock
    transport is httpx2's. It refuses what the API refuses (`refusal`), which the SDK raises."""
    exchanges = json.loads(path.read_text())["exchanges"]
    sent: list[dict[str, Any]] = []

    def vendor(request: httpx2.Request) -> httpx2.Response:
        body = json.loads(request.content)
        sent.append(
            {"path": request.url.raw_path.decode(), "headers": dict(request.headers), "body": body}
        )
        refused = refusal(body)
        if refused is not None:
            error = {"type": "invalid_request_error", "message": refused}
            return httpx2.Response(400, json={"type": "error", "error": error})
        ex = exchanges[len(sent) - 1]
        return httpx2.Response(ex["status"], json=ex["response"])

    client = anthropic.Anthropic(
        api_key="replay",
        base_url="http://vendor.test",
        max_retries=0,
        http_client=httpx2.Client(transport=httpx2.MockTransport(vendor)),
    )
    messages: list[Any] = [
        {"role": "user", "content": [{"type": "text", "text": "go"}, cc.first_screenshot()]}
    ]
    while True:
        m = client.beta.messages.create(
            model="claude-opus-5-5", max_tokens=16000, messages=messages, **cc.params()
        )
        messages.append({"role": "assistant", "content": m.content})
        results = cc.run(m.content)
        if not results:
            break
        messages.append({"role": "user", "content": results})
    assert len(sent) == len(exchanges)
    return sent


def test_claude_transcripts_replay_through_the_sdk(agent_file: Path) -> None:
    paths = sorted(TRANSCRIPTS.glob("*.json"))
    assert len(paths) >= 4
    for path in paths:
        fake = FakeSalsa()
        d = desk(fake, agent_file)
        doc = json.loads(path.read_text())
        assert doc["vendor"] == "anthropic" and doc["source"].startswith(("docs: ", "recorded "))
        old = any(
            b.get("name") == "computer"
            for ex in doc["exchanges"]
            for b in ex["response"].get("content", [])
        )
        tool = "computer_20251124" if old else "computer_toolset_20260801"
        cc = ClaudeComputer(d, tool=tool)
        sent = replay(path, cc, tool)
        for i, req in enumerate(sent):
            assert req["path"] == "/v1/messages?beta=true"
            assert "context-management-2025-06-27" in req["headers"]["anthropic-beta"]
            body = req["body"]
            if i == 0:
                continue
            # The previous response's computer calls, each answered once, in order.
            calls = [
                b for b in doc["exchanges"][i - 1]["response"]["content"] if b["type"] == "tool_use"
            ]
            assistant, results = body["messages"][-2], body["messages"][-1]
            assert assistant["role"] == "assistant" and results["role"] == "user"
            assert [b["id"] for b in assistant["content"] if b["type"] == "tool_use"] == [
                c["id"] for c in calls
            ]
            answers = api_results(results["content"])
            assert [r["tool_use_id"] for r in answers] == [c["id"] for c in calls]
            for r, c in zip(answers, calls, strict=True):
                assert r["type"] == "tool_result"
                assert ("toolset_name" in r) == ("toolset_name" in c)
                assert all(b["type"] in ("text", "image") for b in r["content"])
            # The history only grows.
            assert (
                body["messages"][: len(sent[i - 1]["body"]["messages"])]
                == sent[i - 1]["body"]["messages"]
            )


def test_claude_split_turn_that_stops_reports_what_ran(agent_file: Path, fake: FakeSalsa) -> None:
    """A turn over one act's limits goes as several acts. When a later act doesn't run, the calls
    whose actions all ran say so, the call it stopped inside says how much ran, and only the rest
    say not run: nothing that ran is reported as not run (nor the reverse)."""
    d = desk(fake, agent_file)
    cc = ClaudeComputer(d)
    ran = fake.tools["act"]
    n = {"i": 0}

    def second(args: dict[str, Any], code: str) -> Any:
        n["i"] += 1
        if n["i"] == 2:
            if code == "stale_observation":
                raise ToolError(
                    {"code": code, "step": "0.7.0", "observation": observation()}, png()
                )
            raise ToolError({"code": code, "message": "no"})
        return ran(args)

    fake.tools["act"] = lambda a: second(a, "stale_observation")
    turn = [
        tu("a", "key", {"text": "a", "repeat": 30}),
        tu("b", "type", {"text": "hello"}),
        tu("c", "key", {"text": "Return", "repeat": 5}),
        tu("d", "left_click", {"coordinate": [1, 1]}),
    ]
    c = cc.run(turn)
    r = api_results(c)
    assert [len(a["actions"]) for a in fake.tool_calls("act")] == [32, 5]
    assert texts(r[0]) == ["OK"] and texts(r[1]) == ["OK"] and not r[0].get("is_error")
    assert r[2]["is_error"] and texts(r[2]) == [
        "Partly run: Salsa ran the first 1 of this call's 5 actions, then stopped, because the "
        "screen changed since your last screenshot. This is the screen now."
    ]
    assert r[3]["is_error"] and texts(r[3]) == [NOT_RUN_STALE] and screen_after(c) == 1
    assert cc.last_outcome == "stale"

    # Refused after the first act: the calls that ran say OK; the refusal names the rest.
    n["i"] = 0
    fake.calls.clear()
    fake.tools["act"] = lambda a: second(a, "out_of_bounds")
    r = api_results(cc.run(turn))
    assert texts(r[0]) == ["OK"] and texts(r[1]) == ["OK"]
    assert texts(r[2])[0].startswith("Partly run: Salsa ran the first 1 of this call's 5")
    assert "Salsa refused the rest of this turn's actions (out_of_bounds: no)" in texts(r[2])[0]
    assert texts(r[3]) == [HALT] and cc.last_outcome == "refused"
    fake.tools["act"] = ran

    # A shifted click right at the limit goes whole into the next act.
    fake.calls.clear()
    r = cc.run(
        [
            tu("a", "key", {"text": "a", "repeat": 31}),
            tu("b", "left_click", {"coordinate": [1, 1], "text": "shift"}),
        ]
    )
    acts = fake.tool_calls("act")
    assert [[x["type"] for x in a["actions"]] for a in acts][1] == ["key_down", "click", "key_up"]
    assert texts(r[0]) == ["OK"] and texts(r[1]) == ["OK"]

    # A 20 s hold goes whole into an act of its own: 25 s of waits leave no room for the wait.
    fake.calls.clear()
    r = cc.run(
        [
            tu("a", "key", {"text": "a", "repeat": 31}),
            tu("b", "hold_key", {"text": "shift", "duration": 20}),
            tu("c", "wait", {"duration": 10}),
        ]
    )
    acts = fake.tool_calls("act")
    assert [[x["type"] for x in a["actions"]] for a in acts][1:] == [
        ["key_down", "wait", "wait", "key_up"],
        ["wait"],
    ]
    assert all(texts(x) == ["OK"] for x in r)


def test_claude_untranslatable_call_keeps_its_error_when_the_turn_stops(
    agent_file: Path, fake: FakeSalsa
) -> None:
    """A turn whose sent part comes back stale, lease_returned or refused still tells the call the
    adapter couldn't translate why (it was never sent), and the calls after it the halt text."""
    d = desk(fake, agent_file)
    cc = ClaudeComputer(d)
    ran = fake.tools["act"]
    turn = [
        tu("a", "type", {"text": "x"}),
        tu("b", "navigate", {"url": "x"}),
        tu("c", "type", {"text": "never"}),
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
        (refused, "Salsa refused this turn's actions: out_of_bounds: no", "refused"),
    ):
        fake.calls.clear()
        fake.tools["act"] = act
        c = cc.run(turn)
        r = api_results(c)
        assert [a["actions"] for a in fake.tool_calls("act")] == [[{"type": "type", "text": "x"}]]
        assert len(r) == 3 and all(x["is_error"] for x in r) and cc.last_outcome == outcome
        # The screen now follows the results, but a refusal has no new screen.
        assert screen_after(c) == (0 if outcome == "refused" else 1)
        assert texts(r[0]) == [first]
        assert "no computer action 'navigate'" in texts(r[1])[0]
        assert texts(r[2]) == [HALT]
    fake.tools["act"] = ran


def test_claude_calls_an_act_stopped_before_are_not_run(agent_file: Path, fake: FakeSalsa) -> None:
    """A turn that clicks the link to
    a page Salsa's policy holds, waits and presses Ctrl+Enter is one act, which Salsa stops before
    the key. The click and the wait say OK; the key is "Not run" with why and the screen now, so
    the model sends it again (and that act is held), never believing it submitted."""
    d = desk(fake, agent_file)
    cc = ClaudeComputer(d)
    ran = fake.tools["act"]
    stop_acts(fake, 2)
    c = cc.run(
        [
            tu("a", "left_click", {"coordinate": [10, 10]}),
            tu("b", "wait", {"duration": 2}),
            tu("c", "key", {"text": "ctrl+Return"}),
        ]
    )
    r = api_results(c)
    assert cc.last_outcome == "stopped"
    assert texts(r[0]) == ["OK"] and texts(r[1]) == ["OK"] and not r[0].get("is_error")
    assert r[2]["is_error"] and texts(r[2]) == [f"Not run: {WHY_STOPPED}. This is the screen now."]
    assert len(r) == 3 and screen_after(c) == 1
    # A call it stopped inside says how much of it ran; the calls after it didn't run.
    fake.tools["act"] = ran
    stop_acts(fake, 2)
    c = cc.run(
        [
            tu("a", "key", {"text": "Tab", "repeat": 3}),
            tu("b", "key", {"text": "ctrl+Return"}),
        ]
    )
    r = api_results(c)
    assert len(r) == 2 and screen_after(c) == 1
    assert r[0]["is_error"] and texts(r[0]) == [
        f"Partly run: Salsa ran the first 2 of this call's 3 actions, then stopped, because "
        f"{WHY_STOPPED}. This is the screen now."
    ]
    assert texts(r[1]) == [f"Not run: {WHY_STOPPED}. This is the screen now."]
    fake.tools["act"] = ran


def test_claude_loop_goes_on_past_a_turn_that_did_not_run(agent_file: Path, tmp_path: Path) -> None:
    """An errored result with a screenshot, in the SDK: a stale screen, a take-over, an act
    Salsa stopped part-way and a call the adapter can't translate each end the turn's results
    with an error. The loop goes on through a vendor that refuses what the API refuses, and the
    model gets the screen now after the turn's results."""
    doc = json.loads((TRANSCRIPTS / "lease.json").read_text())
    bad = copy.deepcopy(doc)
    first = bad["exchanges"][0]["response"]["content"]
    typed = next(b for b in first if b.get("name") == "type")
    typed.update(name="navigate", input={"url": "https://example.com"})
    untranslatable = tmp_path / "untranslatable.json"
    untranslatable.write_text(json.dumps(bad))

    def stale(fake: FakeSalsa) -> None:
        ran, n = fake.tools["act"], {"i": 0}

        def act(args: dict[str, Any]) -> Any:
            n["i"] += 1
            if n["i"] == 1:
                raise ToolError(
                    {"code": "stale_observation", "step": "0.4.0", "observation": observation()},
                    png(),
                )
            return ran(args)

        fake.tools["act"] = act

    def taken_over(fake: FakeSalsa) -> None:
        ran, n = fake.tools["act"], {"i": 0}

        def act(args: dict[str, Any]) -> Any:
            n["i"] += 1
            if n["i"] == 1:
                raise ToolError({"code": "paused"})
            return ran(args)

        fake.tools["act"] = act
        fake.tools["wait_event"] = lambda a: (
            {"event": "lease_returned", "step": "0.5.0", "observation": observation()},
            png(),
        )

    for name, path, setup, outcome in (
        ("stale", TRANSCRIPTS / "lease.json", stale, "stale"),
        ("taken over", TRANSCRIPTS / "lease.json", taken_over, "lease_returned"),
        ("stopped", TRANSCRIPTS / "lease.json", lambda f: stop_acts(f, 1), "stopped"),
        ("untranslatable", untranslatable, lambda f: None, "refused"),
    ):
        fake = FakeSalsa()
        d = desk(fake, agent_file)
        setup(fake)
        cc = ClaudeComputer(d)
        outcomes: list[str] = []
        run = cc.run

        def recorded(
            content: Any, run: Any = run, cc: ClaudeComputer = cc, outcomes: list[str] = outcomes
        ) -> Any:
            out = run(content)
            outcomes.append(cc.last_outcome)
            return out

        cc.run = recorded  # type: ignore[method-assign]
        sent = replay(path, cc, "computer_toolset_20260801")
        assert outcomes == [outcome, "ran", "none"], name
        assert all(refusal(r["body"]) is None for r in sent), name
        after = sent[1]["body"]["messages"][-1]["content"]
        answers = api_results(after)
        assert len(answers) == 4 and answers[-1]["is_error"], name
        assert screen_after(after) == 1, name

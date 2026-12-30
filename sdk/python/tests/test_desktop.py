"""The MCP client, `Desktop` and key names."""

from __future__ import annotations

import json
from pathlib import Path
from typing import Any

import pytest
from conftest import (
    JPEG,
    WHY_STOPPED,
    FakeSalsa,
    ToolError,
    desktop_server,
    observation,
    png,
    stop_acts,
)

from salsa_sdk import SalsaError, __version__
from salsa_sdk.desktop import split_actions
from salsa_sdk.keys import chord, salsa_key, split_chord

H = "sh-" + "a" * 24


def test_mcp_requests_carry_the_protocol_headers_and_meta(
    agent_file: Path, fake: FakeSalsa
) -> None:
    fake.tools["shell_run"] = lambda a: {"job": "j-1", "status": "exited"}
    fake.tools["session_open"] = lambda a: {"handle": H, "step": "0.1.0", "resumed": True}
    s = fake.salsa(agent_file)
    r = s.mcp.call("shell_run", {"handle": H, "cmd": "true"})
    assert r.structured["job"] == "j-1" and r.resumed is False
    assert s.mcp.call("session_open", {"target": "t", "open_key": "k"}).resumed is True
    names = [t["name"] for t in s.mcp.list_tools()]
    assert names == ["shell_run", "session_open"]
    reqs = [r for r in fake.requests if r.url.path == "/mcp"]
    call, opened, listed = reqs
    for req, method in ((call, "tools/call"), (opened, "tools/call"), (listed, "tools/list")):
        assert req.headers["mcp-protocol-version"] == "2026-07-28"
        assert req.headers["mcp-method"] == method
        assert req.headers["content-type"] == "application/json"
        msg = json.loads(req.content)
        assert msg["jsonrpc"] == "2.0" and isinstance(msg["id"], int) and msg["method"] == method
        meta = msg["params"]["_meta"]
        assert meta == {
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "salsa/structuredContent": True,  # else a result has its text and picture alone
            "io.modelcontextprotocol/clientCapabilities": {},
            "io.modelcontextprotocol/clientInfo": {
                "name": "salsa-sdk-python",
                "version": __version__,
            },
        }
        # No elicitation (holds answer approval_required) and no progressToken (answers are JSON).
        assert "elicitation" not in meta["io.modelcontextprotocol/clientCapabilities"]
        assert "progressToken" not in meta
    assert call.headers["mcp-name"] == "shell_run" and call.headers["mcp-param-handle"] == H
    assert opened.headers["mcp-name"] == "session_open" and "mcp-param-handle" not in opened.headers
    assert "mcp-name" not in listed.headers
    ids = [json.loads(r.content)["id"] for r in reqs]
    assert len(set(ids)) == 3


def test_an_fs_read_asks_for_the_whole_file(agent_file: Path, fake: FakeSalsa) -> None:
    fake.tools["fs_read"] = lambda a: {"content": "x", "truncated": False}
    s = fake.salsa(agent_file)
    s.mcp.call("fs_read", {"handle": H, "path": "/x"})
    s.mcp.call("fs_read", {"handle": H, "path": "/x", "limit": 7})
    # As Salsa sent it: a model's own call, with a model's default.
    s.mcp.call_raw("fs_read", {"handle": H, "path": "/x"})
    assert [a.get("limit") for a in fake.tool_calls("fs_read")] == [1_048_576, 7, None]


def test_acts_carry_the_step_and_call_id(agent_file: Path, fake: FakeSalsa) -> None:
    desktop_server(fake)
    s = fake.salsa(agent_file)
    d = s.open_desktop("fake", image=(1366, 768), run_id="r1")
    opened = fake.tool_calls("session_open")[0]
    assert opened["image"] == {"width": 1366, "height": 768} and opened["run_id"] == "r1"
    assert opened["open_key"].startswith("salsa-sdk-") and len(opened["open_key"]) == 26
    assert d.handle == H and d.step == "0.1.0" and d.image_size == (1365, 768)
    out = d.act([{"type": "click", "x": 1, "y": 2}], call_id="toolu_1")
    first = fake.tool_calls("act")[0]
    assert first["step"] == "0.1.0" and first["call_id"] == "toolu_1" and first["run_id"] == "r1"
    assert first["space"] == "image" and first["return"] == "screenshot"
    assert out.status == "ran" and out.screenshot and out.screenshot.width == 1365
    assert d.step == "0.2.1"
    d.act([{"type": "key", "keys": "Tab"}], screenshot=False)
    second = fake.tool_calls("act")[1]
    assert second["step"] == "0.2.1" and "call_id" not in second and second["return"] == "none"
    assert d.step == "0.3.2"
    shot = d.screenshot()
    assert fake.tool_calls("observe")[-1]["space"] == "image" and shot.width == 1365
    zoom = d.screenshot(region=(10, 20, 30, 40))
    assert fake.tool_calls("observe")[-1]["region"] == {"x": 10, "y": 20, "width": 30, "height": 40}
    assert zoom.width == 30 and d.image_size == (1365, 768)
    d.close()
    assert fake.tool_calls("session_close") == [{"handle": H}]
    # A target that isn't a desktop.
    fake.tools["session_open"] = lambda a: {"handle": H, "target": "dev-ssh", "step": "0.1.0"}
    with pytest.raises(SalsaError) as e:
        s.open_desktop("dev-ssh")
    assert e.value.code == "invalid_request"


def test_a_screen_over_max_bytes_as_a_png_comes_as_a_jpeg(
    agent_file: Path, fake: FakeSalsa
) -> None:
    desktop_server(fake)
    d = fake.salsa(agent_file).open_desktop("fake")
    shot = d.screenshot()
    assert shot.mime_type == "image/png" and shot.png.startswith(b"\x89PNG")
    assert "max_bytes" not in fake.tool_calls("observe")[-1]
    # A cap the PNG is over: the JPEG, and its type.
    small = d.screenshot(max_bytes=16384)
    assert fake.tool_calls("observe")[-1]["max_bytes"] == 16384
    assert small.mime_type == "image/jpeg" and small.png == JPEG and small.width == 1365
    assert d.last is small
    # A busy screen: every screen a JPEG, the open's and each act's too.
    fake.tools.clear()
    desktop_server(fake, jpeg=True)
    d = fake.salsa(agent_file).open_desktop("fake")
    assert d.last is not None and d.last.mime_type == "image/jpeg"
    out = d.act([{"type": "click", "x": 1, "y": 2}])
    assert out.screenshot is not None and out.screenshot.mime_type == "image/jpeg"
    assert out.screenshot.b64() == "/9j/4AAQSkZJRgABAQAAAQABAAD/2Q=="


def test_held_acts_wait_for_a_decision_and_run_once(agent_file: Path, fake: FakeSalsa) -> None:
    desktop_server(fake)
    ran = fake.tools["act"]
    approval = {"id": "ap-1", "url": "https://x/approve", "expires_at": "2999-01-01T00:00:00Z"}
    held = {"n": 0}

    def act(args: dict[str, Any]) -> Any:
        if held["n"] == 0:
            held["n"] += 1
            raise ToolError({"code": "approval_required", "approval": approval, "retryable": True})
        return ran(args)

    events = iter(["timeout", "timeout", "approval_decided"])
    fake.tools["act"] = act
    fake.tools["wait_event"] = lambda a: {
        "event": next(events),
        "approval": {"id": a["approval_id"]},
    }
    seen: list[dict[str, Any]] = []
    s = fake.salsa(agent_file)
    d = s.open_desktop("fake", on_approval=seen.append)
    checks = [{"id": "cu_sc_1", "code": "malicious_instructions", "message": "careful"}]
    out = d.act([{"type": "click"}], call_id="c1", model_safety=checks, justification="why")
    assert seen == [approval]
    waits = fake.tool_calls("wait_event")
    assert len(waits) == 3
    assert all(w == {"handle": H, "approval_id": "ap-1", "timeout_ms": 25000} for w in waits)
    acts = fake.tool_calls("act")
    assert len(acts) == 2 and acts[0] == acts[1]
    assert acts[0]["model_safety"] == checks and acts[0]["justification"] == "why"
    assert out.status == "ran" and out.acknowledged == [{"id": "cu_sc_1"}]

    # Declined: the same call again answers policy_denied, which raises.
    def denied(args: dict[str, Any]) -> Any:
        if held["n"] == 1:
            held["n"] += 1
            raise ToolError({"code": "approval_required", "approval": approval})
        raise ToolError({"code": "policy_denied", "message": "declined"})

    fake.tools["act"] = denied
    fake.tools["wait_event"] = lambda a: {"event": "approval_decided"}
    with pytest.raises(SalsaError) as e:
        d.act([{"type": "click"}], call_id="c2", model_safety=checks)
    assert e.value.code == "policy_denied"
    assert len(fake.tool_calls("act")) == 4


def test_default_approval_line(capsys: pytest.CaptureFixture[str]) -> None:
    from salsa_sdk.desktop import _default_on_approval

    _default_on_approval({"id": "ap-1", "url": "https://h/ap"})
    assert capsys.readouterr().err == (
        "Salsa holds this action for a person's confirmation: https://h/ap\n"
    )


def test_stale_acts_return_the_new_screen(agent_file: Path, fake: FakeSalsa) -> None:
    desktop_server(fake)
    shot = png(1365, 768, shade=9)

    def stale(args: dict[str, Any]) -> Any:
        raise ToolError(
            {"code": "stale_observation", "step": "0.5.0", "observation": observation(frame=5)},
            shot,
        )

    fake.tools["act"] = stale
    d = fake.salsa(agent_file).open_desktop("fake")
    out = d.act([{"type": "click", "x": 3, "y": 3}], call_id="c1")
    assert out.status == "stale" and out.screenshot and out.screenshot.png == shot
    assert out.screenshot.frame == 5 and d.step == "0.5.0"
    assert len(fake.tool_calls("act")) == 1
    assert not fake.tool_calls("observe")

    # No step in the error: an observe gives the step and the screen.
    def stale_bare(args: dict[str, Any]) -> Any:
        raise ToolError({"code": "stale_observation"})

    fake.tools["act"] = stale_bare
    out = d.act([{"type": "click", "x": 3, "y": 3}])
    assert out.status == "stale" and len(fake.tool_calls("observe")) == 1
    assert d.step == "0.1.0"  # the scripted observe's
    assert len(fake.tool_calls("act")) == 2


def test_a_take_over_waits_for_the_hand_back(agent_file: Path, fake: FakeSalsa) -> None:
    desktop_server(fake)
    back = png(1365, 768, shade=7)
    for code in ("paused", "control_revoked"):
        fake.calls.clear()

        def taken(args: dict[str, Any], code: str = code) -> Any:
            raise ToolError({"code": code, "lease": {"state": "human"}})

        events = iter(["timeout", "lease_returned"])

        def wait(args: dict[str, Any], events: Any = events) -> Any:
            e = next(events)
            if e == "timeout":
                return {"event": "timeout"}
            return (
                {
                    "event": "lease_returned",
                    "step": "0.9.0",
                    "observation": observation(frame=9),
                    "human_activity": {"by": "dev", "key_presses": 2},
                },
                back,
            )

        fake.tools["act"] = taken
        fake.tools["wait_event"] = wait
        seen: list[dict[str, Any]] = []
        d = fake.salsa(agent_file).open_desktop("fake", on_lease_wait=seen.append)
        out = d.act([{"type": "type", "text": "x"}], call_id="c1")
        assert seen == [{"code": code, "lease": {"state": "human"}}]
        assert out.status == "lease_returned" and out.screenshot and out.screenshot.png == back
        assert out.human_activity == {"by": "dev", "key_presses": 2} and d.step == "0.9.0"
        assert fake.tool_calls("wait_event") == [{"handle": H, "timeout_ms": 25000}] * 2
        assert len(fake.tool_calls("act")) == 1  # never sent again

    # lease_wait_s: the original error once it passes.
    fake.tools["wait_event"] = lambda a: {"event": "timeout"}
    d = fake.salsa(agent_file).open_desktop("fake", lease_wait_s=0.0)
    with pytest.raises(SalsaError) as e:
        d.act([{"type": "type", "text": "x"}])
    assert e.value.code == "control_revoked"


def test_long_turns_split_within_the_act_limits(agent_file: Path, fake: FakeSalsa) -> None:
    clicks = [{"type": "click", "x": i, "y": i} for i in range(70)]
    parts = split_actions(clicks)
    assert [len(p) for p in parts] == [32, 32, 6] and sum(parts, []) == clicks
    waits = split_actions([{"type": "wait", "ms": 24_000}])
    assert waits == [
        [
            {"type": "wait", "ms": 10_000},
            {"type": "wait", "ms": 10_000},
            {"type": "wait", "ms": 4_000},
        ]
    ]
    long = split_actions([{"type": "wait", "ms": 20_000}, {"type": "wait", "ms": 9_000}])
    assert [sum(a["ms"] for a in p) for p in long] == [20_000, 9_000]
    text = "x" * 9000
    typed = split_actions([{"type": "type", "text": text}])
    assert [len(a["text"]) for a in typed[0]] == [4096, 4096, 808] and len(typed) == 1
    drag = {"type": "drag", "path": [{"x": 0, "y": 0}] * 64, "dwell_ms": 300}
    assert [len(p) for p in split_actions([drag, drag])] == [1, 1]

    desktop_server(fake)
    d = fake.salsa(agent_file).open_desktop("fake")
    out = d.act_all(clicks, call_id="toolu_9")
    acts = fake.tool_calls("act")
    assert [a["call_id"] for a in acts] == ["toolu_9.0", "toolu_9.1", "toolu_9.2"]
    assert [a["return"] for a in acts] == ["none", "none", "screenshot"]
    assert [a["step"] for a in acts] == ["0.1.0", "0.2.1", "0.3.2"]
    assert out.status == "ran" and out.screenshot is not None
    fake.calls.clear()
    d.act_all(clicks[:3])
    assert len(fake.tool_calls("act")) == 1 and "call_id" not in fake.tool_calls("act")[0]
    fake.calls.clear()
    d.act_all(clicks)
    assert all("call_id" not in a for a in fake.tool_calls("act"))

    # The first act that doesn't run ends the run.
    fake.calls.clear()
    ran = fake.tools["act"]
    n = {"i": 0}

    def second_stale(args: dict[str, Any]) -> Any:
        n["i"] += 1
        if n["i"] == 2:
            raise ToolError(
                {"code": "stale_observation", "step": "0.7.0", "observation": observation()},
                png(1365, 768),
            )
        return ran(args)

    fake.tools["act"] = second_stale
    out = d.act_all(clicks, call_id="c")
    assert out.status == "stale" and len(fake.tool_calls("act")) == 2


def test_vendor_key_names_map_to_salsa_keys() -> None:
    table = {
        "ArrowLeft": "left",
        "arrowright": "right",
        "ARROWUP": "up",
        "ArrowDown": "down",
        "Option": "alt",
        "Control_L": "ctrl",
        "control_r": "ctrl",
        "Shift_L": "shift",
        "shift_r": "shift",
        "Alt_L": "alt",
        "alt_r": "alt",
        "Super_L": "super",
        "super_r": "super",
        "Meta_L": "meta",
        "meta_r": "meta",
        "KP_Enter": "return",
        "minus": "-",
        "equal": "=",
        "period": ".",
        "comma": ",",
        "slash": "/",
        "backslash": "\\",
        "semicolon": ";",
        "apostrophe": "'",
        "grave": "`",
        "bracketleft": "[",
        "bracketright": "]",
    }
    for vendor, salsa in table.items():
        assert salsa_key(vendor) == salsa, vendor
    # Unknown names pass as given, for Salsa to refuse; one character keeps its case.
    assert salsa_key("Return") == "Return" and salsa_key("ctrl") == "ctrl"
    assert salsa_key("A") == "A" and salsa_key("Hyper_L") == "Hyper_L"
    assert salsa_key("+") == "plus"
    assert chord(["CTRL", "C"]) == "CTRL+C"
    assert chord(["ctrl", "+"]) == "ctrl+plus"
    assert chord(["Control_L", "ArrowLeft"]) == "ctrl+left"
    assert split_chord("ctrl+s") == ["ctrl", "s"]
    assert split_chord("ctrl++") == ["ctrl", "+"]
    assert split_chord("+") == ["+"]
    assert split_chord("alt+Tab") == ["alt", "Tab"]


def test_a_split_never_ends_an_act_while_a_key_or_button_is_held(
    agent_file: Path, fake: FakeSalsa
) -> None:
    """Salsa releases what an act holds at its end, so no act boundary falls between a
    `key_down` or `down` and its release; a hold that can't fit one act is refused unsent."""
    key = {"type": "key", "keys": "a"}
    click = {"type": "click", "x": 1, "y": 1}
    shifted = [
        {"type": "key_down", "key": "shift"},
        click,
        {"type": "key_up", "key": "shift"},
    ]
    # [key a ×31, shift+click]: the shifted click goes whole into the second act.
    parts = split_actions([key] * 31 + shifted)
    assert parts == [[key] * 31, shifted]
    # [wait 10 s, hold a 20 s]: the hold is one act.
    hold = [
        {"type": "key_down", "key": "a"},
        {"type": "wait", "ms": 20_000},
        {"type": "key_up", "key": "a"},
    ]
    parts = split_actions([{"type": "wait", "ms": 10_000}] + hold)
    assert [[a["type"] for a in p] for p in parts] == [
        ["wait"],
        ["key_down", "wait", "wait", "key_up"],
    ]
    # A button held across a drag of moves, and a key named in another case.
    pressed = (
        [{"type": "down", "button": "left"}]
        + [{"type": "move", "x": i, "y": i} for i in range(5)]
        + [{"type": "up"}]
    )
    parts = split_actions([click] * 30 + pressed)
    assert parts == [[click] * 30, pressed]
    upper = [{"type": "key_down", "key": "Shift"}, click, {"type": "key_up", "key": "shift"}]
    assert split_actions([click] * 31 + upper) == [[click] * 31, upper]
    # Held to the end of the list (released by Salsa at the act's end): kept with the rest.
    tail = [{"type": "down", "button": "left"}, click]
    assert split_actions([click] * 31 + tail) == [[click] * 31, tail]
    # A cut type stays in one act; a long wait may still be divided.
    typed = {"type": "type", "text": "x" * 5000}
    parts = split_actions([click] * 31 + [typed])
    assert [len(p) for p in parts] == [31, 2]

    desktop_server(fake)
    d = fake.salsa(agent_file).open_desktop("fake")
    for too_big in (
        [{"type": "key_down", "key": "shift"}]
        + [click] * 32
        + [{"type": "key_up", "key": "shift"}],
        [{"type": "key_down", "key": "a"}, {"type": "wait", "ms": 26_000}],
        [{"type": "type", "text": "x" * (33 * 4096)}],
    ):
        with pytest.raises(SalsaError) as e:
            d.act_all(too_big, call_id="c")
        assert e.value.code == "invalid_request" and e.value.ran_actions == 0
    assert not fake.tool_calls("act")


def test_a_split_run_says_how_much_ran(agent_file: Path, fake: FakeSalsa) -> None:
    """`ran_actions`: the caller's actions that ran in full, also when a later act stops."""
    desktop_server(fake)
    d = fake.salsa(agent_file).open_desktop("fake")
    clicks = [{"type": "click", "x": i, "y": i} for i in range(40)]
    assert d.act_all(clicks).ran_actions == 40
    assert d.act_all(clicks[:3]).ran_actions == 3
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
    out = d.act_all(clicks)
    assert out.status == "stale" and out.ran_actions == 32
    # A long wait divided across acts doesn't count until all of it ran.
    n["i"] = 0
    out = d.act_all([{"type": "click", "x": 1, "y": 1}, {"type": "wait", "ms": 40_000}])
    assert out.status == "stale" and out.ran_actions == 1
    # A refusal after the first act carries what ran before it.
    n["i"] = 0
    fake.tools["act"] = lambda a: second(a, "out_of_bounds")
    with pytest.raises(SalsaError) as e:
        d.act_all(clicks)
    assert e.value.code == "out_of_bounds" and e.value.ran_actions == 32
    # Stale at the first act: nothing ran.
    n["i"] = 1
    fake.tools["act"] = lambda a: second(a, "stale_observation")
    assert d.act_all(clicks[:3]).ran_actions == 0


def test_an_act_salsa_stopped_part_way_says_what_ran_and_why(
    agent_file: Path, fake: FakeSalsa
) -> None:
    """An act whose window changed part-way to one Salsa's policy holds (its result's `stopped`)
    is `stopped`, never `ran`: `ran_actions` counts the caller's actions before the stop, and
    `act_all` sends no act after it."""
    desktop_server(fake)
    d = fake.salsa(agent_file).open_desktop("fake")
    ran = fake.tools["act"]
    turn = [
        {"type": "click", "x": 1, "y": 1},
        {"type": "wait", "ms": 2000},
        {"type": "key", "keys": "ctrl+Return"},
    ]
    for send in (d.act, d.act_all):
        fake.tools["act"] = ran
        stop_acts(fake, 2)
        out = send(turn)
        assert out.status == "stopped" and out.stopped == WHY_STOPPED
        assert out.ran_actions == 2 and out.screenshot is not None
    # One act whose wait over 10 s went as two: the caller's wait ran only once both did.
    for at, done in ((2, 1), (3, 2)):
        fake.tools["act"] = ran
        stop_acts(fake, at)
        out = d.act_all([turn[0], {"type": "wait", "ms": 15_000}, turn[2]])
        assert out.status == "stopped" and out.ran_actions == done
    # Stopped at the very start of an act: nothing of it ran.
    fake.tools["act"] = ran
    stop_acts(fake, 0)
    assert d.act_all(turn).ran_actions == 0
    # Consecutive acts: the second stops after 3 of its actions; no third is sent, and the
    # screen is the one now, since only the last act would have returned it.
    clicks = [{"type": "click", "x": i, "y": i} for i in range(70)]
    fake.tools["act"] = ran
    stop_acts(fake, 3, nth=2)
    fake.calls.clear()
    out = d.act_all(clicks)
    assert len(fake.tool_calls("act")) == 2 and len(fake.tool_calls("observe")) == 1
    assert out.status == "stopped" and out.ran_actions == 35 and out.screenshot is not None
    fake.tools["act"] = ran

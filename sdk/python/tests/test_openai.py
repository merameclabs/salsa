"""The OpenAI adapter. Async code runs under `asyncio.run` in plain tests:
the gate runs pytest with plugin autoload off."""

from __future__ import annotations

import asyncio
import base64
from pathlib import Path
from types import SimpleNamespace
from typing import Any

import httpx
import pytest
from agents import Agent, OpenAIResponsesModel, Runner, set_tracing_disabled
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
from openai import AsyncOpenAI

from salsa_sdk import SalsaError
from salsa_sdk.adapters.openai import MCP_TOOLS, SalsaComputer, SalsaMCPServer, computer_tool

TRANSCRIPTS = Path(__file__).parent / "transcripts" / "openai"


def computer(fake: FakeSalsa, agent_file: Path) -> SalsaComputer:
    desktop_server(fake)
    return SalsaComputer(fake.salsa(agent_file).open_desktop("fake"))


def test_openai_jpeg_screens_keep_their_type(agent_file: Path, fake: FakeSalsa) -> None:
    # A busy screen whose PNG is over max_bytes comes as a JPEG. The Agents SDK makes a
    # computer screenshot's data URL itself (always data:image/png); the adapter hands it the
    # JPEG's bytes unchanged, and the desktop's screenshot names the type for a message of the
    # caller's own (examples/openai_desktop.py's first screen).
    desktop_server(fake, jpeg=True)
    c = SalsaComputer(fake.salsa(agent_file).open_desktop("fake"))
    c.click(1, 2, "left")
    assert c.screenshot() == "/9j/4AAQSkZJRgABAQAAAQABAAD/2Q=="
    last = c.desktop.last
    assert last is not None and last.mime_type == "image/jpeg"
    assert c.screenshot() == "/9j/4AAQSkZJRgABAQAAAQABAAD/2Q=="
    first = c.desktop.screenshot()
    assert f"data:{first.mime_type};base64,{first.b64()}".startswith("data:image/jpeg;base64,/9j/")


def test_openai_computer_flushes_one_act_per_call(agent_file: Path, fake: FakeSalsa) -> None:
    c = computer(fake, agent_file)
    assert c.environment is None and c.dimensions is None
    c.click(1, 2, "left")
    c.click(3, 4, "right", keys=["CTRL", "shift"])
    c.click(5, 6, "wheel")
    c.double_click(7, 8)
    c.scroll(9, 10, 0, 250)
    c.scroll(9, 10, -40, 0)
    c.scroll(9, 10, 0, 5000, keys=["ALT"])
    c.scroll(9, 10, 0, 0)
    c.type("salsa")
    c.wait()
    c.move(11, 12)
    c.keypress(["CTRL", "C"])
    c.keypress(["ArrowLeft"])
    c.drag([(1, 1), (2, 2), (3, 3)], keys=["shift"])
    assert not fake.tool_calls("act")
    shot = c.screenshot()
    acts = fake.tool_calls("act")
    assert len(acts) == 1
    assert acts[0]["actions"] == [
        {"type": "click", "x": 1, "y": 2, "button": "left"},
        {"type": "key_down", "key": "CTRL"},
        {"type": "key_down", "key": "shift"},
        {"type": "click", "x": 3, "y": 4, "button": "right"},
        {"type": "key_up", "key": "shift"},
        {"type": "key_up", "key": "CTRL"},
        {"type": "click", "x": 5, "y": 6, "button": "middle"},
        {"type": "click", "x": 7, "y": 8, "button": "left", "count": 2},
        {"type": "scroll", "x": 9, "y": 10, "dx": 0, "dy": 2},
        {"type": "scroll", "x": 9, "y": 10, "dx": -1, "dy": 0},
        {"type": "key_down", "key": "ALT"},
        {"type": "scroll", "x": 9, "y": 10, "dx": 0, "dy": 20},
        {"type": "key_up", "key": "ALT"},
        {"type": "type", "text": "salsa"},
        {"type": "wait", "ms": 1000},
        {"type": "move", "x": 11, "y": 12},
        {"type": "key", "keys": "CTRL+C"},
        {"type": "key", "keys": "left"},
        {"type": "key_down", "key": "shift"},
        {"type": "drag", "path": [{"x": 1, "y": 1}, {"x": 2, "y": 2}, {"x": 3, "y": 3}]},
        {"type": "key_up", "key": "shift"},
    ]
    # No safety check: no call_id (the Agents SDK gives a Computer none) and no model_safety.
    assert "call_id" not in acts[0] and "model_safety" not in acts[0]
    assert acts[0]["space"] == "image" and acts[0]["return"] == "screenshot"
    assert base64.b64decode(shot)[:8] == b"\x89PNG\r\n\x1a\n" and c.last_outcome == "ran"
    # Nothing pending: an observe, no act.
    c.screenshot()
    assert len(fake.tool_calls("act")) == 1 and len(fake.tool_calls("observe")) == 1
    # back and forward: Salsa has none.
    for button in ("back", "forward"):
        with pytest.raises(SalsaError) as e:
            c.click(1, 1, button)
        assert e.value.code == "invalid_request"

    # Stale and lease_returned: the new screen, with a warning; nothing of the batch ran.
    def stale(args: dict[str, Any]) -> Any:
        raise ToolError({"code": "stale_observation", "step": "0.5.0", "observation": None})

    fake.tools["act"] = stale
    c.type("x")
    c.screenshot()
    assert c.last_outcome == "stale"


def check(ident: str, code: str | None, message: str | None, call_id: str = "call_c1") -> Any:
    return SimpleNamespace(
        safety_check=SimpleNamespace(id=ident, code=code, message=message),
        tool_call=SimpleNamespace(call_id=call_id),
    )


def test_openai_safety_checks_hold_the_act(agent_file: Path, fake: FakeSalsa) -> None:
    c = computer(fake, agent_file)
    ran = fake.tools["act"]
    held = {"n": 0}
    approval = {"id": "ap-1", "url": "https://h/ap", "expires_at": "2999-01-01T00:00:00Z"}

    def hold(args: dict[str, Any]) -> Any:
        if held["n"] == 0:
            held["n"] = 1
            raise ToolError({"code": "approval_required", "approval": approval})
        return ran(args)

    fake.tools["act"] = hold
    fake.tools["wait_event"] = lambda a: {"event": "approval_decided"}
    assert c.on_safety_check(check("cu_sc_1", "malicious_instructions", "Careful.")) is True
    assert c.on_safety_check(check("cu_sc_2", "irrelevant_domain", None)) is True
    assert c.on_safety_check(check("cu_sc_3", None, None)) is True
    assert c.on_safety_check(check("cu_sc_4", None, "x" * 2000)) is True
    c.click(1, 1, "left")
    c.screenshot()
    acts = fake.tool_calls("act")
    assert len(acts) == 2 and acts[0] == acts[1]
    assert acts[0]["call_id"] == "call_c1"
    assert acts[0]["model_safety"] == [
        {"id": "cu_sc_1", "message": "Careful.", "code": "malicious_instructions"},
        {"id": "cu_sc_2", "message": "irrelevant_domain", "code": "irrelevant_domain"},
        {"id": "cu_sc_3", "message": "safety check"},
        {"id": "cu_sc_4", "message": "x" * 1000},
    ]
    # The next call without a check carries neither.
    c.click(1, 1, "left")
    c.screenshot()
    assert (
        "model_safety" not in fake.tool_calls("act")[-1]
        and "call_id" not in fake.tool_calls("act")[-1]
    )

    # Declined: policy_denied raises from screenshot().
    held["n"] = 0

    def decline(args: dict[str, Any]) -> Any:
        if held["n"] == 0:
            held["n"] = 1
            raise ToolError({"code": "approval_required", "approval": approval})
        raise ToolError({"code": "policy_denied", "message": "a person declined"})

    fake.tools["act"] = decline
    c.on_safety_check(check("cu_sc_9", "x", "y"))
    c.type("rm -rf")
    with pytest.raises(SalsaError) as e:
        c.screenshot()
    assert e.value.code == "policy_denied"
    tool = computer_tool(c.desktop)
    assert isinstance(tool.computer, SalsaComputer)
    assert tool.on_safety_check == tool.computer.on_safety_check


def test_openai_flagged_call_is_one_held_act_whatever_its_screenshots(
    agent_file: Path, fake: FakeSalsa
) -> None:
    """A `screenshot` action inside a flagged call doesn't send the batch (and with it the checks):
    the Agents SDK's own loop runs the call, and every action is in the one held act."""
    from agents.run_internal.tool_actions import ComputerAction

    c = computer(fake, agent_file)
    for actions in (
        [
            {"type": "screenshot"},
            {"type": "type", "text": "secret"},
            {"type": "keypress", "keys": ["ENTER"]},
        ],
        [
            {"type": "click", "x": 1, "y": 1, "button": "left"},
            {"type": "screenshot"},
            {"type": "click", "x": 2, "y": 2, "button": "left"},
        ],
        [{"type": "screenshot"}, {"type": "type", "text": "a"}, {"type": "screenshot"}],
    ):
        before = len(fake.tool_calls("act"))
        call = SimpleNamespace(call_id="call_f1", actions=actions, action=None)
        c.on_safety_check(
            SimpleNamespace(
                safety_check=SimpleNamespace(
                    id="cu_sc_1", code="malicious_instructions", message="m"
                ),
                tool_call=call,
            )
        )
        shot = asyncio.run(ComputerAction._execute_action_and_capture(c, call))
        assert base64.b64decode(shot)
        acts = fake.tool_calls("act")[before:]
        assert len(acts) == 1, actions
        assert acts[0]["call_id"] == "call_f1"
        assert acts[0]["model_safety"] == [
            {"id": "cu_sc_1", "message": "m", "code": "malicious_instructions"}
        ]
        sent = [a["type"] for a in acts[0]["actions"]]
        assert sent == [
            a["type"].replace("keypress", "key") for a in actions if a["type"] != "screenshot"
        ]
    # The next call, unflagged, flushes at each screenshot again and carries no check.
    before = len(fake.tool_calls("act"))
    call = SimpleNamespace(call_id="call_f2", actions=[{"type": "type", "text": "b"}], action=None)
    asyncio.run(ComputerAction._execute_action_and_capture(c, call))
    acts = fake.tool_calls("act")[before:]
    assert len(acts) == 1 and "model_safety" not in acts[0] and "call_id" not in acts[0]


def test_openai_mcp_server_serves_shell_and_files(agent_file: Path, fake: FakeSalsa) -> None:
    for name in MCP_TOOLS + ("observe", "act", "request_human"):
        fake.tools.setdefault(name, lambda a: {"ok": True})

    def shell_run(args: dict[str, Any]) -> Any:
        if args.get("cmd") == "false":
            raise ToolError({"code": "policy_denied", "message": "no"})
        return {"job": "j-1", "head": "salsa-mcp"}

    fake.tools["shell_run"] = shell_run
    server = SalsaMCPServer(fake.salsa(agent_file))
    assert server.name == "salsa" and server.use_structured_content is False

    async def go() -> None:
        await server.connect()
        tools = await server.list_tools()
        assert [t.name for t in tools] == list(MCP_TOOLS)
        ok = await server.call_tool("shell_run", {"handle": "sh-1", "cmd": "echo"})
        assert ok.is_error is False and ok.content[-1].text == "ok"
        bad = await server.call_tool("shell_run", {"handle": "sh-1", "cmd": "false"})
        assert bad.is_error is True and "policy_denied" in bad.content[-1].text
        none = await server.call_tool("act", {"handle": "sh-1"})
        assert none.is_error is True
        assert (await server.list_prompts()).prompts == []
        with pytest.raises(SalsaError):
            await server.get_prompt("x")
        await server.cleanup()

    asyncio.run(go())
    assert [r.headers.get("mcp-method") for r in fake.requests if r.url.path == "/mcp"][
        0
    ] == "server/discover"
    # Each call's read timeout is 60 s.
    calls = [r for r in fake.requests if r.headers.get("mcp-name") == "shell_run"]
    assert calls and all(r.extensions["timeout"]["read"] == 60.0 for r in calls)
    assert SalsaMCPServer(fake.salsa(agent_file), timeout_s=5).timeout_s == 5


def test_openai_transcripts_replay_through_the_agents_sdk(agent_file: Path) -> None:
    set_tracing_disabled(True)
    paths = sorted(TRANSCRIPTS.glob("*.json"))
    assert len(paths) >= 2
    for path in paths:
        fake = FakeSalsa()
        desktop_server(fake)
        approved = {"n": 0}
        ran = fake.tools["act"]

        def act(args: dict[str, Any], ran: Any = ran, approved: dict[str, int] = approved) -> Any:
            if args.get("model_safety") and approved["n"] == 0:
                approved["n"] = 1
                raise ToolError(
                    {"code": "approval_required", "approval": {"id": "ap-1", "url": "u"}}
                )
            return ran(args)

        fake.tools["act"] = act
        fake.tools["wait_event"] = lambda a: {"event": "approval_decided"}
        desktop_open = fake.tools["session_open"]

        def session_open(args: dict[str, Any], desktop_open: Any = desktop_open) -> Any:
            if args.get("target") == "fake":
                return desktop_open(args)
            return {"handle": "sh-" + "b" * 24, "target": args["target"]}

        fake.tools["session_open"] = session_open
        fake.tools["shell_run"] = lambda a: {"job": "j-1", "head": "salsa-mcp"}
        for name in ("session_close", "shell_write", "fs_read", "fs_write"):
            fake.tools[name] = lambda a: {}
        salsa = fake.salsa(agent_file)
        desk = salsa.open_desktop("fake")
        vendor = Vendor(path)
        client = AsyncOpenAI(
            api_key="replay",
            base_url="http://vendor.test/v1",
            max_retries=0,
            http_client=httpx.AsyncClient(transport=httpx.MockTransport(vendor.handler)),
        )
        tool = computer_tool(desk)
        server = SalsaMCPServer(salsa)
        agent = Agent(
            name="t",
            model=OpenAIResponsesModel(model="gpt-replay", openai_client=client),
            tools=[tool],
            mcp_servers=[server],
        )

        async def go(server: SalsaMCPServer = server, agent: Agent[Any] = agent) -> Any:
            await server.connect()
            return await Runner.run(agent, "Type salsa", max_turns=10)

        result = asyncio.run(go())
        assert result.final_output == "Done."
        assert len(vendor.sent) == len(vendor.exchanges)
        first = vendor.sent[0]["body"]
        assert [t["type"] for t in first["tools"]].count("computer") == 1
        names = sorted(t["name"] for t in first["tools"] if t["type"] == "function")
        assert names == sorted(MCP_TOOLS)
        # Every computer_call and function_call answered, once, in the next request.
        for i, ex in enumerate(vendor.exchanges[:-1]):
            calls = [
                o
                for o in ex["response"]["output"]
                if o["type"] in ("computer_call", "function_call")
            ]
            nxt = vendor.sent[i + 1]["body"]["input"]
            for c in calls:
                kind = (
                    "computer_call_output"
                    if c["type"] == "computer_call"
                    else "function_call_output"
                )
                outs = [
                    x for x in nxt if x.get("type") == kind and x.get("call_id") == c["call_id"]
                ]
                assert len(outs) == 1, (path.name, c["call_id"])
                if c["type"] == "computer_call":
                    out = outs[0]
                    assert out["output"]["image_url"].startswith("data:image/png;base64,")
                    checks = [
                        {"id": s["id"], "code": s["code"], "message": s["message"]}
                        for s in c["pending_safety_checks"]
                    ]
                    assert (out.get("acknowledged_safety_checks") or []) == checks
        assert approved["n"] == (1 if "safety" in path.name else 0)


def test_openai_flagged_call_not_run_is_never_acknowledged(agent_file: Path) -> None:
    """A person confirms the held act, but it comes back paused and then handed back, or
    stale. The Agents SDK attaches its acknowledgement to whatever `screenshot()` returns, so the
    adapter raises `not_run` and OpenAI is never sent the next request."""
    set_tracing_disabled(True)
    for refusal in ("paused", "control_revoked", "stale_observation"):
        fake = FakeSalsa()
        desktop_server(fake)
        sent = {"n": 0}

        def act(args: dict[str, Any], refusal: str = refusal, sent: dict[str, int] = sent) -> Any:
            sent["n"] += 1
            if sent["n"] == 1:
                raise ToolError({"code": "approval_required", "approval": {"id": "ap-1"}})
            if refusal == "stale_observation":
                raise ToolError(
                    {"code": refusal, "step": "0.8.0", "observation": observation()},
                    png(1365, 768),
                )
            raise ToolError({"code": refusal})

        fake.tools["act"] = act
        events = iter(["approval_decided", "lease_returned"])

        def wait(args: dict[str, Any], events: Any = events) -> Any:
            e = next(events)
            if e == "lease_returned":
                return ({"event": e, "step": "0.9.0", "observation": observation()}, png())
            return {"event": e}

        fake.tools["wait_event"] = wait
        desk = fake.salsa(agent_file).open_desktop("fake")
        vendor = Vendor(TRANSCRIPTS / "safety.json")
        client = AsyncOpenAI(
            api_key="replay",
            base_url="http://vendor.test/v1",
            max_retries=0,
            http_client=httpx.AsyncClient(transport=httpx.MockTransport(vendor.handler)),
        )
        agent = Agent(
            name="t",
            model=OpenAIResponsesModel(model="gpt-replay", openai_client=client),
            tools=[computer_tool(desk)],
        )
        with pytest.raises(SalsaError) as e:
            asyncio.run(Runner.run(agent, "Type salsa", max_turns=10))
        assert e.value.code == "not_run", refusal
        assert sent["n"] == 2  # held, then the confirmed call once
        assert len(vendor.sent) == 1, refusal  # no acknowledgement reached OpenAI


def test_openai_unflagged_call_not_run_returns_the_screen(
    agent_file: Path, fake: FakeSalsa
) -> None:
    """Without a check there is nothing to acknowledge: the model gets the screen now."""
    c = computer(fake, agent_file)
    fake.tools["act"] = lambda a: (_ for _ in ()).throw(
        ToolError(
            {"code": "stale_observation", "step": "0.8.0", "observation": observation()}, png()
        )
    )
    c.type("a")
    assert base64.b64decode(c.screenshot()) and c.last_outcome == "stale"


def test_openai_more_checks_than_an_act_holds_are_refused(
    agent_file: Path, fake: FakeSalsa
) -> None:
    """Salsa shows a person at most 8 checks on one act, so a ninth isn't
    acknowledged: it raises before anything is sent, and the next call starts clean."""
    c = computer(fake, agent_file)
    for i in range(8):
        assert c.on_safety_check(check(f"cu_sc_{i}", "x", "m")) is True
    with pytest.raises(SalsaError) as e:
        c.on_safety_check(check("cu_sc_8", "x", "m"))
    assert e.value.code == "invalid_request"
    assert not fake.tool_calls("act")
    c.type("a")
    c.screenshot()
    assert "model_safety" not in fake.tool_calls("act")[-1]


def test_openai_call_an_act_stopped_part_way_is_not_ran(
    agent_file: Path, fake: FakeSalsa, caplog: pytest.LogCaptureFixture
) -> None:
    """A call Salsa stopped part-way
    is `stopped`, never `ran`: the model gets the screen now, and the log says why; a flagged one
    raises `not_run`, so no acknowledgement reaches OpenAI for the key that didn't run."""
    c = computer(fake, agent_file)
    ran = fake.tools["act"]
    stop_acts(fake, 1)
    c.click(10, 10, "left")
    c.keypress(["ctrl", "Return"])
    with caplog.at_level("WARNING", logger="salsa_sdk"):
        assert base64.b64decode(c.screenshot())
    assert c.last_outcome == "stopped" and WHY_STOPPED in caplog.text
    fake.tools["act"] = ran
    stop_acts(fake, 1)
    assert c.on_safety_check(check("cu_sc_1", "x", "m")) is True
    c.click(10, 10, "left")
    c.keypress(["ctrl", "Return"])
    with pytest.raises(SalsaError) as e:
        c.screenshot()
    assert e.value.code == "not_run" and WHY_STOPPED in str(e.value)
    fake.tools["act"] = ran

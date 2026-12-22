"""OpenAI's computer use on a Salsa desktop, through the Agents SDK.

    from agents import Agent, Runner
    agent = Agent(name="desk", tools=[computer_tool(desk)], mcp_servers=[SalsaMCPServer(salsa)])
    Runner.run_sync(agent, task)

- **`SalsaComputer`**, an `agents.Computer` with no `environment` or `dimensions`, so the Agents
  SDK sends the GA `computer` tool. Its action methods append to the pending batch;
  `screenshot()`, which the SDK calls after each `computer_call`'s actions and for each
  `screenshot` action within one, sends the batch (`act_all`) and returns its screen. The Agents
  SDK never shows a `Computer` the call or its id.
- **Safety checks:** `on_safety_check` adds the check to the batch's `model_safety` and takes the
  call's `call_id`, so Salsa holds the act for a person's confirmation; confirmed, it runs and the
  Agents SDK sends the acknowledgement; declined, `screenshot()` raises `policy_denied`. A
  flagged call's `screenshot` actions send nothing: the whole call is held together. The Agents SDK
  attaches the acknowledgement to whatever `screenshot()` returns, so a flagged call Salsa didn't
  run in full (a stale screen, a person's take-over, or an act Salsa's policy stopped part-way)
  raises `not_run`, and a call with more
  checks than one act holds (8) raises `invalid_request` before anything is sent: OpenAI is never
  told a check was acknowledged for an action that didn't run, or that no person saw.
- **Images:** `screenshot()` returns the screen's base64, and the Agents SDK makes it a
  `data:image/png` URL itself, whatever the image is: a screen whose PNG is over 3 MiB (Salsa's
  most `max_bytes`) comes as a JPEG, and goes to OpenAI under PNG's name. The adapter can't name
  it otherwise, and needn't: the Responses API reads a JPEG so named (gpt-6.2-sol, December 2026).
  A message of your own names a screenshot's `mime_type`
  (`examples/openai_desktop.py`'s first screen does).
- **`SalsaMCPServer`**, an `agents.mcp.MCPServer` of the adapter's own, over the Python SDK's
  MCP client (MCP 2026-07-28 at `/mcp`, with the SDK's auth). It serves Salsa's shell and file
  tools (the desktop is the `Computer`'s), with a 60 s timeout per call. The Agents SDK's own
  `MCPServerStdio` reaches Salsa too, through `salsa mcp`: with Python `mcp` 2.x it
  opens with `server/discover` at 2026-07-28, and `salsa mcp` answers a 1.x client's
  `initialize` itself.
"""

from __future__ import annotations

import logging
from typing import TYPE_CHECKING, Any

from agents import Computer, ComputerTool
from agents.mcp import MCPServer
from mcp.types import CallToolResult, GetPromptResult, ListPromptsResult, Tool

from .._errors import SalsaError
from ..desktop import MAX_CHECK_CODE, MAX_CHECK_ID, MAX_CHECK_MESSAGE, MAX_CHECKS, Action, Desktop
from ..keys import chord, salsa_key
from . import call_id as clean_call_id
from . import field, held, notches

if TYPE_CHECKING:
    from .. import Salsa

log = logging.getLogger("salsa_sdk")

BUTTONS = {"left": "left", "right": "right", "wheel": "middle", "middle": "middle"}
MCP_TOOLS = (
    "session_open",
    "session_close",
    "shell_run",
    "shell_write",
    "fs_read",
    "fs_write",
    "wait_event",
)


class SalsaComputer(Computer):
    """An Agents SDK `Computer` on a Salsa `Desktop`, in the desktop's image pixels."""

    def __init__(self, desktop: Desktop) -> None:
        self.desktop = desktop
        self._pending: list[Action] = []
        self._checks: list[dict[str, Any]] = []
        self._call_id: str | None = None
        self._shots_left = 0
        """With a check pending: the `screenshot()` calls the Agents SDK has left for the call."""
        self.last_outcome = "none"
        """The last batch's: `ran`, `stale`, `lease_returned` or `stopped` (Salsa ran only its
        first actions: the window changed to one its policy holds or forbids the rest in; the
        model gets the screen now, and what it sends again is decided there)."""

    @property
    def environment(self) -> None:
        return None

    @property
    def dimensions(self) -> None:
        return None

    # -- the batch ------------------------------------------------------------------------------

    def _add(self, actions: list[Action], keys: list[str] | None = None) -> None:
        self._pending += held([salsa_key(k) for k in keys or []], actions)

    def on_safety_check(self, data: Any) -> bool:
        """The `ComputerTool`'s `on_safety_check`: the check joins the pending batch's
        `model_safety`, which holds it for a person's confirmation, and the call's id becomes its
        `call_id`. It acknowledges every check: Salsa runs the act only once a person confirmed.
        A ninth check on one call raises `invalid_request`: an act holds at most 8, and a check no
        person saw is never acknowledged."""
        check = data.safety_check
        if len(self._checks) >= MAX_CHECKS:
            self._pending, self._checks, self._call_id, self._shots_left = [], [], None, 0
            raise SalsaError(
                "invalid_request",
                f"the computer call has more than {MAX_CHECKS} safety checks, and Salsa shows a "
                f"person at most {MAX_CHECKS} in one confirmation: nothing of it ran",
            )
        code = field(check, "code")
        message = field(check, "message") or code or "safety check"
        entry: dict[str, Any] = {
            "id": str(field(check, "id"))[:MAX_CHECK_ID],
            "message": str(message)[:MAX_CHECK_MESSAGE],
        }
        if code:
            entry["code"] = str(code)[:MAX_CHECK_CODE]
        self._checks.append(entry)
        self._call_id = clean_call_id(field(data.tool_call, "call_id"))
        self._shots_left = screenshots(data.tool_call)
        return True

    def screenshot(self) -> str:
        """Sends the pending batch (`act_all`) and returns its screen (base64: a PNG, or a JPEG
        for a PNG over 3 MiB, which the Agents SDK names `image/png` all the same); with nothing
        pending, the screen now. With a check pending, a `screenshot` action inside the call sends
        nothing and returns the screen now (the Agents SDK keeps only the last), so the whole call
        is held together at its last `screenshot()`: no action of a flagged call runs
        unconfirmed."""
        if self._checks and self._shots_left > 1:
            self._shots_left -= 1
            return self.desktop.screenshot().b64()
        actions, checks, ident = self._pending, self._checks, self._call_id
        self._pending, self._checks, self._call_id, self._shots_left = [], [], None, 0
        if not actions and not checks:
            self.last_outcome = "ran"
            return self.desktop.screenshot().b64()
        # A check on a call with no action but a screenshot is held for confirmation too.
        outcome = self.desktop.act_all(
            actions, call_id=ident, model_safety=checks or None, screenshot=True
        )
        self.last_outcome = outcome.status
        if outcome.status != "ran" and checks:
            # The Agents SDK sends its acknowledgement with whatever this returns: end the run.
            ran = "none" if outcome.ran_actions == 0 else "only part"
            why = f": {outcome.stopped}" if outcome.stopped else ""
            raise SalsaError(
                "not_run",
                f"Salsa ran {ran} of the flagged computer call's actions ({outcome.status}{why}), "
                "so OpenAI isn't told its safety checks were acknowledged and the run ends: start "
                "a new run from the screen now",
            )
        if outcome.status != "ran":
            log.warning(
                "Salsa ran %s of the computer call's actions (%s%s): the model gets the screen now",
                "none" if outcome.ran_actions == 0 else "only part",
                outcome.status,
                f": {outcome.stopped}" if outcome.stopped else "",
            )
        shot = outcome.screenshot or self.desktop.screenshot()
        return shot.b64()

    # -- the actions ----------------------------------------------------------------------------

    def click(self, x: int, y: int, button: str, *, keys: list[str] | None = None) -> None:
        if button in ("back", "forward"):
            raise SalsaError("invalid_request", "Salsa has no back or forward button")
        b = BUTTONS.get(button)
        if b is None:
            raise SalsaError("invalid_request", f"Salsa has no {button!r} button")
        self._add([{"type": "click", "x": x, "y": y, "button": b}], keys)

    def double_click(self, x: int, y: int, *, keys: list[str] | None = None) -> None:
        self._add([{"type": "click", "x": x, "y": y, "button": "left", "count": 2}], keys)

    def scroll(
        self, x: int, y: int, scroll_x: int, scroll_y: int, *, keys: list[str] | None = None
    ) -> None:
        dx, dy = notches(scroll_x), notches(scroll_y)
        if dx or dy:
            self._add([{"type": "scroll", "x": x, "y": y, "dx": dx, "dy": dy}], keys)

    def type(self, text: str) -> None:
        if text:
            self._add([{"type": "type", "text": text}])

    def wait(self) -> None:
        self._add([{"type": "wait", "ms": 1000}])

    def move(self, x: int, y: int, *, keys: list[str] | None = None) -> None:
        self._add([{"type": "move", "x": x, "y": y}], keys)

    def keypress(self, keys: list[str]) -> None:
        self._add([{"type": "key", "keys": chord(keys)}])

    def drag(self, path: list[tuple[int, int]], *, keys: list[str] | None = None) -> None:
        self._add([{"type": "drag", "path": [{"x": x, "y": y} for x, y in path]}], keys)


def screenshots(tool_call: Any) -> int:
    """How many times the Agents SDK calls `screenshot()` for `tool_call`: once for each
    `screenshot` action, and once more after the last action unless it was one."""
    actions = field(tool_call, "actions")
    if not actions:
        single = field(tool_call, "action")
        actions = [] if single is None else [single]
    types = [field(a, "type") for a in actions]
    return types.count("screenshot") + (0 if types and types[-1] == "screenshot" else 1)


def computer_tool(desktop: Desktop) -> ComputerTool[SalsaComputer]:
    """An Agents SDK `ComputerTool` on `desktop`, its safety checks held for a person."""
    computer = SalsaComputer(desktop)
    return ComputerTool(computer=computer, on_safety_check=computer.on_safety_check)


class SalsaMCPServer(MCPServer):
    """Salsa's shell and file tools as an Agents SDK MCP server, named `salsa`."""

    def __init__(self, salsa: Salsa, *, timeout_s: float = 60.0) -> None:
        super().__init__(use_structured_content=False)
        self.salsa = salsa
        self.timeout_s = timeout_s
        self._tools: list[Tool] | None = None

    @property
    def name(self) -> str:
        return "salsa"

    async def connect(self) -> None:
        self.salsa.mcp.discover()

    async def cleanup(self) -> None:
        return None

    async def list_tools(self, run_context: Any = None, agent: Any = None) -> list[Tool]:
        if self._tools is None:
            listed = {t.get("name"): t for t in self.salsa.mcp.list_tools()}
            self._tools = [Tool.model_validate(listed[n]) for n in MCP_TOOLS if n in listed]
        return list(self._tools)

    @property
    def cached_tools(self) -> list[Tool] | None:
        return self._tools

    async def call_tool(
        self, tool_name: str, arguments: dict[str, Any] | None, meta: dict[str, Any] | None = None
    ) -> CallToolResult:
        """The call's `content` and `isError`: Salsa's tool errors are results, for the model."""
        if tool_name not in MCP_TOOLS:
            return CallToolResult.model_validate(
                {
                    "content": [{"type": "text", "text": f"Salsa's MCP server has no {tool_name}"}],
                    "isError": True,
                }
            )
        result = self.salsa.mcp.call_raw(tool_name, arguments or {}, timeout_s=self.timeout_s)
        return CallToolResult.model_validate(
            {"content": result.get("content") or [], "isError": bool(result.get("isError"))}
        )

    async def list_prompts(self) -> ListPromptsResult:
        return ListPromptsResult(prompts=[])

    async def get_prompt(
        self, name: str, arguments: dict[str, Any] | None = None
    ) -> GetPromptResult:
        raise SalsaError("invalid_request", "Salsa's MCP server has no prompts")

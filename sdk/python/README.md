# salsa-sdk: Salsa from Python

`salsa-sdk` (module `salsa_sdk`) lets your own Python code give a task to an agent that a
[Salsa](https://github.com/merameclabs/salsa) server runs on one of its computers, answer it, and
collect its result:

```python
from salsa_sdk import Salsa

with Salsa() as salsa:
    run = salsa.start_run("Which version of Firefox is installed here?", target="desk-1")
    print(run.result(on_question=input))
```

It also lets your code be the agent: run jobs and read and write files over Salsa's REST API, call
its MCP tools, and drive a desktop with a vendor's computer-use model (Anthropic's, OpenAI's or
Google's) while the person who directs the agent watches it in Salsa's page, confirms what the
model flags, and can pause it, take over and hand it back. And it is what a web application's
backend uses to put a Salsa session in its own page (`salsa.ticket`).

## Install

**It isn't on PyPI.** Install it in a virtual environment (`python3 -m venv .venv`, then
`. .venv/bin/activate`) from a clone of Salsa's repository: `pip install ./sdk/python`, or with
the extra for the vendor you use, `pip install "./sdk/python[anthropic]"` (`[openai]`,
`[gemini]`).

<!-- unpublished-note -->
> [!NOTE]
> Salsa's container image, release and packages are not published yet, so the commands here that
> pull `merameclabs/salsa`, download a release or install a published package don't work today.
> What works today is a build from source, in a clone of the repository:
> `nix develop -c just demo-local` runs Salsa on this machine with three targets, and
> `nix develop -c just release` builds the binary.

A release of Salsa carries it as a wheel. Once one is published, install the one made with your
server from its page:

```sh
v=$(curl -s https://salsa.home.example:8443/version | jq -r .version)   # your server's: 0.2.0-dev.25
wheel=https://github.com/merameclabs/salsa/releases/download/v$v/salsa_sdk-${v/-dev./.dev}-py3-none-any.whl
pip install "salsa-sdk @ $wheel"               # REST, MCP and Desktop
pip install "salsa-sdk[anthropic] @ $wheel"    # + ClaudeComputer
pip install "salsa-sdk[openai] @ $wheel"       # + SalsaComputer, computer_tool, SalsaMCPServer
pip install "salsa-sdk[gemini] @ $wheel"       # + GeminiComputer
```

The wheel has its release's version, `salsa_sdk.__version__` (0.2.0.dev25 for the release 0.2.0-dev.25),
and the first line asks your server for its own, so the SDK is the one made with it. Once the server is
updated, the same lines move you to its new one. The release's page lists the files, and `SHA256SUMS`
has their digests. An install from the repository is the same code, with the tree's own version
(0.1.0) in place of a release's.

It needs Python 3.10 or later, `httpx` and `cryptography`. The adapters were tested with
`anthropic` 1.8, `openai-agents` 0.20 (with `openai` 2.53) and `google-genai` 2.28. The extras
take ranges from those versions (`openai` from 2.45) to below the next major version
(`openai-agents` below 0.21).

## The agent file

`Salsa()` signs in as a principal named by an agent file, the way `salsa exec` does: JSON with
exactly `url` (`https://HOST[:PORT]`, or `http://` for a server on this machine), `principal`,
`key_file` (a P-256 PKCS#8 PEM key that only its owner can read, mode 0600) and an optional
`ca_file` (the only certificates trusted when given). Relative paths are the
file's. It is found in this order:

1. the `agent_file` argument;
2. `$SALSA_AGENT_FILE`;
3. `dev-agent.json` in the `state_dir` argument;
4. `dev-agent.json` in `$SALSA_STATE_DIR`;
5. `dev-agent.json` in `$XDG_STATE_HOME/salsa`;
6. `dev-agent.json` in `~/.local/state/salsa`.

An admin makes one in the app: **Agents**, then **Add a service principal**, downloads the key and
its agent file. Give the principal a role that opens the target and, for `start_run`, one that may
use an LLM provider. (`docs/homelab.md`, step 7, does the same from a shell.) `salsa serve --dev`
writes `dev-agent.json`, the page's own dev agent, at each start. A missing or bad file raises
`SalsaError("agent_file", …)` naming the file and the problem. `url=` overrides the file's URL.

Every request carries an access token and a fresh DPoP proof. Tokens are renewed a minute before
they expire, and the key is read again for each one, so a restarted `--dev` server is no problem.
The key, the tokens and the proofs never appear in a log record, an exception or a `repr`.

## `Run`: a task for an agent

`salsa.start_run(task, target=…)` gives a task to an agent on the server, which works whatever
becomes of your program. `target` is a target's name, or a list of them; `provider` names the LLM
provider when you may use more than one; `skill` and `inputs` run a skill. `salsa.run(id)` finds a
run again by its `run.id`.

- **`run.result(…)`** waits for the end and returns what the agent says it did.
  `on_question(text)` returns your reply when the agent speaks to you and waits, or None to take
  what it said as the result: a task it can answer in words alone ends so. `on_confirmation(text)`
  returns whether an action the policy holds may run, once; `text` is all that it does. `on_event(event)` hears each event.
  `timeout_s` limits the wait, not the run.
- **When it doesn't end in a result,** it raises `SalsaError`: `run_failed`, `run_stopped`,
  `run_budget` or `run_killed`, with why. With no handler for what the agent waits for, it raises
  `needs_reply` or `needs_decision`, with the words; after `timeout_s`, `timeout`. The run goes
  on after these three: answer it, and call `result` again.
- **`run.events()`** yields each event (`kind`, `text`, `detail`) as it happens, until the end, for
  a loop of your own. `run.state`, `run.question` and `run.info` are the run as last read.
- **`run.reply(text)`** answers it, or directs it at any time; **`confirm(shown)`** and
  **`decline(shown)`** decide the held action you were shown, given its `confirmation` event or its
  id (`needs_decision`'s `data["waiting"]`), and never another one that waits by then; **`done()`** takes what it said as the result; **`stop()`** stops it;
  **`wake()`** ends its sleep.

- **`run.info["sessions"]`** lists each session it opened, with its `recording`, an id for
  `salsa.api.recording_get`, `recording_cast` (a terminal's, as an asciicast) and `recording_records`.

A program that goes on with other work is told when a run needs a person, and when it ended, by a
request to an address of its own: `read_webhook(body, headers, secret)` checks that Salsa sent it
([how](../../docs/guides/agents.md#being-told-when-a-run-needs-a-person-or-ended);
`examples/webhook.py`).

A dropped connection, a restarting server or a rate limit is waited out, for up to five minutes.
`examples/task.py` asks you the agent's questions on the terminal.

## `Salsa`

```python
from salsa_sdk import Salsa, SalsaError

with Salsa() as salsa:
    opened = salsa.api.session_open({"target": "dev-ssh", "open_key": "build"})
    job = salsa.api.shell_run(opened["handle"], {"cmd": "make test"})
    print(job["status"], job["head"], salsa.api.last_resumed)
```

- **`salsa.api`** is the REST client, generated from `api/openapi.json`: a method per operation
  (`session_open`, `shell_run`, `fs_read`, `target_register`, …) taking path parameters and a
  `body` typed by the document's schemas, and returning the response's JSON.
  **`api.last_resumed`** is true when the last answer carried `Salsa-Resumed: true`: the session
  had idled out and was reconnected, and this is the first success since (an MCP result says it
  as `resumed`).
- **A person and the lease, over REST.** When a person pauses the session or takes it over, its
  calls raise `SalsaError` with `code` `paused` or `control_revoked` (`retryable`).
  `api.wait_event(handle, {})` waits for the hand-back, up to 25 s a call: loop until its
  `event` is `lease_returned`, then read `human_activity` (what they did, as counts) and, on a
  desktop, `observation` (the screen now). `api.request_human(handle, {"kind": "login",
  "reason": "Sign in to the bank"})` asks a person to take over (kinds `login`, `2fa`,
  `captcha`, `approval`, `other`): it pauses the session and returns at once; wait for it the
  same way. They are MCP's `wait_event` with only the handle and `request_human`.

```python
salsa.api.request_human(handle, {"kind": "2fa", "reason": "Enter the code sent to your phone"})
while (back := salsa.api.wait_event(handle, {}))["event"] != "lease_returned":
    pass
print(back["human_activity"], back["request"])  # who came, and the request's state: done
```
- **Pointing for the person.** `api.annotate(handle, {"marks": [...]})` draws marks over a
  desktop for whoever watches it (MCP's `annotate`): `point` (`at`), `box` or `circle` (`rect`),
  or `note` (`at`, `text`), each with an optional `label`, in `space` as `act`'s. They are drawn
  on the watchers' views, never on the desktop, and need no lease, so they work while a person
  holds the session. `{"clear": True}` removes them; each lasts `ttl_ms` (30 s by default).

```python
salsa.api.annotate(
    handle,
    {
        "marks": [
            {
                "type": "circle",
                "rect": {"x": 600, "y": 360, "width": 160, "height": 48},
                "label": "Sign in",
            },
            {"type": "note", "at": {"x": 780, "y": 370}, "text": "Type your code here"},
        ]
    },
)
```
- **`salsa.mcp`** calls Salsa's MCP tools: `salsa.mcp.call("shell_run", {...})` returns a
  `ToolResult` (`structured`, `text`, `png`, `resumed`); `salsa.mcp.list_tools()` lists them.
- **`salsa.open_desktop(target, …)`** opens a desktop session (below).
- **`salsa.ticket(request, user=…, targets=…, watch=…, take_over=…)`** is the ticket a page of
  yours asks for, to show a session
  ([the embedder's guide](../../docs/guides/embedding.md#quick-start)).
- **`salsa.http_seconds`** is the time spent inside HTTP requests to the server.

Every failure is a `SalsaError` with `code` (the server's, such as `policy_denied`; `protocol`
for a JSON-RPC error; `unreachable` for the network; `agent_file`), `message`, `status`,
`retryable`, `retry_after` (from `Retry-After`), `data` (an MCP tool error's `structuredContent`)
and `png` (its image). `str(e)` is `CODE: MESSAGE`.

## `Desktop`

```python
desk = salsa.open_desktop("dev-vnc", image=(1366, 768))
shot = desk.screenshot()  # .png (the bytes), .mime_type, .width, .height, .cursor
outcome = desk.act(
    [{"type": "click", "x": 683, "y": 384}, {"type": "type", "text": "hi"}], call_id="my-1"
)
print(outcome.status)  # ran | stale | lease_returned | stopped
desk.close()
```

A screenshot's `png` is its bytes and `mime_type` their type: `image/png`, or `image/jpeg` when the
PNG is over the observation's `max_bytes` (a busy screen: photos, a video;
`desk.screenshot(max_bytes=…)` caps one yourself, 16,384 to 3,145,728 bytes). The adapters send
each image under its type; OpenAI's Agents SDK makes a computer screenshot's data URL itself, and
names it `image/png` whatever it is. OpenAI's Responses API reads a JPEG under that name (a
`data:image/png;base64,…` JPEG on gpt-6.2-sol answered 200 and named what it showed, December 2026),
so `computer_tool` needs no loop of its own for a busy screen.

A `Desktop` speaks MCP, whose `act` has what an agent loop needs:

- **The step.** Each act carries the newest result's `step`. If the screen changed under it since
  the agent last looked, nothing runs: `status` is `stale`, with the new screen.
- **`call_id`** lets an intentional repeat (`Tab`, `Tab`) through Salsa's de-duplication.
- **Confirmations.** An act Salsa's policy holds, or one carrying a model's safety checks
  (`model_safety=[{"id", "code", "message"}]`), waits for a person: `on_approval(approval)` is
  called (by default, a line on stderr with the approval's URL), the person confirms or declines
  in the page's **Confirmations** box, and the same call is sent once more. Confirmed, it runs;
  declined, it raises `SalsaError` with code `policy_denied`. Only someone who can confirm for the
  principal can: `--dev`'s page confirms for its dev agent; a service principal's flagged acts
  wait for an approver (a person with an approver's or an admin's role), since it acts for no one.
- **The lease.** When the person pauses the session or takes it over (`paused`,
  `control_revoked`), `on_lease_wait(details)` is called once and the act waits, up to
  `lease_wait_s` (an hour), until they hand it back. Nothing of the act ran; `status` is
  `lease_returned`, with the screen then and the person's `human_activity`. The act isn't sent
  again: the screen changed, so the model looks again.
- **A stop part-way.** Where an act's window may have changed (after a click, a key or a wait),
  Salsa decides the rest again in the window then. When its policy holds or forbids the rest
  there, the act ends: `status` is `stopped`, `stopped` says why, `ran_actions` counts the actions
  that ran, with the screen now. Send what didn't run again, and that act is held for a person
  (or refused) as any is.

`desk.act_all(actions, …)` splits a list longer than one act takes (32 actions, 25 s of waits) into
consecutive acts, `call_id` suffixed `.0`, `.1`, …. Salsa releases what an act holds at its end, so
no act ends between a `key_down` or `down` and its release, nor inside a `type` it had to cut;
when what is held can't fit one act, it raises `invalid_request` and sends nothing. The first act
that doesn't run, or that Salsa stopped part-way, ends the list: its outcome's `ran_actions` (or
the `SalsaError`'s) counts the actions that ran in full. Coordinates are in the screenshots' pixels
(`space="image"`), `norm1000` (0–999 on each axis), or the desktop's own pixels
(`space="screen"`).

## The adapters

Each is a thin translation between a vendor's computer-use tool and `Desktop`, and none tells the
model that an action ran when it didn't. The full loops are in `examples/`: `claude_desktop.py`,
`openai_desktop.py` and `gemini_desktop.py`.

- **Claude and Gemini** send a model turn's calls as one act (`act_all`, so a long turn may be
  several), with the first call's id as its `call_id`, and answer every call exactly once, in
  order. A stale screen or a take-over answers each call "Not run", with the screen now, and an
  act Salsa stopped part-way answers the calls it didn't run "Not run" with its `stopped`; if a
  turn stopped after some of its actions ran, the calls that ran say so and the one it stopped
  inside says how much of it ran. A Claude turn of only `screenshot`, `zoom` or
  `cursor_position` needs no act.
- **OpenAI**'s `computer_call` is answered with a screenshot alone, which has no room to say an
  action didn't run. Its actions go as one act (`act_all`) at the call's end, or at each
  `screenshot` action within it, with no `call_id` (the Agents SDK gives a `Computer` no id), so
  Salsa's de-duplication by step and arguments applies. After a stale screen, a take-over or a
  stop part-way the model gets the screen now, and the `salsa_sdk` logger warns what didn't run
  (with the stop's why). A call flagged
  with safety checks is held whole, whatever its `screenshot` actions, as one act carrying the
  call's id (as several, `ID.0`, `ID.1`, …, each held, when it is over one act's limits); if it
  then doesn't run in full, the run ends with `SalsaError("not_run")` rather than acknowledge the
  checks to OpenAI. A call with more than 8 checks, more than a person is shown at once, raises
  `invalid_request` unsent.

### Anthropic: `ClaudeComputer`

The computer toolset (`computer_toolset_20260801`, on the Claude API and Google Cloud) and the
older `computer_20251124` tool (`tool="computer_20251124"`, for Bedrock, Claude Platform on AWS and
Foundry). Old screenshots are cleared by the API (`context_management`, which `params()` adds),
never pruned from your history: models with preserved thinking need the history intact. Images
stay within 2,000 px a side. `run` returns the next user message's content: a result per call,
and the screen after them when the last is an error, since the API takes text alone in an errored
result. Results of tools of your own go before that image.

```python
import anthropic
from salsa_sdk import Salsa
from salsa_sdk.adapters.anthropic import ClaudeComputer

salsa = Salsa()
desk = salsa.open_desktop("dev-vnc")
cc = ClaudeComputer(desk)
client = anthropic.Anthropic()
messages = [
    {
        "role": "user",
        "content": [{"type": "text", "text": "Open a terminal"}, cc.first_screenshot()],
    }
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
desk.close()
```

### OpenAI: `computer_tool` and `SalsaMCPServer`

An Agents SDK `Computer` (`SalsaComputer`, through `computer_tool`), whose safety checks wait for
the person's confirmation; and Salsa's shell and file tools through `SalsaMCPServer`, an MCP
server of the adapter's own with a 60 s timeout, over the SDK's own sign-in (the Agents SDK's
`MCPServerStdio` reaches Salsa too, through `salsa mcp`).

```python
import asyncio
from agents import Agent, Runner
from salsa_sdk import Salsa
from salsa_sdk.adapters.openai import SalsaMCPServer, computer_tool


async def main() -> None:
    salsa = Salsa()
    desk = salsa.open_desktop("dev-vnc")
    server = SalsaMCPServer(salsa)
    await server.connect()
    agent = Agent(
        name="desk", model="computer-use-model", tools=[computer_tool(desk)], mcp_servers=[server]
    )
    result = await Runner.run(agent, "Open a terminal and run uname -a")
    print(result.final_output)
    desk.close()


asyncio.run(main())
```

### Gemini: `GeminiComputer`

The Interactions API's `computer_use` tool in its desktop environment, whose 0–999 grid is Salsa's
`norm1000`. A call marked `require_confirmation` waits for the person; once it ran, its result
says `"safety_acknowledgement": true`.

```python
from google import genai
from salsa_sdk import Salsa
from salsa_sdk.adapters.gemini import GeminiComputer

salsa = Salsa()
desk = salsa.open_desktop("dev-vnc")
gc = GeminiComputer(desk)
client = genai.Client()
request = {
    "model": "gemini-4-hydrogen",
    "tools": [gc.tool()],
    "input": gc.first_input("Open a terminal"),
}
while True:
    interaction = client.interactions.create(**request)
    results = gc.run(interaction.steps)
    if not results:
        break
    request.update(input=results, previous_interaction_id=interaction.id)
desk.close()
```

## Developing

- `just sdk-gen` regenerates `src/salsa_sdk/api.py` from `api/openapi.json` (`gen.py`; with
  `--check` it only compares).
- `just sdk-test` runs that check, `ruff`, `mypy` (strict) and `pytest`.

**The adapters' contract tests.** `tests/transcripts/{anthropic,openai,gemini}/` hold vendor transcripts, which the tests replay
through each vendor's own SDK against a scripted Salsa: the SDK must parse every response and
send every result the adapter makes. Until real ones are recorded, they are built from the
vendors' published examples: their `source` starts `docs:`, with the page's URL, or for OpenAI
the SDK versions whose types they follow. To record one against a real vendor, run the fake
vendor as a recorder in front of it, wait for its port file, and point an example at it:

```sh
V=checks/48-vendor-computer-use-adapters-and
python3 -I $V/vendor.py record --upstream https://api.anthropic.com \
    --out sdk/python/tests/transcripts/anthropic/recorded-xterm.json --port-file /tmp/a.port &
until [ -s /tmp/a.port ]; do sleep 0.1; done
python3 sdk/python/examples/claude_desktop.py --target dev-vnc \
    --vendor-url http://127.0.0.1:$(cat /tmp/a.port) 'Type echo hello in the terminal'
```

The recorder keeps no API key, and replaces every screenshot in a request with its size and hash.

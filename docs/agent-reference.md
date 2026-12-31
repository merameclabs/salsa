# Agents: hosts, policy and limits

The reference for the person who connects an AI agent to Salsa and decides what it may do: which
MCP hosts connect and how, hosted clients and connector tokens, how an agent sees and drives a
desktop, the rules of watching and taking over, the policy language, confirmations, the kill
switch and the budgets. To get a first agent working, start with
[Directing agents](guides/agents.md); it links here for the detail.

Every parameter of every tool is in [`api/mcp-tools.json`](../api/mcp-tools.json), which is also
what `tools/list` answers. This page says how the tools behave.

## Agent hosts

An agent reaches Salsa in one of two ways:

- **`salsa mcp`**, on stdin and stdout, for a host that starts its MCP servers as processes. It
  acts as the service principal of its agent file (`--agent-file FILE`, or `$SALSA_AGENT_FILE`),
  or, beside `salsa serve --dev`, as the dev agent (no agent file; `--state-dir DIR` if the state
  directory isn't the default). It speaks MCP 2026-07-28. A host that opens with `initialize`
  (MCP 2025-11-25 or 2025-06-18: VS Code, Cursor, the MCP TypeScript SDK, Python `mcp` 1.x) gets
  that protocol instead, and is asked to confirm a held call with `elicitation/create`.
- **`https://NAME/mcp`**, over HTTP, for hosted hosts, in login mode. A client signs in with
  OAuth ([Hosted MCP clients](#hosted-mcp-clients)) or sends a
  [connector token](#connector-tokens). A client of MCP 2025-11-25 or 2025-06-18 with
  a bearer token gets the tools alone: no live view, and a held call answers `approval_required`.

The tools are `session_open`, `session_close`, `shell_run`, `shell_write`, `fs_read`, `fs_write`,
`wait_event`, `observe`, `act`, `request_human` and `annotate`. A host that declares MCP Apps also
gets the [live view](#live-views-in-mcp-hosts). An agent with a shell of its own can use
`salsa exec` instead of MCP: `salsa agent-guide` prints the instructions to give it.

### Setting each host up

| Host | How |
|---|---|
| Claude Code, local | `claude mcp add salsa -- /path/to/salsa mcp --agent-file /path/to/agent.json`, or the same command and arguments in a project's `.mcp.json` under `mcpServers` |
| Claude Code, hosted | `claude mcp add --transport http salsa https://NAME/mcp`, then `/mcp` and Authenticate |
| Claude Desktop | A local server in `claude_desktop_config.json`, shaped as Claude Code's `.mcp.json`; or the claude.ai connector, which it shares |
| claude.ai | A custom connector with the URL `https://NAME/mcp` |
| VS Code | A workspace's `.vscode/mcp.json`: `{"servers": {"salsa": {"type": "stdio", "command": "/path/to/salsa", "args": ["mcp", "--agent-file", "/path/to/agent.json"]}}}` |
| Cursor | `~/.cursor/mcp.json`: `{"mcpServers": {"salsa": {"command": "/path/to/salsa", "args": ["mcp", "--agent-file", "/path/to/agent.json"]}}}` |
| Codex | `codex mcp add salsa -- /path/to/salsa mcp --agent-file /path/to/agent.json` |
| OpenAI Agents SDK | `MCPServerStdio(params={"command": "/path/to/salsa", "args": ["mcp", "--agent-file", "/path/to/agent.json"]}, client_session_timeout_seconds=60)`; for desktops, the [Python SDK](../sdk/python/README.md) |
| Anthropic MCP connector (the Messages API's `mcp_servers`) | A [connector token](#connector-tokens): shell and file tools only |

`salsa mcp --help` prints the same snippets. [Connecting Claude Code](guides/agents.md#connecting-claude-code)
walks through the first one.

### Waits

A call waits at most 25 s (`shell_run`'s `yield_ms`, `wait_event`, a desktop's settle). Past
that the result says `status=running`, and the agent continues with `wait_event`: it never runs
the command again. A host whose own tool-call timeout is shorter needs a lower cap, set by the
name the client reports (`clientInfo.name`) in the config file, in either mode:

```toml
[[mcp.client]]
name = "mcp"
max_wait_ms = 20000    # 1000 to 25000
```

One cap is built in: a client named `mcp` (the Python `mcp` package's default, which the OpenAI
Agents SDK's `MCPServerStdio` sends) waits at most 4,000 ms. The name is the host's own report,
so a cap is a courtesy to it and never a security decision.

**A program that reads `structuredContent`** asks for it: `salsa mcp --structured`, the request
header `Salsa-Structured-Content: true`, or `"salsa/structuredContent": true` in the request's
`_meta`. Leave it out for a model, which reads the text and the picture.

### Tested hosts

Read the Evidence column: several rows were run with the host's own MCP client and a scripted
model, not with the vendor's model, and some weren't run. The runs count ten tools: `annotate`
is newer than they are.

| Host | Protocol | Path | Tools | Images | Status | Evidence |
|---|---|---|---|---|---|---|
| Claude Code (local) | 2026-07-28 | salsa mcp (stdio) | all | yes | pass | Claude Code 2.1.308 itself (nixpkgs'), driven by a scripted model; not yet run with its real model |
| claude.ai and Claude Desktop (remote connector) | 2026-07-28 | /mcp (HTTP, OAuth) | all | yes | not_run | not yet run on these scenarios (an earlier run on the hosted path passed: CIMD sign-in, a shell call, a refresh after 17½ minutes) |
| ChatGPT (developer-mode connectors) | unverified | /mcp (HTTP, OAuth) | shell and files first | no | not_run | not yet run |
| VS Code | 2025-11-25 | salsa mcp (stdio), its 2025-11-25 front | all | yes | pass | VS Code 1.142.0's handshake through the front (initialize from "Visual Studio Code" 1.142.0, 10 tools), and the MCP TypeScript SDK 1.32.2's client for every scenario; not yet run with Copilot |
| Cursor | 2025-11-25 | salsa mcp (stdio), its 2025-11-25 front | all | yes | not_run | not yet run in Cursor itself (its MCP client is the TypeScript SDK's: the VS Code row) |
| OpenAI Agents SDK | 2026-07-28 | salsa mcp (stdio), MCPServerStdio | all | yes | pass | openai-agents 0.20.0's MCPServerStdio with Python mcp 2.2.0; not yet run with a real OpenAI model |
| Anthropic MCP connector (API-side) | 2026-07-28 | /mcp (HTTP, connector token) | shell and files | no | not_run | not yet run on these scenarios (an earlier run passed over 2026-07-28: a shell call; fs_write not offered; the next request refused after Revoke) |
| OpenAI hosted MCP (API-side) | 2025-11-25 calls | /mcp (HTTP, connector token) | none | no | not_served | an earlier run: it lists tools over 2026-07-28 but calls them over 2025-11-25 (initialize, then the HTTP+SSE GET) |

Since those runs, `/mcp` also answers MCP 2025-11-25 and 2025-06-18 clients that send a bearer
token. ChatGPT's connectors and OpenAI's hosted MCP have not been tried against it.

## Hosted MCP clients

In login mode Salsa is an OAuth authorization server for MCP hosts: an app signs in at
`https://NAME/mcp` as the person who consents, and uses Salsa's tools as that person. `NAME` must
be reachable by the host over HTTPS with a certificate the host trusts: for claude.ai, a public
name with a public CA's certificate (`[tls]`, [Setting it up](homelab.md#setting-it-up)).

- **claude.ai:** add a custom connector with the URL `https://NAME/mcp`. Connect opens Salsa's
  consent page, where you sign in and **Allow**. Anthropic's servers, not your browser, make the
  token requests and every `/mcp` call, so a firewall that admits only your own address must
  also admit [Anthropic's outbound addresses](https://platform.claude.com/docs/en/api/ip-addresses).
- **Claude Code:** `claude mcp add --transport http salsa https://NAME/mcp`, then `/mcp` and
  Authenticate. It opens the consent page in your browser and finishes on `localhost`. With a
  private CA, start it with `NODE_EXTRA_CA_CERTS=CA.pem`, or it never connects.

**How an app is known.** A host such as claude.ai or Claude Code names itself by a Client ID
Metadata Document (CIMD): an `https` URL whose JSON gives its name and where it returns. Salsa
fetches it when a signed-in person opens the app's request. It must be served from a public
address: Salsa refuses to fetch one from a private, loopback or other special-use address, and
the consent page then says `invalid_client`. There is no dynamic client registration. An admin
registers an app that has no CIMD:

```sh
salsa client add NAME --redirect-uri URI [--redirect-uri URI]... [--display-name TEXT]
salsa client list [--json]
salsa client remove CLIENT_ID
```

`NAME` is the app's `client_id`. A redirect URI is `https`, or `http` on `localhost`,
`127.0.0.1` or `[::1]`. `remove` takes a name or a CIMD URL and revokes every grant the app had.

**Consent.** The consent page shows the app's name and `client_id`, where its identity comes
from (the CIMD URL's host, or `Registered by your administrator`), where it returns, and your
targets, each with a box. Uncheck a target and the app can't use it; allowing again with every
box checked widens it back. An app that returns to `localhost` carries a warning, since any
program on your computer can claim to be it, and is asked about every time; an app that returns
to an `https` URL is remembered.

**What an app may do.** It acts as `mc-…/for:u-…`, the app for the person: that person's
targets, read at every request, less the ones they unchecked. Losing a role takes the target
away from every app at the next request. It never runs a job with `sudo_secret_ref` and never
uses `type_secret` (the tool error `forbidden`). Its sessions belong to that pair of app and
person: no other app, person or principal can drive them.

**Tokens.** An access token lasts 10 minutes and is good only at `/mcp`, never at `/api/v1`. The
refresh token rotates at each use and lasts 30 days; one used twice revokes the consent, and the
app has to be allowed again. A restart of Salsa ends no token.

**Revoking.** **Your agents** (`/app/me/agents`) lists your **Connected apps**, since when and
when each was last used. **Revoke** ends the app's tokens at their next request and closes its
open sessions; jobs it started keep running. The audit log has `consent.granted` and
`consent.revoked`, and `client.added` and `client.removed`.

**`[oauth]`**, optional, login mode only:

```toml
[oauth]
cimd = true              # false: only apps added with salsa client add
ca_file = "cimd-ca.pem"  # PEM certificates trusted for CIMD fetches, besides the public CAs
```

### Connector tokens

An API-side connector calls `/mcp` from the vendor's servers with a static token and can't sign
in as you: the Anthropic MCP connector (the Messages API's `mcp_servers`) is one. For these,
create a narrow connector token in the app.

- **Creating one:** in Your agents, under Connected apps, **New connector token**: a name, the
  tools it may call (`shell_run`, `shell_write`, `fs_read`, `fs_write`, `wait_event`;
  `session_open` and `session_close` always), up to 32 of your targets, and a lifetime of one
  hour, eight hours or one day. The token, `salsa_ct_…`, is shown once. You may hold 50 unexpired
  tokens.
- **What it may do:** it works only at `https://NAME/mcp`. It acts as `ct-…/for:u-…`: your
  rights on its targets, and only its tools. Another tool is `forbidden`, a target outside its
  list is `not_found`. It has no desktop tools, no `sudo_secret_ref` and no live view.
- **Revoking:** the token's **Revoke** ends it at its next request and closes its open sessions.
  Salsa stores only the token's SHA-256. The audit log has `connector_token.created` and
  `connector_token.revoked`.

In a Messages API request, with the MCP connector's beta header that Anthropic's documentation
names:

```json
"mcp_servers": [{"type": "url", "url": "https://NAME/mcp", "name": "salsa",
                 "authorization_token": "salsa_ct_…"}]
```

The vendor calls from its own network, so `NAME` must be reachable from the internet over HTTPS
with a public CA's certificate.

## Agents on desktops

An agent sees and drives a `vnc` or `rdp` desktop with `session_open`, `observe` and `act`.
[`api/mcp-tools.json`](../api/mcp-tools.json) has every parameter; these are the rules a person
setting agents up should know.

- **Pictures.** `session_open`'s `image: {width, height}` (each 200 to 2000; 1366 × 768 by
  default) is the largest picture the session returns. The screen is scaled down into it, never
  up. Coordinates are that picture's pixels unless the call says `space: "screen"` or
  `"norm1000"` (0 to 999 on each axis).
- **Settling.** An `act` answers with the screen once it has changed and then stood still for
  300 ms, or after 2 s whatever it shows (`settle.settled: false`). `settle` changes both; a
  slow application needs a longer `quiet_ms` or `timeout_ms`.
- **Stale screens.** Over MCP, the first act after the agent last saw the screen runs only if
  the screen under the points it names is as the agent saw it. Otherwise nothing runs, and the
  call fails with `stale_observation` and the new screen. REST acts aren't checked.
- **Idle sessions suspend.** An agent session, desktop or terminal, with no call for
  `idle_ttl_ms` (10 minutes by default) while no one watches it drops its connection to the
  target and keeps its handle and its jobs, which go on running. So does a session whose
  connection is lost. The next call reconnects it and says `resumed=true` (REST: the header
  `Salsa-Resumed: true`). A session suspended for a day ends. The Inbox says which it was:
  `Suspended after idling` or `Suspended: its connection to the target was lost`.
- **The agent has no clipboard.** A person who takes the session over has one
  ([Watching and taking over](#watching-and-taking-over)).
- **The policy** decides `observe` as the action `observe`, and `act` as `keyboard` when it
  presses a key or types, else as `pointer`, with the act's summary (such as
  `click 960,540 left x1; type "ls\n"`, in screen pixels) as `context.command`.
- **Your own agent loop.** The [Python SDK](../sdk/python/README.md) points a loop written on
  Anthropic's, OpenAI's or Gemini's computer-use API at a Salsa desktop.

### The window an act is in

A desktop act's decision can also know the title of the window it is in, as `context.window`
(such as `Submit CHG0001 for approval · Change desk - Chromium`). A policy can then hold one page
of one application, by click or by key, and leave the rest of the desktop alone. Salsa can read
the title only for a desktop you name in the config file, by the target's name, in either mode:

```toml
[x_displays]
desk = ":3"                    # an X display on Salsa's own machine (/tmp/.X11-unix/X3)
lab-desk = "lab-ssh:1"         # display :1 of the machine the ssh target lab-ssh reaches
win-desk = "win-ssh:windows"   # the Windows desktop of the account the ssh target win-ssh logs in as
```

- **`":N"`**: the X server must accept local clients without a cookie.
- **`"SSH_TARGET:N"`**: add an ssh target for the same machine, as the account whose desktop it
  is. Salsa reads the title over a session of its own on that target, with `python3`, which the
  machine needs. The agent needs no role there. A Wayland desktop has no X server to ask.
- **`"SSH_TARGET:windows"`** (an rdp target): the Windows machine needs OpenSSH Server, an ssh
  target for the account the rdp target logs in as, and Salsa's window reader, which
  `salsa window-reader` prints as a PowerShell script. Run it there as an administrator with
  `-Install -User ACCOUNT`; `-Check` prints the foreground window's title, or why it can't, and
  `-Uninstall` removes it.

For every other desktop, and whenever the title can't be read, `context.window` is `""`. So a
hold that must never miss holds `""` too: `context.window == "" || context.window like "…"`.
When an act of several steps moves to another window part-way, the rest is decided again in that
window; held or denied there, the act stops, and its result says how many actions ran. The
confirmation shows the window (**In the window:**) and is good for the act in that window only.

## Live views in MCP hosts

A host that shows MCP Apps (claude.ai, Claude Desktop and VS Code among them; not Claude Code's
CLI) shows Salsa's live view in the conversation under each `session_open` on a desktop and each
`request_human`: the desktop as the agent sees it, with who is in control. **Pause** stops the
agent, as the Inbox's Pause does. **Take over in Salsa** pauses it too and opens the session in
Salsa's app, where you take over and hand back.

- **It never controls the desktop**, and while a person holds the session it gets no picture at
  all: nothing the agent's credentials can open sees what the person does.
- **It connects straight to Salsa** from the viewer's own machine, so the viewer's browser must
  reach `wss://NAME/swp/live` with a certificate it trusts. From a hosted service that means
  login mode with `[tls]`.
- **A service principal's session** (an agent file, as `salsa mcp --agent-file` gives a local
  host) is in no person's Inbox, so no one could hand it back. Its live view is view-only, and
  its `request_human` can only run out. Stop such an agent in its host, or with
  `salsa agent kill`.

## Watching and taking over

A person watches an agent's session live, takes over at any moment, and hands it back.
[Watching and taking over](guides/agents.md#watching-and-taking-over) in the guide shows it; these are
the rules.

![The agent's desktop in its own tab: You are in control, with Hand back](guides/images/user-take-over.png)

**Who.** The person the agent acts for finds its sessions in their **Inbox**. An admin finds
every agent's session in **Live sessions**, including service principals', which are in no one's
Inbox. Anyone else is refused as for a session that doesn't exist. No one watches invisibly:
each session shows who is attached as soon as there are two or more
(`Watching (3): Ann (in control, you), Ann, Bo`), and an admin's watch is audited as
`session.watched`.

**Watch** opens the session read-only in a tab of its own. A desktop shows the agent's pointer
and each action as it goes; typed text is shown as a count of characters, never the text.
**Follow along** slows the agent while you have it on: each pointer action first shows its
target, and its input goes 600 ms later. A terminal session has a **Watch** for each job the
agent started with `tty` that still runs; a job without a terminal can't be watched.

| Control | What it does | What the agent sees |
|---|---|---|
| **Take over** | This tab gets the keyboard and pointer. An `act` in progress stops and releases what it held; jobs keep running | `control_revoked` |
| **Pause** | Stops the agent without giving anyone control. Its reads go on | `paused` on `shell_run`, `shell_write`, `fs_write`, `act` |
| **Hand back** | Returns control to the agent | `wait_event` with only the handle answers `lease_returned`: whether a person took control and how many keys, clicks and pastes (never which), a new screen on a desktop, and the step to use |

- **A click or a key takes over** (your `input_takes_over` preference, on by default): in a tab
  watching an agent's desktop that no person holds, a mouse press or a key is a Take over and is
  itself sent nowhere. Escape twice within a second is a Pause.
- **The clipboard is the holder's alone.** When they leave, text they pasted is cleared from the
  desktop's clipboard before the agent acts again.
- **A take-over times out.** A holder who sends no input for `salsa serve --lease-idle MS` (ten
  minutes by default; `0` never) hands back on their own. A holder whose tab closed or lost its
  network keeps control for `--session-linger` (60 s by default); after that the session is
  paused until someone hands it back.
- **When the policy asks for a watcher** (`@require_observer`, below), the agent's call is
  refused with `observer_required` until you have the session's Watch tab open and in view. You
  needn't take over.

**When an agent asks for a person.** An agent calls `request_human` with a kind (`login`, `2fa`,
`captcha`, `approval` or `other`) and a reason, for what it can't or mustn't do itself. Its
session pauses at once. Your Inbox shows Salsa's own sentence for the kind, then the agent's
reason under `In the agent's words (Salsa hasn't checked them):`. A model could write anything
there: never enter a code or a password only because a reason says so. Take over, do what is
needed, and hand back; handing back without taking over declines it. A request no one takes
within its `timeout_ms` (10 minutes by default) expires.

**What you type for a sign-in stays yours.** When you take over a terminal job while the agent's
`login` or `2fa` request is open, what the job writes while you hold it is withheld from the
agent's reads of that job: each byte is `*`. The job's output is still a file in the agent's
account on the target, which a command of the agent's could read, so sign in where that account
can't read what you type when it matters.

**The audit.** Each change of control is a `session.lease` entry and a `lease` event in the
session's recording; each request for a person is `session.human_request`. Neither holds a key
or a character.

## Agent policy and confirmations

Every agent call that acts on a target, over MCP or the REST API, is decided by a
[Cedar](https://www.cedarpolicy.com/) policy before it reaches the target: **allow**, **deny**,
or **hold** until a person confirms. Waits, polls, closing a session and `request_human` are not
decided: they act on no target.

![An agent's run, overseen: each action goes to Salsa's policy, which allows it, denies it, or holds it until the person confirms or declines; the person can watch, take over and hand back, and all of it is recorded](images/agent-run.svg)

### What a decision knows

`salsa policy schema` prints it in full.

| | Attribute | Values |
|---|---|---|
| **principal** (`Salsa::Agent`) | `kind` | `dev`, `service`, `client` (a hosted MCP client), `connector`, `run` (an agent Salsa starts) |
| | `name` | The service principal's name, the client's `client_id`, the connector token's name, the run's provider, or `dev` |
| | `user` | The email of the person it acts for, or `""` |
| | `assurance` | For a hosted client: `registered` (added with `salsa client add`, returns to an `https` URL), `cimd` (a CIMD app that returns to an `https` URL, as claude.ai), `loopback` (any app that returns to `localhost`, as Claude Code). `""` otherwise |
| **resource** (`Salsa::Target`) | `kind` | `ssh`, `vnc`, `rdp` |
| | `tags` | Its tags (`salsa target add --tag`) |
| | `group`, `groups` | Its folder (`--group`), and that folder with each one above it |
| **context** (the call) | `command` | The command; for a desktop act, its summary |
| | `path` | `file.read`, `file.write`: the absolute path |
| | `secret_ref` | `secret.sudo`, `secret.type`: the vault secret's name |
| | `signal` | `shell.write`: the signal, or `""` for input |
| | `tty` | `shell.run`: whether the job runs on a terminal |
| | `window` | `pointer`, `keyboard`: [the window's title](#the-window-an-act-is-in), or `""` |
| | `region`, `template` | `secret.type`: the field, and the field template that matched |

The agent's and the target's attributes come from Salsa's store and the agent's token, never
from what the agent sends. Only the context does.

| Action | The call |
|---|---|
| `session.open` | Opening a session |
| `shell.run` | A command |
| `secret.sudo` | A command through sudo, with the vault secret `sudo_secret_ref` names |
| `shell.write` | Input, EOF or a signal to a running job |
| `file.read`, `file.write` | Reading or writing a file |
| `observe` | Seeing a desktop |
| `pointer`, `keyboard` | A desktop `act`: `keyboard` when it presses a key or types, else `pointer` |
| `secret.type` | An act's `type_secret` |
| `annotate` | Drawing marks on the view of whoever watches a desktop |
| `person.message` | A message to a person from an agent Salsa starts |
| `guide.ask` | A person's question about their own desktop's screen |

### Holds

A permit's annotation limits what it allows. A forbid always wins, and no matching permit is a
deny.

| Annotation | Effect |
|---|---|
| `@hold("confirm")` | Waits for the person the agent acts for to confirm |
| `@hold("approver")` | Waits for an approver other than that person (an admin sets the approver roles: [Approvers](guides/admin.md#approvers)) |
| `@hold("grace")`, with `@grace("Ns")` | Waits N seconds (1 to 30; 5 without `@grace`), then runs unless a person presses **Stop**. A chance to stop a step, not an approval |
| `@require_observer` | Allowed only while a person watches the session in a visible tab; otherwise `observer_required`, which is retryable |

Hold what matters, by tag, action and path. Blanket holds train people to click Confirm without
reading.

- **A grace hold** counts down in the person's Inbox and in the session's Watch tab, with **Stop**
  and **Go now**. The agent's call simply takes longer, and runs the same when no one watches.
- **Who counts as a watcher:** the person the agent acts for, or an admin, signed in, with the
  session's Watch tab in view. A tab behind another or a minimized window doesn't count, nor
  does the agent's own live view. A shell session is watched through one of its `tty` jobs, so a
  rule that should let the agent start that job leaves it out: `when { !context.tty }`.
  `session.open` is never refused this way.

### The built-in policy

`salsa policy show --built-in` prints it. It allows what the agent's rights allow, and holds for
confirmation:

- on targets tagged `prod`: commands, sudo, file writes, input to a job, and a desktop's pointer
  and keyboard. A signal, which can only stop a job, isn't held, and neither is seeing a desktop;
- on every target: `type_secret`, and a message to a person.

Tag a target with `salsa target add NAME … --tag prod` (with `--replace`, the tags are replaced
too), or `tags = ["prod"]` in `--dev`'s `[[target]]`. Tags are read at each decision.

### Writing a policy

Start from the built-in one and add what you need. An example:

```cedar
// No agent wipes a directory anywhere.
@id("no-rm-rf")
forbid (principal, action == Salsa::Action::"shell.run", resource)
when { context.command like "*rm -rf*" };

// Writing under /etc on any target waits for the user's confirmation. On pci targets, only
// an app with assurance "registered" may act; the others may only read (and see a desktop): a
// CIMD app such as claude.ai ("cimd") and any app that returns to localhost, such as Claude Code
// ("loopback").
@id("confirm-etc")
@hold("confirm")
permit (principal, action == Salsa::Action::"file.write", resource)
when { context.path like "/etc/*" };

// Whatever an agent does on a change's submit page, a click or a key, waits for the user's
// confirmation: its window's title names the page.
@id("confirm-submit")
@hold("confirm")
permit (principal, action in [Salsa::Action::"pointer", Salsa::Action::"keyboard"], resource)
when { context.window like "Submit CHG* for approval*" };

@id("apps-read-only-on-pci")
forbid (principal, action in [Salsa::Action::"shell.run", Salsa::Action::"secret.sudo",
                               Salsa::Action::"shell.write", Salsa::Action::"file.write",
                               Salsa::Action::"pointer", Salsa::Action::"keyboard"], resource)
when {
  principal.kind == "client" && principal.assurance != "registered" &&
  resource.tags.contains("pci")
};
```

Two more annotations in use:

```cedar
// Keyboard input to targets tagged mail waits 5 s, so a watching person can stop a message.
@id("grace-mail-keys")
@hold("grace")
@grace("5s")
permit (principal, action == Salsa::Action::"keyboard", resource)
when { resource.tags.contains("mail") };

// On targets tagged prod, an agent uses the pointer and the keyboard only while a person
// watches.
@id("watched-prod")
@require_observer
permit (principal, action in [Salsa::Action::"pointer", Salsa::Action::"keyboard"], resource)
when { resource.tags.contains("prod") };
```

| Command | What it does |
|---|---|
| `salsa policy check FILE` | Checks a file (`-` for stdin) without storing it. It refuses one that doesn't validate against the schema (a typo such as `resource.tag` is named), a template, a hold on a forbid, two policies with one `@id`, and a file over 64 KiB |
| `salsa policy set FILE` | Checks it and stores it as the next version. The next decision uses it, with no restart |
| `salsa policy show [--json]` | Prints the policy in force, byte for byte |

An admin can do the same in the app: **Agents**, then **Policy**.

### Who confirms

- **A hosted client or a connector token:** the person it acts for. A host that can ask its
  user gets Salsa's confirmation as a URL to open in Salsa's app (Claude Code and VS Code show
  it), or a yes/no form. A host that can't gets the tool error `approval_required` with the URL;
  the agent waits with `wait_event` (`approval_id`) and makes the same call again.
- **In the app:** the **Inbox**'s **Confirmations** lists what waits for you: the agent, the
  action, the target, the command or path, and the agent's own justification, shown as its
  words. **Confirm** or **Decline**. A confirmation waits 5 minutes, and a confirmed action must
  run within the same time; a decline sticks until then. Change it in the config file with
  `[policy] confirm_ttl_s` (10 to 3600).
- **A service principal** acts for no one: what a policy holds of its MCP calls waits in each
  approver's Inbox.
- **The REST API** (`salsa exec`, `salsa fs`) can't ask: a held REST call is `policy_denied`.
  Write the policy so it never holds what an agent needs over REST.
- **`--dev`:** the dev agent's held calls wait in the app's Inbox, which has no sign-in. There,
  confirmations guard against an agent's mistakes, not against another program on the machine.

Pending confirmations live in the server's memory: a restart drops them, and the agent's next
call asks again.

### Confirming a desktop act

The confirmation shows the desktop as it was when the act was held, with a numbered marker on
each place the act clicks, drags or scrolls. **It runs only on that screen:** if the screen
under its targets changed while you decided (a dialog appeared under the click, say), nothing
runs, the confirmation reads `stale`, and the agent's next call asks again with the new screen.
An act of keys and text alone is bound to the whole screen but what animates, so a clock turning
a minute over can make it stale.

**`model_safety`.** An agent loop whose model raises its own safety checks (OpenAI's
computer-use loop does) passes them in `act`'s `model_safety`. Such an act is held for your
confirmation whatever the policy allows, and the confirmation lists them under `The model
flagged this action:`.

### `type_secret`

An agent types a vault secret into a desktop's field without seeing it: `act` with the one
action `{"type": "type_secret", "ref": NAME, "region": {x, y, width, height}}`.

- Only a secret set with `--typeable` and bound to the target is typed, and each value once:

  ```sh
  printf '%s' "$OTP" | salsa secret set desk1-otp --target desk1 --typeable
  ```

  Use it for a secret that is changed after use, such as a one-time password: what is typed can
  show on the screen.
- The built-in policy holds it for confirmation on every target. The confirmation names the
  secret and shows the field as a box on its screen.
- The value is in no result, log or recording, and the field is greyed in every picture Salsa
  takes of the desktop for an agent until it is gone.
- Hosted apps, connector tokens and the REST API can't use it.

**Field templates: `type_secret` without a person.** For an agent that signs in on a schedule,
confirm the act once, then on the confirmation's page choose **Remember this field** and give it
a name (an admin's). From then on a `type_secret` into that field, on a screen that looks as it
did there, is decided with `context.template` set to the name. Lift the built-in hold where the
template matched:

```cedar
@id("confirm-secret-type")
@hold("confirm")
permit (principal, action == Salsa::Action::"secret.type", resource)
unless { resource == Salsa::Target::"desk1" && context.template == "login-otp" };
```

A `type_secret` allowed without a hold where no template matched is still refused.
`salsa template list TARGET` and `salsa template remove TARGET NAME` manage them, as does the
target's page under Connections.

### The audit

Every decision appends `policy.decided`: the agent, the target, the action, the outcome
(`allow`, `held`, `confirmed`, `grace_elapsed`, `denied`, `declined`, `no_approver`, `stale` or
`unobserved`), the policy's SHA-256 and the ids of the policies that decided. A confirmation or
a decline appends `approval.decided`; `salsa policy set` appends `policy.set`. No entry holds the
command or the path: the agent's recording holds the call
([Recordings](recordings.md#recordings)).

## Stopping agents and limiting them

Any agent can be **killed**: stopped at once, until a person lifts the kill.

| Where | How |
|---|---|
| The app, for your own agents | **Your agents** (in the user menu) lists the apps you allowed and your connector tokens. **Kill**, then **Lift the kill** to undo it |
| The app, as an admin | **Agents** lists the service principals, each with Kill; **Agents killed now** lists every kill in force, each with Lift |
| The CLI, on the server | `salsa agent kill ID [--reason TEXT]`, `salsa agent lift ID`, `salsa agent killed [--json]` |

`ID` is the agent's id as `salsa audit list` names it: `sp-…`, `mc-…/for:u-…`, `ct-…/for:u-…`,
`ru-…/for:u-…`, or `dev`. The reason (at most 200 characters) is shown to the agent in every
refusal. A kill an admin made can be lifted only by an admin.

**What a kill does:**

- every later call of the agent is refused with `agent_killed` (MCP's tool error, REST's 403,
  `salsa exec`'s exit 125), and its pending confirmations are withdrawn;
- its sessions close;
- every job it has running on a target is stopped by its process group: TERM, then KILL.

Nothing else is touched. A lift restarts nothing: the agent's grant or token works again, closed
sessions stay closed and stopped jobs stay stopped. Kills are kept in the store, so they survive
a restart, and one made with the CLI while the server is down is enforced when it starts.

**What a kill can't stop:** a process that left its job's process group (with `setsid`, or as a
daemon), and a target Salsa couldn't reach, which the app and the CLI name (`couldn't reach
T1`). Salsa has no containment on targets: for those, use the target's own tools.

The audit log has `agent.killed` and `agent.lifted`, and each session a kill closed ends with
`session.closed` and the reason `killed`.

### Limits

`[limits]`, in either mode, gives every agent the same budgets, counted per agent in the
server's memory (a restart refills them). Every key is optional; these are the defaults.

```toml
[limits]
calls_per_minute = 1200    # each agent's calls, MCP and REST: 1–100000
sessions = 40              # each agent's open sessions: 1–1000
jobs = 64                  # each agent's running and queued jobs: 1–10000
runs = 16                  # each person's agent runs going at once: 1–1000
run_wait_s = 604800        # an agent run's longest wait, in seconds: 60–2592000
run_provider_wait_s = 600  # how long a run keeps asking an LLM provider that can't answer: 10–86400
run_unanswered_s = 86400   # how long a run waits on an action nobody confirmed: 0–2592000; 0 goes on
run_checks_per_s = 200     # the whole instance's checks of waiting runs a second: 1–100000
```

A call over a budget is refused before the policy decides it and runs nothing: `rate_limited`,
retryable, with when to retry (REST: 429 with `Retry-After`). Lower `calls_per_minute` to slow a
runaway loop sooner. The `run_` keys are for the agents Salsa starts itself
([Directing agents](guides/agents.md)).

# Directing agents

Salsa gives an AI agent the computers it gives a person: SSH terminals and VNC or RDP desktops,
opened by name. The agent holds no key and no password. Salsa opens each session itself, checks
every call against a policy, and records all of it. You give the task, confirm what the policy
holds, watch the agent work live, take the keyboard and pointer at any moment, and hand them back.

![A desktop with the agent panel beside it: the task, the agent's steps, and a click it wants to make, waiting for Confirm or Decline](images/user-agent.png)

This guide is for the person who points an agent at Salsa:

- [Try it on this machine](#try-it-on-this-machine-the-local-demo): an agent on a terminal and
  a desktop, from a checkout, with nothing else to set up.
- [Connect Claude Code](#connecting-claude-code) or [another MCP
  client](#connecting-another-mcp-client), and see [the tools it gets](#giving-an-agent-a-task).
- [Type a task in the app](#agents-salsa-starts-the-agent-panel) and let Salsa run the agent, and
  [teach it a skill](#skills-teaching-a-task-once).
- [Start tasks from a program](#tasks-from-your-own-program), or [point your own computer-use
  loop](#your-own-agent-loop-the-sdks) at a Salsa desktop.
- Stay in charge: [confirmations](#confirmations), [watching and taking
  over](#watching-and-taking-over), [stopping an agent](#stopping-an-agent) and [what is
  recorded](#what-is-recorded).

Agents are optional: Salsa is a remote desktop for people with no agent at all ([Running
Salsa](operator.md)). An agent with a shell of its own reads [its own page](../agent-guide.md).

## How agents reach Salsa

| You have | It reaches Salsa through | It acts as |
|---|---|---|
| An API key for Claude, OpenAI or Gemini, and no agent of your own | The app: **Agent** on a target, or **Runs**. Salsa runs the agent ([the agent panel](#agents-salsa-starts-the-agent-panel)) | You |
| Claude Code, claude.ai, VS Code: an MCP client that signs in | MCP at `https://NAME/mcp`, with OAuth ([Connecting Claude Code](#connecting-claude-code)) | You, on the targets you leave checked on the consent page |
| Codex, Cursor, any MCP client that starts its servers as programs | `salsa mcp`, MCP on stdin and stdout, with an agent file ([Connecting another MCP client](#connecting-another-mcp-client)) | A service principal |
| A coding agent with a shell of its own | `salsa exec TARGET -- COMMAND`, which runs a command on a target and exits with its status. `salsa agent-guide` prints a snippet for the agent's CLAUDE.md or AGENTS.md that tells it how | A service principal |
| A program | The Python or TypeScript SDK, or the REST API ([Tasks from your own program](#tasks-from-your-own-program)) | A service principal |
| An API-side connector that sends a fixed token, such as the Messages API's MCP connector | A connector token from the app's **Your agents**: for 24 hours at most, with the tools and targets you pick. Commands and files, no desktops ([Connector tokens](../agent-reference.md#connector-tokens)) | You |

Whom the agent acts as decides who oversees it:

- **As you:** it may use your targets and no others, its sessions are in your **Inbox**, and what
  the policy holds waits for your **Confirm**.
- **As a service principal:** an admin adds it (**Agents**, **Add an agent**) and gives
  it roles. It acts for no person, so nobody's Inbox lists its sessions: an admin watches, takes
  over and ends them in **Live sessions**, and an [approver](admin.md#approvers) confirms what is
  held.

Beside `salsa serve --dev` (the local demo below, and `just dev`), nobody signs in: `salsa mcp`,
`salsa exec` and the SDKs act as the dev agent, which acts for you.

## Try it on this machine: the local demo

The local demo is Salsa with three targets that are this machine, so an agent has a terminal and
a desktop to work on with no server, cloud machine, root or Docker. It runs from a checkout of
the repository, in its dev shell (`nix develop`: [README](../../README.md#development)):

```sh
just demo-local              # self-ssh, self-vnc and self-rdp; Ctrl-C stops everything
just demo-local --confirm    # the same, with each of an agent's actions held for your Confirm
```

The first start builds Salsa. Then it prints one link, `Open https://127.0.0.1:8447`: the app,
with no sign-in, you its admin (accept its self-signed certificate).

1. **Give it a model.** Before you start it, put your key in its environment (`export
   ANTHROPIC_API_KEY=…`, or `OPENAI_API_KEY`, or `GEMINI_API_KEY`). The demo sets up a model
   provider from it and prints a line for it. Without a key, set one up in the app under
   **Agents, Providers**.
2. **Open a target.** **self-ssh** is a shell as you, through a throwaway sshd that trusts only
   the demo. **self-vnc** and **self-rdp** are one desktop of the demo's own, reached by VNC and
   by RDP: an X display that isn't your screen, with a window manager, a terminal at the top
   left and a browser, and a bar at the bottom to open more.
3. **Give an agent a task.** On self-vnc, press **Agent**, type `Click into the terminal and run
   "uname -a"`, and press **Start**. The agent's steps appear beside the desktop as it
   clicks and types.
4. **Step in.** **Pause** stops it before its next action. **Take over** opens its desktop in a
   tab where the keyboard and pointer are yours; **Hand back** lets it go on, and it looks at
   the screen as you left it. With `--confirm`, each command, file write, click and key waits
   for your **Confirm** first.

**Or drive it with Claude Code,** which needs no provider. With the demo running, in the
checkout:

```sh
claude mcp add salsa -- "$PWD/target/release/salsa" mcp \
  --state-dir ~/.local/state/salsa-demo-local/state
```

Then ask Claude Code: `With Salsa, open self-vnc, click into the terminal at the top left and
run "echo hello".` Its session is in the app's **Inbox**: **Watch** shows the desktop live with
the agent's pointer, and **Pause**, **Take over** and **Hand back** work as above.

**What an agent can reach there.** The demo says it before the link. The targets run as you, so
your files and your network are within an agent's reach. They start in a home of their own
(`home/` in the demo's directory, `~/.local/state/salsa-demo-local`) with none of your
environment's variables, so an API key in your shell isn't in theirs, and they listen on
127.0.0.1 alone. With `--confirm`, each target is tagged `prod`, which is what the built-in policy
holds an agent's actions on ([Confirmations](#confirmations)). Ctrl-C stops all of it: what the
demo started, the windows opened from the desktop's bar, and any program an agent left running.

**Keys, models and gateways.** A key can also be a line `ANTHROPIC_API_KEY=…` in
`~/.config/salsa/providers.env` (`$XDG_CONFIG_HOME/salsa/providers.env`), a file only you may
read (`chmod 600`: the demo refuses one others may read, and says so). The environment wins over
the file. Beside each key, `_BASE_URL` names a gateway, `_MODEL` a model and `_CA_FILE` a PEM file
of a private CA that signed the gateway's certificate:

| Key | Provider | Model unless `…_MODEL` says | Address unless `…_BASE_URL` says |
|---|---|---|---|
| `ANTHROPIC_API_KEY` | `anthropic` | `claude-opus-5-5` | `https://api.anthropic.com` |
| `OPENAI_API_KEY` | `openai` | `gpt-6.2-sol` | `https://api.openai.com/v1` |
| `GEMINI_API_KEY` | `gemini` | `gemini-3.8-flash` | `https://generativelanguage.googleapis.com` |

Any model the vendor's computer use works with can be named, such as
`ANTHROPIC_MODEL=claude-sonnet-5-6`. With several keys, the agent panel offers each provider.
The key is never printed, and no target's process has it.

**From another computer.** With your browser elsewhere, run the `ssh -N -L …` line the demo
prints there, and open the link there.

**What has run on real models.** Salsa's own agent has carried one long task to its end across a
desktop and an SSH host: a change request filed in a browser, its evidence downloaded and attached,
an approval waited for across a restart of the server. It did so on Claude (`claude-sonnet-5-5`
in 6 of 8 runs, `claude-sonnet-5-6` in 1 of 1) and on OpenAI (`gpt-6.2-sol`, the Responses API, in
2 of 2), in 2 to 4 minutes and 22 to 38 model turns ([the
report](../reports/yardstick.md#the-long-task)). Gemini has so far run only against a scripted
stand-in for its API.

## Connecting Claude Code

On a Salsa where people sign in (not the demo, whose way is above), Claude Code signs in as you
and works on your targets.

1. **Add Salsa as an HTTP MCP server,** where Claude Code runs. **Your agents**, in your
   account's menu, has the command with your Salsa's own address. For a Salsa on this machine's
   port 8443 it is:

   ```sh
   claude mcp add --transport http salsa http://localhost:8443/mcp
   ```

   A Salsa with a name has `https://NAME/mcp`; with Claude Code on another computer than a
   Salsa without one, `localhost` reaches it through an `ssh -L` tunnel. If Salsa's certificate
   comes from a private CA, or is self-signed, start Claude Code with
   `NODE_EXTRA_CA_CERTS=CA.pem`, or it never connects.
2. **Sign in.** In Claude Code, type `/mcp`, choose salsa and **Authenticate**. Your browser
   opens Salsa's consent page (sign in first if you must).
3. **Allow it.** The consent page shows **Claude Code**, where its identity comes from
   (claude.ai), your account, and the targets it will use, as you. Because Claude Code finishes
   on `localhost`, the page warns that any program on your computer could claim to be it: allow
   it only if you just started this yourself. Uncheck targets to narrow what it may use, then
   **Allow**.
4. **Check it.** `/mcp` lists salsa as connected. In the app, **Connected apps** in **Your
   agents** (`/app/me/agents`) lists Claude Code, and the **Inbox** lists its sessions.
5. **Ask it for something:** `With Salsa, how full is the disk of this-machine?` Say **Salsa** in
   the task, or it may use its own shell on its own computer. It needn't be given a target's
   name: `session_open` with no target answers with those it may open.

When the policy holds one of its actions, Claude Code shows a link to Salsa's page for it: open
it, read what the agent wants to do, and **Confirm** or **Decline**
([Confirmations](#confirmations)).

### What Salsa's tools cost your agent

The definitions of the eleven tools (`api/mcp-tools.json`) are about 33 kB of JSON as served,
some 13,400 tokens by Anthropic's count. Claude Code doesn't send them with every request: it shows its model the tools'
names and loads a tool once it is wanted (tool search, on by default; `ENABLE_TOOL_SEARCH=false`
turns it off). What costs more is each further turn, which reads the whole conversation again,
and a desktop's pictures, well over a thousand tokens each. So a task on an SSH target is cheaper
than the same task on a desktop, and one `act` takes up to 32 actions.

An agent loop of your own that lists the tools itself sends all of them each time. Have your
model's provider cache them (Salsa's list stays the same from one request to the next), give the
model only the tools your task needs, or use the provider's own tool search.

## Connecting another MCP client

### A client that signs in: VS Code

VS Code signs in as Claude Code does. In a workspace's `.vscode/mcp.json`, with your Salsa's own
address:

```json
{"servers": {"salsa": {"type": "http", "url": "http://localhost:8443/mcp"}}}
```

Then **MCP: List Servers**, salsa, **Start Server**, and **Allow** in the browser it opens. VS
Code speaks an older MCP (2025-11-25), as many clients do. `/mcp` serves those, and 2025-06-18,
the tools, with less than Claude Code gets:

- **No question in the client.** An action that waits for your confirmation answers the model
  `approval_required`, with the page to confirm it on. You confirm there, or in your **Inbox**;
  the model waits with `wait_event` and makes the call again.
- **No live view** of a desktop in the chat.
- **A bearer token only:** the client's own sign-in, or a [connector
  token](../agent-reference.md#connector-tokens). An agent file's key works through `salsa mcp` alone.

A client with no page of its own for its identity needs a client ID that an admin made
(**Agents**, **Apps**, **Pre-register an app**, with the address it returns to).
Cursor's documentation has a place for one (`"auth": {"CLIENT_ID": "…"}`, returning to
`http://localhost:8787/callback`). VS Code 1.142.0 was run against Salsa this way. Cursor wasn't,
so the next way is the surer one for it.

### A client that starts its servers as programs: Cursor, Codex and others

Such a client starts `salsa mcp`, as a service principal: an agent with a key of its own, which
acts for no person.

1. **An admin adds it:** **Agents**, **Add an agent**, with a role that the targets it
   is to use admit (a connection you added yourself admits `admin`), and saves its two files into
   one folder on the machine where the client runs. `chmod 600` the key.
2. **The client starts** `salsa mcp --agent-file /path/to/NAME-agent.json`. For Cursor, in
   `~/.cursor/mcp.json` ([the other clients](../agent-reference.md#agent-hosts)):

   ```json
   {"mcpServers": {"salsa": {"command": "/path/to/salsa",
     "args": ["mcp", "--agent-file", "/path/to/NAME-agent.json"]}}}
   ```

   For Codex it is one line:

   ```sh
   codex mcp add salsa -- /path/to/salsa mcp --agent-file /path/to/NAME-agent.json
   ```

   With Docker and no `salsa` on the machine, the image runs it. This is the command, with the
   folder of the two files in place of `$PWD` (`--network host` lets it reach a Salsa on this
   machine's `localhost`):

   <!-- unpublished-note -->
   > [!NOTE]
   > Salsa's container image, release and packages are not published yet, so the commands here that
   > pull `merameclabs/salsa`, download a release or install a published package don't work today.
   > What works today is a build from source, in a clone of the repository:
   > `nix develop -c just demo-local` runs Salsa on this machine with three targets, and
   > `nix develop -c just release` builds the binary.

   ```sh
   docker run --rm -i --network host --user "$(id -u)" --read-only --cap-drop ALL \
     --security-opt no-new-privileges -v "$PWD:/agent:ro" \
     merameclabs/salsa mcp --agent-file /agent/NAME-agent.json
   ```
3. **When it can't open a target,** its row in **Agents** has **What it needs**, which says what
   is missing.

**Codex has approvals of its own beside Salsa's.** `codex exec`, which has nobody to ask, refuses
by itself every tool that changes something: its model can open a desktop and look at it, and
can't click. To leave that decision to Salsa, whose [policy](../agent-reference.md#agent-policy-and-confirmations)
says what a person must confirm, add a line under `[mcp_servers.salsa]` in
`~/.codex/config.toml`:

```toml
default_tools_approval_mode = "approve"
```

An action that Salsa holds then waits to be confirmed in Salsa's page, and `codex exec`'s model
waits for that. (`codex exec` declines Salsa's link to that page at once. Salsa doesn't take that
for your answer: a link declined within half a second was read by nobody, so the action stays
held until you decide.) This was run with `codex exec` 0.163.0. Not tried: Codex's own window, and
signing in to `/mcp` from Codex as yourself.

### Overseeing a service principal's agent

For Codex as for any agent with an agent file, an admin does this in Salsa's app:

1. **Give it something to do** in the client: `How full is the disk of server?` It needn't be
   given a target's name.
2. **Confirm what is held.** With the built-in policy that is what it does on targets tagged
   `prod`: the **Inbox** shows the action, with **Confirm** under the screen it would click on.
   Such an agent has no person of its own, so an [approver](admin.md#approvers) decides, and an
   admin is one.
3. **Watch it** in **Live sessions**: **Watch** opens its desktop, with **Pause** and
   **Take over**. Ten minutes after you signed in, that asks for your passkey again.
4. **See what it did** in **Recordings**, under its name: each command with what it printed, or
   the desktop with the agent's calls beside it. (**Runs** has only the tasks you gave Salsa's
   own agents.)
5. **Take its access away** in **Agents**: **Kill** closes its sessions
   and refuses its calls until you **Lift the kill**; **Remove**, in the row's **⋯** menu, ends
   it for good.

### A program that reads the answers itself

A model gets each answer as one or two pieces of text (a command's output or a file's content,
then a line of `key=value` pairs, or `error code=…` with what to do next) and, from a desktop,
the screen as an image. A program can have the same members as JSON too, in `structuredContent`,
if it asks: with `"salsa/structuredContent": true` in a request's `_meta`, with the header
`Salsa-Structured-Content: true`, or with `salsa mcp --structured`. Salsa's SDKs ask for it.

Don't ask for a model. Claude Code, VS Code and Codex give theirs the JSON in place of the text,
at several times the tokens, and Codex (0.180.0) gives it no picture then.

## Giving an agent a task

Ask in plain words, and name the targets and absolute paths:

> Use only the salsa MCP tools. On dev-ssh, run `uname -a`, then create /srv/notes/todo.txt
> holding the line `draft`, and change `draft` to `final` with an edit. On dev-vnc, click into
> the terminal at the top left and run `echo hello`, looking at the screen after each step.

Salsa's MCP server gives the model eleven tools (a host that shows MCP Apps gets two more, for
its live view alone). Jobs and files need an SSH target; desktops are driven with `observe` and
`act` ([Agents on desktops](../agent-reference.md#agents-on-desktops)).

| Tool | What it does |
|---|---|
| `session_open` | Opens a session on a target by name. Its `handle` names the session in every other call. On a VNC or RDP desktop it returns the screen as an image. With no target, it answers with the targets the agent may open |
| `session_close` | Closes a session. Its jobs keep running on the target |
| `shell_run` | Runs a command on an SSH target and waits for it a while (25 s at most); a longer one goes on as a job. `tty: true` runs a program that needs a terminal, `sudo: true` runs it as root through the target's sudo |
| `shell_write` | Writes input, an end of file or a signal to a running job, and reads its output |
| `wait_event` | Waits for a job's output or end, for your decision on a held call, or for you to hand the session back |
| `fs_read` | Reads a file, or part of one: 20,000 bytes (about 5,000 tokens) unless `limit` asks for more, up to 1 MiB. Where the file goes on, the answer says so and from which `offset` to read on |
| `fs_write` | Creates, replaces or edits a file (`edit` with `old_string` and `new_string`). `if_match` names the content it expects (`absent`, or the sha256 `fs_read` gave), so it never overwrites a change it didn't see |
| `observe` | Looks at a desktop's screen, all of it or a region |
| `act` | Clicks, types, scrolls, drags and presses keys on a desktop, up to 32 actions in a call, then looks again |
| `request_human` | Asks you to take the session over for what the agent must not or can't do: a sign-in, a second factor, a CAPTCHA, an approval. The session pauses until you hand it back, or until the request runs out with no one taking it (ten minutes, unless the agent says) |
| `annotate` | Draws on your view of a desktop, never on the desktop itself: it points at, boxes or circles part of the screen, or leaves a note, to show you where to look or what to do, even while you hold the session |

What a person directing an agent should know about them:

- **An act runs only on the screen the agent saw.** If the screen under its click changed since it
  looked, nothing runs, the call fails with `stale_observation`, and the agent looks again. The
  same holds for an act you confirmed: it runs only if the screen is as it was when it was held.
- **The same call twice** within 2 seconds is taken for a retry by a client that lost the answer:
  it runs once, and the second answer has `replayed=true`. An agent that means it twice (Tab, and
  Tab again) puts both in one `act`, or passes the `step` of the last answer.
- **Replacing what a field holds:** click it, press `ctrl+a` and type. In many Windows fields a
  triple click selects nothing, and the text joins what was there. Over RDP to Windows, Salsa
  refuses a triple click with typing or Backspace right after it, before any of it is sent, and
  says this.
- **An agent's marks** (`annotate`) each say they are the agent's, with its words as the agent's.
  A mark's X dismisses it on your view. Marks go after 30 seconds unless the agent says
  otherwise, when it clears them, or when the session closes. A policy can forbid them (the
  action `annotate`), and the session's recording keeps them.
- **A paused session stays paused.** If you had paused the session before the agent asked for
  you, it stays paused until you hand it back.

## Agents Salsa starts: the agent panel

With a model provider an admin set up ([Model providers](admin.md#model-providers)), you need no agent
of your own. Open a target, press **Agent** in the session's toolbar, type the task, and press
**Start**. An agent on the provider works on that target, as your agent: on a desktop with the
model's computer use, on an SSH target with shell and file tools. **Runs**, in the navigation,
starts tasks too, and lists every run you have.

[![A remote desktop in a browser tab, with the agent panel beside it. The person presses Start on the task Refund order 1042, then archive it. The agent opens the order and presses Refund; its click on Issue refund is held, with Confirm and Decline, until the person presses Confirm, and the page then says Refunded $129.00.](https://github.com/merameclabs/salsa/raw/docs-media/confirm.webp)](https://github.com/merameclabs/salsa/raw/docs-media/confirm.webm)

A task on a desktop, from Start to the held action's Confirm. Real time, a real model; the hold
comes from a policy written for the recording.

### The run as it goes

- **The panel's head** says the run's state in a word (**Working**, **Waiting for you**,
  **Paused**, **You're in control**, **Sleeping**, **Retrying**, **Done**, **Unfinished**, **Failed**,
  **Stopped**, **Out of tokens**, **Killed**), its provider and target, and has its controls. A
  thin meter under it says the tokens it used of its budget.
- **The steps come as they happen:** your task and messages on your side, what the model said on
  its own, and what it did as rows (`click at (683, 384), type “salsa”, press Return`, `run uname
  -a`), each opening to its details, with what came back under it. The model's words are drawn
  as the Markdown it writes, never as HTML.
- **Stop** ends the run at once, wherever it is: its session closes, and a command it was running
  on an SSH target is stopped there (if Salsa can't reach the target to stop it, the run's last
  line says so). A run also ends when the model says the task is done, when it fails, when it
  reaches its token budget, or when its agent is killed.
- **The run goes on if you close its tab.** The tab, opened again, shows the target's newest run.
  You can have 16 runs going at once, unless an admin set another number (`[limits] runs`).

### Talking to it

While a run goes, the box under its steps sends it your words: a new direction, a detail it
lacks. Enter sends; Shift+Enter starts a new line. The model reads them at its next turn.

When the model answers in words with no action (a question, or what it needs from you), the run
waits for your reply: the head says **Waiting for you**, and the Inbox and **Runs** list the run
as waiting for you. So a task can start as a short chat: the agent asks what it needs, then
works.

A model sometimes answers a plain task in words and doesn't end it. The run's card in **Runs**
and home's **Waiting for you** then show the answer's first lines, with a field for your reply, and
beside it **That's all: mark done**, which ends the run with the answer as its summary.

Your messages are audited (`run.message`, with their length, never their words) and are in the
run's recording, as its steps are.

### Confirming what the policy holds

An action your policy holds (by the built-in policy, what the agent does on a target tagged
`prod`) is a card at the foot of the steps: "Your agent wants to", what and where, with **Confirm**
and **Decline**, and under **Details** the call as the policy saw it. Declined, it never runs,
and the model hears that you declined it. [Confirmations](#confirmations) has the rest.

### Pausing, taking over and handing back

While a run works on a desktop, its head has **Pause**, **Take over** and **Watch** in a row under
**Stop**:

- **Watch** opens the agent's desktop session in a tab of its own.
- **Pause** stops the agent before its next action.
- **Take over** opens its desktop in a tab of its own with the keyboard and pointer yours (`You're
  in control`).
- **Hand back**, in the panel or in that tab, lets it go on. **Tell the agent**, beside it in the
  tab, sends it your words with the hand-back.

![The agent's desktop in a tab of its own: You're in control, a field to tell the agent something, and Hand back](images/user-take-over.png)

Each change is a step, and the head says while the agent doesn't act (**Paused**, **You're in
control**). An action the agent tried while you had control didn't run: the model is told that a
person took control, with the screen as you left it, and goes on from there.

**When the agent needs you on the computer** (a sign-in, a password, a code, a CAPTCHA), it asks
you to take over instead of asking for the secret: the head says **Waiting for you**, its request
stands out among the steps with its reason, and you take over, do it and hand back.

[![A watched desktop session. The bar says The agent is in control while it approves a return; at a Manager sign-in page it changes to Paused, with the agent's request to sign in. The person clicks the desktop (You're in control), types a password, writes Signed in as manager in Tell the agent and presses Hand back; the agent opens the next return.](https://github.com/merameclabs/salsa/raw/docs-media/take-over.webp)](https://github.com/merameclabs/salsa/raw/docs-media/take-over.webm)

An agent approving returns reaches a manager sign-in and asks for its person, who clicks into the
desktop (which takes it over), types the password, tells the agent what they did and hands back.
Real time; the agent's steps are scripted for the recording.

### The agent points at the screen

On a desktop, the model's `show_on_screen` tool draws on your view of the desktop, never on the
desktop itself: a circle or a box around something, a point, a short note, each marked as the
agent's. It circles where you must act when it asks for you (the field to sign in to), marks what
you asked about ("where is Save?") as well as answering in words, and may mark what it is about to
do. Its marks go once it acts again, when it clears them, after ten minutes, or with the session.
A policy that forbids `annotate` forbids it too.

**Ask about your own screen.** In a desktop of your own (not an agent's), **Ask** in the
session's toolbar asks an agent about what is on your screen: "where do I change the font?" Its
dialog shows the picture of your screen as it was when you opened it, which goes with your
question unless you clear **Send this picture of my screen**. The agent sees only your words and
the pictures you send, answers in the agent panel, and marks where on your view of the screen. It
can't act on the desktop or look at it by itself: Salsa enforces that, whatever its model asks.
**Stop** closes the Ask, and its marks go. An admin turns Ask off with a policy that forbids the
action `guide.ask`.

### By voice

- **Say it aloud:** when an admin chose a provider that transcribes speech, the task box and the
  message box have a microphone. Press it, speak, press it again (it stops by itself after two
  minutes): the words go into the box for you to read, edit and send. Nothing goes to the agent
  until you send it, and Salsa keeps no recording of what you said.
- **Read aloud**, the speaker in the panel's head, has your browser's own voice say the agent's
  new words as they come, so your eyes can stay on the screen: its answers and questions, its
  request for you, and an action it holds for you. While it is on, another of your runs that
  comes to need you is said in one line, wherever you are in the app. Nothing leaves your
  browser. Chrome and Edge say nothing until you have clicked or typed in the page since it
  loaded.
- **Talk**, the microphone in the panel's head, keeps the microphone open: say something and
  pause, and your words are sent as a message to the run (or as the task when no run goes on).
  **Read aloud** turns on with it, and Salsa doesn't listen while it speaks. "Stop" or "pause"
  said alone pauses the agent. It turns off when you press it again or Escape, when the panel is
  hidden or the tab has been for a minute, and after 3 minutes of silence.

### On an SSH target

The agent works in a shell and, where a program needs one, on a terminal. Plain commands run
with no terminal. A program that asks questions or draws on the whole screen (an installer, a
menu, an editor) runs in a terminal, which the model types to and reads as text. Each start and
each thing typed is a step, **Watch** and **Take over** are that terminal's while it runs, and
the policy decides them as `shell.run` and `shell.write`.

- **Passwords:** where a program asks for a password or a code, Salsa types nothing the model
  came up with or came across, only what you gave it in the task or a message. Otherwise the
  agent asks for you.
- **When a step needs you** (a `sudo` password, a second factor), the agent gives you the
  terminal its program runs in, or opens one on the host for you. The panel shows its request:
  take over, do what it asks there, and hand back. The model is told how many keys you pressed,
  and reads the terminal's screen as text, where what you typed shows unless the program hid it
  (as `sudo`'s password prompt does). After a request for a sign-in or a second factor it isn't
  shown what the terminal said while you had it.
- **Searches:** under what a search through many files found (`grep -r`, `rg`), Salsa adds what
  such a search can't find: the same thing split over two lines, encoded or written another way,
  or in a file it couldn't read.

### Long tasks: the run sleeps until something changes

When the task needs something that takes a while to come (a page or a window, an approval, a
file, a process's end), the model calls its `wait_for` tool and the run **sleeps**. It holds no
model call meanwhile, and no session for you to watch. Salsa checks for the change, as often and
for as long as the model said:

- **On a desktop** Salsa looks at the screen, or at the part of it the model names (so that a
  clock or a notice elsewhere doesn't end the wait), and wakes the agent once that differs from
  what the model saw last. Most web pages show what they were when they loaded, so the model can
  have Salsa press keys before each look (`F5`), which your policy decides as any of the agent's
  keys.
- **On an SSH target** it runs a command the model gave (`test -e /path/file`, say), and wakes the
  agent once the command exits 0, with its output. Checks run unattended, so a command your policy
  holds for confirmation, or denies, can't be one: its first check ends the wait, and the agent
  hears why.

The panel says **Sleeping until …**, with the wait as a step, and the Inbox lists the run
under **Sleeping**. **Wake** makes it look now, whether or not the change has come; a
message wakes it too, with your words; **Stop** ends it.

- **A wait never sleeps on in silence.** When a check fails (the target is down, or a look takes
  more than a minute), Salsa checks again within a minute, and the run's card in **Runs** says
  since when it can't look, and why. After three failures in a row over three minutes the wait
  ends, and the agent hears that Salsa couldn't look and doesn't know whether the change came.
- **A desktop where nothing changes** is shown to the agent whole after 15 minutes, to see
  whether it waits in the right place, then after 30 minutes, an hour, and so on to a day. Each
  look costs the run a model turn or two: a week in which nothing changes costs some 12 of them.
- **Limits:** a wait lasts at most `[limits] run_wait_s` (a week by default; an admin sets it),
  the run's token budget holds across it, and each waking has 50 model turns. When many runs
  wait at once, Salsa checks only so many a second (`[limits] run_checks_per_s`), and a run's
  card says how long its last check waited.
- **What Salsa can't tell:** an RDP desktop that has stopped looks like one where nothing
  changes. (A VNC desktop that stops answering for ten seconds fails the check.)

### Many runs, and tasks across several targets

[![The Runs page: under Need you, a run waiting for a reply and a run whose command rm -r exports/2026-11 on ledger-db is held; under At work, two more. The person presses Confirm, types a reply and sends it, then presses Watch on a run and sees the agent approving returns on a remote desktop.](https://github.com/merameclabs/salsa/raw/docs-media/agents-runs.webp)](https://github.com/merameclabs/salsa/raw/docs-media/agents-runs.webm)

Five runs on five targets: the person confirms the command one run holds, answers another's
question, and opens a third to watch it. Real time; the agents' steps are scripted for the
recording.

**Runs** lists your runs on every target: those that need you first (a confirmation waiting, a
reply the agent waits for, its request for a person, a paused run, one whose desktop you hold),
then those at work, then the ended ones. Its badge counts those that need you. Each run is a card
with its state, task, targets, provider, last step and how long it has run or waited for you.
From a card you **Confirm** or **Decline** its held action, write your reply, **Watch** its
desktop (and take over there), open its **Steps**, and **Stop** it (**Stop** asks first: **Stop the
run** ends it). An ended run's card says what
it did, and its steps open beside its recording, each step's time a link to that moment.

**New task** starts a run on any of your targets. For a task that needs several (reading a value
on an SSH host and typing it into a desktop's application, say), add the others under **Also
on**, up to 8 in all. The run has your roles on each and a session on each; the model is told each
target and what it is, each step says where (`run cat code.txt on dev-ssh`), and each target's own
policy and confirmations apply to what the agent does there. It uses one desktop at a time. When
you take a desktop over and hand it back, the agent's next action there isn't run on the screen
it saw before: it is shown the screen as you left it.

### When something goes wrong

- **The provider can't answer** (a rate limit, an overload, a connection that failed): the run
  doesn't end. Salsa asks again after a pause, the head says **Retrying**, and a step says what
  the provider answered and when Salsa asks again. After `[limits] run_provider_wait_s` (10
  minutes by default) the run fails and says so; a wrong key (401) fails it at once. The model's
  answer is only acted on once it has come whole, so nothing runs twice.
- **The computer goes away under a run** (it restarts, its network drops): the run waits up to a
  minute for it, says so once in its steps, and goes on when it is back. An act sent while it
  was away didn't run, and the agent hears so. When a desktop goes away under an act, some of the
  act may have reached it: Salsa doesn't send it again, and the agent hears that Salsa can't
  tell, with the screen as it is now.
- **The server restarts** (a deploy, an upgrade): every run is kept, with its steps and its
  conversation. A sleeping run goes on sleeping and checking. A run that was at work goes on from
  the model's last answer, and the model is told to look before it goes on, since the actions of
  the turn the restart cut may or may not have run. An action that waited for your confirmation
  didn't run, and its confirmation is gone, even one you had just given: the model sends it again
  if it still needs it, which asks you again. Nothing runs on an old confirmation.
- **The server is full:** it opens only so many desktops at once (`[budget] desktops`). A run
  started past that waits for a desktop session to end, its row says so, and it goes on by
  itself.
- **A run fails, and says why,** when the provider answers with something that isn't its API's (a
  gateway's sign-in page, a wrong base URL: ask an admin to check the provider's base URL), when
  the model's answer was cut off at its token limit, when the model declined the task, or when
  the task outgrew the model's context window. Nothing of that last turn is run, since a call
  that was cut off may be half of one.
- **Nobody confirmed in time:** a held action that expires leaves the run waiting, and its card
  has **Ask again**, which holds the action anew.

### Messages to other people

On a server with a chat bot (Microsoft Teams, Slack or Discord: [Running
Salsa](operator.md#agents)), the model's `message_person` tool sends a Salsa user a message in
the chat they linked in Preferences, with a link as a button: the manager who must approve
something, say. The policy decides it as `person.message`, and the built-in policy holds it for
the run's person, who confirms it in the panel, the Inbox, or their own chat. An admin can also
allow addresses outside Salsa's users (`[teams] other_recipients`); anyone else is refused before
anything is held. It is audited (`person.messaged`, to whom and its length). MCP clients don't
have the tool: it is a run's alone.

### With the keyboard

The session keeps Tab, so leave it with the escape chord (Ctrl+Alt+Shift+Enter by default), Tab
to **Agent** and press Enter: the panel opens with the focus on the task. While a run goes, Tab
reaches **Confirm** and **Decline**, and Shift+Tab reaches **Stop**.

## Skills: teaching a task once

A skill is a task you taught Salsa: its name, a line of description, its instructions in
Markdown (the steps, as you would write them for a colleague), the names of its inputs (what each
run fills in) and the targets it may use. **Skills**, in the navigation, lists yours.

**Three ways to make one,** all in **New skill** (nothing is saved until you choose **Create**):

- **Write it.** Fill in the fields. A name that isn't a target you may use is refused, so a
  mistyped one isn't saved.
- **Describe the task in your own words** and choose **Write the skill**: your provider's model
  fills in the dialog, and may ask up to five questions about what your words leave open. It
  doesn't guess: a question you leave open is one the agent asks you when a run comes to it.
  Answer what matters and choose **Rewrite the skill**. What changes is listed, and **Undo** takes
  it back.
- **Do it once.** Open a desktop target, choose **Teach a skill** from its **Session menu**, and
  do the task as you always do it. A strip over the screen counts your steps (clicks, drags, what
  you type, keys; at most 90), with **Stop** and **Cancel**. **Stop** opens **Draft a skill from
  what you did**, which lists the steps, each click with the part of the screen it was on. There
  you **Leave out** a step that was a slip, name a typed value that changes each time
  (`Change number`), which becomes the skill's input, and may answer **What is this task, in your
  own words? (optional)** (what the screen can't show: how you choose, what you check, when the
  agent should ask you).
  **Draft the skill** sends the steps, with the screens you did them on, to your provider's
  model, and opens **New skill** with the draft and the model's questions.

**What you typed while teaching is secret until you say otherwise.** Everything you typed starts
ticked as **Secret**: it isn't sent to the model, Salsa covers it with grey on the screens it
sends, and the skill has the agent ask you to sign in instead. Untick what the skill should know
(a user name, a search term); leave a password or a code ticked. Two cautions:

- **The covering misses some.** It covers the field you typed in and the same letters in the same
  size anywhere else. It can miss the value in another size or font (a heading, the address bar),
  a code of one or two characters outside its field, and clicks on an on-screen keypad. In our
  own test with made-up values, 8 of 52 browser screens that had shown the value still did, and
  none of 90 terminal screens. **See the screens as they are sent** shows each one: look before
  you draft, and teach with a made-up value what must stay private.
- **No secrets: untick these N** unticks the steps whose text the screen seems to have shown, which
  Salsa judges by the picture. **One may be a password** (typed in the wrong field, or with Show
  password on): read the list, and **Make these N Secret again** takes it back.

**Using a skill.** In **Runs**, **New task** offers **Skill**: choose one, fill in its inputs,
choose a target and press **Start**. A target's agent panel offers the skills that work on that
target. Or just ask in words: a task started with no skill is told your skills' names,
descriptions and inputs, and when what you ask is one of them (`Restart nginx on web-1`), the
agent picks it, fills its inputs from your words, and asks you for one you didn't say. The run's
card says **From the skill NAME, version N**.

**Improving one.** Each **Change** is a new version, and a run keeps the version it started
from.

- **Improve the skill**, on an ended run's card, opens the skill: say what went wrong, or
  nothing, and **Rewrite the skill** has the model read that run's inputs and what happened in
  it, with your words. **What changes** lists each line that is new, gone or moved before you
  **Save**.
- **When you stepped in during a run** (you told the agent something or took over unasked, or took
  over where it was stuck), the run's card says **You stepped in during this run. The skill NAME
  can learn from it**. The skill never changes by itself. What you did on the computer isn't kept
  as steps, so say it in a note when you hand back.
- **Earlier versions**, in **Change**, lists the newest 20. The one you choose fills in the
  fields; **Save** makes it a new version.

A skill is yours. Others don't see it until an admin shares it with roles; then whoever holds one
starts runs from it, but only you and an admin change or remove it.

## Tasks from your own program

A program gives tasks to the agents Salsa runs, and gets each one's result:

```python
from salsa_sdk import Salsa

with Salsa() as salsa:
    run = salsa.start_run("Which version of Firefox is installed here?", target="desk-1")
    print(run.result(on_question=input))
```

`result` waits for the end, through restarts and dropped connections. Its handlers answer the
agent's questions and decide the actions the policy holds. The task shows in the app as any
other. Each SDK's README ([Python](../../sdk/python/README.md#install),
[TypeScript](../../web/packages/sdk/README.md#install)) says how to install it and has the rest,
and `sdk/python/examples/task.py` and `web/packages/sdk/examples/task.ts` are whole programs.

### What has to be there first

The program signs in with an agent file (`$SALSA_AGENT_FILE`). Beside `salsa serve --dev` it
needs none: it finds the dev agent's. Otherwise an admin's **Agents**, **Add an agent**
downloads one, or, in a shell on the server:

```sh
salsa principal keygen ci.pem >ci.jwk
salsa principal add ci --jwk ci.jwk --role ops
```

with an agent file beside the key: `{"url": "https://NAME", "principal": "ci", "key_file":
"ci.pem"}`. (After the quick start, run `export SALSA_STATE_DIR=~/.salsa/state` first, so that
the commands reach the server's own store.)

Four things have to be there before the first line works: the principal, the target, a role that
both have, and a [model provider](admin.md#model-providers) that one of its roles may use. On the
server,

```sh
salsa principal check ci --target desk-1
```

says which are, and for each that is missing what to do about it, in the order to do it:

```text
principal  ok       ci, whose key is EqGWOTYF4z_FE_WDpgrlVHFvFMQfEiGuUWcbaq8pV0o
target     ok       desk-1
role       missing  ci has ops, and desk-1 admits desks. Give ci a role it admits, and with it all else that role may use: salsa principal grant ci desks
provider   missing  no LLM provider is set up, which only the tasks it gives Salsa's agents need. In the app: Agents, Model providers. Here, with its API key on stdin: salsa provider set NAME --kind KIND --model MODEL --role ops
```

It exits 0 once nothing is missing. In the app, **What it needs** in the principal's row, under
**Agents**, says the same, with a button to each mend. The program itself hears less: a refusal
says that it may not use the target, its own roles, and that command for its admin, and never
whether the target is there.

### The run's recording

Each session a run opened is recorded. `run.info["sessions"]` lists them (in TypeScript,
`run.info.sessions`), each with its `recording`, an id:

| Python (`salsa.api.…`) | TypeScript | What it gives |
|---|---|---|
| `recording_get(id)` | `recordingGet` | How long it is |
| `recording_cast(id)` | `recordingCast` | A terminal's, as an asciicast, which `asciinema play` plays |
| `recording_records(id)` | `recordingRecords` | Any session's in Salsa's own format, which `<salsa-player>` draws in a page of yours ([Recordings](embedding.md#recordings)) |

A person opens the same recording in the app, at `/app/recordings/ID`.

### From another language, or curl

The same is a handful of REST operations of `api/openapi.json`, each request signed with the
principal's key:

| Operation | Request | What it does |
|---|---|---|
| `run_create` | `POST /api/v1/runs` | Starts a run: the task, the target (or `targets`, up to 8), the provider, and a skill with its `inputs` |
| `run_events` | `GET /api/v1/runs/ID/events` | The events after the last one you read, waiting up to 25 s for a new one: a stream of long polls |
| `run_message` | `POST /api/v1/runs/ID/messages` | Your words, at the model's next turn. A run that is `asking` goes on with them; one that is `sleeping` wakes |
| `run_confirmation`, `run_decide` | `GET`, `POST /api/v1/runs/ID/confirmations/AP` | All that a held action does; then confirm or decline it |
| `run_ask_again` | `POST /api/v1/runs/ID/ask-again` | Holds anew an action that nobody confirmed in time (the run's `lapsed` says what) |
| `run_wake` | `POST /api/v1/runs/ID/wake` | A sleeping run checks and looks now |
| `run_done` | `POST /api/v1/runs/ID/done` | A run that is `asking` ends done, its `answer` its summary |
| `run_stop` | `POST /api/v1/runs/ID/stop` | Stops it |
| `run_list` | `GET /api/v1/runs` | Your runs |

Skills are there too: `skill_list`, `skill_get`, `skill_put`, `skill_delete`, `skill_versions`
and `skill_draft`.

`salsa headers METHOD URL` prints the two headers that sign one request, for curl's `-H @-`; the
`salsa` binary runs on any Linux computer, with no server there. This is a whole task with curl
and jq (`sdk/curl/task.sh`):

```sh
SALSA=$(jq -r .url "$SALSA_AGENT_FILE")
# A certificate of the server's own, if the agent file names one, as a path beside the file.
ca=$(jq -r '.ca_file // empty' "$SALSA_AGENT_FILE")
[[ -z $ca || $ca == /* ]] || ca=$(dirname "$SALSA_AGENT_FILE")/$ca

call() { # METHOD PATH [JSON]: one request of the API; its answer, or its error and a failure: 2 if none came
  local answer
  if answer=$(salsa headers "$1" "$SALSA/api/v1$2" |
    curl -s --fail-with-body ${ca:+--cacert "$ca"} -X "$1" -H @- ${3:+--json "$3"} "$SALSA/api/v1$2"); then
    printf '%s\n' "$answer"
  else
    jq -r '"\(.code): \(.detail)"' <<<"${answer:-$NO_ANSWER}" >&2
    [[ -n $answer ]] && return 1 || return 2
  fi
}
NO_ANSWER="{\"code\": \"unreachable\", \"detail\": \"$SALSA doesn't answer\"}"

# With a key of its own, the start sent again after an answer that never came is the same run.
task=$(jq -n --arg target "$1" --arg task "$2" --arg start_key "task-$(date +%s)-$RANDOM$RANDOM" '{$target, $task, $start_key}')
run=$(call POST /runs "$task") || {
  (($? == 2)) || exit 1
  sleep 2
  run=$(call POST /runs "$task")
}
run=/runs/$(jq -r .id <<<"$run")
after=
while true; do
  # The answer comes as soon as something is new, or after 20 s with nothing.
  news=$(call GET "$run/events?${after:+after=$after&}wait_ms=20000")
  jq -r '.events[] | "  \(.kind): \(.text)"' <<<"$news"
  after=$(jq .after <<<"$news")
  case $(jq -r .run.state <<<"$news") in
    asking)
      jq -r '.run.answer' <<<"$news"
      read -rp '> ' reply
      call POST "$run/messages" "$(jq -n --arg text "$reply" '{$text}')" >/dev/null
      ;;
    waiting)
      read -rp 'Let it? [y/N] ' reply
      [[ $reply == y ]] && decision=confirm || decision=decline
      call POST "$run/confirmations/$(jq -r .run.waiting <<<"$news")" "{\"decision\": \"$decision\"}" >/dev/null
      ;;
    done | failed | stopped | budget | killed)
      # Its last event is `ended`, whose text is the result, or why there is none.
      jq -r '.events[-1].text' <<<"$news"
      jq -r '.run.sessions[] | "recording: \(.recording)"' <<<"$news" >&2
      break
      ;;
  esac
done
```

A program in a language with no SDK signs for itself: it gets an access token from `POST
/oauth/token` with the client's assertion (RFC 7523), and sends each request with `Authorization:
DPoP TOKEN` and a `DPoP` proof of its own (RFC 9449, ES256). `sdk/python/src/salsa_sdk/_http.py`
does all of it in one file.

#### Starting it once

An answer can get lost on its way: the network breaks, a proxy gives up, the server restarts.
Then nobody knows whether the run started. Send a `start_key` with the start, any name of your
own that is new for each task (1 to 128 letters, digits, `.`, `_`, `:` and `-`), and send the
same request again:

- **201** is a run started now; **200** is the run that an earlier request with this key started,
  as it is now, ended or not. Either way there is one run, on any node and after a restart.
- **409** `precondition_failed` is a key already used for something else (another task, target or
  provider); it names that run.

A key is yours alone and is kept as long as its run. The app sends one with every Start, so Start
pressed again after no answer never runs a task twice. The SDKs send one too and try again by
themselves for half a minute; give `start_run` a `start_key` of your own (`startKey` in
TypeScript) when your program may itself be stopped and run again.

### Being told when a run needs a person, or ended

A program that waits in `result` needs nothing more. One that starts a run and goes on with other
work can be told, by a request to an address of its own. The server's operator names the address
in `salsa.toml`:

```toml
[[webhook]]
principal = "portal"                       # the service principal whose runs these are
url = "https://portal.example.com/salsa"   # https, or http to this machine's own loopback
secret_file = "portal-webhook"             # a file with a secret both of you hold
```

`(umask 077; echo "whsec_$(openssl rand -base64 32)" > portal-webhook)` makes the secret. Salsa
reads the file at its start, so restart it after a change. Nobody sets an address through the API
or in the app: Salsa calls only what its operator wrote.

Each message is a `POST` of JSON:

| `type` | When | Its `data` |
|---|---|---|
| `run.needs_person` | A run waits for a person | The `run`, its `target`, and `need`: `reply` (its agent asks you something: `run_message` answers it), `confirm` (an action waits for your decision: `approval` is what `run_decide` takes), `approver` (an action waits for an approver, not for you: `url` is its page) or `request` (its agent asks a person to take over the session `handle`, for a sign-in, say) |
| `run.state` | A run ended | `state`: `done`, `failed`, `stopped`, `budget` or `killed`. With `done`, `unfinished: true` says that the run's last change failed though its agent says it is done, as **Unfinished** does in the app: the run's `failed_step` (`run_list`) has the step, with `unanswered: true` when it was never done because nobody confirmed it in time |
| `events.missed` | Your program was away for more than a day, or for more than 256 events, and Salsa gave some up | Read your runs again (`run_list`). It comes before the messages after the gap |
| `server.disk` | Only with `server = true` in the table: the disk with a node's recordings is nearly full, or full within two days at its pace | The `node`, `free_bytes`, `total_bytes` and `full_in_hours`; its `url` is an admin's Operations page |

`url` is where to read the rest, as the principal. A message has ids and states alone: no task,
no word of the agent's, no command and no picture, so that nothing of the desktop passes through
a receiver's logs.

**Check each one before you believe it.** Salsa signs as [Standard
Webhooks](https://www.standardwebhooks.com) has it, so its libraries check the messages too. With
the SDK (`sdk/python/examples/webhook.py`; in TypeScript, `web/packages/sdk/examples/webhook.ts`):

```python
import sys
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path

from salsa_sdk import SalsaError, read_webhook

port, secret_file = sys.argv[1:]
secret = Path(secret_file).read_text()
seen = set()


class Receiver(BaseHTTPRequestHandler):
    def do_POST(self):
        body = self.rfile.read(int(self.headers["Content-Length"]))
        try:
            message = read_webhook(body, dict(self.headers), secret)
        except SalsaError as e:
            self.send_error(401, str(e))
            return
        # The receipt first, then the work: Salsa waits 10 seconds, then sends it again.
        self.send_response(204)
        self.end_headers()
        if self.headers["webhook-id"] in seen:
            return
        seen.add(self.headers["webhook-id"])
        data = message["data"]
        what = data.get("need") or data.get("state") or "read the runs again"
        # Done, its agent says, but its last change failed: look at it before you go by it.
        what += " unfinished" if data.get("unfinished") else ""
        print(message["type"], data.get("run"), what, flush=True)

    def log_message(self, *args):
        pass


HTTPServer(("127.0.0.1", int(port)), Receiver).serve_forever()
```

Answer with a 2xx status within 10 seconds. Anything else, and Salsa sends it again, after 1
second, then 2, up to every 30, for a day, and the later ones wait behind it. So a message may
come twice: its `webhook-id` is then the same. Salsa's log says `webhook failing` with the reason,
once, and `webhook resumed`. After a restart of Salsa, it goes on from the last one you took.

**When the principal goes.** Killed (`salsa agent kill`, or **Kill** in the app), its runs end
`killed`, and you are told of each. Removed, its webhook sends nothing more from that moment, not
even what waited. The table names the principal, so one added later under the same name is told
of its own runs there: take the table out of the config with the principal.

A program with no address Salsa can reach asks instead: `run_events` for one run, or, for a
principal that the server's `[embed]` names, [the events
stream](embedding.md#following-what-happens-the-events-stream) for all of them.

## Your own agent loop: the SDKs

If you write your own computer-use loop with Anthropic's, OpenAI's or Google's API, the Python
SDK points it at a Salsa desktop ([its README](../../sdk/python/README.md); from the repository,
`pip install "./sdk/python[anthropic]"`, or `[openai]`, `[gemini]`). Each adapter turns the
model's computer calls into Salsa's own `act`, the one MCP hosts use, so the policy, the
confirmations, the recording and your take-over apply as to any other agent:

| Vendor | Adapter | What it is |
|---|---|---|
| Anthropic | `ClaudeComputer` | The computer toolset, or the older `computer_20251124` tool. Old screenshots are cleared by the API, never pruned from your history |
| OpenAI | `computer_tool`, `SalsaMCPServer` | An Agents SDK `Computer` for the desktop, and Salsa's shell and file tools as its MCP server |
| Google | `GeminiComputer` | The Interactions API's computer use, desktop environment |

`sdk/python/examples/` has a loop for each (`claude_desktop.py --target dev-vnc 'TASK'`). The SDK
signs in with an agent file, as `salsa exec` does: beside `salsa serve --dev`, the dev agent's,
which acts for you; otherwise a service principal's.

**Stepping in on your own loop.** With `--dev`'s agent, the app's **Inbox** lists the session.
**Watch** shows the model working. **Pause** and **Take over** stop it before its next
turn runs: the loop says it waits, and once you **Hand back**, the model sees the screen again
(Claude and Gemini are also told their turn didn't run). An action the model itself flags (an
OpenAI safety check, a Gemini `require_confirmation`) waits in the Inbox until you **Confirm** or
**Decline** it. A service principal acts for no person, so its flagged actions wait for an
[approver](admin.md#approvers).

**From TypeScript,** `@salsa/sdk` ([its README](../../web/packages/sdk/README.md)) is the same
SDK on Node, without the vendors' adapters: your loop calls the model, `Salsa.connect()` signs in
with the same agent file, `salsa.api` and `salsa.mcp` reach Salsa, and a `Desktop`'s acts wait
for your confirmations and your hand-back as the Python SDK's do.

## Sandboxes

An agent that makes its own machine (an E2B desktop, say) opens it through Salsa, and you watch
and take it over as on any target. The server's `[sandboxes]` lists where sandboxes may be
([WebSocket targets and sandboxes](../server-reference.md#websocket-targets-and-sandboxes)); without it, agents can
open none (`target_denied`).

- **For one session:** `session_open` with `ephemeral` in place of `target`: its `kind` and
  `url`, such as an E2B desktop's noVNC relay:

  ```json
  {"open_key": "e2b-1", "ephemeral": {"kind": "vnc", "url": "wss://6080-SANDBOXID.e2b.app/websockify"}}
  ```

  Salsa registers an `sbx-…` target for it, and removes it when the session ends (or at its
  `ttl_ms`, an hour by default). An `ephemeral` carries no secret, so it suits a sandbox with
  public traffic and no VNC password. It is the only way for an app that signs in over OAuth
  (Claude Code, claude.ai), and an app whose grant names targets has none.
- **A private sandbox** (E2B's `allowPublicTraffic: false`) wants its traffic access token in
  every request: register it over REST first, with the token as a header, then open it by name.
  The REST API takes service principals and `--dev`'s agent, not apps that sign in over OAuth.

  ```
  POST /api/v1/targets
  {"name": "sbx-e2b-1", "kind": "vnc", "url": "wss://6080-SANDBOXID.e2b.app/websockify",
   "headers": {"e2b-traffic-access-token": "…"}, "password": "…", "ttl_ms": 3600000}
  ```

  The token and password stay in Salsa's memory only, and `DELETE /api/v1/targets/sbx-e2b-1`
  removes it. From a shell, `salsa sandbox add` does the same as the agent file's principal, and
  reads each value from stdin, so a coding agent pipes it from a variable and the token never
  enters its command line or its model's context:

  ```sh
  printf '%s\n' "$E2B_TOKEN" | salsa sandbox add sbx-e2b-1 --kind vnc \
    --url wss://6080-SANDBOXID.e2b.app/websockify --header e2b-traffic-access-token
  salsa sandbox remove sbx-e2b-1
  ```

  One line of stdin per `--header`, in their order, then one for `--password`. Only the principal
  that registered a sandbox sees it.
- **An SSH sandbox** (E2B's recipe: `websocat -b --exit-on-eof ws-l:0.0.0.0:8081
  tcp:127.0.0.1:22` in the sandbox, reached at `wss://8081-SANDBOXID.e2b.app/`) also needs its
  `user` and `host_key_sha256`, and a `name` known in advance: its sshd must trust Salsa's user
  CA for the principal `NAME/USER`. Registering it answers both (`principal`, `user_ca`); a
  login it refuses says so.

**Sessions suspend and resume.** Any agent session with no call for its `idle_ttl_ms` (ten
minutes by default), while the agent holds it and no one watches it, suspends: it drops its
connection and keeps its handle, and its jobs keep running. The next call reconnects it, and its
result says `resumed=true` (over REST, the header `Salsa-Resumed: true`); the agent looks again
before it acts on a desktop. Watching reconnects it too. A session suspended for a day ends. A
session whose connection is lost (its sandbox paused by its provider, its target restarted)
suspends the same way, at once: a call that was waiting on it answers `target_unavailable`, and
the next call reconnects it.

**One desktop at a time on Windows.** Windows gives an account one desktop, so a second sign-in
over RDP ends the first. When someone else signs in to the account of an agent's session, the
session suspends and pauses, asking for a person: the agent's calls answer `paused` until the
person hands it back. Salsa's own runs take turns instead: one started while another run has the
target's desktop opens it when that one ends, and its steps say what it waits for. For agents
that work at the same time, add a target for each, with an account of its own.

## Confirmations

The built-in policy lets an agent do whatever its person may, and holds its commands, sudo, job
input and file writes, and on desktops its pointer and keyboard, on targets tagged `prod`, until
that person confirms. An operator's own policy can hold, allow or deny by target, action, command
and more ([Agent policy and confirmations](../agent-reference.md#agent-policy-and-confirmations)).

![An agent's run, overseen: a person gives a task; each of the agent's actions goes to Salsa's policy, which allows it, denies it, or holds it until the person confirms or declines; the person can watch, take over and hand back; every call, screen and decision is recorded](../images/agent-run.svg)

- **Where you confirm.** The app's **Inbox**, in its navigation, counts the calls waiting for you
  wherever you are in the app, and lists each: the agent, the action, the target and the command
  (or a desktop action's screen, with a numbered mark where it acts), why in the agent's own
  words, and the model's safety checks. **Confirm** lets that one call run when the agent makes
  it again; **Decline** refuses it. A run of Salsa's own agent asks in its panel and in **Runs**
  too.
- **What the agent gets.** A held call answers the tool error `approval_required`, with the
  approval's id and a URL. Claude Code shows the URL and waits; an agent can call `wait_event`
  with the approval's id, then makes the call again.
- **The URL** opens that confirmation in the app (`/app/confirmations/ap-…`; signed out, through
  sign-in and back): what the agent wants to do and why, the screen for a desktop action, and
  when it expires. Opened again later, it says whether it was answered, used or expired.
- **A client that asks with a form of its own** (MCP's form elicitation) gets all of what is held
  in the form's message. Over 8,000 characters it gets `approval_required` and the URL instead,
  as nobody should confirm what they can't read.
- **In the API:** `approval_list`, `approval_get`, `approval_decide` and `approval_screen`.

## Watching and taking over

The app's **Inbox** lists each of your agents' live sessions, with what it is, its run's state
(or who is in control), and the agent's request for a person if it made one, which is also a card
at the top of the Inbox. (A service principal's are in an admin's
**Live sessions**.)

- **Watch** opens the session in a workspace tab of its own: a desktop live, with the agent's
  pointer, or a terminal job's output. A bar says `The agent is in control.`
- **What the agent does shows as it goes:** a ripple at each click, a drag's path, a scroll's
  direction, a chip for each key or chord (`Ctrl+S`) and for typing (`typed 5 characters`: never
  the text, nor a `type_secret`'s, which is `typed a secret`). **Follow along** in the bar slows
  the agent while any watcher has it on: each click, press, drag or scroll shows its spot first
  and goes 600 ms later. Nothing is refused.
- **Take over** gives that tab the keyboard and pointer (`You're in control.`). The agent's
  calls on the session then fail with `control_revoked`. On a desktop, a click or a key on it
  does the same (that click or key isn't sent), and Escape twice pauses the agent, unless you
  turned that off in Preferences.
- **Pause** stops the agent without taking control: its acting calls fail with
  `paused`, and its reads go on. **Resume** lets it go on.
- **Hand back** returns control. An agent that got `control_revoked` or `paused` calls
  `wait_event` with only the session's handle, which answers `lease_returned` with what you did
  (whether you took control, and how many keys and clicks, never which), the screen, and a new
  step. The agent's old steps no longer work, so it looks again before it acts.
- **When the policy asks for a watcher** (a permit annotated `@require_observer`, in the
  operator's policy), the calls it names fail with `observer_required` until the session's Watch
  tab is open and in view, and again once you put it behind another tab or close it. You needn't
  take over: watching is enough.
- **The agent's request for a person** shows under the bar, in Salsa's words and then the agent's
  own, and the tab says `waiting for you` while the request is open.

[![The Inbox lists an agent's open session on back-office. Watch opens the desktop: a terminal printing MCP tool calls beside a browser window where returns are being approved. The person presses Take over, rejects one return and presses Hand back; the terminal shows control_revoked, wait_event, lease_returned, observe, and the clicks go on.](https://github.com/merameclabs/salsa/raw/docs-media/agents-mcp.webp)](https://github.com/merameclabs/salsa/raw/docs-media/agents-mcp.webm)

An MCP client (a script here, not a model) drives a desktop through `salsa mcp`. The person finds
its session in the Inbox, watches, takes over, rejects a return by hand and hands back; the
client's call in between is refused with `control_revoked`, it waits with `wait_event`, and goes
on. Real time. The client's terminal is on the desktop it drives only so that one picture shows
both.

**From code.** A link to `/app/sessions/HANDLE?kind=desktop` opens the watching tab. Over REST,
`agent_session_list` lists your agents' sessions and `agent_session_lease` (`POST
/api/v1/me/agent-sessions/{handle}/lease`) pauses, takes over and hands back. An agent on REST (a
service principal's, or `--dev`'s) waits for the hand-back with `POST
/api/v1/sessions/HANDLE/wait` (`wait_event`) and asks for a person with `POST
/api/v1/sessions/HANDLE/request-human` (`request_human`, `{"kind": "login", "reason": "…"}`); the
Python SDK has both as `salsa.api.wait_event` and `salsa.api.request_human`.

[Watching and taking over](../agent-reference.md#watching-and-taking-over) has the details.

## Stopping an agent

- **Kill** in the app's **Your agents** (`/app/me/agents`) stops an agent of yours at once: its
  calls are refused (`agent_killed`), its sessions close and its jobs on targets stop. **Lift the
  kill** undoes it; nothing restarts.
- **Revoke** in **Connected apps** ends an app's access: its tokens are refused at their next
  request and its sessions close. It must be allowed again to come back.
- **An agent with an agent file** (`salsa mcp`, `salsa exec`, the SDKs) acts for no person, so
  it isn't in Your agents: an admin has its **Kill** in **Agents**, with
  **Remove** in the row's **⋯** menu.
- **On the Salsa host,** an administrator stops any agent by its id with `salsa agent kill ID`
  (and `salsa agent lift ID`).
- **A run of Salsa's own agent** has **Stop**, in its panel and on its card in **Runs**.

See [Stopping agents and limiting them](../agent-reference.md#stopping-agents-and-limiting-them).

## What is recorded

Every agent session is recorded, as every person's is: each call and the reply the agent got,
byte for byte, its jobs' output, and on a desktop the images it was sent. (The one exception is a
live view's `live_view_ticket` calls, whose replies hold a ticket.)

- **Recordings** in the app (`/app/recordings`) lists yours, with each one's kind (Terminal,
  Agent or Desktop) and who opened it. A recording's page plays a terminal session as a
  transcript, each command and what it printed, and a desktop session in the desktop player, with
  the agent's calls beside the desktop.
- **`salsa recording export ID --format trajectory`** writes an agent session's calls and
  approvals, a line each, for your own tools ([Recordings](../recordings.md#recordings)).
- **The audit log** (`salsa audit list` on the host) has who allowed which app
  (`consent.granted`), each session opened and closed, each policy decision (`policy.decided`),
  each confirmation (`approval.decided`), each change of a session's lease (`session.lease`: a
  pause, take-over or hand-back), each request for a person with its reason
  (`session.human_request`), each kill, and for Salsa's own runs `run.started`, `run.message`,
  `run.lapsed` and `run.ended`.
- **OpenTelemetry:** when the server's operator has named a collector, each call is also a span
  there (`execute_tool shell_run`), with the tool, the session and how it ended, and never its
  arguments or its result. Send your trace context with a call and its span is a child of yours:
  the `traceparent` header on a REST call, `params._meta.traceparent` on an MCP
  one ([Telemetry and flight records](operator-records.md#telemetry)).

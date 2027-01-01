# Design: agent surface

How an AI agent uses computers through Salsa, and how a person stays in charge of it: the ways in,
who an agent is, the tools and their rules, policy and confirmations, the person's lease, what is
recorded. It describes Salsa as it is; [§15](#15-designed-not-built) lists what is designed and
not built. [Directing agents](../guides/agents.md) is the guide to using all of this, and
`api/mcp-tools.json` and `api/openapi.json` are the contracts.

The section numbers are cited from the code and from the other design pages.

## 1. Ways in

| Way | For | Notes |
|---|---|---|
| **MCP over HTTP** (`POST /mcp`) | Hosted MCP clients such as Claude Code and claude.ai | The client signs in with OAuth as the person who allows it, and acts for that person. Stateless, MCP 2026-07-28 |
| **`salsa mcp`** (MCP on stdin and stdout) | An MCP host on another machine | Takes a service principal's agent file, and holds its DPoP key locally |
| **`salsa exec TARGET -- COMMAND`** | A coding agent's own shell tool | Models already know a shell; Salsa adds identity, policy and the recording. `salsa agent-guide` prints a snippet for the agent's `CLAUDE.md` or `AGENTS.md` |
| **REST** (`/api/v1`, OpenAPI 3.1) and the generated Python and TypeScript clients | Programs | The same sessions and tools; also approvals, kills, sandbox targets, recordings and runs |
| **Vendor adapters** ([§13](#13-vendor-adapters-and-salsas-own-runner)) | Anthropic's, OpenAI's and Gemini's computer-use APIs | In the Python SDK |
| **Agents in the app** ([§13](#13-vendor-adapters-and-salsas-own-runner)) | A person who gives a task in Salsa itself | Salsa runs the model's loop, under the same policy |

**MCP versions.** `/mcp` serves 2026-07-28: stateless, with server-minted handles as tool
arguments, `input_required` results for confirmations, URL and form elicitation, and
`x-mcp-header`. A client whose first request is `initialize` (2025-11-25 or 2025-06-18: VS Code,
Cursor, the MCP SDKs' older clients) is served its tools too, still statelessly: there is no
`Mcp-Session-Id`, a held call answers `approval_required`, and there is no live view. Over HTTP
such a client needs a bearer token; `salsa mcp` fronts the same older versions for service
principals, and turns `input_required` into the host's `elicitation/create`.

## 2. Principals and auth

**Who an agent is.** Every call is made by one of:

| Principal | Credential | Acts for |
|---|---|---|
| Service principal (`sp-…`) | `private_key_jwt` at `POST /oauth/token`, then an access token bound to a DPoP key; a fresh proof with every request | Itself. No person's Inbox lists its sessions; admins see them in Live sessions |
| Hosted MCP client (`mc-…/for:u-…`) | A bearer client token from the OAuth authorization-code flow | The person who allowed it, with that person's targets, or fewer if they narrowed the grant |
| Connector token (`ct-…/for:u-…`) | A static token a person mints, for 5 minutes to 24 hours, scoped to tools and at most 32 targets, revocable | That person. For API-side connectors that can't sign in |
| Run (`ru-…/for:u-…`) | None of its own: Salsa's runner, talking only to the edge | The person who started the run, on the run's targets |

In `--dev` there is also the dev principal, whose key is made at each start.

**Salsa is the MCP authorization server** in login mode:

- **Registration** is by Client ID Metadata Document, or an admin's pre-registration. There is no
  dynamic client registration.
- **A client's metadata is fetched only through the dialer's egress,** the process that checks
  every address Salsa connects to: one `GET` over TLS, no redirects, 200 and JSON only, at most
  5,120 bytes, within 5 s, and nothing cached.
- **Tokens** live 10 minutes (access tokens and client tokens alike). An agent's access token is
  signed by one node and verified by every node of the instance
  ([reliability-and-scale.md](reliability-and-scale.md), "Several nodes", point 3).
- **Consent** is per person and per client, kept by Salsa, shown before a client's first token and
  revocable in the app; revoking refuses the client's tokens at their next request and closes its
  sessions.

**Fixed caps on hosted principals** (clients, connector tokens and runs), checked before the
policy, which can add limits and never lift these:

- no `sudo_secret_ref` and no `type_secret`: a hosted client never causes a vault secret to be
  used;
- a connector token calls only `session_open`, `session_close` and those of `shell_run`,
  `shell_write`, `fs_read`, `fs_write` and `wait_event` it was scoped to. It never gets a desktop:
  API-side connectors pass text only.

**On the target,** an agent's SSH session uses a short-lived certificate whose key ID is
`agent:ID/s:SESSION`, so the target's own log names the agent and the session.

## 3. Handles, steps, idempotency

**Handles.** `session_open` returns a handle, `sh-` and 24 hex characters. It is a reference, not
a credential: a session is found only by the principal that opened it, in the run that opened it,
and anyone else's handle is as if it didn't exist. So a prompt-injected chat can't drive a session
that Claude Code opened. `handle` is a top-level argument of every other tool, mirrored in a
header (`x-mcp-header`), so that a node can carry a call to the session's node.

**Runs and lanes.** `run_id` is `LANE` or `RUN/LANE`. A session belongs to the RUN of the call
that opened it (none is the unnamed run); an unguessable RUN keeps a session to that run. Subagents
that share a handle each take a `RUN/LANE` of their own.

**Steps.** Every result carries `step`, `E.F.S`: the input lease's epoch, the frame of the newest
observation the lane was shown (0 for shells and files), and a count of the lane's actions. An
acting call may name the step it was based on; one whose epoch is no longer the lease's is refused,
so nothing decided before a person took over runs after it. Reads never change a step.

**Execute-once.** An acting call's key is its lane, tool, `step`, `call_id` and the hash of its
other arguments. A repeat of a call in progress or remembered returns the first result
(`replayed=true`) and runs nothing. A client that sends a `call_id` can repeat on purpose (`Tab`,
`Tab`) by changing it; one that sends neither gets the same protection for 2 s. Only a call that
succeeded is remembered.

**Staleness** (desktops over MCP). The first act after the lane is shown a screen is checked
against it before any input: the screen's size, and the 64-pixel tiles under the act's targets,
after a drain of at most 300 ms, without what was animating. If they differ, nothing runs, and the
result is `stale_observation` with the screen as it is now. Shell and file calls are never checked
this way.

**Opening is idempotent.** `session_open` requires an `open_key`; the same key in the same run
returns the same session (`created=false`), and concurrent opens with one key make one session.
A retry never leaks a session.

**A dropped call is a cancelled call.** When the client goes away, an act stops and releases the
keys and buttons it holds. A shell job is never killed by this: it runs on.

**Order.** A lane's acting calls run one at a time, in arrival order, and a desktop runs one act
at a time whatever the lane. A call waiting for a confirmation holds no lane.

## 4. Results, errors, annotations

**Results** are for a model. `content` is the image, if any, and one line of text, such as
`step=… frame=… image=1366x768 screen=1920x1080 events=…`, with a job's output under it.
Everything the model needs is there, because many hosts show their model nothing else.

`structuredContent` (the same members, as JSON) is sent only to a caller that asks:
`"salsa/structuredContent": true` in the request's `_meta`, or the header
`Salsa-Structured-Content: true`, which `salsa mcp --structured` sends. No tool declares an
`outputSchema`, because several hosts then give their model the JSON in place of the text, at
two to four times the tokens and, in one, without the desktop's picture.

**Errors** are tool results with `isError: true`, whose line has Salsa's code, whether a retry
can help, and what to do next. The codes an agent meets:

| Code | Meaning |
|---|---|
| `policy_denied` | The policy says no. Don't retry |
| `approval_required` | Held for a person: wait with `wait_event`, then make the same call again |
| `observer_required` | The policy wants a person watching this session |
| `control_revoked`, `paused` | A person holds or paused the session: wait for `lease_returned` |
| `stale_observation` | The screen changed under the act; nothing ran; the new screen is attached |
| `agent_killed` | A person stopped this agent. Not retryable |
| `rate_limited` | A `[limits]` budget is used up; `retry_after` says how long |
| `session_expired`, `target_unavailable`, `precondition_failed`, `out_of_bounds`, `invalid_request`, `not_found`, `forbidden` | As named |

A job still running, a lease handed back and a display that changed size are not errors: the
first is a status (`running`), the others arrive as events.

**Annotations** are per tool and truthful ([§12](#12-mcp-tools)): `session_open`, `shell_run`,
`fs_write`, `act` and `request_human` are `idempotentHint: true`, which execute-once makes so. Descriptions stay under 2 KB, since some
hosts cut them there.

## 5. Waits and timeouts

- **The cap.** No call waits longer than 25 s. A call that would returns what it has: a job's
  `status=running` with its `next_offset`, or a still-pending approval, and the agent goes on with
  `wait_event`.
- **Per host.** The cap is lowered by the client's name (`clientInfo.name` in `_meta`). One is
  built in: `mcp`, the Python `mcp` package's default name, waits at most 4 s, because the OpenAI
  Agents SDK gives up after 5. An operator sets any client's cap with `[[mcp.client]]`, from 1 to
  25 s. The name is self-reported, so a cap is a courtesy to the host and never a security
  decision.
- **Progress.** A `tools/call` with a `progressToken` is answered as an SSE stream with a progress
  notification every 3 s, then the result.

## 6. Desktop: observe and act

**The image profile** is fixed at `session_open`: the largest image, 1366×768 unless `image`
says otherwise (200 to 2000 on each side). Every observation is the screen scaled into it, as a
PNG. A PNG over `max_bytes` is sent as a JPEG instead (quality 75, then 50, then 25), and left out
only if it is over as a JPEG too; every place that carries the image names its media type.

**An observation** says: the frame, the image's and the screen's sizes, the pointer, `events`
(`unsolicited_change`, with the rectangle that changed outside the agent's own acts, and
`display_changed`), `active_regions` (what animates, each with a rectangle and its `hz`), and
`silent_ms` when the desktop has stopped answering. A blinking caret is neither an event nor an
active region.

**Spending fewer tokens:** `if_changed_since: frame` returns no image while the screen is
unchanged, and is opt-in so that a model whose host cleared its context isn't left blind; `region`
zooms into part of the screen at full detail, and is never a coordinate frame; `return: crop` on
an act returns the area around the pointer; `return: none`, nothing.

**Coordinates.** `space` is `image` (the default: the whole-screen image's pixels), `screen` or
`norm1000` (0 to 999 on each axis). The server maps them, with the same integer formulas wherever
they are used.

**Actions.** One `act` takes 1 to 32, run in order: `move`, `click` (button, count 1 to 3),
`down`/`up`, `drag` (a path of up to 64 points, with a dwell), `scroll` (wheel notches), `key` (a
chord such as `ctrl+shift+t`), `key_down`/`key_up`, `type`, `type_secret` and `wait`. If any is
invalid, none runs. What an act still holds at its end is released. Options: `justification`,
which the person asked to confirm sees, as the agent's words; `model_safety`, the model's own
safety checks, which always hold the act for confirmation and come back as `acknowledged`.

**Settling.** An act returns the screen once it has settled: by default a change, then 300 ms
without one (`settle{until: change_then_quiet | quiet | change, min_ms, quiet_ms, timeout_ms,
ignore[]}`), with `settled=false` at the timeout (2 s by default). Change is measured on 64-pixel
tiles of the composed picture; what was already animating doesn't hold a settle; a picture that is
one flat colour (Windows while it logs on) isn't settled. `observe` settles when asked, and the
open always.

**Pacing: the ack floor.** Under `[recording] agent_rate = "paced"` (the default), an agent's
desktop that no one watches is drawn about twice a second instead of thirty times, so a clock or
a spinner costs the host, the adapter, `salsa frame` and the recording little. It runs at full rate while a call
needs it (an act from its turn to the end of its settle, an observe's settle, the open) and
while anyone watches. A plain `observe` holds nothing: its picture is at most about 500 ms old.
[display-and-media.md](display-and-media.md) §3 has the mechanics for RDP and VNC.

Two frames a second can't say how fast something moves, so when a place changes twice within a
second, and every 10 s while it goes on, the server takes a few frames at the host's rate on its
own. `active_regions`' `hz` is the higher of what it saw then and the changes it counted.

## 7. Shell and files

**`shell_run`** runs a command on an SSH target and waits up to `yield_ms` (25 s at most): `cmd`,
`workdir`, `env`, `login`, `shell`, `stdin`, `tty` (with `cols`, `rows` and `view`), `timeout_ms`,
`max_output_tokens`, `sudo`, `justification`. The result has the job, its status, its exit code
when it ended, the head and tail of its output and `next_offset`.

**`shell_write`** writes to a running job (`chars`, `eof`), signals its process group (`signal`),
or reads it. **`wait_event`** with a job and an offset waits for more output or the end. With
`view: screen`, either returns the terminal's screen as text, from the same emulator a person's
terminal uses ([terminal.md](terminal.md)): that is how an agent reads a TUI.

**How a job runs:**

- **A POSIX wrapper** on the target provides `workdir` and `env`: SSH's exec takes one command
  string, and `AcceptEnv` usually drops variables. Stdin is closed unless asked for.
- **Its own process group.** Each job starts under `setsid`, so a signal or a kill reaches the
  whole job and nothing else.
- **A spool on the target,** `$HOME/.salsa/jobs/JOB/` (mode 0700): the output and the exit code.
  Output is read by offset from there, so a job outlives the call, the session and a restart of
  Salsa, and is read back exactly.
- **Queued over the target's limit.** A session's jobs share one SSH connection; those over the
  target's `max_sessions` wait their turn.

**`sudo`.** `sudo: true` runs the command through the target's `sudo`, non-interactively unless
`sudo_secret_ref` names a vault secret. Then Salsa builds the `sudo` line itself, with a prompt
that holds a nonce made for that job, writes the secret only when exactly that prompt appears, and
keeps it out of the output. Hosted principals can't use `sudo_secret_ref` ([§2](#2-principals-and-auth)).

**Files** go over SFTP. `fs_read{path, offset, limit}` returns the content and the file's
`sha256`. `fs_write{path, content | edit{old_string, new_string, replace_all}, if_match}` writes
only if the file's hash is still `if_match` (`"absent"` to create one), so an agent never
overwrites what it hasn't read; the edit's semantics are the ones coding agents already use.

**A person in a job.** A tty job can be watched and taken over like a desktop
([§9](#9-human-in-the-loop)): the person types in the job's terminal, and the agent's calls are
refused meanwhile.

## 8. Safety

**Policy.** Every call that touches a target is one action, decided by a Cedar policy over the
agent, the target (with its tags) and the call:

`session.open`, `shell.run` (with the command), `shell.write`, `secret.sudo`, `file.read`,
`file.write`, `observe`, `pointer`, `keyboard`, `secret.type`, `annotate`, and two that belong to
Salsa's own runs, `person.message` and `guide.ask`.

A decision is allow, deny, or hold. Every decision is audited (`policy.decided`) with the hash of
the policy that made it, and never with a command, a path or a justification. A stored policy that
doesn't parse denies everything. `salsa policy set` replaces the policy, and it applies to the
next decision.

**Holds are narrow on purpose.** A permit annotated `@hold(…)` holds what it allows. Blanket holds
on everything "destructive" train people to confirm without reading, so the built-in policy allows
every action and holds only commands, sudo, job input, file writes, pointer and keyboard on targets
tagged `prod`, and any `type_secret` and any message to a person. A desktop act's decision also
knows the title of the window it lands in, where Salsa can read it, so a policy can hold one page
of one application.

| Annotation | Who decides | How |
|---|---|---|
| `@hold("confirm")` | The person the agent acts for | The client's own prompt (URL or form elicitation), the confirmation's page in the app, or the Inbox |
| `@hold("approver")` | Someone with the approver role who is **not** that person; always, for a service principal | The app only. A client's form never counts |
| `@hold("grace")` with `@grace("Ns")` | No one needs to | The call waits out its grace with its targets marked on the desktop; a person may stop it or let it go at once |
| `@require_observer` | — | The call goes only while a person watches the session in a visible tab; otherwise `observer_required`, before anyone is asked |

A held call answers `input_required`, when the client declared elicitation, or the error
`approval_required` with the approval's id and a URL. Where no approver can exist (`--dev`), the
answer is a refusal, never a silent wait. `model_safety` is a fixed rule beside the policy: it
adds a hold whatever the policy allows.

**Approval means "make the same call again".** The approval binds the principal, the run, the
handle, the tool and the hash of the arguments. With `input_required`, its state travels in the
client's `requestState`, sealed by the server; such a result is never remembered by execute-once.
A confirmed approval is used once, and expires after `[policy] confirm_ttl_s`.

**Approvals are bound to the screen.** An approval of a desktop act takes a fresh picture, shows it
to the approver with the act's targets marked, and binds the step and the hashes of the tiles under
those targets (an act of keys alone binds the whole screen, less what animates). At its turn the
confirmed act is checked against them: a dialog that changed from "Cancel" to "Delete" while the
approval waited runs nothing (`stale_observation`), and acting again asks again.

**`type_secret`** types a vault secret into a field without the agent ever seeing it:

- only a secret marked `typeable` and bound to the target, and its value is released once: it must
  be set again before it can be typed again;
- held for confirmation by the built-in policy; the person sees the field it will go into, and it
  is typed only if that part of the screen is still as they saw it;
- without a person only into a **field template**: a field a person once confirmed, which an
  admin then registered for the target. It matches when the field lies within the template's, the
  screen is the same size and every bound tile hashes as it did (the template-hash match). A
  policy names the template it lets through;
- the field is greyed in what the agent sees next, and blanked in the recording's playback.

**Stopping and limiting.** A kill (`salsa agent kill ID`, or **Kill** in the app) refuses the
agent's calls with `agent_killed`, ends those in flight, withdraws its approvals, closes its
sessions and stops its jobs by process group. The app's kill is applied at once on the node that
takes it; the CLI's, and every other node, by a poll every 100 ms. Kills never wait for a
step-up. `[limits]` gives every agent the same budgets (calls a minute, open sessions, running
jobs), its calls and sessions counted for the instance as a whole; over one, a call is
`rate_limited` with `retry_after`.

**Where a sandbox may be.** A target an agent registers itself ([§11](#11-targets-and-lifecycle))
is dialed only at the domains and CIDRs the operator lists in `[sandboxes]`, on top of the rules
that deny every target the unspecified, metadata, link-local, multicast and loopback addresses
and Salsa's own. Names are resolved and pinned at each connection, and one denied address denies
them all.

**Prompt injection.** MCP has no "untrusted" annotation, and labels are hygiene only. What Salsa
relies on is the policy, screen-bound approvals, the model's own safety checks carried into a
hold, and showing a person the agent's words as the agent's, never as Salsa's. Steps give
idempotency, not safety.

## 9. Human in the loop

**The lease** says who acts on an agent's session: the `agent`, no one (`paused`), or one
`person`. A watcher's **Pause**, **Take over** and **Hand back** move it.

- **When it leaves the agent,** the act in progress stops and releases what it holds before the
  change answers. While a person holds it every call of the agent's is `control_revoked`; while
  paused, acting calls are `paused` and reads go on.
- **During a take-over the agent sees nothing.** Its observations are refused, and a live view
  gets no picture or pointer, which also hides where the person typed. On a tty job taken over for
  a `login` or `2fa` request, the output written while the person held it is withheld from the
  agent's reads.
- **At the hand-back** the agent's old steps stop working, and `wait_event` with only the handle
  answers `lease_returned`: a new step, the screen, and `human_activity`, which counts the
  person's keys and clicks and never says which.
- **A person who walks away** hands back on their own after the server's lease idle time.

**`request_human{handle, kind: captcha | 2fa | login | approval | other, reason, timeout_ms}`** is
the agent asking. It pauses the session and answers at once; the agent then waits with
`wait_event`. A session has one open request at a time: `pending`, then `taken` at a take-over,
`done` or `declined` at the hand-back, `expired` after its timeout (10 minutes by default), which
gives the lease back. The reason is shown as the agent's words, after Salsa's own sentence for
the kind, because a model could use it to talk a person into something.

**`annotate`** lets an agent point: marks (a point, a box, a circle, a note) drawn over the
watchers' view, never in the desktop's pixels and never in an observation. It needs no lease, so
an agent can show a person where to type while they hold the session.

**Being told.** A person is told in the app (the Inbox, the tab's title), by web push and by mail
where configured, and in a chat they linked (Microsoft Teams, Slack or Discord, each a bot the
operator sets up), where a held confirmation can be confirmed or declined. A program is told by
webhook: `[[webhook]]` in the server's configuration names an address for one service principal,
which hears when one of its runs needs a person and when one ends. Only the operator's file can name an address, so nothing an agent or a page reaches
chooses where Salsa calls. Messages are signed as Standard Webhooks has it, and hold ids, a state
and a link alone.

## 10. Live view and the lite viewer

A person watches an agent's desktop in the app, with the same video or stills as any shared
session, and with the agent's pointer and what it does shown as it goes.

**In an MCP host that shows apps,** the live view comes to the conversation. To a client that
declares MCP Apps (`io.modelcontextprotocol/ui`), `session_open` and `request_human` link the
resource `ui://salsa/live-view`, and two **app-only** tools appear, which the model never sees:

1. The view's iframe makes a WebCrypto key and calls `live_view_ticket{handle, jwk}` through the
   host's bridge, so the ticket never enters the model's context.
2. The ticket is bound to that key, single-use, good for 60 s and **view-only**.
3. It opens `GET /swp/live`, a WebSocket that takes only such tickets and any `Origin` (a host's
   sandbox is on an origin of its own, often `null`). Cookies aren't used: they would be
   third-party there. Its slot is always a viewer and never takes the lease.
4. `lease{op: pause | take_over}` lets the person in the embed stop the agent. Both only pause:
   to take over, the view opens Salsa's own watch page in a new tab, with a sign-in of its own.
   The embed never controls the desktop.

A session that no person's page shows (a service principal's) gets no `lease` op and no watch
link, since nobody could end the pause: its view is view-only. A failed call shows Salsa's code
in the view and never the result's line, which can quote the agent's arguments.

## 11. Targets and lifecycle

**Targets** are the inventory's, by name, with the rights of the principal or of the person it
acts for. Left out of `session_open`, the answer names the caller's targets.

**Sandbox targets** are an agent's own: a sandbox it started elsewhere and wants to reach through
Salsa.

- Registered over REST (`POST /api/v1/targets`, with header values and a VNC password) or for one
  session by `session_open{ephemeral}`, which carries no secrets. SSH or VNC, at a `tcp://`
  address or a `wss://` URL (SSH or RFB inside a WebSocket, for sandboxes reachable only over
  HTTPS).
- Named `sbx-…`, with a TTL, a bounded number per principal, used by their owner alone, under the
  destination rules of [§8](#8-safety).
- Their header values and passwords are held in the edge's memory only. A restart removes every
  sandbox target.
- They go at their TTL, at their owner's removal, or with the session they were opened for.

**Suspend and resume.** A session idle for `idle_ttl_ms` (10 minutes by default), with nothing in
flight and no watcher, suspends: its connection and processes stop, and its handle, lease, steps
and jobs stay. The next call reconnects it, with every check of an open made again, and its first
result says `resumed`; an act based on an older screen is `stale_observation`. A connection lost
to the target suspends the session too, at once. A day suspended ends it.

**Closing** a session disconnects it. Its jobs keep running on the target either way.

## 12. MCP tools

Eleven tools a model sees, and two only an app sees.

| Tool | Annotations | Notes |
|---|---|---|
| `session_open{target \| ephemeral, open_key, idle_ttl_ms?, image?, run_id?}` | idempotent | Returns the handle, the step and, on a desktop, the first screen |
| `session_close{handle}` | destructive | |
| `shell_run{handle, cmd, …}` | destructive, idempotent (execute-once) | [§7](#7-shell-and-files) |
| `shell_write{handle, job, chars?, eof?, signal?, offset?, view?}` | destructive | Input, signal, poll, screen |
| `fs_read{handle, path, offset?, limit?}` | read-only | Returns `sha256` |
| `fs_write{handle, path, if_match, content \| edit}` | destructive, idempotent | |
| `wait_event{handle, job? \| approval_id?, offset?, timeout_ms?}` | read-only | A job's output, an approval's decision, or, with the handle alone, the lease's return |
| `observe{handle, region?, space?, if_changed_since?, max_bytes?, draw_cursor?, settle?}` | read-only | Never waits for an act |
| `act{handle, actions[], space?, return?, justification?, model_safety?, settle?}` | destructive, idempotent (execute-once) | One at a time per desktop |
| `request_human{handle, kind, reason, timeout_ms?}` | idempotent | [§9](#9-human-in-the-loop) |
| `annotate{handle, marks[], space?, clear?, ttl_ms?}` | | At most 16 marks; policy action `annotate` |
| *app-only:* `live_view_ticket`, `lease` | | [§10](#10-live-view-and-the-lite-viewer) |

Acting tools also take `step` and `call_id`, and every tool `run_id`. Salsa's own runs have one
more, `message_person`, which no MCP client can call.

**REST** has the same operations at finer grain, and what isn't a tool: a person's approvals,
kills, sandbox targets, recordings and their trajectories, runs. REST's acts take no step and no
`model_safety`.

## 13. Vendor adapters and Salsa's own runner

**The adapters** are in the Python SDK (`sdk/python`, `salsa_sdk.adapters`), each with an example
loop. They speak MCP to Salsa, because only MCP's `act` has the step and its stale check,
`call_id` and `model_safety`. Each sends an act at the newest step, sends a held act again
unchanged once a person has decided, and after a take-over waits for the hand-back and never
re-sends, since the screen changed.

- **Anthropic:** the computer-use tool, in its toolset and its older shape. A turn's actions fold
  into one `act`.
- **OpenAI:** an Agents SDK `Computer`. The model's safety checks become `model_safety`, and a
  flagged call that then doesn't run in full ends the run rather than acknowledge its checks.
- **Gemini:** its computer-use functions without the browser-only ones, on its 0-to-999 grid
  (`space: norm1000`). `require_confirmation` becomes `model_safety`.

**Agents in the app.** Salsa also runs the loop itself: a person gives a task in the app, and a
runner holds the conversation with the model and turns its tool calls into the tools above.

- **The runner is part of the one binary,** in Rust, one process per run. It is sandboxed with no
  network and no filesystem, and talks only to the edge.
- **The edge runs its calls** as the run's principal: the person's rights on the run's targets,
  the person as approver, and the same policy, lease, kills, limits and recording as any agent.
- **The runner never holds the provider's key.** Its requests to the model's provider go through
  the edge and the dialer's egress to an address an admin set up, and the key is added on the way.
- **Three providers:** Anthropic's Messages API, OpenAI's Responses API and Gemini's Interactions
  API, behind one loop.
- **It errs towards stopping.** A turn cut off by a token limit, a refusal or an unknown stop
  reason ends the run as failed with none of that turn's calls run, since a call cut off mid-input
  can parse as a whole one.
- **A run's end ends what it was doing:** its jobs are stopped and its desktop session closed.

## 14. Recording and debugging

**Every agent session is recorded,** as a person's is ([security.md](security.md)):

- each call and the reply the agent got, byte for byte (all but `live_view_ticket`'s, whose reply
  holds a ticket), with its `run_id` and the caller's `traceparent`;
- its jobs' output, and a desktop's display;
- **evidence:** for each act, which observation it was based on; for each approval, its events and
  the exact image the approver saw. Images are stored by their hash, once.

**Reading it back.** A recording plays in the app with the agent's calls beside the desktop or as
a transcript of commands. `salsa recording export ID --format trajectory --images DIR` (and
`GET /api/v1/recordings/{id}/trajectory`) writes a JSONL line per call and approval, with the
images they name.

**Spans.** With `[telemetry]` set, each recorded call is one OpenTelemetry span, `execute_tool
{tool}`, with the GenAI semantic conventions' attributes, sent over OTLP. A call that came with a
`traceparent` is a child in the caller's trace; otherwise a run's calls share one trace. A span
names the tool, session, target, principal and outcome (Salsa's error code on a failure), and
never an argument, a result or an error's message.

## 15. Designed, not built

These are in the design and not in the code. Nothing above depends on them.

- **Other ways for a workload to prove itself:** token exchange (RFC 8693) from Kubernetes, GitHub
  OIDC or SPIFFE identities, and mTLS in place of DPoP. Today a service principal has
  `private_key_jwt` and DPoP alone.
- **Delegation chains:** a service principal acting on behalf of a person through a token's
  `act` claim, with the rights of both intersected. Today only hosted clients, connector tokens
  and runs act for a person.
- **A passkey as part of an approval** or of opening a privileged session. Today a passkey
  step-up guards admins' changes and watching other people's sessions
  ([security.md](security.md)), not approvals.
- **Salsa creating sandboxes:** a provider interface to create, pause, snapshot and destroy them,
  with warm pools; `session_close` that logs off or resets the target; sandboxes shared with
  people by role.
- **A capture daemon for Linux sandboxes** that dials out to Salsa, in place of VNC.
- **Accessibility trees** in observations.
- **Recorded vendor transcripts** for the adapters' contract tests.

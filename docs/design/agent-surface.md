# Design: agent surface

Part of Salsa's design (`../PLAN.md` §7, D8). It targets MCP spec 2026-07-28: stateless,
server-minted handles as tool arguments, MRTR `input_required`, URL elicitation, the tasks
extension, `x-mcp-header`, and CIMD. Host behaviour is checked in S8.

## 1. Three paths, and a host matrix

| Path | For | Notes |
|---|---|---|
| **MCP tools** (§12) | MCP hosts | Desktop tools only on hosts that pass images to the model |
| **`salsa exec` / CLI** through the agent's own Bash tool | Claude Code, Codex and other coding agents | Recommended. Models are trained on Bash, and Salsa adds identity, policy and audit. A `CLAUDE.md`/`AGENTS.md` snippet is shipped |
| **SDK adapters** (§13) | Vendor computer-use APIs (Anthropic, OpenAI, Gemini) | Pinned, contract-tested against vendor transcripts (built from the vendors' published examples until real ones are recorded), and shipped separately |

**Starting host matrix.** These were the assumptions at the start; S8 verifies them.

| Host | Images reach the model | Notable constraints | Principal | Tools |
|---|---|---|---|---|
| Claude Code (local) | yes | Descriptions are capped at 2,048 characters. It retries only read-only or idempotent tools | `ServicePrincipal` via stdio `salsa mcp` (DPoP key held locally) | All tools; `salsa exec` preferred for shell |
| claude.ai / Claude Desktop (remote connector) | yes | Elicitation available | `McpClient` | All tools |
| ChatGPT (developer-mode connectors) | verify | Asks for confirmation on every tool without `readOnlyHint` | `McpClient` | Shell and fs first |
| VS Code / Cursor | varies | Varies by version | `McpClient` or `ServicePrincipal` | Shell and fs; desktop where images work |
| OpenAI Agents SDK | `content` only by default (`use_structured_content=False`) | Default timeout is 5 s | `ServicePrincipal` | Desktop via the SDK `Computer` adapter; shell via MCP with the timeout raised to 60 s |
| Anthropic MCP connector, OpenAI hosted MCP (API-side) | **text only** | Static token | Narrow connector token, ≤ 24 h | Shell and fs only |

> **The adapters' note.** The Agents SDK reaches Salsa's MCP only through the
> adapter's own server, `SalsaMCPServer`: its `MCPServerStdio` and `MCPServerStreamableHttp` open
> with `initialize`, which Salsa's stateless 2026-07-28 MCP doesn't have.

> **S8's note** (its record, `docs/reports/s8.json`, and `docs/reports/m3.md`).
> - **Verified locally,** each through a tap that logged every line: Claude Code 2.1.308
>   itself (over stdio `salsa mcp`, MCP 2026-07-28, driven by a scripted model in place of the
>   API: images reach its model intact, and it gave the model `structuredContent` as JSON text in
>   place of the text line, which is one reason why only who asks gets it now, §4); VS Code 1.142.0's handshake and the MCP TypeScript SDK 1.32.2's client
>   (over `salsa mcp`'s 2025-11-25 front, below), as VS Code and Cursor speak to a stdio server;
>   and the Agents SDK's `MCPServerStdio` (openai-agents 0.20.0 with Python `mcp` 2.2.0, which
>   opens with `server/discover` at 2026-07-28, so the adapters' note above no longer holds for it; its
>   model gets an image as a `data:` URL). Each passed retry, approval, revoke, timeout and image
>   delivery, and `step` was right for 300 of 300 calls under parallel calls.
> - **The front:** a host whose first request is `initialize` (MCP 2025-11-25 or 2025-06-18: VS
>   Code, Cursor, the TypeScript SDK and Python `mcp` 1.x) gets that protocol from `salsa mcp`,
>   which answers `initialize` from an upstream `server/discover`, carries each request to the edge
>   as a stateless 2026-07-28 request with only `elicitation` in its capabilities, and turns MRTR's
>   `input_required` into the host's `elicitation/create`. MCP Apps doesn't pass through it.
> - **HTTP serves the two older versions their tools** (it was 2026-07-28 only). The reason: VS Code
>   1.142.0, run against `/mcp`, signs in by itself and then fails at `initialize` alone. It stays
>   stateless: `initialize` keeps nothing and gives no `Mcp-Session-Id`, and what the client says of
>   itself (its capabilities, its name) is dropped, so a held call answers `approval_required` and
>   there is no live view. An older client sends none of the headers a call is carried between
>   nodes by, so its token is checked first and its body read then, and the other node checks the
>   token again: a bearer token alone, since a DPoP proof is good for one check. A request with no
>   `MCP-Protocol-Version` is an older client's unless its `_meta` names a version, as VS Code never
>   sends the header. ChatGPT developer mode and OpenAI's hosted MCP call over 2025-11-25 too, and
>   haven't been tried since.
> - **Waits:** a client named `mcp` (the Python `mcp` package's default name) is capped at 4 s,
>   which `[[mcp.client]]` overrides (§5).
> - **No host table gates desktop tools:** every host verified locally passes images to its model,
>   and connector tokens already keep text-only connectors from `observe` and `act`.
> - **Not verified locally:** claude.ai, ChatGPT, Cursor itself, the Anthropic connector and
>   real models, which need accounts and keys of their own.

## 2. Principals and auth

**Control is the MCP authorization server:**
- **Registration:** Client ID Metadata Documents plus pre-registration. **No DCR**; it is
  deprecated in 2026-07-28.
- **Fetching client metadata:** CIMD documents, `jwks_uri` and logos are fetched only through an
  **isolated egress proxy**:
  - resolve the name and pin the IP;
  - refuse RFC 6890 special-use ranges;
  - follow no redirects;
  - cap documents at 5 KB;
  - rate-limit per host.
- **Tokens:** RFC 8707 audience binding: a hosted client's token to the instance's MCP resource,
  an agent's DPoP-bound token to the edge whose key signed it, which every node of the instance
  verifies ([reliability-and-scale.md](reliability-and-scale.md), "Several nodes", point 3).
  Interactive access tokens last ≤ 10 min.
  Narrow connector tokens last ≤ 24 h, are scoped to specific tools and targets, and can be
  revoked.
- **Login and consent:** login is federated to Entra or Okta. Control keeps per-user, per-client
  consent, as MCP requires for confused-deputy safety.

**`McpClient`** (hosted clients sending bearer tokens):
- Subject = the user; actor = the CIMD `client_id`, with **`actor_assurance`**. The MCP spec notes
  that CIMD can't stop localhost impersonation, so `actor` alone isn't trusted for policy.
- Cedar caps by default:
  - no `type_secret`;
  - no `sudo_secret_ref`;
  - no file download;
  - risk-tiered holds (§8).
- A privileged `session_open` needs WebAuthn with user verification, via URL elicitation on
  control's origin.

**`ServicePrincipal`:**
- authenticates with `private_key_jwt`, or by token exchange (RFC 8693) from Kubernetes, GitHub
  OIDC, SPIFFE or Teleport tbot;
- **DPoP or mTLS is mandatory**.

**`on_behalf_of`:**
- taken **only** from the token's `act`/`may_act` chain, never from a parameter;
- the effective rights are the **intersection** of subject and actor.

**Target accounts:**
- Agents use their own target accounts, never a human's vaulted credential.
- SSH certificates carry `key_id=agent:<id>/for:<user>/s:<session>`.

## 3. Handles, steps, idempotency

**Handles:**
- About 24 characters with a route prefix.
- They are **references**, bound to (subject, actor, `run_id`) and re-checked on every call.
  A `run_id` is `LANE` or `RUN/LANE`: a handle belongs to the RUN of the call that
  opened it (no `/` is the unnamed run), and subagents sharing it each take a `RUN/LANE` of their
  own as their step lane.
- A handle opened by one actor can't be driven by another; for example, a prompt-injected chat
  can't drive a session that Claude Code opened.
- `handle` is a **top-level** property in every tool schema. That way `x-mcp-header` can mirror it
  for edge routing; under `oneOf` or `$ref` it would invalidate the tool. Edges also route by
  handle prefix, because `x-mcp-header` covers only `tools/call`.

**Steps:**
- **Shape:** `step = {lease_epoch, base_frame, seq}`, returned on every result.
- **Lifetime:** a step stays reusable until one of:
  - the input lease changes;
  - an `Epoch` or reset occurs;
  - an approval is decided.
- **Read-only calls never invalidate a step.**
- **Execute-once rule:** each (step, `call_id`, args-hash) executes at most once, and a repeat
  returns the cached result.
  - Adapters supply `call_id`, which lets intentional repeats such as `Tab`, `Tab` through.
  - Hosts that send no `call_id` get dedupe on (step, args-hash) within 2 s.
- **Staleness:**
  - checked only on the **first desktop action after a new base frame**, against the tiles under
    its target minus `ignore[]` and `active_regions`;
  - shell and fs calls are never stale-checked.
  - A stale call returns `stale_observation` **with a fresh observation**.
  - An act's later presses are checked against **every** screen the lane was shown, since what an
    earlier action brings up is expected to differ from the last: only a press on a page that is
    none of them, at the place pressed and widely, stops the act there (`stopped`), with what ran
    before it done.

**Approvals and MRTR:**
- `input_required` results are **never** cached.
- Approval state travels in AEAD-protected `requestState`:
  `{approval_id, step, args_hash, principal, exp}`.
- An approval means **resubmit to execute**, and the request is re-validated at execution.

**Opening sessions:** `session_open{open_key}` is idempotent. A retry returns the same handle and
doesn't leak a session, CAL or sandbox.

**Dropped streams** count as cancellation under MCP:
- abort the rest of the action batch;
- release held inputs (keys, buttons, drags);
- keep partial results for the resend;
- detach shell jobs; never kill them.

**Concurrency:** actions are **serialized per session**. Subagents or fleets that share a handle
each get their own step lane by `run_id`.

## 4. Results, errors, annotations

**Results:**
- `content` = the image, if any, plus **one text line**:
  `step=… frame=… image=1366x768 screen=1920x1080 events=…`.
  All that a model needs is in `content`: many hosts show nothing else.
- `structuredContent` mirrors it, only for a caller that asks: `"salsa/structuredContent": true`
  in the request's `_meta`, or the header `Salsa-Structured-Content: true` (`salsa mcp
  --structured` sends it); and, for a client that declares MCP Apps, in the results its live view reads (`session_open`,
  `request_human` and the app-only tools). No tool declares an `outputSchema`, which would promise it to all.
  - Why: hosts give it to their model in place of the text. For Claude Code and VS Code that
    was two to four times the tokens. Codex 0.180.0, run with a scripted model on
    29 December 2026, gave its model the JSON alone, so no agent in Codex saw a desktop's picture.
  - The recording has the whole answer, asked for or not.

**Errors:**
- `isError: true`, with `code`, `retryable` and what to do next in the text line, plus, for who asks,
  `structuredContent{code, retryable, retry_after?, observation?}`.
- Codes:
  - `policy_denied`, `approval_required`, `control_revoked`, `paused`, `observer_required`;
  - `precondition_failed`, `stale_observation`, `queued`, `job_running`;
  - `session_suspended`, `session_expired`, `out_of_bounds`, `rate_limited`,
    `target_unavailable`;
  - `agent_killed`, which is not retryable.
- `lease_returned` and `display_changed` arrive as **events**, not errors.

**Tool schemas:**
- Annotations are per tool: read-only, destructive, idempotent. Step-bearing tools are
  `idempotentHint: true`, which is truthful under execute-once.
- Descriptions are kept under 2 KB, with semantics in the schemas.

## 5. Waits and timeouts

- **Clamping:** waits are clamped per host from `clientInfo` in `_meta`. For example, the Agents
  SDK is capped at ≤ 4 s unless its timeout has been raised. The absolute cap is 25 s. The
  operator sets a host's cap by its name with `[[mcp.client]]`, in `--dev` and login mode alike.
- **Progress:** `notifications/progress` every 2–5 s during waits.
- **Running past the clamp:** the call returns `job_running` or a pending handle, and the agent
  continues with `wait_event`.
- **Adapters** set host timeouts to 60 s.

## 6. Desktop: observe and act

**Image profile:**
- **Fixed at `session_open`.** The server picks the default from the CIMD `client_id` and the
  stated model; hosted clients don't run the SDK. The SDK can override it.
- **Size:** Claude works in native pixels, with 1080p recommended and 720p or 1366×768 for cost.
  Long histories need ≤ 2000 px per side.
- **Resize:** emits a `display_changed{transform}` event.

**Observation fields:**
- `frame_id`, `image_size`, `screen_size`, `transform`, `state_age_ms`;
- the cursor (position, shape, and a busy flag, which is a heuristic because RDP has no semantic
  busy cursor);
- `events[]`;
- `active_regions[{rect, hz}]`;
- `unsolicited_change{rect}` events for changes not caused by the agent's own actions. A blinking
  caret isn't one: its first two changes come before it counts as active, so what is active when the
  next act begins is taken out again.

**Token efficiency:**
- `if_changed_since: frame_id` returns no image when nothing changed. It is opt-in, so a model
  isn't left blind after the host clears context;
- `region` zooms, and is never a coordinate frame;
- `max_bytes` and `draw_cursor`. A PNG over `max_bytes` comes as a JPEG from the stills'
  encoder (`image/jpeg`, at quality 75, 50, then 25), and only an image that is over it as a JPEG
  too is left out; every place that carries the image (MCP and REST, the recording's evidence,
  the trajectory export, both SDKs' screenshots, the vendor adapters) names its media type;
- S8 gates on median image tokens per step. `approx_tokens` was dropped, because tokens depend on
  the model and the request; Salsa returns pixels and bytes instead.

**Coordinates:** `act` takes `space: screen | image | norm1000`, and the server does the mapping.

**Settling:**
- `wait{until: change_then_quiet | quiet | change, min_ms, quiet_ms, timeout_ms, ignore[]}`,
  measured from the effect frame.
- Change detection uses 64×64 tile hashes of the decoded state.
- "Settled" also requires every Progressive tile to have reached its final pass.
- The pre-act drain is bounded at ≤ 300 ms, excluding active regions.
- Built as `settle` on `act` and `observe` (and at the open), with `active_regions`,
  `events` and `stale_observation`; the ack floor below came later.
- A run's own models end nearly every step with a `wait`. After nothing but a scroll the runner makes
  it the act's settle: it ends once the screen has moved and then held still for half the time asked
  for, and the result says so. After any other input it is waited out as asked, since a button may
  grey at once and bring its page after a rest. What it saves: `docs/reports/yardstick.md`, "What
  Salsa itself costs an agent".

**Pacing:**
- an ack floor of about 2 fps;
- full rate during act→settle and while viewers or full-rate recording are attached;
- `act` releases acks first, then drains, then validates the step, then executes.

> **Built** (`crates/salsa-session/src/hub_floor.rs`): an agent's RDP desktop that no one
> watches, under `[recording] agent_rate = "paced"` (the default but under `fail_closed`), acks one
> of its host's frames every 500 ms, so the host draws about 2 a second; the frames past 30 unacked
> are acked at once (a host that draws on past its window). Full rate while a call holds it: an act
> from its turn to the end of its settle (1 s after its last input with `return: none`), an
> observe's settle, and the open to its first picture and through its settle; and while a viewer is
> connected. A plain `observe` holds nothing: its picture is at most about 500 ms old. The dev
> stats' `video.pacing` says `floor`, and `video.floor` counts its acks. The agent profile also
> advertises `SMALL_CACHE` in every set that can carry it (all but V10.3), and the adapter holds a
> host that confirms one to 4,096 slots and 16 MB.
>
> On VNC the floor is on the adapter's requests, and every call, a plain `observe` too, waits for the
> picture to catch up first ([`display-and-media.md`](display-and-media.md) §3). Two frames a second
> can't say how fast something moves, so when a place changes for the second time within a second,
> and every 10 s while it goes on, the server looks closely on its own, over time at most once in 5 s:
> two requests with no wait between them on VNC, two acks at once on RDP. `active_regions`' `hz` is the
> rate it saw last, or the changes counted, whichever is more; beside something quicker, a place that
> changes a few times a second may be told as slow as 2. No call waits for it.

**Actions:**
- `move`, `click(button, count)`, `down`/`up`, `drag(path, dwell)`;
- `scroll{dx, dy, unit: notch | px}`;
- `key`, `key_down`/`key_up`, held keys during pointer actions;
- `type(text, method)`, `type_secret(ref)`, `wait`, `cursor_position`.

**Action options:**
- `justification`, which approvers see, and which is rendered as **untrusted** text;
- `return: none | crop | screenshot`;
- `model_safety`, which maps vendor safety checks into the `confirm` flow.

**Agent RDP profile:**
- Text profile with SMALL_CACHE;
- perf flags that turn off cursor blink, menu animations, full-window drag and wallpaper;
- VNC agents get lossless encodings only.

## 7. Shell and files

**`shell_run`:**
- **Input:** `{handle, cmd, workdir?, env?, login = true, shell?, tty = false, yield_ms,
  timeout_ms, max_output_tokens, justification?}`.
- **Output:** `{job, status, exit_code?, head, tail, next_offset, step}`.

**`shell_write`:**
- **Input:** `{handle, job, chars?, signal?, view: stream | screen, offset?}`.
  - Empty `chars` polls.
  - `signal` targets the job's **process group**.
  - `view: screen` returns the authoritative emulator's text snapshot, for TUIs and network CLIs
    that have no exec channel.
- This replaces separate read and kill tools, following Codex.
- `resource_link` output is optional. `offset` is the canonical way to read, because API
  connectors support tools only.

**Execution semantics:**
- A POSIX wrapper provides `workdir` and `env`. SSH exec takes one command string, and `AcceptEnv`
  usually drops env vars. Non-POSIX shells and network gear get documented limits.
- stdin is closed by default, and a non-interactive env prefix is added.
- Each job runs under `setsid`.
- **Job spool on the target:** output plus an exit-code file, with a TTL and cleanup.
  - Jobs survive gateway drain.
  - On PAM targets, where writing a spool may be disallowed, policy can turn it off; jobs then
    don't survive drain.
- Requests beyond `MaxSessions` are queued.

**`sudo`:**
- The gateway builds `/usr/bin/sudo -S -p <nonce> --` itself.
- It writes the secret only after that exact prompt appears, and scrubs it from all outputs.
- Scoped NOPASSWD rules are preferred.
- `sudo_secret_ref` is denied to `McpClient` by default.

**Files:**
- `fs_read{handle, path, offset?, limit?}` returns `{content, sha256}` and is read-only.
- `fs_write{handle, path, content | edit{old_string, new_string, replace_all}, if_match: sha256}`
  uses Claude-Code-compatible edit semantics, over SFTP.

**Take-over of shell sessions:** freezes new runs and attaches the person to the job's tty.

## 8. Safety

**Per-action Cedar policy** at the gateway, over named action classes:
- `observe`, `pointer`, `keyboard`;
- `clipboard.*`, `file.*`;
- `shell.run` with the command;
- `secret.type`, `secret.sudo`;
- `annotate`, the agent's marks over a watched desktop.

Holds are **risk-tiered** by target tags, action class and the sensitivity of the region, never as
blanket holds on everything "destructive". Blanket holds train approvers to rubber-stamp.
In M1, a permit annotated `@hold("confirm")` holds what it allows, and the built-in
policy allows every action and holds commands, sudo, input and file writes on targets tagged
`prod`.

**Two approval flows:**
- **`confirm` (M1):** by the delegating user, through form or URL elicitation or an in-product
  page.
  - On a host timeout it returns a `requestState`-only `input_required`, which the client can
    retry immediately, or `approval_required`.
  - Vendor safety checks (`model_safety`, Agents SDK `on_safety_check`) map here, and the result
    returns `acknowledged[]`.
- **`approve` (Phase 2):** by a **separate** approver (no self-approval).
  - URL elicitation to control's origin, with WebAuthn user verification, or
    `approval_required{id, expires_at}` + `wait_event` + notifications.
  - **Form-mode elicitation never counts as `approve`.**
- **Fallback:** if no approver path exists, the result is `policy_denied`, never a silent hold.

**Screen-bound approvals:**
- An approval binds to (step, action hash, the **tile hashes under each pointer target**, the
  foreground window).
- These are re-verified at execution. A dialog that changed from "Cancel" to "Delete" while the
  approval waited fails.
- Built for MCP acts: the approval binds the act's step, its arguments, its
  targets (where a click without a position lands too) and the tile hashes under them, and shows the approver that screen with the targets marked;
  `model_safety` maps here and returns `acknowledged`. Until the foreground window is known
  (Phase 3, with accessibility trees), an act of keys and text alone binds the whole screen but
  what animates (all of it when everything animates: a binding is never empty). `type_secret` isn't
  built yet.

**`type_secret`:**
- allowed only for secrets that are **rotated after use**;
- requires a template-hash match of the target region;
- the region is **blanked** in agent observations and recordings;
- held by default unless policy allows that target and region.

**Limits:**
- a per-agent **kill switch** on the priority lane, effective within 2 s on connected gateways;
- budgets and rate limits.

In M1, a person kills an agent from the page or with `salsa agent kill`: its calls are
`agent_killed`, its sessions close, and its jobs get TERM, then KILL, by process group; and
`[limits]` gives every agent the same budget of calls a minute, open sessions and running jobs,
over which a call is `rate_limited` with `retry_after`.

**Destination policy for ephemeral and bring-your-own targets:**
- only tenant-registered CIDRs and domains are allowed;
- resolve and pin the address;
- deny link-local addresses, metadata IPs and Salsa's own services.

> **As built: sandbox targets' destinations.** Salsa has no tenants before Phase 2, so the server
> is the one tenant: its config's `[sandboxes]` lists the domains (`*.e2b.app`, matching
> subdomains only) and CIDRs where agents' sandbox targets may be, and none without it. The
> dialer applies four rules to a sandbox row's resolved addresses, after the six that deny every
> target (unspecified, metadata, link-local, multicast, Salsa's own, loopback): an address in a
> listed CIDR is allowed; a public address of a name a listed domain matches is allowed; a listed
> name at a private address is denied `private`; anything else `unlisted`. One denied address
> denies them all; the first resolution of each binding is pinned (so a resume resolves and
> checks again), and an expired sandbox is denied. Each binding also names the owner the edge
> read for its target, and a row with another owner (the name registered again by another
> principal in between) is denied. Registration checks what it can without resolving (an
> address literal, or a name when there are no CIDRs); the dialer's check is the one that holds.
> CLI and config targets keep the six rules alone. Per-tenant lists move to Phase 2.

**Prompt injection:**
- Labeling content as untrusted is hygiene only, since MCP has no "untrusted" annotation.
- The real mitigations are policy, screen-bound approvals and vendor safety checks.
- Step tokens provide idempotency, **not** safety.

## 9. Human in the loop

**Input lease operations:** `pause`, `take_over` and `hand_back`.
- **On revoke:** the action batch is aborted, held inputs are released, and the agent gets
  `control_revoked`.
- **During take-over:** the agent's observation is **paused**.
- **On hand-back:**
  - outstanding steps are invalidated;
  - a `lease_returned{human_activity, observation, step}` event is emitted;
  - `human_activity` summarizes what changed and **never carries keystrokes**.

**`request_human{handle, reason, kind: captcha | 2fa | login | approval | other, timeout}`:**
- `reason` is rendered as untrusted text, because a model could use it to induce MFA fatigue.
- During `login` and `2fa` take-overs, the tiles that change are masked in agent-visible frames.

**`require_observer`:** policy can require a human watcher, proven by a visible tab (the Page
Visibility API plus a heartbeat).

**Notifications:**
- Phase 1: in-product.
- Phase 2: signed webhooks, Slack and Teams.

> **As built, the webhooks.** `[[webhook]]` in `salsa.toml` names an address for one service
> principal; the API and the app can't, so nothing an agent or a page reaches chooses where Salsa
> calls. It is told of `run.needs_person` and of a run's end, and of nothing else. The queue is the
> principal's events in the store (`embed_events`), read from a cursor of the webhook's own under a
> lease, as `[siem]`'s export reads the audit log. Messages are signed as Standard Webhooks has it,
> `ev-SEQ` the id at every attempt, and hold ids, a state and a link alone.

> **As built: `request_human` and take-over.**
> - **`request_human` pauses a lease the agent holds** with a new op, `request` (the agent's own),
>   and answers at once; the agent then waits with `wait_event`'s lease form. On a session
>   already paused it changes no lease, while a person holds the session it is refused
>   (`control_revoked`), and while a request is open it answers that one again. Until the request
>   is taken or ends, the agent's acting calls are refused as `paused`; while the request's own
>   pause holds, in words that name its request, not a person's pause. A session has at most one open
>   request, `pending` until a take-over (`taken`), `done` or `declined` at the hand-back,
>   `expired` after its `timeout_ms` (giving back the lease its own op paused, with the op
>   `expired`), or `closed` with the session. Its reason shows as text, under "In the agent's
>   words (Salsa hasn't checked them):", after Salsa's own sentence for its kind, in the Agents
>   section, the lease bar and the live view; the tab's title shows only how many requests wait
>   (`(N) `).
> - **Agent-visible frames are held during every take-over,** not only `login` and `2fa`'s, and
>   not tile-masked: while the lease is `person`, a live view (the only frames an agent's
>   credentials can still receive) gets no picture or cursor at all, which also hides where the
>   person typed. The agent's observations are already refused then. The hold starts when
>   the take-over is in force (before the act in progress has stopped), and nothing made during
>   it follows at the hand-back: a live view's first still is made after the hand-back, and its
>   key frame shows the screen no older than its last change before it.
> - **`require_observer` and REST's `request_human`** came later, with watching in depth, as
>   did hiding a person's typing from an agent's reads of a watched tty job.

> **`require_observer`'s choices.** The rule is a Cedar annotation with no value,
> `@require_observer`, on a permit: what that permit allows goes only while a person watches the
> call's session, and is `observer_required` (403, retryable; audited `unobserved`) otherwise,
> before a hold asks anyone. The proof is a slot of the session's watchers (a desktop's hub, or a
> tty job's watch session, which stands for its shell session) that is attached, so SWP's
> heartbeat holds, and whose page last said `Visibility visible`; a terminal's page sends
> `Visibility` for this alone. The agent's own live view is no proof (its ticket is the agent's,
> so an agent could hold one open itself), nor is an admin's unlisted watch (its effect would tell
> the agent of it). `session.open` asks for no one.

## 10. Live view and the lite viewer

**Live view:** humans watch through V (`watch` rung) or stills.

**Lite viewer in MCP Apps:**
1. The iframe generates a WebCrypto key.
2. It calls the **app-only** tool `live_view_ticket{handle, jwk}` through the host bridge
   (`visibility: ["app"]`), so the ticket never enters model context.
3. The ticket is bound to that key and is **view-only**.
4. Messages are accepted only from `event.source === window.parent`.
5. The ticket goes to the edge by postMessage. Third-party cookies are blocked and storage is
   partitioned, so cookies aren't used.

**Pausing from the embed:** the app-only tool `lease{pause | take_over}` lets the person in the embed
stop the agent.

**Pop out to take over:** opens a **fresh launch** on control's origin and never reuses the
iframe's ticket.

> **As built: the live view.**
> - **`GET /swp/live`:** the live view's WebSocket, which takes any `Origin` (a host's sandbox is
>   on an origin of its own, often `null`) and only `view` tickets; `/swp` refuses them. A `view`
>   ticket is minted only by `live_view_ticket`, for the agent principal that owns the session,
>   bound to the view's key, single-use, 60 s. Its slot is always a viewer, never takes the lease
>   and never resumes.
> - **The `view` act** joins only its own principal's agent desktop, over V or stills.
> - **`lease`'s two ops both only pause:** `pause` and `take_over` each pause a session the agent
>   holds and change nothing otherwise (a session no page shows refuses both, below); after `take_over` the view opens Salsa's watch page
>   (the app's watching tab, `/app/sessions/HANDLE?kind=desktop`; the app's Inbox for an ssh session, whose row has Pause and Hand back), where the person takes over and hands
>   back. The embed never controls the
>   desktop. Its call comes with the agent's credentials, so the `pause` entry's actor is the
>   agent's principal. An ssh session's view has no connection, so it never says who is in
>   control: it keeps both buttons (neither for a session no page shows, below), and says of a
>   Pause only that Salsa was asked.
> - **A session no page shows gets neither op:** a service principal's session (an agent file's,
>   in login mode) is in nobody's page, so no one could end a pause or take over. For it `lease`
>   is refused (`precondition_failed`) and pauses nothing, `live_view_ticket`'s `watch_url` is
>   null, and the view offers neither button: it is view-only.
> - **What a view says of a request and of a failure**:
>   it shows the agent's request only while it can say something true of it. A session that has
>   ended has none; a failure shows its line alone; a view whose connection is lost keeps the
>   request with a note that it can't follow it, for at most an hour. A failed call of the
>   agent's shows Salsa's code for it and never the result's line, which can quote the agent's
>   arguments: in Salsa's frame those would read as Salsa's words.
> - **MCP Apps** are offered per request, only to clients that declare
>   `io.modelcontextprotocol/ui`: the resource `ui://salsa/live-view`, `_meta.ui` on
>   `session_open` and `request_human`, and the two app-only tools.

## 11. Targets and lifecycle

**Phase 1:**
- **Ephemeral connections** with a TTL.
- **RFB and SSH over WebSocket,** for sandboxes reachable only over HTTPS, such as E2B.
  Per-target headers come from secret refs; for example, E2B's traffic access token for
  sandboxes created with `allowPublicTraffic:false`.
- **Bring-your-own sandbox registration,** under the destination policy.

**`idle_ttl`:**
- **Suspend:** drop the transport, keep the handle.
- **Resume:** reconnect on the next call and return `resumed: true`.

> **As built: ephemeral targets.**
> - **WebSocket targets:** an ssh or vnc target may have a `wss://` URL: the adapter runs TLS
>   (a pin, or the web PKI compiled in) and the RFC 6455 upgrade over the dialer's socket, with
>   the subprotocol `binary`, no `Origin` or cookie, and the target's headers, whose values are
>   vault secrets for CLI and config targets. Not `ws://`, proxies or RDP over WebSocket.
> - **Sandbox targets** (`sbx-…`, source `agent`) are an agent's own: registered over REST
>   (`POST /api/v1/targets`, with header values and a VNC password) or by `session_open`'s
>   `ephemeral` (no secrets through MCP), with a TTL, at most 16 per principal, used by their
>   owner alone. Their header values and passwords are held in the edge's memory only, so they
>   don't survive a restart, which removes every sandbox row (a shortcut until Phase 2's stage H
>   keeps them in a vault). They go at their TTL, their owner's removal, the end of the session
>   they were opened for, or the restart, and their owner's agent sessions on them end. An
>   expiry or a session's end removes exactly its registration (owner and `expires_at`, which
>   the edge never gives a name twice), never one made since under the name. An admin's `salsa
>   target remove` leaves their sessions open, as for any target, and the edge forgets the
>   held values within a second. A sandbox target gets no vault secrets. REST takes `--dev`'s
>   agent and service principals only, so a hosted MCP client has `ephemeral` alone: public
>   sandboxes without a VNC password. Its user watches and takes over its sessions on its own
>   sandbox, terminal jobs included, though no person may use that target.
> - **Suspend for every agent session** (ssh, vnc and rdp): after `idle_ttl_ms` with the agent
>   holding the lease, nothing in flight and no watcher attached, the adapter (and a desktop's
>   display processes and budget place) stop, `session.closed` says `suspended`, and the handle,
>   lease, steps and jobs stay. The next call, an open's reuse or a person's Watch reconnects it
>   with every check of an open (inventory, right, dialer, vault, budget), a new session id and
>   recording; its first MCP result says `resumed`, and an act on an older observation is
>   `stale_observation`. A failed resume leaves it suspended; a day suspended ends it. A lost
>   connection (a sandbox paused by its provider, a target that restarted) suspends the session
>   too, at once: a call waiting on it answers `target_unavailable`, and the next call reconnects
>   it.
> - **Moved to Phase 2's stage H:** `TargetProvider` (Salsa creating, pausing and resetting
>   sandboxes), `session_close{on_close: logoff | reset}`, sandboxes shared with people by role,
>   and per-tenant `[sandboxes]`.

**Phase 2:**
- **`TargetProvider`:** `create`, `pause`, `resume`, `snapshot`, `fork` and `destroy`, with warm
  pools and a Proxmox reference provider.
- **Host-lite,** a Linux sandbox daemon:
  - capture, damage, input injection, AT-SPI and exec;
  - dials out over WSS and terminates in an **adapter**, not the shared edge;
  - enrolls with **per-instance, single-use tokens** issued by the TargetProvider and bound to
    the target name;
  - accepts exec only under a signed session grant;
  - encodes only when a human watches.

## 12. MCP tools

There are eleven model-visible tools and two app-only tools.

| Tool | Annotations | Notes |
|---|---|---|
| `session_open{target \| ephemeral, display?, profile?, ttl, idle_ttl, open_key, run_id}` | idempotent (via `open_key`) | Returns the handle, the first observation and the step |
| `session_close{handle, on_close: disconnect \| logoff \| reset}` | destructive | |
| `observe{handle, region?, if_changed_since?, max_bytes?, draw_cursor?, wait?}` | read-only | |
| `act{handle, step, actions[], space, justification?, return?, model_safety?}` | destructive, idempotent (execute-once) | Serialized per session |
| `shell_run{…}` | destructive, idempotent (execute-once) | §7 |
| `shell_write{…}` | destructive | Poll, input, signal, screen view |
| `fs_read{…}` | read-only | Returns sha256 |
| `fs_write{…}` | destructive, idempotent (`if_match`) | |
| `request_human{handle, reason, kind, timeout}` | | |
| `wait_event{handle, approval_id?, timeout}` | read-only | |
| `annotate{handle, marks[], space, clear?, ttl_ms?}` | | Marks (point, box, circle, note) drawn on the watchers' views, never in the desktop's pixels; no lease needed; policy action `annotate` |
| *app-only:* `live_view_ticket`, `lease` | | Not visible to the model |

**REST:** the API (OpenAPI 3.1) mirrors these tools at finer granularity and adds session admin,
approvals, the kill switch and trajectory export. Python and TypeScript SDKs are generated from
it.

## 13. Vendor adapters

**Anthropic:**
- Supports **both** tool shapes: `computer_toolset_20260801` on the Claude API and Google Cloud,
  and the older display-size tools on Bedrock, Claude Platform on AWS and Foundry.
- Folds a turn's actions into one `act`.
- Uses server-side tool-result clearing rather than client-side pruning, because preserved
  thinking forbids pruning.
- Keeps images at ≤ 2000 px per side.

**OpenAI:** an Agents SDK `Computer` implementation.
- Safety checks are handled in `on_safety_check`, which maps to `confirm`.
- The adapter sets the MCP timeout to 60 s.

**Gemini:**
- Uses Gemini's predefined computer-use function sets, minus the browser-only actions.
- Converts its 0–999 grid to `space: norm1000`.

> **As built: the adapters.** The adapters ship in the Python SDK
> (`sdk/python`, `salsa_sdk.adapters`), each with an example loop. **The transport is MCP,** which
> the SDK speaks itself over the same HTTPS and DPoP as REST: only MCP's `act` has the step and
> its stale check, `call_id`, the hold that `model_safety` asks for, and `wait_event` for approvals
> and the lease (REST refuses `model_safety` and has no `wait_event`). `Desktop` sends each act at
> the newest step; a held act is sent again, identically, once a person decided; a take-over waits
> for the hand-back and never re-sends, since the screen changed. A list over one act's limits
> goes as several acts, never parting a held key or button from its release (Salsa releases what
> an act holds at its end). **Anthropic:** both the computer toolset
> (`computer_toolset_20260801`, whose calls and results carry `toolset_name: computer`) and
> `computer_20251124`; one act per turn that has actions, `call_id` the first call's id; clearing
> is `clear_tool_uses_20250919` through `context_management`, and the history is never edited.
> **OpenAI:** a `Computer` whose methods buffer and whose `screenshot()` sends what is pending, so
> an unflagged call with `screenshot` actions inside it is several acts; safety checks become
> `model_safety`, a flagged call is held whole, and one that then doesn't run in full ends the run
> rather than acknowledge its checks; Salsa's shell and file tools through `SalsaMCPServer`,
> an `agents.mcp.MCPServer` of the adapter's own (the Agents SDK's clients needed
> `initialize` when this was built; S8's note in §1 corrects that for its `MCPServerStdio`),
> with a 60 s timeout. **Gemini:** the Interactions API (`client.interactions.create`), whose
> `computer_use` tool takes `environment: desktop`, with 17 functions and no browser ones;
> `require_confirmation` becomes `model_safety`. **Transcripts:** the contract tests replay vendor
> transcripts through each vendor's pinned SDK; until real ones are recorded with a
> person's keys, they are built from the vendors' published examples.


> **Agents in the app's choices.** Salsa starts agents itself. **The runner is Rust,**
> in the one binary (`salsa agent-run`, `crates/salsa-edge/src/runner/`), not the Python
> adapters beside the server: one binary, no Python on the server, and the adapter's
> mapping ported closely (one act per turn, `call_id` the first call's id, results in order, no
> `OK` for what didn't run). It asked the API to clear old screenshots (`context_management`), as
> the adapter does, until that was found to break the prompt cache past its trigger: since
> then it leaves them out of its requests itself, in batches, with
> the thinking blocks before each batch (`runner/screens.rs`). The screen of a call that didn't
> run (a stale screen, a take-over, a failed act, a turn a restart cut) is on its errored result
> in the runner's conversation; the Messages API takes text alone there, so that wire sends the
> screen after the turn's results (`screens::out_of_errors`). Each run's runner is the
> supervisor's child under the adapter's profile (no sockets): it talks only to the edge, over its
> own channel (`salsa_ipc::runner`). The edge runs its tool calls through `mcp::tools::call` as the
> run's principal (`Principal::Run`, `ru-…/for:u-…`: the person's roles on the run's one target,
> the person as approver), recorded as MCP calls; and sends its provider requests through the
> dialer's egress (`EgressRequest::Provider`, the address read from the inventory, by the targets'
> policy), adding the key from the keys process (`keys/vault/providers/`, bound to no target).
> Token use counts against the provider's `run_tokens`. Anthropic first; OpenAI and Gemini
> followed (`runner/openai.rs`, `runner/gemini.rs`). **A run's end ends what it does on its target:** its SSH
> session ends as a kill ends one (§7: the adapter stops the jobs it launched by process group),
> closed as `closed` with no kill in force, since nobody could reach a run's command again; a
> desktop's is closed, and its act stops. **The edge, not the runner, judges a provider's
> answer:** a 200 that isn't a Messages answer (not JSON, no `content`, no `stop_reason`) ends
> the run `failed`. **The runner reads an answer's `stop_reason` before its content:** it runs a
> turn's tool calls only when the model ended the turn itself (`tool_use`, `end_turn`,
> `stop_sequence`). `max_tokens`, `refusal`, `model_context_window_exceeded` and any reason it
> doesn't know end the run `failed`, saying which, with none of that turn's calls run: a call cut
> off mid-input can parse as a whole one. A turn that ends with no words and no call ends the run
> `failed` too, as the model's end: nobody can tell from it that the task is done.
## 14. Recording and debugging

**Agent recordings:**
- the action log;
- the **exact bytes** of every observation that preceded an `act` or an approval,
  content-addressed and deduplicated against checkpoints. This preserves evidence of what the
  model saw;
- `traceparent` and `run_id` on every event.

**Exports and playback:**
- OpenTelemetry GenAI spans and a JSONL trajectory export;
- the auditor playback viewer shows click overlays. There is no separate trajectory viewer.

The evidence records (each act's `evidence` event naming the observation it was based on, each
approval's `approval` events, and the exact PNG each approver saw as content-addressed `image`
records) and the trajectory export (`salsa recording export --format trajectory --images DIR`)
are built. The spans are built too: with `[telemetry]`, each recorded call is one
`execute_tool` span with the GenAI conventions' attributes, sent to the collector over OTLP, in
the caller's trace when the call came with a `traceparent` and in its run's otherwise
(`crates/salsa-edge/src/telemetry/spans.rs`, and the operator's guide, "Telemetry and flight
records").

**Local development:**
- a compose file with `salsa serve --dev`, an XFCE/x11vnc desktop (`-add_keysyms`), OpenSSH, and
  optionally `dockurr/windows`;
- MCP config snippets;
- a fake-desktop target for CI, plus the MCP conformance suite.

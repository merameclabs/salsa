# Salsa side by side with Guacamole 1.6

Salsa's web app beside Apache Guacamole 1.6.0, on the same SSH, VNC and RDP targets, in December
2026: seven everyday tasks done end to end in both products, then what only Salsa does, the parity
table, the measures, the browser matrix, the quick start's time, and the checks that hold each of
these in place.

## In short

- **The seven tasks, in both:** sign in, add a connection, open it, type, copy and paste, play a
  recording, and manage a user were each done in Guacamole 1.6.0 and in Salsa, on one pair of
  installations. Both did all seven. An earlier pass over the same tasks is in
  [guacamole-walk.md](guacamole-walk.md); since then Salsa's connection form fetches the host's
  key, an admin invites a person who joins with a passkey, and home lists the targets opened last.
- **What only Salsa does:** an agent directed at a task on the VNC desktop typed in its terminal,
  asked the person to sign in for it, waited while they took over and typed, and finished once
  they handed back. A page on another origin showed a terminal, a desktop and Salsa's own elements
  through the embed kit, with no credential of Salsa's in the page.
- **The parity table:** each row is something a person meets in Guacamole's web application, and
  says whether Salsa has it (tied to a test), plans it, or doesn't plan it, with the reason.
- **The measures:** input latency is level on all three protocols; Salsa is quicker to a first
  picture on SSH and RDP and level on VNC; its bandwidth is lighter or level for most work, and
  heavier for an RDP window drag.
- **The browser matrix:** 11 of 11 steps in Chrome, Edge, Firefox and Safari.
- **The quick start:** 77 s on a fresh machine from the command to a first session's command,
  with the person's typing; the check `app.quick-start` holds the machine's part under 3 s and
  6 s.
- **The gate:** each claim above is held by a check or test, below; `docs.product.report` fails
  when one of them is renamed, removed or skipped.

## The pair

- **The machines:** one AWS `t4g.large` running Apache's `guacamole/guacd:1.6.0` and
  `guacamole/guacamole:1.6.0` beside Salsa at commit `8ae4cbb0`; an Ubuntu 24.04 `t3.small` (sshd;
  Xvnc with Xfce) and a Windows Server 2025 `t3.large` (RDP with NLA) as the targets, which both
  products reach by their private addresses.
- **The browser:** Chromium, headless, 1280 × 800, on another machine, in contexts that refuse
  certificate errors (both products had a Let's Encrypt certificate), with the clipboard's read
  permission granted, as a person who answered Allow.
- **The accounts:** `guacadmin` and `pat` in Guacamole; `admin@example.test` in an Amazon Cognito
  user pool for Salsa, and Sam, whom the admin invited.

## The seven tasks

| Task | Guacamole 1.6.0 | Salsa (`8ae4cbb0`) |
|---|---|---|
| 1. Sign in | Its own form; `guacadmin` and its password | The identity provider (Cognito), then back to `/app/` |
| 2. Add a connection | Settings, Connections, New Connection: one long form, the password in it, the recording path by hand; the host key optional | Connections, Add a connection: the host's key fetched and pinned in the form, the password through New secret into the vault |
| 3. Open it | SSH, VNC and RDP, each in the whole window | SSH, VNC and RDP, each under the app's toolbar |
| 4. Type | Worked | Worked |
| 5. Copy and paste | Copy worked; paste worked once the window had lost and regained the focus | Copy and paste (Ctrl+Shift+V) worked at once |
| 6. Play a recording | Settings, History, View: plays, with an activity timeline | Recordings, the session: plays at 1× to 16×, verified against its anchor |
| 7. Manage a user | `pat`: a connection granted and login disabled ("Invalid Login"), then enabled again | Sam invited with the role `lab`, joined with a passkey, then turned off ("An admin has turned off your account.") |

### 1. Sign in

Guacamole's own form, and Salsa's sign-in page, which offers the identity provider and a passkey.
Signed in, Guacamole lists its connections; Salsa opens on Targets, with the task box for an agent,
what needs the person, and the targets.

### 2. Add a connection

Both added `demo-ssh`: SSH to the Linux target as `salsa`, with its password.

- **Guacamole:** the New Connection form holds every parameter of SSH. The password is typed into
  it. The host key is optional, and was left empty, as most do: Guacamole then trusts whatever key
  the host presents. A recording needs the path typed in by hand.
- **Salsa:** the form shows what SSH needs. With the host and port typed, **Fetch the key from the
  host** showed the key the host presented (the same as `ssh-keyscan` printed) and **Pin this
  key** pinned it. The password went to the vault through New secret, bound to `demo-ssh`, and the
  role `lab` gives the connection to the people who hold it. Every session is recorded, with
  nothing to set.

### 3. Open it

`demo-ssh`, `pair-vnc` and `pair-rdp` opened in both. Guacamole fills the window, with the other
open connections as thumbnails; Salsa opens each in a tab under its toolbar (Agent, Full screen,
the Session menu), and its desktop fits the panel.

### 4 and 5. Type, copy and paste

In each terminal: `echo typed-in-…; printf "X-%s\n" DONE` typed; then `echo
pasted-from-this-computer` written to the system clipboard and pasted with Ctrl+Shift+V; then the
word `typed-in-…` selected with a double click, and read back from the system clipboard.

- **Guacamole:** typing worked, and so did copying. Ctrl+Shift+V pasted nothing at first: Guacamole
  reads the system clipboard when its window gains the focus, and the text was put there while it
  had it. Once the window lost and regained the focus (a person who copies in another application
  and comes back), the paste worked. Without the clipboard permission, it takes the
  Ctrl+Alt+Shift menu.
- **Salsa:** typing, the paste and the copy each worked at once.

### 6. Play a recording

- **Guacamole:** Settings, History listed the session (34.9 seconds, the browser's address) with a
  View link, which played it with its activity timeline and a keystroke log.
- **Salsa:** Recordings listed the four sessions (the SSH terminal, both desktops, and the
  agent's desktop session, named as the agent run's). `demo-ssh`'s page: "Verified: 8 segments, 8
  anchored by anchor 10.", and the player, here at 4×. The terminal's columns were those of the
  session, wider than the player's box at 1280 px, so the player scrolls sideways: the recording
  keeps its columns, and scrolling shows all of it.

### 7. Manage a user

- **Guacamole:** on `pat`'s page, `demo-ssh` granted and Login disabled, saved. `pat`'s sign-in in a
  private window read "Invalid Login", the words of a wrong password. Enabled again, `pat` signed in
  and, having one connection, went straight into it.
- **Salsa:** Users, **Invite a person**: `sam@example.test`, Sam Rivera, the role `lab`. Salsa made a
  link that works once, for seven days. Opened in a private window, it asked Sam to add a passkey,
  which made the account and signed them in; their home listed the four targets. The admin then
  turned Sam's account off: Sam's page went to sign-in at once, and their passkey's sign-in was
  refused with "An admin has turned off your account." (Turning an account off ends the person's
  sign-in and sessions at once.)

Home then listed the targets the admin had opened last, as Guacamole's Recent Connections do.

## What only Salsa does

### A directed agent, and a take-over

On `pair-vnc`, whose desktop had a terminal open in its middle: Agent, the task "Check this
machine, and sign in to it.", Start. The model was a scripted one (`checks/app/vendor.py` on the
host's loopback): its answers are fixed, but everything around them is Salsa's own (the runner, the
computer tool on the VNC session, the person's request, the lease, the recording).

1. The agent looked at the screen, clicked into the terminal and typed `uname -a`, which ran.
2. It said the next step needed a password only the person had, and asked them to sign in for it:
   "Waiting for you", with the request in the panel.
3. **Take over** opened the agent's session in a tab of its own, "You are in control.", with the
   request above it. The person typed `echo signed in by a person` in the terminal.
4. **Hand back:** the agent looked again and ended. "Done: the agent finished its task on
   pair-vnc.", with its words and See its steps, which lists each step, the take-over and the
   hand-back.

Its desktop session is in Recordings, beside the person's.

### A session embedded in another page

The embed kit's plain example (`web/examples/plain`, [the embedder's guide](../guides/embedding.md)),
run on another machine at `http://localhost:8653`: its backend calls Salsa as the service principal
`demo` (role `lab`), whose key never left that machine, and Salsa's `[embed]` lists the page's
origin. The page holds no credential of Salsa's: each session opens with a ticket its backend asked
for (`ticket open pair-ssh 200` in its log).

- The page listed the principal's three targets. **Open** on `pair-ssh` opened a terminal in the
  page, which ran `echo embedded-in-another-page; hostname`; on `pair-vnc`, the desktop, with what
  the agent and the person had typed still on it.
- `/elements` shows the same through Salsa's own elements: the targets, the recordings (the two
  sessions just opened, live) and, below, the agent panel and the confirmations.

## The parity table

[The parity table](../guacamole-parity.md) compares what a person meets in Guacamole 1.6's web
application with Salsa, row by row (the check `docs.parity.table` holds it). Every `has` row names
the tests that show it, and every `not planned` row its reason. The `not planned` rows are mostly
what Salsa does another way on purpose (no passwords of its own, no header sign-in, no Quick
Connect, no connection secrets outside its vault), and each says so.

## The measures

[The side-by-side measures](guacamole-measures.md), from one run on a pair like this one
(`docs.measures` holds the report to the run's data), medians:

| Protocol | First picture, Salsa / Guacamole | Input latency, Salsa / Guacamole |
|---|---|---|
| SSH | 527 / 610 ms | 43 / 49 ms |
| VNC | 402 / 388 ms | 92 / 93 ms |
| RDP | 3194 / 4895 ms | 77 / 76 ms |

Input latency is level on all three, within the spreads. Salsa is quicker to a first picture on
SSH and RDP and level on VNC. Its bandwidth is lighter or level for most work, and heavier for an
RDP window drag, where it passes Windows' own encoding through; the report says what each costs
and buys.

## The browser matrix

[The app in real browsers](browser-matrix.md): the walk of 11 steps (sign-in, SSH, VNC
and RDP with typing, copy and paste, full screen, a recording, the admin's connection and roles,
an agent with a take-over) passed in **Chrome 158, Edge 157 and Firefox 161 on Windows Server
2025, and Safari 27.2 on macOS 15.8**. Not in it: iPadOS, ChromeOS and macOS 26.

## The quick start's time

[The quick start on a fresh machine](quick-start.md): the README's one command on a fresh machine,
**77 s** to a first session's command, the browser's steps typed one at a time; a person reading
and typing takes a few minutes. The check `app.quick-start` times the machine's part with no
typing: the download, certificate and `salsa serve`'s start within 3 s of the command, and the
first session's first picture within 6 s.

## Accessibility

axe runs on all 29 views of the app in both themes, each in the states a person meets
(`app-a11y.spec.ts`); `docs/design/validation.md` §7 names each line's test. A pass in a real
screen reader hasn't been done.

## The gate

What holds the above in place, each an automated check or test. The check `docs.product.report`
holds this table: each highlight has its row, and each check and test it names exists and isn't
skipped.

| Gate highlight | Held by |
|---|---|
| **The old page's files gone, and every test of theirs passing on the app** | `check:old-page.tests.listed` (its 242 listed tests each in the suite and not skipped, no moved file opening the old page, `web/index.html` and the old sources gone) and `check:e2e` (the whole suite, on the app) |
| **The parity table's has rows each tied to a test** | `check:docs.parity.table` (every `has` row names tests that exist) |
| **The side-by-side report from a run in the lab** | `check:docs.measures` (the report's numbers are the recorded run's, which names the commit and both products' versions), whose tests run in `check:docs.parity.unit` |
| **The guides' screenshots fresh** | `e2e:app-guides.spec.ts:the guides walked: an admin sets up a new server from first run, and a person uses it` (each picture compared with the committed one, a renamed word failing it), `check:embed.guide.shots` (every picture a guide names is one a test takes) |
| **The quick start's time** | `check:app.quick-start` (the command to `salsa serve` within 3 s, to a first picture within 6 s, five runs), `e2e:app-quick-start.spec.ts:the README's quick start, followed as written` |
| **The product-rule checks still on** | `check:53.app.rules`, `check:53.app.messages`, `check:53.api.conventions`, `check:53.api.generated`, `check:53.bundle.room`, `check:53.bundle.once`, `check:53.bundle.words`, `check:53.bundle.confirmations` |

# Seven tasks in Guacamole 1.6 and in Salsa

Seven tasks a person does in a remote-access gateway (sign in, add a connection, open it, type,
copy and paste, play a recording, manage a user), done by hand in Apache Guacamole 1.6.0 and in
Salsa, in the same browser (Chromium, headed), in November 2026. It was the first input of
[the parity table](../guacamole-parity.md); Salsa has changed since, and
[the later side-by-side](product.md) says where.

- **The pair:** one AWS `t4g.large` ran Apache's `guacamole/guacd:1.6.0` and
  `guacamole/guacamole:1.6.0` (PostgreSQL, history recording storage, nginx) beside Salsa at commit
  `c43f7256`. The targets were an Ubuntu 24.04 `t3.small` (sshd; Xvnc with Xfce) and a Windows
  Server 2025 `t3.large` (RDP with NLA), reached by both products on their private addresses.
- **The browser** reached each product over HTTPS at its own address on that host, with a
  certificate the browser trusts. Each product had an admin and a second user: `guacadmin` and
  `pat` in Guacamole; `admin@example.test` and `pat@example.test` in an Amazon Cognito user pool,
  Salsa's identity provider here.

## At a glance

| Task | Guacamole 1.6 | Salsa (`c43f7256`) |
|---|---|---|
| 1. Sign in | Its own form, user name and password. The default `guacadmin`/`guacadmin` was refused | Passkey or identity provider; Cognito's page, then back to `/app/` |
| 2. Add a connection | Settings, Connections, New Connection: one long form, the password typed into it | Connections, Add target: the host key's pin, and the password through New secret into the vault |
| 3. Open it | SSH, VNC and RDP opened, each filling the window | SSH, VNC and RDP opened, in the app's page under its toolbar |
| 4. Type | Worked | Worked |
| 5. Copy and paste | Copy: a selection reached the system clipboard. Paste: only through the Ctrl+Alt+Shift menu's clipboard box | Copy: a selection reached the system clipboard. Paste: Ctrl+Shift+V, directly |
| 6. Play a recording | Settings, History, View: a player with an activity timeline. Only for connections given a recording path | Recordings, then the session: a player with speeds, verified; every session is recorded |
| 7. Manage a user | Users, `pat`: a connection granted, login disabled (refused as "Invalid Login"), then enabled | Users, `pat` (listed once they had signed in): the role `lab` granted, then turned off, which ended their session and refused their sign-in with its reason |

Every task was done in both. What each product did differently is below; the parity table
judges which differences are gaps.

## 1. Sign in

- **Guacamole:** a user name and password form. The default administrator's password was tried
  first and refused ("Invalid Login"): the pair's set-up writes the admin's own hash into the
  database's first schema, so `guacadmin`/`guacadmin` never existed. Signed in as `guacadmin`, the home page
  listed the three connections.
- **Salsa:** the sign-in page offers "Sign in with a passkey" and "Sign in with your identity
  provider". The second went to the pool's Cognito page (email and password) and came back to
  `/app/`, signed in as `admin@example.test`, with the three targets and the admin's links
  (Connections, Users, Audit log, Live sessions, Agents).
- **The difference:** Guacamole keeps its own passwords. Salsa has none: a person signs in through
  an identity provider or with a passkey, and the only local account is the first admin's, made
  at first run with a passkey. So a second person in Salsa needs an identity provider.

## 2. Add a connection

Both added `walk-ssh`: SSH to the Linux target as `salsa`, with the password.

- **Guacamole:** Settings, Connections, New Connection. The form holds every parameter of the
  protocol chosen (dozens for SSH), the password among them. A recording needs the recording
  path filled in by hand (`${HISTORY_PATH}/${HISTORY_UUID}`, and "Automatically create recording
  path"). Without it the connection isn't recorded. The SSH host key is optional, and with none
  given Guacamole accepts whatever key the host presents.
- **Salsa:** Connections, Add target. The form shows only what the kind needs. The host key's pin
  is required (taken with `ssh-keyscan … | ssh-keygen -lf -`, as the field's hint says). The
  password isn't typed into the target: New secret writes it to the vault, bound to `walk-ssh`.
  The role `lab` makes it appear on the home page of those who hold `lab`. Every session is
  recorded; nothing is set per target.

## 3. Open it

- **Guacamole:** a connection opens in the whole window (`#/client/…`). `walk-ssh`, `pair-vnc`
  (the Xfce desktop) and `pair-rdp` (Windows, through NLA) all opened. Its RDP draws no wallpaper
  (Guacamole's default). The other open connections show as thumbnails in a corner.
- **Salsa:** a target opens in the app's page (`/app/targets/NAME`), under a toolbar (Full screen,
  Close, Session menu, Details, Agent). `walk-ssh`, `pair-vnc` and `pair-rdp` all opened. For
  `walk-ssh`, the host refused the session's certificate (its principal `walk-ssh/salsa` isn't in
  the host's list), and Salsa then logged in with the vaulted password, as the docs say.

## 4. Type

Both: a click in the terminal, then `echo typed-in-…; printf "X-%s\n" DONE` typed with a
real keyboard. Each printed its line.

## 5. Copy and paste

- **Guacamole:** Ctrl+Shift+V in the terminal pasted nothing. The browser hadn't let the page
  read the system clipboard, so Guacamole's clipboard was empty. Ctrl+Alt+Shift opened its menu,
  whose clipboard box took the text with Ctrl+V. After the menu closed, Ctrl+Shift+V pasted it into
  the terminal. Copying the other way worked at once: selecting `typed-in-guacamole` put it in the
  menu's box and in the system clipboard.
- **Salsa:** Ctrl+Shift+V pasted the system clipboard into the terminal directly. Selecting
  `typed-in-salsa` put it in the system clipboard (and the primary selection).

## 6. Play a recording

- **Guacamole:** after `exit`, Settings, History listed the session (user, start, 1.1 minutes,
  the connection and the browser's address), with a View link. The link opened a player: play,
  position (0:00 / 1:07), a timeline of on-screen and keyboard activity, and a keystroke log. It
  replayed the session as drawn. This works because the pair's set-up and the walk gave each connection a
  recording path that the history recording storage extension reads. A connection without one has
  no recording, and its history entry has no View.
- **Salsa:** Recordings listed the three sessions of the walk (`walk-ssh` a terminal, `pair-vnc`
  and `pair-rdp` desktops), filterable by who, target, kind and dates. `walk-ssh`'s page showed
  the recording's facts, "Verified: 9 segments, 9 anchored by anchor 8", and a player with Play,
  speeds from 1× to 16×, a position slider and Download. It played. Its state was still "Live":
  the session hadn't been closed, and its recording plays while it goes on.

## 7. Manage a user

- **Guacamole:** Settings, Users listed `guacadmin` and `pat`. On `pat`'s page the admin granted
  `pair-ssh` (a checkbox in the connection tree) and ticked "Login disabled", then saved. `pat`'s
  sign-in, in a private window, was refused with "Invalid Login", the same words as a wrong
  password. With login enabled again, `pat` signed in and, having one connection, was taken
  straight into it.
- **Salsa:** `pat@example.test` signed in through Cognito in a private window and saw "You have no
  targets yet: an admin grants them through your roles." Users then listed them, with their
  sign-in (the identity provider), roles and last sign-in. On their page the admin granted the role
  `lab` (granted to the email). `pat`'s home then showed the four targets. Turning the account
  off ended `pat`'s session at once: their page went to sign-in. Signing in again was refused with
  "An admin has turned off your account."

## For the parity table

What a person coming from Guacamole met in this hour, to be judged there:

- **People:** Guacamole creates users with passwords in its own database. Salsa can't: a second
  person needs an identity provider (or, later, a passkey account), and appears in Users only
  after a first sign-in. Guacamole's grants are per connection; Salsa's go through roles.
- **Connections:** Guacamole trusts any SSH host key when none is given. Salsa requires a pin or a
  host CA. Salsa's form is per kind and short; Guacamole's exposes every parameter. Salsa keeps
  passwords in a vault bound to targets; Guacamole keeps them in the connection.
- **Recording:** in Guacamole it is opt-in per connection, and plays from History. In Salsa it is
  always on, verified, and playable live.
- **Clipboard:** Guacamole's paste from the local clipboard needed its menu in this browser;
  Salsa's took Ctrl+Shift+V.
- **Refusals:** Guacamole says "Invalid Login" to a disabled user. Salsa says why, and ends the
  user's live sessions when an admin turns them off.

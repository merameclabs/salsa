# Salsa against Guacamole 1.6, feature by feature

For someone who runs Apache Guacamole and wonders what moving to Salsa would cost them: every
screen, menu and setting a person meets in Guacamole 1.6's web application and its
administration, and whether Salsa has it, plans it or doesn't. It starts with the counts and
[what you would miss first](#what-you-would-miss-coming-from-guacamole); the rows follow, in
the order of Guacamole's own screens.

This page compares what a person sees and does. [The benchmark](reports/bench.md) compares how the
two feel on the same targets and links, and [PLAN.md's appendix](PLAN.md#appendix-salsa-vs-guacamole)
compares the two architectures.

## At a glance

Every feature of Guacamole 1.6 this page lists, counted by where Salsa stands on it. Each row
links to its section.

<!-- glance:begin -->
| Where in Guacamole | Its features | Salsa has | Planned | Not planned | Share Salsa has |
|---|--:|--:|--:|--:|---|
| [Signing in](#signing-in) | 19 | 11 | 0 | 8 | `██████░░░░` 58 % |
| [Home](#home) | 6 | 4 | 0 | 2 | `███████░░░` 67 % |
| [Opening a connection](#opening-a-connection) | 7 | 7 | 0 | 0 | `██████████` 100 % |
| [The menu inside a session (Ctrl+Alt+Shift)](#the-menu-inside-a-session-ctrlaltshift) | 14 | 12 | 0 | 2 | `█████████░` 86 % |
| [Connections and connection groups](#connections-and-connection-groups) | 12 | 7 | 0 | 5 | `██████░░░░` 58 % |
| [SSH](#ssh) | 15 | 9 | 0 | 6 | `██████░░░░` 60 % |
| [VNC](#vnc) | 15 | 11 | 0 | 4 | `███████░░░` 73 % |
| [RDP](#rdp) | 21 | 13 | 0 | 8 | `██████░░░░` 62 % |
| [Telnet and Kubernetes](#telnet-and-kubernetes) | 2 | 0 | 0 | 2 | `░░░░░░░░░░` 0 % |
| [Users, user groups and permissions](#users-user-groups-and-permissions) | 14 | 12 | 0 | 2 | `█████████░` 86 % |
| [Sharing profiles](#sharing-profiles) | 4 | 2 | 0 | 2 | `█████░░░░░` 50 % |
| [Active sessions](#active-sessions) | 3 | 3 | 0 | 0 | `██████████` 100 % |
| [History](#history) | 4 | 4 | 0 | 0 | `██████████` 100 % |
| [Recordings and their playback](#recordings-and-their-playback) | 9 | 8 | 1 | 0 | `█████████░` 89 % |
| [Preferences and languages](#preferences-and-languages) | 6 | 3 | 0 | 3 | `█████░░░░░` 50 % |
| **All of it** | **151** | **106** | **1** | **44** | `███████░░░` 70 % |
<!-- glance:end -->

- **Salsa has** is not always "the same": where Salsa does it differently (a passkey where
  Guacamole has a password to expire, a recording of every session where Guacamole records the
  connections given a path), the row says how.
- **Not planned** is mostly one of four things, and each row says which: passwords and their
  policies (Salsa keeps none), settings a target doesn't need in Salsa, phones and tablets, and
  what [the architecture](PLAN.md#10-designed-not-built) lists as designed and not built (RD
  Gateway, RDP's printer and microphone, RemoteApp, Kubernetes, SAML).
- **What Salsa has that Guacamole doesn't** is not counted: the table follows Guacamole's own
  screens. That is AI agents as users with a policy, confirmations and a kill switch, AV1 video
  over WebTransport, a terminal whose state is synced, recordings that are encrypted and
  hash-chained, SSH certificates made for each session, and one binary to run
  ([the README](../README.md#salsa-and-guacamole-feature-by-feature) sets the two side by side),
  and [what Salsa adds on Guacamole's own screens](#what-salsa-adds-on-the-same-screens).

## What you would miss coming from Guacamole

The rows say where each of these stands; this is the short list of what a Guacamole user is most
likely to reach for and not find.

- **Signing in with LDAP, SAML, CAS or a header.** Salsa takes OpenID Connect and passkeys, and keeps no passwords: a directory is reached through an identity
  provider that speaks OIDC. There is no TOTP or Duo of Salsa's own either, since a passkey or the
  provider's MFA takes their place.
- **RDP beyond the desktop itself.** No RD Gateway, RemoteApp, printing or microphone,
  no security mode but NLA and TLS, and none of the per-connection performance flags.
- **Telnet and Kubernetes connections.** Salsa has SSH, VNC and RDP.
- **Phones and tablets.** No on-screen keyboard, text-input box or touch mouse modes.
- **Sharing a session with someone who has no account.** A shared watch link works for another
  signed-in user who may use the target, view-only; admins and auditors watch any session from
  Live sessions. A share never hands over the keyboard.
- **Connection housekeeping:** balancing groups, concurrency limits, Wake-on-LAN, Quick Connect,
  a per-connection guacd, and per-connection terminal fonts, colours and scrollback.
- **Languages.** Guacamole has 15; Salsa is in English.

Coming the other way, `salsa import guacamole` reads a Guacamole database dump or
`user-mapping.xml` and makes its connections, groups and permissions into Salsa's
([Moving from Guacamole](guides/admin.md#moving-from-guacamole)).

## How to read the rows

**Where Guacamole's side comes from.** Guacamole's side was taken from a running Apache Guacamole
1.6.0 in November 2026 (Apache's own `guacamole/guacamole:1.6.0` and `guacamole/guacd:1.6.0`
images, beside Salsa, on the same SSH, VNC and RDP targets), not from memory:

- everyday tasks done by hand in both products: signing in, adding a connection, opening it,
  typing, copying and pasting, playing a recording, managing a user;
- what Guacamole says of itself through its REST API, kept in
  [`reports/guacamole-1.6/`](reports/guacamole-1.6/): every protocol's connection parameters and
  sharing-profile parameters (`protocols.json`), the attributes of users, connections and
  connection groups, the languages, and the extensions Apache's image ships (`extensions.txt`);
- its English strings (`/guacamole/translations/en.json`), which name every screen, menu and
  setting of the web application: the in-session menu's sections (clipboard, devices, display,
  file transfers, input method, mouse mode, share), the preferences, the settings' tabs and the
  player.

**The three answers.**

- **has**: Salsa has it, and the row names the tests that show it: `e2e:FILE:TITLE` (a browser
  test in `web/tests/e2e/`), `unit:PATH:TITLE` (a web unit test), `rust:NAME` (a Rust test) or
  `check:NAME` (a check `just gate` runs). Where Salsa does it differently, the row says how.
- **item**: planned work will bring it. The row names the work: `item:#N` once it has an issue
  in this repository, and `item:NAME`, a short name for the work, until then.
- **not planned**: no planned work brings it, and the row says why in one line. "Designed, not
  built" means [the architecture](PLAN.md#10-designed-not-built) has a design for it and nothing is
  scheduled.

**It can't drift.** The check `docs.parity.table` (`checks/docs/parity.py`) fails when a `has`
row names no test, or names a test, a spec file or a check that doesn't exist, when an `item`
row names no work, and when the counts above aren't the rows'.

## Signing in

| Guacamole 1.6 | Answer | Salsa |
|---|---|---|
| Its own sign-in form: a user name and a password, kept in its database (the JDBC extensions: PostgreSQL, MySQL, SQL Server) | has | Differently: no passwords of its own. A person signs in through the identity provider (OIDC) or with a passkey. `e2e:app-sign-in.spec.ts:signing in with OIDC from a deep link returns to it`, `e2e:app-passkeys.spec.ts:signs in with it, and removes it` |
| The first administrator, `guacadmin`, with a default password to change | has | The first admin is made at first run, in the browser, with a one-time code from the server's log and a passkey: there is no default password. `e2e:app-first-run.spec.ts:a new server is set up from the browser`, `e2e:app-first-run.spec.ts:the first-run code works once` |
| Sign out | has | `e2e:app-sign-in.spec.ts:signing out returns to sign-in` |
| A failed sign-in says "Invalid Login", whatever the reason | has | Salsa says why (the identity provider's error, or an account an admin turned off). `e2e:app-sign-in.spec.ts:a failed sign-in shows its reason in the app`, `e2e:app-users.spec.ts:turns them off, which ends their session and sign-in` |
| A sign-in to a page deep in the application returns there | has | `e2e:app-sign-in.spec.ts:signing in with OIDC from a deep link returns to it` |
| Password expired: the person must choose a new one at sign-in; the password policy (length, digits, case, reuse, age) | not planned | Salsa keeps no passwords: the identity provider owns them and their policy, and passkeys have none. |
| LDAP and Active Directory (`guacamole-auth-ldap`) | not planned | Salsa takes OIDC alone; an identity provider (Entra ID, Keycloak, Dex) fronts a directory. |
| Single sign-on: OpenID Connect (`guacamole-auth-sso`) | has | `e2e:app-sign-in.spec.ts:signing in with OIDC from a deep link`, `check:10.auth.oidc` |
| Single sign-on: SAML and CAS (`guacamole-auth-sso`) | not planned | SAML is designed, not built; today an OIDC provider that federates SAML does it. |
| Two-factor: TOTP (`guacamole-auth-totp`) and Duo (`guacamole-auth-duo`) | has | Differently: a passkey is a phishing-resistant factor in itself, and the identity provider's own MFA applies to an OIDC sign-in. `e2e:app-passkeys.spec.ts:a person adds a passkey in Preferences`, `e2e:passkeys.spec.ts:a passkey sign-in can't be replayed` |
| Step-up for risky actions | has | An admin confirms a risky action with their passkey first. `e2e:app-step-up.spec.ts:an admin confirms a risky change with their passkey` |
| Header authentication behind a proxy (`guacamole-auth-header`) | not planned | Trusting a header is a sign-in anyone who reaches the server can forge; Salsa takes OIDC and passkeys only. |
| Encrypted JSON from another application, which signs a person in with the connections it lists (`guacamole-auth-json`) | has | The same blob, posted to `/api/tokens` or in `?data=`, signs the browser in with the connections it lists, as targets of its own; stricter than Guacamole: pins, `expires`, `[guacamole_json]`'s `domains` and `cidrs`, SSH by Salsa's certificate, and no merging with a Salsa user (the operator's guide). The same blobs at Apache's Guacamole 1.6.0 and at Salsa, side by side, answer alike but there: [the report](reports/guacamole-json.md). In another application's frame, at Guacamole's addresses (`/guacamole/#/client/ID?token=…`, `/guacamole/api/tokens`), with no cookie, for a page on an origin `[embed]` lists. `e2e:app-guacamole-json-frame.spec.ts:an application's page frames Guacamole's client address with its backend's token`, `e2e:app-guacamole-json-frame.spec.ts:Guacamole's addresses at the top level`, `rust:a_posted_token_gives_the_page_its_session`, `rust:guacamole_s_address_answers_as_api_tokens`, `rust:guacamole_s_page_is_the_iframe_page`, `e2e:app-guacamole-json.spec.ts:a blob made with openssl gives a token, which lands the browser in an ssh terminal as its username, once`, `e2e:app-guacamole-json.spec.ts:a blob with an ssh and a vnc connection, by its`, `rust:known_answer_vectors_decode_to_their_json`, `rust:a_posted_blob_signs_a_browser_in`, `rust:a_blob_in_the_address_signs_a_browser_in`, `rust:refused_blobs_open_nothing`, `rust:refused_connections_are_named_and_the_others_open`, `rust:a_json_user_reaches_its_own_alone`, `rust:an_rdp_connection_with_a_password_opens`, `rust:a_password_one_node_puts_opens_through_another_at_once` |
| Encrypted JSON's `id` and `join`: a second person into a first person's connection | has | Differently: the join is a watcher's, read-only, even where Guacamole would let it type (no `read-only: true`), and the answer and the audit log say so. The joiner lands on the session the connection with that `id` has open; the opener sees who watches. An id belongs to its key; a join with no session open, or of another key's id, is refused with why (`join_not_open`). Not in the application's frame yet (`item:guacamole-json-join-in-a-frame`). `e2e:app-guacamole-json.spec.ts:a join watches the session its id has open`, `rust:a_join_opens_the_session_its_id_has_open_or_says_why`, `rust:a_join_watches_the_session_its_id_has_open_under_its_key`, `rust:a_connection_s_id_join_and_single_use` |
| Encrypted JSON's `singleUse`: a blob that signs in once, a connection that opens once | has | A `singleUse` blob signs in once; a `singleUse` connection opens once, and then its blob is refused too (stricter than Guacamole, which spends only the connection within the one sign-in). Either is refused until its `expires` on every node, the spent mark in the store, and needs an `expires`. `rust:a_single_use_is_refused_the_second_time_on_every_node`, `rust:a_single_use_blob_or_connection_spends_its_blob` |
| Bans an address after repeated failed sign-ins (`guacamole-auth-ban`) | not planned | There is no password to guess at Salsa: OIDC sign-ins fail at the identity provider, which limits them, and a passkey can't be guessed. |
| Restrictions on where and when a person may sign in or connect (`guacamole-auth-restrict`, new in 1.6) | not planned | Not asked for yet; a role's targets and the agent policy are Salsa's restrictions. |
| Quick Connect: a URI typed on home opens a connection no admin made (`guacamole-auth-quickconnect`) | not planned | A target is an admin's decision, with its host trust pinned and the dialer's destination policy applied; an ad hoc address would bypass both. |
| Connection secrets from an external vault (`guacamole-vault`, Keeper Secrets Manager) | not planned | Salsa has its own vault (`check:15.vault.store`); external vaults are designed, not built. |

## Home

| Guacamole 1.6 | Answer | Salsa |
|---|---|---|
| Home lists every connection the person may use, with a filter | has | `e2e:app-home.spec.ts:home lists the user's targets by role, and the search filters them` |
| Connections in a tree of connection groups on home | has | Folders of targets on home (target-groups). `e2e:app-target-folders.spec.ts:an admin makes, renames, moves and removes a folder in Connections, puts a connection in it and grants a role on it, and its person browses to it on home and opens it` |
| Recent Connections: the ones used last, with thumbnails, above All Connections | has | Recent, above the list: the targets the person opened last, newest first (at most 6), from the server's audit log, so they follow the person to another browser; no thumbnails. `e2e:app-recent.spec.ts:home shows the targets the person opened last, newest first, in another browser` |
| A person with exactly one connection is taken straight into it | not planned | Salsa's home is also where a person's agents and sessions are; one click opens the target. |
| How many people use a connection now, beside it | not planned | Admins and auditors see it in Live sessions (below); a person sees who watches their own session. |
| Links to the settings for those who may change them (the user menu) | has | Admins see Connections, Users, Live sessions, Audit log and Agents; others don't. `e2e:app-users.spec.ts:someone who isn't an admin sees no Users`, `e2e:app-admin.spec.ts:someone who isn't an admin sees no Connections` |

## Opening a connection

| Guacamole 1.6 | Answer | Salsa |
|---|---|---|
| A connection opens in the whole window (`#/client/…`) | has | It opens in the app's page under its toolbar, and full screen on request. `e2e:app-session.spec.ts:a terminal opens in the app through the elements, and closes`, `e2e:app-admin.spec.ts:an admin adds an ssh, a vnc and an rdp target in the app, and each opens` |
| Several connections open at once, the others shown as thumbnails to switch to | has | Sessions in tabs, each kept open while the person is elsewhere, and Ctrl+K's search to open another beside them or switch to one by name, from any page. `e2e:app-workspace.spec.ts:three sessions open at once in tabs`, `e2e:app-workspace.spec.ts:a session stays open while the person goes home and back`, `e2e:app-palette.spec.ts:as a quick switcher, from another page and from the workspace` |
| Full screen | has | `e2e:app-session.spec.ts:a terminal opens in the app through the elements, and closes`, `e2e:desktop-resize.spec.ts:full screen resizes the desktop to the screen` |
| Disconnected: a Reconnect button, and an automatic reconnect with a countdown | has | A dropped connection resumes the same session on its own. `e2e:app-workspace.spec.ts:a dropped connection shows as reconnecting in its tab and its bar` |
| The connection's errors in words (unreachable, refused credentials, host key mismatch) | has | `e2e:terminal.spec.ts:reports a host key mismatch`, `e2e:auth-prompts.spec.ts:a wrong answer fails the session with auth_failed`, `e2e:desktop-kerberos.spec.ts:a wrong password at the sign-in dialog ends the open with auth_failed` |
| Credentials asked for at connect when the connection has none | has | Keyboard-interactive prompts for SSH, and an RDP target set to ask for the person's own account. `e2e:app-session-controls.spec.ts:keyboard-interactive prompts show in the app's dialog`, `e2e:desktop-kerberos.spec.ts:a target that asks shows the sign-in dialog` |
| Leaving the page with a connection open asks first | has | `e2e:desktop-input.spec.ts:leaving the page with a desktop open asks first` |

## The menu inside a session (Ctrl+Alt+Shift)

| Guacamole 1.6 | Answer | Salsa |
|---|---|---|
| The menu itself, opened with Ctrl+Alt+Shift | has | The session's toolbar and Session menu; Ctrl+Alt+Shift+Enter moves the keyboard to it from the session. `e2e:app-session.spec.ts:the escape chord leaves the session for its toolbar`, `e2e:app-workspace-keyboard.spec.ts:the session menu used` |
| Clipboard: a text box that holds the remote clipboard, and pastes into the session what is typed there | has | No box needed: Ctrl+Shift+V (or the menu's Paste) sends the local clipboard, and the session's copied text reaches the local clipboard. `e2e:app-session.spec.ts:a terminal pastes the local clipboard with Ctrl+Shift+V, and a selection reaches it`, `e2e:app-session-controls.spec.ts:pastes the local clipboard`, `e2e:desktop-clipboard.spec.ts:text selected in the desktop reaches the local clipboard` |
| Where the browser won't write the clipboard, the text stays in the menu's box | has | A toast whose button copies it. `e2e:app-session-controls.spec.ts:text the browser won't write to the clipboard shows a toast whose button copies it` |
| Input method: None, Text input (a box for an IME or a phone's keyboard) | has | Composition goes to the desktop directly: accents, CJK and emoji. `e2e:desktop-input.spec.ts:composed text reaches a vnc desktop: accents, CJK and emoji` |
| Input method: the on-screen keyboard, with Ctrl, Alt, Esc and Tab keys that latch | not planned | On a desktop computer the session menu sends what the local keyboard can't (Ctrl+Alt+Del, Win, Alt+Tab: `e2e:app-session-controls.spec.ts:the session menu sends Ctrl+Alt+Del`); a touch keyboard belongs with mobile (VISION's ninth item), which has no item yet. |
| Mouse mode: absolute (pointer) or relative (touchpad), for touch screens | not planned | With mobile, as above. A mouse has pointer lock and relative motion in full screen (`e2e:desktop-cursor.spec.ts:a locked pointer's motion reaches an rdp host as relative input`). |
| Zoom: a scale for the remote display, and auto-fit to the window | has | A desktop larger than its panel opens fitted to it, and the Session menu's Zoom has Fit to window and Actual size (100%), kept per tab; no free scale (Guacamole's 10–300%). `e2e:app-desktop-fit.spec.ts:a vnc desktop larger than its panel opens fitted, a click lands on the pixel under it fitted and at 100%, and the Session menu switches between them`. An RDP desktop takes the window's size, and a VNC one where its server can: `e2e:desktop-resize.spec.ts:the desktop follows the window once a resize ends`. |
| Devices: a file browser of the connection's SFTP filesystem or RDP drive, to download from | has | The session's Files browses the account's folders, a page at a time, takes files and whole folders (as one ZIP) from them, and makes new ones: over the session's own connection for SSH, and for a desktop over the SSH target it names or its Salsa client. `e2e:app-files.spec.ts:a folder goes up whole and comes down as one ZIP, and a new folder is made there`, `rust:folders_are_listed_a_page_at_a_time_and_made`, `check:desktop.files.via` |
| File transfers: upload by dropping a file on the session, with progress | has | In every kind of session: files and whole folders dropped on it, or chosen in its Files panel; each transfer shows its progress, speed and time left, with Pause and Cancel, and goes on after a broken connection. `e2e:app-files.spec.ts:a person uploads and downloads files in an ssh session, from the session menu and by dropping one`, `e2e:app-files-rdp.spec.ts:files dropped on an rdp desktop are pasted there`, `e2e:app-files-desktop.spec.ts:a vnc desktop moves files over the ssh connection picked in its form`, `rust:files_upload_whole_or_not_at_all` |
| Share: a link from a sharing profile, for another person to join | has | A join link opens the session for a second window as a viewer, and the opener sees who watches. `e2e:app-workspace.spec.ts:a join link opens the session in a second window as a viewer`, `e2e:desktop-watch.spec.ts:the opener sees who is watching, and a banner when someone joins`. Another person's join is the next row. |
| The share link opened by another person (a join with no account of its own, or another user) | has | Differently: **Share a watch link** lets another signed-in user who may use the target watch; nobody joins without an account. `e2e:app-share.spec.ts:who may use its target watches it` |
| Who has joined: "N users" and "X joined" notices | has | `e2e:desktop-watch.spec.ts:the opener sees who is watching, and a banner when someone joins`, `e2e:app-live.spec.ts:an admin sees, watches and ends live sessions` |
| Disconnect, Home and Logout from the menu | has | Close in the toolbar; the banner's links and the user menu. `e2e:app-session.spec.ts:a terminal opens in the app through the elements, and closes`, `e2e:app-shell.spec.ts:the user menu works from the keyboard` |
| The connection's statistics (`guacamole-display-statistics`: frame rate, latency) | has | The session's Details: the transport, the egress, the display, the keyboard and the sound. `e2e:app-session-controls.spec.ts:the details show the transport, the egress, the display, the keyboard and the sound` |

## Connections and connection groups

The administration (Settings, Connections). Each protocol's parameters follow, section by section
as Guacamole's form has them.

| Guacamole 1.6 | Answer | Salsa |
|---|---|---|
| New Connection, edit, delete | has | Connections, Add a connection, a target's page, Delete. `e2e:app-admin.spec.ts:an admin adds an ssh, a vnc and an rdp target in the app, and each opens`, `e2e:app-admin.spec.ts:deleted from the list`, `e2e:app-admin-keyboard.spec.ts:an admin adds a target and deletes it with the keyboard alone` |
| Clone a connection | has | Duplicate, with its secret's binding shown. `e2e:app-admin.spec.ts:a target is duplicated with its secret's binding shown` |
| The form shows every parameter of the protocol, the password among them | has | Differently: the form shows what the kind needs, and a password goes to the vault through Set a password, bound to the target, never stored in it. `e2e:app-admin.spec.ts:a desktop's password under 8 bytes is given in the form's New secret`, `unit:web/app/src/admin/schema-form.test.ts:the form model covers every member of TargetSettingsSchema` |
| A refused save names the bad field | has | `e2e:app-admin.spec.ts:the server's validation errors are named at their fields and in the summary` |
| Import connections from a CSV, JSON or YAML file (with their users' and groups' permissions) | has | Differently: `salsa import guacamole` takes a Guacamole's own database dump (pg_dump's or mysqldump's) or its user-mapping.xml: its SSH, VNC and RDP connections become targets with their passwords in the vault, its groups roles, its connection groups folders (with a grant on each that its people's permissions in Guacamole carry), and its users' roles are granted to their emails; it reports every parameter Salsa leaves out or does its own way. Salsa's own batch is `salsa target add` in a script. `e2e:app-guacamole-import.spec.ts:a Guacamole user-mapping.xml is imported, and its user opens its connection in the app`, `rust:a_guacamole_dump_becomes_targets_secrets_and_grants_and_a_second_run_adds_the_pinned`, `rust:a_dump_maps_to_targets_secrets_and_grants`, `rust:nested_connection_groups_are_folders_whose_grants_their_people_use` |
| Connection groups (organizational): folders of connections, and permission on a folder | has | A folder's roles are inherited by its targets (target-groups). `e2e:app-target-folders.spec.ts:an admin makes, renames, moves and removes a folder in Connections, puts a connection in it and grants a role on it, and its person browses to it on home and opens it` |
| Balancing connection groups: one connection of several, by weight, with failover and session affinity | not planned | A pool of identical hosts is designed, not built (targets made on demand, with warm pools). |
| Concurrency: maximum connections, and maximum per user, per connection or group | not planned | Not asked for; Salsa's limits are per person and per agent (`check:22.limits.edge`). |
| Load balancing attributes (weight, failover only) | not planned | With balancing groups, above. |
| guacd attributes: which guacd proxies the connection (host, port, TLS), for a connection reached from another network | not planned | Every node dials every target, and a node with reach of its own isn't planned (`design/reliability-and-scale.md`, "Several nodes"). A computer on a network Salsa can't dial runs the Salsa client, which connects out. |
| Each connection's history (who, when, how long, from where) on its page | has | Recordings filtered by the target. `e2e:app-recordings.spec.ts:a closed terminal session is found in Recordings by its target, kind and date` |
| Wake-on-LAN before connecting (every protocol's `wol` section) | not planned | Not asked for; Salsa's targets are servers and VMs that are on. |

### SSH

| Guacamole 1.6 | Answer | Salsa |
|---|---|---|
| Network: host name, port | has | `e2e:app-admin.spec.ts:an admin adds an ssh, a vnc and an rdp target`, `check:54.admin.api` |
| Network: the host key, optional (none given: any key is trusted) | has | Required: a pin or a host CA, and the form's Fetch reads the key from the host for the admin to pin (nothing is trusted on first use). A mismatch refuses the session. `e2e:app-admin-host-trust.spec.ts:an admin pins an ssh host key fetched from the host, and the target opens`, `e2e:terminal.spec.ts:reports a host key mismatch`, `check:14.host.trust`, `check:01.ssh.hostkey` |
| Network: a connection timeout | not planned | The dialer's own; not a target's setting. |
| Authentication: user name and password | has | The password from the vault, tried after Salsa's certificate. `e2e:auth-prompts.spec.ts:a vaulted password logs in with no prompt and never reaches the page`, `check:15.auth.password` |
| Authentication: a private key and its passphrase in the connection | has | Differently: Salsa signs a short-lived certificate for each session from its SSH user CA, so no key is stored in a target. `check:14.certs.contents`, `check:14.certs.hostbound` |
| Authentication: asked at connect when not given | has | Keyboard-interactive prompts in the app's dialog. `e2e:app-session-controls.spec.ts:keyboard-interactive prompts show in the app's dialog` |
| Display: colour scheme, font name and size | not planned | The terminal follows the app's light or dark theme and the browser's zoom (`e2e:terminal-fidelity.spec.ts:queries see the browser's theme and cell size`); no one has asked for more. |
| Display: scrollback size | not planned | The terminal's scrollback is fixed and the recording keeps everything (`e2e:app-skipped-lines.spec.ts:a skipped-lines marker in a live terminal shows its lines`). |
| Display: read-only (no input reaches the host) | not planned | A viewer is read-only (`e2e:terminal-sync.spec.ts:viewer input is ignored`); a target that no one may type into isn't asked for. |
| Clipboard: disable copy, disable paste | has | Per target: OSC 52 writes allowed or denied, and the link schemes OSC 8 may use. `e2e:terminal-fidelity.spec.ts:a blocked side effect shows a notice`, `e2e:terminal-fidelity.spec.ts:an allowed clipboard write reaches the clipboard` |
| Session: a command run instead of the shell; locale; time zone; keepalive interval | not planned | Agents run commands as jobs (`check:05.jobs.run`); a person's session is the user's shell, as the host sets it up. |
| Behavior: backspace code, terminal type | not planned | Salsa's terminal is xterm-compatible (`check:03.term.vttest`); not asked for. |
| Typescript: a text log of the session | has | Every terminal session is recorded, and its lines read as text. `check:18.history.lines`, `e2e:history.spec.ts:an agent session's recording plays as a transcript` |
| Recording: a path to record to, opt-in per connection, with output, mouse and keys in or out | has | Every session is recorded, always, verified and anchored (VISION's guardrails), and nothing is set per target. `check:16.rec.capture`, `check:16.rec.input`, `check:16.rec.failclosed` |
| SFTP: file transfer in the session, its root, upload and download each allowed or not | has | The SSH target's File transfers setting (both, upload, download or off), checked at each transfer and audited when it refuses; the files are the account's, from its home folder (no other root). A file has no size limit but one the operator sets. `e2e:app-files.spec.ts:a target with file transfers off refuses an upload and a download`, `rust:files_obey_the_targets_setting_the_sessions_owner_and_the_limits` |

### VNC

| Guacamole 1.6 | Answer | Salsa |
|---|---|---|
| Network: host name, port | has | Or a WebSocket URL with a pinned certificate. `e2e:app-admin.spec.ts:an admin adds an ssh, a vnc and an rdp target`, `check:47.ws.targets` |
| Authentication: password, and user name (Apple Remote Desktop, VeNCrypt) | has | A VNC password from the vault, and Apple Remote Desktop's user. `check:desktop.vnc.servers`, `check:desktop.vnc.tests-required`, `check:24.vnc.open` |
| Authentication: VeNCrypt with TLS and X.509 | has | VeNCrypt's X.509 TLS (X509None, X509Vnc and X509Plain), to a certificate the target pins or one signed by a CA the admin gives. Anonymous TLS, and Plain without TLS, are refused. `e2e:desktop-vencrypt.spec.ts:a vnc target pinned to its TigerVNC server's certificate opens over VeNCrypt X509Vnc, and takes keys`, `rust:rfb_vencrypt_x509`, `rust:rfb_vencrypt_refusals`, `check:desktop.vnc.vencrypt` |
| Display: colour depth, swap red and blue, force lossless, compression and quality levels, encodings | has | Differently: Salsa chooses the encodings itself and sends the desktop as AV1 video, or its exact pixels with `?egress=rects`. `e2e:desktop-video.spec.ts:a vnc desktop opens over V, shows egress: v, and takes typing`, `e2e:desktop-video.spec.ts:with ?egress=rects the desktop stays lossless` |
| Display: Tight's zlib streams (its lossless forms) | has | A person's session asks for Tight with no JPEG quality level; the gateway inflates its four zlib streams (fill, and the copy, palette and gradient filters) into exact pixels. An agent's session stays on ZRLE. `rust:rfb_tight_decodes_into_raw_tiles`, `rust:rfb_rejects_malformed_tight`, `check:desktop.vnc.servers` |
| Display: Tight's JPEG | has | A person's page on a LAN gets the server's JPEG as it came (Guacamole decodes and re-encodes it); other viewers, the recording and agents' observations get `salsa frame`'s picture of the same JPEGs, and an agent's session never asks for JPEG. `rust:rfb_tight_jpeg_passes_through_once_asked`, `rust:rfb_rejects_malformed_tight_jpeg`, `rust:vnc_agent_session_never_asks_for_jpeg`, `rust:frame_draws_a_jpeg_rect_of_its_size`, `check:desktop.vnc.jpeg`, `e2e:desktop-tight-jpeg.spec.ts:a LAN page on a TigerVNC desktop gets Tight's JPEG, a watcher and the recording get V's picture` |
| Display: the cursor drawn locally or by the server | has | The server's cursor shape, drawn by the browser. `e2e:desktop-hidpi.spec.ts:the cursor is an image-set at 2x` |
| Display: read-only, and disable the server's own input | not planned | A viewer is read-only (`e2e:desktop.spec.ts:a viewer who joins sees the desktop and can't type into it`); a read-only target isn't asked for. |
| Display: the desktop resized to the browser's window (`disable-display-resize` turns it off) | has | ExtendedDesktopSize: the page asks for its panel in CSS pixels and follows it, where the server takes SetDesktopSize (TigerVNC's Xvnc); a server that refuses (x11vnc) keeps its size. Always on. `e2e:desktop-resize.spec.ts:a vnc desktop follows the window in CSS pixels once a resize ends`, `e2e:desktop-resize.spec.ts:a vnc session's Resizes are its own, after an rdp one on the same page sent some` |
| Clipboard: its encoding, disable copy, disable paste | has | Text both ways in UTF-8 where the server has the Extended Clipboard, Latin-1 otherwise, and per target both, either direction or off. `check:desktop.vnc.clipboard`, `e2e:desktop-clipboard.spec.ts:a to-remote target blocks the desktop's text`, `e2e:desktop-clipboard.spec.ts:a from-remote target blocks a paste` |
| Repeater: a destination host and port behind a VNC repeater | not planned | Not asked for. |
| Reverse connection: the VNC server connects to guacd | not planned | A computer that Salsa can't dial runs the Salsa client, which connects out and carries its VNC server's desktop (`design/reliability-and-scale.md`, "Several nodes"). |
| Audio: PulseAudio from the VNC host | not planned | Not asked for; RDP has sound. |
| Recording (as SSH's) | has | Every desktop session is recorded and plays back. `e2e:desktop-playback.spec.ts:a vnc desktop's recording plays back to its last picture` |
| SFTP beside the VNC connection | has | The desktop names an SSH target (**Move files over SSH**, `--files-via`), whose login and host key its files use; each of the two File transfers settings must allow a direction. An import makes that target of Guacamole's `sftp-*` parameters. `check:desktop.files.via`, `rust:sftp_beside_a_desktop_is_its_files_connection` |

### RDP

| Guacamole 1.6 | Answer | Salsa |
|---|---|---|
| Network: host name, port | has | `e2e:app-admin.spec.ts:an admin adds an ssh, a vnc and an rdp target`, `check:26.rdp.targets` |
| Authentication: user name, password, domain | has | From the vault, or the person's own account asked at open. `check:40.krb.login`, `e2e:desktop-kerberos.spec.ts:a target that asks shows the sign-in dialog and opens with the person's own account` |
| Authentication: Kerberos | has | Kerberos first, NTLM an opt-in. `e2e:desktop-kerberos.spec.ts:a kerberos rdp target opens in the browser, and its login is kerberos` |
| Authentication: security mode (NLA, NLA extended, TLS, RDP, VMConnect, any) and disable authentication | not planned | Salsa takes NLA (CredSSP), and TLS alone as an opt-in for a host without NLA (`e2e:desktop-legacy.spec.ts:a host without NLA opens with the tls opt-in`), with the host's certificate pinned either way (`check:26.rdp.refusals`). It has no RDP security or VMConnect mode, and no way to disable authentication. |
| Authentication: the certificate ignored, trusted on first use, or given as fingerprints (new in 1.6) | has | The certificate's SHA-256 is pinned, always: the form's Fetch shows the host's certificate (subject, issuer, validity, SHA-256) for the admin to pin. `e2e:app-admin-host-trust.spec.ts:an admin pins an rdp certificate fetched from the host, and the target opens`, `check:26.rdp.refusals`, `check:27.rdp.probe` |
| Remote Desktop Gateway (host, port and credentials) | not planned | RD Gateway is designed, not built. |
| Basic: the keyboard layout of the server | has | Detected from the browser, or set in Preferences. `e2e:desktop-keyboard.spec.ts:a detected layout opens an rdp desktop in physical mode with that layout`, `e2e:desktop-keyboard.spec.ts:the setting overrides detection` |
| Basic: initial program, client name, time zone, touch input, console session | not planned | Not asked for; the client name Salsa sends is the session's code, which finds the session in Salsa from the host's logs. RDPEI (touch) and RemoteApp are designed, not built. |
| Display: width, height, DPI, colour depth, resize method | has | The desktop takes the window's size and the screen's scale, and follows a resize. `e2e:desktop-resize.spec.ts:the desktop follows the window once a resize ends`, `e2e:desktop-hidpi.spec.ts:an rdp desktop is asked for in device pixels, at scale 200` |
| Display: force lossless; GFX on or off | has | Differently: the host's own codecs reach the browser (passthrough), or AV1 video. `e2e:desktop-passthrough.spec.ts:an rdp desktop opens over passthrough and is the X screen exactly`, `e2e:desktop-rdp.spec.ts:an rdp desktop that sends Progressive shows over V` |
| Display: read-only | not planned | A viewer is read-only (`e2e:desktop-rdp.spec.ts:a viewer who joins an rdp session sees it over V and can't type into it`); a read-only target isn't asked for. |
| Clipboard: normalize line endings, disable copy, disable paste | has | Text both ways, per target both, either direction or off. `check:29.kc.clipboard`, `e2e:desktop-clipboard.spec.ts:a from-remote target blocks a paste, with a notice` |
| Device redirection: audio out (or kept on the host, or off) | has | Out, or off per target: an rdp target's **Sound** off (Guacamole's `disable-audio`, which the import maps) joins no sound channel, so nobody who opens it hears anything, whatever their own Mute says. It is in the target form, the API's `RdpSettings.audio`, `salsa target add --audio off` and `salsa target list --json`'s `audio`. Kept on the host (`console-audio`) isn't planned. `e2e:desktop-audio.spec.ts:an rdp desktop plays the target's sound over WebTransport datagrams`, `e2e:desktop-audio.spec.ts:Mute silences the sound and stays on after a reload`, `e2e:desktop-audio.spec.ts:an rdp target whose sound is off plays none, whatever Mute says, and plays once the form turns it on`, `rust:rdp_audio_is_a_target_s_own_and_its_edit_is_kept`, `rust:rdp_person_sessions_join_rdpsnd_and_agents_and_the_probe_do_not` |
| Device redirection: a drive, its upload and download each allowed or not | has | The Salsa drive, which holds what the person offers and takes what is copied to it; the target's File transfers setting says which directions. `rust:rdp_drive_files_cross_both_ways`, `rust:no_direction_no_drive` |
| Device redirection: microphone, printing (to PDF), static channels | not planned | Microphone and Print-to-PDF are designed, not built. |
| Performance: wallpaper, theming, font smoothing, full-window drag, desktop composition, menu animations, the caches | not planned | Salsa asks the host for GFX with its own capabilities, by the target's class (`full` or `lean`) and never by these flags (`check:27.rdp.progressive`). |
| RemoteApp: one application instead of the desktop | not planned | Designed, not built. |
| Preconnection PDU (Hyper-V and VM consoles) | not planned | Hyper-V consoles are designed, not built. |
| Load balancing info (an RDS connection broker's cookie) | has | Differently: no cookie to type. Salsa follows a broker's redirection to the session hosts the target lists, and to no other. `rust:a_redirect_is_followed_to_a_listed_host_by_its_fqdn`, `rust:a_redirect_that_isn_t_to_a_listed_fqdn_fails_closed` |
| Recording (as SSH's, with touch) | has | `e2e:desktop-playback.spec.ts:an rdp passthrough recording plays back to the live session's last picture` |
| SFTP beside the RDP connection | has | As VNC's. `check:desktop.files.via`, `rust:sftp_beside_a_desktop_is_its_files_connection` |

### Telnet and Kubernetes

| Guacamole 1.6 | Answer | Salsa |
|---|---|---|
| Telnet connections, with regular expressions that find the login prompts | not planned | Telnet sends passwords in the clear; SSH covers the hosts Salsa is for. |
| Kubernetes: a shell in a pod's container (`kubectl exec`), with client certificates | not planned | Kubernetes and Docker exec are designed, not built. |

## Users, user groups and permissions

| Guacamole 1.6 | Answer | Salsa |
|---|---|---|
| A list of users with their name, organization and last activity, and a filter | has | Users: their sign-in, roles and last sign-in, and a search. `e2e:app-users-keyboard.spec.ts:an admin finds a user and saves their roles` |
| New User: a user name and a password, who can then sign in | has | Differently: an admin invites a person by email in Users, and the link they get makes a local account with a passkey (no password) and signs them in; a used or withdrawn link is refused. `e2e:app-invite.spec.ts:an admin invites a person, who joins with a passkey and sees the targets of their role; a used or withdrawn link is refused`, `check:app.invites.api` |
| A permission given before the person's first sign-in | has | A role granted to an email in Roles (or with the invitation), held from the person's first sign-in; `salsa user grant` does it too (`check:10.access.roles`). `e2e:app-invite.spec.ts:an admin grants a role to an email before its first sign-in, and the person has it at their first`, `check:app.invites.api` |
| Delete a user | has | Remove, in Users: they are signed out and their roles go. `e2e:app-admin-roles.spec.ts:an admin removes a person` |
| Login disabled | has | Turned off: their live sessions end at once, and their sign-in is refused with the reason. `e2e:app-users.spec.ts:an admin gives a user a role, turns them off, which ends their session and sign-in, and turns them on` |
| An admin can't lock themselves out | has | `e2e:app-users.spec.ts:an admin can't turn off their own account or take away their own admin role` |
| Profile: full name, email, organization, role | has | From the identity provider: the name and the email, shown in Users. `check:56.people.api`, `e2e:app-users.spec.ts:an admin gives a user a role` |
| Restrictions: account valid from and until, hours of access, time zone | not planned | The identity provider's; Salsa turns an account off at once. |
| Permissions on each connection, given to a user or a group | has | Differently: a target admits roles, and a person holds roles. `e2e:app-admin.spec.ts:a user of the role the admin grants finds the new target and opens it`, `check:10.access.roles` |
| User groups, with member users and member groups, and their permissions | has | Roles: granted to people's emails and to service principals, listed with their holders and targets. `e2e:app-users-a11y.spec.ts:users, a user and roles`, `check:56.people.api`. Nested groups: not planned (not asked for). |
| System permissions: administer, audit (new in 1.6), create users, groups, connections, connection groups, sharing profiles | has | The admin roles, and the auditor role, which reads recordings, live sessions and the audit log and changes nothing. `e2e:app-recordings.spec.ts:an admin and an auditor read everyone's`, `e2e:app-live.spec.ts:an auditor reads them` |
| Finer system permissions (one may create connections but not users) | has | Differently: by kind of role, not by permission. A sysadmin manages connections and people and reads no recording; an auditor reads and changes nothing; an approver confirms agents' held actions. `e2e:app-admin-roles.spec.ts:a sysadmin has the settings and nothing an auditor reads`, `e2e:app-approver.spec.ts:a call held for an approver waits for another person` |
| Change own password permission | not planned | No passwords (above). |
| Someone without the permission doesn't see, and can't reach, the administration | has | `e2e:app-users.spec.ts:the users and roles routes refuse them`, `check:56.admin.refused` |

## Sharing profiles

| Guacamole 1.6 | Answer | Salsa |
|---|---|---|
| A sharing profile on a connection (its only parameter: read-only or not), which the menu's Share offers | has | Differently: no profile to set up. A join link is always offered, and a join is always read-only. `e2e:app-workspace.spec.ts:a join link opens the session in a second window as a viewer`, `e2e:tickets.spec.ts:a join link joins with a ticket of its own` |
| A share that gives the other person the keyboard and mouse | not planned | Input has one holder at a time (the input lease); a person takes over from an agent, not a second person from the first (`e2e:watch.spec.ts:a person watches an agent's desktop, takes over and hands it back`). |
| Shared with a person who has no account | not planned | Every viewer of a session is signed in and audited (the security model's first rule). |
| Shared with another user of the connection | has | As a watcher. `e2e:app-share.spec.ts:who may use its target watches it` |

## Active sessions

| Guacamole 1.6 | Answer | Salsa |
|---|---|---|
| Settings, Active Sessions: who, which connection, from where, since when, with a filter | has | Live sessions: who, where, since when and who is attached, each with a thumbnail, followed as sessions start and end. `e2e:app-live.spec.ts:an admin sees, watches and ends live sessions as they start and end`, `e2e:app-live-thumbs.spec.ts:each live session shows a thumbnail` |
| Kill sessions (several at once) | has | End a session: its people are told an admin ended it, and it is audited. `e2e:app-live.spec.ts:an admin sees, watches and ends live sessions`, `check:app.live.api` |
| Join an active session to watch it | has | `e2e:app-live.spec.ts:an admin sees, watches and ends live sessions` |

## History

| Guacamole 1.6 | Answer | Salsa |
|---|---|---|
| Settings, History: every connection's use, by user, start, duration and remote host, searched | has | Recordings, filtered by who, target, kind and dates. `e2e:app-recordings.spec.ts:a closed terminal session is found in Recordings by its target, kind and date`, `check:57.recordings.api` |
| A person's own history in their user's page | has | A person reads their own recordings; an admin filters by who. `e2e:app-recordings.spec.ts:a person reads only their own recordings` |
| History downloaded as CSV | has | Differently: the audit log, filtered, saved as JSON Lines. `e2e:app-live.spec.ts:an admin searches the audit log by who, what and when and exports it` |
| The administration's changes and sign-ins in the history | has | Differently: the hash-chained audit log, anchored, holds the administration's changes, every session opened and ended, and every sign-in, failed sign-in and sign-out (`login`), each with how and from which address, failed ones counted rather than written one by one; and passkeys added and removed, passkey confirmations and agents' refused credentials. **Users** shows each person's last sign-in. `e2e:app-sign-in.spec.ts:a sign-in, a failed one and a sign-out are in the audit log, with the method, the address and why`, `rust:sign_ins_sign_outs_and_passkeys_are_audited_with_their_address`, `e2e:app-live.spec.ts:an admin searches the audit log`, `check:17.audit.log`, `check:17.anchor.tamper` |

## Recordings and their playback

| Guacamole 1.6 | Answer | Salsa |
|---|---|---|
| A connection's recording, when its path is set (`guacamole-history-recording-storage` plays it in the browser) | has | Every session is recorded, always, a person's and an agent's. `check:16.rec.capture`, `check:24.vnc.recording` |
| View from a history entry: the player | has | `e2e:app-recordings.spec.ts:a closed terminal session is found in Recordings by its target, kind and date, and plays back` |
| Play, pause and seek | has | `e2e:app-recordings-keyboard.spec.ts:a recording is found, played, sought and its speed changed`, `e2e:desktop-playback.spec.ts:seeking shows the picture the recording held at that moment` |
| Playback speed | has | 1× to 16×. `e2e:app-recordings-keyboard.spec.ts:its speed changed` |
| A timeline of screen and keyboard activity, and the key log, filtered | item | Salsa's player lists an agent's calls and seeks to each (`e2e:app-recordings.spec.ts:its calls beside it seek to each call`); the timeline's events, approvals and click overlays are `item:recording-timeline-and-export`'s playback depth. |
| A recording played while its session goes on | has | `e2e:recordings.spec.ts:a live session is listed as live` |
| Download a recording (as a file guacenc turns into video) | has | Download from the player. `e2e:app-recordings-keyboard.spec.ts:a recording is found, played, sought` |
| A video file of a recording | has | An MP4 (AV1, with the sound): the player's Video tab, and `salsa recording export`. `rust:a_desktop_recording_exports_as_an_mp4` |
| A recording's sound | has | `e2e:desktop-playback.spec.ts:a recording's sound plays at 1x to 8x in step with the picture, and not at 16x` |

## Preferences and languages

| Guacamole 1.6 | Answer | Salsa |
|---|---|---|
| Preferences kept for the person (in the database) | has | Kept by the server across sign-ins. `e2e:app-preferences.spec.ts:preferences are kept by the server across a new sign-in` |
| Change password | not planned | No passwords (above); passkeys are added and removed in Preferences (`e2e:app-passkeys.spec.ts:a person adds a passkey in Preferences`). |
| Display language, from 15 (Catalan, Chinese, Czech, Dutch, English, French, German, Italian, Japanese, Korean, Norwegian, Polish, Portuguese, Russian, Spanish) | not planned | English only. Every string is already in one catalogue (`web/app/src/messages/en.ts`, `check:53.app.messages`), so a language is a file of its own; none is asked for yet. |
| Time zone for dates | has | Dates show in the browser's own time zone. `unit:web/app/src/audit.test.ts:an audit filter becomes the log's query, its days local midnights` |
| Default input method and default mouse mode | not planned | With the on-screen keyboard and touch, above. |
| Show recent connections, and how many | has | Whether home shows them, kept by the server; how many is the API's `limit` (6 in the app). `e2e:app-recent.spec.ts:Preferences hides them` |

## What Salsa adds on the same screens

Not counted above, because Guacamole 1.6 has no such thing to compare with:

- **Test connection**, on a saved target's page: whether the host was reached, its key or
  certificate trusted and the credentials taken, or what failed.
- **A save over someone else's change is refused**, and Reload shows theirs. In Guacamole the last
  save wins.
- **An agent's sessions in Live sessions**, to watch, take over and hand back.
- **A recording proved untampered**: verified where it is made, anchored, and refused by the player
  if it was altered.
- **HTML and images on an RDP desktop's clipboard**, both ways, beside the text.
- **A light and a dark theme**, and keyboard preferences: the chord that leaves a session, the RDP
  keyboard layout, Cmd as Ctrl, and a screen-reader mode for terminals.

---

Apache Guacamole and Apache are trademarks of The Apache Software Foundation. Other names are the
property of their owners. Salsa is not affiliated with or endorsed by any of them.

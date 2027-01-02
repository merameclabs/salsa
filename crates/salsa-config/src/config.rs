//! The `--config` file: TOML. Which tables it may hold depends on the mode.
//!
//! **`--dev`** reads targets, a terminal side-effect policy and the agent API's settings. Its
//! `[[target]]` tables provision the inventory (`salsa_control::inventory`):
//!
//! ```toml
//! [terminal]                            # optional: the default for every target
//! osc52 = "deny"                        # "deny" (default) or "allow-write"
//! osc8_schemes = ["http", "https"]      # the default
//!
//! [[target]]
//! name = "dev-ssh"
//! kind = "ssh"
//! host = "127.0.0.1"
//! port = 2222
//! user = "dev"                          # 1–255 bytes, no whitespace or control character
//! host_key_sha256 = "SHA256:<base64>"   # the host key's pin, as `ssh-keygen -lf` prints it, or:
//! # host_ca = "ssh-ed25519 AAAA…"       # a host CA whose host certificate names `host`
//! max_sessions = 10                     # optional: the sshd's MaxSessions, channels per
//!                                       # connection; 2–256 (agent sessions only)
//! sudo_path = "/usr/bin/sudo"           # optional: the target's sudo, an absolute path (agent
//!                                       # sessions only)
//! password_ref = "dev-password"         # optional: the vault secret that holds the account's
//!                                       # password, tried after the certificate
//! tags = ["prod"]                       # optional: tags policies read, at most 16,
//!                                       # each ^[a-z0-9][a-z0-9-]{0,62}$
//!
//! [target.terminal]                     # optional: overrides [terminal] for this target, key by key
//! osc52 = "allow-write"
//!
//! [[target]]                            # a VNC desktop
//! name = "dev-vnc"
//! kind = "vnc"                          # "ssh", "vnc" or "rdp"
//! host = "127.0.0.1"
//! port = 5900
//! password_ref = "dev-vnc-password"     # optional: the vault secret for VNC authentication
//! # cert_sha256 = "…"                   # optional: the VNC server's certificate's SHA-256, for
//!                                       # VeNCrypt's X.509 TLS; or, not both:
//! # cert_ca = '''-----BEGIN CERTIFICATE-----
//! # …'''                                # the CA that signed it for host, in PEM, or "webpki"
//! tags = ["lab"]                        # optional, as for ssh targets
//! clipboard = "both"                    # optional, for vnc and rdp targets: "both",
//!                                       # "to-remote", "from-remote" or "off"
//! clipboard_max_bytes = 1048576         # optional: the most UTF-8 bytes of one transfer, 1 to
//!                                       # 1048576
//! clipboard_formats = "text-html-image" # optional: the formats that cross (the rich clipboard):
//!                                       # "text", "text-html", "text-image" or "text-html-image"
//! clipboard_max_image_bytes = 8388608   # optional: the most bytes of one image (a PNG), 1 to
//!                                       # 8388608
//! files = "both"                        # optional, for every kind: which directions people may
//!                                       # move files in: "both", "upload", "download" or "off".
//!                                       # A vnc or rdp target's default is its clipboard's
//! files_via = "dev-host"                # optional, for vnc and rdp targets: the ssh target whose
//!                                       # SFTP moves its files, as far as its own `files`
//!                                       # allows too
//!
//! [jobs]                                # optional: shell jobs (the agent API)
//! ttl_s = 86400                         # how long a finished job's spool directory is kept
//! ```
//!
//! **Login mode** (without `--dev`) reads the OIDC provider, and nothing that `--dev` reads:
//! targets live in the inventory (`salsa target add`). `--config` is optional, and so is `[oidc]`:
//! without an identity provider, people sign in with passkeys alone, and
//! a server with no admin opens first run, whose link `salsa serve` writes on stderr.
//!
//! ```toml
//! [oidc]                                    # optional: the identity provider
//! issuer = "https://127.0.0.1:5556/dex"     # https; compared exactly (discovery, iss)
//! client_id = "salsa"                       # 1–255 visible ASCII characters
//! client_secret_file = "oidc-client-secret" # relative to the config; no group or other
//!                                           # permission bits; its first line is the secret
//! scopes = ["openid", "email", "profile"]   # optional, this default; must include "openid"
//! ca_file = "idp-ca.pem"                    # optional: PEM certificates trusted for the IdP
//!
//! [login]
//! session_ttl_s = 43200                     # optional: 300–604800
//!
//! [oauth]                                   # optional: the MCP authorization server
//! cimd = true                               # optional, this default: accept CIMD clients
//! ca_file = "cimd-ca.pem"                   # optional: PEM certificates trusted for CIMD
//!                                           # fetches, besides the web PKI's roots
//! ```
//!
//! `--dev` refuses `[oauth]`: it has no authorization server.
//!
//! **Login mode** also takes `[admin]`: who administers the server through
//! the API and the app (the inventory's targets and the vault's secrets, under `/api/v1/admin/`).
//!
//! ```toml
//! [admin]                                   # optional: without it, roles = ["admin"]
//! roles = ["admin"]                         #; 1–16 role names, each
//!                                           # ^[a-z0-9][a-z0-9-]{0,62}$, no duplicate, none
//!                                           # of them `[recording] auditor_role`
//! step_up = true                            # optional: a person's risky
//!                                           # admin changes, and their seeing someone
//!                                           # else's screen, need a recent passkey
//! unlisted_watch = false                    # optional (invisible monitoring): an admin may
//!                                           # watch another's session unlisted, audited
//! sysadmin_roles = ["ops"]                  # optional (admin roles): 1–16 role names whose
//!                                           # holders change the settings and read nothing
//!                                           # of what people do; none is in `roles`, or is
//!                                           # `[recording] auditor_role`
//! approver_roles = ["approve"]              # optional (approver role): 1–16 role names
//!                                           # whose holders decide the calls a policy holds
//!                                           # for an approver (`@hold("approver")`), others'
//!                                           # agents' only; none is in another list
//! ```
//!
//! A signed-in user, or a service principal, is an admin when one of its roles is listed (`salsa
//! user grant EMAIL admin`), from its next request on. A hosted MCP client or a connector token
//! never is. `--dev` refuses `[admin]`: its browser and its dev principal are admins.
//!
//! **The three kinds of admin** (admin roles; `design/security.md` §10). A role of `roles` makes
//! an admin, who does everything. A role of `sysadmin_roles` makes a sysadmin: the admin API
//! (targets, secrets, policy, people, agents' access), and no more of the recordings, the audit
//! log, the live sessions or another's session than anyone has. `[recording] auditor_role` makes
//! an auditor (a user), who reads the recordings, the audit log and the live sessions, and changes
//! nothing. Only an admin gives or takes away a role of these three kinds, so a sysadmin can't
//! make themselves, or a service principal, an admin or an auditor.
//!
//! **Approvers** (approver role). A role of `approver_roles` makes an approver: a person who
//! decides the calls a policy holds with `@hold("approver")`, each but those of their own agents
//! (no self-approval). An admin is an approver too. Only an admin gives or takes away the role.
//!
//! A target has exactly one of `host_key_sha256` and `host_ca`. It has no
//! key: each session logs in with a certificate from Salsa's user CA (`salsa ca show`), for the
//! principal `NAME/USER`, which the host lists in its `AuthorizedPrincipalsFile`.
//!
//! **Both modes** take `[ssh]`, the session certificates' lifetime and how
//! long a keyboard-interactive prompt waits for its answer:
//!
//! ```toml
//! [ssh]
//! cert_ttl_s = 3600       # optional: a session certificate's lifetime in seconds, 6–3600
//! prompt_timeout_s = 60   # optional: seconds a target's prompt waits in the browser, 5–600
//!                         # (keyboard-interactive, and an rdp prompt target's sign-in)
//! ```
//!
//! Certificates renew at a third of their life. A shorter one narrows how long a certificate
//! taken from a compromised adapter stays useful.
//!
//! **Secrets live in the vault**, which `salsa secret` manages and only the
//! keys process reads: a target's `password_ref` and a job's `sudo_secret_ref` name vault
//! secrets.
//!
//! **Both modes** take `[[mcp.client]]`: an MCP host's wait cap, for a host whose own tool-call
//! timeout is shorter than Salsa's waits (`salsa_edge::mcp::hosts`):
//!
//! ```toml
//! [[mcp.client]]                        # optional, repeatable: the wait cap for one MCP
//! name = "openai-mcp"                   # client, by its self-reported clientInfo.name (exact,
//! max_wait_ms = 4000                    # 1–128 bytes, no control characters); 1000–25000.
//!                                       # It overrides a built-in cap, tighter or looser: the
//!                                       # one built in is 4000 for "mcp", the Python mcp
//!                                       # package's default name
//! ```
//!
//! **Both modes** take `[dialer] allow_loopback = true` (default false), which lets the dialer
//! connect to loopback targets without `--dev`, and `[tls]`, a certificate to serve instead of the
//! self-signed one:
//!
//! ```toml
//! [tls]
//! cert_file = "salsa.crt"   # PEM: the server's certificate first, then any intermediates
//! key_file = "salsa.key"    # PEM: its private key (PKCS#8, PKCS#1 or SEC1); no group or other
//!                           # permission bits
//! ```
//!
//! Both keys are required when the table is there, and relative paths are relative to the config
//! file. The edge reads the files at startup (`salsa_ledger::tls::load_configured`); the config's
//! parse never does.
//!
//! **Both modes** take `[notify]`: push services the operator names. A person's
//! push subscription is otherwise sent to over `https:` on a public address alone, as a CIMD
//! fetch is; one on a listed origin may be `http:`, and its addresses are checked by the targets'
//! destination policy (loopback with `--dev` or `allow_loopback`), as an LLM provider's are:
//!
//! ```toml
//! [notify]
//! push_services = ["http://127.0.0.1:4555"]   # at most 8 origins, http(s)://HOST[:PORT]
//! ```
//!
//! **Both modes** take `[teams]`: a Microsoft Teams bot, through which Salsa tells
//! people what their runs need and a run messages a person. The bot is an Azure Bot whose
//! messaging endpoint is `PUBLIC_URL/teams/messages`; its client secret is the first line of a file
//! with no group or other permission bits, as `[oidc]`'s is:
//!
//! ```toml
//! [teams]
//! app_id = "00000000-0000-0000-0000-000000000000"   # the bot's Microsoft app id
//! app_password_file = "teams-bot-secret"             # its client secret, relative to the config
//! tenant = "botframework.com"   # optional: the tenant its token comes from (a single-tenant
//!                               # bot's tenant id); botframework.com by default
//! bot_framework = "http://127.0.0.1:4566"   # tests only: a stand-in that answers for every
//!                                           # Bot Framework, Entra and Graph endpoint
//! other_recipients = ["manager@contoso.example", "contoso.example"]   # optional
//! ```
//!
//! `other_recipients` lists who a run's `message_person` may reach
//! besides Salsa's users: an address, or a domain (`contoso.example` or `@contoso.example`, its
//! addresses alone, not its subdomains'), at most [`MAX_OTHER_RECIPIENTS`], kept lowercase. Such a
//! person is found by their email in the tenant's directory, so `tenant` must name it.
//!
//! **Both modes** take `[slack]` and `[discord]`: the same bot in Slack and in
//! Discord. A Slack app's Events API and interactivity both point at `PUBLIC_URL/slack/events`; a
//! Discord application's interactions endpoint is `PUBLIC_URL/discord/interactions`. Each secret is
//! the first line of a file with no group or other permission bits. `agent_words = false`, in
//! `[teams]`, `[slack]` or `[discord]`, keeps what the agent says and what is held out of that
//! chat's notifications (`true` by default):
//!
//! ```toml
//! [slack]
//! bot_token_file = "slack-bot-token"            # the app's bot token, xoxb-…
//! signing_secret_file = "slack-signing-secret"  # what Slack signs its requests with
//! api = "http://127.0.0.1:4567"                 # tests only: a stand-in for slack.com
//!
//! [discord]
//! application_id = "1234567890123456789"   # the application's id
//! public_key = "…64 hex digits…"           # its Ed25519 public key, which signs interactions
//! bot_token_file = "discord-bot-token"     # its bot's token
//! api = "http://127.0.0.1:4568"            # tests only: a stand-in for discord.com
//! ```
//!
//! **Both modes** take `[smtp]`: the mail server through which a person with
//! no browser subscribed to notifications gets them by e-mail, at their account's verified email.
//! The dialer dials it, and only it, by the targets' destination policy, as an LLM provider: the
//! operator named it. Its password is the first line of a file with no group or other permission
//! bits, as `[oidc]`'s client secret is:
//!
//! ```toml
//! [smtp]
//! host = "smtp.example.com"
//! port = 587                      # optional: 587 for starttls, 465 for tls, 25 for none
//! security = "starttls"           # optional: starttls (the default), tls, or none (plain SMTP,
//!                                 # for a relay on this machine: never with a user)
//! user = "salsa@example.com"      # optional, with password_file: Salsa signs in (AUTH PLAIN)
//! password_file = "smtp-password" # relative to the config
//! from = "salsa@example.com"      # the address notifications come from
//! ```
//!
//! **Both modes** take `[x_displays]`: the X display of
//! each desktop target, by the target's name, where a desktop act's decision reads the title of
//! the window it is in (`context.window`, `salsa_edge::xwindow`). `":N"` is a display on this machine
//! (an X server and its VNC server here), read over its socket, `/tmp/.X11-unix/XN`, with no
//! authorization. `"SSH_TARGET:N"` is display `:N` of
//! the machine an SSH target reaches, the desktop's own: read over an agent session on it, with
//! the account's X cookie (`salsa_edge::xwindow_over`). `"SSH_TARGET:windows"` is the Windows
//! desktop of that target's account, read by `salsa window-reader` there. The SSH target is
//! looked up when a desktop session opens; every other desktop's title is `""`. The dialer's
//! parse accepts it and ignores it.
//!
//! ```toml
//! [x_displays]
//! desk = ":3"             # at most 256 targets
//! lab-desk = "lab-ssh:1"  # display :1 of the machine SSH target lab-ssh reaches
//! ```
//!
//! **Both modes** take `[recording]`, every key optional. Every terminal
//! session is recorded, with the policy that holds when it opens:
//!
//! ```toml
//! [recording]
//! mode = "best_effort"      # or "fail_closed": freeze input, then end the session, when the
//!                           # spool falls behind
//! input = false             # record what the controller types, redacting input the target
//!                           # doesn't echo
//! freeze_after_s = 30       # fail_closed's N: input freezes at N s of lag, and the session ends
//!                           # at 2N; 5–300
//! auditor_role = "auditor"  # login mode: users with this role may list and play every
//!                           # recording; --dev accepts it and changes nothing
//! agent_rate = "paced"      # or "full_rate": an agent's desktop that no one watches takes
//!                           # about 2 frames a second outside its calls, so its
//!                           # recording holds about that; "full_rate" by default under
//!                           # fail_closed
//! audit_track = false       # true: a desktop with a salsa frame (not a lean one) also records
//!                           # a 2-a-second AV1 video of its picture, which its recording's
//!                           # video is muxed from at once instead of replayed; it costs about
//!                           # 30 MB and up to 2% of a core per 1080p session
//! checkpoints = true        # false: a desktop with a salsa frame records no display
//!                           # checkpoints, the zstd snapshots of its picture (every 5 s at most,
//!                           # when it changed) that its player seeks to at once and shows on
//!                           # its seek bar
//! ```
//!
//! **Both modes** take `[policy]`, every key optional. The dialer's parse
//! accepts it and ignores it.
//!
//! ```toml
//! [policy]
//! confirm_ttl_s = 300   # how long an approval waits for its decision, and then for its call:
//!                       # 10–3600
//! ```
//!
//! **Both modes** take `[limits]`, every key optional: each agent's budgets,
//! the same for every agent, counted per agent id in the edge's memory. The dialer's parse
//! accepts it and ignores it.
//!
//! ```toml
//! [limits]
//! calls_per_minute = 1200  # each agent's MCP and REST calls: 1–100000
//! sessions = 40            # each agent's open sessions: 1–1000
//! jobs = 64                # each agent's running and queued jobs: 1–10000
//! runs = 16                # each person's agent runs going at once: 1–1000
//! run_wait_s = 604800      # the longest wait of an agent run's wait_for, in seconds:
//!                          # 60–2592000 (30 days)
//! run_provider_wait_s = 600  # how long an agent run asks its LLM provider again after a rate
//!                            # limit, an overload or a connection that failed: 10–86400
//! run_unanswered_s = 86400   # how long a person's run stays put on an action nobody confirmed in
//!                            # time, for them to ask again: 0–2592000; 0: it goes on
//! run_checks_per_s = 200     # the instance's checks of waiting agent runs a second, every
//!                            # node's together: 1–100000
//! ```
//!
//! **Both modes** take `[budget]`, every key optional: the frame budget the
//! edge keeps for its own node. The dialer's parse accepts it and ignores it.
//!
//! ```toml
//! [budget]
//! desktops = 28        # desktop sessions with a salsa frame at once: 1–10000.
//!                      # Default: one per 256 MiB of the host's memory (MemTotal), at least 4
//! encode_units = 36    # V encoding at once, in units of 640 x 360 at 30 frames a second:
//!                      # 1–1000000. Default: 9 per CPU (available_parallelism)
//! lean_launch = true   # false: a person's rdp desktop opened over passthrough with every
//!                      # place taken is refused at_capacity, instead of opening lean (its
//!                      # adapter alone: no display checkpoints or audit track, and joinable
//!                      # only once its host makes Epochs and a place has freed)
//! ```
//!
//! **Both modes** take `[resync]` (storm control, `design/reliability-and-scale.md` §1), every key
//! optional: the node's bucket for the `Epoch`s and V key frames its desktops' viewers are owed to
//! resync (`crate::resync`), which a thousand desktops resuming at once after an edge restart
//! share. The dialer's parse accepts it and ignores it.
//!
//! ```toml
//! [resync]
//! events_per_s = 50          # resyncs a second, a second's worth at once: 1–100000
//! bytes_per_s = 50000000     # their key frames' bytes a second: 100000–100000000000
//! ```
//!
//! **Both modes** take `[pre_auth]` (pre-auth hardening, `design/reliability-and-scale.md` §1),
//! every key optional: the caps on connections that haven't authenticated yet
//! (`salsa_edge::pre_auth`). The dialer's parse accepts it and ignores it.
//!
//! ```toml
//! [pre_auth]
//! per_address = 64        # connections one address (IPv6: its /64) may have unproven: 1–1000000
//! quic_retry_above = 256  # QUIC connections unproven beyond which a new client must prove its
//!                         # address first (a Retry): 0–1000000
//! uncapped = ["127.0.0.1", "::1"]  # addresses no cap applies to: a proxy before the server
//! ```
//!
//! **Both modes** take `[embed]`: the exact origins whose pages may embed
//! Salsa's terminals and desktops, and the service principals whose backends mint their tickets
//! (`POST /api/v1/embed/tickets`). Both keys are required, each a list of 1–32; without the table
//! nothing embeds Salsa.
//!
//! ```toml
//! [embed]
//! origins = ["https://portal.example.com", "http://localhost:8453"]  # scheme://host[:port], exact
//! principals = ["portal"]                                             # --dev: only "dev"
//! ```
//!
//! **Both modes** take `[cgroups]` and `[compartments]`, which `salsa serve` reads and
//! checks itself ([`serve`]). The edge's and the dialer's parses accept them and ignore them.
//!
//! **Both modes** take `[[witness]]`, repeatable, at most 8: where every
//! anchor goes, in order, off the gateway. A witness that is down never touches sessions.
//!
//! ```toml
//! [[witness]]
//! name = "usb"                                 # ^[a-z0-9][a-z0-9-]{0,62}$, unique
//! kind = "file"                                # "file" or "webhook"
//! path = "/media/witness/salsa-anchors.jsonl"  # file: an absolute path, off the gateway's disk
//!
//! [[witness]]
//! name = "siem"
//! kind = "webhook"
//! url = "https://siem.example.com/salsa/anchors"   # webhook: https only
//! ca_file = "siem-ca.pem"                      # webhook, optional: PEM certificates trusted
//!                                              # besides the web PKI's roots; relative to the
//!                                              # config file, and read at start
//! ```
//!
//! **Both modes** take `[siem]`: the SIEM every audit entry goes to, in `seq`
//! order, each entry in OCSF (`salsa_ledger::siem`): as RFC 5425 syslog over TLS to `host`, or as
//! OTLP log records to `otlp`, an OpenTelemetry collector's or SIEM's OTLP/HTTP endpoint (one of
//! the two). A SIEM that is down never touches sessions: entries wait in the audit log until it
//! takes them.
//!
//! ```toml
//! [siem]
//! host = "siem.example.com"   # a name or an IP address
//! port = 6514                 # optional: RFC 5425's 6514 by default
//! ca_file = "siem-ca.pem"     # optional: PEM certificates trusted besides the web PKI's roots;
//!                             # relative to the config file, and read at start
//!
//! # or, instead of host and port:
//! otlp = "https://collector.example.com:4318"   # https only; the entries go to its /v1/logs
//! ```
//!
//! **Both modes** take `[files]`, every key optional: a person's file transfers. Which directions
//! a target allows is the target's own.
//!
//! ```toml
//! [files]
//! max_bytes = 10000000000   # the largest file; any size without it
//! part_bytes = 8388608      # the largest part of an upload, each a request: 262144–67108864
//! links = true              # short addresses for a remote computer with no other way for files
//! ```
//!
//! **Both modes** take `[dlp]`: a DLP webhook that decides each clipboard transfer
//! of a desktop session, both ways, after the target's own policy (`salsa_ledger::dlp`). The
//! transfer crosses only when the webhook answers 2xx with `{"allow": true}`: a refusal, any other
//! answer, an error, no answer within `timeout_ms`, or a webhook that is down refuses it (`dlp`).
//!
//! ```toml
//! [dlp]
//! url = "https://dlp.example.com/salsa/clipboard"   # https only
//! ca_file = "dlp-ca.pem"   # optional, as [siem]'s
//! timeout_ms = 2000        # optional: 100–10000, 2000 by default; keys typed after a paste wait
//!                          # for its answer
//! send = "content"         # optional: "content" (each format's bytes, with its SHA-256) or
//!                          # "digest" (its SHA-256 and size alone); "content" by default
//! ```
//!
//! **Both modes** take `[[webhook]]`, up to 16: an address of a service principal's own program
//! (`dev`'s in `--dev`), told when one of its runs needs a person, and when one ended
//! (`salsa_ledger::webhooks`). Each message is signed with the secret, as Standard Webhooks has it.
//!
//! ```toml
//! [[webhook]]
//! principal = "portal"                       # a service principal's name
//! url = "https://portal.example.com/salsa"   # https, or http to this machine's loopback alone
//! secret_file = "portal-webhook"             # mode 0600; its first line is whsec_ and the base64
//!                                            # of 24 to 64 random bytes
//! ca_file = "portal-ca.pem"                  # optional, as [siem]'s
//! server = false                             # true: told too when the server's disk is nearly full
//! ```
//!
//! **Both modes** take `[telemetry]`: the server's metrics, with no per-session
//! label, to an OpenTelemetry collector over OTLP/HTTP (JSON), every `interval_s`, and each call
//! an agent makes as a span (`salsa_edge::telemetry`).
//!
//! ```toml
//! [telemetry]
//! otlp = "https://collector.example.com:4318"   # https only; metrics go to its /v1/metrics,
//!                                               # spans to its /v1/traces
//! ca_file = "collector-ca.pem"                   # optional, as [siem]'s
//! interval_s = 60                                # optional: 1–3600, 60 by default
//! ```
//!
//! **Both modes** take `[storage]`: the S3-compatible bucket the recordings and the anchor log
//! go to, each object under Object Lock in compliance mode (`salsa_ledger::storage`).
//! The bucket must have Object Lock enabled. The secret access key is the first line of a file
//! with no group or other permission bits, as `[oidc]`'s client secret is. The dialer's parse
//! accepts it and ignores it.
//!
//! ```toml
//! [storage]
//! bucket_url = "https://acme-recordings.s3.us-east-2.amazonaws.com"   # https; or path-style,
//!                                                     # https://HOST[:PORT]/BUCKET
//! region = "us-east-2"
//! access_key_id = "AKIA…"
//! secret_access_key_file = "s3-secret"   # relative to the config
//! retain = "365d"            # how long each object is locked: N then m, h, d or y (365 d);
//!                            # 1 minute to 100 years
//! prefix = "gw1/"            # optional: before every key; letters, digits, -._~ and /
//! ca_file = "storage-ca.pem" # optional, as [siem]'s
//! ```
//!
//! Unknown keys are errors.

use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use salsa_control::inventory::{
    Files as FileModes, Osc52, RdpAudio, RdpClass, RdpLogin, RdpLoginInput,
};
use salsa_control::rdp_login::{self, Style};
use salsa_control::rdp_session_hosts::SessionHost;
use salsa_control::store::Location;
use salsa_control::{oidc, sessions, validate};
use salsa_ipc::{RecordingMode, SshTarget, TerminalPolicy};
use serde::Deserialize;
use zeroize::Zeroizing;

pub mod guacamole_json;
pub mod serve;

pub use salsa_control::inventory::{Target, TargetKind};
pub use salsa_control::validate::{
    DEFAULT_MAX_SESSIONS, DEFAULT_SUDO_PATH, FORBIDDEN_SCHEMES, MAX_PATH, MAX_SCHEMES,
    MAX_SESSIONS_RANGE, valid_name,
};

/// Whether `text` holds only what a key or a bucket path may: unreserved characters and `/`.
pub fn plain_path(text: &str) -> bool {
    text.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"-._~/".contains(&b))
}

/// The default and the range of `[jobs] ttl_s`.
pub const DEFAULT_JOB_TTL_S: u64 = 86_400;
pub const MAX_JOB_TTL_S: u64 = 2_592_000;

/// The default and the range of `[ssh] cert_ttl_s`, in seconds.
pub const DEFAULT_CERT_TTL_S: u32 = 3600;
pub const MIN_CERT_TTL_S: u32 = 6;
pub const MAX_CERT_TTL_S: u32 = salsa_ipc::keys::CERT_MAX_TTL_S;

/// The default and the range of `[ssh] prompt_timeout_s`, in seconds.
pub const DEFAULT_PROMPT_TIMEOUT_S: u32 = 60;
pub const MIN_PROMPT_TIMEOUT_S: u32 = 5;
pub const MAX_PROMPT_TIMEOUT_S: u32 = 600;

/// The default and the range of `[recording] freeze_after_s`, in seconds.
pub const DEFAULT_FREEZE_AFTER_S: u32 = 30;
pub const MIN_FREEZE_AFTER_S: u32 = 5;
pub const MAX_FREEZE_AFTER_S: u32 = 300;
/// The default `[recording] auditor_role`.
pub const DEFAULT_AUDITOR_ROLE: &str = "auditor";

/// The default and the range of `[outage] stale_after_s`, the outage model's T, in seconds.
pub const DEFAULT_STALE_AFTER_S: u32 = 300;
pub const MIN_STALE_AFTER_S: u32 = 5;
pub const MAX_STALE_AFTER_S: u32 = 3600;
/// The default and the range of `[outage] lease_s`, in seconds: 4 h, and at most a day.
pub const DEFAULT_LEASE_S: u32 = 4 * 3600;
pub const MIN_LEASE_S: u32 = 10;
pub const MAX_LEASE_S: u32 = 86_400;

/// The default and the range of `[policy] confirm_ttl_s`, in seconds.
pub const DEFAULT_CONFIRM_TTL_S: u64 = 300;
pub const CONFIRM_TTL_S: std::ops::RangeInclusive<u64> = 10..=3600;

/// A `[limits]` key: its name, its default, its range and its field.
pub type LimitKey = (
    &'static str,
    u32,
    std::ops::RangeInclusive<u32>,
    fn(&mut Limits) -> &mut u32,
);

/// `[limits]`' keys.
/// `runs`: 16 by default, one person's.
/// `run_wait_s`: a week by default, at most 30 days.
/// `run_provider_wait_s`: ten minutes by default, at most a day.
/// `run_unanswered_s`: a day by default, at most 30 days; 0 doesn't wait, nor does an embedder's
/// run.
/// `run_checks_per_s`: 200 by default, the instance's
/// (each node takes its share), which at about 5 store transactions a check is about 1,000 a
/// second: what one Postgres carries beside the bar's sessions.
pub const LIMITS: [LimitKey; 8] = [
    ("calls_per_minute", 1200, 1..=100_000, |l| {
        &mut l.calls_per_minute
    }),
    ("sessions", 40, 1..=1000, |l| &mut l.sessions),
    ("jobs", 64, 1..=10_000, |l| &mut l.jobs),
    ("runs", 16, 1..=1000, |l| &mut l.runs),
    ("run_wait_s", 604_800, 60..=2_592_000, |l| &mut l.run_wait_s),
    ("run_provider_wait_s", 600, 10..=86_400, |l| {
        &mut l.run_provider_wait_s
    }),
    ("run_unanswered_s", 86_400, 0..=2_592_000, |l| {
        &mut l.run_unanswered_s
    }),
    ("run_checks_per_s", 200, 1..=100_000, |l| {
        &mut l.run_checks_per_s
    }),
];

/// `[budget] desktops`' range.
pub const BUDGET_DESKTOPS: RangeInclusive<u32> = 1..=10_000;
/// `[budget] encode_units`' range.
pub const BUDGET_ENCODE_UNITS: RangeInclusive<u32> = 1..=1_000_000;

/// `[pre_auth] per_address`' and `quic_retry_above`'s ranges.
pub const PRE_AUTH_PER_ADDRESS: RangeInclusive<u32> = 1..=1_000_000;
pub const PRE_AUTH_QUIC_RETRY_ABOVE: RangeInclusive<u32> = 0..=1_000_000;

/// `[resync] events_per_s`' and `bytes_per_s`' ranges.
pub const RESYNC_EVENTS: RangeInclusive<u32> = 1..=100_000;
pub const RESYNC_BYTES: RangeInclusive<u64> = 100_000..=100_000_000_000;

/// Which tables a parse accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// `--dev`: targets, `[terminal]` and `[jobs]`; no `[oidc]` or `[login]`.
    Dev,
    /// Login mode: `[oidc]` (optional) and `[login]`; none of `--dev`'s tables.
    Login,
}

/// The parsed config file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// `--dev`'s `[[target]]` tables, which provision the inventory.
    pub targets: Vec<Target>,
    pub jobs: Jobs,
    /// `[[mcp.client]]`: MCP clients' wait caps, in both modes.
    pub mcp_clients: Vec<McpClient>,
    /// `[oidc]`, with its secret read (login mode only).
    pub oidc: Option<Oidc>,
    /// `[login] session_ttl_s`.
    pub session_ttl_s: i64,
    /// `[ssh] cert_ttl_s`: a session certificate's lifetime.
    pub cert_ttl_s: u32,
    /// `[ssh] prompt_timeout_s`: how long a keyboard-interactive prompt waits for its answer,
    /// and an rdp prompt target's sign-in round.
    pub prompt_timeout_s: u32,
    /// `[dialer] allow_loopback`.
    pub allow_loopback: bool,
    /// `[sandboxes]`: where agents' sandbox targets may be, in both modes.
    pub sandboxes: crate::dial::allow::Sandboxes,
    /// `[embed]`: the origins that may embed Salsa and the service
    /// principals that mint their tickets; `None`, as without the table, embeds nothing.
    pub embed: Option<Embed>,
    /// `[guacamole_json]`: sign-ins by Guacamole's encrypted JSON; `None`,
    /// as without the table, refuses every blob.
    pub guacamole_json: Option<guacamole_json::GuacamoleJson>,
    /// `[tls]`: the certificate and key files, not yet read.
    pub tls: Option<TlsFiles>,
    /// `[recording]`.
    pub recording: Recording,
    /// `[outage]`.
    pub outage: Outage,
    /// `[[witness]]`, in config order.
    pub witnesses: Vec<Witness>,
    /// `[oauth]` (login mode only).
    pub oauth: OauthConfig,
    /// `[policy] confirm_ttl_s`: how long an approval lives.
    pub confirm_ttl_s: u64,
    /// `[limits]`: each agent's budgets.
    pub limits: Limits,
    /// `[budget]`: the frame budget.
    pub budget: Budget,
    /// `[budget]`'s defaults on this host, read with the config (before the edge's sandbox, which
    /// hides `/proc/meminfo`): what the settings' view shows beside the values.
    pub budget_defaults: Budget,
    /// `[resync]`: the node's resyncs' rates (storm control).
    pub resync: Resync,
    /// `[pre_auth]`: the caps on connections not yet authenticated (`salsa_edge::pre_auth`).
    pub pre_auth: PreAuth,
    /// `[rdp] h264_decoder`: `salsa frame`'s H.264 decoder, the operator's
    /// choice. The Video profile needs it: without it every session is Text, whatever a target's
    /// readiness data says.
    pub h264_decoder: Option<H264Decoder>,
    /// `[gpu] backend` is `nvenc`: the GPU broker makes H.264, and takes the desktops whose
    /// opener decodes that.
    pub nvenc: bool,
    /// `[admin] roles`: a user or a service principal with one of them is
    /// an admin. `["admin"]` without the table in login mode, and empty in
    /// `--dev`, whose principals are admins.
    pub admin_roles: Vec<String>,
    /// `[admin] sysadmin_roles` (admin roles): a user or a service principal with one of them, and
    /// none of `admin_roles`, is a sysadmin: the admin API, and nothing an auditor reads. Empty
    /// without the key.
    pub sysadmin_roles: Vec<String>,
    /// `[admin] approver_roles` (approver role): a user with one of them decides the calls a
    /// policy holds for an approver, but their own agents'. Empty without the key.
    pub approver_roles: Vec<String>,
    /// `[admin] step_up`: whether a person's risky admin changes, and their
    /// seeing someone else's screen (a recording, a watch, Live's thumbnails), need a passkey
    /// they used within `salsa_edge::step_up::STEP_UP_S`. On by default; login mode's only.
    pub step_up: bool,
    /// `[admin] unlisted_watch` (invisible monitoring): whether an admin may watch another's
    /// session unlisted, kept out of its participant list (`session.watched_unlisted`). Off by
    /// default.
    pub unlisted_watch: bool,
    /// `[notify] push_services`: push services the operator names, which a
    /// person's push subscription may name over `http:` and on any address the destination
    /// policy allows. Any other subscription's endpoint is `https:` on a public address.
    pub push_services: Vec<PushService>,
    /// `[teams]`: the Microsoft Teams bot, if one is set up.
    pub teams: Option<Teams>,
    /// `[slack]`: the Slack app, if one is set up.
    pub slack: Option<Slack>,
    /// `[discord]`: the Discord application's bot, if one is set up.
    pub discord: Option<Discord>,
    /// `[smtp]`: the mail server notifications go out through, if one is
    /// set up.
    pub smtp: Option<Smtp>,
    /// `[siem]`: the SIEM the audit log goes to, if one is set up.
    pub siem: Option<Siem>,
    /// `[telemetry]`: the OpenTelemetry collector the metrics go to, if any.
    pub telemetry: Option<Telemetry>,
    /// `[[webhook]]`: where each service principal's own program is told of its runs.
    pub webhooks: Vec<Webhook>,
    /// `[dlp]`: the webhook that decides each clipboard transfer, if one is set
    /// up.
    pub dlp: Option<Dlp>,
    /// `[files]`: what a file transfer may be.
    pub files: Files,
    /// `[storage]`: the bucket the recordings go to, if one is set up.
    pub storage: Option<Storage>,
    /// `[x_displays]`: the X display of each desktop target, by the target's name, where a
    /// desktop act's decision reads the title of the window it is in.
    pub x_displays: std::collections::BTreeMap<String, XDisplay>,
    /// `[client] downloads`: the directory whose `salsa-client-OS-ARCH` files
    /// the edge serves at `/download/`, for computers that enrol as client targets. Unset, those
    /// shipped with the binary ([`shipped_clients`]). `None`: no downloads, and the app says so.
    pub client_downloads: Option<PathBuf>,
    /// `[store]`: where the instance's store is, when it
    /// isn't `salsa.db` in the state directory, and how many connections to it a node holds.
    pub store: StoreSettings,
    /// `[node]`: this node's name and address, and `--dev`'s stand-ins for
    /// another machine and a wrong clock.
    pub node: NodeSettings,
}

/// `[node]`.
///
/// ```toml
/// [node]
/// name = "a"                   # this node's name: 1 to 63 letters, digits and -, first a
///                              # letter or digit. Default: one made at its first start, kept
///                              # in the state directory
/// address = "10.0.0.5:8443"    # HOST:PORT, where the other nodes reach it. Default: its
///                              # listener's (this machine's name for 0.0.0.0 or ::)
/// url = "https://n2.salsa.example.com"   # this node's own public URL, where
///                              # a page connects straight to a session it holds: https, a host
///                              # and a port, no path. Optional: without it, a page reaches its
///                              # session through the instance's URL and the relay
/// dev_machine = "other"        # --dev only: start as if on another machine than the others
/// dev_clock_offset_s = 7       # --dev only: start as if this machine's clock were 7 s ahead
/// dev_lost_after_s = 4         # --dev only: give another node up after 4 s of silence, not
///                              # 15, for a check that waits for it: 3 to 15
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NodeSettings {
    pub name: Option<String>,
    pub address: Option<String>,
    /// `url`: `https://HOST[:PORT]`, the host in lowercase and no `:443`.
    pub url: Option<String>,
    pub dev_machine: Option<String>,
    /// Milliseconds.
    pub dev_clock_offset_ms: i64,
    /// `dev_lost_after_s`: how long another node is silent before this one gives it up, when not
    /// [`salsa_control::nodes::GONE_AFTER`].
    pub dev_lost_after: Option<std::time::Duration>,
}

impl NodeSettings {
    /// How long another node is silent, while this one beats, before this one gives it up:
    /// [`salsa_control::nodes::GONE_AFTER`], unless `--dev` says less.
    pub fn lost_after(&self) -> std::time::Duration {
        self.dev_lost_after
            .unwrap_or(salsa_control::nodes::GONE_AFTER)
    }
}

/// `[node] name`'s rule.
pub const NODE_NAME_RULE: &str =
    "must be 1 to 63 lowercase letters, digits and -, starting with a letter or a digit";

/// Whether `name` is a node's name: [`NODE_NAME_RULE`]. The rule a node's hello checks its names
/// by too, so that the two never differ.
pub use salsa_ipc::keys::valid_node_name as node_name_ok;

/// `[node]`'s keys.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NodeTable {
    name: Option<String>,
    address: Option<String>,
    url: Option<String>,
    dev_machine: Option<String>,
    dev_clock_offset_s: Option<i64>,
    dev_lost_after_s: Option<u64>,
}

/// `[store]`'s keys.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StoreTable {
    path: Option<PathBuf>,
    url: Option<String>,
    password_file: Option<PathBuf>,
    ca_file: Option<PathBuf>,
    connections: Option<u64>,
}

/// `[store]`.
///
/// ```toml
/// [store]
/// path = "/srv/salsa/instance.db"   # a SQLite file several nodes on one machine share
/// # or, for nodes on more than one machine, a Postgres database:
/// url = "postgres://salsa@db.internal:5432/salsa"   # no password in it
/// password_file = "/etc/salsa/store-password"      # the login's password, when it needs one
/// ca_file = "/etc/salsa/store-ca.pem"              # TLS, the server's certificate verified
///                                                  # against this CA and the URL's host name
/// connections = 6                                  # the most this node's server holds at once
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreSettings {
    /// Where the store is: `None`, `salsa.db` in the state directory.
    pub location: Option<Location>,
    /// `connections` on Postgres: the most connections the edge holds to it at once (the
    /// dialer holds one more). On SQLite the edge's own pool.
    pub connections: usize,
}

impl Default for StoreSettings {
    fn default() -> Self {
        Self {
            location: None,
            connections: STORE_CONNECTIONS,
        }
    }
}

/// `[store] connections`' default: with the dialer's one, 7 a node, so that ten nodes (70) and
/// their CLIs fit a Postgres with its default `max_connections` (100, 3 kept for superusers).
pub const STORE_CONNECTIONS: usize = 6;

/// `[store] connections`' most.
const STORE_CONNECTIONS_MAX: u64 = 64;

/// `[store]`, checked, with `password_file`'s password and `ca_file`'s CA read: paths relative
/// to the config file (`resolve`).
fn store_settings(
    table: Option<StoreTable>,
    resolve: &dyn Fn(PathBuf) -> PathBuf,
) -> Result<StoreSettings> {
    let Some(table) = table else {
        return Ok(StoreSettings::default());
    };
    let mut settings = StoreSettings::default();
    match (table.path, table.url) {
        (Some(_), Some(_)) => bail!(
            "[store] has both path (a SQLite file) and url (a Postgres database): one store, so one of them"
        ),
        (Some(path), None) => {
            if table.password_file.is_some()
                || table.ca_file.is_some()
                || table.connections.is_some()
            {
                bail!(
                    "[store] password_file, ca_file and connections go with url (Postgres), not with path"
                );
            }
            settings.location = Some(Location::File(resolve(path)));
        }
        (None, Some(url)) => {
            let password_file = table.password_file.map(resolve);
            let ca_file = table.ca_file.map(resolve);
            settings.location = Some(Location::postgres(
                &url,
                password_file.as_deref(),
                ca_file.as_deref(),
            )?);
            if let Some(n) = table.connections {
                if !(1..=STORE_CONNECTIONS_MAX).contains(&n) {
                    bail!("[store] connections must be 1 to {STORE_CONNECTIONS_MAX}, not {n}");
                }
                settings.connections = n as usize;
            }
        }
        (None, None) => {
            if table.password_file.is_some()
                || table.ca_file.is_some()
                || table.connections.is_some()
            {
                bail!(
                    "[store] password_file, ca_file and connections go with url (Postgres), which it doesn't have"
                );
            }
        }
    }
    Ok(settings)
}

/// `[node]`, checked: the dev keys in `--dev` (or the dialer's parse, which ignores them) alone.
fn node_settings(table: Option<NodeTable>, mode: Option<Mode>) -> Result<NodeSettings> {
    let Some(table) = table else {
        return Ok(NodeSettings::default());
    };
    if let Some(name) = &table.name
        && !node_name_ok(name)
    {
        bail!("[node] name {name:?} {NODE_NAME_RULE}");
    }
    if let Some(address) = &table.address {
        let ok = address.rsplit_once(':').is_some_and(|(host, port)| {
            !host.is_empty() && port.parse::<u16>().is_ok_and(|p| p > 0)
        });
        if !ok || address.len() > 260 || address.contains(char::is_whitespace) {
            bail!(
                "[node] address {address:?} must be HOST:PORT, where the other nodes reach this one"
            );
        }
    }
    let url = table.url.as_deref().map(node_url).transpose()?;
    if mode == Some(Mode::Login) {
        for (given, key) in [
            (table.dev_machine.is_some(), "dev_machine"),
            (table.dev_clock_offset_s.is_some(), "dev_clock_offset_s"),
            (table.dev_lost_after_s.is_some(), "dev_lost_after_s"),
        ] {
            if given {
                bail!("[node] {key} needs --dev");
            }
        }
    }
    let offset = table.dev_clock_offset_s.unwrap_or(0);
    if offset.unsigned_abs() > 86_400 {
        bail!("[node] dev_clock_offset_s is {offset}; it must be from -86400 to 86400");
    }
    if let Some(machine) = &table.dev_machine
        && (machine.is_empty() || machine.len() > 64)
    {
        bail!("[node] dev_machine must be 1 to 64 characters");
    }
    if let Some(lost) = table.dev_lost_after_s
        && !(3..=15).contains(&lost)
    {
        bail!("[node] dev_lost_after_s is {lost}; it must be from 3 to 15");
    }
    Ok(NodeSettings {
        name: table.name,
        address: table.address,
        url,
        dev_machine: table.dev_machine,
        dev_clock_offset_ms: offset * 1000,
        dev_lost_after: table.dev_lost_after_s.map(std::time::Duration::from_secs),
    })
}

/// `[node] url`, checked: `https://HOST[:PORT]`, with no user, path, query or
/// fragment, as its origin: the host in lowercase, and no `:443`.
fn node_url(url: &str) -> Result<String> {
    let rule =
        "must be https://HOST or https://HOST:PORT, this node's own public URL, with no path";
    let parsed = url::Url::parse(url).map_err(|_| anyhow!("[node] url {url:?} {rule}"))?;
    if parsed.scheme() != "https"
        || parsed.host_str().is_none_or(str::is_empty)
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.path() != "/"
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || url.len() > 260
    {
        bail!("[node] url {url:?} {rule}");
    }
    Ok(parsed.origin().ascii_serialization())
}

/// `[teams]`, checked.
#[derive(Clone)]
pub struct Teams {
    /// The bot's Microsoft app id: what its tokens are for (`aud`) and from (`client_id`).
    pub app_id: String,
    /// Its client secret, read from `app_password_file`; `None` in the dialer's parse, which never
    /// reads it.
    pub password: Option<Arc<oidc::ClientSecret>>,
    /// The tenant its token comes from.
    pub tenant: String,
    /// A stand-in for every Bot Framework and Entra endpoint (tests): the origin the bot's
    /// requests go to, `http:` allowed, dialed as an LLM provider is.
    pub bot_framework: Option<PushService>,
    /// Who a run may message besides Salsa's users: addresses and
    /// domains, lowercase.
    pub other_recipients: Vec<Recipient>,
    /// Whether its notifications carry the agent's words (what it says, and what is held).
    pub agent_words: bool,
}

/// The most entries of `[teams] other_recipients`.
pub const MAX_OTHER_RECIPIENTS: usize = 100;

/// One of `[teams] other_recipients`: an address, or a domain whose addresses it allows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Recipient {
    Address(String),
    Domain(String),
}

impl Recipient {
    /// `text` checked: `local@domain`, or `domain` or `@domain`; lowercased.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.to_ascii_lowercase();
        let domain_ok = |d: &str| {
            (1..=253).contains(&d.len())
                && d.split('.').all(|label| {
                    (1..=63).contains(&label.len())
                        && label
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                })
        };
        match text.rsplit_once('@') {
            None => domain_ok(&text).then_some(Self::Domain(text)),
            Some(("", domain)) => domain_ok(domain).then(|| Self::Domain(domain.to_owned())),
            Some((local, domain)) => (local.len() <= 64
                && text.len() <= 320
                && domain_ok(domain)
                && !local.contains('@')
                && local.chars().all(|c| {
                    c.is_ascii_graphic()
                        && !matches!(
                            c,
                            '"' | '(' | ')' | ',' | ':' | ';' | '<' | '>' | '[' | '\\' | ']'
                        )
                }))
            .then(|| Self::Address(text.clone())),
        }
    }

    /// Whether it allows `email` (any case): only an address [`Recipient::parse`] takes, since an
    /// agent wrote it and it goes on to Microsoft Graph's query.
    pub fn allows(&self, email: &str) -> bool {
        let Some(Self::Address(email)) = Self::parse(email) else {
            return false;
        };
        match self {
            Self::Address(a) => *a == email,
            Self::Domain(d) => email
                .rsplit_once('@')
                .is_some_and(|(_, domain)| domain == d),
        }
    }

    /// As the config writes it: the address, or `@domain`.
    pub fn shown(&self) -> String {
        match self {
            Self::Address(a) => a.clone(),
            Self::Domain(d) => format!("@{d}"),
        }
    }
}

/// The secret is never shown or compared.
impl std::fmt::Debug for Teams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Teams")
            .field("app_id", &self.app_id)
            .field("tenant", &self.tenant)
            .field("bot_framework", &self.bot_framework)
            .field("other_recipients", &self.other_recipients)
            .finish_non_exhaustive()
    }
}

impl PartialEq for Teams {
    fn eq(&self, other: &Self) -> bool {
        self.app_id == other.app_id
            && self.tenant == other.tenant
            && self.bot_framework == other.bot_framework
            && self.other_recipients == other.other_recipients
            && match (&self.password, &other.password) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            }
    }
}

impl Eq for Teams {}

/// `[teams]`'s default tenant: Bot Framework's own, for a multi-tenant bot.
pub const TEAMS_DEFAULT_TENANT: &str = "botframework.com";

/// `[teams]`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TeamsTable {
    app_id: String,
    app_password_file: PathBuf,
    tenant: Option<String>,
    bot_framework: Option<String>,
    other_recipients: Option<Vec<String>>,
    #[serde(default = "agent_words")]
    agent_words: bool,
}

/// `agent_words`' default, in each chat's table.
fn agent_words() -> bool {
    true
}

/// `[teams]`, checked; with `read`, its secret file is read.
fn teams(
    table: Option<TeamsTable>,
    resolve: &dyn Fn(PathBuf) -> PathBuf,
    read: bool,
) -> Result<Option<Teams>> {
    let Some(table) = table else {
        return Ok(None);
    };
    let id_like = |s: &str| {
        (1..=128).contains(&s.len())
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.' || b == b'_')
    };
    if !id_like(&table.app_id) {
        bail!(
            "[teams] app_id {:?} must be the bot's Microsoft app id: 1 to 128 letters, digits, \
             '-', '.' or '_'",
            table.app_id
        );
    }
    let tenant = table
        .tenant
        .unwrap_or_else(|| TEAMS_DEFAULT_TENANT.to_owned());
    if !id_like(&tenant) {
        bail!(
            "[teams] tenant {tenant:?} must be a tenant's id or domain: 1 to 128 letters, digits, \
             '-', '.' or '_'"
        );
    }
    let bot_framework = match table.bot_framework {
        None => None,
        Some(origin) => Some(PushService::parse(&origin).ok_or_else(|| {
            anyhow!("[teams] bot_framework {origin:?} must be an origin, http(s)://HOST[:PORT], with no path")
        })?),
    };
    let listed = table.other_recipients.unwrap_or_default();
    if listed.len() > MAX_OTHER_RECIPIENTS {
        bail!(
            "[teams] other_recipients lists {} entries: at most {MAX_OTHER_RECIPIENTS}",
            listed.len()
        );
    }
    let mut other_recipients = Vec::with_capacity(listed.len());
    for entry in &listed {
        let r = Recipient::parse(entry).ok_or_else(|| {
            anyhow!(
                "[teams] other_recipients {entry:?} must be an email address (name@domain) or a \
                 domain (domain, or @domain)"
            )
        })?;
        if !other_recipients.contains(&r) {
            other_recipients.push(r);
        }
    }
    if !other_recipients.is_empty() && tenant == TEAMS_DEFAULT_TENANT {
        bail!(
            "[teams] other_recipients needs tenant: your organisation's tenant id or domain, whose \
             directory Salsa finds those people in (not {TEAMS_DEFAULT_TENANT})"
        );
    }
    let password = if read {
        let path = resolve(table.app_password_file);
        let secret = oidc::read_client_secret(&path).map_err(|e| {
            anyhow!(
                "{}",
                e.replace("[oidc] client_secret_file", "[teams] app_password_file")
            )
        })?;
        Some(Arc::new(secret))
    } else {
        None
    };
    Ok(Some(Teams {
        app_id: table.app_id,
        password,
        tenant,
        bot_framework,
        other_recipients,
        agent_words: table.agent_words,
    }))
}

/// `[slack]`, checked.
#[derive(Clone, PartialEq, Eq)]
pub struct Slack {
    /// The app's bot token (`xoxb-…`), read from `bot_token_file`; `None` in the dialer's parse,
    /// which never reads it.
    pub bot_token: Option<Secret>,
    /// The app's signing secret, read from `signing_secret_file`; `None` as `bot_token` is.
    pub signing_secret: Option<Secret>,
    /// Whether its notifications carry the agent's words.
    pub agent_words: bool,
    /// A stand-in for slack.com (tests): the origin its requests go to, `http:` allowed.
    pub api: Option<PushService>,
}

/// `[discord]`, checked.
#[derive(Clone, PartialEq, Eq)]
pub struct Discord {
    /// The application's id (a snowflake).
    pub application_id: String,
    /// Its Ed25519 public key, which signs each interaction.
    pub public_key: [u8; 32],
    /// Its bot's token, read from `bot_token_file`; `None` in the dialer's parse.
    pub bot_token: Option<Secret>,
    /// Whether its notifications carry the agent's words.
    pub agent_words: bool,
    /// A stand-in for discord.com (tests).
    pub api: Option<PushService>,
}

/// A chat's secret, read from its file: compared by where it was read, never shown.
#[derive(Clone)]
pub struct Secret(pub Arc<oidc::ClientSecret>);

impl PartialEq for Secret {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Secret {}

/// The secrets are never shown.
impl std::fmt::Debug for Slack {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Slack")
            .field("api", &self.api)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for Discord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Discord")
            .field("application_id", &self.application_id)
            .field("api", &self.api)
            .finish_non_exhaustive()
    }
}

/// `[slack]`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SlackTable {
    bot_token_file: PathBuf,
    signing_secret_file: PathBuf,
    #[serde(default = "agent_words")]
    agent_words: bool,
    api: Option<String>,
}

/// `[discord]`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DiscordTable {
    application_id: String,
    public_key: String,
    bot_token_file: PathBuf,
    #[serde(default = "agent_words")]
    agent_words: bool,
    api: Option<String>,
}

/// A chat's stand-in origin, `[TABLE] api`.
fn chat_api(table: &str, api: Option<String>) -> Result<Option<PushService>> {
    api.map(|origin| {
        PushService::parse(&origin).ok_or_else(|| {
            anyhow!(
                "[{table}] api {origin:?} must be an origin, http(s)://HOST[:PORT], with no path"
            )
        })
    })
    .transpose()
}

/// A chat's secret file, `[TABLE] KEY`, read when `read`.
fn chat_secret(
    table: &str,
    key: &str,
    path: PathBuf,
    resolve: &dyn Fn(PathBuf) -> PathBuf,
    read: bool,
) -> Result<Option<Secret>> {
    if !read {
        return Ok(None);
    }
    let secret = oidc::read_client_secret(&resolve(path)).map_err(|e| {
        anyhow!(
            "{}",
            e.replace("[oidc] client_secret_file", &format!("[{table}] {key}"))
        )
    })?;
    Ok(Some(Secret(Arc::new(secret))))
}

/// `[slack]`, checked; with `read`, its secret files are read.
fn slack(
    table: Option<SlackTable>,
    resolve: &dyn Fn(PathBuf) -> PathBuf,
    read: bool,
) -> Result<Option<Slack>> {
    let Some(table) = table else {
        return Ok(None);
    };
    Ok(Some(Slack {
        agent_words: table.agent_words,
        api: chat_api("slack", table.api)?,
        bot_token: chat_secret(
            "slack",
            "bot_token_file",
            table.bot_token_file,
            resolve,
            read,
        )?,
        signing_secret: chat_secret(
            "slack",
            "signing_secret_file",
            table.signing_secret_file,
            resolve,
            read,
        )?,
    }))
}

/// 64 hex digits, as 32 bytes.
pub fn hex32(text: &str) -> Option<[u8; 32]> {
    let digits = text.as_bytes();
    if digits.len() != 64 || !digits.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, pair) in digits.chunks(2).enumerate() {
        let pair = std::str::from_utf8(pair).ok()?;
        out[i] = u8::from_str_radix(pair, 16).ok()?;
    }
    Some(out)
}

/// `[discord]`, checked; with `read`, its token file is read.
fn discord(
    table: Option<DiscordTable>,
    resolve: &dyn Fn(PathBuf) -> PathBuf,
    read: bool,
) -> Result<Option<Discord>> {
    let Some(table) = table else {
        return Ok(None);
    };
    if !(1..=32).contains(&table.application_id.len())
        || !table.application_id.bytes().all(|b| b.is_ascii_digit())
    {
        bail!(
            "[discord] application_id {:?} must be the application's id: its digits",
            table.application_id
        );
    }
    let key = hex32(table.public_key.trim()).ok_or_else(|| {
        anyhow!(
            "[discord] public_key must be the application's public key: 64 hex digits, as \
                 its General Information page shows it"
        )
    })?;
    Ok(Some(Discord {
        application_id: table.application_id,
        public_key: key,
        agent_words: table.agent_words,
        api: chat_api("discord", table.api)?,
        bot_token: chat_secret(
            "discord",
            "bot_token_file",
            table.bot_token_file,
            resolve,
            read,
        )?,
    }))
}

/// How the connection to `[smtp]`'s server is kept private.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SmtpSecurity {
    /// Plain SMTP, then `STARTTLS` before anything else is said (port 587 by default). A server
    /// that doesn't offer it is refused.
    Starttls,
    /// TLS from the first byte (SMTPS, port 465 by default).
    Tls,
    /// Plain SMTP throughout (port 25 by default): for a relay on this machine or a test's
    /// stand-in, and never with a `user`, whose password would go in the clear.
    None,
}

impl SmtpSecurity {
    /// Its port when none is named: 587, 465 or 25.
    pub fn default_port(self) -> u16 {
        match self {
            Self::Starttls => 587,
            Self::Tls => 465,
            Self::None => 25,
        }
    }

    /// `starttls`, `tls` or `none`, as the config and the API name it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Starttls => "starttls",
            Self::Tls => "tls",
            Self::None => "none",
        }
    }

    /// The security `name` names, if any.
    pub fn parse(name: &str) -> Option<Self> {
        [Self::Starttls, Self::Tls, Self::None]
            .into_iter()
            .find(|s| s.as_str() == name)
    }
}

/// What a mail server's host may be.
pub const MAIL_HOST_RULE: &str = "must be the mail server's name (at most 253 characters, each \
part between dots at most 63) or IP address";

/// A mail server's host as `[smtp]` (or the app's mail server) has it: a name, lowercase, that DNS
/// can carry (at most 253 characters, each label 1 to 63; one trailing dot allowed), or an IP
/// address (an IPv6 literal without its brackets); `None` for anything else.
pub fn mail_host(host: &str) -> Option<String> {
    let dns_name = |d: &str| {
        let d = d.strip_suffix('.').unwrap_or(d);
        !d.is_empty() && d.len() <= 253 && d.split('.').all(|l| (1..=63).contains(&l.len()))
    };
    match url::Host::parse(host) {
        Ok(url::Host::Domain(d)) if dns_name(&d) => Some(d.to_ascii_lowercase()),
        Ok(url::Host::Domain(_)) => None,
        Ok(url::Host::Ipv4(ip)) => Some(ip.to_string()),
        Ok(url::Host::Ipv6(ip)) => Some(ip.to_string()),
        _ => host
            .parse::<std::net::Ipv6Addr>()
            .ok()
            .map(|ip| ip.to_string()),
    }
}

/// Whether `from` is a plain email address, as a mail's `From` and `MAIL FROM` take it.
pub fn mail_address(from: &str) -> bool {
    matches!(Recipient::parse(from), Some(Recipient::Address(_)))
}

/// What a mail server's user may be.
pub const MAIL_USER_RULE: &str = "1 to 256 characters, none of them a control character";

/// Whether `user` is [`MAIL_USER_RULE`].
pub fn mail_user(user: &str) -> bool {
    !user.is_empty() && user.len() <= 256 && !user.chars().any(|c| c.is_control())
}

/// `[smtp]`, checked.
#[derive(Clone)]
pub struct Smtp {
    /// Lowercase, an IPv6 literal without its brackets.
    pub host: String,
    pub port: u16,
    pub security: SmtpSecurity,
    /// The account Salsa signs in to the server as (`AUTH PLAIN`), and its password, read from
    /// `password_file` (`None` in the dialer's parse, which never reads it).
    pub user: Option<String>,
    pub password: Option<Arc<oidc::ClientSecret>>,
    /// The address a notification comes from.
    pub from: String,
}

/// The password is never shown or compared.
impl std::fmt::Debug for Smtp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Smtp")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("security", &self.security)
            .field("user", &self.user)
            .field("from", &self.from)
            .finish_non_exhaustive()
    }
}

impl PartialEq for Smtp {
    fn eq(&self, other: &Self) -> bool {
        self.host == other.host
            && self.port == other.port
            && self.security == other.security
            && self.user == other.user
            && self.from == other.from
            && match (&self.password, &other.password) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            }
    }
}

impl Eq for Smtp {}

/// `[smtp]`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SmtpTable {
    host: String,
    port: Option<u16>,
    security: Option<SmtpSecurity>,
    user: Option<String>,
    password_file: Option<PathBuf>,
    from: String,
}

/// `[siem]`: where the audit log goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Siem {
    pub to: SiemTo,
    /// Certificates the SIEM's may chain to besides the web PKI's roots: read when the edge
    /// starts, not by the config's parse.
    pub ca_file: Option<PathBuf>,
}

/// How the audit log reaches the SIEM.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SiemTo {
    /// RFC 5425 syslog over TLS. `host` is lowercase, an IPv6 literal without its brackets.
    Syslog { host: String, port: u16 },
    /// OTLP/HTTP (JSON) log records, POSTed to this `…/v1/logs`.
    Otlp { logs_url: url::Url },
}

/// RFC 5425's port for syslog over TLS.
pub const SYSLOG_TLS_PORT: u16 = 6514;

impl Siem {
    /// What names the SIEM, in `siem.json` and the store's cursor: `HOST:PORT` (an IPv6 literal
    /// in brackets), or the OTLP logs URL.
    pub fn address(&self) -> String {
        match &self.to {
            SiemTo::Syslog { host, port } if host.contains(':') => format!("[{host}]:{port}"),
            SiemTo::Syslog { host, port } => format!("{host}:{port}"),
            SiemTo::Otlp { logs_url } => logs_url.to_string(),
        }
    }
}

/// `[siem]`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SiemTable {
    host: Option<String>,
    port: Option<u16>,
    otlp: Option<String>,
    ca_file: Option<PathBuf>,
}

/// `[files]`: a person's file transfers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Files {
    /// The largest file that moves, in bytes; any size without one.
    pub max_bytes: Option<u64>,
    /// The largest part of an upload, in bytes: each is a request of its own, so a proxy before
    /// Salsa needs to take no larger one.
    pub part_bytes: u64,
    /// Whether a person may move files by an address that the remote computer opens, which needs
    /// no sign-in there.
    pub links: bool,
}

/// `[files] part_bytes`'s default and range.
pub const DEFAULT_PART_BYTES: u64 = 8 * 1024 * 1024;
pub const PART_BYTES: RangeInclusive<u64> = 256 * 1024..=64 * 1024 * 1024;

impl Default for Files {
    fn default() -> Self {
        Self {
            max_bytes: None,
            part_bytes: DEFAULT_PART_BYTES,
            links: true,
        }
    }
}

/// `[files]`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FilesTable {
    max_bytes: Option<u64>,
    part_bytes: Option<u64>,
    links: Option<bool>,
}

/// `[files]`, checked.
fn files(table: Option<FilesTable>) -> Result<Files> {
    let default = Files::default();
    let Some(table) = table else {
        return Ok(default);
    };
    if table.max_bytes == Some(0) {
        bail!(
            "[files] max_bytes is 0; it must be at least 1 (each target's files setting turns its transfers off)"
        );
    }
    let part_bytes = table.part_bytes.unwrap_or(default.part_bytes);
    if !PART_BYTES.contains(&part_bytes) {
        bail!(
            "[files] part_bytes is {part_bytes}; it must be from {} to {}",
            PART_BYTES.start(),
            PART_BYTES.end()
        );
    }
    Ok(Files {
        max_bytes: table.max_bytes,
        part_bytes,
        links: table.links.unwrap_or(default.links),
    })
}

/// `[dlp]`: the webhook that decides each clipboard transfer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dlp {
    /// Where each transfer is POSTed, `https:`.
    pub url: url::Url,
    /// Certificates the webhook's may chain to besides the web PKI's roots: read when the edge
    /// starts.
    pub ca_file: Option<PathBuf>,
    /// How long one decision may take, connecting included, in milliseconds.
    pub timeout_ms: u64,
    /// Whether the webhook gets each format's content, or its digest and size alone.
    pub send: DlpSend,
}

/// `[dlp] send`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DlpSend {
    /// Each format's bytes (a text, its HTML, the image in base64), with its SHA-256 and size.
    Content,
    /// Each format's SHA-256 and size alone.
    Digest,
}

/// `[dlp] timeout_ms`'s default and range.
pub const DEFAULT_DLP_TIMEOUT_MS: u64 = 2000;
pub const DLP_TIMEOUT_MS: RangeInclusive<u64> = 100..=10_000;

/// `[dlp]`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DlpTable {
    url: String,
    ca_file: Option<PathBuf>,
    timeout_ms: Option<u64>,
    send: Option<String>,
}

/// `[dlp]`, checked.
fn dlp(table: Option<DlpTable>, resolve: &dyn Fn(PathBuf) -> PathBuf) -> Result<Option<Dlp>> {
    let Some(table) = table else {
        return Ok(None);
    };
    let rule = "must be the webhook's URL, https://HOST[:PORT][/PATH][?QUERY], with no credentials";
    // A URL with credentials in it isn't echoed: its password would be in the log.
    let named = if table.url.contains('@') {
        "(not shown: it holds an @)".to_owned()
    } else {
        format!("{:?}", table.url)
    };
    let url = url::Url::parse(&table.url).map_err(|_| anyhow!("[dlp] url {named} {rule}"))?;
    if url.scheme() != "https"
        || url.host().is_none()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        bail!("[dlp] url {named} {rule}");
    }
    let timeout_ms = table.timeout_ms.unwrap_or(DEFAULT_DLP_TIMEOUT_MS);
    if !DLP_TIMEOUT_MS.contains(&timeout_ms) {
        bail!(
            "[dlp] timeout_ms is {timeout_ms}; it must be from {} to {}",
            DLP_TIMEOUT_MS.start(),
            DLP_TIMEOUT_MS.end()
        );
    }
    let send = match table.send.as_deref() {
        None | Some("content") => DlpSend::Content,
        Some("digest") => DlpSend::Digest,
        Some(other) => bail!("[dlp] send is {other:?}; it must be \"content\" or \"digest\""),
    };
    Ok(Some(Dlp {
        url,
        ca_file: table.ca_file.map(resolve),
        timeout_ms,
        send,
    }))
}

/// One `[[webhook]]`: where a service principal's own program is told of its runs.
#[derive(Clone, PartialEq, Eq)]
pub struct Webhook {
    /// The service principal's name, or `dev` in `--dev`.
    pub principal: String,
    /// Where each message is POSTed: `https:`, or `http:` to a loopback host.
    pub url: url::Url,
    /// The key each message is signed with, read from `secret_file` (empty in the dialer's parse,
    /// which doesn't read it).
    pub key: Arc<Zeroizing<Vec<u8>>>,
    /// Certificates the receiver's may chain to besides the web PKI's roots: read when the edge
    /// starts.
    pub ca_file: Option<PathBuf>,
    /// Whether it is told what an admin should know of the server too (`server.disk`).
    pub server: bool,
}

impl std::fmt::Debug for Webhook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Webhook")
            .field("principal", &self.principal)
            // Not its query, which may hold a token of the receiver's, nor the key.
            .field("url", &&self.url[..url::Position::AfterPath])
            .finish_non_exhaustive()
    }
}

/// The most `[[webhook]]`s.
pub const MAX_WEBHOOKS: usize = 16;
/// The key's length, in bytes: Standard Webhooks' own.
const WEBHOOK_KEY: RangeInclusive<usize> = 24..=64;

/// One `[[webhook]]`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WebhookTable {
    principal: String,
    url: String,
    secret_file: PathBuf,
    ca_file: Option<PathBuf>,
    #[serde(default)]
    server: bool,
}

/// `[[webhook]]`, checked, each secret read when `read`.
fn webhooks(
    tables: Vec<WebhookTable>,
    resolve: &dyn Fn(PathBuf) -> PathBuf,
    read: bool,
) -> Result<Vec<Webhook>> {
    use base64::Engine as _;
    if tables.len() > MAX_WEBHOOKS {
        bail!(
            "[[webhook]] is given {} times; at most {MAX_WEBHOOKS}",
            tables.len()
        );
    }
    let mut hooks: Vec<Webhook> = Vec::new();
    for table in tables {
        let principal = table.principal;
        salsa_control::validate::check_role("principal", &principal).map_err(|_| {
            anyhow!(
                "[[webhook]] principal {principal:?} must be a service principal's name (salsa \
                 principal list), or dev with --dev"
            )
        })?;
        let rule = "must be the receiver's URL, https://HOST[:PORT][/PATH][?QUERY] (http:// to a \
                    loopback host alone), with no credentials";
        // A URL with credentials in it isn't echoed: its password would be in the log.
        let named = if table.url.contains('@') {
            "(not shown: it holds an @)".to_owned()
        } else {
            format!("{:?}", table.url)
        };
        let url =
            url::Url::parse(&table.url).map_err(|_| anyhow!("[[webhook]] url {named} {rule}"))?;
        let loopback = match url.host() {
            Some(url::Host::Domain(d)) => d == "localhost",
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            None => bail!("[[webhook]] url {named} {rule}"),
        };
        if !(url.scheme() == "https" || url.scheme() == "http" && loopback)
            || url.fragment().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            bail!("[[webhook]] url {named} {rule}");
        }
        if hooks
            .iter()
            .any(|h| h.principal == principal && h.url == url)
        {
            bail!("[[webhook]] url {named} is given twice for {principal}");
        }
        let mut key = Zeroizing::new(Vec::new());
        if read {
            let file = resolve(table.secret_file);
            let secret = oidc::read_client_secret(&file).map_err(|e| {
                anyhow!(
                    "{}",
                    e.replace("[oidc] client_secret_file", "[[webhook]] secret_file")
                )
            })?;
            key = secret
                .expose()
                .strip_prefix(b"whsec_")
                .and_then(|b| base64::engine::general_purpose::STANDARD.decode(b).ok())
                .map(Zeroizing::new)
                .filter(|k| WEBHOOK_KEY.contains(&k.len()))
                .ok_or_else(|| {
                    anyhow!(
                        "[[webhook]] secret_file {}: its first line must be whsec_ and the base64 \
                         of {} to {} random bytes, as `echo \"whsec_$(openssl rand -base64 32)\"` \
                         prints",
                        file.display(),
                        WEBHOOK_KEY.start(),
                        WEBHOOK_KEY.end()
                    )
                })?;
        }
        hooks.push(Webhook {
            principal,
            url,
            key: Arc::new(key),
            ca_file: table.ca_file.map(resolve),
            server: table.server,
        });
    }
    Ok(hooks)
}

/// `[telemetry]`: where the server's metrics and agents' calls' spans go, over
/// OTLP/HTTP.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Telemetry {
    /// The collector's OTLP/HTTP base URL, `https:`: metrics go to its `v1/metrics`.
    pub metrics_url: url::Url,
    /// And spans to its `v1/traces`.
    pub traces_url: url::Url,
    /// Certificates the collector's may chain to besides the web PKI's roots: read when the edge
    /// starts.
    pub ca_file: Option<PathBuf>,
    /// How often the metrics go, in seconds.
    pub interval_s: u64,
}

/// `[telemetry] interval_s`'s default and range.
pub const DEFAULT_TELEMETRY_INTERVAL_S: u64 = 60;
pub const TELEMETRY_INTERVAL_S: RangeInclusive<u64> = 1..=3600;

/// `[telemetry]`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TelemetryTable {
    otlp: String,
    ca_file: Option<PathBuf>,
    interval_s: Option<u64>,
}

/// `[telemetry] otlp` or `[siem] otlp` (`table`), an OTLP/HTTP base URL, joined with the signal's
/// path `signal` (`v1/metrics`…) after the base's own.
fn otlp_signal(table: &str, otlp: &str, signal: &str) -> Result<url::Url> {
    let rule = "must be the collector's OTLP/HTTP URL, https://HOST[:PORT][/PATH], with no query, \
                fragment or credentials";
    let refused = || anyhow!("{table} otlp {otlp:?} {rule}");
    let mut url = url::Url::parse(otlp).map_err(|_| refused())?;
    if url.scheme() != "https"
        || url.host().is_none()
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(refused());
    }
    if !url.path().ends_with('/') {
        url.set_path(&format!("{}/", url.path()));
    }
    url.join(signal).map_err(|_| refused())
}

/// `[telemetry]`, checked.
fn telemetry(
    table: Option<TelemetryTable>,
    resolve: &dyn Fn(PathBuf) -> PathBuf,
) -> Result<Option<Telemetry>> {
    let Some(table) = table else {
        return Ok(None);
    };
    let (metrics_url, traces_url) = (
        otlp_signal("[telemetry]", &table.otlp, "v1/metrics")?,
        otlp_signal("[telemetry]", &table.otlp, "v1/traces")?,
    );
    let interval_s = table.interval_s.unwrap_or(DEFAULT_TELEMETRY_INTERVAL_S);
    if !TELEMETRY_INTERVAL_S.contains(&interval_s) {
        bail!(
            "[telemetry] interval_s is {interval_s}; it must be from {} to {}",
            TELEMETRY_INTERVAL_S.start(),
            TELEMETRY_INTERVAL_S.end()
        );
    }
    Ok(Some(Telemetry {
        metrics_url,
        traces_url,
        ca_file: table.ca_file.map(resolve),
        interval_s,
    }))
}

/// `[storage]`, checked.
#[derive(Clone)]
pub struct Storage {
    /// The bucket's URL: `https`, no query, fragment or credentials, its path ending in `/`.
    pub bucket_url: url::Url,
    pub region: String,
    pub access_key_id: String,
    /// The secret access key, read from `secret_access_key_file` (`None` in the dialer's parse,
    /// which never reads it).
    pub secret: Option<Arc<oidc::ClientSecret>>,
    /// How long each object is locked, in seconds.
    pub retain_s: u64,
    /// Before every key: empty, or ending in `/`.
    pub prefix: String,
    /// Certificates the bucket's may chain to besides the web PKI's roots: read when the edge
    /// starts.
    pub ca_file: Option<PathBuf>,
}

/// The secret is never shown or compared.
impl std::fmt::Debug for Storage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Storage")
            .field("bucket_url", &self.bucket_url.as_str())
            .field("region", &self.region)
            .field("access_key_id", &self.access_key_id)
            .field("retain_s", &self.retain_s)
            .field("prefix", &self.prefix)
            .field("ca_file", &self.ca_file)
            .finish_non_exhaustive()
    }
}

impl PartialEq for Storage {
    fn eq(&self, other: &Self) -> bool {
        self.bucket_url == other.bucket_url
            && self.region == other.region
            && self.access_key_id == other.access_key_id
            && self.retain_s == other.retain_s
            && self.prefix == other.prefix
            && self.ca_file == other.ca_file
    }
}

impl Eq for Storage {}

/// `[storage] retain`'s range, in seconds: a minute to 100 years.
pub const STORAGE_RETAIN_S: RangeInclusive<u64> = 60..=100 * 365 * 86_400;

/// `[storage]`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StorageTable {
    bucket_url: String,
    region: String,
    access_key_id: String,
    secret_access_key_file: PathBuf,
    retain: String,
    prefix: Option<String>,
    ca_file: Option<PathBuf>,
}

/// A duration as `[storage] retain` takes it: digits, then `m`, `h`, `d` or `y` (365 days).
pub fn parse_retain(text: &str) -> Option<u64> {
    let unit = match text.chars().last()? {
        'm' => 60,
        'h' => 3600,
        'd' => 86_400,
        'y' => 365 * 86_400,
        _ => return None,
    };
    let digits = &text[..text.len() - 1];
    if digits.is_empty() || digits.len() > 9 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse::<u64>().ok()?.checked_mul(unit)
}

/// `[store]` alone from the config file at `path` (paths relative to the file's directory),
/// checked and with its password read: what `salsa serve --join` and a CLI given `--config` read
/// before anything else. The file's other tables aren't
/// checked.
pub fn load_store(path: &Path) -> Result<StoreSettings> {
    #[derive(Deserialize)]
    struct Only {
        store: Option<StoreTable>,
    }
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("reading the config file {}", path.display()))?;
    let base = path.parent().unwrap_or(Path::new("."));
    let only: Only =
        toml::from_str(&text).with_context(|| format!("in the config file {}", path.display()))?;
    let resolve = |p: PathBuf| if p.is_absolute() { p } else { base.join(p) };
    store_settings(only.store, &resolve)
        .with_context(|| format!("in the config file {}", path.display()))
}

/// `[tls]` alone from the config file at `path`: what the supervisor reads to renew it.
pub fn load_tls(path: &Path) -> Result<Option<TlsFiles>> {
    #[derive(Deserialize)]
    struct Only {
        tls: Option<TlsTable>,
    }
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("reading the config file {}", path.display()))?;
    let base = path.parent().unwrap_or(Path::new("."));
    let only: Only =
        toml::from_str(&text).with_context(|| format!("in the config file {}", path.display()))?;
    let resolve = |p: PathBuf| if p.is_absolute() { p } else { base.join(p) };
    tls_files(only.tls, &resolve)
}

/// `[storage]` alone from the config file at `path`, checked and with its secret read: what
/// `salsa recording fetch` reads. The file's other tables aren't checked.
pub fn load_storage(path: &Path) -> Result<Option<Storage>> {
    #[derive(Deserialize)]
    struct Only {
        storage: Option<StorageTable>,
    }
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("reading the config file {}", path.display()))?;
    let base = path.parent().unwrap_or(Path::new("."));
    let resolve = |p: PathBuf| if p.is_absolute() { p } else { base.join(p) };
    let only: Only =
        toml::from_str(&text).with_context(|| format!("in the config file {}", path.display()))?;
    storage(only.storage, &resolve, true)
        .with_context(|| format!("in the config file {}", path.display()))
}

/// `[storage]`, checked; with `read`, its secret access key file is read.
fn storage(
    table: Option<StorageTable>,
    resolve: &dyn Fn(PathBuf) -> PathBuf,
    read: bool,
) -> Result<Option<Storage>> {
    let Some(table) = table else {
        return Ok(None);
    };
    let rule = "must be the bucket's URL, https://BUCKET.HOST[:PORT] or https://HOST[:PORT]/BUCKET, \
                with no query, fragment or credentials, and a path of letters, digits, -._~ and /";
    let mut bucket_url = url::Url::parse(&table.bucket_url)
        .map_err(|_| anyhow!("[storage] bucket_url {:?} {rule}", table.bucket_url))?;
    if bucket_url.scheme() != "https"
        || bucket_url.host().is_none()
        || bucket_url.query().is_some()
        || bucket_url.fragment().is_some()
        || !bucket_url.username().is_empty()
        || bucket_url.password().is_some()
        || !plain_path(bucket_url.path())
        || bucket_url.path().contains("//")
    {
        bail!("[storage] bucket_url {:?} {rule}", table.bucket_url);
    }
    if !bucket_url.path().ends_with('/') {
        bucket_url.set_path(&format!("{}/", bucket_url.path()));
    }
    if table.region.is_empty()
        || table.region.len() > 64
        || !table
            .region
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        bail!(
            "[storage] region {:?} must be the bucket's region, as us-east-2: lowercase letters, \
             digits and -",
            table.region
        );
    }
    if !(1..=128).contains(&table.access_key_id.len())
        || !table
            .access_key_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric())
    {
        bail!("[storage] access_key_id must be 1 to 128 letters and digits");
    }
    let retain_s = parse_retain(&table.retain)
        .filter(|s| STORAGE_RETAIN_S.contains(s))
        .ok_or_else(|| {
            anyhow!(
                "[storage] retain is {:?}; it must be a number then m, h, d or y (365 days), \
                 from 1m to 100y",
                table.retain
            )
        })?;
    let prefix = table.prefix.unwrap_or_default();
    if prefix.len() > 256
        || !plain_path(&prefix)
        || prefix.starts_with('/')
        || prefix.contains("//")
        || !(prefix.is_empty() || prefix.ends_with('/'))
    {
        bail!(
            "[storage] prefix {prefix:?} must be at most 256 letters, digits, -._~ and /, \
             ending in / and not starting with it"
        );
    }
    let secret = if read {
        let secret =
            oidc::read_client_secret(&resolve(table.secret_access_key_file)).map_err(|e| {
                anyhow!(
                    "{}",
                    e.replace(
                        "[oidc] client_secret_file",
                        "[storage] secret_access_key_file"
                    )
                )
            })?;
        Some(Arc::new(secret))
    } else {
        None
    };
    Ok(Some(Storage {
        bucket_url,
        region: table.region,
        access_key_id: table.access_key_id,
        secret,
        retain_s,
        prefix,
        ca_file: table.ca_file.map(resolve),
    }))
}

/// `[siem]`, checked.
fn siem(table: Option<SiemTable>, resolve: &dyn Fn(PathBuf) -> PathBuf) -> Result<Option<Siem>> {
    let Some(table) = table else {
        return Ok(None);
    };
    let to = match (table.host, table.otlp) {
        (Some(host), None) => {
            let host = mail_host(&host).ok_or_else(|| {
                anyhow!(
                    "[siem] host {host:?} must be the SIEM's name (at most 253 characters, each \
                     part between dots at most 63) or IP address",
                )
            })?;
            let port = match table.port {
                Some(0) => bail!("[siem] port must be 1 to 65535"),
                Some(port) => port,
                None => SYSLOG_TLS_PORT,
            };
            SiemTo::Syslog { host, port }
        }
        (None, Some(otlp)) => {
            if table.port.is_some() {
                bail!("[siem] port is for syslog's host; otlp's URL has its own");
            }
            SiemTo::Otlp {
                logs_url: otlp_signal("[siem]", &otlp, "v1/logs")?,
            }
        }
        (Some(_), Some(_)) => bail!("[siem] takes host (syslog) or otlp, not both"),
        (None, None) => bail!("[siem] needs host (a syslog receiver) or otlp (an OTLP endpoint)"),
    };
    Ok(Some(Siem {
        to,
        ca_file: table.ca_file.map(resolve),
    }))
}

/// `[smtp]`, checked; with `read`, its password file is read.
fn smtp(
    table: Option<SmtpTable>,
    resolve: &dyn Fn(PathBuf) -> PathBuf,
    read: bool,
) -> Result<Option<Smtp>> {
    let Some(table) = table else {
        return Ok(None);
    };
    let host = mail_host(&table.host)
        .ok_or_else(|| anyhow!("[smtp] host {:?} {MAIL_HOST_RULE}", table.host))?;
    let security = table.security.unwrap_or(SmtpSecurity::Starttls);
    let port = match table.port {
        Some(0) => bail!("[smtp] port must be 1 to 65535"),
        Some(port) => port,
        None => security.default_port(),
    };
    if !mail_address(&table.from) {
        bail!(
            "[smtp] from {:?} must be an email address (name@domain)",
            table.from
        );
    }
    let user = match (table.user, &table.password_file) {
        (None, None) => None,
        (Some(_), None) => bail!("[smtp] user needs password_file: a file with its password"),
        (None, Some(_)) => {
            bail!("[smtp] password_file needs user: the account it is the password of")
        }
        (Some(user), Some(_)) => {
            if !mail_user(&user) {
                bail!("[smtp] user must be {MAIL_USER_RULE}");
            }
            if security == SmtpSecurity::None {
                bail!(
                    "[smtp] user needs security = \"starttls\" or \"tls\": with \"none\" its \
                     password would cross the network in the clear"
                );
            }
            Some(user)
        }
    };
    let password = match table.password_file {
        Some(path) if read => {
            let secret = oidc::read_client_secret(&resolve(path)).map_err(|e| {
                anyhow!(
                    "{}",
                    e.replace("[oidc] client_secret_file", "[smtp] password_file")
                )
            })?;
            Some(Arc::new(secret))
        }
        _ => None,
    };
    Ok(Some(Smtp {
        host,
        port,
        security,
        user,
        password,
        from: table.from,
    }))
}

/// One of `[notify] push_services`: an origin, `http(s)://HOST[:PORT]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushService {
    pub tls: bool,
    /// Lowercase, an IPv6 literal without its brackets.
    pub host: String,
    pub port: u16,
}

impl PushService {
    /// Its origin's text, `http(s)://HOST:PORT`, an IPv6 literal in brackets.
    pub fn origin(&self) -> String {
        let scheme = if self.tls { "https" } else { "http" };
        if self.host.contains(':') {
            format!("{scheme}://[{}]:{}", self.host, self.port)
        } else {
            format!("{scheme}://{}:{}", self.host, self.port)
        }
    }

    /// Reads `http(s)://HOST[:PORT]`, with no path, query or user: `None` for anything else.
    pub fn parse(origin: &str) -> Option<Self> {
        let url = url::Url::parse(origin).ok()?;
        let tls = match url.scheme() {
            "https" => true,
            "http" => false,
            _ => return None,
        };
        if !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || url.path() != "/"
        {
            return None;
        }
        let host = match url.host()? {
            url::Host::Domain(d) => d.to_ascii_lowercase(),
            url::Host::Ipv4(ip) => ip.to_string(),
            url::Host::Ipv6(ip) => ip.to_string(),
        };
        Some(Self {
            tls,
            host,
            port: url.port_or_known_default()?,
        })
    }
}

/// `[notify]`, checked: its `push_services`, at most 8 origins.
fn push_services(table: Option<toml::Table>) -> Result<Vec<PushService>> {
    let Some(table) = table else {
        return Ok(Vec::new());
    };
    let mut out: Vec<PushService> = Vec::new();
    for (key, value) in table {
        match (key.as_str(), value) {
            ("push_services", toml::Value::Array(items)) => {
                for item in items {
                    let toml::Value::String(origin) = &item else {
                        bail!(
                            "[notify] push_services must list origins, not {}",
                            toml_value(&item)
                        );
                    };
                    let Some(service) = PushService::parse(origin) else {
                        bail!(
                            "[notify] push_services lists {origin:?}: each must be an origin, \
                             http(s)://HOST[:PORT], with no path"
                        );
                    };
                    if out.contains(&service) {
                        bail!("[notify] push_services lists {origin:?} twice");
                    }
                    out.push(service);
                }
                if out.len() > 8 {
                    bail!(
                        "[notify] push_services lists {} origins; at most 8",
                        out.len()
                    );
                }
            }
            ("push_services", v) => bail!(
                "[notify] push_services must be a list of origins, not {}",
                toml_value(&v)
            ),
            (other, _) => bail!("[notify] has no key {other:?}: it takes push_services"),
        }
    }
    Ok(out)
}

/// Why `[rdp] h264_decoder` is refused by a build without Salsa's own H.264 (the cargo feature
/// `h264`): what every shipped build is.
pub const NO_H264_DECODER: &str = "this build of Salsa has no H.264 decoder of its own (it is \
    built without the cargo feature `h264`): remove the key, and an RDP host's AVC reaches a \
    browser over passthrough, which decodes it itself";

/// `[rdp] h264_decoder`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum H264Decoder {
    /// OpenH264, compiled from source (the licensing note in `docs/guides/operator.md`, "Build
    /// from source").
    OpenH264,
}

/// `[rdp]`, checked: `h264_decoder` alone.
struct RdpSettings {
    h264_decoder: Option<H264Decoder>,
}

impl RdpSettings {
    fn parse(table: Option<RdpTable>) -> Result<Self> {
        let table = table.unwrap_or_default();
        let h264_decoder = match table.h264_decoder {
            None => None,
            Some(toml::Value::String(s)) if s == "openh264" => {
                if !cfg!(feature = "h264") {
                    bail!("[rdp] h264_decoder: {NO_H264_DECODER}");
                }
                Some(H264Decoder::OpenH264)
            }
            Some(v) => bail!(
                "[rdp] h264_decoder is {}; it must be \"openh264\"",
                toml_value(&v)
            ),
        };
        Ok(Self { h264_decoder })
    }
}

/// `[limits]`: each agent's budgets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Calls a minute, refilled continuously.
    pub calls_per_minute: u32,
    /// Open sessions, with the opens in progress.
    pub sessions: u32,
    /// Running and queued jobs, with the runs in progress.
    pub jobs: u32,
    /// One person's agent runs going at once, on every node together: each is a process of its
    /// own, and holds a conversation in the edge's memory.
    pub runs: u32,
    /// The longest wait of an agent run's `wait_for`, in seconds.
    pub run_wait_s: u32,
    /// How long an agent run asks its provider again while it has passing trouble (a rate limit,
    /// an overload, a connection that failed), in seconds.
    pub run_provider_wait_s: u32,
    /// How long a person's run stays put on a held action that nobody confirmed in time, in
    /// seconds: it asks its model nothing meanwhile. 0, and an embedder's run (a service
    /// principal's) whatever this says: its model hears it at once, and goes on.
    pub run_unanswered_s: u32,
    /// The instance's checks of waiting agent runs a second, every node's together:
    /// a check due past it waits its turn.
    pub run_checks_per_s: u32,
}

impl Default for Limits {
    fn default() -> Self {
        let mut limits = Self {
            calls_per_minute: 0,
            sessions: 0,
            jobs: 0,
            runs: 0,
            run_wait_s: 0,
            run_provider_wait_s: 0,
            run_unanswered_s: 0,
            run_checks_per_s: 0,
        };
        for (_, default, _, field) in &LIMITS {
            *field(&mut limits) = *default;
        }
        limits
    }
}

impl Limits {
    /// `[limits]`, checked: every key optional; any other key, or a value that isn't an integer
    /// in its range, is refused, naming it.
    fn parse(table: Option<toml::Table>) -> Result<Self> {
        let mut limits = Self::default();
        for (key, value) in table.unwrap_or_default() {
            let Some((_, _, range, field)) = LIMITS.iter().find(|(k, ..)| *k == key) else {
                bail!("[limits] has no key {key}");
            };
            *field(&mut limits) =
                bounded("limits", &key, &value, range).map_err(anyhow::Error::msg)?;
        }
        Ok(limits)
    }
}

/// `[budget]`: the frame budget the edge keeps for its node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budget {
    /// Desktop sessions with a `salsa frame` at once.
    pub desktops: u32,
    /// V encoding at once, in units of 640 × 360 at 30 frames a second.
    pub encode_units: u32,
    /// Whether a person's rdp desktop opened over passthrough, with no place left, opens lean
    /// instead of being refused `at_capacity` (`design/display-and-media.md` §3,
    /// Admission): its adapter alone, taking no place, as a lean target's session.
    pub lean_launch: bool,
}

impl Budget {
    /// The defaults on a host of `mem_total_kb` (`/proc/meminfo`'s `MemTotal`; none: unknown) and
    /// `cpus` CPUs: one desktop per 256 MiB, at least 4; 9 units per CPU. Each within its range.
    pub fn defaults_for(mem_total_kb: Option<u64>, cpus: usize) -> Self {
        let desktops = mem_total_kb.map_or(4, |kb| kb / (256 * 1024)).max(4);
        let units = (cpus.max(1) as u64).saturating_mul(9);
        Self {
            desktops: desktops.min(u64::from(*BUDGET_DESKTOPS.end())) as u32,
            encode_units: units.min(u64::from(*BUDGET_ENCODE_UNITS.end())) as u32,
            lean_launch: true,
        }
    }

    /// This host's defaults, read now.
    pub fn host_defaults() -> Self {
        let mem = std::fs::read_to_string("/proc/meminfo")
            .ok()
            .and_then(|m| mem_total_kb(&m));
        let cpus = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
        Self::defaults_for(mem, cpus)
    }

    /// `[budget]`, checked: every key optional; any other key, or a value that isn't an integer
    /// in its range (`lean_launch`: a boolean), is refused, naming it. Missing keys take the
    /// host's defaults.
    fn parse(table: Option<toml::Table>) -> Result<Self> {
        let mut budget = Self::host_defaults();
        for (key, value) in table.unwrap_or_default() {
            if key == "lean_launch" {
                let Some(lean) = value.as_bool() else {
                    bail!("[budget] lean_launch is {value:?}; it must be true or false");
                };
                budget.lean_launch = lean;
                continue;
            }
            let (range, field) = match key.as_str() {
                "desktops" => (&BUDGET_DESKTOPS, &mut budget.desktops),
                "encode_units" => (&BUDGET_ENCODE_UNITS, &mut budget.encode_units),
                _ => bail!("[budget] has no key {key}"),
            };
            *field = bounded("budget", &key, &value, range).map_err(anyhow::Error::msg)?;
        }
        Ok(budget)
    }
}

/// `[resync]` (storm control): the node's resyncs' rates (`crate::resync`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Resync {
    pub events_per_s: u32,
    pub bytes_per_s: u64,
}

impl Default for Resync {
    fn default() -> Self {
        Self {
            events_per_s: crate::resync::EVENTS_PER_S,
            bytes_per_s: crate::resync::BYTES_PER_S,
        }
    }
}

impl Resync {
    /// `[resync]`, checked: every key optional; any other key, or a value that isn't an integer
    /// in its range, is refused, naming it.
    fn parse(table: Option<toml::Table>) -> Result<Self> {
        let mut resync = Self::default();
        for (key, value) in table.unwrap_or_default() {
            match key.as_str() {
                "events_per_s" => {
                    resync.events_per_s = bounded("resync", &key, &value, &RESYNC_EVENTS)
                        .map_err(anyhow::Error::msg)?;
                }
                "bytes_per_s" => {
                    resync.bytes_per_s = bounded("resync", &key, &value, &RESYNC_BYTES)
                        .map_err(anyhow::Error::msg)?;
                }
                _ => bail!("[resync] has no key {key}"),
            }
        }
        Ok(resync)
    }
}

/// `[pre_auth]`: the caps on connections not yet authenticated (`salsa_edge::pre_auth`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreAuth {
    /// The unproven connections one address (an IPv6 address's /64) may have at once.
    pub per_address: u32,
    /// With this many QUIC connections unproven, a new client must prove its address (a Retry).
    pub quic_retry_above: u32,
    /// The addresses no cap applies to.
    pub uncapped: Vec<std::net::IpAddr>,
}

impl Default for PreAuth {
    fn default() -> Self {
        Self {
            per_address: 64,
            quic_retry_above: 256,
            uncapped: vec![
                std::net::Ipv4Addr::LOCALHOST.into(),
                std::net::Ipv6Addr::LOCALHOST.into(),
            ],
        }
    }
}

impl PreAuth {
    /// `[pre_auth]`, checked: every key optional; any other key, a value that isn't an integer in
    /// its range, or an `uncapped` that isn't a list of IP addresses, is refused, naming it.
    fn parse(table: Option<toml::Table>) -> Result<Self> {
        let mut pre_auth = Self::default();
        for (key, value) in table.unwrap_or_default() {
            match key.as_str() {
                "per_address" => {
                    pre_auth.per_address = bounded("pre_auth", &key, &value, &PRE_AUTH_PER_ADDRESS)
                        .map_err(anyhow::Error::msg)?;
                }
                "quic_retry_above" => {
                    pre_auth.quic_retry_above =
                        bounded("pre_auth", &key, &value, &PRE_AUTH_QUIC_RETRY_ABOVE)
                            .map_err(anyhow::Error::msg)?;
                }
                "uncapped" => {
                    let Some(list) = value.as_array() else {
                        bail!("[pre_auth] uncapped must be a list of IP addresses");
                    };
                    pre_auth.uncapped = list
                        .iter()
                        .map(|a| match a.as_str().map(str::parse::<std::net::IpAddr>) {
                            Some(Ok(ip)) => Ok(ip.to_canonical()),
                            _ => Err(anyhow!(
                                "[pre_auth] uncapped lists {}, which isn't an IP address",
                                toml_value(a)
                            )),
                        })
                        .collect::<Result<_>>()?;
                }
                _ => bail!("[pre_auth] has no key {key}"),
            }
        }
        Ok(pre_auth)
    }
}

/// `MemTotal` from `/proc/meminfo`'s text, in kB.
pub fn mem_total_kb(meminfo: &str) -> Option<u64> {
    meminfo.lines().find_map(|line| {
        let rest = line.strip_prefix("MemTotal:")?;
        rest.trim().strip_suffix("kB")?.trim().parse().ok()
    })
}

/// `[SECTION] KEY`'s value, an integer in `range`; or the refusal naming them.
fn bounded<T>(
    section: &str,
    key: &str,
    value: &toml::Value,
    range: &RangeInclusive<T>,
) -> Result<T, String>
where
    T: TryFrom<i64> + PartialOrd + std::fmt::Display,
{
    match value {
        toml::Value::Integer(n) => T::try_from(*n).ok().filter(|n| range.contains(n)),
        _ => None,
    }
    .ok_or_else(|| {
        format!(
            "[{section}] {key} is {}; it must be an integer from {} to {}",
            toml_value(value),
            range.start(),
            range.end()
        )
    })
}

/// A value as a refusal prints it: as TOML (`"5"`, `1.5`).
fn toml_value(value: &toml::Value) -> String {
    match value {
        toml::Value::Integer(n) => n.to_string(),
        toml::Value::Float(f) => f.to_string(),
        toml::Value::String(s) => format!("{s:?}"),
        toml::Value::Boolean(b) => b.to_string(),
        other => format!("{other:?}"),
    }
}

/// `[oauth]`: whether CIMD clients are accepted, and the certificates
/// trusted for their fetches besides the web PKI's roots, read at start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OauthConfig {
    pub cimd: bool,
    pub extra_roots: Vec<rustls::pki_types::CertificateDer<'static>>,
}

impl Default for OauthConfig {
    fn default() -> Self {
        Self {
            cimd: true,
            extra_roots: Vec::new(),
        }
    }
}

/// The most `[[witness]]` tables.
pub const MAX_WITNESSES: usize = 8;

/// A `[[witness]]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Witness {
    pub name: String,
    pub kind: WitnessKind,
}

/// Where a witness keeps its anchors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WitnessKind {
    /// A file the edge appends each anchor's line to.
    File { path: PathBuf },
    /// An HTTPS endpoint the edge POSTs each anchor to; `ca_file` is resolved, not yet read.
    Webhook {
        url: url::Url,
        ca_file: Option<PathBuf>,
    },
}

impl Witness {
    /// `file` or `webhook`.
    pub fn kind_name(&self) -> &'static str {
        match self.kind {
            WitnessKind::File { .. } => "file",
            WitnessKind::Webhook { .. } => "webhook",
        }
    }

    /// The path or the URL.
    pub fn target(&self) -> String {
        match &self.kind {
            WitnessKind::File { path } => path.display().to_string(),
            WitnessKind::Webhook { url, .. } => url.to_string(),
        }
    }
}

/// `[[witness]]`'s tables, checked key by key, so that each refusal names the table and the key
/// (and the witness, once its name is known).
fn witnesses(
    tables: Vec<toml::Table>,
    resolve: &dyn Fn(PathBuf) -> PathBuf,
) -> Result<Vec<Witness>> {
    if tables.len() > MAX_WITNESSES {
        bail!("[[witness]]: at most {MAX_WITNESSES} witnesses");
    }
    let mut out: Vec<Witness> = Vec::new();
    for mut table in tables {
        let name = match table.remove("name") {
            None => bail!("[[witness]] needs a name"),
            Some(toml::Value::String(n)) if valid_name(&n) => n,
            Some(v) => bail!(
                "[[witness]] name is {v:?}; it must be 1–63 lowercase letters, digits and \
                 hyphens, starting with a letter or a digit"
            ),
        };
        let at = format!("[[witness]] {name}");
        for key in table.keys() {
            if !["kind", "path", "url", "ca_file"].contains(&key.as_str()) {
                bail!("{at} has no key {key:?}; its keys are name, kind, path, url and ca_file");
            }
        }
        if out.iter().any(|w| w.name == name) {
            bail!("[[witness]]: two witnesses are named {name}");
        }
        let string = |key: &str, v: toml::Value| match v {
            toml::Value::String(s) => Ok(s),
            v => Err(anyhow!("{at}: {key} is {v:?}; it must be a string")),
        };
        let kind = match table.remove("kind") {
            None => bail!("{at} needs a kind: \"file\" or \"webhook\""),
            Some(v) => string("kind", v)?,
        };
        let (path, url, ca_file) = (
            table.remove("path"),
            table.remove("url"),
            table.remove("ca_file"),
        );
        let kind = match kind.as_str() {
            "file" => {
                if url.is_some() {
                    bail!("{at}: url is for a webhook witness; a file witness has a path");
                }
                if ca_file.is_some() {
                    bail!("{at}: ca_file is for a webhook witness");
                }
                let path = match path {
                    None => bail!("{at} needs a path: the file it appends anchors to"),
                    Some(v) => PathBuf::from(string("path", v)?),
                };
                if !path.is_absolute() {
                    bail!("{at}: path must be absolute");
                }
                WitnessKind::File { path }
            }
            "webhook" => {
                if path.is_some() {
                    bail!("{at}: path is for a file witness; a webhook witness has a url");
                }
                let url = match url {
                    None => bail!("{at} needs a url: the https URL it POSTs anchors to"),
                    Some(v) => string("url", v)?,
                };
                let url = url::Url::parse(&url)
                    .ok()
                    .filter(|u| u.scheme() == "https" && u.host().is_some())
                    .ok_or_else(|| anyhow!("{at}: url must be an https URL"))?;
                let ca_file = match ca_file {
                    None => None,
                    Some(v) => Some(resolve(PathBuf::from(string("ca_file", v)?))),
                };
                WitnessKind::Webhook { url, ca_file }
            }
            other => bail!("{at}: kind is {other:?}; it must be \"file\" or \"webhook\""),
        };
        out.push(Witness { name, kind });
    }
    Ok(out)
}

/// `[recording]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recording {
    pub mode: RecordingMode,
    /// Whether the controller's input is recorded.
    pub input: bool,
    /// `fail_closed`'s N, in seconds.
    pub freeze_after_s: u32,
    /// Login mode: users with this role may list and play every recording.
    pub auditor_role: String,
    /// How an agent's rdp desktop that no one watches is recorded.
    pub agent_rate: AgentRate,
    /// Whether a full desktop session records the audit track (`docs/design/display-and-media.md`
    /// §7.5): `salsa frame` encodes its picture at 2 a second while it runs.
    pub audit_track: bool,
    /// Whether a full desktop session records display checkpoints
    /// (`docs/design/display-and-media.md` §7.5): `salsa frame` snapshots its picture.
    pub checkpoints: bool,
}

/// `[recording] agent_rate` (`docs/design/display-and-media.md` §3): `paced`, the ack
/// floor (about 2 frames a second while no one watches and no call of the agent's is in
/// progress); `full_rate`, every frame the host draws. `full_rate` by default under `fail_closed`,
/// whose policy wants continuous recording; `paced` otherwise.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentRate {
    Paced,
    FullRate,
}

impl Default for Recording {
    fn default() -> Self {
        Self {
            mode: RecordingMode::BestEffort,
            input: false,
            freeze_after_s: DEFAULT_FREEZE_AFTER_S,
            auditor_role: DEFAULT_AUDITOR_ROLE.to_owned(),
            agent_rate: AgentRate::Paced,
            audit_track: false,
            checkpoints: true,
        }
    }
}

impl Recording {
    /// `[recording]`, checked key by key, so that each refusal names the table and the key.
    fn parse(table: Option<toml::Table>) -> Result<Self> {
        let mut out = Self::default();
        let mut agent_rate = None;
        for (key, value) in table.unwrap_or_default() {
            match (key.as_str(), value) {
                ("mode", toml::Value::String(m)) if m == "best_effort" => {
                    out.mode = RecordingMode::BestEffort
                }
                ("mode", toml::Value::String(m)) if m == "fail_closed" => {
                    out.mode = RecordingMode::FailClosed
                }
                ("mode", v) => {
                    bail!(
                        "[recording] mode is {v:?}; it must be \"best_effort\" or \"fail_closed\""
                    )
                }
                ("input", toml::Value::Boolean(b)) => out.input = b,
                ("input", v) => bail!("[recording] input is {v:?}; it must be true or false"),
                ("freeze_after_s", toml::Value::Integer(n))
                    if (i64::from(MIN_FREEZE_AFTER_S)..=i64::from(MAX_FREEZE_AFTER_S))
                        .contains(&n) =>
                {
                    out.freeze_after_s = n as u32
                }
                ("freeze_after_s", v) => bail!(
                    "[recording] freeze_after_s is {v:?}; it must be an integer from \
                     {MIN_FREEZE_AFTER_S} to {MAX_FREEZE_AFTER_S}"
                ),
                ("auditor_role", toml::Value::String(role)) => {
                    validate::check_role("[recording] auditor_role", &role)
                        .map_err(|e| anyhow!(e))?;
                    out.auditor_role = role;
                }
                ("auditor_role", v) => {
                    bail!("[recording] auditor_role is {v:?}; it must be a role name")
                }
                ("agent_rate", toml::Value::String(r)) if r == "paced" => {
                    agent_rate = Some(AgentRate::Paced)
                }
                ("agent_rate", toml::Value::String(r)) if r == "full_rate" => {
                    agent_rate = Some(AgentRate::FullRate)
                }
                ("agent_rate", v) => {
                    bail!("[recording] agent_rate is {v:?}; it must be \"paced\" or \"full_rate\"")
                }
                ("audit_track", toml::Value::Boolean(b)) => out.audit_track = b,
                ("audit_track", v) => {
                    bail!("[recording] audit_track is {v:?}; it must be true or false")
                }
                ("checkpoints", toml::Value::Boolean(b)) => out.checkpoints = b,
                ("checkpoints", v) => {
                    bail!("[recording] checkpoints is {v:?}; it must be true or false")
                }
                (other, _) => bail!(
                    "[recording] has no key {other:?}; its keys are mode, input, freeze_after_s, \
                     auditor_role, agent_rate, audit_track and checkpoints"
                ),
            }
        }
        out.agent_rate = agent_rate.unwrap_or(match out.mode {
            RecordingMode::FailClosed => AgentRate::FullRate,
            RecordingMode::BestEffort => AgentRate::Paced,
        });
        Ok(out)
    }
}

/// `[tls]`'s files, resolved against the config file's directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TlsFiles {
    pub cert_file: PathBuf,
    pub key_file: PathBuf,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            targets: Vec::new(),
            jobs: Jobs::default(),
            mcp_clients: Vec::new(),
            oidc: None,
            session_ttl_s: sessions::DEFAULT_SESSION_TTL_S,
            cert_ttl_s: DEFAULT_CERT_TTL_S,
            prompt_timeout_s: DEFAULT_PROMPT_TIMEOUT_S,
            sandboxes: Default::default(),
            embed: None,
            guacamole_json: None,
            allow_loopback: false,
            tls: None,
            recording: Recording::default(),
            outage: Outage::default(),
            witnesses: Vec::new(),
            oauth: OauthConfig::default(),
            confirm_ttl_s: DEFAULT_CONFIRM_TTL_S,
            limits: Limits::default(),
            budget: Budget::host_defaults(),
            budget_defaults: Budget::host_defaults(),
            resync: Resync::default(),
            pre_auth: PreAuth::default(),
            h264_decoder: None,
            nvenc: false,
            admin_roles: Vec::new(),
            sysadmin_roles: Vec::new(),
            approver_roles: Vec::new(),
            // `--dev`'s, which has no sign-in: login mode's parse turns it on unless
            // `[admin] step_up = false`.
            step_up: false,
            unlisted_watch: false,
            push_services: Vec::new(),
            teams: None,
            slack: None,
            discord: None,
            smtp: None,
            siem: None,
            telemetry: None,
            webhooks: Vec::new(),
            dlp: None,
            files: Files::default(),
            storage: None,
            client_downloads: None,
            x_displays: Default::default(),
            store: StoreSettings::default(),
            node: NodeSettings::default(),
        }
    }
}

/// `[oidc]`, checked, with the client secret and the CA file read.
#[derive(Clone)]
pub struct Oidc(pub Arc<oidc::Settings>);

/// Configs compare their `[oidc]` by identity: a secret is never compared.
impl PartialEq for Oidc {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Oidc {}

impl std::fmt::Debug for Oidc {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// An `[[mcp.client]]`. `clientInfo` is self-reported, so the cap is a courtesy to the host,
/// never a security decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpClient {
    pub name: String,
    pub max_wait_ms: u64,
}

/// `[[mcp.client]]`'s `max_wait_ms`.
pub const MCP_MAX_WAIT_MS: std::ops::RangeInclusive<i64> = 1000..=25_000;
/// The longest `[[mcp.client]]` name, in bytes.
pub const MCP_MAX_NAME: usize = 128;

/// `[jobs]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Jobs {
    /// How long a finished (or lost) job's spool directory is kept on the target, in seconds.
    pub ttl_s: u64,
}

impl Default for Jobs {
    fn default() -> Self {
        Self {
            ttl_s: DEFAULT_JOB_TTL_S,
        }
    }
}

/// `[outage]`: how the node behaves while it can't read the store's kill log
/// (`docs/design/reliability-and-scale.md` §2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Outage {
    /// T, in seconds: once the node's view of the kill log is this old it is fenced, and refuses
    /// launches, resumes and joins.
    pub stale_after_s: u32,
    /// What sessions do while it is fenced: `lease`, run on until the lease runs out;
    /// `fail_closed`, freeze input at T and end at 2T.
    pub locking: crate::outage::Locking,
    /// The authorization lease, in seconds: every session ends once the view is this old.
    pub lease_s: u32,
}

impl Default for Outage {
    fn default() -> Self {
        Self {
            stale_after_s: DEFAULT_STALE_AFTER_S,
            locking: crate::outage::Locking::Lease,
            lease_s: DEFAULT_LEASE_S,
        }
    }
}

impl Outage {
    /// `[outage]`, checked key by key, so that each refusal names the table and the key.
    fn parse(table: Option<toml::Table>) -> Result<Self> {
        use crate::outage::Locking;
        let mut out = Self::default();
        for (key, value) in table.unwrap_or_default() {
            match (key.as_str(), value) {
                ("locking", toml::Value::String(m)) if m == "lease" => out.locking = Locking::Lease,
                ("locking", toml::Value::String(m)) if m == "fail_closed" => {
                    out.locking = Locking::FailClosed
                }
                ("locking", v) => {
                    bail!("[outage] locking is {v:?}; it must be \"lease\" or \"fail_closed\"")
                }
                ("stale_after_s", toml::Value::Integer(n))
                    if (i64::from(MIN_STALE_AFTER_S)..=i64::from(MAX_STALE_AFTER_S))
                        .contains(&n) =>
                {
                    out.stale_after_s = n as u32
                }
                ("stale_after_s", v) => bail!(
                    "[outage] stale_after_s is {v:?}; it must be an integer from \
                     {MIN_STALE_AFTER_S} to {MAX_STALE_AFTER_S}"
                ),
                ("lease_s", toml::Value::Integer(n))
                    if (i64::from(MIN_LEASE_S)..=i64::from(MAX_LEASE_S)).contains(&n) =>
                {
                    out.lease_s = n as u32
                }
                ("lease_s", v) => bail!(
                    "[outage] lease_s is {v:?}; it must be an integer from {MIN_LEASE_S} to \
                     {MAX_LEASE_S}"
                ),
                (other, _) => bail!(
                    "[outage] has no key {other:?}; its keys are locking, stale_after_s and lease_s"
                ),
            }
        }
        if out.lease_s <= out.stale_after_s {
            bail!(
                "[outage] lease_s is {}; it must be more than stale_after_s ({}): a lease that \
                 ends before the node is fenced ends sessions it could still authorize",
                out.lease_s,
                out.stale_after_s
            );
        }
        Ok(out)
    }

    /// The outage model's settings.
    pub fn settings(&self) -> crate::outage::Settings {
        crate::outage::Settings {
            stale_after: Duration::from_secs(u64::from(self.stale_after_s)),
            locking: self.locking,
            lease: Duration::from_secs(u64::from(self.lease_s)),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    terminal: Option<TerminalTable>,
    #[serde(default, rename = "target")]
    targets: Vec<TargetTable>,
    jobs: Option<Jobs>,
    mcp: Option<McpTable>,
    oidc: Option<OidcTable>,
    login: Option<LoginTable>,
    oauth: Option<OauthTable>,
    dialer: Option<DialerTable>,
    tls: Option<TlsTable>,
    ssh: Option<SshTable>,
    /// `[recording]`, checked by [`Recording::parse`].
    recording: Option<toml::Table>,
    /// `[outage]` (the outage model), checked by [`Outage::parse`].
    outage: Option<toml::Table>,
    /// `[[witness]]`, checked by [`witnesses`].
    #[serde(default, rename = "witness")]
    witnesses: Vec<toml::Table>,
    policy: Option<PolicyTable>,
    /// `[limits]`, checked by [`Limits::parse`].
    limits: Option<toml::Table>,
    /// `[budget]`, checked by [`Budget::parse`].
    budget: Option<toml::Table>,
    /// `[resync]`, checked by [`Resync::parse`].
    resync: Option<toml::Table>,
    /// `[pre_auth]`, checked by [`PreAuth::parse`].
    pre_auth: Option<toml::Table>,
    /// `[cgroups]`, `[compartments]` and `[gpu]`: `salsa serve`'s, which checks them
    /// ([`serve::check`]). The edge and the dialer accept them and ignore them.
    #[serde(rename = "cgroups")]
    _cgroups: Option<toml::Value>,
    #[serde(rename = "compartments")]
    _compartments: Option<toml::Value>,
    #[serde(rename = "gpu")]
    gpu: Option<toml::Value>,
    /// `[rdp]`, checked by [`RdpSettings::parse`].
    rdp: Option<RdpTable>,
    /// `[sandboxes]`, checked by [`crate::dial::allow::Sandboxes::parse`].
    sandboxes: Option<toml::Table>,
    /// `[embed]`, checked by [`Embed::parse`].
    embed: Option<toml::Table>,
    /// `[guacamole_json]`, checked by [`guacamole_json::parse`].
    guacamole_json: Option<toml::Table>,
    /// `[admin]`, checked by [`admin_roles`].
    admin: Option<toml::Table>,
    /// `[notify]`, checked by [`push_services`].
    notify: Option<toml::Table>,
    /// `[teams]`, checked by [`teams`].
    teams: Option<TeamsTable>,
    /// `[slack]`, checked by [`slack`].
    slack: Option<SlackTable>,
    /// `[discord]`, checked by [`discord`].
    discord: Option<DiscordTable>,
    /// `[smtp]`, checked by [`smtp`].
    smtp: Option<SmtpTable>,
    /// `[siem]`, checked by [`siem`].
    siem: Option<SiemTable>,
    /// `[telemetry]`, checked by [`telemetry`].
    telemetry: Option<TelemetryTable>,
    /// `[[webhook]]`, checked by [`webhooks`].
    #[serde(default)]
    webhook: Vec<WebhookTable>,
    /// `[dlp]`, checked by [`dlp`].
    dlp: Option<DlpTable>,
    /// `[files]`, checked by [`files`].
    files: Option<FilesTable>,
    /// `[storage]`, checked by [`storage`].
    storage: Option<StorageTable>,
    /// `[x_displays]`, checked by [`x_displays`].
    x_displays: Option<toml::Table>,
    /// `[client]`.
    client: Option<ClientTable>,
    /// `[store]`.
    store: Option<StoreTable>,
    /// `[node]`, checked by [`node_settings`].
    node: Option<NodeTable>,
}

/// The Salsa client's builds that came with this binary: the quick start and the container image
/// put them in `share/salsa-client`, beside the `bin/` that `exe` is in.
pub fn shipped_clients(exe: &Path) -> Option<PathBuf> {
    let dir = exe.parent()?.parent()?.join("share/salsa-client");
    dir.is_dir().then_some(dir)
}

/// `[client]`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClientTable {
    /// The directory of the client's builds, `salsa-client-OS-ARCH` each.
    downloads: Option<PathBuf>,
}

/// `[embed]`: the exact origins whose pages may embed Salsa's
/// terminals and desktops, and the service principals whose backends mint their tickets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Embed {
    /// Exact origins, as browsers serialize them: `scheme://host[:port]`.
    pub origins: Vec<String>,
    /// Service principals' names (`dev` in `--dev`), checked for their form only.
    pub principals: Vec<String>,
}

/// How many origins, and how many principals, `[embed]` may list.
pub const EMBED_LIST: std::ops::RangeInclusive<usize> = 1..=32;

impl Embed {
    /// Whether `origin` (an `Origin` header's value) is listed: exactly, as browsers send it.
    pub fn lists_origin(&self, origin: &str) -> bool {
        self.origins.iter().any(|o| o == origin)
    }

    /// Whether the principal named `name` may mint embed tickets.
    pub fn lists_principal(&self, name: &str) -> bool {
        self.principals.iter().any(|p| p == name)
    }

    /// Checks the table: both keys, each a list of 1–32 strings; every origin exact (see
    /// [`embed_origin_problem`]) and listed once; every principal a name by `salsa principal
    /// add`'s rule, and in `--dev` only `dev`. Each error names the key and the value.
    fn parse(table: Option<toml::Table>, mode: Option<Mode>) -> Result<Option<Self>> {
        let Some(table) = table else { return Ok(None) };
        let mut origins = None;
        let mut principals = None;
        for (key, value) in table {
            match key.as_str() {
                "origins" => origins = Some(embed_list("origins", value)?),
                "principals" => principals = Some(embed_list("principals", value)?),
                other => bail!("[embed] has no key {other:?}; its keys are origins and principals"),
            }
        }
        let (Some(origins), Some(principals)) = (origins, principals) else {
            bail!("[embed] needs both origins and principals");
        };
        for (i, origin) in origins.iter().enumerate() {
            if let Some(problem) = embed_origin_problem(origin) {
                bail!("[embed] origins: {origin:?} {problem}: an origin is scheme://host[:port]");
            }
            if origins[..i].contains(origin) {
                bail!("[embed] origins: {origin:?} is listed twice");
            }
        }
        for (i, name) in principals.iter().enumerate() {
            if mode == Some(Mode::Dev) && name != "dev" {
                bail!("[embed] principals: {name:?} isn't dev: --dev's only principal is dev");
            }
            if mode != Some(Mode::Dev) {
                salsa_control::principals::check_name(name)
                    .map_err(|e| anyhow!("[embed] principals: {name:?}: {e}"))?;
            }
            if principals[..i].contains(name) {
                bail!("[embed] principals: {name:?} is listed twice");
            }
        }
        Ok(Some(Self {
            origins,
            principals,
        }))
    }
}

/// `--dev`'s refusal of `[admin]`.
pub const ADMIN_NEEDS_LOGIN: &str =
    "[admin] is for login mode: --dev's user and principal are admins";

/// `[admin] roles`' default in login mode.
pub const DEFAULT_ADMIN_ROLE: &str = "admin";

/// How many roles `[admin] roles` may list.
pub const ADMIN_ROLES: RangeInclusive<usize> = 1..=16;

/// The most targets `[x_displays]` names.
pub const MAX_X_DISPLAYS: usize = 256;

/// A desktop target's display, whose windows' titles an act's decision reads (`[x_displays]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XDisplay {
    /// The SSH target on the desktop's machine whose session reads it; `None`: this machine.
    pub over: Option<String>,
    /// Which display of that machine.
    pub display: Display,
}

/// A display `[x_displays]` names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Display {
    /// X display `:N`.
    X(u32),
    /// The Windows desktop of the SSH target's account:
    /// read by the window reader in that account's session (`salsa window-reader`).
    Windows,
}

/// `[x_displays]`: `TARGET = ":N"` or `"SSH_TARGET:N"`, N an X display's number (0–65535) and
/// SSH_TARGET a target's name, or `"SSH_TARGET:windows"`, for at most [`MAX_X_DISPLAYS`] targets.
fn x_displays(table: Option<toml::Table>) -> Result<std::collections::BTreeMap<String, XDisplay>> {
    let Some(table) = table else {
        return Ok(Default::default());
    };
    if table.len() > MAX_X_DISPLAYS {
        bail!(
            "[x_displays] names {} targets; at most {MAX_X_DISPLAYS}",
            table.len()
        );
    }
    table
        .into_iter()
        .map(|(target, value)| {
            let display = match &value {
                toml::Value::String(d) => d.rsplit_once(':').and_then(|(over, n)| {
                    let display = match n {
                        "windows" => Display::Windows,
                        n => Some(n)
                            .filter(|n| {
                                !n.is_empty()
                                    && n.len() <= 5
                                    && n.bytes().all(|b| b.is_ascii_digit())
                            })
                            .and_then(|n| n.parse::<u16>().ok())
                            .map(|n| Display::X(u32::from(n)))?,
                    };
                    let over = match over {
                        // Salsa's own machine has no Windows desktop.
                        "" if display == Display::Windows => return None,
                        "" => None,
                        name if salsa_ipc::control::valid_target_name(name) => {
                            Some(name.to_owned())
                        }
                        _ => return None,
                    };
                    Some(XDisplay { over, display })
                }),
                _ => None,
            };
            match display {
                Some(display) => Ok((target, display)),
                None => bail!(
                    "[x_displays] {target} is {}; it must be an X display on this machine, \
                     \":N\", or on the machine an SSH target reaches, \"SSH_TARGET:N\", or \
                     the Windows desktop of an SSH target's account, \"SSH_TARGET:windows\"",
                    toml_value(&value)
                ),
            }
        })
        .collect()
}

/// `[admin]`'s optional keys, taken out of the table, and the rest of it.
struct AdminKeys {
    /// The table without them: `None` when they were all of it (then `roles` takes its default).
    rest: Option<toml::Table>,
    /// `step_up`: whether an admin's risky changes, and seeing someone else's
    /// screen, need a recent passkey, `true` without it.
    step_up: bool,
    /// `unlisted_watch` (invisible monitoring), `false` without it.
    unlisted_watch: bool,
    /// `sysadmin_roles` (admin roles), none without it.
    sysadmin_roles: Vec<String>,
    /// `approver_roles` (approver role), none without it.
    approver_roles: Vec<String>,
}

/// `[admin]`'s optional keys ([`AdminKeys`]), checked.
fn admin_keys(table: Option<toml::Table>) -> Result<AdminKeys> {
    let Some(mut table) = table else {
        return Ok(AdminKeys {
            rest: None,
            step_up: true,
            unlisted_watch: false,
            sysadmin_roles: Vec::new(),
            approver_roles: Vec::new(),
        });
    };
    let mut taken = false;
    let mut switch = |key: &str, default: bool| match table.remove(key) {
        None => Ok(default),
        Some(toml::Value::Boolean(b)) => {
            taken = true;
            Ok(b)
        }
        Some(v) => Err(anyhow!(
            "[admin] {key} must be true or false, not {}",
            toml_value(&v)
        )),
    };
    let step_up = switch("step_up", true)?;
    let unlisted_watch = switch("unlisted_watch", false)?;
    let mut role_list = |key: &str| match table.remove(key) {
        None => Ok(Vec::new()),
        Some(value) => {
            taken = true;
            admin_role_list(key, value)
        }
    };
    let sysadmin_roles = role_list("sysadmin_roles")?;
    let approver_roles = role_list("approver_roles")?;
    let alone = taken && table.is_empty();
    Ok(AdminKeys {
        rest: (!alone).then_some(table),
        step_up,
        unlisted_watch,
        sysadmin_roles,
        approver_roles,
    })
}

/// `[admin]`'s `key`, a list of roles: 1–16 role names, each once.
fn admin_role_list(key: &str, value: toml::Value) -> Result<Vec<String>> {
    let toml::Value::Array(items) = value else {
        bail!(
            "[admin] {key} must be a list of role names, not {}",
            toml_value(&value)
        );
    };
    let mut out: Vec<String> = Vec::with_capacity(items.len());
    for item in items {
        let toml::Value::String(role) = item else {
            bail!(
                "[admin] {key} must list role names, not {}",
                toml_value(&item)
            );
        };
        validate::check_role(&format!("[admin] {key}"), &role).map_err(|e| anyhow!(e))?;
        if out.contains(&role) {
            bail!("[admin] {key} lists {role:?} twice");
        }
        out.push(role);
    }
    if !ADMIN_ROLES.contains(&out.len()) {
        bail!(
            "[admin] {key} lists {} roles; it must list {} to {}",
            out.len(),
            ADMIN_ROLES.start(),
            ADMIN_ROLES.end()
        );
    }
    Ok(out)
}

/// `[admin]`, checked: `roles`, 1–16 role names, each once.
fn admin_roles(table: Option<toml::Table>) -> Result<Vec<String>> {
    let Some(table) = table else {
        return Ok(Vec::new());
    };
    let mut roles = None;
    for (key, value) in table {
        match key.as_str() {
            "roles" => roles = Some(admin_role_list("roles", value)?),
            other => bail!(
                "[admin] has no key {other:?}: it takes roles, sysadmin_roles, approver_roles, \
                 step_up and unlisted_watch"
            ),
        }
    }
    roles.ok_or_else(|| anyhow!("[admin] needs roles, the roles whose users are admins"))
}

/// A role is one kind of admin (admin roles): `[recording] auditor_role` isn't in `[admin] roles`,
/// no role of `[admin] sysadmin_roles` is in `[admin] roles`, or is the auditor's, and no role of
/// `[admin] approver_roles` (approver role) is in either list, or is the auditor's.
fn one_kind_each(
    admins: &[String],
    sysadmins: &[String],
    approvers: &[String],
    auditor: &str,
) -> Result<()> {
    for role in approvers {
        let (list, kind) = if admins.contains(role) {
            (
                "[admin] roles lists it too",
                "an admin (who is an approver already)",
            )
        } else if sysadmins.contains(role) {
            ("[admin] sysadmin_roles lists it too", "a sysadmin")
        } else if role == auditor {
            ("it is [recording] auditor_role", "an auditor")
        } else {
            continue;
        };
        bail!(
            "[admin] approver_roles lists {role:?}, and {list}: a role makes {kind} or an \
             approver, not both"
        );
    }
    if admins.iter().any(|role| role == auditor) {
        bail!(
            "[admin] roles lists {auditor:?}, which is [recording] auditor_role: a role makes an \
             admin or an auditor, not both (an admin reads what an auditor does: name another \
             role in one of the two)"
        );
    }
    for role in sysadmins {
        if admins.contains(role) {
            bail!(
                "[admin] sysadmin_roles lists {role:?}, which [admin] roles lists too: a role \
                 makes an admin or a sysadmin, not both"
            );
        }
        if role == auditor {
            bail!(
                "[admin] sysadmin_roles lists {role:?}, which is [recording] auditor_role: a \
                 role makes a sysadmin or an auditor, not both"
            );
        }
    }
    Ok(())
}

/// `[embed]`'s `key`: a list of 1–32 strings.
fn embed_list(key: &str, value: toml::Value) -> Result<Vec<String>> {
    let toml::Value::Array(items) = value else {
        bail!("[embed] {key} is {value:?}; it must be a list of strings");
    };
    if !EMBED_LIST.contains(&items.len()) {
        bail!(
            "[embed] {key} lists {} values; it must list {} to {}",
            items.len(),
            EMBED_LIST.start(),
            EMBED_LIST.end()
        );
    }
    items
        .into_iter()
        .map(|v| match v {
            toml::Value::String(s) => Ok(s),
            other => bail!("[embed] {key}: {other:?} isn't a string"),
        })
        .collect()
}

/// What is wrong with `origin` as an exact, serialized origin, or `None`: the scheme is `https`,
/// or `http` for `localhost`, `127.0.0.1` and `[::1]` only; the host is lowercase; a port shows
/// only when it isn't the scheme's default; and there is no path (not even `/`), query, fragment,
/// userinfo or `*`.
pub fn embed_origin_problem(origin: &str) -> Option<&'static str> {
    let (scheme, rest) = if let Some(rest) = origin.strip_prefix("https://") {
        ("https", rest)
    } else if let Some(rest) = origin.strip_prefix("http://") {
        ("http", rest)
    } else {
        return Some("has no https:// or http:// scheme");
    };
    if rest.contains('*') {
        return Some("has a wildcard");
    }
    if rest.contains('@') {
        return Some("has userinfo");
    }
    if rest.contains('/') {
        return Some("has a path");
    }
    if rest.contains('?') {
        return Some("has a query");
    }
    if rest.contains('#') {
        return Some("has a fragment");
    }
    // The host, and the port after it: an IPv6 host is bracketed.
    let (host, port) = if let Some(after) = rest.strip_prefix('[') {
        let Some(end) = after.find(']') else {
            return Some("has an unclosed IPv6 host");
        };
        let host = &rest[..end + 2];
        let tail = &rest[end + 2..];
        match tail.strip_prefix(':') {
            Some(port) => (host, Some(port)),
            None if tail.is_empty() => (host, None),
            None => return Some("has something after its host"),
        }
    } else {
        match rest.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (rest, None),
        }
    };
    if host.is_empty() {
        return Some("has no host");
    }
    if host != host.to_ascii_lowercase() {
        return Some("has an uppercase host");
    }
    // A bracketed IPv6 host holds hex digits, colons and dots (an embedded IPv4) alone: the
    // origins are written into the iframe page's `frame-ancestors` (`embed::frame`), where
    // anything else could end the directive or the header.
    let host_ok = match host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        Some(ip) => {
            !ip.is_empty()
                && ip
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.')
        }
        None => host
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'.'),
    };
    if !host_ok {
        return Some("has a host that isn't a DNS name or an IP address");
    }
    if let Some(port) = port {
        let Ok(n) = port.parse::<u16>() else {
            return Some("has a port that isn't a number from 1 to 65535");
        };
        if n == 0 || port.starts_with('0') {
            return Some("has a port that isn't a number from 1 to 65535");
        }
        if (scheme == "https" && n == 443) || (scheme == "http" && n == 80) {
            return Some("names its scheme's default port");
        }
    }
    if scheme == "http" && !matches!(host, "localhost" | "127.0.0.1" | "[::1]") {
        return Some("is http on a host other than localhost, 127.0.0.1 or [::1]");
    }
    None
}

/// `[rdp]`. The value is any TOML value, so that its check is ours.
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RdpTable {
    h264_decoder: Option<toml::Value>,
}

/// `[policy]`. The value is any TOML value, so that its check is ours.
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct PolicyTable {
    confirm_ttl_s: Option<toml::Value>,
}

/// `[ssh]`. The value is any TOML value, so that its check is ours.
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct SshTable {
    cert_ttl_s: Option<toml::Value>,
    prompt_timeout_s: Option<toml::Value>,
}

/// An `[ssh]` key of whole seconds in `range`, or `default` when it's absent.
fn ssh_seconds(
    value: Option<toml::Value>,
    key: &str,
    default: u32,
    range: std::ops::RangeInclusive<u32>,
) -> Result<u32> {
    match value {
        None => Ok(default),
        Some(toml::Value::Integer(n))
            if (i64::from(*range.start())..=i64::from(*range.end())).contains(&n) =>
        {
            Ok(n as u32)
        }
        Some(v) => bail!(
            "[ssh] {key} is {v:?}; it must be an integer from {} to {}",
            range.start(),
            range.end()
        ),
    }
}

/// `[tls]`. Both keys are required; the check is ours, for its message.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TlsTable {
    cert_file: Option<PathBuf>,
    key_file: Option<PathBuf>,
}

fn tls_files(
    table: Option<TlsTable>,
    resolve: &dyn Fn(PathBuf) -> PathBuf,
) -> Result<Option<TlsFiles>> {
    Ok(match table {
        None => None,
        Some(TlsTable {
            cert_file: Some(cert),
            key_file: Some(key),
        }) => Some(TlsFiles {
            cert_file: resolve(cert),
            key_file: resolve(key),
        }),
        Some(_) => bail!("[tls] needs both cert_file and key_file"),
    })
}

/// `[oidc]`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OidcTable {
    issuer: String,
    client_id: String,
    client_secret_file: PathBuf,
    scopes: Option<Vec<String>>,
    ca_file: Option<PathBuf>,
}

/// `[login]`. The value is any TOML value, so that its check is ours.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LoginTable {
    session_ttl_s: Option<toml::Value>,
}

/// `[oauth]`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OauthTable {
    cimd: Option<bool>,
    ca_file: Option<PathBuf>,
}

/// `[dialer]`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DialerTable {
    #[serde(default)]
    allow_loopback: bool,
}

/// `[mcp]`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct McpTable {
    #[serde(default, rename = "client")]
    clients: Vec<McpClientTable>,
}

/// One `[[mcp.client]]`. The values are any TOML values, so that their checks are ours.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct McpClientTable {
    name: Option<toml::Value>,
    max_wait_ms: Option<toml::Value>,
}

/// `[terminal]` or `[target.terminal]`: each key optional.
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct TerminalTable {
    osc52: Option<Osc52>,
    osc8_schemes: Option<Vec<String>>,
}

impl TerminalTable {
    /// Checks the table's values; `what` names it in errors.
    fn validate(&self, what: &str) -> Result<()> {
        if let Some(schemes) = &self.osc8_schemes {
            validate::check_schemes(&format!("{what}: osc8_schemes"), schemes)
                .map_err(|e| anyhow!(e))?;
        }
        Ok(())
    }

    /// `self` over `fallback`, key by key, over the defaults.
    fn effective(&self, fallback: &TerminalTable) -> TerminalPolicy {
        let defaults = TerminalPolicy::default();
        let osc52 = self.osc52.or(fallback.osc52).unwrap_or(Osc52::Deny);
        TerminalPolicy {
            clipboard_write: osc52 == Osc52::AllowWrite,
            hyperlink_schemes: self
                .osc8_schemes
                .clone()
                .or_else(|| fallback.osc8_schemes.clone())
                .unwrap_or(defaults.hyperlink_schemes),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TargetTable {
    name: String,
    kind: TargetKind,
    /// Required: optional here so that an rdp target's message names it.
    host: Option<String>,
    port: Option<u16>,
    /// Required for an ssh or rdp target; a vnc target refuses it.
    user: Option<String>,
    host_key_sha256: Option<String>,
    host_ca: Option<String>,
    terminal: Option<TerminalTable>,
    /// Any TOML value, so that every wrong one gets an error naming the key.
    max_sessions: Option<toml::Value>,
    sudo_path: Option<toml::Value>,
    password_ref: Option<toml::Value>,
    tags: Option<toml::Value>,
    /// An rdp target's certificate pin, a vnc target's for VeNCrypt, or a `url`
    /// target's; an ssh target at a host refuses it.
    cert_sha256: Option<String>,
    /// A vnc target's CA for VeNCrypt, its PEM or `webpki`; other targets refuse it.
    cert_ca: Option<String>,
    /// An ssh or vnc target's `wss://` URL, in place of `host` and `port`.
    url: Option<String>,
    /// A `url` target's headers: header name = vault secret ref.
    headers: Option<toml::Table>,
    /// A vnc or rdp target's clipboard policy; an ssh target refuses
    /// both. Any TOML value, so that every wrong one gets an error naming the key.
    clipboard: Option<toml::Value>,
    clipboard_max_bytes: Option<toml::Value>,
    /// The rich clipboard's formats and image limit, as `clipboard`'s.
    clipboard_formats: Option<toml::Value>,
    clipboard_max_image_bytes: Option<toml::Value>,
    /// Which directions files may move in. Any TOML value, as `clipboard`'s.
    files: Option<toml::Value>,
    /// The ssh target whose SFTP moves a vnc or rdp target's files; an ssh target refuses it.
    files_via: Option<String>,
    /// An rdp target's login; other kinds refuse each key.
    auth: Option<String>,
    realm: Option<String>,
    kdc: Option<String>,
    kdc_cert_sha256: Option<String>,
    spn_host: Option<String>,
    credentials: Option<String>,
    logon: Option<String>,
    /// An rdp target's class; other kinds refuse it. Any TOML value, so that
    /// every wrong one gets an error naming the key.
    class: Option<toml::Value>,
    /// An rdp target's sound, `on` or `off`; other kinds refuse it. Any TOML
    /// value, so that every wrong one gets an error naming the key.
    audio: Option<toml::Value>,
    /// An rdp target's session hosts behind its broker, each
    /// `HOST[:PORT]=SHA256`; other kinds refuse it.
    session_hosts: Option<Vec<String>>,
}

impl TargetTable {
    /// The login keys, moved out.
    fn take_login(&mut self) -> RdpLoginInput {
        RdpLoginInput {
            auth: self.auth.take(),
            realm: self.realm.take(),
            kdc: self.kdc.take(),
            kdc_cert_sha256: self.kdc_cert_sha256.take(),
            spn_host: self.spn_host.take(),
            credentials: self.credentials.take(),
            logon: self.logon.take(),
        }
    }
}

/// An rdp target's keys, for its messages.
const RDP_KEYS: &str = "an rdp target takes host, port, user, password_ref, cert_sha256 and tags";

impl Config {
    /// Reads and validates `--dev`'s config file at `path`.
    pub fn load(path: &Path) -> Result<Self> {
        Self::load_mode(path, Mode::Dev)
    }

    /// Reads and validates the config file at `path` for `mode`: the edge's loader.
    pub fn load_mode(path: &Path, mode: Mode) -> Result<Self> {
        Self::load_with(path, Some(mode))
    }

    /// Reads and validates the config file at `path`, for its target table and `[dialer]`: the
    /// dialer's loader. It never opens `[oidc]`'s files, holds no secret,
    /// and leaves the mode's rules to the edge.
    pub fn load_targets(path: &Path) -> Result<Self> {
        Self::load_with(path, None)
    }

    fn load_with(path: &Path, mode: Option<Mode>) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("reading the config file {}", path.display()))?;
        let base = path.parent().unwrap_or(Path::new("."));
        Self::parse_with(&text, base, mode)
            .with_context(|| format!("in the config file {}", path.display()))
    }

    /// Parses and validates `--dev`'s config text. Relative paths are resolved against `base`.
    pub fn parse(text: &str, base: &Path) -> Result<Self> {
        Self::parse_mode(text, base, Mode::Dev)
    }

    /// Parses and validates config text for `mode`.
    pub fn parse_mode(text: &str, base: &Path, mode: Mode) -> Result<Self> {
        Self::parse_with(text, base, Some(mode))
    }

    /// Login mode without `--config`: what an empty file gives, with no
    /// identity provider and `[admin]`'s default.
    pub fn login_without_file() -> Self {
        Self::parse_mode("", Path::new("."), Mode::Login)
            .expect("an empty config is valid in login mode")
    }

    /// With no `mode` (the dialer's parse), it reads none of the files the config names:
    /// `[oidc]`'s client secret and CA file.
    fn parse_with(text: &str, base: &Path, mode: Option<Mode>) -> Result<Self> {
        let file: File = toml::from_str(text)?;
        let resolve = |p: PathBuf| if p.is_absolute() { p } else { base.join(p) };
        match mode {
            Some(Mode::Login) => {
                if !file.targets.is_empty() {
                    bail!("targets live in the inventory: add them with `salsa target add`");
                }
                for (present, table) in [
                    (file.terminal.is_some(), "[terminal]"),
                    (file.jobs.is_some(), "[jobs]"),
                ] {
                    if present {
                        bail!("{table} needs --dev");
                    }
                }
            }
            Some(Mode::Dev) if file.oidc.is_some() || file.login.is_some() => {
                bail!("--dev serves without sign-in: remove [oidc] and [login]");
            }
            Some(Mode::Dev) if file.admin.is_some() => {
                bail!("{ADMIN_NEEDS_LOGIN}");
            }
            Some(Mode::Dev) if file.oauth.is_some() => {
                bail!("--dev has no authorization server: remove [oauth]");
            }
            Some(Mode::Dev) | None => {}
        }
        let global = file.terminal.unwrap_or_default();
        global.validate("[terminal]")?;
        let jobs = file.jobs.unwrap_or_default();
        if !(1..=MAX_JOB_TTL_S).contains(&jobs.ttl_s) {
            bail!(
                "[jobs] ttl_s is {}; it must be from 1 to {MAX_JOB_TTL_S}",
                jobs.ttl_s
            );
        }
        let mut targets: Vec<Target> = Vec::with_capacity(file.targets.len());
        for mut t in file.targets {
            let login = t.take_login();
            validate::check_name(&t.name).map_err(|e| anyhow!(e))?;
            if targets.iter().any(|seen| seen.name == t.name) {
                bail!("two targets are named {:?}", t.name);
            }
            let what = |key: &str| format!("target {:?}: {key}", t.name);
            let check = |r: Result<(), String>| r.map_err(|e| anyhow!(e));
            // Agents' sandbox targets' names.
            salsa_control::inventory::check_not_sandbox_name(&t.name)
                .map_err(|e| anyhow!("target {:?}: {e}", t.name))?;
            if t.kind == TargetKind::Rdp && t.url.is_some() {
                bail!(
                    "{}",
                    what(&format!(
                        "url: {}",
                        salsa_control::inventory::RDP_NOT_WEBSOCKET
                    ))
                );
            }
            if t.url.is_none() && t.headers.is_some() {
                bail!("{} is for url targets", what("headers"));
            }
            if t.kind == TargetKind::Ssh && t.cert_sha256.is_some() && t.url.is_none() {
                bail!(
                    "{} is for rdp and vnc targets, and url targets",
                    what("cert_sha256")
                );
            }
            // A CA is a vnc target's VNC server's own certificate's: a url target's WebSocket is
            // checked by its pin or the web PKI.
            if t.cert_ca.is_some() {
                if t.kind != TargetKind::Vnc {
                    bail!(
                        "{}",
                        what(&salsa_control::inventory::flag::vnc_only("cert_ca"))
                    );
                }
                if t.url.is_some() {
                    bail!(
                        "{} is for a vnc target at host and port: the VNC server's own certificate",
                        what("cert_ca")
                    );
                }
            }
            // A url target's address is its URL's.
            let websocket = match t.url.take() {
                None => None,
                Some(_) if t.host.is_some() || t.port.is_some() => {
                    bail!("target {:?}: give url, or host and port, not both", t.name)
                }
                Some(url) => {
                    let headers = match t.headers.take() {
                        None => Vec::new(),
                        Some(table) => table
                            .into_iter()
                            .map(|(name, value)| match value {
                                toml::Value::String(secret) => Ok((name, secret)),
                                v => Err(anyhow!(
                                    "{}: {name}'s value is {v:?}; it must be a vault secret's \
                                     name",
                                    what("headers")
                                )),
                            })
                            .collect::<Result<Vec<_>>>()?,
                    };
                    let pin = t.cert_sha256.take();
                    let (parsed, ws) = salsa_control::inventory::WebSocket::check(
                        |key| what(key),
                        &url,
                        &headers,
                        pin.as_deref(),
                    )
                    .map_err(|e| anyhow!(e))?;
                    t.host = Some(parsed.host);
                    t.port = Some(parsed.port);
                    Some(ws)
                }
            };
            if t.kind != TargetKind::Rdp && t.class.is_some() {
                bail!(
                    "{}",
                    what(&salsa_control::inventory::flag::rdp_login_only("class"))
                );
            }
            if t.kind != TargetKind::Rdp && t.audio.is_some() {
                bail!(
                    "{}",
                    what(&salsa_control::inventory::flag::rdp_login_only("audio"))
                );
            }
            if t.kind != TargetKind::Rdp && t.session_hosts.is_some() {
                bail!(
                    "{}",
                    what(&salsa_control::inventory::flag::rdp_login_only(
                        "session_hosts"
                    ))
                );
            }
            if t.kind != TargetKind::Rdp
                && let Some(field) = login.first_given()
            {
                bail!(
                    "{}",
                    what(&salsa_control::inventory::flag::rdp_login_only(
                        Style::Config.name(field)
                    ))
                );
            }
            if t.kind == TargetKind::Ssh {
                // The clipboard policy is a desktop's, and so is a files connection.
                for (given, key) in [
                    (t.clipboard.is_some(), "clipboard"),
                    (t.clipboard_max_bytes.is_some(), "clipboard_max_bytes"),
                    (t.clipboard_formats.is_some(), "clipboard_formats"),
                    (
                        t.clipboard_max_image_bytes.is_some(),
                        "clipboard_max_image_bytes",
                    ),
                    (t.files_via.is_some(), "files_via"),
                ] {
                    if given {
                        bail!(
                            "{}",
                            what(&salsa_control::inventory::flag::desktop_only(key))
                        );
                    }
                }
            }
            if t.kind != TargetKind::Ssh {
                // A vnc target takes none of an ssh target's keys but user,
                // for ARD, and an rdp target none but user.
                let given = [
                    (t.host_key_sha256.is_some(), "host_key_sha256"),
                    (t.host_ca.is_some(), "host_ca"),
                    (t.max_sessions.is_some(), "max_sessions"),
                    (t.sudo_path.is_some(), "sudo_path"),
                    (t.terminal.is_some(), "terminal"),
                ]
                .into_iter()
                .find_map(|(given, key)| given.then_some(key));
                match (given, t.kind) {
                    (Some(key), TargetKind::Rdp) => {
                        bail!("{} is for ssh targets; {RDP_KEYS}", what(key))
                    }
                    (Some(key), _) => bail!(
                        "{} is for ssh targets; a vnc target takes host, port, user, password_ref, \
                         cert_sha256 and tags",
                        what(key)
                    ),
                    (None, _) => {}
                }
            }
            // An rdp target's login choices as values, then its required keys: a prompt target
            // has neither user nor password_ref.
            let modes = if t.kind == TargetKind::Rdp {
                Some(login.modes(Style::Config).map_err(|e| anyhow!(what(&e)))?)
            } else {
                None
            };
            let prompt = modes.is_some_and(|m| m.credentials == rdp_login::Credentials::Prompt);
            if prompt {
                rdp_login::refuse_vault_fields(
                    Style::Config,
                    t.user.is_some(),
                    t.password_ref.is_some(),
                )
                .map_err(|e| anyhow!(what(&e)))?;
            }
            if t.kind == TargetKind::Rdp {
                let missing = [
                    (t.host.is_none(), "host"),
                    (t.port.is_none(), "port"),
                    (!prompt && t.user.is_none(), "user"),
                    (!prompt && t.password_ref.is_none(), "password_ref"),
                    (t.cert_sha256.is_none(), "cert_sha256"),
                ]
                .into_iter()
                .find_map(|(missing, key)| missing.then_some(key));
                if let Some(key) = missing {
                    bail!("target {:?} needs {key}: {RDP_KEYS}", t.name);
                }
            }
            let Some(host) = t.host else {
                bail!("target {:?} needs host", t.name);
            };
            let Some(port) = t.port else {
                bail!("target {:?} needs port", t.name);
            };
            check(validate::check_not_empty(&what("host"), &host))?;
            validate::check_port(&what("port"), i64::from(port)).map_err(|e| anyhow!(e))?;
            let password_ref = match &t.password_ref {
                None => None,
                Some(v) => {
                    check(validate::check_password_ref(
                        &what("password_ref"),
                        v.as_str(),
                        &format!("{v:?}"),
                    ))?;
                    v.as_str().map(str::to_owned)
                }
            };
            let tags = match &t.tags {
                None => Vec::new(),
                Some(toml::Value::Array(values)) => {
                    let tags = values
                        .iter()
                        .map(|v| v.as_str().map(str::to_owned))
                        .collect::<Option<Vec<_>>>()
                        .ok_or_else(|| anyhow!("{}: every tag must be a string", what("tags")))?;
                    validate::check_tags(&what("tags"), &tags).map_err(|e| anyhow!(e))?
                }
                Some(v) => bail!("{} is {v:?}; it must be an array of strings", what("tags")),
            };
            let clipboard = if t.kind == TargetKind::Ssh {
                salsa_ipc::ClipboardPolicy::default()
            } else {
                // A value of the wrong type is refused like one out of range, naming the key.
                let mode = match &t.clipboard {
                    None => None,
                    Some(toml::Value::String(mode)) => Some(mode.clone()),
                    Some(v) => Some(format!("{v:?}")),
                };
                let max_bytes = match &t.clipboard_max_bytes {
                    None => None,
                    Some(toml::Value::Integer(n)) => Some(*n),
                    Some(v) => bail!(
                        "{} must be 1 to {}; got {v:?}",
                        what("clipboard_max_bytes"),
                        salsa_ipc::MAX_CLIPBOARD_TEXT
                    ),
                };
                let mut policy = salsa_control::inventory::check_clipboard(
                    &what("clipboard"),
                    mode.as_deref(),
                    &what("clipboard_max_bytes"),
                    max_bytes,
                )
                .map_err(|e| anyhow!(e))?;
                // A value of the wrong type is refused like an unknown one, naming the key.
                let formats = match &t.clipboard_formats {
                    None => None,
                    Some(toml::Value::String(formats)) => Some(formats.clone()),
                    Some(v) => Some(format!("{v:?}")),
                };
                let max_image_bytes = match &t.clipboard_max_image_bytes {
                    None => None,
                    Some(toml::Value::Integer(n)) => Some(*n),
                    Some(v) => bail!(
                        "{} must be 1 to {}; got {v:?}",
                        what("clipboard_max_image_bytes"),
                        salsa_ipc::MAX_CLIPBOARD_IMAGE
                    ),
                };
                salsa_control::inventory::check_clipboard_formats(
                    &mut policy,
                    &what("clipboard_formats"),
                    formats.as_deref(),
                    &what("clipboard_max_image_bytes"),
                    max_image_bytes,
                )
                .map_err(|e| anyhow!(e))?;
                policy
            };
            let files = match &t.files {
                None => None,
                Some(toml::Value::String(mode)) => {
                    Some(FileModes::check(&what("files"), mode).map_err(|e| anyhow!(e))?)
                }
                Some(v) => bail!(
                    "{} must be one of {}; got {}",
                    what("files"),
                    FileModes::MODES.join(", "),
                    toml_value(v)
                ),
            };
            let desktop_files = files.unwrap_or(FileModes::following(&clipboard));
            if let Some(via) = &t.files_via {
                check(salsa_control::inventory::check_files_via(
                    &what("files_via"),
                    &t.name,
                    via,
                ))?;
            }
            match t.kind {
                TargetKind::Vnc => {
                    // A user is for Apple Remote Desktop authentication, or VeNCrypt's Plain,
                    // which send it with the password.
                    let user = match t.user {
                        None => String::new(),
                        Some(user) => {
                            check(validate::check_vnc_user(&what("user"), &user))?;
                            if password_ref.is_none() {
                                bail!(
                                    "{} needs password_ref: Apple Remote Desktop authentication \
                                     sends the user with its password",
                                    what("user")
                                );
                            }
                            user
                        }
                    };
                    if let Some(console) = websocket.as_ref().and_then(|ws| ws.proxmox_console()) {
                        check(salsa_control::inventory::check_proxmox_desktop(
                            &what("url"),
                            &what("password_ref"),
                            &console,
                            password_ref.is_some(),
                        ))?;
                    }
                    // The server's certificate pin or CA, for VeNCrypt; a url target's pin was
                    // the WebSocket's, taken above.
                    if t.cert_sha256.is_some() && t.cert_ca.is_some() {
                        bail!(
                            "{} is in place of cert_sha256: give one, not both (the VNC server's \
                             certificate is trusted by its pin or by its CA)",
                            what("cert_ca")
                        );
                    }
                    let trust = salsa_control::inventory::check_vnc_cert(
                        (&what("cert_sha256"), t.cert_sha256.as_deref()),
                        (&what("cert_ca"), t.cert_ca.as_deref()),
                    )
                    .map_err(|e| anyhow!(e))?;
                    targets.push(Target {
                        files: desktop_files,
                        files_via: t.files_via,
                        ..Target::vnc(t.name, host, port, password_ref, tags)
                            .with_vnc_user(user)
                            .with_vnc_cert(trust)
                            .with_clipboard(clipboard)
                            .with_websocket(websocket)
                    });
                    continue;
                }
                TargetKind::Rdp => {
                    let user = t.user.unwrap_or_default();
                    if !prompt {
                        check(validate::check_rdp_user(&what("user"), &user))?;
                    }
                    let pin = t.cert_sha256.unwrap_or_default();
                    let pin = validate::check_cert_sha256(&what("cert_sha256"), &pin)
                        .map_err(|e| anyhow!(e))?;
                    let modes = modes.expect("an rdp target's modes");
                    let rdp = login
                        .check(Style::Config, modes, &host, &user)
                        .map_err(|r| anyhow!(what(&r.message)))?;
                    let rdp_class = match &t.class {
                        None => RdpClass::Full,
                        Some(v) => v.as_str().and_then(RdpClass::from_name).ok_or_else(|| {
                            anyhow!(
                                "{} must be one of {}; got {}",
                                what("class"),
                                RdpClass::NAMES.join(", "),
                                toml_value(v)
                            )
                        })?,
                    };
                    let rdp_audio = match &t.audio {
                        None => RdpAudio::On,
                        Some(v) => v.as_str().and_then(RdpAudio::from_name).ok_or_else(|| {
                            anyhow!(
                                "{} must be one of {}; got {}",
                                what("audio"),
                                RdpAudio::NAMES.join(", "),
                                toml_value(v)
                            )
                        })?,
                    };
                    let label = what("session_hosts");
                    let session_hosts = t
                        .session_hosts
                        .unwrap_or_default()
                        .iter()
                        .map(|spec| SessionHost::parse(&label, spec, port))
                        .collect::<Result<Vec<_>, _>>()
                        .and_then(|hosts| {
                            salsa_control::rdp_session_hosts::check_all(&label, hosts)
                        })
                        .map_err(|e| anyhow!(e))?;
                    targets.push(
                        Target {
                            rdp_class,
                            rdp_session_hosts: session_hosts,
                            rdp_audio,
                            files: desktop_files,
                            files_via: t.files_via,
                            ..Target::rdp(t.name, host, port, user, password_ref, pin, tags, rdp)
                        }
                        .with_clipboard(clipboard),
                    );
                    continue;
                }
                TargetKind::Ssh => {}
            }
            // A Proxmox console's terminal has no SSH in it: no account, no host key, no jobs.
            let console = websocket
                .as_ref()
                .is_some_and(|ws| ws.proxmox_console().is_some());
            let (user, host_trust) = if console {
                let given = [
                    (t.user.is_some(), "user"),
                    (t.host_key_sha256.is_some(), "host_key_sha256"),
                    (t.host_ca.is_some(), "host_ca"),
                    (t.max_sessions.is_some(), "max_sessions"),
                    (t.sudo_path.is_some(), "sudo_path"),
                    (password_ref.is_some(), "password_ref"),
                    (files.is_some(), "files"),
                ];
                if let Some((_, key)) = given.into_iter().find(|(given, _)| *given) {
                    bail!(
                        "{} is for a target with SSH: {}",
                        what(key),
                        salsa_control::inventory::PROXMOX_NO_SSH
                    );
                }
                (String::new(), salsa_ipc::HostTrust::Pin(String::new()))
            } else {
                let Some(user) = t.user else {
                    bail!("target {:?} needs user, its SSH user", t.name);
                };
                check(validate::check_ssh_user(&what("user"), &user))?;
                let host_trust = validate::check_host_trust(
                    &what("host_key_sha256"),
                    &what("host_ca"),
                    t.host_key_sha256,
                    t.host_ca,
                )
                .map_err(|e| anyhow!(e))?
                .ok_or_else(|| {
                    anyhow!(
                        "target {:?} needs exactly one of host_key_sha256 (the host key's pin) \
                         and host_ca (a host CA's public key)",
                        t.name
                    )
                })?;
                (user, host_trust)
            };
            let max_sessions = match &t.max_sessions {
                None => DEFAULT_MAX_SESSIONS,
                Some(v) => validate::check_max_sessions(
                    &what("max_sessions"),
                    v.as_integer(),
                    &format!("{v:?}"),
                )
                .map_err(|e| anyhow!(e))?,
            };
            let sudo_path = match &t.sudo_path {
                None => DEFAULT_SUDO_PATH.to_owned(),
                Some(v) => {
                    check(validate::check_sudo_path(
                        &what("sudo_path"),
                        v.as_str(),
                        &format!("{v:?}"),
                    ))?;
                    v.as_str().unwrap_or_default().to_owned()
                }
            };
            let terminal = t.terminal.unwrap_or_default();
            terminal.validate(&format!("target {:?}'s [target.terminal]", t.name))?;
            targets.push(Target {
                kind: t.kind,
                ssh: SshTarget {
                    host,
                    port,
                    user,
                    host_trust,
                },
                terminal: terminal.effective(&global),
                max_sessions,
                sudo_path,
                password_ref,
                tags,
                clipboard,
                rdp: RdpLogin::default(),
                websocket,
                sandbox: None,
                client: false,
                // A Proxmox console moves none.
                files: if console {
                    FileModes::Off
                } else {
                    files.unwrap_or_default()
                },
                files_via: None,
                rdp_class: RdpClass::Full,
                rdp_session_hosts: Vec::new(),
                rdp_audio: RdpAudio::On,
                name: t.name,
            });
        }
        let mcp_clients = mcp_clients(file.mcp)?;
        let oidc = match file.oidc {
            None => None,
            Some(table) => oidc_settings(table, &resolve, mode.is_some())?,
        };
        let session_ttl_s = match file.login.and_then(|l| l.session_ttl_s) {
            None => sessions::DEFAULT_SESSION_TTL_S,
            Some(toml::Value::Integer(n)) if sessions::SESSION_TTL_S.contains(&n) => n,
            Some(v) => bail!(
                "[login] session_ttl_s is {v:?}; it must be an integer from {} to {}",
                sessions::SESSION_TTL_S.start(),
                sessions::SESSION_TTL_S.end()
            ),
        };
        let ssh = file.ssh.unwrap_or_default();
        let cert_ttl_s = ssh_seconds(
            ssh.cert_ttl_s,
            "cert_ttl_s",
            DEFAULT_CERT_TTL_S,
            MIN_CERT_TTL_S..=MAX_CERT_TTL_S,
        )?;
        let prompt_timeout_s = ssh_seconds(
            ssh.prompt_timeout_s,
            "prompt_timeout_s",
            DEFAULT_PROMPT_TIMEOUT_S,
            MIN_PROMPT_TIMEOUT_S..=MAX_PROMPT_TIMEOUT_S,
        )?;
        let recording = Recording::parse(file.recording)?;
        let outage = Outage::parse(file.outage)?;
        let witnesses = witnesses(file.witnesses, &resolve)?;
        let oauth = match file.oauth {
            None => OauthConfig::default(),
            Some(table) => OauthConfig {
                cimd: table.cimd.unwrap_or(true),
                // The dialer's parse (no mode) reads none of the files the config names.
                extra_roots: match (table.ca_file, mode) {
                    (Some(path), Some(_)) => oidc::read_roots(&resolve(path), "[oauth] ca_file")
                        .map_err(|e| anyhow!(e))?,
                    _ => Vec::new(),
                },
            },
        };
        // The dialer's parse (no mode) ignores [policy].
        let confirm_ttl_s = match (file.policy.and_then(|p| p.confirm_ttl_s), mode) {
            (None, _) | (_, None) => DEFAULT_CONFIRM_TTL_S,
            (Some(toml::Value::Integer(n)), _)
                if u64::try_from(n).is_ok_and(|n| CONFIRM_TTL_S.contains(&n)) =>
            {
                n as u64
            }
            (Some(v), _) => bail!(
                "[policy] confirm_ttl_s is {v:?}; it must be an integer from {} to {}",
                CONFIRM_TTL_S.start(),
                CONFIRM_TTL_S.end()
            ),
        };
        // The dialer's parse (no mode) ignores [limits].
        let limits = match mode {
            None => Limits::default(),
            Some(_) => Limits::parse(file.limits)?,
        };
        // And [budget].
        let budget = match mode {
            None => Budget::host_defaults(),
            Some(_) => Budget::parse(file.budget)?,
        };
        // And [resync] (storm control).
        let resync = match mode {
            None => Resync::default(),
            Some(_) => Resync::parse(file.resync)?,
        };
        // And [pre_auth].
        let pre_auth = match mode {
            None => PreAuth::default(),
            Some(_) => PreAuth::parse(file.pre_auth)?,
        };
        let rdp = RdpSettings::parse(file.rdp)?;
        // `salsa serve` checks `[gpu]`; the edge reads its backend alone.
        let nvenc = file
            .gpu
            .as_ref()
            .and_then(|gpu| gpu.get("backend"))
            .and_then(toml::Value::as_str)
            == Some("nvenc");
        let AdminKeys {
            rest: admin_table,
            step_up,
            unlisted_watch,
            sysadmin_roles,
            approver_roles,
        } = admin_keys(file.admin)?;
        let admin_roles = match (mode, admin_table) {
            // Login mode's default, so that first run's admin is one with
            // no config file at all.
            (Some(Mode::Login), None) => vec![DEFAULT_ADMIN_ROLE.to_owned()],
            (_, table) => admin_roles(table)?,
        };
        one_kind_each(
            &admin_roles,
            &sysadmin_roles,
            &approver_roles,
            &recording.auditor_role,
        )?;
        let tls = tls_files(file.tls, &resolve)?;
        Ok(Self {
            targets,
            jobs,
            mcp_clients,
            oidc,
            session_ttl_s,
            cert_ttl_s,
            prompt_timeout_s,
            allow_loopback: file.dialer.is_some_and(|d| d.allow_loopback),
            sandboxes: crate::dial::allow::Sandboxes::parse(file.sandboxes)?,
            embed: Embed::parse(file.embed, mode)?,
            guacamole_json: guacamole_json::parse(file.guacamole_json, &resolve, mode)?,
            tls,
            recording,
            outage,
            witnesses,
            oauth,
            confirm_ttl_s,
            limits,
            budget,
            budget_defaults: Budget::host_defaults(),
            resync,
            pre_auth,
            h264_decoder: rdp.h264_decoder,
            nvenc,
            admin_roles,
            sysadmin_roles,
            approver_roles,
            // Login mode's alone: `--dev` has no sign-in.
            step_up: step_up && mode == Some(Mode::Login),
            unlisted_watch,
            push_services: push_services(file.notify)?,
            teams: teams(file.teams, &resolve, mode.is_some())?,
            slack: slack(file.slack, &resolve, mode.is_some())?,
            discord: discord(file.discord, &resolve, mode.is_some())?,
            smtp: smtp(file.smtp, &resolve, mode.is_some())?,
            siem: siem(file.siem, &resolve)?,
            telemetry: telemetry(file.telemetry, &resolve)?,
            webhooks: webhooks(file.webhook, &resolve, mode.is_some())?,
            dlp: dlp(file.dlp, &resolve)?,
            files: files(file.files)?,
            storage: storage(file.storage, &resolve, mode.is_some())?,
            client_downloads: file
                .client
                .and_then(|c| c.downloads)
                .map(resolve)
                .or_else(|| shipped_clients(&std::env::current_exe().ok()?)),
            x_displays: x_displays(file.x_displays)?,
            store: store_settings(file.store, &resolve)?,
            node: node_settings(file.node, mode)?,
        })
    }

    pub fn target(&self, name: &str) -> Option<&Target> {
        self.targets.iter().find(|t| t.name == name)
    }
}

/// `[oidc]`, checked; with `read`, its client secret and CA file are read. `None` for
/// the dialer, which never reads them.
fn oidc_settings(
    table: OidcTable,
    resolve: &dyn Fn(PathBuf) -> PathBuf,
    read: bool,
) -> Result<Option<Oidc>> {
    let check = |r: Result<(), String>| r.map_err(|e| anyhow!(e));
    check(oidc::check_issuer(&table.issuer))?;
    check(oidc::check_client_id(&table.client_id))?;
    let scopes = table.scopes.unwrap_or_else(|| {
        oidc::DEFAULT_SCOPES
            .iter()
            .map(|s| (*s).to_owned())
            .collect()
    });
    check(oidc::check_scopes(&scopes))?;
    if !read {
        return Ok(None);
    }
    let client_secret =
        oidc::read_client_secret(&resolve(table.client_secret_file)).map_err(|e| anyhow!(e))?;
    let extra_roots = match table.ca_file {
        None => Vec::new(),
        Some(path) => oidc::read_ca_file(&resolve(path)).map_err(|e| anyhow!(e))?,
    };
    Ok(Some(Oidc(Arc::new(oidc::Settings {
        issuer: table.issuer,
        client_id: table.client_id,
        client_secret,
        scopes,
        extra_roots,
    }))))
}

/// `[[mcp.client]]`'s tables, checked.
fn mcp_clients(table: Option<McpTable>) -> Result<Vec<McpClient>> {
    let mut clients: Vec<McpClient> = Vec::new();
    for c in table.map(|t| t.clients).unwrap_or_default() {
        let name = match c.name {
            None => bail!("an [[mcp.client]] needs a name: its clientInfo.name"),
            Some(toml::Value::String(n))
                if (1..=MCP_MAX_NAME).contains(&n.len()) && !n.chars().any(char::is_control) =>
            {
                n
            }
            Some(v) => bail!(
                "[[mcp.client]] name is {v:?}; it must be a string of 1 to {MCP_MAX_NAME} bytes, \
                 with no control characters"
            ),
        };
        if clients.iter().any(|seen| seen.name == name) {
            bail!("two [[mcp.client]] tables have the name {name:?}");
        }
        let max_wait_ms = match c.max_wait_ms {
            None => bail!("[[mcp.client]] {name:?} needs a max_wait_ms"),
            Some(toml::Value::Integer(ms)) if MCP_MAX_WAIT_MS.contains(&ms) => ms as u64,
            Some(v) => bail!(
                "[[mcp.client]] {name:?}: max_wait_ms is {v:?}; it must be an integer from {} to {}",
                MCP_MAX_WAIT_MS.start(),
                MCP_MAX_WAIT_MS.end()
            ),
        };
        clients.push(McpClient { name, max_wait_ms });
    }
    Ok(clients)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_builds_shipped_beside_the_binary_are_the_downloads() {
        let home = tempfile::tempdir().unwrap();
        let exe = home.path().join("bin/salsa");
        assert_eq!(shipped_clients(&exe), None);
        let dir = home.path().join("share/salsa-client");
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(shipped_clients(&exe), Some(dir));
    }
    use salsa_ipc::HostTrust;

    const PIN: &str = "SHA256:R5rP/6FhSz8C0UPf7ZfNM2/KxLPVSQBgzSlJvvO4kIg";
    const CA: &str =
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIDvJ7zBHQ/WZUNvyK40kqkDdFH3XvDpYBDzaV4LQ8Ksj";

    fn target(extra: &str) -> String {
        format!(
            "[[target]]\nname = \"dev-ssh\"\nkind = \"ssh\"\nhost = \"127.0.0.1\"\nport = 2222\n\
             user = \"dev\"\nhost_key_sha256 = \"{PIN}\"\n{extra}"
        )
    }

    #[test]
    fn parses_targets() {
        let config = Config::parse(&target(""), Path::new("/etc/salsa")).unwrap();
        assert_eq!(config.targets.len(), 1);
        let t = &config.targets[0];
        assert_eq!((t.name.as_str(), t.kind), ("dev-ssh", TargetKind::Ssh));
        assert_eq!(t.ssh.port, 2222);
        assert_eq!(t.ssh.host_trust, HostTrust::Pin(PIN.into()));
        // A host CA instead of the pin, stored without its comment.
        let with_ca = target("").replace(
            &format!("host_key_sha256 = \"{PIN}\""),
            &format!("host_ca = \"{CA} lab-ca\""),
        );
        let config_ca = Config::parse(&with_ca, Path::new(".")).unwrap();
        assert_eq!(
            config_ca.targets[0].ssh.host_trust,
            HostTrust::Ca(CA.into())
        );
        assert_eq!(config.target("dev-ssh"), Some(t));
        assert_eq!(config.target("other"), None);
        assert_eq!(
            Config::parse("", Path::new(".")).unwrap(),
            Config::default(),
            "no targets"
        );
    }

    /// A vnc target's table, its refusals and their messages, and `user`
    /// for ssh targets.
    #[test]
    fn config_vnc_targets() {
        let vnc = |extra: &str| {
            format!(
                "[[target]]\nname = \"dev-vnc\"\nkind = \"vnc\"\nhost = \"127.0.0.1\"\n\
                 port = 5900\n{extra}"
            )
        };
        let config = Config::parse(
            &format!(
                "{}\n{}",
                vnc("password_ref = \"dev-vnc-password\"\ntags = [\"lab\"]\n"),
                target("")
            ),
            Path::new("."),
        )
        .unwrap();
        let t = &config.targets[0];
        assert_eq!((t.name.as_str(), t.kind), ("dev-vnc", TargetKind::Vnc));
        assert_eq!((t.ssh.host.as_str(), t.ssh.port), ("127.0.0.1", 5900));
        assert_eq!(t.ssh.user, "");
        assert_eq!(t.password_ref.as_deref(), Some("dev-vnc-password"));
        assert_eq!(t.tags, ["lab"]);
        assert_eq!(config.targets[1].kind, TargetKind::Ssh);
        // Without a password_ref or tags.
        let bare = Config::parse(&vnc(""), Path::new(".")).unwrap();
        assert_eq!(bare.targets[0].password_ref, None);
        assert!(bare.targets[0].tags.is_empty());

        // Each of an ssh target's keys is refused, naming it.
        for (key, line) in [
            ("host_key_sha256", format!("host_key_sha256 = \"{PIN}\"\n")),
            ("host_ca", format!("host_ca = \"{CA}\"\n")),
            ("max_sessions", "max_sessions = 4\n".to_owned()),
            ("sudo_path", "sudo_path = \"/usr/bin/sudo\"\n".to_owned()),
            (
                "terminal",
                "[target.terminal]\nosc52 = \"deny\"\n".to_owned(),
            ),
        ] {
            let err = Config::parse(&vnc(&line), Path::new(".")).unwrap_err();
            assert_eq!(
                format!("{err:#}"),
                format!(
                    "target \"dev-vnc\": {key} is for ssh targets; a vnc target takes host, port, \
                     user, password_ref, cert_sha256 and tags"
                ),
            );
        }
        // A user, for Apple Remote Desktop: with a password, 1–63 bytes, no control character.
        let mac = Config::parse(
            &vnc("user = \"ec2-user\"\npassword_ref = \"mac-password\"\n"),
            Path::new("."),
        )
        .unwrap();
        assert_eq!(mac.targets[0].ssh.user, "ec2-user");
        for (extra, want) in [
            (
                "user = \"ec2-user\"\n",
                "target \"dev-vnc\": user needs password_ref: Apple Remote Desktop \
                 authentication sends the user with its password",
            ),
            (
                "user = \"\"\npassword_ref = \"p\"\n",
                "target \"dev-vnc\": user is \"\"; it must be 1 to 63 bytes, with no control \
                 character",
            ),
            (
                "user = \"a\\u0007\"\npassword_ref = \"p\"\n",
                "target \"dev-vnc\": user is \"a\\u{7}\"; it must be 1 to 63 bytes, with no \
                 control character",
            ),
        ] {
            let err = Config::parse(&vnc(extra), Path::new(".")).unwrap_err();
            assert_eq!(format!("{err:#}"), want, "{extra}");
        }
        // The checks it shares with an ssh target, with the same messages.
        for (extra, want) in [
            ("password_ref = \"Bad_Ref\"\n", "password_ref"),
            ("tags = [\"Prod\"]\n", "tags"),
            ("tags = \"lab\"\n", "tags"),
        ] {
            let err = format!(
                "{:#}",
                Config::parse(&vnc(extra), Path::new(".")).unwrap_err()
            );
            assert!(
                err.contains("target \"dev-vnc\"") && err.contains(want),
                "{err}"
            );
        }
        let err = Config::parse(&vnc("").replace("port = 5900\n", ""), Path::new("."));
        assert!(format!("{:#}", err.unwrap_err()).contains("port"));
        let err = Config::parse(
            &vnc("").replace("host = \"127.0.0.1\"", "host = \"\""),
            Path::new("."),
        );
        assert!(format!("{:#}", err.unwrap_err()).contains("host"));
        let err = Config::parse(&vnc("").replace("dev-vnc", "Dev"), Path::new("."));
        assert!(err.is_err(), "a bad name");

        // An ssh target needs its user.
        let err = Config::parse(&target("").replace("user = \"dev\"\n", ""), Path::new("."));
        assert_eq!(
            format!("{:#}", err.unwrap_err()),
            "target \"dev-ssh\" needs user, its SSH user"
        );
    }

    /// `files` for every kind of target, and a desktop's `files_via`: their defaults, and each
    /// refusal, naming the key.
    #[test]
    fn config_files_and_files_via() {
        let config = |kind: &str, extra: &str| {
            let text = match kind {
                "vnc" => format!(
                    "[[target]]\nname = \"v\"\nkind = \"vnc\"\nhost = \"127.0.0.1\"\n\
                     port = 5900\n{extra}"
                ),
                _ => target(extra),
            };
            Config::parse(&text, Path::new("."))
                .map(|c| c.targets.into_iter().next().unwrap())
                .map_err(|e| format!("{e:#}"))
        };
        for (kind, extra, files, via) in [
            ("vnc", "", FileModes::Both, None),
            (
                "vnc",
                "clipboard = \"to-remote\"\n",
                FileModes::Upload,
                None,
            ),
            (
                "vnc",
                "clipboard = \"off\"\nfiles = \"both\"\nfiles_via = \"host\"\n",
                FileModes::Both,
                Some("host"),
            ),
            ("ssh", "", FileModes::Both, None),
            ("ssh", "files = \"download\"\n", FileModes::Download, None),
        ] {
            let t = config(kind, extra).unwrap();
            assert_eq!((t.files, t.files_via.as_deref()), (files, via), "{extra}");
        }
        for (kind, extra, want) in [
            (
                "vnc",
                "files = \"none\"\n",
                "files must be one of both, upload, download, off; got \"none\"",
            ),
            (
                "vnc",
                "files = true\n",
                "files must be one of both, upload, download, off; got true",
            ),
            ("vnc", "files_via = \"v\"\n", "files_via names this target"),
            ("vnc", "files_via = \"No\"\n", "files_via: "),
            (
                "ssh",
                "files_via = \"host\"\n",
                "files_via is for vnc and rdp targets",
            ),
        ] {
            let said = config(kind, extra).unwrap_err();
            assert!(said.contains(want), "{extra}: {said}");
        }
    }

    /// The rich clipboard: a desktop target's `clipboard_formats` and
    /// `clipboard_max_image_bytes`, their defaults, and each refusal, naming the key; an ssh
    /// target refuses both.
    #[test]
    fn config_clipboard_formats_and_image_limit() {
        let vnc = |extra: &str| {
            format!(
                "[[target]]\nname = \"v\"\nkind = \"vnc\"\nhost = \"127.0.0.1\"\nport = 5900\n\
                 {extra}"
            )
        };
        let config = |text: &str| {
            Config::parse(text, Path::new("."))
                .map(|c| c.targets.into_iter().next().unwrap())
                .map_err(|e| format!("{e:#}"))
        };
        let t = config(&vnc("")).unwrap();
        assert_eq!(t.clipboard.formats(), "text-html-image");
        assert_eq!(t.clipboard.max_image_bytes, salsa_ipc::MAX_CLIPBOARD_IMAGE);
        let t = config(&vnc(
            "clipboard_formats = \"text-image\"\nclipboard_max_image_bytes = 4096\n",
        ))
        .unwrap();
        assert_eq!(
            (
                t.clipboard.html,
                t.clipboard.image,
                t.clipboard.max_image_bytes
            ),
            (false, true, 4096)
        );
        for (extra, want) in [
            (
                "clipboard_formats = \"html\"\n",
                "target \"v\": clipboard_formats must be one of text, text-html, text-image, \
                 text-html-image; got \"html\"",
            ),
            (
                "clipboard_formats = [\"text\"]\n",
                "target \"v\": clipboard_formats must be one of",
            ),
            (
                "clipboard_max_image_bytes = 0\n",
                "target \"v\": clipboard_max_image_bytes must be 1 to 8388608; got 0",
            ),
            (
                "clipboard_max_image_bytes = 8388609\n",
                "target \"v\": clipboard_max_image_bytes must be 1 to 8388608; got 8388609",
            ),
            (
                "clipboard_max_image_bytes = \"8\"\n",
                "target \"v\": clipboard_max_image_bytes must be 1 to 8388608; got String(\"8\")",
            ),
        ] {
            let err = config(&vnc(extra)).unwrap_err();
            assert!(err.starts_with(want), "{extra}: {err}");
        }
        for key in [
            "clipboard_formats = \"text\"",
            "clipboard_max_image_bytes = 1",
        ] {
            let err = config(&target(&format!("{key}\n"))).unwrap_err();
            let name = key.split(' ').next().unwrap();
            assert_eq!(
                err,
                format!("target \"dev-ssh\": {name} is for vnc and rdp targets"),
                "{key}"
            );
        }
    }

    /// An rdp target's keys (host, port, user, password_ref and
    /// cert_sha256 required, tags optional), its values by the CLI's rules, and its refusals.
    #[test]
    fn config_rdp_targets() {
        const CERT: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        const KEYS: &str =
            "an rdp target takes host, port, user, password_ref, cert_sha256 and tags";
        // Every key of a good rdp target but `without`, and `extra`.
        let rdp = |without: &str, extra: &str| {
            let mut text = "[[target]]\nname = \"dev-rdp\"\nkind = \"rdp\"\n".to_owned();
            for (key, line) in [
                ("host", "host = \"127.0.0.1\"\n".to_owned()),
                ("port", "port = 3389\n".to_owned()),
                ("user", "user = 'CORP\\alice'\n".to_owned()),
                (
                    "password_ref",
                    "password_ref = \"dev-rdp-password\"\n".to_owned(),
                ),
                (
                    "cert_sha256",
                    format!("cert_sha256 = \"{}\"\n", CERT.to_uppercase()),
                ),
                // NTLM is an opt-in.
                ("auth", "auth = \"ntlm\"\n".to_owned()),
            ] {
                if key != without {
                    text.push_str(&line);
                }
            }
            text + extra
        };
        let config = Config::parse(
            &format!("{}\n{}", rdp("", "tags = [\"lab\"]\n"), target("")),
            Path::new("."),
        )
        .unwrap();
        let t = &config.targets[0];
        assert_eq!((t.name.as_str(), t.kind), ("dev-rdp", TargetKind::Rdp));
        assert_eq!((t.ssh.host.as_str(), t.ssh.port), ("127.0.0.1", 3389));
        assert_eq!(t.ssh.user, "CORP\\alice");
        assert_eq!(t.password_ref.as_deref(), Some("dev-rdp-password"));
        // The pin is kept in lower case.
        assert_eq!(t.cert_sha256(), Some(CERT));
        assert_eq!(t.tags, ["lab"]);
        assert_eq!(config.targets[1].kind, TargetKind::Ssh);
        // Without tags.
        let bare = Config::parse(&rdp("", ""), Path::new(".")).unwrap();
        assert!(bare.targets[0].tags.is_empty());

        // Each required key, missing.
        for key in ["host", "port", "user", "password_ref", "cert_sha256"] {
            let err = Config::parse(&rdp(key, ""), Path::new(".")).unwrap_err();
            assert_eq!(
                format!("{err:#}"),
                format!("target \"dev-rdp\" needs {key}: {KEYS}")
            );
        }
        // Each of an ssh target's keys is refused, naming it.
        for (key, line) in [
            ("host_key_sha256", format!("host_key_sha256 = \"{PIN}\"\n")),
            ("host_ca", format!("host_ca = \"{CA}\"\n")),
            ("max_sessions", "max_sessions = 4\n".to_owned()),
            ("sudo_path", "sudo_path = \"/usr/bin/sudo\"\n".to_owned()),
            (
                "terminal",
                "[target.terminal]\nosc52 = \"deny\"\n".to_owned(),
            ),
        ] {
            let err = Config::parse(&rdp("", &line), Path::new(".")).unwrap_err();
            assert_eq!(
                format!("{err:#}"),
                format!("target \"dev-rdp\": {key} is for ssh targets; {KEYS}"),
            );
        }
        // The values, by the CLI's rules, with messages that name the key.
        for (without, extra, want) in [
            (
                "user",
                "user = 'a\\b\\c'\n",
                "target \"dev-rdp\": user must be USER, DOMAIN\\USER or USER@DOMAIN",
            ),
            ("user", "user = ''\n", "target \"dev-rdp\": user must be"),
            (
                "cert_sha256",
                "cert_sha256 = \"abc\"\n",
                "target \"dev-rdp\": cert_sha256 must be the certificate's SHA-256",
            ),
            (
                "password_ref",
                "password_ref = \"Bad_Ref\"\n",
                "target \"dev-rdp\": password_ref",
            ),
            ("host", "host = \"\"\n", "target \"dev-rdp\": host"),
            ("port", "port = 0\n", "target \"dev-rdp\": port"),
            ("", "tags = [\"Prod\"]\n", "target \"dev-rdp\": tags"),
        ] {
            let err = format!(
                "{:#}",
                Config::parse(&rdp(without, extra), Path::new(".")).unwrap_err()
            );
            assert!(err.starts_with(want), "{want}: {err}");
        }
        // cert_sha256 on an ssh target.
        let pin = format!("cert_sha256 = \"{CERT}\"\n");
        let err = Config::parse(&target(&pin), Path::new(".")).unwrap_err();
        assert_eq!(
            format!("{err:#}"),
            "target \"dev-ssh\": cert_sha256 is for rdp and vnc targets, and url targets"
        );
        // A vnc target's is its VNC server's certificate's, for VeNCrypt: checked, lowercased.
        let vnc = |pin: &str| {
            format!(
                "[[target]]\nname = \"v\"\nkind = \"vnc\"\nhost = \"127.0.0.1\"\nport = 5900\n\
                 cert_sha256 = \"{pin}\"\n"
            )
        };
        let config = Config::parse(&vnc(&CERT.to_uppercase()), Path::new(".")).unwrap();
        assert_eq!(config.targets[0].cert_sha256(), Some(CERT));
        let err = Config::parse(&vnc("abc"), Path::new(".")).unwrap_err();
        assert!(
            format!("{err:#}").starts_with(
                "target \"v\": cert_sha256 must be the certificate's SHA-256: 64 hex digits"
            ),
            "{err:#}"
        );
        // Or its CA, in PEM (a TOML multi-line string) or webpki; never with the pin, at a url,
        // or on another kind.
        let key = rcgen::KeyPair::generate().unwrap();
        let mut params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let ca = params.self_signed(&key).unwrap().pem();
        let by_ca = |more: &str| {
            format!(
                "[[target]]\nname = \"v\"\nkind = \"vnc\"\nhost = \"vnc.lan\"\nport = 5900\n\
                 cert_ca = '''\n{ca}'''\n{more}"
            )
        };
        let config = Config::parse(&by_ca(""), Path::new(".")).unwrap();
        assert_eq!(config.targets[0].cert_ca(), Some(ca.trim()));
        assert_eq!(config.targets[0].cert_sha256(), None);
        let web = "[[target]]\nname = \"v\"\nkind = \"vnc\"\nhost = \"vnc.example\"\n\
                   port = 5900\ncert_ca = \"webpki\"\n";
        let config = Config::parse(web, Path::new(".")).unwrap();
        assert_eq!(config.targets[0].cert_ca(), Some("webpki"));
        let err = |toml: &str| format!("{:#}", Config::parse(toml, Path::new(".")).unwrap_err());
        assert_eq!(
            err(&by_ca(&format!("cert_sha256 = \"{CERT}\"\n"))),
            "target \"v\": cert_ca is in place of cert_sha256: give one, not both (the VNC \
             server's certificate is trusted by its pin or by its CA)"
        );
        assert!(
            err(&vnc_ca_text("v", "not pem"))
                .starts_with("target \"v\": cert_ca: the CA certificates must be PEM"),
        );
        let ws = "[[target]]\nname = \"v\"\nkind = \"vnc\"\nurl = \"wss://gw.lan/vnc\"\n\
                  cert_ca = \"webpki\"\n";
        assert_eq!(
            err(ws),
            "target \"v\": cert_ca is for a vnc target at host and port: the VNC server's own \
             certificate"
        );
        let on_ssh = target("cert_ca = \"webpki\"\n");
        assert_eq!(
            err(&on_ssh),
            "target \"dev-ssh\": cert_ca is for vnc targets"
        );
    }

    /// A vnc target whose `cert_ca` is `text`, as a TOML basic string.
    fn vnc_ca_text(name: &str, text: &str) -> String {
        format!(
            "[[target]]\nname = \"{name}\"\nkind = \"vnc\"\nhost = \"vnc.lan\"\nport = 5900\n\
             cert_ca = {text:?}\n"
        )
    }

    #[test]
    fn config_rejects_unknown_keys() {
        let err = Config::parse(&target("password = \"hunter2\"\n"), Path::new("."));
        let err = format!("{:#}", err.unwrap_err());
        assert!(err.contains("password"), "{err}");
        let err = Config::parse(&format!("listen = \"x\"\n{}", target("")), Path::new("."));
        assert!(format!("{:#}", err.unwrap_err()).contains("listen"));
        let err = Config::parse(&target("").replace("\"ssh\"", "\"rdp\""), Path::new("."));
        assert!(err.is_err(), "an unknown kind");
        // [recording]'s keys are its four: another is refused, naming it.
        let err = Config::parse(
            &format!(
                "[recording]\nmode = \"fail_closed\"\nretention_days = 7\n{}",
                target("")
            ),
            Path::new("."),
        );
        let err = format!("{:#}", err.unwrap_err());
        assert!(
            err.contains("[recording]") && err.contains("retention_days"),
            "{err}"
        );
        // [[witness]]'s keys are its five: another is refused, naming them.
        let err = Config::parse(
            "[[witness]]\nname = \"usb\"\nkind = \"file\"\npath = \"/w\"\ncolour = 1\n",
            Path::new("."),
        );
        assert_eq!(
            format!("{:#}", err.unwrap_err()),
            "[[witness]] usb has no key \"colour\"; its keys are name, kind, path, url and ca_file"
        );

        // The config has no [secrets], whatever it holds: an unknown key.
        for table in [
            "[secrets]\ndev_file = \"dev-secrets.toml\"\n",
            "[secrets]\n",
            "[secrets]\nfile = 1\n",
            "secrets = \"x\"\n",
        ] {
            let err = Config::parse(&format!("{table}{}", target("")), Path::new("."));
            let err = format!("{:#}", err.unwrap_err());
            assert!(err.contains("unknown field `secrets`"), "{table}: {err}");
        }
        // password_ref: a vault secret's name, refused otherwise, naming the key.
        let password_ref = |value: &str| {
            Config::parse(
                &target(&format!("password_ref = {value}\n")),
                Path::new("."),
            )
            .map(|c| c.targets[0].password_ref.clone())
            .map_err(|e| format!("{e:#}"))
        };
        assert_eq!(
            password_ref("\"dev-password\"").unwrap().as_deref(),
            Some("dev-password")
        );
        assert_eq!(
            password_ref(&format!("\"0.a_b-{}\"", "c".repeat(57))).unwrap(),
            Some(format!("0.a_b-{}", "c".repeat(57)))
        );
        assert_eq!(
            Config::parse(&target(""), Path::new(".")).unwrap().targets[0].password_ref,
            None
        );
        for bad in [
            "\"\"", "\"Dev\"", "\".dev\"", "\"a b\"", "\"a/b\"", "7", "[\"a\"]",
        ] {
            let err = password_ref(bad).unwrap_err();
            assert!(
                err.contains("target \"dev-ssh\": password_ref") && err.contains("vault secret"),
                "{bad}: {err}"
            );
        }
        let long = format!("\"{}\"", "x".repeat(64));
        assert!(password_ref(&long).unwrap_err().contains("password_ref"));

        // A target has no key file: private_key_file is an unknown key.
        let err = Config::parse(&target("private_key_file = \"/k\"\n"), Path::new("."));
        let err = format!("{:#}", err.unwrap_err());
        assert!(err.contains("unknown field `private_key_file`"), "{err}");
        // Exactly one of host_key_sha256 and host_ca: neither and both are refused, naming the
        // target and both keys.
        let neither = target("").replace(&format!("host_key_sha256 = \"{PIN}\"\n"), "");
        let both = target(&format!("host_ca = \"{CA}\"\n"));
        for text in [neither, both] {
            let err = format!("{:#}", Config::parse(&text, Path::new(".")).unwrap_err());
            assert!(
                err.contains("\"dev-ssh\"")
                    && err.contains("host_key_sha256")
                    && err.contains("host_ca"),
                "{err}"
            );
        }
        // A host CA under --host-ca's rules: garbage, RSA and a certificate are refused.
        for bad in [
            "ssh-ed25519 not-base64!",
            "ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAAAgQC7",
            "ssh-ed25519-cert-v01@openssh.com AAAA",
        ] {
            let text = target("").replace(
                &format!("host_key_sha256 = \"{PIN}\""),
                &format!("host_ca = \"{bad}\""),
            );
            let err = format!("{:#}", Config::parse(&text, Path::new(".")).unwrap_err());
            assert!(err.contains("target \"dev-ssh\": host_ca"), "{bad}: {err}");
        }
    }

    #[test]
    fn config_ssh_table() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let secret = dir.path().join("oidc-secret");
        std::fs::write(&secret, "the-client-secret\n").unwrap();
        std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o600)).unwrap();
        let oidc = "[oidc]\nissuer = \"https://127.0.0.1:5556/dex\"\nclient_id = \"salsa\"\n\
                    client_secret_file = \"oidc-secret\"\n";
        for (mode, base) in [(Mode::Dev, ""), (Mode::Login, oidc)] {
            let parse = |extra: &str| {
                Config::parse_mode(&format!("{base}{extra}"), dir.path(), mode)
                    .map_err(|e| format!("{e:#}"))
            };
            // The default, without the table or with it empty.
            assert_eq!(parse("").unwrap().cert_ttl_s, 3600, "{mode:?}");
            assert_eq!(parse("[ssh]\n").unwrap().cert_ttl_s, 3600, "{mode:?}");
            // The bounds.
            for ok in [6, 9, 3600] {
                let config = parse(&format!("[ssh]\ncert_ttl_s = {ok}\n")).unwrap();
                assert_eq!(config.cert_ttl_s, ok, "{mode:?}");
            }
            for bad in ["5", "3601", "0", "-1", "\"9\"", "9.5"] {
                let err = parse(&format!("[ssh]\ncert_ttl_s = {bad}\n")).unwrap_err();
                assert!(
                    err.contains("[ssh] cert_ttl_s") && err.contains("from 6 to 3600"),
                    "{mode:?} {bad}: {err}"
                );
            }
            // prompt_timeout_s: the default, the bounds, and refusals that name it.
            assert_eq!(parse("").unwrap().prompt_timeout_s, 60, "{mode:?}");
            assert_eq!(parse("[ssh]\n").unwrap().prompt_timeout_s, 60, "{mode:?}");
            for ok in [5, 60, 600] {
                let config = parse(&format!("[ssh]\nprompt_timeout_s = {ok}\n")).unwrap();
                assert_eq!(config.prompt_timeout_s, ok, "{mode:?}");
            }
            for bad in ["4", "601", "0", "-1", "\"60\"", "6.5"] {
                let err = parse(&format!("[ssh]\nprompt_timeout_s = {bad}\n")).unwrap_err();
                assert!(
                    err.contains("[ssh] prompt_timeout_s") && err.contains("from 5 to 600"),
                    "{mode:?} {bad}: {err}"
                );
            }
            // Both keys at once.
            let both = parse("[ssh]\ncert_ttl_s = 60\nprompt_timeout_s = 10\n").unwrap();
            assert_eq!((both.cert_ttl_s, both.prompt_timeout_s), (60, 10));
            // An unknown key, named.
            let err = parse("[ssh]\ncert_ttl = 9\n").unwrap_err();
            assert!(err.contains("cert_ttl"), "{mode:?}: {err}");
            let err = parse("[ssh]\nprompt_timeout = 9\n").unwrap_err();
            assert!(err.contains("prompt_timeout"), "{mode:?}: {err}");
        }
        // The dialer's parse takes the table too.
        let config = Config::load_targets(&{
            let path = dir.path().join("dialer.toml");
            std::fs::write(&path, "[ssh]\ncert_ttl_s = 60\n").unwrap();
            path
        })
        .unwrap();
        assert_eq!(config.cert_ttl_s, 60);
    }

    #[test]
    fn config_witness_tables() {
        let parse = |text: &str| Config::parse(text, Path::new("/etc/salsa")).map(|c| c.witnesses);
        let err = |text: &str| format!("{:#}", parse(text).unwrap_err());
        let file = |name: &str, path: &str| {
            format!("[[witness]]\nname = \"{name}\"\nkind = \"file\"\npath = \"{path}\"\n")
        };
        let hook = |name: &str, extra: &str| {
            format!(
                "[[witness]]\nname = \"{name}\"\nkind = \"webhook\"\n\
                 url = \"https://siem.example.com/salsa/anchors\"\n{extra}"
            )
        };

        // None by default; both kinds, in config order, a relative ca_file resolved against the
        // config's directory.
        assert!(parse("").unwrap().is_empty());
        let both = format!(
            "{}{}",
            file("usb", "/media/witness/a.jsonl"),
            hook("siem", "ca_file = \"siem-ca.pem\"\n")
        );
        let got = parse(&both).unwrap();
        assert_eq!(
            got,
            [
                Witness {
                    name: "usb".into(),
                    kind: WitnessKind::File {
                        path: "/media/witness/a.jsonl".into()
                    },
                },
                Witness {
                    name: "siem".into(),
                    kind: WitnessKind::Webhook {
                        url: url::Url::parse("https://siem.example.com/salsa/anchors").unwrap(),
                        ca_file: Some("/etc/salsa/siem-ca.pem".into()),
                    },
                },
            ]
        );
        assert_eq!(
            (got[0].kind_name(), got[0].target()),
            ("file", "/media/witness/a.jsonl".into())
        );
        assert_eq!(
            (got[1].kind_name(), got[1].target()),
            ("webhook", "https://siem.example.com/salsa/anchors".into())
        );
        let names = (0..8)
            .map(|i| file(&format!("w{i}"), "/w"))
            .collect::<String>();
        assert_eq!(parse(&names).unwrap().len(), 8);
        let long = format!("a{}", "-".repeat(62));
        assert_eq!(parse(&file(&long, "/w")).unwrap()[0].name, long);
        assert_eq!(parse(&file("0-x", "/w")).unwrap()[0].name, "0-x");

        // Each refusal names [[witness]], the key, and the witness when it has a name.
        for (text, want) in [
            (
                "[[witness]]\nkind = \"file\"\npath = \"/w\"\n".to_owned(),
                "[[witness]] needs a name".to_owned(),
            ),
            (file("Bad Name", "/w"), "[[witness]] name is".into()),
            (file("-x", "/w"), "[[witness]] name is".into()),
            (
                file(&format!("a{long}"), "/w"),
                "[[witness]] name is".into(),
            ),
            (
                "[[witness]]\nname = \"x\"\npath = \"/w\"\n".into(),
                "[[witness]] x needs a kind".into(),
            ),
            (
                file("x", "/w").replace("\"file\"", "\"pigeon\""),
                "[[witness]] x: kind is \"pigeon\"".into(),
            ),
            (
                file("usb", "x.jsonl"),
                "[[witness]] usb: path must be absolute".into(),
            ),
            (
                "[[witness]]\nname = \"x\"\nkind = \"file\"\n".into(),
                "[[witness]] x needs a path".into(),
            ),
            (
                format!("{}url = \"https://a.example/\"\n", file("x", "/w")),
                "[[witness]] x: url is for a webhook witness".into(),
            ),
            (
                format!("{}ca_file = \"ca.pem\"\n", file("x", "/w")),
                "[[witness]] x: ca_file is for a webhook witness".into(),
            ),
            (
                hook("siem", "path = \"/w\"\n"),
                "[[witness]] siem: path is for a file witness".into(),
            ),
            (
                "[[witness]]\nname = \"siem\"\nkind = \"webhook\"\n".into(),
                "[[witness]] siem needs a url".into(),
            ),
            (
                hook("siem", "").replace("https://siem", "http://siem"),
                "[[witness]] siem: url must be an https URL".into(),
            ),
            (
                hook("siem", "").replace("https://siem.example.com/salsa/anchors", "https://"),
                "[[witness]] siem: url must be an https URL".into(),
            ),
            (
                hook("siem", "").replace("\"https://siem.example.com/salsa/anchors\"", "7"),
                "[[witness]] siem: url is".into(),
            ),
            (
                format!("{}{}", file("usb", "/a"), file("usb", "/b")),
                "[[witness]]: two witnesses are named usb".into(),
            ),
            (
                (0..9).map(|i| file(&format!("w{i}"), "/w")).collect(),
                "[[witness]]: at most 8 witnesses".into(),
            ),
        ] {
            let got = err(&text);
            assert!(got.starts_with(&want), "{text}: {got}");
        }
    }

    /// `[outage]` (the outage model): its defaults, every key, and refusals that name the table
    /// and the key.
    #[test]
    fn config_outage_table() {
        use crate::outage::Locking;
        let dir = tempfile::tempdir().unwrap();
        let parse = |table: &str| {
            Config::parse_mode(&format!("{table}\n{}", target("")), dir.path(), Mode::Dev)
                .map(|c| c.outage)
                .map_err(|e| format!("{e:#}"))
        };
        let defaults = Outage {
            stale_after_s: 300,
            locking: Locking::Lease,
            lease_s: 4 * 3600,
        };
        assert_eq!(parse("").unwrap(), defaults);
        assert_eq!(parse("[outage]").unwrap(), defaults);
        let all =
            parse("[outage]\nlocking = \"fail_closed\"\nstale_after_s = 5\nlease_s = 10").unwrap();
        assert_eq!(
            all,
            Outage {
                stale_after_s: 5,
                locking: Locking::FailClosed,
                lease_s: 10
            }
        );
        let settings = all.settings();
        assert_eq!(settings.stale_after, Duration::from_secs(5));
        assert_eq!(settings.lease, Duration::from_secs(10));
        assert_eq!(settings.locking, Locking::FailClosed);
        assert_eq!(
            parse("[outage]\nstale_after_s = 3600\nlease_s = 86400")
                .unwrap()
                .lease_s,
            86_400
        );
        for (bad, key) in [
            ("locking = \"strict\"", "locking"),
            ("locking = true", "locking"),
            ("stale_after_s = 4", "stale_after_s"),
            ("stale_after_s = 3601", "stale_after_s"),
            ("stale_after_s = \"300\"", "stale_after_s"),
            ("lease_s = 9", "lease_s"),
            ("lease_s = 86401", "lease_s"),
            ("lease_s = 4.5", "lease_s"),
            // A lease no longer than T.
            ("stale_after_s = 600\nlease_s = 600", "lease_s"),
            ("lease_s = 300", "lease_s"),
            ("control = \"process\"", "control"),
        ] {
            let err = parse(&format!("[outage]\n{bad}")).unwrap_err();
            assert!(
                err.contains("[outage]") && err.contains(key),
                "{bad}: {err}"
            );
        }
        let err = parse("[outage]\nstale_after_s = 4").unwrap_err();
        assert!(err.contains("from 5 to 3600"), "{err}");
        // The dialer's parse accepts the table, as it does every table of the edge's.
        let path = dir.path().join("salsa.toml");
        let text = format!("[outage]\nlocking = \"fail_closed\"\n{}", target(""));
        std::fs::write(&path, text).unwrap();
        Config::load_targets(&path).unwrap();
    }

    #[test]
    fn config_recording_table() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let secret = dir.path().join("oidc-secret");
        std::fs::write(&secret, "the-client-secret\n").unwrap();
        std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o600)).unwrap();
        let oidc = "[oidc]\nissuer = \"https://127.0.0.1:5556/dex\"\nclient_id = \"salsa\"\n\
                    client_secret_file = \"oidc-secret\"\n";
        for (mode, base) in [(Mode::Dev, target("")), (Mode::Login, oidc.to_owned())] {
            let parse = |table: &str| {
                Config::parse_mode(&format!("{table}\n{base}"), dir.path(), mode)
                    .map(|c| c.recording)
                    .map_err(|e| format!("{e:#}"))
            };
            // The defaults, without the table or with it empty.
            let defaults = Recording {
                mode: RecordingMode::BestEffort,
                input: false,
                freeze_after_s: 30,
                auditor_role: "auditor".into(),
                agent_rate: AgentRate::Paced,
                audit_track: false,
                checkpoints: true,
            };
            assert_eq!(parse("").unwrap(), defaults, "{mode:?}");
            assert_eq!(parse("[recording]").unwrap(), defaults, "{mode:?}");
            // Every key.
            let all = parse(
                "[recording]\nmode = \"fail_closed\"\ninput = true\nfreeze_after_s = 5\n\
                 auditor_role = \"audit\"\naudit_track = true\ncheckpoints = false",
            )
            .unwrap();
            assert_eq!(
                all,
                Recording {
                    mode: RecordingMode::FailClosed,
                    input: true,
                    freeze_after_s: 5,
                    auditor_role: "audit".into(),
                    agent_rate: AgentRate::FullRate,
                    audit_track: true,
                    checkpoints: false,
                },
                "{mode:?}"
            );
            // `agent_rate`, given or by the mode.
            for (table, rate) in [
                ("agent_rate = \"full_rate\"", AgentRate::FullRate),
                ("agent_rate = \"paced\"", AgentRate::Paced),
                (
                    "mode = \"fail_closed\"\nagent_rate = \"paced\"",
                    AgentRate::Paced,
                ),
                (
                    "agent_rate = \"paced\"\nmode = \"fail_closed\"",
                    AgentRate::Paced,
                ),
                ("mode = \"best_effort\"", AgentRate::Paced),
            ] {
                let r = parse(&format!("[recording]\n{table}")).unwrap();
                assert_eq!(r.agent_rate, rate, "{table}");
            }
            assert_eq!(
                parse("[recording]\nmode = \"best_effort\"").unwrap().mode,
                RecordingMode::BestEffort
            );
            for ok in [5, 30, 300] {
                let r = parse(&format!("[recording]\nfreeze_after_s = {ok}")).unwrap();
                assert_eq!(r.freeze_after_s, ok, "{mode:?}");
            }
            // Refusals name the table and the key.
            for (bad, key) in [
                ("mode = \"sometimes\"", "mode"),
                ("mode = \"Fail_Closed\"", "mode"),
                ("mode = 1", "mode"),
                ("input = \"yes\"", "input"),
                ("input = 1", "input"),
                ("freeze_after_s = 4", "freeze_after_s"),
                ("freeze_after_s = 301", "freeze_after_s"),
                ("freeze_after_s = \"30\"", "freeze_after_s"),
                ("freeze_after_s = 30.0", "freeze_after_s"),
                ("freeze_after_s = -1", "freeze_after_s"),
                ("auditor_role = \"Auditors\"", "auditor_role"),
                ("auditor_role = \"\"", "auditor_role"),
                ("auditor_role = 7", "auditor_role"),
                ("agent_rate = \"fast\"", "agent_rate"),
                ("agent_rate = true", "agent_rate"),
                ("audit_track = \"yes\"", "audit_track"),
                ("audit_track = 1", "audit_track"),
                ("checkpoints = \"no\"", "checkpoints"),
                ("colour = 1", "colour"),
            ] {
                let err = parse(&format!("[recording]\n{bad}")).unwrap_err();
                assert!(
                    err.contains("[recording]") && err.contains(key),
                    "{mode:?} {bad}: {err}"
                );
            }
            let err = parse("[recording]\nfreeze_after_s = 4").unwrap_err();
            assert!(err.contains("from 5 to 300"), "{err}");
        }
        // The dialer's parse takes the table too.
        let config = Config::load_targets(&{
            let path = dir.path().join("dialer.toml");
            std::fs::write(&path, "[recording]\nmode = \"fail_closed\"\n").unwrap();
            path
        })
        .unwrap();
        assert_eq!(config.recording.mode, RecordingMode::FailClosed);
    }

    #[test]
    fn validates_values() {
        for (from, to) in [
            ("\"dev-ssh\"", "\"Dev\""),
            ("\"dev-ssh\"", "\"-dev\""),
            ("\"dev-ssh\"", "\"\""),
            ("port = 2222", "port = 0"),
            ("port = 2222", "port = 70000"),
            ("\"dev\"", "\"\""),
            ("\"dev\"", "\"d ev\""),
            ("\"dev\"", "\"d\\tev\""),
            (PIN, "R5rP/6FhSz8C0UPf7ZfNM2/KxLPVSQBgzSlJvvO4kIg"),
            (PIN, "SHA256:short"),
            (PIN, "MD5:aa:bb"),
        ] {
            let text = target("").replacen(from, to, 1);
            assert!(Config::parse(&text, Path::new(".")).is_err(), "{to}");
        }
        let two = format!("{}{}", target(""), target(""));
        assert!(
            Config::parse(&two, Path::new(".")).is_err(),
            "duplicate names"
        );
        assert!(valid_name("a"));
        assert!(valid_name(&"a".repeat(63)));
        assert!(!valid_name(&"a".repeat(64)));
        assert!(valid_name("0-x-9"));
    }

    #[test]
    fn config_jobs_table() {
        let ttl = |text: &str| Config::parse(text, Path::new(".")).map(|c| c.jobs.ttl_s);
        assert_eq!(ttl(&target("")).unwrap(), 86_400, "the default");
        assert_eq!(ttl("").unwrap(), 86_400);
        assert_eq!(ttl("[jobs]\n").unwrap(), 86_400, "an empty table");
        assert_eq!(
            ttl(&format!("[jobs]\nttl_s = 2\n{}", target(""))).unwrap(),
            2
        );
        assert_eq!(ttl("[jobs]\nttl_s = 1\n").unwrap(), 1);
        assert_eq!(ttl("[jobs]\nttl_s = 2592000\n").unwrap(), 2_592_000);
        for bad in [
            "[jobs]\nttl_s = 0\n",
            "[jobs]\nttl_s = 2592001\n",
            "[jobs]\nttl_s = -1\n",
            "[jobs]\nttl_s = \"1\"\n",
            "[jobs]\nttl = 5\n",
            "jobs = 1\n",
        ] {
            let err = format!("{:#}", ttl(bad).expect_err(bad)).to_lowercase();
            assert!(err.contains("ttl") || err.contains("jobs"), "{bad}: {err}");
        }
    }

    #[test]
    fn config_mcp_clients() {
        // Both modes take the table, with the same checks: an operator fits a login-mode
        // server's waits to its MCP hosts as --dev does.
        for mode in [Mode::Dev, Mode::Login] {
            mcp_clients_in(mode);
        }
        // --dev's beside its targets.
        let two = "[[mcp.client]]\nname = \"a\"\nmax_wait_ms = 4000\n";
        assert_eq!(
            Config::parse(&format!("{two}{}", target("")), Path::new("."))
                .unwrap()
                .mcp_clients
                .len(),
            1
        );
    }

    fn mcp_clients_in(mode: Mode) {
        let clients = |text: &str| {
            Config::parse_mode(text, Path::new("."), mode)
                .map(|c| c.mcp_clients)
                .with_context(|| format!("{mode:?}"))
        };
        assert_eq!(clients("").unwrap(), [], "absent");
        assert_eq!(clients("[mcp]\n").unwrap(), [], "empty");
        let two = "[[mcp.client]]\nname = \"openai-mcp\"\nmax_wait_ms = 4000\n\n\
                   [[mcp.client]]\nname = \"Cursor 1.0 ü\"\nmax_wait_ms = 1000\n";
        assert_eq!(
            clients(two).unwrap(),
            [
                McpClient {
                    name: "openai-mcp".into(),
                    max_wait_ms: 4000
                },
                McpClient {
                    name: "Cursor 1.0 ü".into(),
                    max_wait_ms: 1000
                }
            ]
        );
        let long = "n".repeat(128);
        assert_eq!(
            clients(&format!(
                "[[mcp.client]]\nname = \"{long}\"\nmax_wait_ms = 25000\n"
            ))
            .unwrap()[0]
                .max_wait_ms,
            25_000
        );
        let client =
            |name: &str, ms: &str| format!("[[mcp.client]]\nname = {name}\nmax_wait_ms = {ms}\n");
        for (bad, key) in [
            ("[mcp]\nbogus = 1\n".to_owned(), "bogus"),
            (format!("{}extra = 1\n", client("\"a\"", "4000")), "extra"),
            ("[[mcp.client]]\nmax_wait_ms = 4000\n".to_owned(), "name"),
            ("[[mcp.client]]\nname = \"a\"\n".to_owned(), "max_wait_ms"),
            (client("\"a\"", "999"), "max_wait_ms"),
            (client("\"a\"", "25001"), "max_wait_ms"),
            (client("\"a\"", "\"4000\""), "max_wait_ms"),
            (client("\"a\"", "4000.5"), "max_wait_ms"),
            (client("\"\"", "4000"), "name"),
            (client(&format!("\"{long}n\""), "4000"), "name"),
            (client("\"a\\tb\"", "4000"), "name"),
            (client("5", "4000"), "name"),
            (
                format!("{}{}", client("\"a\"", "4000"), client("\"a\"", "2000")),
                "name",
            ),
        ] {
            let err = format!("{:#}", clients(&bad).expect_err(&bad));
            assert!(err.contains(key), "{mode:?}: {bad}: {err}");
        }
    }

    #[test]
    fn config_max_sessions() {
        let max = |extra: &str| {
            Config::parse(&target(extra), Path::new(".")).map(|c| c.targets[0].max_sessions)
        };
        assert_eq!(max("").unwrap(), 10, "the default");
        assert_eq!(max("max_sessions = 2\n").unwrap(), 2);
        assert_eq!(max("max_sessions = 256\n").unwrap(), 256);
        for bad in ["1", "257", "\"10\"", "-1", "0", "2.5", "70000"] {
            let err = max(&format!("max_sessions = {bad}\n")).expect_err(bad);
            let err = format!("{err:#}");
            assert!(err.contains("max_sessions"), "{bad}: {err}");
        }
    }

    #[test]
    fn config_targets_skip_secrets() {
        // The dialer's parse holds no secret: a target's password_ref is only a name, and
        // [secrets] is no table there either: refused before anything is read.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("salsa.toml");
        let text = target("password_ref = \"dev-password\"\n");
        std::fs::write(&path, &text).unwrap();
        let config = Config::load_targets(&path).unwrap();
        assert_eq!(config.targets.len(), 1);
        assert_eq!(config.targets[0].name, "dev-ssh");
        assert_eq!(
            config.targets[0].password_ref.as_deref(),
            Some("dev-password")
        );
        std::fs::write(
            &path,
            format!("[secrets]\ndev_file = \"no-such-secrets.toml\"\n{text}"),
        )
        .unwrap();
        let err = format!("{:#}", Config::load_targets(&path).unwrap_err());
        assert!(err.contains("unknown field `secrets`"), "{err}");
        // Its other checks still apply.
        std::fs::write(&path, text.replace("port = 2222", "port = 0")).unwrap();
        assert!(Config::load_targets(&path).is_err());
    }

    #[test]
    fn config_sudo_and_secrets() {
        // sudo_path: the default, an absolute path, and refusals that name the key.
        let sudo = |extra: &str| {
            Config::parse(&target(extra), Path::new(".")).map(|c| c.targets[0].sudo_path.clone())
        };
        assert_eq!(sudo("").unwrap(), "/usr/bin/sudo");
        assert_eq!(
            sudo("sudo_path = \"/run/wrappers/bin/sudo\"\n").unwrap(),
            "/run/wrappers/bin/sudo"
        );
        let long = format!("sudo_path = \"/{}\"\n", "s".repeat(4096));
        for bad in [
            "sudo_path = \"sudo\"\n",
            "sudo_path = \"bin/sudo\"\n",
            "sudo_path = \"\"\n",
            "sudo_path = 1\n",
            "sudo_path = \"/usr/bin/su\\u0000do\"\n",
            &long,
        ] {
            let err = format!("{:#}", sudo(bad).expect_err(bad));
            assert!(err.contains("sudo_path"), "{bad}: {err}");
        }

        // There is no [secrets], a dev secret file's table: refused in both modes.
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let oidc_secret = dir.path().join("oidc-secret");
        std::fs::write(&oidc_secret, "s\n").unwrap();
        std::fs::set_permissions(&oidc_secret, std::fs::Permissions::from_mode(0o600)).unwrap();
        let oidc = "[oidc]\nissuer = \"https://127.0.0.1:5556/dex\"\nclient_id = \"salsa\"\n\
                    client_secret_file = \"oidc-secret\"\n";
        for (mode, base) in [(Mode::Dev, target("")), (Mode::Login, oidc.to_owned())] {
            let text = format!("[secrets]\ndev_file = \"dev-secrets.toml\"\n{base}");
            let err = format!(
                "{:#}",
                Config::parse_mode(&text, dir.path(), mode).unwrap_err()
            );
            assert!(err.contains("unknown field `secrets`"), "{mode:?}: {err}");
        }
        // No dev secret file is read, even one that is there.
        std::fs::write(
            dir.path().join("dev-secrets.toml"),
            "[[secret]]\nname = \"dev-sudo\"\ntargets = [\"dev-ssh\"]\nvalue = \"xyzzy-value\"\n",
        )
        .unwrap();
        let text = format!("[secrets]\ndev_file = \"dev-secrets.toml\"\n{}", target(""));
        let err = format!("{:#}", Config::parse(&text, dir.path()).unwrap_err());
        assert!(!err.contains("xyzzy"), "{err}");
    }

    #[test]
    fn secrets_stay_out_of_debug_output() {
        let config =
            Config::parse(&target("password_ref = \"dev-password\"\n"), Path::new(".")).unwrap();
        let secret = |name: &str| salsa_ipc::NamedSecret {
            name: name.into(),
            value: salsa_ipc::Secret::new(b"xyzzy-secret-value".to_vec()),
        };
        let named = vec![secret("dev-sudo"), secret("dev-password")];
        let open = salsa_ipc::ToAdapter::OpenExec {
            websocket: None,
            target: config.targets[0].ssh.clone(),
            job_ttl_s: 1,
            max_sessions: 10,
            sudo_path: config.targets[0].sudo_path.clone(),
            secrets: named.clone(),
            password: Some(secret("dev-password")),
            recording: None,
        };
        let terminal = salsa_ipc::ToAdapter::Open {
            websocket: None,
            target: config.targets[0].ssh.clone(),
            cols: 80,
            rows: 24,
            viewer_id: "v-1".into(),
            appearance: salsa_ipc::Appearance {
                theme: [0; 19],
                cell_px: [9, 18],
            },
            policy: TerminalPolicy::default(),
            password: Some(secret("dev-password")),
            prompt_timeout_s: 60,
            recording: Some(salsa_ipc::RecordingSetup {
                key: salsa_ipc::Secret::new(b"xyzzy-recording-data-key-32bytes".to_vec()),
                header_sha256: [7; 32],
                mode: RecordingMode::FailClosed,
                input: true,
                freeze_after_s: 30,
            }),
            watch: None,
        };
        let sudo = salsa_ipc::SudoJob {
            secret: Some(secret("dev-sudo")),
        };
        let answers = salsa_ipc::Answers(vec![
            salsa_ipc::Secret::new(b"xyzzy-314159".to_vec()),
            salsa_ipc::Secret::new(b"xyzzy-2468".to_vec()),
        ]);
        let answer = salsa_ipc::ToAdapter::AuthAnswer {
            round: 1,
            answers: answers.clone(),
        };
        let write = salsa_ipc::FsWrite {
            path: "/tmp/x".into(),
            if_match: salsa_ipc::IfMatch::Absent,
            change: salsa_ipc::FsChange::Content(b"xyzzy-content".to_vec()),
        };
        let edit = salsa_ipc::FsWrite {
            path: "/tmp/x".into(),
            if_match: salsa_ipc::IfMatch::Sha256([1; 32]),
            change: salsa_ipc::FsChange::Edit {
                old: "xyzzy-old".into(),
                new: "xyzzy-new".into(),
                replace_all: false,
            },
        };
        for debug in [
            format!("{config:?}"),
            format!("{config:#?}"),
            format!("{open:?}"),
            format!("{open:#?}"),
            format!("{terminal:?}"),
            format!("{sudo:?}"),
            format!("{answers:?}"),
            format!("{answer:?}"),
            format!("{answer:#?}"),
            format!("{named:?}"),
            format!("{:?}", named[0]),
            format!("{write:?}"),
            format!("{edit:?}"),
            format!("{:?}", salsa_ipc::FsRequest::Write(edit.clone())),
        ] {
            assert!(!debug.contains("xyzzy"), "{debug}");
        }
        assert!(format!("{named:?}").contains("dev-sudo"), "names do show");
        assert!(format!("{sudo:?}").contains("dev-sudo"), "names do show");
        assert!(
            format!("{answer:?}").contains("2 answers"),
            "counts do show"
        );
        assert!(
            format!("{config:?}").contains("dev-password"),
            "refs do show"
        );
    }

    fn policy_of(text: &str) -> Result<Vec<TerminalPolicy>> {
        Ok(Config::parse(text, Path::new("."))?
            .targets
            .into_iter()
            .map(|t| t.terminal)
            .collect())
    }

    #[test]
    fn config_terminal_policy() {
        let https = |extra: &[&str]| -> Vec<String> {
            ["http", "https"]
                .iter()
                .chain(extra)
                .map(|s| (*s).to_owned())
                .collect()
        };
        // No [terminal] anywhere: deny, http and https.
        assert_eq!(policy_of(&target("")).unwrap(), [TerminalPolicy::default()]);
        assert_eq!(
            TerminalPolicy::default(),
            TerminalPolicy {
                clipboard_write: false,
                hyperlink_schemes: https(&[])
            }
        );

        // A global [terminal] applies to every target.
        let global = "[terminal]\nosc52 = \"allow-write\"\nosc8_schemes = [\"https\", \"ssh\"]\n";
        let two = format!(
            "{global}{}{}",
            target(""),
            target("").replace("dev-ssh", "other")
        );
        let policies = policy_of(&two).unwrap();
        assert_eq!(policies.len(), 2);
        for p in &policies {
            assert!(p.clipboard_write);
            assert_eq!(p.hyperlink_schemes, ["https", "ssh"]);
        }
        // An explicit "deny" is the default too.
        let deny = format!("[terminal]\nosc52 = \"deny\"\n{}", target(""));
        assert!(!policy_of(&deny).unwrap()[0].clipboard_write);

        // [target.terminal] overrides key by key: osc52 here, the schemes from [terminal].
        let one = format!(
            "{global}{}[target.terminal]\nosc52 = \"deny\"\n{}",
            target(""),
            target("").replace("dev-ssh", "other")
        );
        let policies = policy_of(&one).unwrap();
        assert_eq!(
            policies[0],
            TerminalPolicy {
                clipboard_write: false,
                hyperlink_schemes: vec!["https".into(), "ssh".into()],
            }
        );
        assert!(
            policies[1].clipboard_write,
            "the other target keeps [terminal]"
        );
        // …and the schemes, with osc52 from the defaults.
        let schemes = format!(
            "{}[target.terminal]\nosc8_schemes = [\"mailto\", \"git+ssh\", \"x.y-z\"]\n",
            target("")
        );
        assert_eq!(
            policy_of(&schemes).unwrap()[0],
            TerminalPolicy {
                clipboard_write: false,
                hyperlink_schemes: vec!["mailto".into(), "git+ssh".into(), "x.y-z".into()],
            }
        );
        // An empty list allows no links at all.
        let none = format!("{}[target.terminal]\nosc8_schemes = []\n", target(""));
        assert!(policy_of(&none).unwrap()[0].hyperlink_schemes.is_empty());
        let sixteen: Vec<String> = (0..16).map(|i| format!("\"s{i}\"")).collect();
        let max = format!(
            "[terminal]\nosc8_schemes = [{}]\n{}",
            sixteen.join(","),
            target("")
        );
        assert_eq!(policy_of(&max).unwrap()[0].hyperlink_schemes.len(), 16);

        // Every validation error, in [terminal] and in [target.terminal].
        let seventeen: Vec<String> = (0..17).map(|i| format!("\"s{i}\"")).collect();
        let long = format!("\"a{}\"", "b".repeat(32));
        let bad_tables = [
            ("osc52 = \"allow\"", "osc52"),
            ("osc52 = \"allow-read\"", "osc52"),
            ("osc52 = true", "osc52"),
            ("clipboard = \"deny\"", "clipboard"),
            ("osc8_schemes = \"https\"", "osc8_schemes"),
            (
                &format!("osc8_schemes = [{}]", seventeen.join(",")),
                "at most 16",
            ),
            ("osc8_schemes = [\"HTTPS\"]", "HTTPS"),
            ("osc8_schemes = [\"\"]", "osc8_schemes"),
            ("osc8_schemes = [\"1http\"]", "1http"),
            ("osc8_schemes = [\"ht tp\"]", "ht tp"),
            ("osc8_schemes = [\"http:\"]", "http:"),
            (&format!("osc8_schemes = [{long}]"), "abbb"),
            ("osc8_schemes = [\"javascript\"]", "javascript"),
            ("osc8_schemes = [\"https\", \"vbscript\"]", "vbscript"),
            ("osc8_schemes = [\"data\"]", "data"),
            ("osc8_schemes = [\"file\"]", "file"),
            ("osc8_schemes = [\"blob\"]", "blob"),
        ];
        for (body, mention) in bad_tables {
            for text in [
                format!("[terminal]\n{body}\n{}", target("")),
                format!("{}[target.terminal]\n{body}\n", target("")),
            ] {
                let err = Config::parse(&text, Path::new("."))
                    .map(|_| ())
                    .expect_err(&text);
                let err = format!("{err:#}");
                assert!(err.contains(mention), "{text}: {err}");
            }
        }
        // A 32-character scheme is the longest allowed.
        let ok = format!(
            "[terminal]\nosc8_schemes = [\"a{}\"]\n{}",
            "b".repeat(31),
            target("")
        );
        assert!(policy_of(&ok).is_ok());
        // [terminal] is a table, once; so is [target.terminal].
        assert!(Config::parse(&format!("terminal = 1\n{}", target("")), Path::new(".")).is_err());
        let twice = format!(
            "{}[target.terminal]\nosc52 = \"deny\"\n[target.terminal]\n",
            target("")
        );
        assert!(Config::parse(&twice, Path::new(".")).is_err());
    }

    #[test]
    fn config_login_mode_tables() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let secret = dir.path().join("oidc-secret");
        std::fs::write(&secret, "the-client-secret\nignored\n").unwrap();
        std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o600)).unwrap();
        let oidc = "[oidc]\nissuer = \"https://127.0.0.1:5556/dex\"\nclient_id = \"salsa\"\n\
                    client_secret_file = \"oidc-secret\"\n";
        let login = |text: &str| Config::parse_mode(text, dir.path(), Mode::Login);
        let err = |r: Result<Config>| format!("{:#}", r.expect_err("an error"));

        // Login mode: [oidc] is optional, and --dev's tables are refused,
        // each by name.
        let config = login(oidc).unwrap();
        let settings = &config.oidc.as_ref().unwrap().0;
        assert_eq!(settings.issuer, "https://127.0.0.1:5556/dex");
        assert_eq!(settings.client_id, "salsa");
        assert_eq!(settings.client_secret.expose(), b"the-client-secret");
        assert_eq!(settings.scopes, ["openid", "email", "profile"]);
        assert!(settings.extra_roots.is_empty());
        assert_eq!(config.session_ttl_s, 43_200);
        assert!(!config.allow_loopback);
        assert!(config.targets.is_empty());
        assert!(!format!("{config:?}").contains("the-client-secret"));
        assert_eq!(
            config.admin_roles,
            ["admin"],
            "[admin]'s default in login mode"
        );
        let none = login("").unwrap();
        assert!(none.oidc.is_none());
        assert_eq!(none.admin_roles, ["admin"]);
        assert_eq!(none, Config::login_without_file());
        let partial = login("[login]\nsession_ttl_s = 600\n[admin]\nroles = [\"boss\"]\n").unwrap();
        assert_eq!(
            (
                partial.oidc.is_none(),
                partial.session_ttl_s,
                partial.admin_roles
            ),
            (true, 600, vec!["boss".to_owned()])
        );
        // Invisible monitoring: `[admin] unlisted_watch`, off unless it says true, and alone
        // leaves `roles` its default.
        assert!(!none.unlisted_watch && !partial.unlisted_watch);
        let unlisted = login("[admin]\nunlisted_watch = true\n").unwrap();
        assert!(unlisted.unlisted_watch && unlisted.step_up);
        assert_eq!(unlisted.admin_roles, ["admin"]);
        assert!(
            err(login("[admin]\nunlisted_watch = 1\n"))
                .contains("unlisted_watch must be true or false")
        );
        assert!(
            Config::parse("", dir.path())
                .unwrap()
                .admin_roles
                .is_empty()
        );
        // Admin roles: `[admin] sysadmin_roles`, none unless it lists them, and alone leaves
        // `roles` its default. A role is one kind of admin.
        assert!(none.sysadmin_roles.is_empty() && partial.sysadmin_roles.is_empty());
        let sysadmins = login("[admin]\nsysadmin_roles = [\"ops\", \"it\"]\n").unwrap();
        assert_eq!(sysadmins.sysadmin_roles, ["ops", "it"]);
        assert_eq!(sysadmins.admin_roles, ["admin"]);
        // Approver role: `[admin] approver_roles`, none unless it lists them.
        assert!(sysadmins.approver_roles.is_empty());
        let approvers = login("[admin]\napprover_roles = [\"approve\"]\n").unwrap();
        assert_eq!(
            (approvers.approver_roles, approvers.admin_roles),
            (vec!["approve".to_owned()], vec!["admin".to_owned()])
        );
        for (text, why) in [
            (
                "sysadmin_roles = \"ops\"",
                "sysadmin_roles must be a list of role names",
            ),
            (
                "sysadmin_roles = []",
                "sysadmin_roles lists 0 roles; it must list 1 to 16",
            ),
            ("sysadmin_roles = [\"Ops\"]", "[admin] sysadmin_roles"),
            (
                "sysadmin_roles = [\"ops\", \"ops\"]",
                "sysadmin_roles lists \"ops\" twice",
            ),
            (
                "sysadmin_roles = [\"admin\"]",
                "which [admin] roles lists too: a role makes an admin or a sysadmin, not both",
            ),
            (
                "roles = [\"boss\"]\nsysadmin_roles = [\"ops\", \"boss\"]",
                "which [admin] roles lists too",
            ),
            (
                "sysadmin_roles = [\"auditor\"]",
                "which is [recording] auditor_role: a role makes a sysadmin or an auditor",
            ),
            (
                "roles = [\"admin\", \"auditor\"]",
                "[admin] roles lists \"auditor\", which is [recording] auditor_role: a role \
                 makes an admin or an auditor, not both",
            ),
            (
                "roles = [\"admin\", \"audit\"]\n[recording]\nauditor_role = \"audit\"",
                "[admin] roles lists \"audit\", which is [recording] auditor_role",
            ),
            (
                "auditors = [\"x\"]",
                "it takes roles, sysadmin_roles, approver_roles, step_up and unlisted_watch",
            ),
            (
                "approver_roles = []",
                "approver_roles lists 0 roles; it must list 1 to 16",
            ),
            (
                "approver_roles = [\"approve\", \"approve\"]",
                "approver_roles lists \"approve\" twice",
            ),
            (
                "approver_roles = [\"admin\"]",
                "[admin] approver_roles lists \"admin\", and [admin] roles lists it too: a role \
                 makes an admin (who is an approver already) or an approver, not both",
            ),
            (
                "sysadmin_roles = [\"ops\"]\napprover_roles = [\"approve\", \"ops\"]",
                "and [admin] sysadmin_roles lists it too: a role makes a sysadmin or an approver",
            ),
            (
                "approver_roles = [\"auditor\"]",
                "and it is [recording] auditor_role: a role makes an auditor or an approver",
            ),
        ] {
            let e = err(login(&format!("[admin]\n{text}\n")));
            assert!(e.contains(why), "{text}: {e}");
        }
        for (table, name) in [
            ("[terminal]\nosc52 = \"deny\"\n", "[terminal] needs --dev"),
            ("[jobs]\nttl_s = 60\n", "[jobs] needs --dev"),
        ] {
            assert_eq!(err(login(table)), name, "without [oidc]");
        }
        assert!(err(login(&format!("{oidc}{}", target("")))).contains("salsa target add"));
        for (table, name) in [
            ("[terminal]\nosc52 = \"deny\"\n", "[terminal] needs --dev"),
            ("[jobs]\nttl_s = 60\n", "[jobs] needs --dev"),
        ] {
            assert_eq!(err(login(&format!("{oidc}{table}"))), name);
        }
        let refused = err(login(&format!("{oidc}[secrets]\ndev_file = \"s.toml\"\n")));
        assert!(refused.contains("unknown field `secrets`"), "{refused}");
        // --dev refuses [oidc] and [login].
        for table in [oidc, "[login]\nsession_ttl_s = 600\n"] {
            let e = err(Config::parse(table, dir.path()));
            assert_eq!(e, "--dev serves without sign-in: remove [oidc] and [login]");
        }

        // [oidc]'s values.
        let with = |from: &str, to: &str| login(&oidc.replace(from, to));
        assert!(err(with("https://127", "http://127")).contains("issuer"));
        assert!(err(with("\"https://127.0.0.1:5556/dex\"", "\"dex\"")).contains("issuer"));
        assert!(err(with("\"salsa\"", "\"\"")).contains("client_id"));
        assert!(err(with("\"salsa\"", "\"sal sa\"")).contains("client_id"));
        assert!(err(with("oidc-secret", "missing-secret")).contains("missing-secret"));
        assert!(err(login(&format!("{oidc}scopes = [\"email\"]\n"))).contains("scopes"));
        assert_eq!(
            login(&format!("{oidc}scopes = [\"openid\"]\n"))
                .unwrap()
                .oidc
                .unwrap()
                .0
                .scopes,
            ["openid"]
        );
        assert!(err(login(&format!("{oidc}color = 1\n"))).contains("color"));
        assert!(err(login("[oidc]\nissuer = \"https://x\"\n")).contains("client_id"));
        // The secret file: no group or other bits, and a first line of 1 to 1024 bytes.
        for mode in [0o640, 0o604, 0o660] {
            std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(mode)).unwrap();
            let e = err(login(oidc));
            assert!(
                e.contains(&secret.display().to_string()) && e.contains("chmod 600"),
                "{e}"
            );
        }
        std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o400)).unwrap();
        assert!(login(oidc).is_ok());
        std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o600)).unwrap();
        for bad in ["\nsecond-line\n", "", "nul\0here\n", &"s".repeat(1025)] {
            std::fs::write(&secret, bad).unwrap();
            let e = err(login(oidc));
            assert!(e.contains(&secret.display().to_string()), "{e}");
            assert!(!e.contains("second-line") && !e.contains("here"), "{e}");
        }
        std::fs::write(&secret, "s".repeat(1024)).unwrap();
        assert_eq!(
            login(oidc)
                .unwrap()
                .oidc
                .unwrap()
                .0
                .client_secret
                .expose()
                .len(),
            1024
        );
        // The CA file: PEM certificates, named in errors.
        let ca = dir.path().join("idp-ca.pem");
        let with_ca = format!("{oidc}ca_file = \"idp-ca.pem\"\n");
        assert!(err(login(&with_ca)).contains(&ca.display().to_string()));
        std::fs::write(&ca, "not a certificate\n").unwrap();
        assert!(err(login(&with_ca)).contains(&ca.display().to_string()));
        let cert = rcgen::generate_simple_self_signed(vec!["idp.example".into()]).unwrap();
        std::fs::write(&ca, cert.cert.pem()).unwrap();
        assert_eq!(
            login(&with_ca).unwrap().oidc.unwrap().0.extra_roots.len(),
            1
        );

        // [login]'s range.
        let ttl = |v: &str| login(&format!("{oidc}[login]\nsession_ttl_s = {v}\n"));
        assert_eq!(ttl("300").unwrap().session_ttl_s, 300);
        assert_eq!(ttl("604800").unwrap().session_ttl_s, 604_800);
        for bad in ["299", "604801", "-1", "\"600\"", "600.5"] {
            assert!(err(ttl(bad)).contains("session_ttl_s"), "{bad}");
        }
        assert!(err(login(&format!("{oidc}[login]\nidle_s = 1\n"))).contains("idle_s"));
        assert_eq!(
            login(&format!("{oidc}[login]\n")).unwrap().session_ttl_s,
            43_200
        );

        // [dialer], in both modes; it has no effect in --dev.
        let dialer = "[dialer]\nallow_loopback = true\n";
        assert!(login(&format!("{oidc}{dialer}")).unwrap().allow_loopback);
        assert!(
            Config::parse(&format!("{dialer}{}", target("")), dir.path())
                .unwrap()
                .allow_loopback
        );
        assert!(
            !Config::parse("[dialer]\n", dir.path())
                .unwrap()
                .allow_loopback
        );
        assert!(err(login(&format!("{oidc}[dialer]\nallow = true\n"))).contains("allow"));
        assert!(
            err(login(&format!("{oidc}[dialer]\nallow_loopback = 1\n"))).contains("allow_loopback")
        );

        // The dialer's loader reads [dialer], and neither [oidc]'s files nor the mode's rules.
        let path = dir.path().join("salsa.toml");
        std::fs::write(
            &path,
            format!("{}{dialer}", oidc.replace("oidc-secret", "no-such-secret")),
        )
        .unwrap();
        let config = Config::load_targets(&path).unwrap();
        assert!(config.allow_loopback && config.oidc.is_none());
        let e = format!("{:#}", Config::load_mode(&path, Mode::Login).unwrap_err());
        assert!(e.contains("no-such-secret"), "{e}");
    }

    #[test]
    fn config_tls_table() {
        let dir = tempfile::tempdir().unwrap();
        let secret = dir.path().join("oidc-secret");
        std::fs::write(&secret, "s\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o600)).unwrap();
        let oidc = "[oidc]\nissuer = \"https://127.0.0.1:5556/dex\"\nclient_id = \"salsa\"\n\
                    client_secret_file = \"oidc-secret\"\n";
        let tls = "[tls]\ncert_file = \"certs/salsa.crt\"\nkey_file = \"/etc/salsa/salsa.key\"\n";
        let want = Some(TlsFiles {
            cert_file: dir.path().join("certs/salsa.crt"),
            key_file: PathBuf::from("/etc/salsa/salsa.key"),
        });
        let err = |r: Result<Config>| format!("{:#}", r.expect_err("an error"));

        // Both modes take it; relative paths are relative to the config file. Without it, none.
        let login = |text: &str| Config::parse_mode(text, dir.path(), Mode::Login);
        let dev = |text: &str| Config::parse_mode(text, dir.path(), Mode::Dev);
        assert_eq!(login(&format!("{oidc}{tls}")).unwrap().tls, want);
        assert_eq!(dev(tls).unwrap().tls, want);
        assert_eq!(login(oidc).unwrap().tls, None);
        assert_eq!(dev("").unwrap().tls, None);

        // Both keys, or neither; unknown keys are errors.
        for half in [
            "[tls]\ncert_file = \"a.pem\"\n",
            "[tls]\nkey_file = \"a.pem\"\n",
            "[tls]\n",
        ] {
            assert_eq!(
                err(dev(half)),
                "[tls] needs both cert_file and key_file",
                "{half}"
            );
            assert!(err(login(&format!("{oidc}{half}"))).contains("[tls] needs both"));
        }
        assert!(err(dev(&format!("{tls}ca_file = \"ca.pem\"\n"))).contains("ca_file"));
        assert!(err(dev("[tls]\ncert_file = 1\nkey_file = \"k\"\n")).contains("cert_file"));

        // The parse reads neither file: they don't exist. Nor does the dialer's loader, which
        // keeps them.
        let path = dir.path().join("salsa.toml");
        std::fs::write(&path, format!("{oidc}{tls}")).unwrap();
        assert_eq!(Config::load_mode(&path, Mode::Login).unwrap().tls, want);
        assert_eq!(Config::load_targets(&path).unwrap().tls, want);
    }

    /// `[store] path` (relative to the config file), and `[node]` checked: a name
    /// and an address as the rules say, and `--dev`'s stand-ins for another machine and a wrong
    /// clock refused in login mode, where they would pass a node off as another machine's.
    #[test]
    fn store_path_and_node_are_checked_and_the_dev_keys_need_dev() {
        let dir = tempfile::tempdir().unwrap();
        let dev = |text: &str| Config::parse_mode(text, dir.path(), Mode::Dev);
        let login = |text: &str| Config::parse_mode(text, dir.path(), Mode::Login);
        let err = |r: Result<Config>| format!("{:#}", r.expect_err("an error"));
        let none = dev("").unwrap();
        assert_eq!(
            (none.store, none.node),
            (StoreSettings::default(), NodeSettings::default())
        );
        let c = dev("[store]\npath = \"shared/instance.db\"\n\n[node]\nname = \"n-2\"\n\
                     address = \"10.0.0.5:9443\"\ndev_machine = \"other\"\ndev_clock_offset_s = -7\n\
                     dev_lost_after_s = 4\n")
        .unwrap();
        assert_eq!(
            c.store.location,
            Some(Location::File(dir.path().join("shared/instance.db")))
        );
        assert_eq!(
            c.node,
            NodeSettings {
                name: Some("n-2".into()),
                address: Some("10.0.0.5:9443".into()),
                url: None,
                dev_machine: Some("other".into()),
                dev_clock_offset_ms: -7000,
                dev_lost_after: Some(std::time::Duration::from_secs(4)),
            }
        );
        assert_eq!(c.node.lost_after().as_secs(), 4);
        assert_eq!(
            NodeSettings::default().lost_after(),
            salsa_control::nodes::GONE_AFTER
        );
        for bad in [2, 16] {
            let e = err(dev(&format!("[node]\ndev_lost_after_s = {bad}\n")));
            assert!(e.contains("from 3 to 15"), "{bad}: {e}");
        }
        for bad in ["", "-a", "A", "a_b", "a.b", &"a".repeat(64)] {
            let e = err(dev(&format!("[node]\nname = {bad:?}\n")));
            assert!(e.contains(NODE_NAME_RULE), "{bad:?}: {e}");
        }
        for bad in [
            "host",
            ":8443",
            "host:0",
            "host:70000",
            "a b:1",
            &format!("{}:1", "h".repeat(300)),
        ] {
            let e = err(dev(&format!("[node]\naddress = {bad:?}\n")));
            assert!(e.contains("must be HOST:PORT"), "{bad:?}: {e}");
        }
        // A node's own URL, as its origin.
        for (given, want) in [
            (
                "https://N2.Salsa.example.com",
                "https://n2.salsa.example.com",
            ),
            (
                "https://n2.salsa.example.com:443/",
                "https://n2.salsa.example.com",
            ),
            ("https://127.0.0.1:8483", "https://127.0.0.1:8483"),
        ] {
            let c = dev(&format!("[node]\nurl = {given:?}\n")).unwrap();
            assert_eq!(c.node.url.as_deref(), Some(want), "{given}");
        }
        for bad in [
            "n2.salsa.example.com",
            "http://n2.salsa.example.com",
            "wss://n2.salsa.example.com",
            "https://n2.salsa.example.com/app",
            "https://n2.salsa.example.com/?a=1",
            "https://u@n2.salsa.example.com",
            "https://",
        ] {
            let e = err(dev(&format!("[node]\nurl = {bad:?}\n")));
            assert!(e.contains("must be https://HOST"), "{bad:?}: {e}");
        }
        assert!(err(dev("[node]\ndev_clock_offset_s = 86401\n")).contains("-86400 to 86400"));
        assert!(err(dev("[node]\ndev_machine = \"\"\n")).contains("1 to 64"));
        assert!(err(dev("[node]\nport = 1\n")).contains("port"));
        // Login mode: name and address, never the dev keys.
        let c = login("[node]\nname = \"a\"\naddress = \"salsa-a.internal:8443\"\n").unwrap();
        assert_eq!(c.node.name.as_deref(), Some("a"));
        for key in [
            "dev_machine = \"other\"",
            "dev_clock_offset_s = 7",
            "dev_lost_after_s = 4",
        ] {
            let e = err(login(&format!("[node]\n{key}\n")));
            assert!(e.contains("needs --dev"), "{key}: {e}");
        }
    }

    /// `[store] url` with its `password_file` (relative to the config file)
    /// and `connections`; a password in the URL, both stores, a key that goes only with the URL,
    /// a URL this client can't read and an empty password file are each refused with the reason.
    #[test]
    fn store_url_takes_a_password_file_and_connections() {
        let dir = tempfile::tempdir().unwrap();
        let dev = |text: &str| Config::parse_mode(text, dir.path(), Mode::Dev);
        let err = |r: Result<Config>| format!("{:#}", r.expect_err("an error"));
        std::fs::write(dir.path().join("pw"), "s3cret\n").unwrap();
        let c = dev("[store]\nurl = \"postgres://salsa@db.example/salsa\"\n\
                     password_file = \"pw\"\nconnections = 4\n")
        .unwrap();
        let want = Location::postgres(
            "postgres://salsa@db.example/salsa",
            Some(&dir.path().join("pw")),
            None,
        )
        .unwrap();
        assert_eq!(c.store.location, Some(want.clone()));
        assert_eq!(c.store.connections, 4);
        // The password is read, and its Debug never shows it.
        assert!(!format!("{want:?}").contains("s3cret"), "{want:?}");
        assert!(!format!("{c:?}").contains("s3cret"));
        let plain = dev("[store]\nurl = \"postgres://salsa@%2Frun%2Fpg/salsa\"\n").unwrap();
        assert_eq!(plain.store.connections, STORE_CONNECTIONS);
        // The file's load agrees with the whole config's.
        let file = dir.path().join("salsa.toml");
        std::fs::write(
            &file,
            "[store]\nurl = \"postgres://salsa@db.example/salsa\"\npassword_file = \"pw\"\n",
        )
        .unwrap();
        assert_eq!(load_store(&file).unwrap().location, Some(want));
        for (bad, says) in [
            ("url = \"postgres://salsa:pw@db/salsa\"", "holds a password"),
            ("url = \"postgres://u@db/s\"\npath = \"x.db\"", "both path"),
            ("path = \"x.db\"\nconnections = 3", "go with url"),
            ("password_file = \"pw\"", "go with url"),
            ("url = \"postgres://u@db/s\"\nconnections = 0", "1 to 64"),
            ("url = \"postgres://u@db/s\"\nconnections = 65", "1 to 64"),
            ("url = \"mysql://u@db/s\"", "[store] url"),
            (
                "url = \"postgres://u@db/s?sslmode=require\"",
                "sslmode=require, which needs [store] ca_file",
            ),
            ("path = \"x.db\"\nca_file = \"ca.pem\"", "go with url"),
            (
                "url = \"postgres://u@db/s\"\nca_file = \"none.pem\"",
                "[store] ca_file",
            ),
            (
                "url = \"postgres://u@db/s\"\npassword_file = \"none\"",
                "password_file",
            ),
        ] {
            let e = err(dev(&format!("[store]\n{bad}\n")));
            assert!(e.contains(says), "{bad}: {e}");
            assert!(!e.contains(":pw@"), "{bad}: {e}");
        }
        std::fs::write(dir.path().join("empty"), "\n").unwrap();
        let e = err(dev(
            "[store]\nurl = \"postgres://u@db/s\"\npassword_file = \"empty\"\n",
        ));
        assert!(e.contains("is empty"), "{e}");
    }

    /// `[store] ca_file`, relative to the config file, read when the config
    /// is (before the sandbox): the store is then TLS, verified against it.
    #[test]
    fn store_ca_file_makes_the_store_tls() {
        let dir = tempfile::tempdir().unwrap();
        let key = rcgen::KeyPair::generate().unwrap();
        let mut params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let ca = dir.path().join("ca.pem");
        std::fs::write(&ca, params.self_signed(&key).unwrap().pem()).unwrap();
        let url = "postgres://salsa@db.example/salsa?sslmode=verify-full";
        let c = Config::parse_mode(
            &format!("[store]\nurl = \"{url}\"\nca_file = \"ca.pem\"\n"),
            dir.path(),
            Mode::Dev,
        )
        .unwrap();
        assert_eq!(
            c.store.location,
            Some(Location::postgres(url, None, Some(&ca)).unwrap())
        );
        // Read now: emptied later, the file is refused anew, and this config keeps what it read.
        let held = c.store.location.unwrap();
        std::fs::write(&ca, "").unwrap();
        let e = format!(
            "{:#}",
            Location::postgres(url, None, Some(&ca)).unwrap_err()
        );
        assert!(e.contains("holds no PEM certificate"), "{e}");
        assert!(format!("{held:?}").contains("ca.pem"), "{held:?}");
    }

    /// `[notify] push_services`, origins alone, in both modes and the dialer's.
    #[test]
    fn notify_push_services_are_origins() {
        let dir = tempfile::tempdir().unwrap();
        let dev = |text: &str| Config::parse_mode(text, dir.path(), Mode::Dev);
        let err = |r: Result<Config>| format!("{:#}", r.expect_err("an error"));
        assert!(dev("").unwrap().push_services.is_empty());
        let c = dev("[notify]\npush_services = [\"http://127.0.0.1:4555\", \"https://Push.Example.test/\", \"http://[::1]:9\"]\n")
            .unwrap();
        assert_eq!(
            c.push_services,
            [
                PushService {
                    tls: false,
                    host: "127.0.0.1".into(),
                    port: 4555
                },
                PushService {
                    tls: true,
                    host: "push.example.test".into(),
                    port: 443
                },
                PushService {
                    tls: false,
                    host: "::1".into(),
                    port: 9
                },
            ]
        );
        for bad in [
            "ftp://x.test",
            "https://x.test/path",
            "https://u@x.test",
            "https://x.test?q",
            "x.test",
        ] {
            let e = err(dev(&format!("[notify]\npush_services = [{bad:?}]\n")));
            assert!(e.contains("each must be an origin"), "{bad}: {e}");
        }
        assert!(
            err(dev(
                "[notify]\npush_services = [\"http://a.test\", \"http://a.test:80\"]\n"
            ))
            .contains("twice")
        );
        assert!(
            err(dev("[notify]\npush_services = \"http://a.test\"\n")).contains("must be a list")
        );
        assert!(err(dev("[notify]\nother = 1\n")).contains("no key \"other\""));
        let path = dir.path().join("salsa.toml");
        std::fs::write(
            &path,
            "[notify]\npush_services = [\"http://127.0.0.1:4555\"]\n",
        )
        .unwrap();
        assert_eq!(Config::load_targets(&path).unwrap().push_services.len(), 1);
    }

    /// `[x_displays]`, `TARGET = ":N"`, in both modes
    /// and the dialer's.
    #[test]
    fn x_displays_name_a_target_s_display() {
        let dir = tempfile::tempdir().unwrap();
        let err = |r: Result<Config>| format!("{:#}", r.expect_err("an error"));
        for mode in [Mode::Dev, Mode::Login] {
            let parse = |text: &str| Config::parse_mode(text, dir.path(), mode);
            assert!(parse("").unwrap().x_displays.is_empty());
            let c = parse(
                "[x_displays]\ndesk = \":3\"\n\"yard-desk\" = \":65535\"\n\
                 lab = \"lab-ssh:1\"\nwin = \"win-ssh:windows\"\n",
            )
            .unwrap();
            let here = |number| XDisplay {
                over: None,
                display: Display::X(number),
            };
            let over = XDisplay {
                over: Some("lab-ssh".into()),
                display: Display::X(1),
            };
            let windows = XDisplay {
                over: Some("win-ssh".into()),
                display: Display::Windows,
            };
            assert_eq!(
                c.x_displays,
                [
                    ("desk".to_owned(), here(3)),
                    ("lab".to_owned(), over),
                    ("win".to_owned(), windows),
                    ("yard-desk".to_owned(), here(65535)),
                ]
                .into()
            );
            for bad in [
                "\"3\"",
                "\":\"",
                "\":-1\"",
                "\":65536\"",
                "\":3.0\"",
                "\"Host:3\"",
                "\"lab-ssh:\"",
                "\"lab ssh:3\"",
                "\"a:b:3\"",
                "\"-lab:3\"",
                "\":windows\"",
                "\"win-ssh:Windows\"",
                "\"win-ssh:windows:\"",
                "3",
            ] {
                let e = err(parse(&format!("[x_displays]\ndesk = {bad}\n")));
                assert!(
                    e.contains("it must be an X display on this machine"),
                    "{bad}: {e}"
                );
            }
            let many: String = (0..=MAX_X_DISPLAYS)
                .map(|i| format!("d{i} = \":{i}\"\n"))
                .collect();
            assert!(err(parse(&format!("[x_displays]\n{many}"))).contains("at most 256"));
        }
        let path = dir.path().join("salsa.toml");
        std::fs::write(&path, "[x_displays]\ndesk = \":3\"\n").unwrap();
        assert_eq!(Config::load_targets(&path).unwrap().x_displays.len(), 1);
    }

    /// A host is a name DNS can carry, so a
    /// 300-character one is refused, by `[smtp]` and the API alike, as a label over 63 is.
    #[test]
    fn a_mail_host_is_a_name_dns_can_carry() {
        let longest = format!(
            "{}.{}.{}.{}",
            "a".repeat(63),
            "b".repeat(63),
            "c".repeat(63),
            "d".repeat(61)
        );
        assert_eq!(longest.len(), 253);
        assert_eq!(mail_host(&longest).as_deref(), Some(longest.as_str()));
        assert_eq!(
            mail_host(&format!("{longest}.")).as_deref(),
            Some(format!("{longest}.").as_str())
        );
        assert_eq!(
            mail_host(&"x".repeat(63)).as_deref(),
            Some("x".repeat(63).as_str())
        );
        assert_eq!(
            mail_host("SMTP.Example.com").as_deref(),
            Some("smtp.example.com")
        );
        assert_eq!(mail_host("::1").as_deref(), Some("::1"));
        assert_eq!(mail_host("[::1]").as_deref(), Some("::1"));
        assert_eq!(mail_host("127.0.0.1").as_deref(), Some("127.0.0.1"));
        for bad in [
            "a".repeat(300),
            format!("{longest}e"),
            format!("x{longest}"),
            "x".repeat(64),
            format!("{}.example.com", "x".repeat(64)),
            "a..b".to_owned(),
            ".".to_owned(),
            String::new(),
            "a b".to_owned(),
        ] {
            assert_eq!(mail_host(&bad), None, "{bad:?}");
        }
        let dir = tempfile::tempdir().unwrap();
        let err = Config::parse_mode(
            &format!(
                "[smtp]\nhost = \"{}\"\nfrom = \"a@b.test\"\n",
                "a".repeat(300)
            ),
            dir.path(),
            Mode::Dev,
        )
        .expect_err("a 300-character host");
        assert!(
            format!("{err:#}").contains("at most 253 characters"),
            "{err:#}"
        );
    }

    /// `[telemetry]`, in both modes: an https base URL, its `v1/metrics`, and
    /// `interval_s` in range.
    #[test]
    fn storage_names_a_bucket_and_reads_its_secret() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let secret = dir.path().join("s3-secret");
        std::fs::write(&secret, "abc/DEF+123\n").unwrap();
        std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o600)).unwrap();
        let dev = |text: &str| Config::parse_mode(text, dir.path(), Mode::Dev);
        let err = |r: Result<Config>| format!("{:#}", r.expect_err("an error"));
        let table = |url: &str, retain: &str, prefix: &str| {
            format!(
                "[storage]\nbucket_url = \"{url}\"\nregion = \"us-east-2\"\n\
                 access_key_id = \"AKIAEXAMPLE\"\nsecret_access_key_file = \"s3-secret\"\n\
                 retain = \"{retain}\"\n{prefix}"
            )
        };
        assert!(dev("").unwrap().storage.is_none());
        let s = dev(&table("https://b.s3.us-east-2.amazonaws.com", "7y", ""))
            .unwrap()
            .storage
            .unwrap();
        assert_eq!(
            s.bucket_url.as_str(),
            "https://b.s3.us-east-2.amazonaws.com/"
        );
        assert_eq!((s.retain_s, s.prefix.as_str()), (7 * 365 * 86_400, ""));
        assert_eq!(s.secret.unwrap().expose(), b"abc/DEF+123");
        let s = Config::parse_mode(
            &table("https://minio.lan:9000/recs", "90d", "prefix = \"gw1/\"\n"),
            dir.path(),
            Mode::Login,
        )
        .unwrap()
        .storage
        .unwrap();
        assert_eq!(s.bucket_url.as_str(), "https://minio.lan:9000/recs/");
        assert_eq!((s.retain_s, s.prefix.as_str()), (90 * 86_400, "gw1/"));
        // The dialer's parse reads no secret.
        let s = Config::parse_with(&table("https://minio.lan/recs", "1m", ""), dir.path(), None)
            .unwrap()
            .storage
            .unwrap();
        assert!(s.secret.is_none());
        for bad in [
            "http://b.example",
            "https://u:p@b.example",
            "https://b.example/?q",
            "https://b.example/a%20b",
            "https://b.example//x",
        ] {
            let e = err(dev(&table(bad, "1d", "")));
            assert!(e.contains("[storage] bucket_url"), "{bad}: {e}");
        }
        for bad in ["", "1", "0m", "30s", "d", "101y", "1.5d", "-1d"] {
            let e = err(dev(&table("https://b.example", bad, "")));
            assert!(e.contains("[storage] retain is"), "{bad}: {e}");
        }
        for bad in ["/gw1/", "gw1", "a//b/", "a b/"] {
            let e = err(dev(&table(
                "https://b.example",
                "1d",
                &format!("prefix = \"{bad}\"\n"),
            )));
            assert!(e.contains("[storage] prefix"), "{bad}: {e}");
        }
        // A secret others may read is refused, naming the key.
        std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o644)).unwrap();
        let e = err(dev(&table("https://b.example", "1d", "")));
        assert!(e.contains("[storage] secret_access_key_file"), "{e}");
        // `salsa recording fetch` reads [storage] alone.
        std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o600)).unwrap();
        let file = dir.path().join("salsa.toml");
        std::fs::write(
            &file,
            format!(
                "[[target]]\nname = 1\n\n{}",
                table("https://b.example", "1d", "")
            ),
        )
        .unwrap();
        let s = load_storage(&file).unwrap().unwrap();
        assert!(s.secret.is_some());
    }

    /// `[[webhook]]`, in both modes: an https URL, or http on loopback, a secret of Standard
    /// Webhooks' form in a file only its owner reads, and what each refusal says.
    #[test]
    fn webhooks_name_where_a_principals_program_is_told() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let dev = |text: &str| Config::parse_mode(text, dir.path(), Mode::Dev);
        let err = |r: Result<Config>| format!("{:#}", r.expect_err("an error"));
        let secret = |name: &str, text: &str, mode: u32| {
            let path = dir.path().join(name);
            std::fs::write(&path, text).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
            path.display().to_string()
        };
        let good = secret("good", &format!("whsec_{}\n", "QUJD".repeat(8)), 0o600);
        let with = |url: &str, file: &str| {
            format!(
                "[[webhook]]\nprincipal = \"portal\"\nurl = \"{url}\"\nsecret_file = \"{file}\"\n"
            )
        };
        assert!(dev("").unwrap().webhooks.is_empty());
        // The server's own news, for the one that asks.
        let plain = with("https://a.example/", &good);
        assert!(!dev(&plain).unwrap().webhooks[0].server);
        assert!(dev(&format!("{plain}server = true\n")).unwrap().webhooks[0].server);
        for url in [
            "https://portal.example/salsa?k=1",
            "http://127.0.0.1:9000/",
            "http://localhost/x",
            "http://[::1]:9/",
        ] {
            let hooks = dev(&with(url, &good)).unwrap().webhooks;
            assert_eq!((hooks.len(), hooks[0].url.as_str()), (1, url));
            assert_eq!(hooks[0].key.as_slice(), "ABC".repeat(8).as_bytes());
            assert!(!format!("{hooks:?}").contains("k=1"), "{hooks:?}");
        }
        for bad in [
            "http://portal.example/",
            "http://10.0.0.1/",
            "https://u:p@portal.example/",
            "ftp://localhost/",
            "portal",
        ] {
            let e = err(dev(&with(bad, &good)));
            assert!(
                e.contains("[[webhook]] url") && e.contains("must be"),
                "{bad}: {e}"
            );
            assert!(!e.contains("u:p"), "{e}");
        }
        let e = err(dev(&with("https://a.example/", &good).repeat(2)));
        assert!(e.contains("twice"), "{e}");
        let e = err(dev(&with(
            "https://a.example/",
            &secret("open", "whsec_QUJD", 0o644),
        )));
        assert!(
            e.contains("[[webhook]] secret_file") && e.contains("chmod 600"),
            "{e}"
        );
        for (name, text) in [
            ("bare", "QUJDREVGR0hJSktMTU5PUFFS"),
            ("short", "whsec_QUJD"),
        ] {
            let e = err(dev(&with("https://a.example/", &secret(name, text, 0o600))));
            assert!(e.contains("openssl rand -base64 32"), "{e}");
            assert!(!e.contains("QUJD"), "the secret isn't echoed: {e}");
        }
    }

    /// `[files]`, in both modes: no limit without one, and a part's size within its range.
    #[test]
    fn files_limits_a_transfer() {
        let dir = tempfile::tempdir().unwrap();
        let dev = |text: &str| Config::parse_mode(text, dir.path(), Mode::Dev);
        let err = |r: Result<Config>| format!("{:#}", r.expect_err("an error"));
        assert_eq!(dev("").unwrap().files, Files::default());
        assert_eq!(Files::default().max_bytes, None);
        assert!(Files::default().links);
        assert!(!dev("[files]\nlinks = false\n").unwrap().files.links);
        let f = dev("[files]\nmax_bytes = 5000000000\npart_bytes = 1048576\n")
            .unwrap()
            .files;
        assert_eq!((f.max_bytes, f.part_bytes), (Some(5_000_000_000), 1 << 20));
        for bad in [
            "max_bytes = 0",
            "part_bytes = 1000",
            "part_bytes = 1073741824",
        ] {
            let e = err(dev(&format!("[files]\n{bad}\n")));
            assert!(
                e.contains("[files] ") && e.contains("must be"),
                "{bad}: {e}"
            );
        }
        assert!(err(dev("[files]\nmax = 1\n")).contains("max"));
    }

    /// `[dlp]`, in both modes: an https URL, a timeout within its range, and what
    /// the webhook is sent.
    #[test]
    fn dlp_names_the_webhook() {
        let dir = tempfile::tempdir().unwrap();
        let dev = |text: &str| Config::parse_mode(text, dir.path(), Mode::Dev);
        let err = |r: Result<Config>| format!("{:#}", r.expect_err("an error"));
        assert!(dev("").unwrap().dlp.is_none());
        let d = dev("[dlp]\nurl = \"https://dlp.example/check?k=1\"\n")
            .unwrap()
            .dlp
            .unwrap();
        assert_eq!(
            d,
            Dlp {
                url: url::Url::parse("https://dlp.example/check?k=1").unwrap(),
                ca_file: None,
                timeout_ms: 2000,
                send: DlpSend::Content,
            }
        );
        let d = Config::parse_mode(
            "[dlp]\nurl = \"https://dlp.example\"\nca_file = \"ca.pem\"\ntimeout_ms = 100\n\
             send = \"digest\"\n",
            dir.path(),
            Mode::Login,
        )
        .unwrap()
        .dlp
        .unwrap();
        assert_eq!(
            (d.ca_file, d.timeout_ms, d.send),
            (Some(dir.path().join("ca.pem")), 100, DlpSend::Digest)
        );
        for bad in [
            "http://dlp.example",
            "https://u:p@dlp.example",
            "dlp",
            "https://d/#f",
        ] {
            let e = err(dev(&format!("[dlp]\nurl = \"{bad}\"\n")));
            assert!(
                e.contains("[dlp] url") && e.contains("must be"),
                "{bad}: {e}"
            );
        }
        // Credentials are refused without being echoed.
        for bad in ["https://u:hunter2@dlp.example", "https://u:hunter2@"] {
            let e = err(dev(&format!("[dlp]\nurl = \"{bad}\"\n")));
            assert!(
                e.contains("[dlp] url (not shown") && !e.contains("hunter2"),
                "{bad}: {e}"
            );
        }
        for t in [99, 10_001, 0] {
            let e = err(dev(&format!(
                "[dlp]\nurl = \"https://d\"\ntimeout_ms = {t}\n"
            )));
            assert!(e.contains("[dlp] timeout_ms"), "{t}: {e}");
        }
        let e = err(dev("[dlp]\nurl = \"https://d\"\nsend = \"all\"\n"));
        assert!(e.contains("[dlp] send is \"all\""), "{e}");
        let e = err(dev("[dlp]\nurl = \"https://d\"\nretries = 3\n"));
        assert!(e.contains("retries"), "{e}");
    }

    #[test]
    fn telemetry_names_the_collector() {
        let dir = tempfile::tempdir().unwrap();
        let dev = |text: &str| Config::parse_mode(text, dir.path(), Mode::Dev);
        let err = |r: Result<Config>| format!("{:#}", r.expect_err("an error"));
        assert!(dev("").unwrap().telemetry.is_none());
        let t = dev("[telemetry]\notlp = \"https://otel.example:4318\"\n")
            .unwrap()
            .telemetry
            .unwrap();
        assert_eq!(
            t.metrics_url.as_str(),
            "https://otel.example:4318/v1/metrics"
        );
        assert_eq!(t.traces_url.as_str(), "https://otel.example:4318/v1/traces");
        assert_eq!((t.ca_file, t.interval_s), (None, 60));
        let t = Config::parse_mode(
            "[telemetry]\notlp = \"https://otel.example/base\"\nca_file = \"ca.pem\"\ninterval_s = 5\n",
            dir.path(),
            Mode::Login,
        )
        .unwrap()
        .telemetry
        .unwrap();
        assert_eq!(
            t.metrics_url.as_str(),
            "https://otel.example/base/v1/metrics"
        );
        assert_eq!(t.traces_url.as_str(), "https://otel.example/base/v1/traces");
        assert_eq!(
            (t.ca_file, t.interval_s),
            (Some(dir.path().join("ca.pem")), 5)
        );
        for bad in [
            "http://otel.example",
            "https://u:p@otel.example",
            "https://otel.example/?q",
            "otel",
        ] {
            let e = err(dev(&format!("[telemetry]\notlp = \"{bad}\"\n")));
            assert!(
                e.contains("[telemetry] otlp") && e.contains("must be"),
                "{bad}: {e}"
            );
        }
        let e = err(dev("[telemetry]\notlp = \"https://o\"\ninterval_s = 0\n"));
        assert!(
            e.contains("interval_s is 0; it must be from 1 to 3600"),
            "{e}"
        );
    }

    /// `[siem]`, in both modes: its host, lowercased, and port, RFC 5425's by
    /// default.
    #[test]
    fn siem_names_the_syslog_receiver() {
        let dir = tempfile::tempdir().unwrap();
        let dev = |text: &str| Config::parse_mode(text, dir.path(), Mode::Dev);
        let login = |text: &str| Config::parse_mode(text, dir.path(), Mode::Login);
        let err = |r: Result<Config>| format!("{:#}", r.expect_err("an error"));
        assert!(dev("").unwrap().siem.is_none());
        let table = "[siem]\nhost = \"SIEM.Example.com\"\n";
        for c in [dev(table).unwrap(), login(table).unwrap()] {
            let s = c.siem.unwrap();
            assert_eq!(
                (s.to, s.ca_file),
                (
                    SiemTo::Syslog {
                        host: "siem.example.com".into(),
                        port: SYSLOG_TLS_PORT
                    },
                    None
                )
            );
        }
        let s = dev("[siem]\nhost = \"::1\"\nport = 10514\nca_file = \"ca.pem\"\n")
            .unwrap()
            .siem
            .unwrap();
        assert_eq!(
            (s.address(), s.ca_file),
            ("[::1]:10514".to_owned(), Some(dir.path().join("ca.pem")))
        );
        assert!(err(dev("[siem]\nhost = \"a b\"\n")).contains("[siem] host \"a b\" must be"));
        assert!(
            err(dev("[siem]\nhost = \"h\"\nport = 0\n")).contains("[siem] port must be 1 to 65535")
        );
        assert!(err(dev("[siem]\nport = 6514\n")).contains("[siem] needs host"));
        assert!(err(dev("[siem]\nhost = \"h\"\nurl = \"x\"\n")).contains("unknown field `url`"));
    }

    /// `[siem] otlp`, in both modes, instead of `host`: the entries go to its
    /// `/v1/logs`, after the base's own path, and that URL names the SIEM; https only, and never
    /// with `host` or `port`.
    #[test]
    fn siem_otlp_names_the_collector_s_logs_endpoint() {
        let dir = tempfile::tempdir().unwrap();
        let dev = |text: &str| Config::parse_mode(text, dir.path(), Mode::Dev);
        let login = |text: &str| Config::parse_mode(text, dir.path(), Mode::Login);
        let err = |r: Result<Config>| format!("{:#}", r.expect_err("an error"));
        let table = "[siem]\notlp = \"https://otel.example.com:4318\"\nca_file = \"ca.pem\"\n";
        for c in [dev(table).unwrap(), login(table).unwrap()] {
            let s = c.siem.unwrap();
            assert_eq!(s.address(), "https://otel.example.com:4318/v1/logs");
            assert_eq!(s.ca_file, Some(dir.path().join("ca.pem")));
        }
        let s = dev("[siem]\notlp = \"https://siem.example.com/ingest/otlp\"\n")
            .unwrap()
            .siem
            .unwrap();
        assert_eq!(
            s.to,
            SiemTo::Otlp {
                logs_url: url::Url::parse("https://siem.example.com/ingest/otlp/v1/logs").unwrap()
            }
        );
        for bad in [
            "http://otel.example.com:4318",
            "https://otel.example.com/?a=b",
            "https://u:p@otel.example.com",
            "otel.example.com",
        ] {
            let e = err(dev(&format!("[siem]\notlp = \"{bad}\"\n")));
            assert!(
                e.contains(&format!(
                    "[siem] otlp \"{bad}\" must be the collector's OTLP/HTTP URL"
                )),
                "{e}"
            );
        }
        assert!(
            err(dev("[siem]\nhost = \"h\"\notlp = \"https://o\"\n"))
                .contains("[siem] takes host (syslog) or otlp, not both")
        );
        assert!(
            err(dev("[siem]\notlp = \"https://o\"\nport = 4318\n"))
                .contains("[siem] port is for syslog's host")
        );
    }

    /// `[smtp]`, in both modes: its host, port by its security, from, and a
    /// user with the password its file holds (read except in the dialer's parse); no user over
    /// plain SMTP.
    #[test]
    fn smtp_names_the_mail_server_and_reads_its_password() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let secret = dir.path().join("smtp-password");
        std::fs::write(&secret, "s3cret\n").unwrap();
        std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o600)).unwrap();
        let dev = |text: &str| Config::parse_mode(text, dir.path(), Mode::Dev);
        let login = |text: &str| Config::parse_mode(text, dir.path(), Mode::Login);
        let err = |r: Result<Config>| format!("{:#}", r.expect_err("an error"));
        assert!(dev("").unwrap().smtp.is_none());
        let table = "[smtp]\nhost = \"SMTP.Example.com\"\nfrom = \"salsa@example.com\"\n";
        for c in [dev(table).unwrap(), login(table).unwrap()] {
            let m = c.smtp.unwrap();
            assert_eq!(
                (m.host.as_str(), m.port, m.security, m.from.as_str()),
                (
                    "smtp.example.com",
                    587,
                    SmtpSecurity::Starttls,
                    "salsa@example.com"
                )
            );
            assert!(m.user.is_none() && m.password.is_none());
        }
        for (security, port) in [("tls", 465), ("none", 25), ("starttls", 587)] {
            let m = dev(&format!("{table}security = \"{security}\"\n"))
                .unwrap()
                .smtp
                .unwrap();
            assert_eq!(m.port, port, "{security}");
        }
        let m =
            dev("[smtp]\nhost = \"::1\"\nport = 2525\nsecurity = \"none\"\nfrom = \"a@b.test\"\n")
                .unwrap()
                .smtp
                .unwrap();
        assert_eq!((m.host.as_str(), m.port), ("::1", 2525));
        let with_user =
            format!("{table}user = \"salsa@example.com\"\npassword_file = \"smtp-password\"\n");
        let m = login(&with_user).unwrap().smtp.unwrap();
        assert_eq!(m.user.as_deref(), Some("salsa@example.com"));
        assert_eq!(m.password.as_ref().unwrap().expose(), b"s3cret");
        assert!(!format!("{m:?}").contains("s3cret"));
        // The dialer's parse reads no file.
        let path = dir.path().join("salsa.toml");
        std::fs::write(
            &path,
            format!("{table}user = \"u\"\npassword_file = \"no-such-file\"\n"),
        )
        .unwrap();
        let m = Config::load_targets(&path).unwrap().smtp.unwrap();
        assert!(m.password.is_none() && m.host == "smtp.example.com");
        // Refusals.
        for (bad, says) in [
            (
                "[smtp]\nhost = \"a b\"\nfrom = \"a@b.test\"\n",
                "[smtp] host",
            ),
            (
                "[smtp]\nhost = \"x.test\"\nfrom = \"not an address\"\n",
                "[smtp] from",
            ),
            (
                "[smtp]\nhost = \"x.test\"\nfrom = \"a@b.test\"\nport = 0\n",
                "[smtp] port",
            ),
            (
                "[smtp]\nhost = \"x.test\"\nfrom = \"a@b.test\"\nsecurity = \"ssl\"\n",
                "security",
            ),
            (
                "[smtp]\nhost = \"x.test\"\nfrom = \"a@b.test\"\nuser = \"u\"\n",
                "[smtp] user needs password_file",
            ),
            (
                "[smtp]\nhost = \"x.test\"\nfrom = \"a@b.test\"\npassword_file = \"smtp-password\"\n",
                "needs user",
            ),
            (
                "[smtp]\nhost = \"x.test\"\nfrom = \"a@b.test\"\nsecurity = \"none\"\nuser = \"u\"\npassword_file = \"smtp-password\"\n",
                "in the clear",
            ),
            (
                "[smtp]\nhost = \"x.test\"\nfrom = \"a@b.test\"\nuser = \"u\"\npassword_file = \"no-such-file\"\n",
                "[smtp] password_file",
            ),
            (
                "[smtp]\nhost = \"x.test\"\nfrom = \"a@b.test\"\nother = 1\n",
                "other",
            ),
            ("[smtp]\nfrom = \"a@b.test\"\n", "host"),
        ] {
            let e = err(dev(bad));
            assert!(e.contains(says), "{bad}: {e}");
        }
        std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(err(login(&with_user)).contains("chmod 600"));
    }

    /// `[teams]`, in both modes: its app id and tenant checked, its secret file
    /// read (no group or other bits) except in the dialer's parse, and its stand-in an origin.
    /// `[slack]` and `[discord]`, in both modes: their secrets read (0600),
    /// Discord's id and key checked, and the dialer's parse reading no file.
    #[test]
    fn slack_and_discord_name_their_bots() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        for (name, text) in [("token", "xoxb-1\n"), ("signing", "sig\n"), ("open", "x\n")] {
            let f = dir.path().join(name);
            std::fs::write(&f, text).unwrap();
            let mode = if name == "open" { 0o644 } else { 0o600 };
            std::fs::set_permissions(&f, std::fs::Permissions::from_mode(mode)).unwrap();
        }
        let dev = |text: &str| Config::parse_mode(text, dir.path(), Mode::Dev);
        let login = |text: &str| Config::parse_mode(text, dir.path(), Mode::Login);
        let err = |r: Result<Config>| format!("{:#}", r.expect_err("an error"));
        let c = dev("").unwrap();
        assert!(c.slack.is_none() && c.discord.is_none());
        let key = "ab".repeat(32);
        let table = format!(
            "[slack]\nbot_token_file = \"token\"\nsigning_secret_file = \"signing\"\n\
             [discord]\napplication_id = \"123\"\npublic_key = \"{key}\"\nbot_token_file = \"token\"\n"
        );
        for c in [dev(&table).unwrap(), login(&table).unwrap()] {
            let s = c.slack.unwrap();
            assert_eq!(s.bot_token.unwrap().0.expose(), b"xoxb-1");
            assert_eq!(s.signing_secret.unwrap().0.expose(), b"sig");
            assert_eq!(s.api, None);
            let d = c.discord.unwrap();
            assert_eq!(d.application_id, "123");
            assert_eq!(d.public_key, [0xab; 32]);
            assert_eq!(d.bot_token.unwrap().0.expose(), b"xoxb-1");
        }
        let with_api = dev(&format!("{table}api = \"http://127.0.0.1:4568\"\n")).unwrap();
        assert_eq!(
            with_api.discord.unwrap().api.map(|a| a.origin()),
            Some("http://127.0.0.1:4568".into())
        );
        // The dialer's parse reads no file.
        let path = dir.path().join("salsa.toml");
        std::fs::write(
            &path,
            "[slack]\nbot_token_file = \"nope\"\nsigning_secret_file = \"nope\"\napi = \"http://127.0.0.1:4567\"\n",
        )
        .unwrap();
        let s = Config::load_targets(&path).unwrap().slack.unwrap();
        assert!(s.bot_token.is_none() && s.api.is_some());
        // Refusals.
        let e = err(dev(
            "[slack]\nbot_token_file = \"open\"\nsigning_secret_file = \"signing\"\n",
        ));
        assert!(e.contains("[slack] bot_token_file"), "{e}");
        let e = err(dev(
            "[slack]\nbot_token_file = \"token\"\nsigning_secret_file = \"signing\"\napi = \"http://h/x\"\n",
        ));
        assert!(e.contains("[slack] api"), "{e}");
        for (id, k) in [
            ("12a", key.as_str()),
            ("123", "ab"),
            ("123", &"zz".repeat(32)),
        ] {
            let e = err(dev(&format!(
                "[discord]\napplication_id = \"{id}\"\npublic_key = \"{k}\"\nbot_token_file = \"token\"\n"
            )));
            assert!(e.contains("[discord]"), "{id} {k}: {e}");
        }
    }

    #[test]
    fn teams_names_the_bot_and_reads_its_secret() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let secret = dir.path().join("bot-secret");
        std::fs::write(&secret, "s3cret\n").unwrap();
        std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o600)).unwrap();
        let dev = |text: &str| Config::parse_mode(text, dir.path(), Mode::Dev);
        let login = |text: &str| Config::parse_mode(text, dir.path(), Mode::Login);
        let err = |r: Result<Config>| format!("{:#}", r.expect_err("an error"));
        assert!(dev("").unwrap().teams.is_none());
        let table = "[teams]\napp_id = \"0000-aa\"\napp_password_file = \"bot-secret\"\n";
        for c in [dev(table).unwrap(), login(table).unwrap()] {
            let t = c.teams.unwrap();
            assert_eq!(
                (t.app_id.as_str(), t.tenant.as_str()),
                ("0000-aa", TEAMS_DEFAULT_TENANT)
            );
            assert_eq!(t.password.unwrap().expose(), b"s3cret");
            assert_eq!(t.bot_framework, None);
        }
        let c = dev(&format!(
            "{table}tenant = \"contoso.onmicrosoft.com\"\nbot_framework = \"http://127.0.0.1:4566\"\n"
        ))
        .unwrap()
        .teams
        .unwrap();
        assert_eq!(c.tenant, "contoso.onmicrosoft.com");
        assert_eq!(
            c.bot_framework,
            Some(PushService {
                tls: false,
                host: "127.0.0.1".into(),
                port: 4566
            })
        );
        // The dialer's parse reads no file, and the stand-in is what it dials.
        let path = dir.path().join("salsa.toml");
        std::fs::write(
            &path,
            "[teams]\napp_id = \"a\"\napp_password_file = \"no-such-file\"\nbot_framework = \"http://127.0.0.1:4566\"\n",
        )
        .unwrap();
        let t = Config::load_targets(&path).unwrap().teams.unwrap();
        assert!(t.password.is_none() && t.bot_framework.is_some());
        // Refusals.
        assert!(
            err(dev(
                "[teams]\napp_id = \"a b\"\napp_password_file = \"bot-secret\"\n"
            ))
            .contains("app_id")
        );
        assert!(err(dev(&format!("{table}tenant = \"a/b\"\n"))).contains("tenant"));
        assert!(
            err(dev(&format!(
                "{table}bot_framework = \"http://x.test/path\"\n"
            )))
            .contains("bot_framework")
        );
        assert!(
            err(dev(
                "[teams]\napp_id = \"a\"\napp_password_file = \"no-such-file\"\n"
            ))
            .contains("[teams] app_password_file")
        );
        assert!(err(dev(&format!("{table}other = 1\n"))).contains("other"));
        // other_recipients, its tenant named.
        let c = dev(&format!(
            "{table}tenant = \"contoso.example\"\nother_recipients = [\"Boss@Contoso.Example\", \"@partner.example\", \"vendor.example\", \"vendor.example\"]\n"
        ))
        .unwrap()
        .teams
        .unwrap();
        assert_eq!(
            c.other_recipients,
            [
                Recipient::Address("boss@contoso.example".into()),
                Recipient::Domain("partner.example".into()),
                Recipient::Domain("vendor.example".into()),
            ]
        );
        assert!(
            dev(table)
                .unwrap()
                .teams
                .unwrap()
                .other_recipients
                .is_empty()
        );
        for bad in [
            "",
            "a b@c.example",
            "a@",
            "@",
            "a@b@c.example",
            "x@-.",
            "a@b..c",
            "<a>@b.example",
        ] {
            let e = err(dev(&format!(
                "{table}tenant = \"t\"\nother_recipients = [{bad:?}]\n"
            )));
            assert!(e.contains("[teams] other_recipients"), "{bad}: {e}");
        }
        let e = err(dev(&format!("{table}other_recipients = [\"a.example\"]\n")));
        assert!(e.contains("needs tenant"), "{e}");
        let many: Vec<String> = (0..=MAX_OTHER_RECIPIENTS)
            .map(|i| format!("\"d{i}.example\""))
            .collect();
        let e = err(dev(&format!(
            "{table}tenant = \"t\"\nother_recipients = [{}]\n",
            many.join(",")
        )));
        assert!(e.contains("at most"), "{e}");
        // What each entry allows: the address in any case; a domain's addresses, not its
        // subdomains'.
        let boss = Recipient::parse("boss@contoso.example").unwrap();
        assert!(boss.allows("BOSS@contoso.example") && !boss.allows("boss2@contoso.example"));
        let domain = Recipient::parse("@Contoso.Example").unwrap();
        assert_eq!(domain.shown(), "@contoso.example");
        assert!(
            domain.allows("Anyone@CONTOSO.example") && domain.allows("o'neil+x@contoso.example")
        );
        for no in [
            "a@eu.contoso.example",
            "a@contoso.example.evil",
            "@contoso.example",
            "contoso.example",
            "a@b@contoso.example",
            "a\"b@contoso.example",
            "(a)@contoso.example",
            "a\u{e9}@contoso.example",
        ] {
            assert!(!domain.allows(no), "{no}");
        }
        std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o644)).unwrap();
        let e = err(dev(table));
        assert!(
            e.contains("[teams] app_password_file") && e.contains("chmod 600"),
            "{e}"
        );
    }

    /// Storm control: `[resync]`'s defaults, ranges and refusals.
    #[test]
    fn config_resync_bounds_and_defaults() {
        let dir = Path::new("/tmp");
        let parse = |resync: &str| Config::parse(&format!("{resync}\n{}", target("")), dir);
        let defaults = Resync {
            events_per_s: 50,
            bytes_per_s: 50_000_000,
        };
        assert_eq!(parse("").unwrap().resync, defaults);
        assert_eq!(Config::default().resync, defaults);
        assert_eq!(
            parse("[resync]\nevents_per_s = 10\nbytes_per_s = 1000000")
                .unwrap()
                .resync,
            Resync {
                events_per_s: 10,
                bytes_per_s: 1_000_000,
            }
        );
        for (key, low, high) in [
            ("events_per_s", 1_i64, 100_000_i64),
            ("bytes_per_s", 100_000, 100_000_000_000),
        ] {
            for ok in [low, high] {
                parse(&format!("[resync]\n{key} = {ok}")).unwrap();
            }
            for bad in [
                (low - 1).to_string(),
                (high + 1).to_string(),
                "\"5\"".to_owned(),
            ] {
                let e = parse(&format!("[resync]\n{key} = {bad}")).unwrap_err();
                assert_eq!(
                    format!("{e:#}"),
                    format!("[resync] {key} is {bad}; it must be an integer from {low} to {high}")
                );
            }
        }
        assert_eq!(
            format!("{:#}", parse("[resync]\nburst = 1").unwrap_err()),
            "[resync] has no key burst"
        );
    }

    /// Pre-auth hardening: `[pre_auth]`'s defaults, ranges and refusals.
    #[test]
    fn config_pre_auth_bounds_and_defaults() {
        let dir = Path::new("/tmp");
        let parse = |table: &str| Config::parse(&format!("{table}\n{}", target("")), dir);
        let loopback: Vec<std::net::IpAddr> =
            vec!["127.0.0.1".parse().unwrap(), "::1".parse().unwrap()];
        let defaults = PreAuth {
            per_address: 64,
            quic_retry_above: 256,
            uncapped: loopback,
        };
        assert_eq!(parse("").unwrap().pre_auth, defaults);
        assert_eq!(Config::default().pre_auth, defaults);
        assert_eq!(
            parse(
                "[pre_auth]\nper_address = 8\nquic_retry_above = 0\n\
                 uncapped = [\"10.0.0.5\", \"::ffff:10.0.0.6\"]"
            )
            .unwrap()
            .pre_auth,
            PreAuth {
                per_address: 8,
                quic_retry_above: 0,
                uncapped: vec!["10.0.0.5".parse().unwrap(), "10.0.0.6".parse().unwrap()],
            }
        );
        assert!(
            parse("[pre_auth]\nuncapped = []")
                .unwrap()
                .pre_auth
                .uncapped
                .is_empty()
        );
        for (key, low, high) in [
            ("per_address", 1_i64, 1_000_000_i64),
            ("quic_retry_above", 0, 1_000_000),
        ] {
            for ok in [low, high] {
                parse(&format!("[pre_auth]\n{key} = {ok}")).unwrap();
            }
            for bad in [
                (low - 1).to_string(),
                (high + 1).to_string(),
                "\"5\"".to_owned(),
            ] {
                let e = parse(&format!("[pre_auth]\n{key} = {bad}")).unwrap_err();
                assert_eq!(
                    format!("{e:#}"),
                    format!(
                        "[pre_auth] {key} is {bad}; it must be an integer from {low} to {high}"
                    )
                );
            }
        }
        let e = parse("[pre_auth]\nuncapped = \"127.0.0.1\"").unwrap_err();
        assert_eq!(
            format!("{e:#}"),
            "[pre_auth] uncapped must be a list of IP addresses"
        );
        for bad in ["\"10.0.0.0/8\"", "5"] {
            let e = parse(&format!("[pre_auth]\nuncapped = [\"::1\", {bad}]")).unwrap_err();
            assert_eq!(
                format!("{e:#}"),
                format!("[pre_auth] uncapped lists {bad}, which isn't an IP address")
            );
        }
        assert_eq!(
            format!("{:#}", parse("[pre_auth]\nper_ip = 1").unwrap_err()),
            "[pre_auth] has no key per_ip"
        );
    }

    /// `[budget]`'s ranges and refusals, and its defaults from the host's
    /// memory and CPUs.
    #[test]
    fn config_budget_bounds_and_defaults() {
        let dir = Path::new("/tmp");
        let parse = |budget: &str| Config::parse(&format!("{budget}\n{}", target("")), dir);
        // The defaults: one desktop per 256 MiB (at least 4), 9 units per CPU.
        let gib = 1024 * 1024;
        assert_eq!(
            Budget::defaults_for(Some(7 * gib), 4),
            Budget {
                desktops: 28,
                encode_units: 36,
                lean_launch: true,
            }
        );
        assert_eq!(Budget::defaults_for(Some(gib / 2), 1).desktops, 4);
        assert_eq!(
            Budget::defaults_for(None, 0),
            Budget {
                desktops: 4,
                encode_units: 9,
                lean_launch: true,
            }
        );
        assert_eq!(
            Budget::defaults_for(Some(u64::MAX), usize::MAX),
            Budget {
                desktops: 10_000,
                encode_units: 1_000_000,
                lean_launch: true,
            }
        );
        let meminfo = "MemTotal:        7340032 kB\nMemFree:          100 kB\n";
        assert_eq!(mem_total_kb(meminfo), Some(7_340_032));
        assert_eq!(mem_total_kb("MemFree: 1 kB\n"), None);
        let host = Budget::host_defaults();
        assert!(host.desktops >= 4 && host.encode_units >= 9, "{host:?}");
        assert_eq!(parse("").unwrap().budget, host);
        assert_eq!(parse("[budget]").unwrap().budget, host);
        assert_eq!(Config::default().budget, host);
        assert_eq!(
            parse("[budget]\ndesktops = 2\nencode_units = 10")
                .unwrap()
                .budget,
            Budget {
                desktops: 2,
                encode_units: 10,
                lean_launch: true,
            }
        );
        assert_eq!(
            parse("[budget]\nencode_units = 7").unwrap().budget,
            Budget {
                desktops: host.desktops,
                encode_units: 7,
                lean_launch: true,
            }
        );
        for (key, low, high) in [("desktops", 1, 10_000), ("encode_units", 1, 1_000_000)] {
            for ok in [low, high] {
                parse(&format!("[budget]\n{key} = {ok}")).unwrap();
            }
            for bad in [
                (low - 1).to_string(),
                (high + 1).to_string(),
                "-3".to_owned(),
                "\"5\"".to_owned(),
                "1.5".to_owned(),
            ] {
                let e = parse(&format!("[budget]\n{key} = {bad}")).unwrap_err();
                assert_eq!(
                    format!("{e:#}"),
                    format!("[budget] {key} is {bad}; it must be an integer from {low} to {high}")
                );
            }
        }
        assert_eq!(
            format!("{:#}", parse("[budget]\nrungs = 1").unwrap_err()),
            "[budget] has no key rungs"
        );
        // A full server opens a person's rdp passthrough desktop lean, unless
        // `lean_launch = false`.
        assert!(host.lean_launch);
        assert!(
            !parse("[budget]\nlean_launch = false")
                .unwrap()
                .budget
                .lean_launch
        );
        assert_eq!(
            format!("{:#}", parse("[budget]\nlean_launch = 1").unwrap_err()),
            "[budget] lean_launch is Integer(1); it must be true or false"
        );
        // The dialer's parse accepts it and ignores it.
        let dialer = Config::parse_with(
            &format!("[budget]\ndesktops = 0\nother = 1\n{}", target("")),
            dir,
            None,
        );
        assert!(dialer.is_ok(), "{dialer:?}");
    }

    #[test]
    fn limits_config_is_checked() {
        let dir = Path::new("/tmp");
        let parse = |limits: &str| Config::parse(&format!("{limits}\n{}", target("")), dir);
        // The defaults.
        let defaults = Limits {
            calls_per_minute: 1200,
            sessions: 40,
            jobs: 64,
            runs: 16,
            run_wait_s: 604_800,
            run_provider_wait_s: 600,
            run_unanswered_s: 86_400,
            run_checks_per_s: 200,
        };
        assert_eq!(parse("").unwrap().limits, defaults);
        assert_eq!(Config::default().limits, defaults);
        assert_eq!(parse("[limits]").unwrap().limits, defaults);
        // Every key optional; each range's ends.
        assert_eq!(
            parse("[limits]\ncalls_per_minute = 6\nsessions = 2")
                .unwrap()
                .limits,
            Limits {
                calls_per_minute: 6,
                sessions: 2,
                jobs: 64,
                runs: 16,
                run_wait_s: 604_800,
                run_provider_wait_s: 600,
                run_unanswered_s: 86_400,
                run_checks_per_s: 200,
            }
        );
        for (line, key, low, high) in [
            ("calls_per_minute", "calls_per_minute", 1, 100_000),
            ("sessions", "sessions", 1, 1000),
            ("jobs", "jobs", 1, 10_000),
            ("runs", "runs", 1, 1000),
            ("run_wait_s", "run_wait_s", 60, 2_592_000),
            ("run_provider_wait_s", "run_provider_wait_s", 10, 86_400),
            ("run_unanswered_s", "run_unanswered_s", 0, 2_592_000),
            ("run_checks_per_s", "run_checks_per_s", 1, 100_000),
        ] {
            for ok in [low, high] {
                parse(&format!("[limits]\n{line} = {ok}")).unwrap();
            }
            for (bad, shown) in [
                ((low - 1).to_string(), (low - 1).to_string()),
                ((high + 1).to_string(), (high + 1).to_string()),
                ("-3".to_owned(), "-3".to_owned()),
                ("\"5\"".to_owned(), "\"5\"".to_owned()),
                ("1.5".to_owned(), "1.5".to_owned()),
                ("true".to_owned(), "true".to_owned()),
            ] {
                let e = parse(&format!("[limits]\n{line} = {bad}")).unwrap_err();
                assert_eq!(
                    format!("{e:#}"),
                    format!(
                        "[limits] {key} is {shown}; it must be an integer from {low} to {high}"
                    )
                );
            }
        }
        // Unknown keys are refused, naming them, in login mode too.
        assert_eq!(
            format!("{:#}", parse("[limits]\nother = 1").unwrap_err()),
            "[limits] has no key other"
        );
        let secret = tempfile::tempdir().unwrap();
        std::fs::write(secret.path().join("secret"), "s").unwrap();
        std::fs::set_permissions(
            secret.path().join("secret"),
            std::os::unix::fs::PermissionsExt::from_mode(0o600),
        )
        .unwrap();
        let login = "[oidc]\nissuer = \"https://idp.example\"\nclient_id = \"salsa\"\n\
                     client_secret_file = \"secret\"\n";
        let e = Config::parse_with(
            &format!("[limits]\nsessions = 0\n{login}"),
            secret.path(),
            Some(Mode::Login),
        )
        .unwrap_err();
        assert!(
            format!("{e:#}").starts_with("[limits] sessions is 0;"),
            "{e:#}"
        );
        // The dialer's parse accepts the table and ignores it, even a bad one.
        for limits in [
            "[limits]\njobs = 7",
            "[limits]\nother = 1",
            "[limits]\njobs = 0",
        ] {
            let parsed =
                Config::parse_with(&format!("{limits}\n{}", target("")), dir, None).unwrap();
            assert_eq!(parsed.limits, defaults, "{limits}");
            assert_eq!(parsed.targets.len(), 1);
        }
    }

    /// `[rdp] h264_decoder`, in both modes: its value, and an unknown key refused. `[rdp]` has
    /// no `profile`: a target's profile follows its stored readiness data (`hub::rdp_profile`).
    #[test]
    fn rdp_config_checks_profile_and_decoder() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let secret = dir.path().join("oidc-secret");
        std::fs::write(&secret, "s\n").unwrap();
        std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o600)).unwrap();
        let oidc = "[oidc]\nissuer = \"https://127.0.0.1:5556/dex\"\nclient_id = \"salsa\"\n\
                    client_secret_file = \"oidc-secret\"\n";
        for (mode, base) in [(Mode::Dev, target("")), (Mode::Login, oidc.to_owned())] {
            let parse = |rdp: &str| Config::parse_mode(&format!("{rdp}\n{base}"), dir.path(), mode);
            let err = |rdp: &str| format!("{:#}", parse(rdp).unwrap_err());
            assert_eq!(parse("").unwrap().h264_decoder, None, "{mode:?}");
            assert_eq!(parse("[rdp]").unwrap().h264_decoder, None);
            // The decoder is Salsa's own H.264, a cargo feature: a build without it refuses the
            // key, saying why, and the rest of this test is what a build with it holds.
            if !cfg!(feature = "h264") {
                assert_eq!(
                    err("[rdp]\nh264_decoder = \"openh264\""),
                    format!("[rdp] h264_decoder: {NO_H264_DECODER}"),
                    "{mode:?}"
                );
                assert!(NO_H264_DECODER.contains("cargo feature `h264`"));
            } else {
                let c = parse("[rdp]\nh264_decoder = \"openh264\"").unwrap();
                assert_eq!(c.h264_decoder, Some(H264Decoder::OpenH264));
            }
            for (bad, shown) in [
                ("\"ffmpeg\"", "\"ffmpeg\""),
                ("\"\"", "\"\""),
                ("true", "true"),
            ] {
                assert_eq!(
                    err(&format!("[rdp]\nh264_decoder = {bad}")),
                    format!("[rdp] h264_decoder is {shown}; it must be \"openh264\""),
                    "{mode:?}"
                );
            }
            for key in [
                "profile = \"video\"",
                "profile = \"text\"",
                "profile = \"hd\"",
                "epochs = \"in-channel\"",
            ] {
                let e = err(&format!("[rdp]\n{key}\nh264_decoder = \"openh264\""));
                let name = key.split(' ').next().unwrap();
                assert!(
                    e.contains(&format!("unknown field `{name}`")),
                    "{mode:?}: {e}"
                );
            }
            let e = err("[rdp]\nh264_decoder = \"openh264\"\ndecoder = 1");
            assert!(e.contains("decoder"), "{mode:?}: {e}");
        }
        assert_eq!(Config::default().h264_decoder, None);
    }

    /// An rdp target's `session_hosts`, each `HOST[:PORT]=SHA256` with the
    /// target's port without one; a bad one refused naming the target and the key; another
    /// kind's refused.
    #[test]
    fn rdp_session_hosts_config() {
        const CERT: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let dir = tempfile::tempdir().unwrap();
        let parse = |text: &str| {
            Config::parse_mode(&format!("{text}\n{}", target("")), dir.path(), Mode::Dev)
        };
        let rdp = |extra: &str| {
            format!(
                "[[target]]\nname = \"farm\"\nkind = \"rdp\"\nhost = \"broker.corp\"\n\
                 port = 3390\nuser = \"u\"\npassword_ref = \"pw\"\ncert_sha256 = \"{CERT}\"\n\
                 auth = \"ntlm\"\n{extra}"
            )
        };
        let c = parse(&rdp(&format!(
            "session_hosts = [\"rdsh2.corp={CERT}\", \"RDSH1.corp:3389={CERT}\"]\n"
        )))
        .unwrap();
        let t = c.targets.iter().find(|t| t.name == "farm").unwrap();
        let specs: Vec<String> = t.rdp_session_hosts.iter().map(SessionHost::spec).collect();
        assert_eq!(
            specs,
            [
                format!("rdsh1.corp:3389={CERT}"),
                format!("rdsh2.corp:3390={CERT}")
            ]
        );
        let c = parse(&rdp("")).unwrap();
        let t = c.targets.iter().find(|t| t.name == "farm").unwrap();
        assert!(t.rdp_session_hosts.is_empty());
        let e = format!(
            "{:#}",
            parse(&rdp(&format!("session_hosts = [\"10.0.0.9={CERT}\"]\n"))).unwrap_err()
        );
        assert!(
            e.contains("target \"farm\": session_hosts: a session host is named by its DNS name"),
            "{e}"
        );
        let e = format!(
            "{:#}",
            parse(&format!(
                "[[target]]\nname = \"v\"\nkind = \"vnc\"\nhost = \"h\"\nport = 5900\n\
                 session_hosts = [\"rdsh1.corp={CERT}\"]\n"
            ))
            .unwrap_err()
        );
        assert!(e.contains("session_hosts is for rdp targets"), "{e}");
    }

    /// An rdp `[[target]]`'s `audio`, `on` without the key, `off` when set, any
    /// other value refused naming the key, and refused on another kind of target.
    #[test]
    fn rdp_audio_config() {
        const CERT: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let dir = tempfile::tempdir().unwrap();
        let rdp = |extra: &str| {
            format!(
                "[[target]]\nname = \"dev-rdp\"\nkind = \"rdp\"\nhost = \"127.0.0.1\"\n\
                 port = 3389\nuser = \"u\"\npassword_ref = \"pw\"\ncert_sha256 = \"{CERT}\"\n\
                 auth = \"ntlm\"\n{extra}\n{}",
                target("")
            )
        };
        let parse = |text: &str| Config::parse_mode(text, dir.path(), Mode::Dev);
        let audio = |extra: &str| {
            let c = parse(&rdp(extra)).unwrap();
            c.targets
                .iter()
                .find(|t| t.name == "dev-rdp")
                .unwrap()
                .rdp_audio
        };
        assert_eq!(audio(""), RdpAudio::On);
        assert_eq!(audio("audio = \"on\"\n"), RdpAudio::On);
        assert_eq!(audio("audio = \"off\"\n"), RdpAudio::Off);
        for bad in ["\"Off\"", "\"\"", "false", "0"] {
            let e = format!(
                "{:#}",
                parse(&rdp(&format!("audio = {bad}\n"))).unwrap_err()
            );
            assert_eq!(
                e,
                format!("target \"dev-rdp\": audio must be one of on, off; got {bad}")
            );
        }
        let e = format!(
            "{:#}",
            Config::parse(&target("audio = \"off\"\n"), dir.path()).unwrap_err()
        );
        assert_eq!(e, "target \"dev-ssh\": audio is for rdp targets");
        assert_eq!(
            [RdpAudio::On.as_str(), RdpAudio::Off.as_str()],
            RdpAudio::NAMES
        );
    }

    /// Per target: an rdp `[[target]]`'s `class`, in
    /// both modes: `full` without the key, `lean` when set, any other value refused with its
    /// message, and refused on another kind of target. `[rdp] class`, the whole server's, is
    /// refused with where it went, and an unknown `[rdp]` key by name. `[cgroups.lean]` takes
    /// `[cgroups.full]`'s defaults and ranges.
    #[test]
    fn rdp_class_config() {
        use std::os::unix::fs::PermissionsExt;
        const CERT: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let dir = tempfile::tempdir().unwrap();
        let secret = dir.path().join("oidc-secret");
        std::fs::write(&secret, "s\n").unwrap();
        std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o600)).unwrap();
        let oidc = "[oidc]\nissuer = \"https://127.0.0.1:5556/dex\"\nclient_id = \"salsa\"\n\
                    client_secret_file = \"oidc-secret\"\n";
        let rdp = |extra: &str| {
            format!(
                "[[target]]\nname = \"dev-rdp\"\nkind = \"rdp\"\nhost = \"127.0.0.1\"\n\
                 port = 3389\nuser = \"u\"\npassword_ref = \"pw\"\ncert_sha256 = \"{CERT}\"\n\
                 auth = \"ntlm\"\n{extra}"
            )
        };
        // A target's key: in dev mode, where the config lists targets (login mode's are the
        // inventory's alone).
        let parse = |text: &str| {
            Config::parse_mode(&format!("{text}\n{}", target("")), dir.path(), Mode::Dev)
        };
        let class = |extra: &str| {
            let c = parse(&rdp(extra)).unwrap();
            let t = c.targets.iter().find(|t| t.name == "dev-rdp").unwrap();
            t.rdp_class
        };
        assert_eq!(class(""), RdpClass::Full);
        assert_eq!(class("class = \"full\"\n"), RdpClass::Full);
        assert_eq!(class("class = \"lean\"\n"), RdpClass::Lean);
        for (bad, shown) in [
            ("\"medium\"", "\"medium\""),
            ("\"Lean\"", "\"Lean\""),
            ("\"\"", "\"\""),
            ("1", "1"),
            ("true", "true"),
        ] {
            let e = format!(
                "{:#}",
                parse(&rdp(&format!("class = {bad}\n"))).unwrap_err()
            );
            assert_eq!(
                e,
                format!("target \"dev-rdp\": class must be one of full, lean; got {shown}")
            );
        }
        // `[rdp]` has no `class`, in both modes: a target has its own.
        for (mode, base) in [(Mode::Dev, target("")), (Mode::Login, oidc.to_owned())] {
            let parse =
                |text: &str| Config::parse_mode(&format!("{text}\n{base}"), dir.path(), mode);
            for bad in ["\"lean\"", "\"medium\""] {
                let e = format!("{:#}", parse(&format!("[rdp]\nclass = {bad}")).unwrap_err());
                assert!(e.contains("unknown field `class`"), "{mode:?} {bad}: {e}");
            }
            let e = format!("{:#}", parse("[rdp]\nshape = 1").unwrap_err());
            assert!(e.contains("shape"), "{mode:?}: {e}");
        }
        // Another kind of target refuses the key.
        let e = format!(
            "{:#}",
            Config::parse(&target("class = \"lean\"\n"), dir.path()).unwrap_err()
        );
        assert_eq!(e, "target \"dev-ssh\": class is for rdp targets");
        assert_eq!(
            [RdpClass::Full.as_str(), RdpClass::Lean.as_str()],
            RdpClass::NAMES
        );
        // [cgroups.lean]: the full class's defaults and ranges.
        let classes = salsa_ipc::control::Classes::default();
        assert_eq!(classes.lean, classes.full);
        assert_eq!(
            classes.of(salsa_ipc::control::SessionClass::Lean),
            classes.lean
        );
        let state = Path::new("/var/lib/salsa");
        let lean = |text: &str| {
            serve::check(Some(text), state, &serve::System, false)
                .map(|s| s.classes.lean.memory_max_mib)
        };
        assert_eq!(lean("[cgroups.lean]\nmemory_max_mib = 160"), Ok(160));
        assert_eq!(
            lean("[cgroups.lean]\nmemory_max_mib = 8"),
            Err(
                "[cgroups.lean] memory_max_mib is 8; it must be an integer from 16 to 65536".into()
            )
        );
    }

    /// `[embed]`'s exact origins and principal names, in both modes, and
    /// every refusal naming its key and value.
    #[test]
    fn embed_config_takes_exact_origins_and_principal_names() {
        let dir = tempfile::tempdir().unwrap();
        let oidc_secret = dir.path().join("oidc-secret");
        std::fs::write(&oidc_secret, "s\n").unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&oidc_secret, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        let oidc = "[oidc]\nissuer = \"https://127.0.0.1:5556/dex\"\nclient_id = \"salsa\"\n\
                    client_secret_file = \"oidc-secret\"\n";
        let parse = |mode: Mode, embed: &str| {
            let base = if mode == Mode::Dev {
                String::new()
            } else {
                oidc.to_owned()
            };
            Config::parse_mode(&format!("{base}[embed]\n{embed}"), dir.path(), mode)
        };
        let err = |mode: Mode, embed: &str| format!("{:#}", parse(mode, embed).unwrap_err());
        // Without the table, nothing embeds Salsa.
        assert_eq!(Config::parse("", Path::new(".")).unwrap().embed, None);
        // Exact origins as browsers serialize them; principals by name.
        let ok = parse(
            Mode::Login,
            "origins = [\"https://portal.example.com\", \"http://localhost:8453\", \
             \"https://a.example:8443\", \"http://127.0.0.1:9\", \"http://[::1]:7\"]\n\
             principals = [\"portal\", \"crm-2\"]\n",
        )
        .unwrap()
        .embed
        .unwrap();
        assert_eq!(ok.origins.len(), 5);
        assert!(ok.lists_origin("http://localhost:8453"));
        assert!(!ok.lists_origin("http://localhost:8454"));
        assert!(
            !ok.lists_origin("HTTP://LOCALHOST:8453"),
            "exact, as browsers send it"
        );
        assert!(ok.lists_principal("portal") && !ok.lists_principal("dev"));
        // --dev's only principal is dev.
        let dev = parse(
            Mode::Dev,
            "origins = [\"http://localhost:8453\"]\nprincipals = [\"dev\"]\n",
        )
        .unwrap()
        .embed
        .unwrap();
        assert_eq!(dev.principals, ["dev"]);
        let e = err(
            Mode::Dev,
            "origins = [\"http://localhost:8453\"]\nprincipals = [\"portal\"]\n",
        );
        assert!(
            e.contains("[embed] principals") && e.contains("\"portal\"") && e.contains("dev"),
            "{e}"
        );
        // Each origin refusal names the key and the value, and says why.
        let one = |origin: &str| {
            err(
                Mode::Login,
                &format!("origins = [\"{origin}\"]\nprincipals = [\"portal\"]\n"),
            )
        };
        for (origin, why) in [
            ("https://a.example/", "has a path"),
            ("https://a.example/app", "has a path"),
            ("https://a.example?x=1", "has a query"),
            ("https://a.example#x", "has a fragment"),
            ("https://u@a.example", "has userinfo"),
            ("https://*.example", "has a wildcard"),
            ("*", "scheme"),
            ("ftp://a.example", "scheme"),
            ("a.example", "scheme"),
            ("https://A.example", "uppercase"),
            ("https://a.example:443", "default port"),
            ("http://localhost:80", "default port"),
            ("https://a.example:0", "port"),
            ("https://a.example:99999", "port"),
            ("https://a.example:x", "port"),
            ("http://a.example", "http on a host"),
            ("http://192.168.1.2:8000", "http on a host"),
            ("https://", "no host"),
            // A bracketed host is an IPv6 address: nothing else, as the frame's CSP carries it.
            ("https://[a; report-uri x]", "isn't a DNS name"),
            ("https://[::1 ]", "isn't a DNS name"),
            ("https://[]", "isn't a DNS name"),
        ] {
            let e = one(origin);
            assert!(
                e.contains("[embed] origins")
                    && e.contains(&format!("{origin:?}"))
                    && e.contains(why),
                "{origin}: {e}"
            );
            assert!(e.contains("scheme://host[:port]"), "{origin}: {e}");
        }
        let e = err(
            Mode::Login,
            "origins = [\"https://a.example\", \"https://a.example\"]\nprincipals = [\"portal\"]\n",
        );
        assert!(
            e.contains("[embed] origins")
                && e.contains("\"https://a.example\"")
                && e.contains("twice"),
            "{e}"
        );
        // Principals: the name rule, once each.
        for bad in ["Portal", "-portal", "", "a b"] {
            let e = err(
                Mode::Login,
                &format!("origins = [\"https://a.example\"]\nprincipals = [\"{bad}\"]\n"),
            );
            assert!(
                e.contains("[embed] principals") && e.contains(&format!("{bad:?}")),
                "{bad}: {e}"
            );
        }
        let e = err(
            Mode::Login,
            "origins = [\"https://a.example\"]\nprincipals = [\"p\", \"p\"]\n",
        );
        assert!(
            e.contains("[embed] principals") && e.contains("twice"),
            "{e}"
        );
        // Both keys, 1–32 strings each, and no other key.
        for (embed, want) in [
            (
                "origins = [\"https://a.example\"]\n",
                "needs both origins and principals",
            ),
            (
                "principals = [\"p\"]\n",
                "needs both origins and principals",
            ),
            (
                "origins = []\nprincipals = [\"p\"]\n",
                "[embed] origins lists 0 values",
            ),
            (
                "origins = \"https://a.example\"\nprincipals = [\"p\"]\n",
                "[embed] origins is",
            ),
            (
                "origins = [1]\nprincipals = [\"p\"]\n",
                "[embed] origins: Integer(1)",
            ),
            (
                "origins = [\"https://a.example\"]\nprincipals = []\n",
                "[embed] principals lists 0 values",
            ),
            (
                "origins = [\"https://a.example\"]\nprincipals = [\"p\"]\nframe = true\n",
                "no key \"frame\"",
            ),
        ] {
            let e = err(Mode::Login, embed);
            assert!(e.contains(want), "{embed}: {e}");
        }
        let many: Vec<String> = (0..33)
            .map(|i| format!("\"https://a{i}.example\""))
            .collect();
        let e = err(
            Mode::Login,
            &format!("origins = [{}]\nprincipals = [\"p\"]\n", many.join(", ")),
        );
        assert!(
            e.contains("[embed] origins lists 33 values") && e.contains("1 to 32"),
            "{e}"
        );
        let names: Vec<String> = (0..33).map(|i| format!("\"p{i}\"")).collect();
        let e = err(
            Mode::Login,
            &format!(
                "origins = [\"https://a.example\"]\nprincipals = [{}]\n",
                names.join(", ")
            ),
        );
        assert!(e.contains("[embed] principals lists 33 values"), "{e}");
    }
}

#[cfg(test)]
mod websocket_tests {
    use std::path::Path;

    use salsa_control::inventory::{HeaderRef, TargetInput, WebSocket};

    use super::*;

    const PIN: &str = "SHA256:R5rP/6FhSz8C0UPf7ZfNM2/KxLPVSQBgzSlJvvO4kIg";
    const CERT: &str = "ab0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcd";

    fn input(kind: TargetKind) -> TargetInput {
        TargetInput {
            group: None,
            client: false,
            client_of: None,
            name: "w".into(),
            kind,
            host: None,
            port: None,
            url: Some("wss://Sbx.Test:8443/websockify?t=1".into()),
            headers: vec!["e2b-traffic-access-token=ws-token".into()],
            user: if kind == TargetKind::Ssh {
                "u".into()
            } else {
                String::new()
            },
            host_key_sha256: (kind == TargetKind::Ssh).then(|| PIN.into()),
            host_ca: None,
            max_sessions: None,
            sudo_path: None,
            password_ref: None,
            osc52: None,
            osc8_schemes: None,
            roles: Vec::new(),
            tags: Vec::new(),
            cert_sha256: Some(CERT.to_ascii_uppercase()),
            cert_ca: None,
            clipboard: None,
            clipboard_max_bytes: None,
            clipboard_formats: None,
            clipboard_max_image_bytes: None,
            files: None,
            files_via: None,
            class: None,
            audio: None,
            session_hosts: Vec::new(),
            rdp_login: Default::default(),
        }
    }

    fn cli(f: impl FnOnce(&mut TargetInput)) -> Result<Target, salsa_control::inventory::Refusal> {
        let mut i = input(TargetKind::Vnc);
        f(&mut i);
        i.check_cli().map(|e| e.target)
    }

    fn config(table: &str) -> Result<Target, String> {
        Config::parse(table, Path::new("."))
            .map(|c| c.targets.into_iter().next().unwrap())
            .map_err(|e| format!("{e:#}"))
    }

    /// Proxmox consoles: `[[target]]` takes a console's terminal with no SSH account, and a VM's
    /// screen with no password secret.
    #[test]
    fn a_proxmox_console_in_the_config() {
        let console = |kind: &str, guest: &str, more: &str| {
            config(&format!(
                "[[target]]\nname = \"c\"\nkind = \"{kind}\"\n\
                 url = \"wss://pve.test:8006/api2/json/nodes/pve1/{guest}/vncwebsocket\"\n\
                 cert_sha256 = \"{CERT}\"\nheaders = {{ Authorization = \"pve-token\" }}\n{more}"
            ))
        };
        let ct = console("ssh", "lxc/101", "").unwrap();
        assert_eq!(
            (
                ct.kind,
                ct.ssh.host.as_str(),
                ct.ssh.port,
                ct.ssh.user.as_str()
            ),
            (TargetKind::Ssh, "pve.test", 8006, "")
        );
        assert_eq!(ct.ssh.host_trust, salsa_ipc::HostTrust::Pin(String::new()));
        assert_eq!(ct.files, salsa_control::inventory::Files::Off);
        assert_eq!(
            ct.websocket.as_ref().unwrap().headers,
            [HeaderRef {
                name: "Authorization".into(),
                secret: Some("pve-token".into())
            }]
        );
        // As the CLI's checks make it.
        let mut cli = input(TargetKind::Ssh);
        cli.name = "c".into();
        cli.url = Some("wss://pve.test:8006/api2/json/nodes/pve1/lxc/101/vncwebsocket".into());
        cli.headers = vec!["Authorization=pve-token".into()];
        (cli.user, cli.host_key_sha256) = (String::new(), None);
        assert_eq!(cli.check().unwrap().target, ct);
        let vm = console("vnc", "qemu/100", "").unwrap();
        assert_eq!((vm.kind, vm.password_ref), (TargetKind::Vnc, None));
        for (kind, guest, more, want) in [
            (
                "ssh",
                "lxc/101",
                "user = \"root\"\n",
                "target \"c\": user is for a target with SSH: a Proxmox console's terminal",
            ),
            (
                "ssh",
                "qemu/100",
                &format!("host_key_sha256 = \"{PIN}\"\n") as &str,
                "target \"c\": host_key_sha256 is for a target with SSH",
            ),
            (
                "ssh",
                "lxc/101",
                "max_sessions = 4\n",
                "target \"c\": max_sessions is for a target with SSH",
            ),
            (
                "ssh",
                "lxc/101",
                "password_ref = \"pw\"\n",
                "target \"c\": password_ref is for a target with SSH",
            ),
            (
                "vnc",
                "lxc/101",
                "",
                "target \"c\": url is a Proxmox container's console, which opens as a terminal",
            ),
            (
                "vnc",
                "qemu/100",
                "password_ref = \"pw\"\n",
                "target \"c\": password_ref is for a VNC server's own password",
            ),
        ] {
            let e = console(kind, guest, more).unwrap_err();
            assert!(e.contains(want), "{kind} {guest} {more}: {e}");
        }
    }

    /// A WebSocket target's URL, headers and pin, the kinds, the CLI's
    /// conflicts, the reserved prefix, and `[[target]]`'s keys.
    #[test]
    fn websocket_targets_validate_url_headers_and_pin() {
        // The CLI: ssh and vnc, the row's host and port from the URL, the pin lowercased.
        let want_ws = WebSocket {
            url: "wss://sbx.test:8443/websockify?t=1".into(),
            headers: vec![HeaderRef {
                name: "e2b-traffic-access-token".into(),
                secret: Some("ws-token".into()),
            }],
            cert_sha256: Some(CERT.into()),
        };
        for kind in [TargetKind::Ssh, TargetKind::Vnc] {
            let t = input(kind).check().unwrap().target;
            assert_eq!(t.kind, kind);
            assert_eq!((t.ssh.host.as_str(), t.ssh.port), ("sbx.test", 8443));
            assert_eq!(t.websocket.as_ref(), Some(&want_ws));
            assert_eq!(t.listed_cert_sha256(), Some(CERT));
            assert_eq!(t.sandbox, None);
        }
        // The default port and path; no pin (the web PKI); an IPv6 literal.
        let t = cli(|i| {
            i.url = Some("wss://[2001:db8::1]".into());
            i.cert_sha256 = None;
            i.headers.clear();
        })
        .unwrap();
        assert_eq!((t.ssh.host.as_str(), t.ssh.port), ("2001:db8::1", 443));
        let ws = t.websocket.unwrap();
        assert_eq!(
            (ws.url.as_str(), ws.cert_sha256, ws.headers.len()),
            ("wss://[2001:db8::1]/", None, 0)
        );
        // Refusals, with their messages.
        let refused = |f: Box<dyn FnOnce(&mut TargetInput)>| cli(f).unwrap_err();
        let msg = |f: Box<dyn FnOnce(&mut TargetInput)>| refused(f).message;
        for (url, why) in [
            ("ws://h/", "its scheme must be wss"),
            ("http://h/", "its scheme must be wss"),
            ("wss://u:p@h/", "a user or password"),
            ("wss://h/#x", "a fragment"),
            ("wss://h:0/", "the port \"0\""),
            ("wss://h_1/", "must be a DNS name"),
            ("wss://1.2.3/", "a name's last label can't be a number"),
        ] {
            let m = msg(Box::new(move |i| i.url = Some(url.into())));
            assert_eq!(
                m,
                format!(
                    "--url: the url must be wss://HOST[:PORT]/PATH: {}",
                    m.split_once("PATH: ").unwrap().1
                )
            );
            assert!(m.contains(why), "{url}: {m}");
        }
        assert!(
            msg(Box::new(
                |i| i.url = Some(format!("wss://h/{}", "a".repeat(2048)))
            ))
            .contains("more than 2048")
        );
        // The kinds: an rdp target can't.
        let mut rdp = input(TargetKind::Rdp);
        rdp.user = "u".into();
        rdp.password_ref = Some("p".into());
        assert_eq!(
            rdp.check().unwrap_err(),
            "an rdp target can't be reached over WebSocket"
        );
        // --url with --host or --port is a usage error; neither is too.
        let r = refused(Box::new(|i| i.host = Some("h".into())));
        assert!(r.usage);
        assert_eq!(r.message, "give --url or --host and --port, not both");
        assert!(refused(Box::new(|i| i.port = Some(1))).usage);
        let r = refused(Box::new(|i| {
            i.url = None;
            i.headers.clear();
            i.cert_sha256 = None;
        }));
        assert!(r.usage);
        assert_eq!(r.message, "--host and --port are required, or --url");
        // --header and --cert-sha256 without --url.
        assert_eq!(
            msg(Box::new(|i| {
                i.url = None;
                i.host = Some("h".into());
                i.port = Some(5900);
                i.cert_sha256 = None;
            })),
            "--header is for --url targets"
        );
        // Without --url, a vnc target's --cert-sha256 is its VNC server's (VeNCrypt), not the
        // WebSocket's.
        let t = cli(|i| {
            i.url = None;
            i.host = Some("h".into());
            i.port = Some(5900);
            i.headers.clear();
        })
        .unwrap();
        assert_eq!((t.websocket.is_none(), t.cert_sha256()), (true, Some(CERT)));
        // Headers: the form, the token rule, the reserved names, duplicates, eight at most, refs.
        for (header, why) in [
            ("no-equals", "must be NAME=SECRET_REF"),
            ("Host=r", "the header Host is the WebSocket upgrade's own"),
            (
                "origin=r",
                "the header origin is the WebSocket upgrade's own",
            ),
            ("Sec-WebSocket-Protocol=r", "is the WebSocket upgrade's own"),
            ("Content-Length=r", "is the WebSocket upgrade's own"),
            ("bad name=r", "must be an HTTP token"),
            (
                "x=Bad Ref",
                "--header: x's value is \"Bad Ref\"; it must be a vault secret's name",
            ),
        ] {
            let m = msg(Box::new(move |i| i.headers = vec![header.into()]));
            assert!(m.contains(why), "{header}: {m}");
        }
        assert!(
            msg(Box::new(
                |i| i.headers = vec!["X-A=a".into(), "x-a=b".into()]
            ))
            .contains("the header x-a is given twice")
        );
        let nine: Vec<String> = (0..9).map(|n| format!("x-{n}=r{n}")).collect();
        assert!(msg(Box::new(move |i| i.headers = nine)).contains("at most 8"));
        let eight: Vec<String> = (0..8).map(|n| format!("x-{n}=r{n}")).collect();
        assert_eq!(
            cli(move |i| i.headers = eight)
                .unwrap()
                .websocket
                .unwrap()
                .headers
                .len(),
            8
        );
        // The pin's form.
        assert!(
            msg(Box::new(|i| i.cert_sha256 = Some("abc".into())))
                .starts_with("--cert-sha256 must be the certificate's SHA-256")
        );
        // The reserved prefix, for --url targets and the others.
        assert_eq!(
            msg(Box::new(|i| i.name = "sbx-mine".into())),
            "names that start sbx- are agents' sandbox targets"
        );
        let mut plain = input(TargetKind::Ssh);
        plain.name = "sbx-x".into();
        (plain.url, plain.host, plain.port) = (None, Some("h".into()), Some(22));
        (plain.headers, plain.cert_sha256) = (Vec::new(), None);
        assert_eq!(
            plain.check().unwrap_err(),
            "names that start sbx- are agents' sandbox targets"
        );

        // [[target]]: url, headers (a table) and cert_sha256, with host and port absent.
        let t = config(&format!(
            "[[target]]\nname = \"dev-ssh-ws\"\nkind = \"ssh\"\nurl = \"wss://localhost:9443/\"\n\
             user = \"dev\"\nhost_key_sha256 = \"{PIN}\"\ncert_sha256 = \"{CERT}\"\n\
             headers = {{ \"e2b-traffic-access-token\" = \"dev-ws-token\" }}\n"
        ))
        .unwrap();
        assert_eq!((t.ssh.host.as_str(), t.ssh.port), ("localhost", 9443));
        assert_eq!(
            t.websocket,
            Some(WebSocket {
                url: "wss://localhost:9443/".into(),
                headers: vec![HeaderRef {
                    name: "e2b-traffic-access-token".into(),
                    secret: Some("dev-ws-token".into())
                }],
                cert_sha256: Some(CERT.into()),
            })
        );
        let t = config("[[target]]\nname = \"v\"\nkind = \"vnc\"\nurl = \"wss://h/w\"\n").unwrap();
        assert_eq!(t.websocket.unwrap().url, "wss://h/w");
        for (table, want) in [
            (
                "[[target]]\nname = \"v\"\nkind = \"vnc\"\nurl = \"ws://h/\"\n",
                "target \"v\": url: the url must be wss://HOST[:PORT]/PATH: its scheme must be wss",
            ),
            (
                "[[target]]\nname = \"v\"\nkind = \"vnc\"\nurl = \"wss://h/\"\nhost = \"h\"\n",
                "target \"v\": give url, or host and port, not both",
            ),
            (
                "[[target]]\nname = \"v\"\nkind = \"vnc\"\nurl = \"wss://h/\"\nport = 1\n",
                "target \"v\": give url, or host and port, not both",
            ),
            (
                "[[target]]\nname = \"v\"\nkind = \"vnc\"\nhost = \"h\"\nport = 1\nheaders = { x = \"r\" }\n",
                "target \"v\": headers is for url targets",
            ),
            (
                "[[target]]\nname = \"v\"\nkind = \"vnc\"\nhost = \"h\"\nport = 1\ncert_sha256 = \"00\"\n",
                "target \"v\": cert_sha256 must be the certificate's SHA-256",
            ),
            (
                "[[target]]\nname = \"v\"\nkind = \"vnc\"\nurl = \"wss://h/\"\nheaders = { Host = \"r\" }\n",
                "target \"v\": headers: the header Host is the WebSocket upgrade's own",
            ),
            (
                "[[target]]\nname = \"v\"\nkind = \"vnc\"\nurl = \"wss://h/\"\nheaders = { x = 1 }\n",
                "target \"v\": headers: x's value is Integer(1); it must be a vault secret's name",
            ),
            (
                "[[target]]\nname = \"v\"\nkind = \"vnc\"\nurl = \"wss://h/\"\nheaders = { x = \"Bad\" }\n",
                "target \"v\": headers: x's value is \"Bad\"; it must be a vault secret's name",
            ),
            (
                "[[target]]\nname = \"v\"\nkind = \"vnc\"\nurl = \"wss://h/\"\ncert_sha256 = \"zz\"\n",
                "target \"v\": cert_sha256 must be the certificate's SHA-256",
            ),
            (
                "[[target]]\nname = \"r\"\nkind = \"rdp\"\nurl = \"wss://h/\"\n",
                "target \"r\": url: an rdp target can't be reached over WebSocket",
            ),
            (
                "[[target]]\nname = \"sbx-v\"\nkind = \"vnc\"\nhost = \"h\"\nport = 1\n",
                "target \"sbx-v\": names that start sbx- are agents' sandbox targets",
            ),
        ] {
            let e = config(table).unwrap_err();
            assert!(e.contains(want), "{table}: {e}");
        }
    }
}

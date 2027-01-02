# Configuration and CLI reference

For the operator who knows what they are looking for: every flag of `salsa serve`, every table of
the config file with its keys, defaults and ranges, and every command of the `salsa` CLI. Each
entry links the page that explains it. [Running Salsa](operator.md) is the way in.

`salsa COMMAND --help` prints the same flags with more words, from the binary you run.

## `salsa serve`

| Flag | Environment | Default | What it sets |
|---|---|---|---|
| `--public-url URL` | `SALSA_PUBLIC_URL` | none: required | The URL browsers use. Its host is a name, never an address, and is what passkeys are bound to. `https`, or `http://localhost[:PORT]` on a loopback `--listen` (or with `--container`). |
| `--listen ADDR` | | `127.0.0.1:8443` | The address to listen on, TCP and, for WebTransport, UDP with the same number. |
| `--state-dir DIR` | | `$XDG_STATE_HOME/salsa` | [The state directory](operator.md#the-state-directory). |
| `--config PATH` | | none | The config file, below. |
| `--acme DIRECTORY` | `SALSA_ACME` | none | Get the public URL's certificate from an ACME server: `letsencrypt`, `letsencrypt-staging`, or a directory's https URL. Not with `[tls]`, and not for a node of a cluster. |
| `--acme-email EMAIL` | `SALSA_ACME_EMAIL` | none | The ACME account's contact. |
| `--acme-ca-file FILE` | `SALSA_ACME_CA_FILE` | none | The CA of a private ACME server's own TLS. |
| `--webtransport MODE` | `SALSA_WEBTRANSPORT` | `on` | `off` for a front that passes only TCP. |
| `--container` | | off | Salsa runs in a container whose runtime publishes its port: the image's command sets it ([Salsa in a container](operator.md#salsa-in-a-container)). |
| `--join TOKEN` | | none | Join an instance as a new node, with a token from `salsa node token` ([Adding a node](operator-cluster.md#adding-a-node)). |
| `--instance-file FILE` | `SALSA_INSTANCE_FILE` | none | Start from the instance's file ([Adding a node](operator-cluster.md#adding-a-node)). |
| `--session-linger MS` | | `60000` | How long a session with no connected viewer lives before it ends. A dropped connection resumes its session meanwhile. |
| `--lease-idle MS` | | `600000` | How long a person who took an agent's session over may send it no input before it goes back to the agent; `0` never hands it back. |
| `--first-frame-timeout MS` | | `5000` | How long a new session connection may take to send its first message. |
| `--log-max-mb N` | | none | Once the log's file is over N megabytes (1 to 100000), what it holds moves to `FILE.1`. For a log nothing else rotates: standard error must be a file opened to append (`2>>FILE`). |
| `--dev` | | off | Development mode: no sign-in, loopback addresses only. Never for a server people use ([Developing Salsa](../development.md)). |
| `--web-root DIR` | | none | Serve the web client from a Vite build in DIR instead of the one built in: for developing the web client. |

It prints one JSON line on stdout when it listens,
`{"event":"listening","url":…,"swp":…,"webtransport":…,"pid":…,"version":"0.2.0"}`, and logs to
stderr, at `info` unless `RUST_LOG` says otherwise (`RUST_LOG=debug`). `GET /healthz` answers `ok` while it serves, and `GET /readyz` also says whether the node
takes new work ([Draining a node](operator-cluster.md#draining-a-node)).

## The config file

A TOML file, named with `--config`. It is optional, and so is every table in it. An unknown table
or key is refused at the start, by name. A relative path in it is relative to the config file's
directory.

A **secret file** below is a file whose first line is the secret, with no permission for its
group or for others (`chmod 600`). A **name** is 1 to 63 of `a-z`, `0-9` and `-`, not starting
with `-`.

### Signing in and admins

| Table | Key | Default | Notes |
|---|---|---|---|
| `[oidc]` | `issuer` | required | The identity provider's https URL ([First run](operator.md#first-run)). |
| | `client_id` | required | |
| | `client_secret_file` | required | A secret file. |
| | `scopes` | `["openid", "email", "profile"]` | Must include `openid`. |
| | `ca_file` | none | The provider's CA, when the web PKI doesn't vouch for it. |
| `[login]` | `session_ttl_s` | `43200` | How long a sign-in lasts: 300 to 604800. |
| `[admin]` | `roles` | `["admin"]` | The roles whose holders are admins: 1 to 16 ([People and roles](operator.md#people-and-roles)). |
| | `sysadmin_roles` | none | Admins of the settings alone. |
| | `approver_roles` | none | People who confirm others' agents' held actions. |
| | `step_up` | `true` | Whether risky changes, and seeing someone else's screen, need a recent passkey. |
| | `unlisted_watch` | `false` | Whether an admin may watch a session without being listed in it (audited as `session.watched_unlisted`). |
| `[oauth]` | `cimd` | `true` | Whether MCP clients may register themselves by a Client ID Metadata Document ([Hosted MCP clients](../agent-reference.md#hosted-mcp-clients)). |
| | `ca_file` | none | A CA trusted for fetching those documents. |
| `[[mcp.client]]` | `name` | required | An MCP client by name, 1 to 128 bytes. |
| | `max_wait_ms` | required | The longest wait a call of that client's may ask for: 1000 to 25000. |

### The listener, certificates and the network

| Table | Key | Default | Notes |
|---|---|---|---|
| `[tls]` | `cert_file`, `key_file` | both required | The certificate and its key (mode 0600). Not with `--acme` ([For others](operator.md#for-others-a-name-and-a-certificate)). |
| `[dialer]` | `allow_loopback` | `false` | `true` lets connections reach Salsa's own host's `127.0.0.1`. |
| `[pre_auth]` | `per_address` | `64` | [Connections before sign-in](operator-upkeep.md#connections-before-sign-in): 1 to 1000000. |
| | `quic_retry_above` | `256` | 0 to 1000000. |
| | `uncapped` | `["127.0.0.1", "::1"]` | Addresses (not ranges) no cap applies to. |
| `[files]` | `max_bytes` | none | The largest file people may move, in bytes; without it, any size. |
| | `part_bytes` | `8388608` | The largest part of an upload, 262144 to 67108864. Each part is a request of its own: a proxy in front of Salsa must let a body this large through. |
| | `links` | `true` | Whether a desktop with no other way for files has a [short address](../design/security.md#a-file-address) for them, which its own browser opens with no sign-in. |
| `[resync]` | `events_per_s` | `50` | How fast sessions resume after an edge starts again: 1 to 100000 ([When a process dies](operator-upkeep.md#when-a-process-dies)). |
| | `bytes_per_s` | `50000000` | 100000 to 100000000000. |
| `[sandboxes]` | `domains`, `cidrs` | `[]` | Where agents' own sandbox targets may be: at most 64 each ([WebSocket targets and sandboxes](../server-reference.md#websocket-targets-and-sandboxes)). |
| | `max_ttl_s` | `86400` | The longest one may stay: 60 to 604800. |
| `[embed]` | `origins` | required | The origins whose pages may embed Salsa: 1 to 32 ([Embedding Salsa in another site](../server-reference.md#embedding-salsa-in-another-site)). |
| | `principals` | required | The service principals whose backends mint embed tickets: 1 to 32. |
| `[guacamole_json]` | `secret_key_file` | required | [Guacamole's encrypted JSON](operator-guacamole-json.md). |
| | `trusted_networks` | `[]` (anywhere) | |
| | `domains`, `cidrs` | `[]` (nowhere) | |
| | `allow_no_expiry` | `false` | |
| `[client]` | `downloads` | `share/salsa-client` beside the binary's `bin/` | The directory of the Salsa client's builds ([The Salsa client](operator-clients.md)). |

### Sessions, recordings and agents

| Table | Key | Default | Notes |
|---|---|---|---|
| `[ssh]` | `cert_ttl_s` | `3600` | How long a session's SSH certificate lasts: 6 to 3600 ([Targets and certificates](../homelab.md#targets-and-certificates)). |
| | `prompt_timeout_s` | `60` | How long a person has to answer a host's prompt: 5 to 600. |
| `[rdp]` | `h264_decoder` | none | Only `"openh264"`, and only in a build with the cargo feature `h264` ([Build from source](operator.md#build-from-source)). |
| `[recording]` | `mode` | `"best_effort"` | Or `"fail_closed"`: a session freezes when its recording can't be written ([Recordings](../recordings.md#recordings)). |
| | `input` | `false` | Whether what people type is recorded. |
| | `freeze_after_s` | `30` | 5 to 300. |
| | `auditor_role` | `"auditor"` | The role that reads every recording and the audit log. |
| | `agent_rate` | `"paced"` | Or `"full_rate"` (the default with `fail_closed`): [what recordings take](operator-records.md#what-recordings-take). |
| | `audit_track` | `false` | |
| | `checkpoints` | `true` | |
| `[[witness]]` | `name`, `kind` | required | At most 8. `kind` is `"file"` (with `path`) or `"webhook"` (with `url`, and `ca_file`) ([Anchors, witnesses and the audit log](../recordings.md#anchors-witnesses-and-the-audit-log)). |
| `[storage]` | `bucket_url`, `region`, `access_key_id`, `secret_access_key_file`, `retain` | required | [Recordings in a bucket](operator-records.md#recordings-in-a-bucket). `retain` is 1m to 100y. |
| | `prefix` | `""` | Ends in `/`. |
| | `ca_file` | none | |
| `[policy]` | `confirm_ttl_s` | `300` | How long a held action waits for its confirmation: 10 to 3600 ([Agent policy and confirmations](../agent-reference.md#agent-policy-and-confirmations)). |
| `[limits]` | `calls_per_minute` | `1200` | Each agent's: 1 to 100000 ([Stopping agents and limiting them](../agent-reference.md#stopping-agents-and-limiting-them)). |
| | `sessions` | `40` | 1 to 1000. |
| | `jobs` | `64` | 1 to 10000. |
| | `runs` | `16` | A person's agent runs at once: 1 to 1000. |
| | `run_wait_s` | `604800` | 60 to 2592000. |
| | `run_provider_wait_s` | `600` | 10 to 86400. |
| | `run_unanswered_s` | `86400` | 0 to 2592000. |
| | `run_checks_per_s` | `200` | 1 to 100000. |
| `[budget]` | `desktops` | one per 256 MiB of memory, at least 4 | The desktops this node opens at once: 1 to 10000 ([The frame budget](../server-reference.md#the-frame-budget)). |
| | `encode_units` | 9 per CPU | 1 to 1000000. |
| | `lean_launch` | `true` | |
| `[x_displays]` | `TARGET` | | `":N"`, `"SSH_TARGET:N"` or `"SSH_TARGET:windows"`: at most 256 ([Window titles for the policy](operator-agents.md#window-titles-for-the-policy)). |
| `[dlp]` | `url` | required | A webhook that decides each clipboard and file transfer of a desktop ([Keyboard and clipboard](../desktops.md#keyboard-and-clipboard)). |
| | `ca_file` | none | |
| | `timeout_ms` | `2000` | 100 to 10000. |
| | `send` | `"content"` | Or `"digest"`. |

### Notifications and chat

All of these are in [Agents: providers, notifications and chat](operator-agents.md).

| Table | Key | Default | Notes |
|---|---|---|---|
| `[notify]` | `push_services` | `[]` | Push services on private addresses: at most 8 origins. |
| `[smtp]` | `host`, `from` | required | |
| | `security` | `"starttls"` | Or `"tls"`, `"none"`. |
| | `port` | 587, 465 or 25, by `security` | |
| | `user`, `password_file` | none | Together; not with `security = "none"`. |
| `[teams]` | `app_id`, `app_password_file` | required | |
| | `tenant` | `"botframework.com"` | |
| | `other_recipients` | `[]` | At most 100 addresses or domains; needs a `tenant` of your own. |
| | `agent_words` | `true` | |
| `[slack]` | `bot_token_file`, `signing_secret_file` | required | |
| | `agent_words` | `true` | |
| `[discord]` | `application_id`, `public_key`, `bot_token_file` | required | |
| | `agent_words` | `true` | |
| `[[webhook]]` | `principal`, `url`, `secret_file` | required | At most 16 ([A program of a principal's, called back](../server-reference.md#a-program-of-a-principals-called-back)). |
| | `ca_file` | none | |
| | `server` | `false` | `true` also sends the server's own news, such as `server.disk`. |

### Audit export and telemetry

Both are in [Recordings, the audit log and telemetry](operator-records.md).

| Table | Key | Default | Notes |
|---|---|---|---|
| `[siem]` | `host` | | A syslog receiver over TLS. One of `host` and `otlp`. |
| | `port` | `6514` | With `host`. |
| | `otlp` | | An OTLP collector's https base URL. |
| | `ca_file` | none | |
| `[telemetry]` | `otlp` | required | An OTLP collector's https base URL. |
| | `ca_file` | none | |
| | `interval_s` | `60` | 1 to 3600. |

### The store, nodes and the outage model

| Table | Key | Default | Notes |
|---|---|---|---|
| `[store]` | `path` | `salsa.db` in the state directory | A SQLite file elsewhere. One of `path` and `url`. |
| | `url` | | `postgres://USER@HOST[:PORT]/DATABASE`, with no password in it ([The store on Postgres](operator-cluster.md#the-store-on-postgres)). |
| | `password_file` | none | With `url`. |
| | `ca_file` | none | With `url`: turns TLS on. |
| | `connections` | `6` | With `url`: 1 to 64. |
| `[node]` | `name` | the machine's name and four hex digits | A name ([Nodes](operator-cluster.md#nodes)). |
| | `address` | the listener's | `HOST:PORT`, where the other nodes reach this one. |
| | `url` | none | This node's own public URL, `https://HOST[:PORT]`. |
| `[outage]` | `stale_after_s` | `300` | 5 to 3600 ([When the server can't read its revocations](operator-upkeep.md#when-the-server-cant-read-its-revocations)). |
| | `locking` | `"lease"` | Or `"fail_closed"`. |
| | `lease_s` | `14400` | 10 to 86400, and more than `stale_after_s`. |

### Sandboxes and the GPU

`salsa serve` itself reads these, at its start. [Sandboxes, uids and
cgroups](../server-reference.md#sandboxes-uids-and-cgroups) and [GPU
encoding](../server-reference.md#gpu-encoding) explain them.

| Table | Key | Default | Notes |
|---|---|---|---|
| `[compartments]` | `user` | required | Required when `salsa serve` runs as root, refused otherwise. An account that isn't root's, and owns the state directory. |
| | `adapter_uids` | required | `"FIRST-LAST"`: the uids sessions' processes run as. |
| `[cgroups.CLASS]` | `memory_max_mib` | by class | CLASS is `terminal`, `agent`, `full`, `lean`, `frame`, `encode` or `broker`. 16 to 65536. |
| | `pids_max` | by class | 8 to 4096. |
| | `cpu_percent` | by class | 5 to 6400. |
| `[gpu]` | `backend` | required | `"nvenc"`. |
| | `device` | `0` | 0 to 15. |
| | `sessions` | `20` | 1 to 1024. |
| | `preset` | `"p1"` | `p1` to `p7`. |
| | `driver_dir` | none | An absolute directory that holds `libcuda.so.1`. |

The classes' defaults:

| Class | `memory_max_mib` | `pids_max` | `cpu_percent` |
|---|---|---|---|
| `terminal`, `full`, `lean` | 128 | 32 | 100 |
| `agent` | 256 | 32 | 100 |
| `frame` | 384 | 16 | 100 |
| `encode` | 1024 | 16 | 200 |
| `broker` | 2048 | 256 | 400 |

### What the config file doesn't hold

Connections, their secrets, people's roles, the agents' policy and model providers are in the
store, set in the app or with the CLI below: not in the config. The mail server is set in the app
too, unless `[smtp]` gives one. `[[target]]`,
`[terminal]` and `[jobs]` are read with `--dev` alone.

## The CLI

Most commands work on a server's state directory, on its host, beside the running server:
`--state-dir DIR` (else `$SALSA_STATE_DIR`, else `salsa serve`'s default), and `--config FILE` when
the config's `[store]` puts the store elsewhere. In the container image neither is needed: `docker
exec salsa salsa user list`.

**Setting a server up**

| Command | What it does |
|---|---|
| `salsa serve` | Run the server ([above](#salsa-serve)). |
| `salsa cert NAME --out DIR` | Make a certificate for a name no public authority sees, with the authority to trust ([A certificate for a private name](operator.md#a-certificate-for-a-private-name)). |
| `salsa ca show` | Print the SSH user CA that hosts trust ([Terminals: SSH targets](operator.md#terminals-ssh-targets)). |
| `salsa seccomp-profile` | Print the container's seccomp profile ([The full sandbox](operator.md#the-full-sandbox)). |
| `salsa healthcheck` | Exit 0 when `salsa serve` answers `/healthz` on this machine (`--addr`, `127.0.0.1:8443` by default). |
| `salsa version` | Print the version, and whether the web client is built in. |
| `salsa licences [NAME]` | Print `LICENSE`, `NOTICE` and `THIRD-PARTY-NOTICES`, or one of them. |

**Connections and secrets**

| Command | What it does |
|---|---|
| `salsa target add`, `list`, `remove` | The connections, with their roles, tags and folder. `--agent-file` works on a running server from another machine ([People and roles](operator.md#people-and-roles)). |
| `salsa secret set`, `list`, `remove` | The vault: a secret is read from stdin, bound to the targets it may be sent to, and never printed. |
| `salsa rdp probe TARGET` | Connect to an RDP target as a session would, and report what it supports ([Probing a host](../desktops.md#probing-a-host)). |
| `salsa import guacamole` | Import Apache Guacamole's connections, users and groups ([Moving from Guacamole](admin.md#moving-from-guacamole)). |
| `salsa target code`, `key add`/`list`/`revoke`, `waiting`, `admit`, `refuse` | Enrolling computers that run [the Salsa client](operator-clients.md). |
| `salsa target updates show`, `set`, `sign` | [Updating a fleet's clients](operator-clients.md#updating-a-fleets-clients). |

**People and agents**

| Command | What it does |
|---|---|
| `salsa user grant`, `revoke`, `list` | Roles by email, and who has signed in. |
| `salsa user link [EMAIL]` | A link that adds a passkey to a local account and signs its person in, once, within a day. |
| `salsa principal keygen`, `add`, `remove`, `grant`, `revoke`, `list`, `check` | Service principals: agents and programs that sign in with a key of their own. |
| `salsa client add`, `remove`, `list` | Hosted MCP clients that sign in with OAuth ([Hosted MCP clients](../agent-reference.md#hosted-mcp-clients)). |
| `salsa provider set`, `list`, `remove`, `kinds` | [Model providers](operator-agents.md#model-providers). |
| `salsa policy schema`, `show`, `check`, `set` | The agents' policy ([Agent policy and confirmations](../agent-reference.md#agent-policy-and-confirmations)). |
| `salsa template list`, `remove` | A target's field templates, into which an agent may type a secret. |
| `salsa agent kill`, `lift`, `killed` | Stop an agent at once, lift a kill, list the kills in force. |

**Recordings and the audit log**

| Command | What it does |
|---|---|
| `salsa recording list`, `verify`, `export` | The recordings: list them, check one against its anchors, export one ([Recordings](../recordings.md#recordings)). |
| `salsa recording uploads`, `fetch` | [Recordings in a bucket](operator-records.md#recordings-in-a-bucket). |
| `salsa audit list`, `verify`, `clipboard` | The audit log: its newest entries, its hash chain, and the clipboard transfers that carried a given content. |
| `salsa anchor status`, `verify` | The signed anchors that bind the recordings and the audit log. |

**The store and nodes**

| Command | What it does |
|---|---|
| `salsa store backup`, `restore` | [Back up](operator.md#the-state-directory) a server on SQLite while it runs, and restore it into an empty state directory. |
| `salsa store copy` | Copy a SQLite store into an empty Postgres database ([From one machine to several](operator-cluster.md#from-one-machine-to-several)). |
| `salsa node list`, `token`, `file`, `drain`, `undrain`, `remove` | [Several nodes](operator-cluster.md). |
| `salsa gpu check`, `bench` | Check an NVIDIA GPU for encoding, and measure how many streams it encodes ([GPU encoding](../server-reference.md#gpu-encoding)). |

**For agents and scripts,** through a running server's API as an agent file's principal:
`salsa exec`, `salsa job`, `salsa fs read`/`write`/`edit`, `salsa mcp`, `salsa sandbox
add`/`remove`, `salsa headers`, `salsa agent-guide` and `salsa window-reader`. [Directing
agents](agents.md) covers them.

## Addresses a server answers at

| Address | What it is |
|---|---|
| `/` and `/app/` | The web application. |
| `/app/setup#code=…` | The first-run link. |
| `/auth/oidc/callback` | The redirect URI to register with an identity provider. |
| `/mcp` | The MCP endpoint for agents. |
| `/api/v1/…` | The REST API ([its document](../../api/openapi.json)). |
| `/healthz`, `/readyz` | Health, and readiness for a load balancer. |
| `/download/salsa-client-OS-ARCH` | The Salsa client's builds. |
| `/f/CODE` | [Files by an address](../design/security.md#a-file-address), for a remote computer's own browser. Off with `[files] links = false`. |
| `/licences/LICENSE`, `/licences/NOTICE`, `/licences/THIRD-PARTY-NOTICES` | Salsa's licence and notices. |
| `/teams/messages`, `/slack/events`, `/discord/interactions` | The chat bots' endpoints. |
| `/api/tokens`, `/guacamole/…` | Guacamole's addresses, with `[guacamole_json]`. |

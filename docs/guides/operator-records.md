# Recordings, the audit log and telemetry

For the operator who decides how long recordings are kept and where the server's records go: what
recordings take on disk and what happens when it fills, keeping them in an S3 bucket nobody can
delete from, sending the audit log to a SIEM, and metrics and traces for an OpenTelemetry
collector. [Recordings](../recordings.md#recordings) says what a recording holds and how it is
verified; [Running Salsa](operator.md#recordings-and-the-audit-log) has the short version.

## What recordings take

Every session is recorded to `spool/` in the state directory, and Salsa never removes a recording:
how long to keep them is yours to decide. What they take is what limits a small server that runs
agents ([what agents' runs take](operator-upkeep.md#what-agents-runs-take) has numbers), so give
the state directory a disk that holds as many days as you keep. Salsa says [when it will be
full](#before-the-disk-is-full).

**An agent's desktop records** about two pictures a second while no one watches it and none of the
agent's calls is under way: a video or an animation the agent isn't looking at then costs a
fifteenth of what it would. Whoever opens the desktop to watch it gets every picture from then
on. To record every picture the desktop draws, watched or not, say so in the config:

```toml
[recording]
agent_rate = "full_rate"   # "paced" by default, but "full_rate" with mode = "fail_closed"
```

A person's own session is always recorded whole.

**On a full disk** sessions under way go on, but what they do is no longer recorded (`recording
write failed` in the log; a session whose recording policy is `fail_closed` freezes instead), and
no new one opens. Once there is room, new sessions open and are recorded again with no restart.
To make room, move old `spool/ID.rec` files elsewhere: each is then listed `missing`. With a
[bucket](#recordings-in-a-bucket), `salsa recording uploads` says which are whole in it, and
`salsa recording fetch` brings one back.

**A recording that is gone fails the check of the anchors, from then on.** `salsa audit verify`
still passes, but `salsa anchor verify` exits 1 with `recording ID is missing, but anchor N holds
its segment K`: Salsa can't tell your own clean-up from someone's tampering. So move the files
rather than remove them, keep a note of what you moved, and put them back in `spool/` before a
check that has to pass.

## Before the disk is full

Salsa measures how fast the disk with `spool/` fills, and tells you when it will be **full within
two days, or low** (less than a tenth free, and less than 20 GB). It tells you again when a
quarter of the time last told is left: at about 48, 12 and 3 hours, and in the last one.

- **By e-mail**, to every admin and sysadmin with a verified email, when a mail server is set up
  ([E-mail](operator-agents.md#e-mail)), and in each browser where they turned notifications on. No
  preference turns this one off.
- **To a program of yours**, as `server.disk`, at a
  [`[[webhook]]`](../server-reference.md#a-program-of-a-principals-called-back) with `server = true`.
- **On the [Operations page](operator-upkeep.md#what-needs-you-the-operations-page)**, among what
  needs you, and in the log, once a day while it lasts.

The pace is the faster of the last hour's and the last day's, so that a quiet night doesn't hide
a busy day. In a cluster each node tells of its own disk.

## Recordings in a bucket

Recordings are kept on the Salsa host, so whoever is root there could delete them. Name an
S3-compatible bucket and every recording leaves the host as it is written, with the signed anchor
log that proves it, each object under S3 Object Lock in **compliance** mode: no one, the bucket's
owner included, can delete or change it until its retention ends.

```toml
[storage]
bucket_url = "https://acme-recordings.s3.us-east-2.amazonaws.com"   # or https://HOST[:PORT]/BUCKET
region = "us-east-2"
access_key_id = "AKIA…"
secret_access_key_file = "s3-secret"   # its first line; mode 0600, relative to the config
retain = "365d"                         # how long each object is locked: m, h, d or y
prefix = "gw1/"                         # optional: before every key, one per Salsa host
ca_file = "storage-ca.pem"              # optional: the CA of a bucket the web PKI doesn't vouch for
```

Make the bucket with Object Lock enabled (`aws s3api create-bucket … --object-lock-enabled-for-bucket`):
Salsa reads that setting and uploads nothing to a bucket without it. Its key needs `s3:PutObject`,
`s3:PutObjectRetention`, `s3:GetBucketObjectLockConfiguration`, `s3:ListBucketVersions`, and for
`fetch` below `s3:GetObjectVersion`; give it no delete permission. Compliance mode can't be undone,
so try a short `retain` on a test bucket first.

A recording goes in parts, `PREFIX/recordings/ID/OFFSET` (the part's first byte in the file), and
the anchor log as `PREFIX/anchors/OFFSET`. A recording under `mode = "fail_closed"` is at most 10
seconds behind. Any other goes when 64 MiB of it wait, every 5 minutes, and when the session
ends. While the bucket is down sessions go on, the recordings wait in the spool, and the upload
catches up when it is back (`recording upload failing` and `recording upload resumed` in the
log). To see how far it has got, and what waits:

```sh
salsa recording uploads --state-dir /var/lib/salsa
```

Give each Salsa host a `prefix` of its own. After a restart or a failed upload, Salsa lists what
the bucket holds and sends what follows it, and never writes a part a second time. An anchor log
that another host left under the same prefix is not this host's to go on from: `uploads` then
says `the anchor log stopped` until the prefix is changed.

To read a recording back from the bucket, and check the host's copy against it:

```sh
salsa recording fetch s-… --config /etc/salsa/salsa.toml --state-dir /var/lib/salsa
```

It reads each part's first version, which Object Lock keeps as it was put even if someone with
the key wrote a newer one over it. With the recording in the spool, it checks that the spool's
copy starts with the bucket's, and exits 1 if it was cut or changed. Without it, it puts the
bucket's copy back in the spool, where `salsa recording verify` checks it against its anchors and
the app plays it. `--out FILE` writes it elsewhere.

## The audit log in a SIEM

Name your SIEM's syslog receiver in the config file, and every audit entry goes to it, oldest
first, as RFC 5425 syslog over TLS (octet-counted RFC 5424 messages, facility `log audit`), each
entry an [OCSF](https://schema.ocsf.io/) 1.3 API Activity event:

```toml
[siem]
host = "siem.example.com"   # a name or an IP address
port = 6514                 # optional: 6514 by default
ca_file = "siem-ca.pem"     # optional: the CA of a receiver the web PKI doesn't vouch for
```

A message looks like `<110>1 2026-12-05T10:20:30Z gw1 salsa - role.granted - {OCSF event}`: the
action is the message's MSGID, and the event's `metadata.uid` is the entry's `seq`,
`actor.user.uid` who did it, `resources` what it was done to, and `unmapped.detail` the entry's
own detail.

- **The audit log is the queue:** while the SIEM is down the entries wait in the store, and when
  it is back they follow in order. A new `[siem]` address gets the whole log from the first entry.
- **An entry may arrive twice** (the same `metadata.uid`): a connection that breaks has its last
  batch sent again.
- **Where the export has got to,** and its last error, are in `anchors/siem.json` in the state
  directory (`delivered` is the last `seq` sent); `audit export failing` and `audit export
  resumed` are in the log.

A SIEM or collector that takes OpenTelemetry's OTLP rather than syslog gets the same entries as
OTLP log records: give `otlp` instead of `host` and `port` (one or the other).

```toml
[siem]
otlp = "https://collector.example.com:4318"   # https only; the entries go to its /v1/logs
ca_file = "collector-ca.pem"                   # optional, as above
```

Each entry is one log record, its body the same OCSF event as a structured value, its time the
entry's, and `salsa.audit.seq` and `salsa.audit.action` its attributes; the resource names the
service (`service.name` `salsa`), the node (`service.instance.id`) and the host (`host.name`). Up
to 256 entries go in one export, oldest first. Entries a collector says it rejected (OTLP's
partial success) aren't sent again, as the protocol asks: `audit export: the collector rejected
entries` in the log says how many, between which `seq`s, and why.

With [several nodes](operator-cluster.md), give each the same `[siem]`: one node exports at a
time (its log says `audit export: this node exports`), and the store keeps where it has got to.
When that node dies, another takes the export over within 15 s, from the last batch the dead node
recorded, which the SIEM may then see a second time.

## Telemetry

Name an OpenTelemetry collector, and the server sends it its metrics over OTLP/HTTP (JSON), every
`interval_s`, and each call an agent makes as a span:

```toml
[telemetry]
otlp = "https://collector.example.com:4318"   # https only: metrics go to /v1/metrics under it,
                                               # spans to /v1/traces
ca_file = "collector-ca.pem"                   # optional: its CA, when the web PKI doesn't vouch for it
interval_s = 60                                # optional: 1 to 3600
```

| Metric | What it counts |
|---|---|
| `salsa.sessions.open` | Sessions open now, by `kind`: terminal, desktop or agent. |
| `salsa.sessions.opened`, `salsa.sessions.closed` | Since the server started, by `kind`, and by `reason` for a close. |
| `salsa.pre_auth.refused` | Connections refused before they authenticated, since the server started, by `transport` (`tcp` or `quic`) and `reason` (`per_address` or `deadline`): [Connections before sign-in](operator-upkeep.md#connections-before-sign-in). |
| `salsa.pre_auth.retried` | QUIC clients asked to prove their address. |
| `salsa.relay.carried` | What this node's relay carried for other nodes, by `kind` (`connection` or `request`). |
| `salsa.audit.export.lag` | With `[siem]`: the audit entries the SIEM hasn't had yet. Only the node that exports sends it. |
| `salsa.gpu.broker.sessions`, `salsa.gpu.broker.capacity` | With `[gpu]`: the desktops the GPU encodes now, and `[gpu] sessions`. |
| `hw.gpu.utilization`, `hw.gpu.memory.usage`, `hw.gpu.memory.limit` | With `[gpu]`, read through NVML every 5 s: the encoder's busy share (0 to 1), and memory in bytes. |
| `salsa.gpu.encoder.sessions`, `salsa.gpu.encoder.fps`, `salsa.gpu.encoder.latency` | NVENC's sessions on the GPU, every process's, with their mean rate and latency (µs). |

No label names a session, a person or a target. The resource names the node
(`service.instance.id`, its `[node] name`) and the host (`host.name`). With several nodes, each
sends the sessions it holds: sum `salsa.sessions.open` over `service.instance.id` for the
instance's. A collector that is down is said once in the log (`telemetry export failing`, naming
`/v1/metrics` or `/v1/traces`), and nothing waits for it.

The GPU's own readings need `libnvidia-ml.so.1` in `[gpu] driver_dir` ([GPU
encoding](../server-reference.md#gpu-encoding)); where it doesn't load, the broker logs `no GPU
telemetry: …` once and encodes as before. A reading the GPU doesn't give is left out rather than
sent as 0.

**Agents' calls are spans**, so that an agent's work shows in your traces beside the rest of your
systems. Every call recorded on an agent session (REST, MCP, or a run's in the app) is one span
named `execute_tool TOOL` (`execute_tool shell_run`), of kind server, from the request's arrival to
the end of its reply, with the OpenTelemetry GenAI conventions' attributes:

| Attribute | Value |
|---|---|
| `gen_ai.operation.name` | `execute_tool` |
| `gen_ai.tool.name` | the tool: `session_open`, `shell_run`, `act`… |
| `gen_ai.conversation.id` | the run's name, when the session is in a named run (a `run_id`'s `RUN`, or a run in the app) |
| `error.type` | on a call that failed, with the span's status `ERROR`: Salsa's error code (`policy_denied`, `session_expired`…), a JSON-RPC error's number, `incomplete` when the client went before the reply ended (or before it began, or the call's run was stopped), or `_OTHER` |
| `salsa.call.outcome` | `complete`, `error`, `rpc_error`, `input_required` (the call asked for a confirmation) or `incomplete`: the trajectory export's word |
| `salsa.session.id`, `salsa.call` | the session, and the call's number in its recording: `salsa recording export --format trajectory` has that call's arguments and result |
| `salsa.target`, `salsa.principal.id` | the target's name, and the id of the principal whose session it is |
| `salsa.api`, `salsa.run.id` | `rest` or `mcp`, and the call's `run_id` when it has one |
| `http.response.status_code` | a REST call's HTTP status, when its reply began |
| `mcp.method.name`, `jsonrpc.request.id` | an MCP call's: `tools/call`, and its JSON-RPC id (one of up to 128 bytes) |

A span never holds a call's arguments, its result or an error's message: those are in the
recording alone.

- **In the caller's trace.** An agent that sends a W3C trace context with a call (the `traceparent`
  header, or for MCP `params._meta.traceparent`, where a traced MCP client puts it) gets the call's
  span as a child of its own span, in its trace. When the context says the caller didn't sample
  the trace, the call has no span.
- **Without one,** the calls of a named run are one trace, and the calls of a session in no named
  run are one trace, each a root span: a run's work reads as one.
- **Several nodes:** a call's span comes from the node that holds its session
  (`service.instance.id`), whichever node the agent reached.
- **Delivery:** spans go after each interval's metrics, and sooner once 512 wait. Up to 2,048 wait
  for a collector that is down; past that the oldest are dropped (`telemetry spans dropped` in the
  log). Spans aren't kept across a restart.

## Flight records

The server also keeps a **flight record** of each open session: its last 256 events, at debug
level from Salsa's own code whatever the log's level. When a session ends in a failure (its adapter,
its recording or its display failed or was lost, or an error), its record is written to
`flight/SESSION.jsonl` in the state directory, its first line saying which session and why. To
have every open session's record written now (a session that misbehaves but hasn't failed):

```sh
touch /var/lib/salsa/flight/dump   # written within a second; the server removes the file
```

The newest 100 records are kept. They can name what the log at its usual level doesn't, so they
are as private as the state directory.

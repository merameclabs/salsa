# Design: reliability and scale

How a Salsa instance stays up, what it does when a part of it fails, and how it grows from one
machine to many. This page is for someone evaluating the design or changing the code; running a
cluster day to day (adding, draining, removing and upgrading nodes, Postgres) is in the
[operator's guide](../guides/operator-cluster.md). The targets it is held to are in
[`PLAN.md`](../PLAN.md) §3, and what a session of each class costs in §5.3.

The short version:

- **One kind of process tree, any number of them.** A node is a whole `salsa serve`. One node on
  SQLite is a complete deployment; a cluster is several of the same on one Postgres database.
  There is no control service, message bus or connector tier.
- **A session lives in one node's memory**, and the store says which. Any node answers any
  request, carrying it to the session's node when it must.
- **Failures have a stated blast radius.** An edge that crashes loses no terminal; a node that
  dies ends its own sessions and nothing else; a store that is away stops launches, not sessions.
- **What isn't built** is listed in one place, [at the end](#designed-not-built).

## Several nodes

**Its words:**

- A **node** is a whole `salsa serve` on one machine: the supervisor, the keys process, the
  edge, the dialer and the per-session processes. "Gateway", here and in the other design pages,
  means a node.
- The **store** is the instance's one database. "Control" is no service: its code is a library
  in each node's edge (`crates/salsa-control`), and "control is unreachable" means the store is,
  or a node's link to it.
- The **relay** is the cluster's own link from node to node.

**The ten points:**

1. **One kind of node.** Every node is a whole `salsa serve`. One node is a complete deployment,
   and a cluster is several of the same: a second `salsa serve` on the same store is a second
   node.
   - *In the code:* `salsa_edge::cluster`. A node's name outlives its restarts (`<state>/node`,
     or `[node] name`). It writes its row in the store's `nodes` at its start and every 2 s after
     (its beat), and `salsa node list` and the API's `GET /admin/nodes` read them. At its start a
     node tidies only what is its own. `just dev-cluster` runs several on a development machine
     behind a round-robin front.

2. **One store.** SQLite in the state directory by default, with nothing else to install.
   `[store] url = "postgres://…"` is for nodes on more than one machine. Both run the same
   schema through the same store API, and the store's tests run on both. Several nodes on one
   machine may share one SQLite file (`[store] path`), which is how a development machine runs a
   cluster cheaply; a node that finds a SQLite store's other live nodes on another machine
   refuses to start, since SQLite's locks hold within one kernel only.
   - *In the code:* `crates/salsa-control/src/db/` is the one seam every SQL statement goes
     through. `salsa store copy` takes an instance from SQLite to an empty Postgres without
     starting over.

3. **What lives where.** A live session, an agent's handle, a run's driver, a parked held call
   and a Salsa client's link live in the memory of one node, and the store says which node.
   Whatever a different node needs to answer a request is in the store, so no sticky load
   balancer is asked of the operator: each request of a sign-in, a launch or an agent's task may
   reach a different node.
   - *In the code:* `salsa_control::shared`. What a sign-in, a launch or an authorization keeps
     between its requests (a launch code, an OIDC flow, a passkey ceremony, an authorization
     code, an embed grant) is a row of `held`, keyed by the SHA-256 of its id and taken once by
     compare-and-swap. What is good once (a ticket's `jti`, a DPoP proof, a client assertion) is
     a row of `spent_once`, the first writer winning. Each node signs tickets and access tokens
     with keys it alone holds and publishes the public halves (`signing_keys`), so any node
     verifies any node's token. No private key is in the store.
   - Agent runs, held confirmations, recordings, Salsa clients' links and the audit chain follow
     the same rule: a row says which node holds the live part (`run_heads`, `approvals`,
     `client_links`), any node lists them a page at a time, and a run's write names its driver,
     so a write from a node that no longer drives it is refused.

4. **Any node answers.** A request about something another node holds is carried there over the
   relay, and the caller sees no difference. Carried are an SWP connection that joins, resumes
   or views a session another node holds, message by message; the API's operations on such a
   session (its thumbnail, a file, an admin's end, the launch that joins or resumes it); an
   agent's calls; and a recording's reads, to the node whose spool has it. The session's node
   checks the cookie, the ticket and the rights itself, as for a direct request, and a relayed
   request is never relayed again.
   - *In the code:* `salsa_edge::relay` and `salsa_control::trust`. Nodes authenticate each
     other with keys, not certificates: each node's keys process holds an Ed25519 key whose
     public half is in the store's `node_keys`. The dialing node speaks TLS 1.3 to the other and
     sends a signed hello (`POST /cluster/hello`: its name, the node it is for, a time within a
     minute, a nonce), bound to that TLS connection by its exporter; the answer is signed and
     bound the same way and checked before anything of a person's crosses. A request that claims
     to be relayed on a connection no hello marked is refused 403.
   - A carried connection whose link breaks to a node that is gone tells the page
     `Closed { node_lost }`. A node may also publish its own public URL (`[node] url`), and a
     page then connects straight to its session's node, which keeps WebTransport; that is an
     optimisation, never a requirement.

5. **Placement.** A new desktop opens on the node its connection reached when that node has room
   in its frame budget (§4), else on another node with room, reached through the relay.
   `at_capacity` (an agent's `rate_limited`) means every node that is up is full. A draining
   node takes nothing new, and what it holds goes on until it ends: that is how a node is taken
   out for an upgrade with no session cut. Terminals take no place in the budget and are not
   placed.
   - *In the code:* `salsa_edge::placement`. Each node writes the room it has left in its row.
     The rows are a hint and each node's own ledger is the truth, so an open is carried to the
     nodes with room in turn, each asked to hold a place before the request is authenticated
     there; a node with no place left says so and the next is tried. An agent's `[limits]` are
     counted in the store, so they hold for the cluster as a whole.

6. **A node's death** ends its sessions, as one server's restart does (their connections to
   targets die with it), and no more. Another node closes them in the audit log with the reason
   `node_lost`, takes over its agent runs, and its Salsa clients link to another node. One node
   tidies, not each, and a run never has two drivers.
   - *In the code:* `Store::node_give_up`. A node silent for 15 s is given up by one of the
     others in a single transaction: its open sessions are closed (and remembered for a day, so
     a page that comes back is told why its session ended), its runs become the giver's, and its
     agents' places, held calls and embed sessions are forgotten. Silence is counted only over
     time the judging node was itself awake (a 6 s gap in its own beats starts the count again),
     so machines paused together give no one up.
   - A beat waits for no other writer: on Postgres it takes its own row's lock and not the
     store's writer lock, on a connection kept for it, so a store with many writers waiting
     doesn't make a live node look dead. Giving a node up writes the same row first, so of a beat
     and a giving up at once, one counts.
   - A node that was only slow stops itself: one whose last successful beat began 10 s ago or
     more, by its own `CLOCK_BOOTTIME`, makes no tool call and asks no model. A beat that finds
     the node given up stops its edge, and the supervisor starts another that takes back nothing
     the others took.

7. **Kills and what waits for a person** travel through the store, not a bus. Every node looks
   at the kill log every 100 ms (`crates/salsa-edge/src/kills.rs`), so a kill made on any node
   or by the CLI ends an agent's sessions on every node. A held confirmation, a run that waits
   for a reply and an agent's request for a person are rows that name the node where the call
   is parked: a decision made at any node reaches it, and the person is told once.
   - *In the code:* a held confirmation is a row of `approvals` with its call and screen sealed
     under the instance's key. Any node decides it by compare-and-set, so of two decisions at
     once one is made, and the node that parked the call looks for decisions every 100 ms. The
     Inbox (`GET /me/waiting`) reads the person's own rows alone, from every node. What a node
     does when it can't read the kill log is §2.

8. **Joining** is one token: `salsa node token` on a running node, `salsa serve --join TOKEN` on
   the new one. The token is good once, for an hour. The instance's keys and vault reach the new
   node and stay the same on every node. A node nobody types for (a container, an autoscaler's
   machine) starts from the instance's file instead: `salsa node file FILE` once, then
   `salsa serve --instance-file FILE` on each.
   - *In the code:* `salsa_control::instance`. The store holds no key and no secret's value in
     the clear: a join token's bundle is sealed under the token's secret, and each vault entry
     under the instance key, which only the keys processes hold. Nodes exchange vault changes
     through the store about once a second; the edge carries sealed bytes alone.
   - `salsa node remove NAME` takes a node out: its key leaves the store, its hellos are
     refused, it stops at its next beat, and its state directory never starts again. The removed
     machine still has the instance key and the store's credentials it was given, so a machine
     that may be in someone else's hands is also taken off the database and the instance's
     secrets changed.

9. **The bar** the design is sized for: one instance with 5,000 target computers (most behind
   the Salsa client), 2,000 live sessions and 1,000 agent runs at once, on about ten nodes, each
   added node adding its capacity. An instance of that size must also cost nothing for being
   large and idle: every list reads a page, and an idle client's link costs the store nothing.
   - *Held to it by:* [`docs/reports/scale.md`](../reports/scale.md) and the checks in
     `checks/scale/` and `checks/cluster/`: a seeded instance of the bar's size on three nodes
     and one Postgres, thousands of simulated computers linked through a front, and a node
     killed under them. Most of it is measured on one machine, which can't hold the bar's
     sessions; the report says what each number was measured on.

10. **Not planned:**
    - nodes with different reach: every node is taken to reach every target it can dial, and a
      computer no node can dial runs the Salsa client, which connects out;
    - regional cells and data residency (an organisation that must keep data in a region runs an
      instance there);
    - tenants and per-tenant shards;
    - several edge processes on one node;
    - Kubernetes packaging.

**The small deployment stays as it is.** One `salsa serve` with no `[store]` and no `[node]` is a
cluster of one, on this same code: SQLite, no database to install, no token, no relay opened. A
check (`checks/cluster/small.py`) starts it as the quick start does and fails if it needs
anything the cluster added.

**Why this shape.** A separate control service with replicas on a message bus would split the
edge along a network boundary the code never had, and give an operator three more services to
run. One primary node owning SQLite for the others would be a database protocol of Salsa's own,
with no way to make the store itself highly available. A replicated SQLite is less known to
operators than Postgres, and one more thing to run either way.

## 1. Surviving edge failures

The edge is the process that parses the network, so it is the one most likely to crash, and the
one an operator restarts to change its configuration. The supervisor is built so that neither
costs a person their session.

**The supervisor** holds the listening sockets and parses nothing from a network or a target.
An edge asks it to keep a session (`ToSupervisor::Keep`): the edge's ends of the session's
adapter, with the edge's record of the session, which the supervisor doesn't read. When the edge
dies, the supervisor starts another, which adopts each kept session before it is ready to serve.
Kept sessions wait up to 60 s for an edge that starts; five edge deaths within ten minutes are
restarts, and the next stops the server.

**What is kept across an edge's death:**

| Session | What happens |
|---|---|
| A person's terminal | Kept. Each page resumes its viewer slot from the last diff it applied (`hub_kept.rs`) |
| An agent's ssh session | Kept with its handle, its jobs and its lease, so its next call answers on the new edge and a person's take-over goes on (`agent_kept.rs`) |
| An agent run | Its runner is kept, and the new edge drives the run on. A model request in flight is sent again; a tool call in flight is answered as interrupted |
| A person's `full` desktop whose host can redraw on request | Its adapter is kept; its display processes go with the edge and are started again. V viewers resume from a key frame |
| A lean desktop, an agent's desktop, a session on a sandbox target | Ends with the edge, closed in the audit log as `unclean_shutdown` |

MCP's execute-once memory is not kept: a call retried after the restart is a new call. Only
targets of the inventory are kept; an agent's sandbox targets go with their edge.

**A planned restart** (SIGHUP) is make-before-break. The supervisor starts a second keys process
and edge beside the serving ones. Once the new edge has come as far as adopting, the serving
edge stops accepting, lets its HTTP requests finish, closes each SWP connection with `MOVED`
(4005), which the page resumes on at once, and exits once the supervisor has its last record.
The new edge then adopts what was kept. The two edges never serve at once, and a new edge that
fails to start is killed without the serving one hearing of it.

**The other processes.** An adapter's death ends its own session. The keys process, the dialer
or the supervisor dying ends `salsa serve` and every session with it; a service manager starts
it again (about a second in [the measured run](../reports/slo.md)).

**Clients** notice quickly. QUIC's stateless-reset, connection-ID and token keys are derived
from a secret in the state directory (`<state>/tls/quic-secret`), so a restarted edge resets
stale connections at once instead of leaving them to an idle timeout, and no node can reset
another's. An application heartbeat, 1 s by default, detects a dead peer on either transport.

### Resync storms

A thousand desktops resuming at once after an edge restart would each burst a full picture. One
token bucket per node (`[resync]`, `crates/salsa-config/src/resync.rs`) limits the resyncs its
desktops' viewers are owed to 50 events a second and 50 MB a second by default. It covers each
`Epoch` and each V key frame: an event is taken before the resync is asked for, and a key
frame's bytes are charged as it is sent. A resync held back waits, its viewers keeping their
last picture. Terminals resume with a diff and need none of this.

### Pre-auth hardening

A connection that has proved nothing may hold little (`crates/salsa-edge/src/pre_auth.rs`,
`[pre_auth]`):

- **Per-address caps.** A connection is unproven from its accept (or first QUIC Initial) until
  its first request begins, and an SWP connection until `Welcome`. One address (an IPv4 address,
  or an IPv6 /64) may have `per_address` unproven at once (64). Past that a TCP connection is
  closed at its accept, a WebSocket upgrade answered 429, and a QUIC Initial from a validated
  address refused. An unvalidated one is sent a Retry instead, so a forged source can't shut
  out the address it names.
- **QUIC Retry under load.** Above `quic_retry_above` unproven QUIC connections (256), every
  new client must prove its address first.
- **Deadlines** of 5 s each: the TLS handshake, the first request after it, the QUIC handshake
  with its session request, and `Hello`.
- **Uncapped addresses** (`uncapped`) are the host's loopback addresses by default, which a
  reverse proxy on the host connects from.
- **Counted:** refusals by transport and reason, and Retries, are in the telemetry
  (`salsa.pre_auth.refused`, `salsa.pre_auth.retried`) and logged at most every 10 s.

### Process memory

When memory runs out, the kernel should take one session, not the server. Each process sets its
`oom_score_adj` as it applies its sandbox (`salsa_sandbox::Process::oom_score_adj`): the
supervisor and the edge -900 where they may (the release's systemd unit grants it), the keys
process and the dialer 100, the GPU broker 300, and every per-session process 500. Per-session
processes are also held to their cgroup's `memory.max` (`[cgroups]`).

## 2. Outage model

What a node does when it runs but can't read the store. In the terms of "Several nodes", what
was once called "control" is **the store and a node's link to it**. A node that dies is point 6
there.

**The view.** A node reads the store's kill log continuously (point 7). Its view of who has been
revoked is as old as its last reading that succeeded, measured on `CLOCK_BOOTTIME`, so a machine
that slept counts the time it slept (`crates/salsa-config/src/outage.rs`, acted on by
`salsa_edge::node`).

**What staleness does** (`[outage]`):

| View's age | Effect |
|---|---|
| Under T (`stale_after_s`, 5 min) | Launches, resumes and joins are authorized as ever |
| T | The node is **fenced**: it refuses launches, resumes and joins, with a reason that says the store is away. With `locking = "fail_closed"`, input freezes and agents' calls are refused |
| 2T | With `locking = "fail_closed"`, every session ends (`store_lost`) |
| The lease (`lease_s`, 4 h) | Every session ends, whatever the locking |

`locking` is `lease` by default: sessions run on until a kill arrives or the lease runs out. If
the store answers again before a deadline, input resumes. `locking` is one setting for the
server, and the lease one for all of a node's sessions.

There is no separate process for these duties. The edge is what reads the store and authorizes,
so a process beside it could vouch for nothing the edge can't forge.

**Kills.** The store's kill log is the one kill path. On a node that reaches the store, a kill
takes effect within 2 s at p99 (`checks/22-kill-switch-budgets-and-rate-limits`, measured on one
node). On a node cut off from the store, the bound is T under `fail_closed`, else the lease.

**Cut off alone, or with every node.** A node that can't reach the store can't tell which case
it is in:

- **The store is away for every node:** no node can give another up, and each node's sessions
  go on under the rules above.
- **This node alone is cut off:** to the others it looks dead. After 15 s they close its
  sessions in the audit log and take its runs (point 6), while its connections to targets are
  still up. So a node that hasn't reached the store for 10 s stops driving its runs by its own
  clock, in both cases: a tool call acts on a target, where the store can't refuse it. A node
  that returns to find itself given up restarts its edge, which adopts no session the audit log
  says ended.

**Recordings.** `[recording] mode = "fail_closed"` freezes input when the local spool's
durability lags by `freeze_after_s` (30 s) and ends the session at twice that. Uploading to
object storage and anchoring off the node never freeze input; their lag is reported.

**A quiet store costs nothing.** On SQLite, the kill lane doesn't read ten times a second while
nothing is committed: it watches the database's change counter and its files, reads when a
commit lands, and reads once a second regardless. The store's other periodic readers (clients'
events, vault entries, the Inbox's poll) wake on the same signal. On Postgres they poll.

### Degradation matrix

| What is down | Live sessions | Resume | Launch |
|---|---|---|---|
| The store, or a node's link to it | Continue, under the rules above | On the session's node, until T | Refused, with a reason that says the store is away |
| Another node | Those it held end (`node_lost`); every other session continues | For those it held, the page is told the session ended | Continue on the nodes that are left |
| The edge of a node | Terminals, agents' ssh sessions, runs and `full` desktops are kept (§1) | Once the new edge has adopted them | After the new edge starts |
| Object storage | Continue; the spool keeps every recording and uploads retry | Continue | Continue |
| A witness | Continue; anchoring lag is reported | Continue | Continue |
| The identity provider | Continue | Continue | Fail for new sign-ins |
| A Salsa client's link | That computer's sessions end | No | Fail for that computer until its client links again, to any node |

## 3. Control fabric at scale

**Superseded by "Several nodes".** There is no control service and no message bus. The section
keeps its number because code and other pages cite this page's sections by number.

| What it was for | Where its purpose went |
|---|---|
| A sequenced kill log that every gateway follows | The store's kill log, which every node reads (point 7); how far a node has read is §2's view |
| Fan-out from control to gateways | None. Nodes poll the store, and what one node holds is reached over the relay (point 4) |

## 4. Budgets, admission, fairness

**The frame budget.** A desktop with a `salsa frame` costs memory, and V encoding costs CPU, so
each node admits against two numbers (`[budget]`):

- `desktops`: desktop sessions with a `salsa frame` at once. Default: one per 256 MiB of the
  host's memory, at least 4.
- `encode_units`: V encoding at once, in units of 640 × 360 at 30 frames a second. Default: 9
  per CPU. The costs per rung are fixed, not measured as the node runs.

Past `desktops`, a person's open is refused `at_capacity` and an agent's `rate_limited`, unless
it can open elsewhere (point 5) or open lean (`lean_launch`: an RDP desktop over passthrough,
with its adapter alone). Under encode pressure, watchers' rungs step down to half rate and then
to stills first; a person's own encoder is never degraded. The details are in
[`display-and-media.md`](display-and-media.md) §3.

**Capacity** of a node is whichever runs out first: CPU, memory, network egress or GPU encode
capacity, each divided by what a session of its class costs. The per-class costs are in
[`PLAN.md`](../PLAN.md) §5.3.

## 5. Cells, regions, connectors, certificates

**Cells, residency and connectors are superseded by "Several nodes"** (its point 10):

| What it was for | Where its purpose went |
|---|---|
| Regional cells, with data residency | Not planned. An instance is one cluster on one store |
| A connector in each site, for networks with no inbound port | The Salsa client: a computer no node can dial runs it, and it connects out. One link for a computer, held by any node, and a stream dialled back for each session |
| Placement by network distance | Placement by room (point 5). Every node is taken to be as near a target as any other |
| Load balancers that route a connection to its node | Any node answers behind any load balancer, with nothing sticky (points 3 and 4). `[node] url` sends a page straight to its session's node |

**Certificates.** Every node answers for the instance's one name, so every node serves a
certificate for it. With no `[tls]`, that is the instance's one self-signed certificate, which a
joined node serves too, so a Salsa client's pin holds whichever node answers.

## 6. SLOs, observability, chaos

**SLOs under failure.** `salsa-dev bench chaos` kills each process of a node in turn with
`kill -9`, under live terminal sessions, while launches are begun four times a second. It is one
of the deep checks (`just gate --all`), holds each target below, and writes
[`docs/reports/slo.md`](../reports/slo.md):

| SLO | Target |
|---|---|
| Sessions a failure ended outside its blast radius | 0 |
| Resume success, of the sessions a failure leaves standing | ≥ 0.999 |
| Resume time, p95 | ≤ 5 s |
| Launch available again after the kill | ≤ 10 s |
| Recording RPO: how far what a person saw is ahead of what the recording holds | ≤ 1 s |

Edge-restart survival is measured on its own by `salsa-dev bench restart` (200 terminal
sessions, each with its viewer attached) and `bench restart --desktops`. Kill latency is §2's.

**Telemetry** (`[telemetry]`, `crates/salsa-edge/src/telemetry.rs`): OTLP/HTTP metrics to an
OpenTelemetry collector every `interval_s` (60), with **no per-session labels**: a label's
values are a few kinds and reasons, never a session, a person or a target. Each node exports its
own series, so a collector's sum over the nodes is the instance's. Agents' calls go to the same
collector as spans. The sums are cumulative, so a lost export loses nothing.

**The flight recorder** (`crates/salsa-ledger/src/flight.rs`) answers "what happened to that
session" without debug logging left on. The edge keeps each open session's last 256 log events,
at debug and above, in memory. A session that closes for a failure (`adapter_failed`,
`recording_failed`, `display_failed`, `display_lost`, `error`) has its ring written to
`<state>/flight/SESSION.jsonl`; any other close drops it. An operator who creates
`<state>/flight/dump` gets every open session's ring within a second. The newest 100 records
are kept.

### Designed, not built

These are in the design and not in the code:

- **Restarts:** handing over to a different binary on SIGHUP (the sandbox lets an edge execute
  only the file it started from), and keeping lean desktops and agents' desktops across an
  edge's death.
- **Outage model:** `locking` per role rather than per server; a resume from a new network
  requiring the store; a kill path that doesn't depend on the session's node reaching the
  store; the kill SLO measured across nodes.
- **Pre-auth:** a separate handshake thread pool, and kernel-level (XDP) Initial limits.
- **Fairness:** CPU weights between groups of sessions, and a cpuset and scheduler policy of
  the edge's own.
- **Keys:** a KMS holding the keys that are files today.
- **Chaos:** a full spool, object-storage errors, clock skew, Initial floods, a reconnect storm
  of 1,000 sessions, and Postgres failover are not in the suite; nor are desktops and
  agents' sessions in its population. `docs/reports/slo.md` lists what its run doesn't cover.
- **Moving a live session between nodes.** A drained node waits for its sessions to end.

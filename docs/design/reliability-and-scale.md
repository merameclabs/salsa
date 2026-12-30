# Design: reliability and scale

Part of Salsa's design (`../PLAN.md` §9, T5/T10).

## Several nodes

How one Salsa instance grows from one machine to many: Salsa scales horizontally to thousands
of machines, and a small deployment stays simple. It replaces the scale-out this document
planned before (a separate control service
with replicas on a message bus, leased gateway nodes, a connector in each site, regional cells),
none of which was built. §2 is the outage model in the new terms, and §3 and §5 say where each
purpose of the old parts went.

**Built so far:** one node. Control is a library inside the edge, the store is one SQLite file
in the state directory, and a live session, an agent's handle, a run's driver, a held call and a
Salsa client's link each live in that edge's memory. Of point 2, the store's own code is built:
every statement goes through one seam (`crates/salsa-control/src/db/`) and runs on SQLite or on
Postgres, with one schema and the store's tests on both; and the
server, its dialer and the CLIs run on a Postgres store (`[store] url`), so that nodes on several
machines share it and no file.
Of point 1, and point 3's first part: several `salsa serve` on one machine share a
SQLite store (`[store] path`), each a node with a name, a row in `nodes` and a beat every 2 s
(`salsa node list`), and each start tidies only what is its own; `just dev-cluster` runs them on
one machine behind a front. Of point 8: a node joins with one token (`salsa node
token`, `salsa serve --join`), and the vault stays the same on every node through the store, sealed
under an instance key that only the keys processes hold.
Of point 4: each node's own key, a hello bound to the
TLS connection it rides, and the relay that carries a person's resume, join and watch and their
session's thumbnail, files and end to the session's node, with Live listing every node's sessions.
Of point 6: a node silent for 15 s is given up by one of the others, which
closes its sessions `node_lost`, drives its runs, and forgets its held calls and agents' places;
a node that only stood still stops driving its runs by its own clock, and starts its edge again
when it finds it was given up.
Each point
ends with the pieces of work that build it.

**Its words, and the older ones:**
- A **node** is a whole `salsa serve` on one machine. "Gateway" and "gateway node", here and in
  the other designs, mean a node.
- The **store** is the instance's one database. "Control" is no service: its code is a library
  in each node's edge, and "control is unreachable" means the store is, or a node's link to it.
- The **relay** is the cluster's own link from node to node.
- The **node agent** of §4 and of `security.md` is the node. Whether its duties get a process of
  their own was settled with the outage model (§2, "Built so far"): they stay in the edge.

**The ten points:**

1. **One kind of node.** Every node is a whole `salsa serve`: supervisor, keys, edge, dialer and
   the per-session processes, as one server is today. One node is a complete deployment, and a
   cluster is several of the same. There is no separate control service, no message bus and no
   connector tier to run.
   - *Built by:* a second `salsa serve` on the same store is a second node, with
     a name that outlives its restarts, listed by `salsa node list`, and tidying only what is its
     own at its start. `just dev-cluster` runs one on a development machine.

2. **One store.**
   - SQLite in the state directory by default, with nothing else to install: the small
     deployment, unchanged.
   - `[store] url = "postgres://…"` for nodes on more than one machine.
   - The same schema and the same store API on both, and the store's tests run on both.
   - Several nodes on one machine may share one SQLite file (`[store] path`). That is how a development
     machine runs a cluster cheaply. A network filesystem is not a way to share it.
   - *Built by:* one seam for SQL, and every store module's tests passing on both stores; the
     server, the dialer and the CLIs on `[store] url`, and nodes on different machines; a node
     that rides out the database stopping; TLS to the database; an instance taken from SQLite
     to Postgres without starting over; and `[store] path`.

3. **What lives where.** A live session, an agent's handle, a run's driver, a parked held call
   and a Salsa client's link live in the memory of one node, and the store says which node.
   Whatever a different node needs to answer a request is in the store. No sticky load balancer
   is asked of the operator: each request of a sign-in, a launch or an agent's task may reach a
   different node.
   - *Built by:* every row that is one node's own says whose it is; what one node begins, any
     node finishes (sign-in, tickets and tokens); a held confirmation is a row in the store; the
     Inbox reads a person's own rows, from every node; the embed kit's events stream is numbered
     once, for every node's events; the store says which node drives each run, and runs are
     listed and followed from it; it says which node holds a Salsa client's link; a row for each
     recording, so every node lists them all; and one audit chain with several nodes writing,
     with the work that is once for the instance done once.
   - *Built:* sign-in, tickets and tokens. What a sign-in, a launch or an authorization keeps
     between its requests (a launch code, an OIDC flow, a passkey ceremony, an authorization
     request or code, a step-up, an embed grant, a Teams link code) is a row of the store's
     `held`, by the SHA-256 of its id (a Teams link code, short enough to guess from that, by a
     tag under the edge's key), sealed with the edge's key, taken once by compare-and-swap; what
     is good once (a ticket's `jti`, a DPoP proof, a client assertion) is a row of `spent_once`,
     the first writer winning. Each node signs tickets and access tokens with keys it makes and alone holds, and
     publishes their public halves with its edge id (`signing_keys`): any node verifies any
     node's token, whose audience is the edge that signed it. The first-run code is the
     instance's (its SHA-256 in the store), and what an edge seals for another (a held call's
     `requestState`, a Teams link code at rest) is sealed under one key the keys process derives
     from the instance key. No private key and no code is in the store in the clear. Agent runs:
     the node that drives each is in its head (`run_heads`), which each of its writes checks on
     that row, without the writer lock; any node lists a person's runs a page at a time from the
     store, each as its card (its head's, the API's `Run` as its node last wrote it), and follows
     a run's events there; a command to a run going is carried to its node;
     a person's runs going are counted in the store as one starts, under the writer lock; and a
     node's start goes on with every run of its own that hasn't ended, in two reads. The
     conversation its runner goes on from is kept until the run ends, and dropped by the write of
     its end; those an older salsa left are dropped once an hour, 20 a write, by one node for all.
     An ended run's events stay. Two things not built that would bound what they take: a setting
     that removes runs some days after their end (off by default, since a person may look at an
     old run); and each ended run's events in one zstd piece, in a table of their own, by the hourly
     drop above. Measured on 30 short runs of real models (215 kB of events): 3.3 times smaller at
     level 3 (2.0 to 4.0 a run), 3.5 at level 19, and 3.1 times as a SQLite file. A salsa from before
     would show such a run with no steps, so the store may hold one only once it takes no such salsa
     (`takes_from`): one upgrade after the one that brings it. That gain is late and small beside the
     recordings', so it waits. A start's key (`run_keys`): the same start sent again
     to any node is its run, looked for in the transaction that counts the person's runs, so two at
     once are one run; it is kept with the run. A node from before keys refuses one (400, an unknown
     member) and starts nothing, which is why it is a member of the body and not a header. A Salsa client's link: the node that holds it is its row's in `client_links`; a session on another
     node asks that node for the stream, and the stream dialed back to any node is carried to the
     session's by its id; and what ends a link (a newer link, a removal, an enrolment, written by
     any node or CLI) reaches its node through the clients' numbered events (`client_events`),
     which each node reads once a second, whatever its links: an idle link reads nothing.

4. **Any node answers.** A request about something another node holds is carried there over the
   relay, and the caller sees no difference. Nodes authenticate each other on it with keys the
   store publishes, and nothing but a node of the cluster can use it: each node's Ed25519 key,
   which its keys process alone holds and whose public half is in `node_keys`, signs a hello (its
   name, the node it is for, a time within a minute, a nonce) that the other checks against the
   store (`salsa_control::trust`, `POST /cluster/hello`, which answers with its own). A node an
   admin removed (`salsa node remove`) has no key there, stops at its next beat, and its state
   directory never starts again. The relay's hellos are bound to the TLS connection they ride (its
   exporter, signed into each hello), so neither a hello nor its answer proves anything on another
   connection; the node that dials checks the answer before anything of a person's crosses. Then
   an SWP connection whose ticket joins, resumes or views a session another node holds is carried
   there message by message, and the API's operations on such a session (thumbnail, file, an
   admin's end, the launch that joins or resumes it) request by request; the session's node checks
   the caller itself, as for a direct request. A link that breaks to a node that is gone tells the
   page `Closed { node_lost }`. Going straight to the
   right node (each node's own public URL, which keeps WebTransport) is an optimisation on top,
   never a requirement.
   - *Built by:* people's sessions (resume, join, watch and take over through any node, with
     files and thumbnails, and Live listing them all); an agent's calls reaching its session on
     whichever node holds it (MCP, REST and `salsa exec`); a recording made on one node playing,
     verifying and exporting from any; a connection straight to the session's node, with no
     second hop; and each node's key, which the relay knows it by.

5. **Placement.** A new session opens on the node its connection reached when that node has
   room, else on the node with the most room. `at_capacity` means every node is full. A draining
   node takes nothing new. A node's room is what its `[budget]` (§4) has left, kept in the store,
   and an agent's limits hold for the cluster as a whole, not once for each node.
   - *Built by:* a full node handing a launch to one with room; an admin seeing the nodes and
     draining one, for an upgrade node by node with no session cut; and that upgrade across a
     change of the store's schema.

6. **A node's death** ends its sessions, as a server's restart does today (their target legs die
   with it), and no more: another node closes them in the audit log, takes over its agent runs,
   and its Salsa clients link to another node. One node tidies, not each, and a run never has
   two drivers: a node that was only slow, and finds that the cluster gave it up, stops what the
   others took.
   - *Built by:* its sessions ending with a reason, its runs carrying on from another node, and
     nothing happening twice; and a client linking elsewhere, its reconnect spread by jitter.
   - *Built:* the loss. At each beat a node gives up each other node that has been silent for 15 s
     of the time it was awake itself (`Awake` in `salsa_edge::cluster`: a gap of 6 s in its own
     beats, by the store's clock or its own, starts that time again, so nodes paused together give
     no one up). Giving up is one immediate transaction (`Store::node_give_up`), so of the nodes
     that try, one does: a row of `node_losses` (store 41) for that start of the node; its open
     sessions closed `node_lost` (and kept a day in `lost_sessions`, so that a page that comes
     back to one is told why it ended); its runs going moved to the giver in `run_heads`; its
     agents' places, its held calls and its embed sessions forgotten, the stream's `started`
     moved. The giver then removes its agents' sandbox targets and drives its runs as a restart
     resumes them (`runs::take_over`). A run's write names its driver: one from another node is
     refused (`put_run`). A node whose last beat the store wrote began 10 s ago or more, by its
     own `CLOCK_BOOTTIME`, makes no tool call and asks no model (`Trust::driving`); a beat that
     finds it given up stops its edge, which writes nothing of what was taken, and the supervisor
     starts another, which adopts no kept session the audit log says ended and starts as the node
     again, taking back nothing.

7. **Kills and what waits for a person** travel through the store, not a bus. Every node reads
   the kill log every 100 ms already (`crates/salsa-edge/src/kills.rs`). A held confirmation, a
   run that waits for a reply and an agent's request for a person are rows in the store that
   name the node where the call is parked: a decision made at any node reaches it, and the
   person is told once.
   - *Built by:* held calls that are the store's, decided at any node; what waits for a person,
     listed from the store for that person alone; what an embedder's backend is told, from every
     node; and a kill made by the CLI ending an agent's session on a node within 2 s. What a
     node does when it can't read the log is §2.
   - *Built:* held confirmations. Each is a row of `approvals` that names the node its call is
     parked on, with its call and screen sealed with the instance's key: every node's Inbox lists
     it and any node decides it (a compare-and-set, so of two decisions at once one is made). A
     node looks in the store every 100 ms for decisions on the calls parked on it, and its start
     forgets those it held, as one server's restart did. The Inbox's poll (`waiting_get`) reads
     the person's own rows alone, whatever the server holds: their approvals, their runs, and
     their agents' sessions' cards (`agent_cards`, which the node that holds each session writes
     as it changes). A poll that waits reads them again when something of theirs changes on its
     node, and else once a second, for the other nodes' changes.

8. **Joining** is one token: `salsa node token` on a running node, `salsa serve --join TOKEN` on
   the new one. The instance's keys and vault reach the new node, and stay the same on every
   node. No private key and no secret's value is in the store in the clear, and the edge still
   never holds one.
   - *Built by:* the token, and the vault kept the same through the store; and each node's key,
     which the relay knows it by, and removing a node.
   - A node nobody types for (a container, an autoscaler's machine) starts from the instance's
     file instead: `salsa node file --new` once, `salsa serve --instance-file FILE` on each node.
     The first node on an empty store makes the keys and keeps them there, sealed under the
     file's secret, for the others.

9. **The bar** this plan reads into "thousands of machines": one instance with 5,000 target
   computers (most behind the Salsa client), 2,000 live sessions and 1,000 agent runs at once,
   on about ten nodes, each added node adding its capacity (PLAN §5.3's numbers for a node, and
   this document's §4 for its formula). An instance of that size must also cost nothing for
   being large and idle: a list reads a page, and an idle client's link costs the store nothing.
   - *Held to it by:* a seeded instance at the bar on three nodes, measured on one machine, and
     held every day; three real nodes on Postgres behind a load balancer, with thousands of
     simulated computers, a node added and a node killed; and every day's checks using the app
     on three nodes behind a front, while still proving one server on SQLite.
   - *The instance's size is built by:* five thousand targets, in folders, enrolled with one
     key; five thousand Salsa clients linked at once; a fleet's clients moving to a new build
     with no visit to each computer; and each list (Live, the recordings, the audit log, the
     admin's lists) read a page at a time.

10. **Not planned here:**
    - nodes with different reach: every node is taken to reach every target it can dial, and a
      computer that a node can't dial is what the Salsa client is for;
    - regional cells and data residency;
    - tenants and per-tenant shards;
    - a connector in each site: the Salsa client is the path into a network with no inbound
      port;
    - several edge processes on one node (eBPF steering);
    - Kubernetes packaging.

    No planned work brings them.

**The small deployment stays as it is.** One `salsa serve` with no `[store]` and no `[node]` is a
cluster of one, on this same code: SQLite, no database to install, no token, no relay opened.
A change that touches what one server does ends with one server alone passing every check it
passed before, and that is a check of every day's run.

**Passed over:**
- **The earlier plan's control replicas, bus and leased gateways.** It needs the edge's 150,000
  lines split along a network boundary that the code never had, and three new services for an
  operator to run.
- **One primary node that owns SQLite,** with the other nodes' store calls sent to it. That is
  a database protocol of our own, with no way to make the store itself highly available.
- **A replicated SQLite** (rqlite, LiteFS). It is less known to operators than Postgres, and
  one more thing to run either way.

## 1. Surviving edge failures

**Supervisor (FD-store pattern):**
- It holds the listening sockets and the edge end of every adapter socketpair, and parses
  nothing.
- When an edge crashes or is upgraded:
  - adapters keep their **target legs for at least 60 s**;
  - a new edge re-adopts their sockets.

**Built so far** (edge-restart survival): the supervisor keeps the edge's ends of each person's
terminal session's adapter, with the edge's record of the session (`ToSupervisor::Keep`); when the
edge dies, it starts another, which adopts them before it is ready (`FromSupervisor::Adopt`), and
each page resumes its viewer slot from its last diff (`crates/salsa-edge/src/hub_kept.rs`). An
agent's ssh session on a target of the inventory is kept the same way by its task, and adopted
with its handle, so that its next call answers on the new edge and the jobs its adapter streams
go on (`crates/salsa-edge/src/agent_kept.rs`), with its lease (a person's take-over goes on: a
change of the lease is answered once the supervisor has its record, `ToSupervisor::Sync`). A
tty job's watch session is kept as a person's terminal is, and adopted after its agent's session,
so that its watchers resume it as a terminal page does. An agent run's runner is kept by its run's id, and
the new edge drives the run on it, telling it that another edge answers (`ToRunner::Again`): it
sends its request in flight again in full, but a tool call, which it answers as interrupted
(`crates/salsa-edge/src/runs/mod.rs`). A sender that died inside an IPC message leaves its
peer's reader whole (`salsa-ipc`'s framing, `FLAG_CONT`). T10 is `salsa-dev bench restart`
(`sandbox.t10`). A person's `full` desktop on a target of the inventory, whose display may
start again at an `Epoch`, is kept as a terminal is (its adapter alone, the hub's record naming
its viewers' egresses and what the hub learnt of its host); its display processes are killed with
the edge, and the new edge starts its own and asks for an `Epoch`: V viewers resume from a key
frame, and a passthrough primary on V (its replay buffer went with the edge), which may return to
passthrough at a later `Epoch`. The storm control is a token bucket per node (`[resync]`,
`crates/salsa-config/src/resync.rs`): a display started again and a join's key frame each take an
event before they are asked for, and key frames are charged their bytes as they go. T10 for
desktops is `salsa-dev bench restart --desktops` (`sandbox.t10.desktops`).
Make-before-break on one binary: SIGHUP has the
supervisor start a second keys process and edge beside the serving ones; once that edge's start
has come as far as adopting (`ToSupervisor::Adopting`), the serving edge is told
`FromSupervisor::HandOver`: it stops accepting (QUIC Initials go unanswered, and are sent again to
the new edge), lets its HTTP connections finish what they carry within a second while the SWP
connections serve on (a TLS handshake under way goes on, a connection's first request is
answered, a long poll answers at once, and each connection then closes, so that its client's next
request reaches the new edge), closes each SWP connection with `MOVED` (4005), which the page
resumes on at once, and, once the supervisor has its last `Keep` (`Sync`), exits as a dead edge
would. The new edge then adopts what it kept, and only then takes up the node's own files, which
one edge at a time writes (the anchor log, the witnesses' cursors, the SIEM's and the upload's
state, what `spool/` and `video/` hold half made): the serving edge anchors and delivers until it
exits, and a log read before would be forked by the next anchor. A new edge that fails before
adopting is killed, and the serving one never hears of it. The two edges never serve at once,
which a shared UDP socket and the node's own work (its beats, its runs, its start's tidying)
would need. A viewer's gap is the new edge's adoption and its start after it; a new connection
waits in the listener's backlog from the hand-over on, through the old edge's finishing too (a
few milliseconds unless a request in flight takes longer, and a second at most). Not yet: another binary (the
tree's Landlock lets it execute only the file it started from). Lean desktops are still to
come.

**Clients:**
- Stateless-reset and token keys are derived from a node secret, so a restarted edge can reset
  stale connections at once instead of leaving clients to hit quinn's 30 s idle timeout. Built:
  the secret is `<state>/tls/quic-secret`, which the edge makes at its first start and reads
  before its sandbox; every edge of the state directory derives the same keys from it (HKDF: the
  reset key, the connection IDs' key, without which the new edge drops the old connections'
  packets unanswered, and the token key), and another node its own, so that no node resets
  another's connections (`QuicKeys`, `crates/salsa-edge/src/quic.rs`). A page on WebTransport
  whose edge was killed gets its reset at its next probe and resumes at once.
- A 1 s application heartbeat detects failure quickly.

**Resync storms:**
- A token bucket per node limits resyncs to about 50 events/s and about 50 MB/s. It covers
  `Epoch`s **and V IDRs**: 1,000 sessions × 200 KB would otherwise burst 200 MB.
- V viewers resume with an IDR, and terminals with a diff. Only passthrough viewers past their
  replay bound need an `Epoch`.

**Planned maintenance:** server-initiated make-before-break migration to a sibling edge.
- Phase 1: two edges per node under the supervisor. Built for one binary ("Built so far" above):
  the second edge is started and checked before the first hands over.
- Phase 2: K edge shards with eBPF reuseport steering by QUIC connection ID.
- With several nodes, a node is taken out by draining it: it takes nothing new, and what it
  holds goes on until it ends ("Several nodes", point 5).

**Pre-auth hardening:**
- a separate low-weight handshake thread pool;
- QUIC Retry above a half-open threshold;
- per-prefix Initial limits (XDP optional);
- per-IP and per-tenant caps;
- 5 s deadlines for TLS and for the first frame.

*Built so far* (`crates/salsa-edge/src/pre_auth.rs`, `[pre_auth]`): a connection is unproven from
its accept (or its first QUIC Initial) until its first request begins, or its WebTransport
session request is answered, and a WSS or WebTransport session until `Welcome`; each holds a slot
of its address (an IPv4 address, an IPv6 /64) meanwhile, `per_address` at most (64). Past them a
TCP connection is closed at its accept, an upgrade answered 429, and a QUIC Initial from a
validated address refused, from an unvalidated one sent a Retry (a forged source can't shut out
the address it names); above `quic_retry_above` unproven QUIC connections (256) every unvalidated
client gets a Retry. The deadlines are 5 s each: TLS, the first request after it, the QUIC
handshake with its session request, and `Hello`. Refusals are counted by transport and reason
(`per_address`, `deadline`) with the Retries: the telemetry's `salsa.pre_auth.refused` and
`.retried`, and a `pre-auth refusals` warning at most every 10 s. `uncapped` lists the addresses
not capped: the host's loopback ones by default, which a proxy on the host connects from. Not yet:
the handshake thread pool, per-tenant caps (nothing before authentication names a tenant: the
caps count addresses) and XDP.

**Process memory:**
- the edge and supervisor get OOM protection;
- every per-session process has `memory.max`.

*Built:* each process sets its `oom_score_adj` as it applies its sandbox
(`salsa_sandbox::Process::oom_score_adj`): the supervisor and the edge -900 where they may (with
`CAP_SYS_RESOURCE`, or started there: the release's unit has `OOMScoreAdjust=-900`), else what
they inherited; above that the keys process and the dialer 100, the GPU broker 300, and every
per-session process 500, counted from what was inherited when that is above 0, so that the order
holds unprivileged too.

## 2. Outage model

This is the single definition used across the plan. It reads in the terms of "Several nodes":
what was "control" is **the store and a node's link to it**, and the "gateway" is a node. It is
about a node that runs and can't reach the store. A node that dies is point 6 there. The outage
model is built for one node, from the kill log's
age ("Built so far", below); the rest is still to come: a
store on another machine, and a node among others. What a server does when the rest of the store
is away is built: open sessions go on, and a launch is refused with a reason
that says so.

**Authorization leases:**
- A node holds an **authorization lease** for each session it runs, valid for **4 h** from the
  last time the store confirmed it, and renewed in batches.
- The **revocation heartbeat** is a node's read of the store's kill log (every 100 ms: point 7).
  The age of its last good read is the staleness, which makes it measurable.
- Time is measured on `CLOCK_BOOTTIME`.

**Resume:**
- Authorized **locally**, by the node that holds the session, while its heartbeat is fresher
  than **T = 5 min**, then re-checked against the store asynchronously.
- Resuming from a **new network** requires the store.
- A resume that reaches another node is carried to the session's node (point 4), which decides.

**Fencing.** Once its heartbeat is older than T, a node **fences** itself: it refuses launches,
resumes and joins.

**Live sessions after T:**
- **Roles with `locking: fail_closed`** (privileged, by default) freeze input at T and terminate at
  2T. This is like Teleport's `lock: strict`.
- **Roles with `locking: lease`** run until a kill arrives or the lease expires (≤ 4 h).

**Kill paths:**
- **Primary:** the store's kill log, which every node reads.
- **Independent:** none is planned. The old one was the connector's, which read the same log
  and cut its reverse legs, and it went with the connector (§5). Its nearest successor is the
  Salsa client: a client's link may be held by a node that still reaches the store when the
  session's node doesn't, and that node could cut the session's stream. No planned work brings it.

**Kill SLOs:**
- **A node that reaches the store:** p99 ≤ 2 s, whichever node or CLI made the kill.
- **A node cut off from the store:**
  - T for fail-closed roles;
  - otherwise lease expiry.

**Cut off alone, or with every node.** A node that can't reach the store is in one of two
cases, and can't tell which until the store answers again:
- **The store is away for every node:** no node can give another up, and each node's sessions
  go on under the rules above.
- **This node alone is cut off,** and the others reach the store: to them it looks dead. After
  15 s it is `gone` (point 6), and they close its sessions in the audit log and drive its runs,
  while its target legs are still up.
- **The rules that follow,** which the handling of a node's loss (point 6) and the outage model build between them:
  - A run has one driver at any moment. A tool call acts on a target, where the store can't
    refuse it, so a node that hasn't reached the store for as long as the others take to give
    it up stops driving its runs by its own clock, in both cases. They pause, and carry on, on
    this node or another, once the store answers.
  - A node that returns to find itself given up ends at once every session the audit log says
    ended. Until it returns, those sessions run under the lease and locking rules.

**Recording durability:**
- `recording: fail_closed` freezes input when **local spool durability** lags by **N = 30 s**.
- Off-node anchoring lag alone never freezes input. It is reported.

**Built so far** (the outage model for a node that has lost the store; "control" here is the store
and a node's link to it): a node reads the store's kill log ten times a second, and its view is
as old as its last reading that succeeded, on `CLOCK_BOOTTIME` (`salsa_edge::outage`, acted on by
`salsa_edge::node`). A SQLite store is not read ten times a second while nothing is committed to it. Its
change counter (`PRAGMA data_version`, on a connection that only watches) moves at every commit of
any other connection, in the server or in a CLI, so a look that finds it unmoved knows the kill
log holds what the last reading found. After such a look the kill lane waits for a write to the
store's file or its write-ahead log (inotify; every commit of every process lands there) and
looks at that write, so a kill the CLI writes is read as it is written; two looks are 100 ms
apart at least, as before. While it waits it stands for the view, for two seconds at a time: the
view is as fresh as the asking, and a lane that stopped would let it age from the end of its
word, two seconds later than a lane that read every 100 ms. The store is still read once a
second, which proves it readable and bounds what a lost watch could cost. A store whose files
can't be watched, any store after a reading that failed, and a Postgres store are looked at
every 100 ms, as they always were. The node acts on the view's age every 250 ms once it is
near T, and while it is fresh as far apart as the view is from T, five seconds at most.

The lane's sight of every commit serves the store's other readers too, on a SQLite store: the
clients' events, the vault's entries from other nodes and the sandbox targets' rows are read when
a commit lands, which is the only time they can have changed, and every ten seconds besides;
they were read every second. One thing waits longer for it: a vault change this node couldn't
put in the store is tried again at the next commit or within ten seconds, not within one. A
secret a node doesn't find, or may not type, is looked for in the store before the node says so:
someone may have just added it through another node. Names that don't exist cost one such look a
second, however many ask. What
the clock decides is not read this way: the access sweep and the login sweep (a sign-in's
expiry) are read every second, as before, and a sandbox target's lifetime has a timer of its
own. What waits for a person (`GET /me/waiting`, the page's one poll) is read at a commit too,
and at the one instant its answer changes with nothing written: the earliest pending approval's
expiry, which each read arms a timer for. A person with nothing waiting costs the store no read
between commits. One commit wakes none of these readers: the node's own beat, every 2 s, which
writes nothing any of them reads, and which had each of them read the store again at every beat.
The lane's counter can't say whose commit moved it, but the beat's own connection's can (it
moves at every commit but its own): the lane's is taken past the beat only when the lane had
seen everything before the beat began and the beat's connection saw no other commit until the
lane's counter had been asked again (`Db::run_unread`), so a commit that lands beside a beat is
seen as any other is. The lane's own look while the beat is being written judges nothing (the
beat's write to the log wakes the lane before the beat has ended), and a beat that couldn't be
taken out wakes the readers itself. On Postgres, and wherever the change counter can't be
asked, every reader ticks as it did. From that age: at T (`[outage] stale_after_s`, 5 min) the node is fenced, and
refuses launches, resumes and joins; `locking = "fail_closed"` freezes input at T (the adapters'
`Lock`) and refuses agents' calls, and ends every session at 2T; the lease (`lease_s`, 4 h) ends
them whatever the locking. `locking` is one setting for the server, and the lease one for all of
a node's sessions, renewed by each reading. There is no node agent process: its duties stay in
the edge, which is what reads the store and authorizes (a process beside it could vouch for
nothing the edge can't forge, and the idle server's memory has no room for one). Kill at p99
within 2 s on a connected node is measured (`checks/22-kill-switch-budgets-and-rate-limits/gate.sh`). Not yet: the same on a store that is on
another machine, and the kill SLO across nodes; what a node cut off alone does with its sessions
until it returns (its runs it stops driving by its own clock, and a return given up ends what the
audit log says ended: point 6); `locking` per role; a resume from a new network. A sign-out, a sign-in's expiry and a revoked role reach
live connections: a revoked role ends the sessions it alone allowed (the access sweep), and a
connection whose sign-in ended detaches within a second or two (close 4004), its session kept for
the same person's resume.

### Degradation matrix

| Dependency down | Live sessions | Resume | Launch |
|---|---|---|---|
| The store, or a node's link to it (was: control, Postgres) | Continue under the lease and locking rules above | On the session's node, until T | Fail, with a reason that says the store is away |
| Another node | Those it held end (`node_lost`); every other session continues | For those it held, the page is told the session ended | Continue on the nodes that are left |
| Keys (a node's own keys process) | Continue. SSH reconnects work until certificates expire (≤ 1 h) | Continue | Fail on that node |
| KMS | Continue, using pre-wrapped key pools | Continue | Degraded once the pools drain |
| Vault | Continue | Continue | Fail for vaulted credentials |
| Object storage | Continue, spooling at least 1 h locally | Continue | Continue |
| TSA or witness | Continue; anchoring lag is reported | Continue | Continue |
| IdP | Continue | Continue | Fail for new logins |
| A Salsa client's link (was: a connector) | That computer's sessions end: a stream ends with its link | — | Fail for that computer until its client links again, to any node |

## 3. Control fabric at scale

**Superseded by "Several nodes".** This section planned a control service of several replicas,
with gateways assigned to them by consistent hashing over a message bus. There is no control
service and no bus: every node reads the one store. Where each purpose went:

| What it planned | Where its purpose went |
|---|---|
| A **sequenced revocation and kill log** on a priority lane, separate from bulk traffic | The store's kill log (`kills`, each row with its sequence number), which every node reads every 100 ms (point 7). The priority lane went with the link to control that it was a lane of |
| Each gateway's **ack watermark** as the SLI | The sequence number each node has read up to, and the age of its last good read: §2's heartbeat. The kill SLO across nodes is still to come |
| Resync by delta from the last sequence number | The same read: a node asks for the rows after the last one it has |
| Gateways assigned to control replicas by **consistent hashing** over a message bus; no Postgres LISTEN/NOTIFY for fan-out | Gone, with the replicas. Nodes poll the store, and nothing is fanned out. What a node holds for the others is reached over the relay (point 4) |
| Reconnects with jittered backoff | Kept, for a node's link to the store and for a Salsa client's link to a node |
| Audit anchoring per gateway, in Merkle batches | Each node anchors what it recorded, and any node verifies every node's anchors, over one audit chain |

## 4. Budgets, admission, fairness

**Frame budget:**
- The node agent owns the **frame budget**: `salsa-frame` decode plus software encode, plus GPU
  broker capacity.
- The details are in `display-and-media.md` §3:
  - admission at placement;
  - joiners get stills while there is no budget;
  - under pressure, rungs degrade first, then low-priority `salsa-frame` instances detach.
- **Until the node agent,** the edge keeps the budget for its own node: at
  most `[budget] desktops` desktop sessions with a `salsa frame` (a person's open beyond it gets
  `at_capacity`, an agent's `rate_limited`), and its V encoding within `[budget] encode_units`,
  from fixed costs per rung rather than measured capacity. Watch rungs step down to `half_rate`
  and then `off` (stills) first; a person's own encoder is never degraded. A registered shortcut.
- **With several nodes,** each node keeps its own budget, and the room it has left is in its row
  of the store, written as it changes, for placement ("Several nodes", point 5): a desktop a full
  node has no room for opens on the node up with the most room, carried over the relay, and
  `at_capacity` (an agent's `rate_limited`) means every node up is full. An agent's `[limits]`
  sessions and calls are counted in the store while other nodes are up.

**Fairness and isolation:**
- tenant cgroup weights and per-node caps;
- agent-heavy and `strict` tenants on separate pools.

**Edge scheduling:** the edge has its own cpuset, with short scheduler slices (`sched_setattr`)
for latency-critical threads. T1 is measured at T5 and T5f load.

**Capacity formula:**

`sessions per node ≈ min( CPU ÷ per-class CPU , RAM ÷ per-class PSS , NIC egress ÷ mean Mbps ,
GPU encode capacity ÷ V streams )`

The per-class values are in PLAN §5.3. For example, AWS instances under 32 vCPU are capped at
5 Gbps to the internet.

## 5. Cells, regions, connectors, certificates

**Cells, residency and connectors are superseded by "Several nodes"** (its point 10). What this
section planned, and where each purpose went:

| What it planned | Where its purpose went |
|---|---|
| Regional **cells**, with data residency per tenant (edges see plaintext); anycast for discovery; regional MCP and API endpoints | Not planned. An instance is one cluster on one store, and an organisation that must keep data in a region runs an instance there |
| **Connectors:** a tunnel into each site, with per-session reverse data legs bound to (tenant, session, nonce), and site-affinity groups of 3–5 gateways | The Salsa client. A computer that no node can dial runs it, and it connects out: one link for a computer, held by any node, and a stream dialled back for each session; a fleet of them enrols with one key. A node near a site, with reach the others lack, is not planned |
| **Placement** that minimizes RTT(client→gateway) + RTT(gateway→site), within residency, budget and health constraints | Placement by room (point 5). Every node is taken to be as near to a target as any other |
| Direct addressing for the data plane, behind provider DDoS protection; QUIC-LB server-ID connection IDs where a load balancer is used (for example AWS NLB QUIC passthrough) | Any node answers behind any load balancer, with nothing sticky (points 3 and 4). Going straight to the session's node is each node's own public URL, an optimisation. Whether WebTransport passes a real balancer is measured in the lab. The provider's DDoS protection stays in front either way |
| `hostNetwork` in Helm, because Kubernetes UDP conntrack breaks QUIC rebinding | Kubernetes packaging is not planned. The finding stands for whoever packages it |

**Certificates:**
- wildcard certificates or ACME ARI renewal, to stay within Let's Encrypt rate limits;
- every node answers for the instance's one name, so every node serves a certificate for it:
  with no `[tls]`, the instance's one self-signed certificate, so that a Salsa client's pin
  holds whichever node answers.

## 6. SLOs, observability, chaos

**SLOs:**
- Salsa-caused terminations per session-hour;
- resume success rate and p95 time;
- launch availability;
- kill p99, connected and partitioned;
- recording RPO.

**Observability:**
- OpenTelemetry, with **no per-session metric labels**;
- a per-session **flight recorder** ring buffer, uploaded on demand or on anomaly;
- sketches instead of per-frame events;
- the host readiness check.

**Chaos testing by phase:**
- **Phase 1** (single node, SQLite; gates S7 and M4):
  - kill -9 of the supervisor's children (edge, adapter, `salsa-frame`, encoders, dialer, node
    agent);
  - a full spool;
  - S3 503s;
  - clock skew;
  - Initial floods;
  - a reconnect storm of 1,000 sessions.
- **Phase 2** (several nodes):
  - Postgres failover;
  - KMS throttling;
  - a node's loss (it was control-replica loss);
  - network partitions, of a node from the store and of a node from the others (to verify the
    kill SLOs, and §2's "Cut off alone, or with every node");
  - a reconnect storm of 10,000 sessions;
  - a storm of Salsa clients linking again after a node's restart (it
    was connector loss).

**Drain and patching:**
- a draining node takes nothing new, and is upgraded once what it held has ended;
- a maximum session age;
- RDP migrates across nodes via staggered ARC with a sealed credential hand-off;
- SSH can't migrate, so agent jobs run detached with target-side spools;
- CVE response follows `security.md` §11.

**Containers:**
- delegated cgroup v2;
- `podPidsLimit`;
- Ubuntu 24.04+ AppArmor user-namespace rules;
- pooled cgroups, to avoid dying memcgs under agent churn.

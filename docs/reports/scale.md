# Salsa at scale

What Salsa costs at the scale it is designed for (the bar: 5,000 computers, 2,000 live sessions
and 1,000 agent runs on about ten nodes), measured in December 2026. Most of it was measured on
one machine, a 7-core, 24 GB arm64 VM shared with other builds, the load beside each number. The
checks' `scale.*` lines (`checks/scale/gate.sh`) hold what this records; "The cluster in the lab",
at the end, is what real machines on AWS showed.

## The bar on three nodes

`just scale` (`checks/scale/bar.py`; the harness README's "The scale report: just scale") runs
three release nodes on one Postgres (`tools/pg-scratch`, `[store] url`) behind the harness's
front, seeds the bar's instance (`salsa-dev seed`: 5,000 targets in 200 folders, 500 people,
50,000 recordings, 2,000,000 audit entries, 2,000 live sessions and 1,000 runs going, 200 of the
person's ended; then `ANALYZE`, as autovacuum would have), links 4,000 simulated computers
(`salsa-dev fleet`, through the front), and measures it idle, each list's first page, 100 people's
terminals, 100 agents' terminals, 8 desktops and 12 fake-provider runs held running, the relay, a
waiting run, and the capacity of one, two and three nodes. It writes the measured part below and
`docs/reports/scale.json`. One such machine can't hold the bar's sessions; it shows the two things the
bar rests on: what nothing costs at the bar's size, and that a node added is its capacity added.

**What it shows:**

- **Nobody using it, the bar's size costs the nodes nothing more, and the store some reads.** The
  three nodes make the same 41 store calls a second (13.6 each: their beats, leases and duties)
  empty and seeded, and Postgres the same 51 transactions; their CPU stays about 1% of one CPU
  for the three. The 5,000 targets, 50,000 recordings, 2,000,000 audit entries and 2,000 live
  sessions are read by nothing (under 10 rows a second, against an empty instance's 20). What does
  grow: every run's row is read about 1.5 times a second (3,500 rows a second for 1,200 runs), and
  every client link's (1,500 a second for each 1,000 links), by `Store::nodes()`'s counts; and the
  edge whose spool holds the 50,000 recordings holds 66 MB more than the others after its start
  (each edge holds about 13 MB more for the rest of the instance).
- **An idle link** costs 26 kB on its node and 0.44% of one CPU for 1,000, and no store call: what
  "Thousands of Salsa clients", below, recorded on one node (20 kB, its links dialed 8 at a time;
  0.45%, none), behind a front and on Postgres.
- **Each list's first page** reads its page (51 to 161 rows, 1 to 5 ms) for a person's targets, the
  runs, the recordings, the audit log and the Inbox's held calls and agents' sessions, whatever
  the instance's size. Four read more: Live (12,700 rows, 23 ms: every session open elsewhere and
  every link and run), the admin's targets (12,100: every client, link and enrolment), a site's
  targets with its subfolders' (4,400: every membership of its folders) and the Inbox's waiting
  runs (390: every run of the person's).
- **Capacity by nodes:** with `[budget] desktops = 4` a node, one node carries 4 desktops, two
  carry 8 and three 12, each with its frames, and the next is refused `at_capacity` each time. A
  desktop that a full node places on another and relays has its first frame as one opened at home
  there (220 ms against 216, p50 of five each).
- **The relay** adds 0.14 ms to a terminal keystroke's echo, 0.4 ms to a desktop's, and 2.2 ms to
  an agent's `observe` (its whole answer, a PNG), with all the above open.
- **The store's part:** a person's terminal makes 0.03 Postgres transactions a second, an agent's
  terminal 0.006, a desktop about 1 and a running run about 1 (measured on 100, 100, 8 and 12). A
  waiting run's check runs its command on a session kept from the check before: **6 transactions,
  6 store calls and 49 rows read each** when measured below (49, 24 and 770 if each check opened
  and closed a session), and leaves no row in `jobs`. Two of the six were its command's poll
  reading, before and after, what is withheld from the job's output; a job with no tty has nothing
  withheld, and its session no longer reads that, so a check now makes 4 store calls (`runs/mod.rs`,
  `a_waiting_run_s_checks_leave_no_job_record`, which fails at 5 a check). The instance's checks
  a second are bounded (`[limits] run_checks_per_s`, 200 by default, each node its share): runs
  that want more wait their turn, and say so.

### What the bar needs

The bar is 2,000 live sessions and 1,000 agent runs on about ten nodes of 16 vCPUs and 64 GB.
From the numbers here, `docs/reports/m2.md`'s density bench (PSS on a 16 vCPU / 64 GB machine) and PLAN
§5.3's per-class costs; a row marked *estimate* rests on PLAN's figures or arithmetic, not on a
measure of that class at that size.

| 2,000 sessions of | What bounds a node | A node carries | Nodes for 2,000 | |
|---|---|---|---|---|
| a person's terminal | memory: 4.1 MB PSS (m2; 14.7 MB RSS here, which counts the shared pages) | about 16,000 | 1 | measured |
| an agent's terminal | memory: 2.7 MB PSS (m2) | about 25,000 | 1 | measured |
| a `lean` desktop | the network, at PLAN's 3 Mbit/s each | about 1,000 | 2 | *estimate* |
| a `full` desktop, office content | memory at 1080p (m2: `salsa frame` 70 MB with the full cache) | 250 to 400 | 5 to 8 | *estimate* (PLAN §5.3) |
| a `full` desktop, full-motion video | CPU: 0.7 to 1.4 cores each, software decode | 30 to 100 | 20 to 67 | *estimate* (PLAN §5.3) |
| a `strict` desktop | the GPU | 50 to 100 a GPU | 20 to 40 GPUs | *estimate* (PLAN §5.3) |
| **1,000 runs** | memory: a runner (13 MB RSS) and its session's adapter (14 MB) | about 2,000 | 1 | measured idle at its model; *estimate* for its turns' work |

The 4,000 to 5,000 computers' links are nothing to a node (5,000 are 130 MB and 2% of one CPU).

**The store, on one Postgres, at the bar** (*estimate*, from the per-session rates above): the ten
nodes' own 170 transactions a second; 2,000 desktops about 2,000 (2,000 terminals about 60);
1,000 runs running about 1,000; and 1,000 runs waiting at most 800 more, whatever their
`check_every`: at most 200 checks a second at the default bound, 4 transactions each (about 70 with
`check_every` 60). About 3,200 to 4,000 a second in all, and idle reads of about 37,000 rows a second (`Store::nodes()` on
ten nodes, with 1,000 runs and 5,000 links). One Postgres of 8 vCPUs carries that: simple
transactions run at ten thousand a second and more on such a database (an estimate; "The cluster
in the lab" measures Postgres's load).

**What gives out first:**

1. **A node's CPU, for full-motion desktops.** The bar's ten nodes carry 2,000 sessions of every
   class but `full` video (300 to 1,000 on ten nodes) and `strict` (GPUs): those take 20 to 67
   nodes, each node added its capacity added (the capacity measure: 4, 8, 12).
2. **Then the store, at about three times the bar** (*estimate*): each desktop and each running
   run is about a transaction a second, so 6,000 to 8,000 of them are a busy database's ten
   thousand, and no node added helps. Not sooner for runs that wait: 1,000 waiting runs at the
   least `check_every` (2 s) want 500 checks a second and get 200, about 1,200 transactions.
3. **Not memory, and not the relay:** terminals, agents and links fit ten nodes ten times over;
   a relayed session costs a fraction of a millisecond a keystroke.

### What it found wanting

- **The idle store reads every run and link:** idle, every run's and link's row is read about 1.5
  times a second (3,500 rows a second for 1,200 runs; 1,500 for each 1,000 links).
- **Live reads every open session:** its first page reads 12,700 rows and takes 23 ms at 2,000
  sessions.
- **Lists that read more than their page:** the admin's targets (12,100 rows), a folder's with its
  subfolders' (4,400) and the Inbox's waiting runs (390).
- **A node's memory grows with its recordings:** 66 MB more in the edge after a start on 50,000
  recordings in its spool.

The checks `scale.idle`, `scale.pages` and `scale.capacity` hold these numbers on `main` each day:
each limit is in `checks/scale/gate.sh` with what it expects.

<!-- scale-bar: begin (just scale writes this part) -->

Measured by `just scale` on 2026-12-11 (commit cbb046ad3), the load beside each number. `docs/reports/scale.json` has all of it.

### Nobody using it

| The instance | 3 nodes' CPU (% of one) | their memory (MB) | store calls/s | Postgres transactions/s | rows read/s | Postgres CPU (%) | load |
|---|---|---|---|---|---|---|---|
| empty | 1.12 | 78.2 | 40.86 | 51.35 | 20.4 | 0.52 | 5.7–6.5 |
| the bar's instance | 1.53 | 186.9 | 40.84 | 50.53 | 3552.0 | 0.5 | 4.6–2.2 |
| and 4,000 idle links | 3.29 | 287.6 | 40.85 | 50.46 | 9694.4 | 0.68 | 1.7–0.6 |

- empty, idle: n1 0.4% CPU, 26.0 MB (salsa keys 10.6, salsa edge 8.8, salsa dialer 3.5, salsa serve 3.1), 13.62 calls/s; n2 0.35% CPU, 26.0 MB (salsa keys 10.6, salsa edge 8.3, salsa serve 3.6, salsa dialer 3.5), 13.62 calls/s; n3 0.37% CPU, 26.2 MB (salsa keys 10.6, salsa edge 8.5, salsa serve 3.6, salsa dialer 3.5), 13.62 calls/s; Postgres's busiest tables (rows/s) {"nodes": 10.5, "signing_keys": 5.3, "node_keys": 4.5, "leases": 0.0}
- seeded, idle: n1 0.83% CPU, 106.2 MB (salsa edge 87.4, salsa keys 11.7, salsa dialer 3.8, salsa serve 3.3), 13.61 calls/s; n2 0.33% CPU, 40.3 MB (salsa edge 21.5, salsa keys 11.7, salsa dialer 3.8, salsa serve 3.3), 13.61 calls/s; n3 0.37% CPU, 40.4 MB (salsa edge 21.7, salsa keys 11.7, salsa dialer 3.8, salsa serve 3.3), 13.62 calls/s; Postgres's busiest tables (rows/s) {"run_nodes": 1761.5, "runs": 1761.5, "nodes": 13.3, "signing_keys": 10.6, "node_keys": 4.5}
- seeded, 4000 idle links: n1 1.42% CPU, 129.0 MB (salsa edge 110.1, salsa keys 11.8, salsa dialer 3.8, salsa serve 3.3), 13.62 calls/s; n2 0.92% CPU, 76.9 MB (salsa edge 58.0, salsa keys 11.8, salsa dialer 3.8, salsa serve 3.3), 13.61 calls/s; n3 0.95% CPU, 81.7 MB (salsa edge 62.8, salsa keys 11.8, salsa dialer 3.8, salsa serve 3.3), 13.62 calls/s; Postgres's busiest tables (rows/s) {"client_links": 6038.8, "run_nodes": 1811.6, "runs": 1811.6, "nodes": 13.6, "signing_keys": 10.6}

Memory is each process's PSS, or its RSS when it isn't dumpable (a sandboxed one's smaps are its own): the keys process, the adapters, `salsa frame` and `salsa encode` count the pages they share in whole.

Seeded against empty: -0.02 store calls/s (1.0×), +0.41% CPU, +108.7 MB, +3531.6 rows read/s. Seeding took 43.3 s, the nodes' start on it 0.5 s.
An idle link: 25.8 kB, 0.44% of one CPU for 1,000, 0.0 store calls/s for 1,000 (4,000 linked in 5.0 s, {"n2": 1333, "n1": 1329, "n3": 1338}).

### Each list's first page at the bar

| List | Request | Items | p50 (ms) | p95 (ms) | Rows read | of which | load |
|---|---|---|---|---|---|---|---|
| a person's targets (the dev user may use all 5,000) | `/api/v1/targets?limit=50` | 50 | 0.97 | 1.17 | 100 | targets 51, target_group_members 49 | 0.9 |
| the admin's targets | `/api/v1/admin/targets?limit=50` | 50 | 4.21 | 8.26 | 12132 | clients 4066, client_key_enrolments 4000, client_links 3966, targets 51 | 1.3 |
| a site's targets, its subfolders' too (1,250) | `/api/v1/targets?group=site-1&deep=true&limit=50` | 50 | 1.63 | 2.6 | 4461 | target_group_members 4166, targets 295 | 1.3 |
| Live (2,000 sessions) | `/api/v1/live-sessions?limit=50` | 50 | 22.74 | 24.18 | 12681 | client_links 4019, audit 2000, open_sessions 2000, session_nodes 2000 | 4.0 |
| the person's runs (200 ended; 1,000 going are others') | `/api/v1/runs?limit=50` | 50 | 3.04 | 8.13 | 161 | runs 55, run_nodes 54, run_cards 52 | 5.1 |
| recordings (50,000) | `/api/v1/recordings?limit=50` | 50 | 4.98 | 7.07 | 101 | recordings 51, users 50 | 4.5 |
| the audit log (2,000,000) | `/api/v1/audit?limit=50` | 50 | 1.24 | 2.15 | 51 | audit 51 | 3.2 |
| the Inbox: calls held for the person | `/api/v1/me/approvals?limit=50` | 0 | 0.76 | 0.96 | 0 |  | 2.2 |
| the Inbox: the person's runs waiting | `/api/v1/me/waiting` | 0 | 1.6 | 2.03 | 402 | runs 263, run_cards 81, run_nodes 58 | 1.6 |
| the Inbox: the person's agents' sessions | `/api/v1/me/agent-sessions?limit=50` | 0 | 0.78 | 0.95 | 0 |  | 1.4 |

Through node 1, 200 requests each. The rows are Postgres's (`pg_stat_user_tables` and `_indexes`: a sequential scan's rows and an index scan's entries) over the requests, by table, less what the idle cluster reads meanwhile (9609.1 a second, {"client_links": 5985.0, "run_nodes": 1795.5, "runs": 1795.5, "nodes": 13.5, "signing_keys": 11.6, "node_keys": 4.5}): good to a few tens, and a table under 5 a request isn't named.

### Capacity by nodes

| Nodes | Desktops carried (4 a node), the next refused `at_capacity` |
|---|---|
| 1 | 4 |
| 2 | 8 |
| 3 | 12 |

Placed: {"n1": 4, "n2": 4, "n3": 4}; every one had frames (at least 2). Then, node 1 full, in turn: a desktop opened through node 1, which places it on another node and relays it, first frame [212.7, 215.0, 219.6, 221.4, 221.8] ms; and one opened through node 2, at home there, [210.8, 215.7, 215.7, 217.1, 217.6] ms (load 3.4).

### What each session and run costs

Added in turn to the seeded cluster with its 4,000 links, a window after each:

| Each | open | CPU (% of one) | memory (MB) | store calls/s | Postgres transactions/s | rows read/s | load |
|---|---|---|---|---|---|---|---|
| a person's terminal | 100 | 0.03 | 14.66 | 0.031 | 0.026 | 0.0 | 1.6–0.7 |
| an agent's terminal | 100 | 0.022 | 14.2 | 0.0 | 0.006 | 3.5 | 0.6–0.3 |
| a desktop (a simulated computer's) | 8 | 0.104 | 41.44 | 0.014 | 0.977 | 0.0 | 0.3–0.4 |
| a run, running | 12 | 0.0 | 26.17 | 0.0 | 1.032 | 12.8 | 0.6–0.6 |

Each is what the class added to the window before it, over the sessions added: idle sessions, held open (a run held at its model's second answer, its terminal open). A 0 is under the window's noise (the idle cluster's own reads come in whole scans of thousands of rows). Memory is RSS for the sandboxed processes (the adapter, `salsa frame`, `salsa encode`, the runner), which counts what they share: `docs/reports/m2.md`'s density bench reads a terminal's PSS as 4.1 MB.

### The relay

|  | at home, p50 (ms) | through another node, p50 (ms) | added (ms) |
|---|---|---|---|
| terminal | 1.675 | 1.817 | 0.142 |
| desktop | 32.658 | 33.056 | 0.398 |
| observe | 3.508 | 5.755 | 2.247 |

`salsa-dev bench relay`, with all of the above open (load 0.6–0.24): a keystroke's echo in a terminal and a desktop, and an agent's `observe` of a desktop (its whole answer, the screen's PNG in it), at the node that holds the session and through another.

### A waiting run

Measured by `just scale waiting` on 2026-12-18 (commit bfd23e5fe).

3 runs waiting with `check_every` 2 made 193 checks in 131.6 s, each one every 2046 ms. Each check (its command, on the session kept from the check before) cost 6.0 store calls, 6.4 Postgres transactions and 48.8 rows read; its CPU, 0.0023 CPU-seconds (load 0.5–0.5).

14 runs waiting through node 1, each checking every 2 s (7 checks a second wanted), with `[limits] run_checks_per_s = 6` (node 1's share 2 a second, the three nodes up): node 1 made 2.0 checks a second (143 in 71.6 s), 13.6 Postgres transactions a second more than before them; 14 of the runs said their last check waited its turn, up to 4 s (load 0.9–0.3).

### A running run's turn

Measured by `just scale turns` on 2026-12-19 (commit cfb94f2af).

16 runs, each looking at its computer's desktop every 20 s, took 96 turns in 131.5 s. A turn (the model's answer, its screenshot's call and the request for the next) cost the store **19.26 statements** in 7.33 transactions, and 1.12 reads of the targets' table: a run at a look every 20 s 0.96 statements and 0.37 transactions a second (Postgres's `pg_stat_statements` over two minutes, less the cluster's own without them; load 0.5 at the window's end). Its statements, a turn:

| A turn | Statement |
|---|---|
| 3.06 | `BEGIN` |
| 3.06 | `COMMIT` |
| 2.01 | `INSERT INTO run_heads (run, node, card) VALUES ($1, NULLIF($2, $4), $3) ON CONFLICT (run) DO UPDATE SET node = COALESCE(` |
| 1.05 | `SELECT pg_advisory_xact_lock($1, $2)` |
| 1.01 | `INSERT INTO run_events (run, seq, event) VALUES ($1, $2, $3) ON CONFLICT (run, seq) DO UPDATE SET event = excluded.event` |
| 1.0 | `INSERT INTO agent_buckets (principal, left_milli, at) VALUES ($1, $2 - $4, CAST(EXTRACT($5 FROM clock_timestamp()) * $6 ` |
| 1.0 | `INSERT INTO audit (seq, entry, hash) VALUES ($1, $2, $3)` |
| 1.0 | `INSERT INTO audit_keys (seq, at, at_max, late_max, actor, who, action, family, subject) VALUES ($1, $2, $3, $4, $5, $6, ` |
| 1.0 | `INSERT INTO run_events (run, seq, event) VALUES ($1, $2, $3), ($1, $4, $5) ON CONFLICT (run, seq) DO UPDATE SET event = ` |
| 1.0 | `INSERT INTO runs (id, owner, spec, state, tokens, created_at, ended_at, stopped_by, unread, wait, saved) VALUES ($1, $2,` |
| 1.0 | `SELECT a.seq, a.hash, k.at_max, k.late_max FROM audit a LEFT JOIN audit_keys k ON k.seq = a.seq ORDER BY a.seq DESC LIMI` |
| 1.0 | `SELECT base_url FROM providers WHERE name = $1` |
| 1.0 | `SELECT body, ends_at FROM held WHERE kind = $1 AND id = $2` |
| 1.0 | `SELECT p.version, p.sha256, CASE WHEN p.version = $1 AND p.sha256 = $2 THEN $5 ELSE p.text END, t.kind, t.tags, (SELECT ` |

<!-- scale-bar: end -->

## Thousands of Salsa clients

`salsa-dev fleet` (`crates/salsa-devkit/src/fleet.rs`; the harness README's "Thousands of Salsa
clients") is N simulated computers in one process: each enrols with an enrolment key, holds the
real client's link (`GET /client/link`, TLS and a WebSocket), dials it again with the real
client's own waits (its `backoff.rs`, compiled in), and answers an open with a stub desktop.
`checks/scale/clients.py` runs one release `salsa serve` (started with the soft limit of 1,024
open files that systemd gives a service), links 5,000 of them, and reads the edge process: its
RSS, its CPU time from `/proc`, and its store calls (`GET /api/dev/clients`, `--dev` only).

### One node, 5,000 idle links

| | no link | 5,000 idle links | for each link |
|---|---|---|---|
| The edge's memory (RSS) | 23 MB | 230 MB (`--dev`), 218 MB (login) | **35 to 41 kB** (four runs); **20 kB** linked 8 at a time |
| The edge's CPU, idle | 0.2% of one CPU | 2.4 to 2.6% | **0.45% of one CPU for 1,000** |
| The node's store calls a minute | 806 (its own duties) | 816 | **none**: the 10 a minute more is the window's noise |

Load 7 to 10 (the fleet itself ran on the same machine); a run at a load of
3.7 read 35.4 kB a link, 0.31% of one CPU for 1,000, and a relink in 4 s with the slowest
request meanwhile 13 ms. All 5,000 enrolled and linked in 7.5 to
17.5 s, 16 enrolments at once.

- **Memory.** With tungstenite's default read buffer a link would cost **146 kB**, 128 kB of it
  that buffer, kept for every idle link. A link's read buffer is 4 KiB
  (`LINK_READ_BUFFER`; a longer message still arrives whole). What remains is the TLS session's
  buffers, the WebSocket and the link's task and channel.
- **What a crowd of dials leaves.** The table's memory was
  read after all 5,000 dialed at once: the edge links 4 at a time, so thousands of dials waited
  their turn, each with its TLS session, and those that waited 10 s were refused and dialed again.
  The allocator keeps most of what they held once they are gone: on one build the same 5,000 idle
  links read 47 to 49 kB each when linked in 3.5 s and up to 60 kB when a slow minute (a store that
  stalled, a load of 10) made them take 26 to 114 s. Linked 8 at a time (`salsa-dev fleet
  --link-at-once 8`, what the measure does now), they read **20.0 to 20.5 kB**, fast or stalled:
  what an idle link holds. A node restarted under its 5,000 clients holds the larger number.
- **CPU.** An idle link is pinged every 20 s: 250 pings a second for 5,000, 2.5% of one CPU.
- **The store.** An idle link reads and writes nothing: a link reads the store
  as it opens (its token) and writes its row as it opens and ends. The node's own duties (its
  beat, the clients' events once a second, its leases) are about 800 calls a minute with or
  without links.
- **Open files.** Each link is a socket. A service under systemd starts with a soft limit of 1,024
  open files, which would have stopped a node near 1,000 links: the edge now raises its own soft
  limit to the hard one (524,288 under systemd), and says so in its log. The measure starts the
  server at 1,024 and links 5,000.

### A restart's storm

The node killed (every process at once, SIGKILL, as its machine dies) and started again on its
state directory and port, with the 5,000 clients dialing as the real client does (about 1 s after
the drop, doubling to 30 s, each wait drawn from its upper half):

| | `--dev` (the admin's first page of targets) | login (a whole sign-in through the IdP) |
|---|---|---|
| The server down | 0.4 s | 0.4 s |
| Every client linked again, from the start | **3.5 s** | **3.6 s** |
| The most failed tries in a row of one client | 1 | 1 |
| A person's request every 0.5 s meanwhile | 8, slowest 9 ms | 8 sign-ins, median 0.10 s, slowest **0.49 s** (0.08 s quiet) |

No client was in an error loop: the only failures were a few connections refused while the
server was down (7 and 4 tries). The server links at most 4 clients at once (`LINK_AT_ONCE`, fewer
than the store's 6 connections, so that one is always free for a person's request); a link that
waits 10 s for its turn is refused 503 with `Retry-After`, and its client dials again after its
own wait. At 1,400 links a second this node never made one wait that long.

### Three nodes behind a front

`checks/scale/clients_cluster.py` (three release nodes on one SQLite store and the harness's
front), and the same by hand on `just dev-cluster 3` (debug nodes):

- **Spread:** 5,000 clients linked through the front, 1,663 / 1,666 / 1,671 on the three nodes
  (`client_links` in the store); on `just dev-cluster 3`, 1,667 / 1,666 / 1,667.
- **A node killed:** its 1,666 links came back on the other two, 2,774 / 2,226 (the harness's
  front skips a refused node to the next, so one of the two takes more), every client within
  7.2 s, none with a failed try; they stayed there. On `just dev-cluster 3`, 2,223 / 2,777.
- **Sessions:** desktops on 20 clients picked at random, 7 before the kill (through the front and
  each node) and 13 of the killed node's clients as each came back, each with its first frame.
  On `just dev-cluster 3`, 20 desktops through the front during the move, all with a frame.

### What a 16 vCPU / 64 GB node should carry

From the numbers above, for links alone (an estimate: the measuring machine's CPUs are arm64 cores
shared with the fleet, and the storm's rate is the measure that matters most):

- **Memory** is not the bound: 50,000 links are 1 GB, and up to 3 GB after a restart's crowd of
  dials (5% of 64 GB).
- **Idle CPU** is not either: 50,000 links are about a quarter of one vCPU, for their pings.
- **The storm** is: after a restart every link comes back within about a minute's backoff, and
  each costs a TLS handshake, a read and a write of the store. This node linked about 1,400 a
  second while sharing its CPUs with the fleet; at that rate 50,000 are back in about 36 s.
- **So: about 50,000 links a node**, a restart of it settling within a minute. The bar's 5,000
  computers are 500 a node on ten nodes, or all of them on one.

The line `scale.clients` fails when a link's memory passes 30 kB (60 before its links were dialed 8 at
a time), when 1,000 idle links add more
than 20 store calls a minute, when they cost more than 2% of a CPU, when the storm takes over 90 s
to settle or a person's request during it over 5 s.

## Agent runs on one small server

How many agent runs one small server carries, and what gives way first, measured on 29 December
2026. Salsa ran from its release tarball as the operator's guide's systemd service on an AWS
`c7i.large` (2 vCPU of amd64, 3.8 GB, a 30 GB gp3 disk, Ubuntu 24.04), alone. The computers, the
model and the browsers were on an `m7i.2xlarge` beside it: TigerVNC desktops of 1280x800 with a
terminal, one sshd, and a scripted model that takes 5 s for each step and nothing to think. A step
is a command, or a click or typing and the picture after it. "Late" is how much later than the
script's 5 s a step's request reached the model: Salsa's part and the computer's. Memory is
PSS, all of Salsa's processes together.

| Runs | People | CPU of the machine | Memory | File descriptors | A step late, p50 / p95 / most | Recordings and store |
|---|---|---|---|---|---|---|
| 1 ssh | 1 | 0% | 68 MB | 105 | 44 / 51 / 51 ms | 9 MB/h |
| 5 ssh | 1 | 1% | 101 MB | 252 | 44 / 49 / 60 ms | 98 MB/h |
| 10 ssh | 1 | 1% | 140 MB | 422 | 43 / 48 / 58 ms | 186 MB/h |
| 16 ssh | 1 | 3% | 186 MB | 628 | 50 / 65 / 81 ms | 293 MB/h |
| 40 ssh | 3 | 15% | 389 MB | 1,449 | 49 / 60 / 80 ms | 671 MB/h |
| 1 desktop | 1 | 1% | 203 MB | 143 | 62 / 681 / 681 ms | 143 MB/h |
| 5 desktops | 1 | 4% | 375 MB | 373 | 61 / 673 / 678 ms | 720 MB/h |
| 10 desktops | 1 | 7% | 572 MB | 656 | 648 / 676 / 690 ms | 1.4 GB/h |
| 14 desktops | 1 | 11% | 745 MB | 885 | 66 / 678 / 852 ms | 2.0 GB/h |
| 20 desktops | 3 | 16% | 1,156 MB | 1,238 | 134 / 684 / 849 ms | 2.9 GB/h |
| 40 desktops | 3 | 32% | 1,859 MB | 2,378 | 240 / 719 / 1,368 ms | 5.7 GB/h |

Each row is one run of 90 s to 4 minutes, and one person's rows (up to 16) were taken on a server
just started, three people's on one that kept 500 ended runs in memory, about 0.2 GB of it. A
desktop's step is late by about 60 ms for a click and 650 ms for typing with Return, so its p50 is
one or the other as the two fall. At 1, 5 and 10 runs a person took a desktop over in 5 to 10 ms
and handed it back in 4 to 12, and the Runs page showed in 0.1 s.

**What gave way first** was never the machine:

- One person's 17th run is refused (`you have 16 runs going, the most at once`), now a setting,
  `[limits] runs`.
- The desktop past `[budget] desktops` (14 on this machine by default). Its run failed for good;
  now it waits for a place and its row says what for.
- **The computer the agents work on.** Each command started a process there for each job it
  keeps, a day's: at 2,700 kept jobs, 20 runs' steps were 1.1 s late at p50 and 40 runs' 2.5 s,
  35 s at worst, with a load of 996 on the 8-CPU host. It looks once a minute now and starts none.
- **The disk.** Full, it stopped new sessions and left those under way unrecorded, and nothing
  told the admin; once there was room, it recovered with no restart, and the audit log verified.
  Operations and the log now warn before.

**An hour at a steady 30 runs** (15 on ssh, 15 on desktops, three people with the app open; each
run ends at its 50 turns and another starts, 465 in all): file descriptors 1,448 to 1,456;
recordings 1.0 to 3.4 GB; the store 102 to 247 MB, 150 MB an hour, and nothing removes ended runs
from it; the edge's memory 277 to 537 MB, for it keeps the newest 500 runs with their events.
Driven past that on the 8-CPU machine (1,100 ssh runs of 48 commands, 40 at once, one server in
`--dev`), it was 31 MB at the start, 390 MB at 500 ended runs, 421 at 700, 441 at 1,000 and 449 at
1,100: about 50 MB for each 100 runs until then, 8 to 16 after. What grows after the first 500 is
not what the server keeps but free memory in the allocator's hands, as a count of both showed on
2026-12-29 (2,005 ssh runs of 16 steps, 16 at once, on SQLite, on a 7-CPU arm64 machine with other
work on it, load 10 to 23): from about 700 runs to 2,005, what is in use stayed between 105 and
112 MB, 4 MB more at the end than at the start of that, while the free part went from 38 to 68 MB.
So no leak was found, but one of up to about 3 MB for each 1,000 runs can't be excluded. Of that store's 585 MB, 324 were the
runs' events (nearly all of it what commands answered), 221 the runs' rows (each run's saved
conversation, then kept after its end and now dropped at it) and 33 the audit log. The edge's CPU grew from 20% to 34% of one CPU, reading
each person's newest ended runs again at every change of any; with that mended, half an hour of the
same took 17 to 20% from its start to its end.

**Not measured:** RDP, larger or busier screens, people watching many desktops, a real model's
pace, more than one hour, and arm64.

## The cluster in the lab

The cluster on real machines, on AWS: three nodes of the
reference size on arm64 (m7g.4xlarge: 16 vCPU, 64 GB, Graviton3), a Postgres 16 on an m7g.xlarge
(4 vCPU, 16 GB), and a load box (m7g.4xlarge) behind an internal AWS Network Load Balancer carrying
TCP and UDP on 8443, in login mode, as an operator deploys it: 30 people signed in through the test
IdP, each node `salsa serve --instance-file` on the Postgres store. The load box ran everything
that used it: `salsa-dev fleet`'s 5,000 simulated computers, the people's terminals (one
`salsa-dev probe term` each, held), agent runs on the fake model looking at their computer's desktop
every 20 s, the stall probes and the relay bench. The nodes ran commit `4ce4755cb`; the drained
ones were upgraded to a later build (`6aaa89da4`). The run took about an hour.

### What it did

| Step | What happened |
|---|---|
| The bar's instance | seeded on n1 as `just scale` seeds it (5,000 targets, 500 people, 50,000 recordings, 2,000,000 audit entries, 2,000 live sessions and 1,000 runs placed nowhere) in 95 s |
| 5,000 computers | linked through the balancer in 35 s: 1,689 / 1,667 / 1,644 |
| 600 terminals | open in 18 s, 217 / 187 / 198 (the balancer's hash, not room: a terminal opens where it lands) |
| 150 runs | each a desktop on its computer, held and looked at every 20 s: 40 / 52 / 58 |
| n4 joined | a new machine, then `salsa serve --instance-file`: started in 2.3 s, healthy at the balancer 32 s later. Nothing restarted (n1–n3's start times unchanged). The next 60 terminals: 17 on n4. **Capacity** (`[budget] desktops`, one per 256 MiB): 738 before, **984** after; room for 588 more desktops before, 834 after |
| n3 killed | SIGKILL of every process (`systemctl kill -s KILL`) while it held 274 sessions, 58 runs and 1,644 links: below |
| n2 drained | behind the balancer as first set up: below |
| n1 drained, upgraded | below |
| 480 runs | the most the 30 people may run (16 each at once: `you have 16 runs going, the most at once`), with 270 terminals and 5,000 links, on three nodes |

### What each node carried, and what it cost

At the most (480 runs, 270 terminals, 5,000 links on n1, n2 and n4; the table "The most" below):
each node 150 to 180 runs and 160 to 330 sessions, **20 to 26% of one CPU (1.2 to 1.4% of its 16)**
and **1.8 to 2.6 GB** (PSS) of its 64. Nothing on a node came near a limit. By class, each added in
turn to the three nodes (windows below):

| Each | memory (PSS) | CPU (% of one) | Postgres queries/s | transactions/s |
|---|---|---|---|---|
| a computer's idle link (5,000) | 28 kB | 0.0002 (0.2 for 1,000) | 0 | 0 |
| a person's terminal (600, idle) | 3.0 MB | 0.017 | 0.15 | 0.15 |
| an agent run, its desktop held, a look every 20 s (150) | 10.4 MB (`salsa frame`, `salsa encode`, its runner) | 0.13 | **8.2** (0.96 measured again, below) | **2.4** (0.37) |

The computers' desktops are `salsa-dev fleet`'s stubs, a still picture: a run's desktop here costs
what a still screen costs, and "What the bar needs", above, says what moving ones cost.

**The store,** at the most: **3,958 queries a second** (`pg_stat_statements`), 1,269 transactions,
20,500 rows read, 22 connections; Postgres **18% of one CPU** (4.9% of its 4) and 337 ms of execution
a second. Idle, the instance made 83 queries a second, 31 of them each node's poll of the agent kills
table. The runs are the store's load: a run's turn is 164 queries and 48 transactions, 16 of them the
same read of its target (120 a second for the 150 runs, over the 140 a second the 600 terminals
already made). That read's rate in the window "The most"
below isn't known: the record keeps only its bound.

**Measured again** (`scale.turns` on the one machine: "A running run's turn" above, three
nodes on Postgres, 16 runs looking every 20 s, Postgres's `pg_stat_statements` as here): a turn is
now **19.3 statements in 7.3 transactions, and 1.1 reads of the targets' table**, so a run at a look
every 20 s is 0.96 queries and 0.37 transactions a second, the per-run row's numbers in brackets
above. Its rights and its provider are read again only when the store's count of changes to who may
use what moves (the access sweep reads that one row a second on each node, and every session's access
again only then), a policy decision's facts are one statement, a turn's writes are whole
transactions without a savepoint each, and neither they nor a call's bucket (one statement) take the
store's writer lock: a run's write checks its driver on its head's row (`run_heads`, its driver and
its card), which a node taking the run on writes, and writes the run's row only when it changed. The
statements a turn don't depend on the machines, and the lab wasn't run again for this.

**The relay** (`salsa-dev bench relay` from the Postgres box, at the public URL's name, n1 holding
the sessions, reached at n1 and through n2): a person's keystroke echoed in **1.449 ms** at home and
**1.555 ms** relayed (+0.106 ms, p50 of 120); an agent's `observe` of a desktop (its whole answer,
the PNG in it) **4.0 ms** at home, **7.6 ms** relayed (+3.6 ms).

**The links:** 5,000 linked in 35 s through the balancer; 28 kB and 0.0002% of a CPU each, and no
store query while idle (the store's rows read for them, 7,700 a second, are the nodes' counts).

### A node killed

n3 was killed while holding 274 sessions (216 terminals, 58 run desktops), 58 runs and
1,644 links:

- **Given up in 16.1 s** (n2's log: `gave up a node that stopped answering … sessions=276 runs=58`);
  **its 274 sessions closed `node_lost`**, every one, and its 216 terminals' pages were told so.
- **Its 58 runs went on from n2** within **16.1 to 16.9 s** of the kill (each run's `resumed` event),
  each opening its desktop again (`open fleet-70`) at its next act.
- **Its 1,644 computers linked elsewhere**: 1,637 within 7 s, all within **18.4 s**, 36 tries
  refused meanwhile, none more than once in a row (`salsa-dev fleet`'s lines). Until the balancer's
  checks found n3 down (two failures 5 s apart), some new connections still went to it.
- **The rest:** none of the 446 terminals on n1, n2 and n4 ended, and the 10 stall probes on them (a
  key every 250 ms from 30 s before the kill to 2 min after) never waited: their slowest echo
  53.6 ms against a median of 50.5 ms, no key unanswered. **But 33 agent desktops on n1, n2 and n4
  ended `failed` at the kill**: their computers' links were on n3, and a session whose computer is
  linked through a dead node fails though its own node lives. Their runs then looked at the closed
  session at every turn, `session_expired`, for the rest of their 48.

### A node drained, and upgraded

- **n2, behind the balancer's health check at `/readyz`:** `/readyz`
  503 made n2 unhealthy, and the NLB reset every connection to it. An NLB does that unless its target
  group turns it off, and a TCP_UDP target group (HTTPS and WebTransport on one port) can't: 180
  terminals lost their pages (ended `linger` 60 s later) and 33 run desktops failed. The operator's
  guide says to check `/healthz` behind such a balancer ("Draining a node").
- **n1, the health check at `/healthz`:** n1 told its 3,279 links to move at once, then **didn't reach
  the store for 18 s**: n2 gave it up at 16.4 s, and its 358 terminals and 43 run desktops ended
  `node_lost` (its runs went on from n2), and 27 agent desktops on other nodes, whose computers'
  streams n1 carried, failed: **428 sessions** in all. The drain cost the node its beat. Its links had moved within 19.4 s; over the two
  drains one computer was 87 s without a link, its tries refused by a draining node the balancer
  still sent them to (7 in a row).
- **The upgrade itself held:** each drained node stopped in 0.6 s, started on the new build in 1.8
  to 3.0 s, started `drained` as the guide says, and after `salsa node undrain` was healthy at the
  balancer in 1.9 s (n1; 12 s for n2, its check then at `/readyz`) and took a third of the next 30
  terminals (9).
- A drained node waits for the client streams it carries for others' sessions to move;
  `salsa-dev fleet` doesn't move them as the real client does, so in the lab n1 waited on 11.

### WebTransport through the balancer

The QUIC handshakes go through: the NLB carries UDP on 8443 to every node (three nodes' certificates
were seen). But it sends each QUIC connection to the node its own hash picks, not to the node whose
ticket gave the page its WebTransport certificate's hash: of 9 terminals opened over WebTransport
through it (`salsa-dev probe term --transport webtransport`), **5 connected and 4 were refused at
the pin** (`isn't one of the pinned ones`); the one opened over WSS beside them connected. The page races the two and
takes WSS when WebTransport fails (`transport.spec.ts`, "where UDP is dropped the page falls back to
WSS"), so pages behind such a balancer fall back to WSS about four times in nine (seen through the
probe; no browser ran in the lab). **What the balancer needs for it:** each session's QUIC to reach
the node of its ticket, which one name behind one balancer can't give: a node's own URL in the
ticket.

### What the bar needs, from these numbers

The bar is 5,000 computers, 2,000 live sessions and 1,000 agent runs. At the costs measured here:

- **CPU and memory:** 1,000 runs (a look every 20 s, still desktops) are 1.3 CPUs and 10.4 GB,
  2,000 terminals 0.35 CPU and 6 GB, 5,000 links 0.01 CPU and 140 MB: **all of it fits one node**
  of 16 vCPUs and 64 GB, which ran at 1.4% of its CPU at the most here. Moving desktops cost far more
  ("What the bar needs", above: a `full` desktop's video 0.7 to 1.4 cores): they, not this, set the
  count for people's desktops.
- **The desktop budget** is what a node runs out of first: 246 desktops a node by default on 64 GB
  (one per 256 MiB), so **1,000 agent desktops need 5 nodes**, and **6** so that a node's loss
  still fits (a lost node's runs are taken on by the others, each opening its desktop again). The
  per-person limit of 16 runs at once means 1,000 runs need at least 63 people running them.
- **The store:** the bar's runs at a look every 20 s were about **8,200 queries and 2,400
  transactions a second**, which an m7g.xlarge Postgres carries at about 40% of one CPU (3,958 queries
  were 18% here). At T9's look every 3 s they would be 55,000, more than one Postgres: the runs'
  queries a turn are the store's limit, before any node's. Measured again (above), a turn's 19.3
  statements make the bar's runs about 960 queries a second at a look every 20 s, and 6,400 at
  one every 3 s.

**What gave out first** was none of those: it was the cluster moving thousands of things at once.
A drain of a node with 3,279 links lost the node itself, its 401 sessions and 27 desktops of other
nodes whose streams it carried; a balancer health check at `/readyz` cut every session of a drained
node; a dead node took down 33 desktops of other nodes with it, and their runs didn't recover. What the run found, as it was then:

- **A drain holds its node off the store:** 3,279 links moved at once, 18 s off the store, the
  node given up, its 401 sessions and 27 desktops on other nodes lost (428).
- **A desktop whose computer is linked through another node:** 33 of 150 agent desktops failed
  when their computers' link node died.
- **A run whose desktop session ended under it:** 33 runs observed a closed session at every turn;
  34 runs taken on failed `target_unavailable` while their computer's link moved.
- **An agent run's turn cost the store** 164 queries and 48 transactions, 16 of them one read of
  the target (19.3 statements when measured again, above).
- **The simulated fleet** doesn't move a drained node's carried streams, so a drain at thousands
  can't be measured as it would go.
- **WebTransport behind one balancer name** reaches the ticket's node 5 times in 9.

### Each window

<!-- scale-lab: begin -->

Measured on 2026-12-11; `docs/reports/scale-lab.json` has all of it. Each window is 60 s; a node's CPU is its processes' (`salsa.service`'s cgroup) in % of one of its 16 vCPUs, its memory their PSS.

#### The bar's instance on three nodes, nobody using it (61.5 s at 05:56:14)

| Node | state | sessions | runs | client links | CPU (% of one) | machine CPU (%) | Salsa's memory (MB, PSS) | machine memory used (GB) | in (Mbit/s) | out (Mbit/s) | load |
|---|---|---|---|---|---|---|---|---|---|---|---|
| n1 | serving | 1 | 0 | 0 | 0.8 | 0.1 | 121.2 | 1.1 | 0.0 | 0.1 | 0.1 |
| n2 | serving | 0 | 0 | 0 | 0.2 | 0.1 | 36.9 | 0.9 | 0.0 | 0.0 | 0.0 |
| n3 | serving | 1 | 0 | 0 | 0.2 | 0.1 | 46.1 | 0.9 | 0.0 | 0.1 | 0.0 |

The store: **82.6 queries a second** (57.3 transactions, 3,755 rows read, 2.4 ms of execution a second), 21 connections; Postgres 0.6% of one CPU (0.5% of its machine's 4), 1666.6 MB. Busiest tables (rows read a second): {"runs": 1825, "run_nodes": 1825, "login_sessions": 64, "nodes": 14, "signing_keys": 8, "node_keys": 5}.

Its commonest queries (a second): 30.7 `SELECT seq, principal, action, at, by, reason, done_at, outcome FROM kills WHERE seq > $1 `; 5.0 `BEGIN`; 5.0 `COMMIT`; 5.0 `SELECT pg_advisory_xact_lock($1, $2)`; 3.9 `SAVEPOINT salsa_statement`

#### And 5,000 computers linked (61.2 s at 05:58:13)

| Node | state | sessions | runs | client links | CPU (% of one) | machine CPU (%) | Salsa's memory (MB, PSS) | machine memory used (GB) | in (Mbit/s) | out (Mbit/s) | load |
|---|---|---|---|---|---|---|---|---|---|---|---|
| n1 | serving | 1 | 0 | 1689 | 1.1 | 0.1 | 156.3 | 1.1 | 0.1 | 0.2 | 0.0 |
| n2 | serving | 0 | 0 | 1667 | 0.5 | 0.1 | 90.9 | 1.0 | 0.1 | 0.2 | 0.0 |
| n3 | serving | 1 | 0 | 1644 | 0.6 | 0.1 | 99.2 | 1.0 | 0.1 | 0.2 | 0.0 |

The store: **82.6 queries a second** (58.3 transactions, 12,625 rows read, 3.8 ms of execution a second), 21 connections; Postgres 0.8% of one CPU (0.5% of its machine's 4), 1692.2 MB. Busiest tables (rows read a second): {"client_links": 7705, "runs": 1849, "run_nodes": 1849, "client_events": 1116, "login_sessions": 65, "nodes": 14}.

Its commonest queries (a second): 30.6 `SELECT seq, principal, action, at, by, reason, done_at, outcome FROM kills WHERE seq > $1 `; 5.1 `BEGIN`; 5.1 `COMMIT`; 5.1 `SELECT pg_advisory_xact_lock($1, $2)`; 3.9 `SAVEPOINT salsa_statement`

#### And 600 people's terminals (61.3 s at 05:59:55)

| Node | state | sessions | runs | client links | CPU (% of one) | machine CPU (%) | Salsa's memory (MB, PSS) | machine memory used (GB) | in (Mbit/s) | out (Mbit/s) | load |
|---|---|---|---|---|---|---|---|---|---|---|---|
| n1 | serving | 217 | 0 | 1689 | 4.8 | 0.3 | 804.4 | 1.9 | 0.3 | 0.5 | 0.0 |
| n2 | serving | 187 | 0 | 1667 | 3.6 | 0.3 | 664.8 | 1.7 | 0.3 | 0.5 | 0.2 |
| n3 | serving | 198 | 0 | 1644 | 4.1 | 0.3 | 701.0 | 1.7 | 0.3 | 0.5 | 0.1 |

The store: **172.6 queries a second** (151.3 transactions, 12,290 rows read, 6.9 ms of execution a second), 22 connections; Postgres 1.7% of one CPU (0.7% of its machine's 4), 1708.1 MB. Busiest tables (rows read a second): {"client_links": 7623, "runs": 1829, "run_nodes": 1829, "spent_once": 494, "login_sessions": 101, "targets": 94}.

Its commonest queries (a second): 139.9 `SELECT t.name, t.kind, t.host, t.port, t."user", t.host_key_sha256, t.host_ca, t.max_sessi`; 30.6 `SELECT seq, principal, action, at, by, reason, done_at, outcome FROM kills WHERE seq > $1 `; 5.0 `BEGIN`; 5.0 `COMMIT`; 5.0 `SELECT pg_advisory_xact_lock($1, $2)`

#### And 150 agent runs, each looking at its computer's desktop every 20 s (61.3 s at 06:01:32)

| Node | state | sessions | runs | client links | CPU (% of one) | machine CPU (%) | Salsa's memory (MB, PSS) | machine memory used (GB) | in (Mbit/s) | out (Mbit/s) | load |
|---|---|---|---|---|---|---|---|---|---|---|---|
| n1 | serving | 257 | 40 | 1689 | 10.1 | 0.6 | 1223.1 | 2.4 | 0.7 | 1.1 | 0.0 |
| n2 | serving | 239 | 52 | 1667 | 10.4 | 0.7 | 1202.9 | 2.3 | 0.8 | 1.3 | 0.0 |
| n3 | serving | 256 | 58 | 1644 | 11.4 | 0.7 | 1301.2 | 2.4 | 0.9 | 1.3 | 0.1 |

The store: **1401.3 queries a second** (516.7 transactions, 15,720 rows read, 57.9 ms of execution a second), 22 connections; Postgres 7.3% of one CPU (2.1% of its machine's 4), 1727.4 MB. Busiest tables (rows read a second): {"client_links": 7555, "runs": 2169, "run_nodes": 2127, "run_events": 1251, "users": 452, "role_grants": 444}.

Its commonest queries (a second): 260.4 `SELECT t.name, t.kind, t.host, t.port, t."user", t.host_key_sha256, t.host_ca, t.max_sessi`; 251.4 `SAVEPOINT salsa_statement`; 251.4 `RELEASE SAVEPOINT salsa_statement`; 54.6 `BEGIN`; 54.6 `COMMIT`

#### And a fourth node joined (60 more terminals) (61.5 s at 06:09:48)

| Node | state | sessions | runs | client links | CPU (% of one) | machine CPU (%) | Salsa's memory (MB, PSS) | machine memory used (GB) | in (Mbit/s) | out (Mbit/s) | load |
|---|---|---|---|---|---|---|---|---|---|---|---|
| n1 | serving | 272 | 40 | 1689 | 10.1 | 0.7 | 1300.0 | 2.5 | 0.7 | 1.4 | 0.3 |
| n2 | serving | 249 | 52 | 1667 | 11.0 | 0.7 | 1271.5 | 2.4 | 0.8 | 1.6 | 0.1 |
| n3 | serving | 274 | 58 | 1644 | 11.9 | 0.7 | 1396.6 | 2.6 | 0.8 | 1.8 | 0.2 |
| n4 | serving | 17 | 0 | 0 | 0.6 | 0.1 | 110.4 | 1.0 | 0.2 | 0.2 | 0.1 |

The store: **1443.5 queries a second** (555.6 transactions, 19,056 rows read, 60.2 ms of execution a second), 29 connections; Postgres 7.1% of one CPU (2.1% of its machine's 4), 2000.6 MB. Busiest tables (rows read a second): {"client_links": 10476, "runs": 2917, "run_nodes": 2916, "users": 476, "role_grants": 468, "login_sessions": 319}.

Its commonest queries (a second): 278.4 `SELECT t.name, t.kind, t.host, t.port, t."user", t.host_key_sha256, t.host_ca, t.max_sessi`; 251.7 `RELEASE SAVEPOINT salsa_statement`; 251.7 `SAVEPOINT salsa_statement`; 56.1 `BEGIN`; 56.1 `COMMIT`

#### After n3 was killed (61.3 s at 06:15:37)

| Node | state | sessions | runs | client links | CPU (% of one) | machine CPU (%) | Salsa's memory (MB, PSS) | machine memory used (GB) | in (Mbit/s) | out (Mbit/s) | load |
|---|---|---|---|---|---|---|---|---|---|---|---|
| n1 | serving | 255 | 40 | 2228 | 9.2 | 0.6 | 1214.6 | 2.4 | 0.6 | 1.6 | 0.1 |
| n2 | serving | 291 | 110 | 2198 | 17.1 | 1.1 | 1815.0 | 3.0 | 1.1 | 3.4 | 0.3 |
| n4 | serving | 17 | 0 | 564 | 0.6 | 0.1 | 132.6 | 1.0 | 0.1 | 0.1 | 0.0 |

The store: **1172.8 queries a second** (417.0 transactions, 13,796 rows read, 49.5 ms of execution a second), 22 connections; Postgres 6.1% of one CPU (1.8% of its machine's 4), 1973.4 MB. Busiest tables (rows read a second): {"client_links": 7685, "runs": 2133, "run_nodes": 2127, "users": 360, "role_grants": 355, "targets": 228}.

Its commonest queries (a second): 212.3 `SAVEPOINT salsa_statement`; 212.3 `RELEASE SAVEPOINT salsa_statement`; 210.3 `SELECT t.name, t.kind, t.host, t.port, t."user", t.host_key_sha256, t.host_ca, t.max_sessi`; 47.0 `BEGIN`; 47.0 `COMMIT`

#### After the first drain: n2 undrained, 150 runs and 300 terminals more (61.5 s at 06:21:19)

| Node | state | sessions | runs | client links | CPU (% of one) | machine CPU (%) | Salsa's memory (MB, PSS) | machine memory used (GB) | in (Mbit/s) | out (Mbit/s) | load |
|---|---|---|---|---|---|---|---|---|---|---|---|
| n1 | serving | 401 | 43 | 3279 | 14.1 | 0.9 | 1768.9 | 3.0 | 0.9 | 1.5 | 0.1 |
| n2 | serving | 134 | 43 | 0 | 6.6 | 0.5 | 791.7 | 1.8 | 0.6 | 0.9 | 0.1 |
| n4 | serving | 194 | 64 | 1697 | 10.4 | 0.7 | 1164.3 | 2.3 | 0.9 | 1.3 | 0.2 |

The store: **1400.5 queries a second** (516.7 transactions, 15,053 rows read, 51.5 ms of execution a second), 22 connections; Postgres 7.0% of one CPU (2.3% of its machine's 4), 1981.3 MB. Busiest tables (rows read a second): {"client_links": 7576, "runs": 2433, "run_nodes": 2371, "users": 454, "role_grants": 445, "login_sessions": 286}.

Its commonest queries (a second): 260.1 `SELECT t.name, t.kind, t.host, t.port, t."user", t.host_key_sha256, t.host_ca, t.max_sessi`; 251.1 `SAVEPOINT salsa_statement`; 251.1 `RELEASE SAVEPOINT salsa_statement`; 54.6 `BEGIN`; 54.6 `COMMIT`

#### The most: 480 runs (30 people at their 16 each) and 270 terminals on three nodes (61.6 s at 06:46:24)

| Node | state | sessions | runs | client links | CPU (% of one) | machine CPU (%) | Salsa's memory (MB, PSS) | machine memory used (GB) | in (Mbit/s) | out (Mbit/s) | load |
|---|---|---|---|---|---|---|---|---|---|---|---|
| n1 | serving | 161 | 152 | 0 | 20.2 | 1.2 | 1828.7 | 3.1 | 1.2 | 3.6 | 0.1 |
| n2 | serving | 256 | 150 | 1647 | 21.5 | 1.2 | 2156.2 | 3.5 | 1.4 | 3.8 | 0.2 |
| n4 | serving | 334 | 178 | 3324 | 26.2 | 1.4 | 2635.7 | 4.0 | 1.7 | 4.6 | 0.4 |

The store: **3957.7 queries a second** (1269.4 transactions, 20,492 rows read, 337.5 ms of execution a second), 22 connections; Postgres 18.0% of one CPU (4.9% of its machine's 4), 2029.7 MB. Busiest tables (rows read a second): {"client_links": 7691, "runs": 3304, "run_nodes": 3296, "users": 1242, "role_grants": 1216, "targets": 695}.

Its commonest queries (a second): (withdrawn: at most 1649.0, the record says why) `SELECT t.name, t.kind, t.host, t.port, t."user", t.host_key_sha256, t.host_ca, t.max_sessi`; 774.7 `SAVEPOINT salsa_statement`; 774.7 `RELEASE SAVEPOINT salsa_statement`; 159.1 `BEGIN`; 159.1 `SELECT pg_advisory_xact_lock($1, $2)`

<!-- scale-lab: end -->

#!/usr/bin/env bash
# What Salsa costs at the scale it is designed for (5,000 computers, 2,000 live sessions and 1,000
# agent runs on about ten nodes), measured on the reference machine, starting with thousands of
# Salsa clients' links (`salsa-dev fleet`). docs/reports/scale.md records what these lines hold.
# areas: desktop cluster
# (`scale` is the gate's own area: salsa-dev fleet and these scripts. `desktop`: the client's link
# in the edge, salsa_client.rs. `cluster`: the nodes and the front the cluster line runs.)
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa" SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# The required Rust tests of clients by the thousand: the edge opens links a few at a time and
# refuses one that waited too long (a restart's storm leaves the store to people), and the fleet's
# stub desktop and its kept enrolments.
check clients.tests-required -- bash "$C0/require-rust-tests.sh" \
  links_open_a_few_at_a_time_and_one_that_waits_too_long_is_refused \
  the_stub_desktop_answers_a_full_update_in_the_client_s_format the_state_file_keeps_the_enrolments

# Clients by the thousand on three nodes (about 10 s for 1,500 clients at a load of 8): `salsa-dev
# fleet` through a front, its links spread over the nodes; node 1 killed, its links move to the
# others and stay spread within 90 s; desktops on 20 clients picked at random, 7 before and 13 of
# node 1's as each comes back. sandbox.cluster.clients (one real client across nodes) stays before
# a merge.
check clients.cluster --timeout 300 -- python3 -I "$C/clients_cluster.py"

# One node with 5,000 idle links from `salsa-dev fleet` (about 90 s at a load of 4): the edge's
# memory for each link (their first links dialed 8 at a time), its CPU and its store calls with
# them idle against none, then the node killed and started again, every client linked again (all
# dialing at once) and a person's request every half a second meanwhile.
# docs/reports/scale.md has the numbers these limits come from.
measure clients --timeout 900 -- python3 -I "$C/clients.py" --clients 5000
metric clients link_kb .link_kb le 30 kB "an idle link's memory on the edge. Expected about 20 (20.0 to 20.5 on 2026-12-12, at a load of 1 to 2, the store stalled 4 s in 5 or not); 47 to 60 when all 5,000 dialed at once, the memory of the dials waiting their turn, which the allocator keeps; 146 before its read buffer was cut to 4 KiB"
metric clients link_store_calls .store_calls_per_min_per_1000 le 20 calls/min "the store calls a minute that 1,000 idle links add to the node's own (about 800 a minute with none): none, so this is noise (2 on 2026-12-10). One read a link every 5 s, as before clients linked across a cluster's nodes, would be 12,000"
metric clients link_cpu .idle_cpu_pct_per_1000 le 2 % "the edge's CPU, in % of one CPU, that 1,000 idle links add (their pings every 20 s). Expected about 0.45 (0.43 to 0.47 on 2026-12-10)"
metric clients relink .storm.relink_s le 90 s "the node killed and started again: every client linked again. Expected about 4 (3.5 to 3.6 on 2026-12-10)"
metric clients person .storm.person_max_s le 5 s "the slowest of a person's requests during the storm (the admin's first page of targets). Expected under 0.1"
metric clients person_failed .storm.person_failed le 0 requests "a person's requests that failed during the storm"
metric clients clients .clients ge 5000 clients "the links measured"

# The bar (5,000 computers, 2,000 live sessions, 1,000 runs) on three release nodes on Postgres
# behind a front (checks/scale/bar.py; `just scale` runs all of it and writes
# docs/reports/scale.md's measured part, whose numbers these limits come from). Each line starts
# its own throwaway Postgres (tools/pg-scratch) and nodes and seeds the bar's instance (`salsa-dev
# seed`, about a minute), with Postgres ANALYZEd after, as autovacuum would have.
#
# The cluster with nobody using it, over a minute each: empty, then seeded (the nodes started again
# on it), then with 4,000 simulated computers linked (about 8 min). Its idle cost must not grow
# with the instance's size: what still does is named.
measure idle --timeout 1500 -- python3 -I "$C/bar.py" idle
metric idle calls_growth .growth.store_calls_ratio le 1.25 x "the three nodes' store calls a second, seeded over empty (about 40 a second for the three). Expected 1.0 (2026-12-11, at a load of 2 to 7)"
metric idle rows_growth .growth.pg_rows_read_per_s_other le 200 rows/s "the rows Postgres reads a second with nobody using the cluster, seeded less empty, the runs' tables aside: 5,000 targets, 50,000 recordings, 2,000,000 audit entries and 2,000 live sessions read by nothing. One walk of any of them a minute reads hundreds a second. Expected under 10 (8.6 on 2026-12-11)"
metric idle runs_rows .growth.pg_rows_read_per_s_runs le 6000 rows/s "the runs' rows Postgres reads a second idle: every run's row and its head's, about 1.5 times a second (Store::nodes() counts the runs going). Expected about 3,600 (2026-12-11); none once that count no longer reads them, and this limit with it"
metric idle cpu_growth .growth.cpu_pct le 3 % "the three nodes' CPU idle, seeded less empty, in % of one CPU. Expected under 1 (0.4 to 0.7 on 2026-12-11, at a load of 2 to 7)"
metric idle pss_growth .growth.pss_mb le 160 MB "the three nodes' memory (PSS, or RSS for a process that isn't dumpable), seeded less empty. Expected about 110 (2026-12-11): each edge about 13 for 5,000 targets, 2,000 live sessions and 1,000 runs, and the edge whose spool holds the 50,000 recordings about 66 more"
metric idle link_kb .link.kb le 60 kB "an idle link's memory on its node, behind the front and on Postgres. Expected about 25 (23 to 26 on 2026-12-11); scale.clients reads 20 on one node, its links dialed 8 at a time"
metric idle link_calls .link.store_calls_per_s_per_1000 le 0.5 calls/s "the store calls a second that 1,000 idle links add to the cluster's: none (0.0 to 0.08 on 2026-12-11)"
metric idle link_rows .link.pg_rows_read_per_s_per_1000 le 2500 rows/s "the rows Postgres reads a second for 1,000 idle links: every link's row, about 1.5 times a second (Store::nodes() counts them). Expected about 1,500 (2026-12-11); none once that count no longer reads them"
metric idle clients .fleet.clients ge 4000 clients "the links measured"

# Each list's first page at the bar, through node 1, 200 times each (about 6 min): the time, and
# the rows Postgres read for it (its tables' rows over the burst, less the idle cluster's: good to
# a few tens). A page is 50. What reads more now is named.
measure pages --timeout 1500 -- python3 -I "$C/bar.py" pages
metric pages targets .pages.lists.targets.rows_per_request le 200 rows "a person's first page of targets reads its page and their folders. Expected 100 (2026-12-11)"
metric pages admin_targets .pages.lists.admin_targets.rows_per_request le 18000 rows "the admin's first page of targets: every client, client link and enrolment besides its page. Expected about 12,100 (2026-12-11); about 100 once it reads only its page"
metric pages folder .pages.lists.folder.rows_per_request le 6500 rows "a site's targets with its subfolders': every membership of the site's folders. Expected about 4,400 (2026-12-11)"
metric pages live .pages.lists.live.rows_per_request le 19000 rows "Live's first page: every session open elsewhere with its open entry, every client link and run. Expected about 12,700 (2026-12-11); a page once it reads only its page"
metric pages runs .pages.lists.runs.rows_per_request le 300 rows "the person's runs: a page, its cards and drivers. Expected about 180 (2026-12-11)"
metric pages recordings .pages.lists.recordings.rows_per_request le 200 rows "the recordings' first page and who made them. Expected 101 (2026-12-11)"
metric pages audit .pages.lists.audit.rows_per_request le 200 rows "the audit log's first page. Expected 51 (2026-12-11)"
metric pages approvals .pages.lists.inbox_approvals.rows_per_request le 200 rows "the Inbox's calls held for the person. Expected 0 with none (2026-12-11)"
metric pages waiting .pages.lists.inbox_waiting.rows_per_request le 600 rows "the Inbox's runs waiting: every run of the person's, 200 ended. Expected about 390 (2026-12-11)"
metric pages agent_sessions .pages.lists.inbox_sessions.rows_per_request le 200 rows "the Inbox's agents' sessions. Expected 0 with none (2026-12-11)"
metric pages worst_p50 .pages.worst_p50_ms le 100 ms "the slowest first page at p50: Live's. Expected about 23 (2026-12-11, at a load of 3 to 7); the others 1 to 4"
metric pages samples .pages.lists.audit.requests ge 200 requests "the requests of each list"

# Capacity by nodes (about 2 min): [budget] desktops = 4 on each; one node carries 4 desktops, two 8,
# three 12, the next refused at_capacity each time; every one has frames. A desktop that node 1
# places on another node and relays (node 1 full) opens as fast as one opened at home there.
measure capacity --timeout 600 -- python3 -I "$C/bar.py" capacity
metric capacity one .capacity.carried.one ge 4 desktops "the desktops one node carries with [budget] desktops = 4"
metric capacity two .capacity.carried.two ge 8 desktops "the desktops two nodes carry: the second adds its 4"
metric capacity three .capacity.carried.three ge 12 desktops "the desktops three nodes carry: the third adds its 4"
metric capacity away_over_home .capacity.first_frame_ms.away_over_home le 2 x "a desktop's first frame placed elsewhere and relayed, over one opened at home there (p50 of 5 each). Expected about 1.0 (221 and 225 ms on 2026-12-11)"

# What a waiting run's check costs the store (about 12 min): on the seeded instance, a person's
# terminal held on each node (every node's access sweep runs, as at the bar), three runs waiting
# with a check every 2 s each on a session kept from one check to the next, over two minutes
# against two before (Postgres's own transactions swing by one or two a second): each check costs
# the store a few transactions, not the 49 of a session opened and closed at each. Then 14 runs
# through node 1 that want 7 checks a second, with [limits] run_checks_per_s = 6 over the three
# nodes: node 1 makes its share, 2 a second, and the runs whose check waited their turn say so.
measure waiting --timeout 1200 -- python3 -I "$C/bar.py" waiting
metric waiting xacts .waiting.pg_xacts le 5 transactions "a waiting run's check, in Postgres transactions: its rights read in one, the policy's decision, its job's row and the decision's audit entry. Expected about 4 (4.2 on 2026-12-18 with three runs over two minutes; one run over one minute read 4.1, then 7.3, Postgres's own swings; about 6 with nothing else open on its node, whose access sweep then reads the check's session alone); 48.5 on 2026-12-11, when each check opened and closed a session"
metric waiting crowd .crowd.checks_per_s le 2.2 checks/s "the checks node 1 makes a second for 14 runs that want 7, its share of [limits] run_checks_per_s = 6 over three nodes being 2. Expected 2.0 (2026-12-18)"
metric waiting late .crowd.waited_turn ge 1 runs "the crowd's runs whose last check said it waited its turn"

# What an agent run's turn costs the store (about 10 min): 16 runs, each on a simulated computer's
# desktop of its own, looking at it every 20 s (a screenshot a turn, a model that thinks), over two
# minutes against two of the cluster without them, a person's terminal held on each node in both
# (each node's access sweep runs, as at the bar): what a turn costs the store, by Postgres's own
# count of its statements (pg_stat_statements: BEGINs, SAVEPOINTs and COMMITs too) and of its
# reads of the targets' table. The measure prints the statements a turn makes, most first.
measure turns --timeout 1200 -- python3 -I "$C/bar.py" turns
metric turns queries .turn.queries lt 20 queries "a running run's statements a turn, BEGINs, COMMITs and the writer lock's counted: the runner's save and the call's events written (a transaction each, without the writer lock), the call's bucket (one statement), its audit entry, its policy decision's facts, its desktop's blanks, the dialer's read. 19.3 on 2026-12-19; 164 in the lab's cluster (2026-12-11)"
metric turns target_reads .turn.target_reads lt 2 reads "the reads of the targets' table a turn: the policy decision's facts, and a run's rights only when who may use what changed. 1.1 on 2026-12-19; 16 in the lab's cluster (2026-12-11)"
metric turns turns .turn.turns ge 16 turns "the turns measured"

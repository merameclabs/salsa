#!/usr/bin/env bash
# The sandbox area's black-box checks (checks/README.md): the supervisor and its processes.
# areas: transport terminal desktop
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# Edge-restart survival's required Rust tests exist as real tests that aren't ignored (they run in
# gate 00's rust.test): the IPC framing that a peer dying inside a message leaves readable, the
# audit entries an edge started in a dead one's place leaves open, the restarts' budget, kept
# sessions offered too late ended, a terminal session that outlives kill -9 of its edge (the
# same shell, resumed from its last diff), and an agent's ssh session that does (its handle, its
# adapter and its jobs, a dead edge's answer told from the new edge's), its record told from a
# terminal's; a tty job's watch session its watcher resumes, with the take-over it held, and a
# kept lease taken on as it was, a lease change kept before anyone hears of it (the supervisor's
# `Synced` after the `Keep` before it); and an agent run that goes on on the same runner (the runner sends its request
# again but a tool call; the new edge drops what came before the runner's `Again`, and starts
# nothing of the run again); a kept desktop whose display processes the supervisor ends with the
# edge, its adapter alone running on; and the resyncs' bucket (a storm let through at its rate, key
# frames' bytes in debt holding the next back, `[resync]`'s ranges). Planned maintenance's
# hand-over: a terminal moved by SIGHUP, a new edge that fails leaving the serving one, and the
# serving edge answering the HTTP requests it has (in flight, a connection's first, a long-poll)
# before it leaves, a silent connection holding it for its grace alone.
check restart.tests-required -- bash "$REPO_ROOT/checks/00-walking-skeleton/require-rust-tests.sh" \
  continuations_are_marked a_message_cut_off_is_dropped_and_a_new_reader_skips_its_rest \
  open_sessions_follow_the_log_and_the_upgrade_fills_them restarts_have_a_budget \
  kept_records_round_trip_and_another_version_is_refused sessions_offered_too_late_are_ended \
  term_survives_kill_9_of_the_edge agent_records_round_trip_and_a_terminal_s_is_told_apart \
  term_moves_to_a_new_edge_on_sighup a_new_edge_that_fails_leaves_the_serving_one \
  a_hand_over_answers_the_http_requests_it_has_before_it_leaves \
  a_connection_that_asks_nothing_holds_a_hand_over_for_its_grace_alone \
  an_edge_that_takes_over_anchors_after_what_the_one_before_anchored \
  an_agent_session_and_its_jobs_survive_kill_9_of_the_edge \
  a_tty_job_s_watcher_resumes_its_watch_across_kill_9_of_the_edge \
  a_kept_lease_is_taken_on_as_it_was_and_its_holder_has_the_grace \
  a_lease_change_is_kept_before_anyone_hears_of_it \
  synced_answers_after_the_keep_before_it_is_handled \
  an_agent_run_goes_on_across_kill_9_of_its_edge_on_the_same_runner \
  a_runner_taken_on_by_another_edge_sends_its_request_again_but_a_tool_call \
  a_run_goes_on_on_its_adopted_runner_without_starting_again \
  a_kept_desktop_s_display_ends_with_its_edge a_storm_is_let_through_at_the_events_rate \
  bytes_in_debt_hold_the_next_resync_back config_resync_bounds_and_defaults

# The outage model's required Rust tests (docs/design/reliability-and-scale.md §2) exist as real
# tests that aren't ignored (they run in gate 00's rust.test):
# - the model: a node fenced at T, `fail_closed` frozen at T and ended at 2T, every session ended
#   at the lease, and the dev fault that ages the view; `[outage]`'s keys; time on
#   `CLOCK_BOOTTIME`;
# - the node: a fenced one refuses with the reason until the kill log is read again, an agent's
#   reuse of a suspended session included; a kill log that can't be read ages its view; the
#   adapters' lock, which freezes input through the recorder and says so once, reaches a session
#   that opens during the freeze, and is let go by the edge that adopts a session a dead edge froze;
# - **the store's kill log lost, with T compressed** ("control killed", for a node that is its
#   own control): against a real `salsa serve`, everything goes on before T; at T the node is
#   fenced (no launch, resume or join), a person's input is frozen and an agent's calls are
#   refused; at 2T every session ends; and the fence lifts when the log is read again. And on the
#   dev fault: `locking = "lease"` (the default) fences at T, freezes nothing, and ends every
#   session at the lease; a real edge killed under the freeze leaves a session that types again
#   under the next.
# The kill SLO (p99 at most 2 s on a connected gateway) is gate 22's measure, `22.killperf`
# (kill_p99), which runs on main.
check outage.tests-required -- bash "$REPO_ROOT/checks/00-walking-skeleton/require-rust-tests.sh" \
  a_node_is_fenced_at_t_and_fail_closed_freezes_then_ends_at_2t a_lease_session_runs_on_until_the_lease_runs_out \
  the_dev_cut_ages_the_view_and_readings_count_for_nothing_until_it_heals config_outage_table \
  boottime_runs_forward_and_never_behind_the_monotonic_clock \
  a_fenced_node_refuses_with_the_reason_until_the_log_is_read_again an_unreadable_kill_log_ages_the_node_s_view \
  the_edge_s_lock_freezes_input_and_says_so_once a_node_that_loses_the_kill_log_is_fenced_freezes_and_ends \
  a_session_that_opens_during_the_freeze_is_frozen_too a_start_lets_go_of_the_lock_an_adopted_session_holds \
  a_fenced_node_resumes_no_suspended_session_an_open_would_reuse \
  a_lease_node_s_sessions_run_on_while_it_is_fenced_and_end_at_the_lease \
  a_session_frozen_by_an_edge_that_died_types_again_under_the_next

# Edge-restart survival for desktops: a person's vnc desktops (one over V, one over rects) and rdp
# desktop (opened over passthrough) held across kill -9 of the edge by probes that resume as a page
# does: all adopted by the next edge with their adapters (the same remote sessions), their display
# processes started again; each resumed and drew again within 10 s, over V from a key frame, rects
# from an Epoch, and the rdp one (its passthrough stream went with the edge) from a key frame over
# V or, where it returned at the new display's first Epoch, from that Epoch over passthrough; then
# each closes client_closed with a complete recording and one session.closed.
check desktop.restart --timeout 120 -- bash "$GATE_DIR/desktop-restart.sh"

# salsa serve on a port held from its pick (gate 00's held_port, tools/held_port.py), which it
# takes over as LISTEN_FDS: a port taken on purpose between the pick and the start can't be, and
# the server starts on it, WebTransport on the UDP socket held beside it; started again, it binds
# the port itself; sockets for another address than --listen's are refused; a port held by a
# script that exits is let go; no check takes login_start's PORT from free_port, nor a browser spec
# salsa serve's port from anything but heldPort().
check held-port --timeout 60 -- bash "$GATE_DIR/held-port.sh"

# The edge and the dialer resolve names after systemd-resolved restarts: in namespaces of its own,
# where /etc/resolv.conf links into /run/resolve/ and a DNS server answers on 127.0.0.53, each
# process's own profile (`salsa-dev sandbox PROCESS resolve`) resolves a name, a new
# stub-resolv.conf is renamed over the old, and the same process still resolves it; its rule is
# on /run/resolve alone, and a file beside it in /run, or one in /etc, is refused.
check resolver-rewritten --timeout 60 -- python3 -I "$GATE_DIR/resolver.py" rewritten

# resolver-replaced, in the same namespaces: where /etc/resolv.conf is a plain file renamed over
# (a DHCP lease, NetworkManager), a real salsa serve starts its edge, dialer and keys process
# again, after which the dialer resolves an ssh target's host for an agent's new session and the
# edge resolves its SIEM's host. It waits out salsa serve's 10 s between starts of its tree for the
# resolver's files, so it is deep, and a change to its files runs it before it merges (gates.toml).
check resolver-replaced --timeout 60 -- python3 -I "$GATE_DIR/resolver.py" replaced

# Cluster nodes, black-box: two salsa serve --dev on one SQLite store are two nodes, both listed by
# salsa node list; node 2 killed (kill -9) and started again leaves node 1's agent session answering,
# its agent run running (then done) and its sandbox target registered, and closes in the audit log
# only node 2's own session (and removes only its own sandbox target); node 2 stopped is gone at
# once; a node on another machine is refused naming [store] url; a clock 7 s ahead says so.
check cluster.nodes --timeout 300 -- python3 -I "$GATE_DIR/cluster.py"

# A node's join, black-box: node 2 joins with salsa node token and salsa serve --join (no copy of
# keys/); a token that isn't one, of no such id, with a wrong secret, ended or used is refused with
# the reason and leaves its state directory empty; both nodes have the same CA and certificate; a VNC
# password saved at node 1 opens its target through node 2, and a provider's key, a removal and a
# CLI's secret reach the other node, within 5 s; the store's bytes hold no secret's value and no key.
check cluster.join --timeout 300 -- python3 -I "$GATE_DIR/cluster_join.py"

# An instance file, black-box: three salsa serve started at once with --instance-file (one file from
# salsa node file --new) on empty state directories and an empty store make one instance (one made
# it, two joined; all serving; the same CA and certificate; a VNC password saved at node 1 opens its
# target through node 2); another instance's file, a damaged one and an unreadable one are refused
# with the reason, the state directory left as it was; a fourth node joins later; salsa node file
# changes the file, and the old one is refused to a new node; a node's state directory deleted joins
# again as a new node, the old one gone and removed; the files' secrets and the instance's keys are
# in none of the store's bytes, the logs, and the nodes' processes' cmdline and environ.
check cluster.file --timeout 300 -- python3 -I "$GATE_DIR/cluster_file.py"

# The nodes' trust, black-box: salsa node list shows each node's own key (a joined node's from its
# join); node 2's hello, made by hand from its key, is taken by node 1, whose hello back is signed by
# its key; one replayed, signed by no node's key or another node's, too old or for another node is
# refused with the reason; salsa node remove refuses an up node without --force, and with it node 2
# stops within 5 s (exit 3, saying why), is listed no more, its hello is refused and its state
# directory's start too (naming --join); a new token joins a node of the same name again.
check cluster.trust --timeout 300 -- python3 -I "$GATE_DIR/cluster_trust.py"

# The relay, black-box: a terminal opened at node 1 resumes through node 2, carried over the relay
# with its screen as it was, and echoes; node 2's live sessions list it; a file goes to its target and
# comes back through node 2; a relayed request with no node's hello is refused 403 not_a_node; an
# admin's end through node 2 reaches the page held through node 2 within 2 s, ended_by_admin; and
# node 1 killed, the page held through node 2 hears node_lost within 5 s.
check cluster.relay --timeout 300 -- python3 -I "$GATE_DIR/cluster_relay.py"

# A session's files through another node, black-box: 256 MiB each way through node 2 to node 1's
# terminal, a range and the folder's ZIP, the same bytes, no process growing by 200 MiB; a download
# nobody reads for 35 s comes whole; node 1's edge killed, an upload started again goes on where the
# target was, and a download at where it broke.
check cluster.files --timeout 300 -- python3 -I "$GATE_DIR/cluster_files.py"

# A node's own URL, black-box: two nodes with WebTransport and URLs of their own. A join through node 2
# of node 1's terminal names node 1's own URL, its certificate and the instance's URL to fall back
# to, and joins at node 1's URL over WebTransport with neither node carrying it (each node's
# salsa.relay.carried, sent to an OTLP collector); at its fallback URL node 2 carries it (its count
# 1); a ticket for node 1's session at node 2's own URL is refused there and carried nowhere.
check cluster.direct --timeout 300 -- python3 -I "$GATE_DIR/cluster_direct.py"

# Held calls, black-box: a run's command held on node 1 is in node 2's Inbox within 2 s, and
# confirmed there the run on node 1 runs it once and ends done; confirmed at node 1 and declined at
# node 2 at once, one is made and the other refused 412 stale, and the call again does what was made;
# node 1 restarted under a held call, its confirmation is gone at node 2 too and the call made again
# is the one entry both Inboxes list.
check cluster.held --timeout 300 -- python3 -I "$GATE_DIR/cluster_held.py"

# Agents over the relay, black-box: three nodes. A sandbox target registered with a VNC password
# through node 1 opens through node 2 (on node 1); each MCP tool works with every call sent to the
# next node, and a call sent again with its step and call_id to another node runs once; a given-up
# wait_event sent again elsewhere returns once; a live view, salsa exec and salsa job, and the
# agent's list of its sessions work through any node; the sandbox target expires once. Over 10 s:
# the shortest sandbox TTL the API takes is 10 s, and its expiry is waited for.
check cluster.agents --timeout 300 -- python3 -I "$GATE_DIR/cluster_agents.py"

# Runs, black-box: two nodes. A run at node 1 that asks is listed by node 2, a reply through
# node 2 reaches it and node 2's follower hears it within 1 s, and it goes on to done; another run,
# with its agent's session on node 1, is in node 2's Inbox as in node 1's, and
# stopped through node 2; 16 runs going over both nodes, the 17th refused at either, and one stopped
# makes room; a run asleep over node 1's kill -9 and start wakes once, when its wait runs out. About
# 11 s: the wait's 6 s is waited for.
check cluster.runs --timeout 300 -- python3 -I "$GATE_DIR/cluster_runs.py"

# Clients, black-box: three nodes and a front, and the build's salsa-client. A client linked to
# node 1 is reached through node 2 and the front (a person's desktop and terminal, an agent's observe
# and shell_run, each stream asked of node 1 and carried back); every node says it is connected; an
# enrolment at node 2 ends it (exit 3), a second client of one enrolment at node 3 ends the first
# (exit 4); stopped, every node says offline; through the front, its node killed, it links to
# another within its backoff and the next desktop opens.
check cluster.clients --timeout 300 -- python3 -I "$GATE_DIR/cluster_clients.py"

# A run whose desktop session ended under it, black-box: an agent run on a client target (the
# build's salsa-client, its test pattern) on the fake provider, one node. The run started with the
# client stopped: its open waits for the link, and goes on once the client is started again. The
# client stopped under the run and started again once its next act waits for the link: its events
# say it waits, and that its session was connected again. Then the session's adapter killed (a
# session that fails): at its next act the run opens it again (a new handle), its events say so,
# the model hears it with the screen now, and the run ends done.
check client.reopen --timeout 120 -- python3 -I "$GATE_DIR/client_reopen.py"

# The same on three nodes (`just dev-cluster`'s): the client linked to node 1, which carries the
# desktop of a run at node 3; node 1 killed under the run and started again once its act waits for
# the link (node 1 didn't answer its resume): the run goes on to done, and its events say so.
check cluster.reopen --timeout 300 -- python3 -I "$GATE_DIR/client_reopen.py" --nodes 3

# Draining a node, black-box: three nodes and the build's salsa-client behind a proxy of the check's.
# Node 2 drained through node 3's API: /readyz 503, agents' sessions through node 2 open elsewhere,
# the client stream it carries for node 1's terminal moves, its link moves once idle, it is drained
# and stopped while node 1's terminal goes on; started again it stays drained, the last node serving
# needs --last, and undrained it serves. About 20 s: two terminals' sleeps are waited for.
check cluster.drain --timeout 300 -- python3 -I "$GATE_DIR/cluster_drain.py"

# Embed events, black-box: two nodes, [embed] listing dev. A run's session started and ended on
# node 1, its confirmation held there (confirmed at node 2) and its states are in the embed events
# stream once each, read at node 1 and node 2 in turn with each answer's after (no seq twice, none
# missed) and read at node 2 alone; node 1 restarted, an after from before it is missed at node 2,
# with node 2's session open and node 1's not.
check cluster.events --timeout 300 -- python3 -I "$GATE_DIR/cluster_events.py"

# Placement, black-box: three nodes, [budget] desktops = 2 and [limits] sessions = 2,
# calls_per_minute = 12 on each. Six desktops through node 1's URL alone: two on it and two on each
# other (the most room first), each with frames, and salsa node list shows none left; the seventh
# refused at_capacity, and after one of node 2's ends, the next opens on node 2. Three desktops, and
# two of the agent's, started at once through full node 1 all open on the others' places; with
# node 3 stopped (not yet gone), a desktop through node 1 opens on node 2. An agent run started
# through full node 1 is driven by the node with room, its desktop there, and ends done. The dev
# agent's third session is refused whichever node it reaches; 24 calls through three nodes admit 12
# and the minute's refill, not 12 a node. Node 3 gone is given nothing.
check cluster.placement --timeout 300 -- python3 -I "$GATE_DIR/cluster_placement.py"
# Recordings, black-box: two nodes. An agent's terminal and desktop made through node 1 are
# read through node 2 as node 1 reads them (verified, anchored, cast, records, a video range: the same
# bytes); salsa recording verify and export given node 2's state directory print node 1's, byte for
# byte; a playback grant made at node 2 plays from an [embed] origin; POST /cluster/recording with no
# node's hello is 403; with node 1 killed, node 2 says it is on n1, which is away, and reads it again
# once node 1 is back.
check cluster.recordings --timeout 300 -- python3 -I "$GATE_DIR/cluster_recordings.py"
# A node lost, black-box: three nodes, each giving another up after 4 s of silence ([node]
# dev_lost_after_s). Node 2 dies (SIGKILL to each of its processes) holding a terminal held through
# node 3, an agent's session, a sandbox target and three runs: one node closes its sessions
# node_lost, once; the page hears node_lost, a resume's launch is a ticket, its handle 410
# session_expired, its sandbox target removed; its runs go on from that node (the sleeping one
# wakes once at its deadline, the held one is held again with no second push note, the stopped one
# stays stopped); node 2 started again takes back nothing. About 20 s: the sleeping run's 12 s.
check cluster.loss --timeout 300 -- python3 -I "$GATE_DIR/cluster_loss.py"
# The same, paused: node 2 stopped (SIGSTOP) past the others' wait, its run driven to done by
# another meanwhile, then continued: it finds itself given up, starts its edge again and acts on
# nothing; then all three paused together give no node_lost. About 40 s: on main.
check cluster.loss.pause --timeout 300 -- python3 -I "$GATE_DIR/cluster_loss.py" --pause

# The audit, black-box: three nodes, each with the same SIEM, OTLP collector and webhook witness
# stand-ins. Each node's telemetry counts its own sessions (an open with another node's key counted
# there alone); three nodes append 1,000 audit entries each at once through their queues and the
# log is one chain that verifies with no gap; the SIEM gets each entry once; `salsa anchor verify`
# at any node checks every node's anchors and recordings, and the witness has each node's; the
# exporting node killed, another carries on (its lease is the 3 s a node waits to give another up),
# at most one batch sent twice. About 15 s: the anchoring's 5 s and the lease are waited for.
check cluster.audit --timeout 300 -- python3 -I "$GATE_DIR/cluster_audit.py"

# The cluster lines above on a Postgres store (`[store] url`, a
# throwaway one of tools/pg-scratch's), the nodes sharing no file at all; a node on another machine
# starts there. On main (gates.toml's [deep]).
check cluster.nodes.postgres --timeout 300 -- "$REPO_ROOT/tools/pg-scratch" run -- python3 -I "$GATE_DIR/cluster.py" --postgres
check cluster.join.postgres --timeout 300 -- "$REPO_ROOT/tools/pg-scratch" run -- python3 -I "$GATE_DIR/cluster_join.py" --postgres
check cluster.file.postgres --timeout 300 -- "$REPO_ROOT/tools/pg-scratch" run -- python3 -I "$GATE_DIR/cluster_file.py" --postgres
check cluster.trust.postgres --timeout 300 -- "$REPO_ROOT/tools/pg-scratch" run -- python3 -I "$GATE_DIR/cluster_trust.py" --postgres
check cluster.relay.postgres --timeout 300 -- "$REPO_ROOT/tools/pg-scratch" run -- python3 -I "$GATE_DIR/cluster_relay.py" --postgres
check cluster.held.postgres --timeout 300 -- "$REPO_ROOT/tools/pg-scratch" run -- python3 -I "$GATE_DIR/cluster_held.py" --postgres
check cluster.agents.postgres --timeout 300 -- "$REPO_ROOT/tools/pg-scratch" run -- python3 -I "$GATE_DIR/cluster_agents.py" --postgres
check cluster.runs.postgres --timeout 300 -- "$REPO_ROOT/tools/pg-scratch" run -- python3 -I "$GATE_DIR/cluster_runs.py" --postgres
check cluster.clients.postgres --timeout 300 -- "$REPO_ROOT/tools/pg-scratch" run -- python3 -I "$GATE_DIR/cluster_clients.py" --postgres
check cluster.drain.postgres --timeout 300 -- "$REPO_ROOT/tools/pg-scratch" run -- python3 -I "$GATE_DIR/cluster_drain.py" --postgres
check cluster.events.postgres --timeout 300 -- "$REPO_ROOT/tools/pg-scratch" run -- python3 -I "$GATE_DIR/cluster_events.py" --postgres
check cluster.placement.postgres --timeout 300 -- "$REPO_ROOT/tools/pg-scratch" run -- python3 -I "$GATE_DIR/cluster_placement.py" --postgres
check cluster.recordings.postgres --timeout 300 -- "$REPO_ROOT/tools/pg-scratch" run -- python3 -I "$GATE_DIR/cluster_recordings.py" --postgres
check cluster.loss.postgres --timeout 300 -- "$REPO_ROOT/tools/pg-scratch" run -- python3 -I "$GATE_DIR/cluster_loss.py" --postgres
check cluster.audit.postgres --timeout 300 -- "$REPO_ROOT/tools/pg-scratch" run -- python3 -I "$GATE_DIR/cluster_audit.py" --postgres

# T10 (docs/design/reliability-and-scale.md §1): 200 terminal sessions, each viewer attached, held
# across kill -9 of the edge; at least 99.9% resume with their own shell. On main: 200
# sessions take about a minute to open.
measure t10 --timeout 600 -- "$SALSA_DEV_BIN" bench restart --sessions 200 --json
metric t10 t10_resumed .resumed_ratio ge 0.999 ratio "T10: resume success across an edge kill -9 with hundreds of live sessions"
metric t10 t10_sessions .sessions ge 200 sessions "hundreds of live sessions"

# T10 for desktops, with the storm control: 24 person's desktops over V on one vnc testenv, each
# viewer attached, held across kill -9 of the edge, the node's resyncs held to 8 a second (the
# default's 50 would let tens through in its first second's burst). Every one resumes on its own
# adapter and draws a key frame within 5 s, and the new edge's bucket held its rates: the most
# resyncs any second saw is within a second's burst on top of a second's rate. About 50 s: each
# probe holds its desktop 45 s.
measure t10.desktops --timeout 300 -- "$SALSA_DEV_BIN" bench restart --desktops 24 --resyncs-per-s 8 --json
metric t10.desktops t10_desktops_resumed .resumed_ratio ge 1 ratio "every desktop resumes across an edge kill -9"
metric t10.desktops t10_desktops_same '.same_adapters | if . then 1 else 0 end' ge 1 bool "on the same remote sessions (their adapters)"
metric t10.desktops t10_desktops_key_p99 .first_key_ms.p99 le 5000 ms "each from a key frame within seconds"
metric t10.desktops t10_desktops_rate '.rate_held | if . then 1 else 0 end' ge 1 bool "the resyncs' bucket holds its rates"
metric t10.desktops t10_desktops_held .resyncs.held ge 1 count "the bucket held resyncs back"

# The chaos suite (docs/design/reliability-and-scale.md §6; docs/reports/slo.md): kill -9
# of an adapter, the edge, the keys process, the dialer and salsa serve in turn, under 10 people's
# terminal sessions and a launch begun every 250 ms, salsa serve started again 1 s after each death
# that stops it (the operator guide's RestartSec). Each SLO on one node: no session ended outside
# the failure's blast radius (the operator guide's "When a process dies"), the sessions left
# standing resumed, launches back and the recording's RPO (salsa-dev's bench/chaos.rs). A figure is
# null, which fails its metric, when a fault that should give it didn't. About 15 s.
measure chaos --timeout 600 -- "$SALSA_DEV_BIN" bench chaos --json
metric chaos chaos_unexpected_ended .slos.unexpected_ended.measured le 0 sessions "Salsa-caused terminations: none outside each failure's blast radius"
metric chaos chaos_resumed_ratio .slos.resumed_ratio.measured ge 0.999 ratio "resume success: the sessions each failure leaves standing"
metric chaos chaos_resume_p95 .slos.resume_p95_ms.measured le 5000 ms "resume time p95, from the kill"
metric chaos chaos_launch_back .slos.launch_back_max_ms.measured le 10000 ms "launch availability: from the kill until a launch succeeds, the worst failure"
metric chaos chaos_rpo .slos.rpo_max_ms.measured le 1000 ms "recording RPO: what a person saw that the recording lacks, the worst failure"
metric chaos chaos_faults .faults_run ge 5 faults "kill -9 of each long-lived process"
metric chaos chaos_slos_missed .slos_missed le 0 slos "every SLO met, a fault that lacks its figure (no launch back, no recording read) a miss"

# What the relay adds to a keystroke's echo, in a terminal (Key to its echo in the
# client's model) and a VNC desktop's xterm (KeySym to the next FrameEnd), each session held at
# node 1 and resumed at node 1 and through node 2 alternately, three rounds of 60 each; and to an
# agent's observe (below); the load average beside them (.load). Expected about 1 ms on the
# terminal and under 1 on the desktop.
measure relay --timeout 600 -- python3 -I "$GATE_DIR/cluster_relay.py" --measure
metric relay relay_terminal_added_p50 .terminal.added_p50_ms le 5 ms "the relay adds under 5 ms to a terminal keystroke's echo at p50"
metric relay relay_desktop_added_p50 .desktop.added_p50_ms le 5 ms "the relay adds under 5 ms to a desktop keystroke's echo at p50"
# An agent's MCP observe of that desktop (its whole answer, the screen's PNG in
# it), at node 1 and through node 2 alternately, three rounds of 60 each: each relayed call makes a
# link of its own (TLS and both nodes' hellos). 1.1 ms on 2026-12-07 (5.3 ms direct, load 3 to 2).
metric relay relay_observe_added_p50 .observe.added_p50_ms le 5 ms "the relay adds under 5 ms to an agent's observe of a desktop at p50"
metric relay relay_samples .terminal.relayed_ms.n ge 120 echoes "the relayed echoes measured"

# A keystroke's echo on a resumed session straight to its node's own URL against
# relayed through another node's address: the terminal and the VNC desktop's xterm, each opened at
# node 1's own URL and resumed there and through node 2 alternately, three rounds of 60 each, the
# load beside them (.load). What going straight saves is what the relay adds (.desktop.added_p50_ms).
measure direct --timeout 600 -- python3 -I "$GATE_DIR/cluster_direct.py" --measure
metric direct direct_desktop_saved_p50 .desktop.added_p50_ms ge -1 ms "straight to its node, a desktop keystroke's echo is no slower than relayed at p50 (within 1 ms)"
metric direct direct_samples .desktop.direct_ms.n ge 120 echoes "the straight echoes measured"

# Three nodes each append 1,000 audit entries at once through their audit queues
# (POST /api/dev/audit), twice; the better run's entries a second, on SQLite and on Postgres (the
# store's one writer lock: SQLite's own, Postgres' advisory lock), the load beside it. 6,500 a
# second on SQLite and 5,700 on Postgres on 2026-12-10 (load 9).
measure audit.writers --timeout 300 -- python3 -I "$GATE_DIR/cluster_audit.py" --measure
metric audit.writers audit_writers_sqlite .entries_per_s ge 1000 entries/s "three nodes appending at once reach 1,000 audit entries a second on SQLite"
measure audit.writers.postgres --timeout 300 -- "$REPO_ROOT/tools/pg-scratch" run -- python3 -I "$GATE_DIR/cluster_audit.py" --postgres --measure
metric audit.writers.postgres audit_writers_postgres .entries_per_s ge 1000 entries/s "three nodes appending at once reach 1,000 audit entries a second on Postgres"

# Keeping Salsa running

For the operator of a server that people already use: where Salsa says what needs you, how to
change its config without ending anyone's session, what happens when one of its processes dies or
its store can't be read, the limits on connections that haven't signed in, and how big a machine
agents need. [Running Salsa](operator.md) installs, backs up and updates it.

## What needs you: the Operations page

**Operations**, under Administration (`/app/admin/operations`; for an admin or a sysadmin),
says first what needs you, a line each, or **All good** when nothing does, and then each part
with its health beside its heading (**Healthy**, or what is wrong in a word):

| It shows | What to do when it says so |
|---|---|
| **Confirmations waiting:** each approver with agents' calls held for them, how many, and since when. | The approver answers them in the Inbox; an admin is an approver too. |
| **The HTTPS certificate:** self-signed, `[tls]`'s or the ACME server's, its SHA-256 (what a Salsa client pins) and when it ends. | A self-signed one and an ACME one are renewed by Salsa. A `[tls]` one is yours to replace: from 14 days before its end the page says so first, and the log says `the [tls] certificate nears its end` once a day. Put the new `cert_file` and `key_file` in place: Salsa reads them again within the hour once the served one is in its last 30 days, and a restart takes them at once. With `--acme`, the page says so once a renewal is an hour late: the log's `ACME: the order failed` says why. |
| **The store, from this node:** whether the node is fenced, and how old its last good reading of the kill log is. | [When the server can't read its revocations](#when-the-server-cant-read-its-revocations). |
| **The node's disk:** what is free on the disk that holds the state directory, and when it is full at today's pace. | Once that is within two days, or the disk is low, you are told: [Before the disk is full](operator-records.md#before-the-disk-is-full). |

The certificate, the store's reading and the disk are those of the node that answered; in a
cluster, each node has its own.

## A changed config without a restart

`sudo systemctl reload salsa` (SIGHUP to `salsa serve`) applies a changed `salsa.toml` without
ending anyone's terminal. A new edge starts beside the serving one and reads the config afresh;
once it has started, the serving edge hands over to it.

- **What moves to the new edge:** each terminal a person has open, each agent's SSH session, and
  each person's desktop that would outlive the edge's death ([When a process
  dies](#when-a-process-dies)). The page resumes at once, showing at most "reconnecting" for a
  moment. Requests in flight are answered first.
- **What ends, as after a crash:** a desktop that wouldn't outlive the edge's death, sessions on
  agents' sandbox targets, an agent's call still running a second after the hand-over began, and
  the confirmations this node held for agents' calls (the agent's next call is held anew, with a
  confirmation of its own).
- **A config the new edge refuses changes nothing:** the log says why (`the new edge didn't start,
  and the serving one serves on`), and everything goes on as it was.
- **What takes a restart:** what `salsa serve` itself and its dialer read at their start:
  `--listen` and the other flags, `[compartments]`, `[cgroups]`, `[gpu]`, `[dialer]`, `[store]`,
  the `domains` and `cidrs` of `[sandboxes]` and `[guacamole_json]`, and `[smtp]`'s host and port.
  A new release takes a restart too: a reload runs the same binary.

## Stopping and starting

**A stop takes at most 2 s,** even when the disk doesn't answer. A stop (SIGTERM, Ctrl-C,
`systemctl stop`, `docker stop`) ends every open session, writes each recording's last segment
and what is queued for the audit log, and gives up on any write the disk doesn't finish in time,
logging what it gave up (`recording ended … complete=false`, `audit entries lost count=N`). When
a process is caught inside a write to a disk that doesn't answer, `salsa serve` logs `stopping
without reaping …` with its name and pid, and exits 1: look at the disk, and start `salsa serve`
again once `ps` no longer shows the processes it named.

**One `salsa serve` runs on a state directory at a time.** A second refuses to start: `a salsa
serve already runs on the state directory …`. The lock goes with the process, so a server that
was killed never keeps the next one out.

**A start after a crash needs no clean-up by hand,** after a kill or a power loss. Started again
on the same state directory, `salsa serve`:

- closes in the audit log every session the crash left open, with reason `unclean_shutdown`;
- removes what the old run left half-made (the spool's temporary files, empty cgroups);
- anchors, within seconds, every whole segment of the recordings the crash cut short: they verify
  `ok`, `incomplete`;
- keeps every agent's job reachable: a job is recorded before its command starts, so even a
  detached job is read to its end with `salsa job TARGET:JOB`.

What the edge had queued for the audit log in the last milliseconds before a SIGKILL is lost; a
clean stop writes it. To check a state directory after a crash (each command is read-only, safe
while the server runs, and exits 1 on damage):

```sh
salsa audit verify --state-dir /var/lib/salsa
salsa anchor verify --state-dir /var/lib/salsa
salsa recording list --state-dir /var/lib/salsa
salsa recording verify REC --state-dir /var/lib/salsa
```

**What a stop and a start do to what was open.** People's open sessions end, and are opened
again. An agent run at work goes on from its last saved step, on a new session: the model is told
that the call it was in may or may not have finished, and looks again. A run that waits keeps its
wait and its deadline. Enrolled computers link again within a minute.

## When a process dies

`salsa serve` is a tree of processes: the supervisor (`salsa serve` itself), the keys process, the
edge (which serves the app and the API), the dialer (which opens connections to targets), one
adapter per session, and for each person's desktop `salsa frame` and `salsa encode` (or the GPU
broker, with `[gpu]`). When one of them dies, killed or crashed:

| Process | What happens | What to do |
|---|---|---|
| The supervisor (`salsa serve`) | Every other process dies with it at once. Open sessions end. | Start `salsa serve` again (the [systemd unit](operator.md#the-release-binary) and the container's `--restart` do). |
| The keys process | serve logs `the keys process exited`, closes every session and exits 1 within 2 s. | Start it again, as above. |
| The dialer | serve logs `the dialer exited`, closes every session and exits 1 within 2 s. | Start it again, as above. |
| The edge | serve logs `the edge exited` and starts another at once, on the same port. Most sessions go on: see below. | Nothing, unless serve stopped: then read the log above `the edge exited` for why the edge died. |
| An adapter | Its session alone ends: a terminal with `adapter_failed`, and an agent's handle answers 410 `session_expired`. Its recording verifies `incomplete`. | Nothing: open the session again. |
| `salsa frame` or `salsa encode` | Both start again at the desktop's next picture, and the session goes on, where its host makes a fresh picture when asked. Otherwise, or after a fourth failure within a minute, the session ends with `display_failed`. | Nothing: open the desktop again if it ended. |
| The GPU broker | serve logs `gpu broker exited …; desktops encode in software until it is started again`, and starts it again by itself. Its desktops go on, each on a `salsa encode` of its own or on the broker again. | Nothing. |

**When the edge dies,** another is ready in its place within seconds, and:

- **People's terminals go on.** Their shells stay where they were, and each open page resumes its
  session.
- **Agents' sessions on your targets go on.** An agent's handle answers on the new edge as before,
  its jobs never stopped, and only the calls in progress at the death fail (the agent calls
  again).
- **Agent runs go on,** with nothing done twice: a command a run was waiting on is reported to the
  model as interrupted (it may or may not have finished), so the model checks before it goes on.
- **People's desktops go on,** on the same remote session, from a fresh picture. A thousand of
  them resume at the pace of `[resync]` (about 50 a second by default), each keeping its last
  picture until its turn.
- **What ends:** a person's RDP desktop that runs lean or whose host can't make a fresh picture
  when asked, agents' desktops, sessions on agents' sandbox targets and suspended agent sessions.
  Their audit entries close with `unclean_shutdown`.
- **A sixth death within 10 minutes stops serve:** `the edge died 5 times within 600s; stopping`,
  and it exits 1. So does an edge that can't start again within 60 s.

[The SLO report](../reports/slo.md) has how many sessions each death ended in a test, and how
soon the rest resumed.

## When the server can't read its revocations

A server that can't tell whether someone was revoked must not go on as if nobody was. Salsa reads
its store's **kill log** (the kills and lifts of agents) up to ten times a second, and knows how old its last
good reading is. What it does depends on that age, which `[outage]` sets:

```toml
[outage]
stale_after_s = 300   # T, 5 to 3600 s: past it the server is fenced
locking = "lease"     # or "fail_closed": freeze input at T, end every session at twice T
lease_s = 14400       # 10 to 86400 s, more than T: every session ends once the reading is this old
```

| The reading's age | What the server does |
|---|---|
| T (`stale_after_s`) | It is **fenced**: it opens, resumes and joins nothing, and logs `the node is fenced` with the age. A person's page says the server can't check access right now, and an agent's open gets 503 `target_unavailable`, which is retryable. With `locking = "fail_closed"`, every session's input is frozen as well: what a person types is dropped, never written later. |
| 2 × T, with `locking = "fail_closed"` | Every session ends, each `session.closed` in the audit log with the reason `store_lost`. The log says `sessions ended: the store is lost`. |
| `lease_s` | Every session ends the same way, whatever the locking. |

When the log is read again, the server logs `the fence lifted`; under `fail_closed`, frozen
sessions get their input back, and nothing typed meanwhile arrives.

- **What stops the readings** is a store that can't be read: the log says `kill log unreadable`,
  with the store's error, once a minute while it lasts. On one machine that is a damaged or missing
  `salsa.db`; look there first. With the store on Postgres, it is the database or the network to
  it.
- **Until T nothing changes for anyone,** so a store that is away for a moment (a backup's lock, a
  slow disk) is never noticed.
- **Which to choose:** `lease` suits most servers: sessions ride out a short outage and end after
  four hours of one. Use `fail_closed` where a session that can't be revoked must not go on, at
  the price that an outage of ten minutes ends everyone's work.

**A SQLite store that is slow, or held.** What the server can't wait out is the file's write lock
held for longer than 5 s: another process's long transaction on `salsa.db`, or a stalled disk.
What needed the store then is refused 503 `store_away` (a token request, 503
`temporarily_unavailable`), which says to try again; the audit's entries wait in their queue; and
the next request works.

## Connections before sign-in

A connection holds a little of the server before it has proved anything: its TLS or QUIC
handshake, its first request, a session's first message. Salsa bounds what one address can hold
that way, so that a flood of connections from one address that never sign in leaves everyone
else's sessions as they were:

```toml
[pre_auth]
per_address = 64        # connections one address (IPv6: its /64) may have before they
                        # authenticate (1-1000000)
quic_retry_above = 256  # QUIC handshakes under way beyond which a new client first proves its
                        # address (0-1000000)
uncapped = ["127.0.0.1", "::1"]  # addresses no cap applies to: a proxy before Salsa
```

- **Deadlines.** The TLS handshake has 5 s, the first request 5 s after it, the QUIC handshake
  with its session request 5 s, and a session's first message 5 s: a connection that misses its
  deadline is closed.
- **Past `per_address`** a TCP connection is closed as it is accepted, a WebSocket upgrade answered
  429, and a QUIC connection refused.
- **What was refused is counted:** `pre-auth refusals` in the log (at most every 10 s, with the
  counts by transport and reason, and the address of the latest), and `salsa.pre_auth.refused` and
  `salsa.pre_auth.retried` in the [telemetry](operator-records.md#telemetry).
- **`uncapped`** replaces the default list. The host's own loopback addresses are on it because a
  proxy on the host connects from them. List a proxy elsewhere too ([Behind a proxy you already
  run](operator.md#behind-a-proxy-you-already-run)), and in a cluster on several machines the
  nodes' addresses, or `[]` for none.

## What agents' runs take

**A server of 2 CPUs and 4 GB carried 40 agent runs at once**, each a step every 5 s, on computers
other than the server, with their recordings. Measured on an AWS `c7i.large` (2 vCPU of amd64,
3.8 GB, a 30 GB disk), with SQLite and a scripted model that took 5 s for each step; a model that
takes longer asks less of the server ([the scale report](../reports/scale.md) has the rest):

| Runs at once | CPU, of the whole machine | Salsa's memory | Recordings and store |
|---|---|---|---|
| 1 on SSH | under 1% | 70 MB | about 10 MB an hour |
| 16 on SSH | 3% | 190 MB | 0.3 GB an hour |
| 40 on SSH | 15% | 390 MB | 0.7 GB an hour |
| 1 on a desktop (VNC, 1280x800) | 1% | 200 MB | 0.15 GB an hour |
| 14 on desktops | 11% | 750 MB | 2 GB an hour |
| 20 on desktops | 16% | 1.2 GB | 3 GB an hour |
| 40 on desktops | 32% | 1.9 GB | 6 GB an hour |

- **The disk is what ends first:** at 40 desktop runs, a 30 GB disk is full in about five hours.
  Size it by the last column and the days you keep ([What recordings
  take](operator-records.md#what-recordings-take)).
- **Memory** grows with the first 500 runs after a start, whose steps the server keeps at hand: by
  260 to 360 MB for runs of about 50 steps, and little after that.
- **Two limits come before the machine's**, and both are yours to raise: 16 runs going for each
  person (`[limits] runs`), and the desktops this server opens at once (`[budget] desktops`, one
  for each 256 MiB of the machine's memory unless you set it). A run whose first desktop finds no
  place waits for one, and says so.
- **Not measured:** RDP desktops, larger screens, people watching many of them at once, and
  desktops that play video.

When one machine isn't enough, [Several nodes](operator-cluster.md) adds more.

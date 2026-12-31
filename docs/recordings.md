# Recordings and the audit log

For whoever runs a Salsa server and has to answer, later, what happened in a session and whether
the record can be trusted. This page says what Salsa records, the settings that change it, how to
play and export a recording, and how to check the recordings and the audit log against tampering.
Finding and playing recordings in the app is in [Using Salsa](guides/user.md); Live sessions and the
Audit log pages are in [Administering Salsa](guides/admin.md); disk space, a bucket for the
recordings and sending the audit log to a SIEM are in
[Running Salsa](guides/operator.md#recordings-and-the-audit-log).

## Recordings

Every session is recorded as it happens, and no setting turns that off.

| Session | What its recording holds |
|---|---|
| A person's terminal | The output the target sent, the resizes, the lines a slow viewer skipped, when it opened and how it ended. What was typed only with `input = true`. |
| A person's desktop (VNC, RDP) | The picture as it was sent to the browser, the cursor's shape, the pointer's positions, and an RDP session's sound. Never keystrokes. |
| An agent's session | Every REST and MCP call with the reply the agent got: the method, the path, the `traceparent` header and the request body; the reply's status, `Content-Type` and body. No other header, so never a token. Each job's whole output. On a desktop, the picture too, and what each act was based on and who confirmed it. |

Vault values that Salsa masks in an agent's results are masked in its recording too. File contents
and terminal screens that an agent read are recorded as the agent saw them: a secret an agent reads
from a file is in the recording.

### Where they are

Each recording is one file, `spool/ID.rec` in the state directory, named by its session's id
(`s-…`). It is encrypted (AES-256-GCM, a key per recording) in segments that are hash-chained and
synced to disk as they are written, so a crash loses a fraction of a second at most.

Each recording's key is wrapped by `keys/recording.key`, which `salsa serve` makes at its first
start. **Back up `keys/` with the spool:** without that key no recording can be read, and with it
and the spool every one can, so keep it as private as the vault.

Salsa never deletes a recording, so the spool grows with use. Salsa warns before the disk is full,
and can copy every recording to a bucket: see
[Running Salsa](guides/operator.md#recordings-and-the-audit-log).

### Settings

In the config file, every key optional:

```toml
[recording]
mode = "best_effort"      # or "fail_closed"
input = false             # true: also record what is typed in a terminal
freeze_after_s = 30       # 5 to 300
auditor_role = "auditor"  # people with this role may play every recording
agent_rate = "paced"      # or "full_rate" (the default under fail_closed)
audit_track = false       # true: desktops also record a low-rate video as they run
checkpoints = true        # false: desktops record no snapshots for seeking
```

| Key | What it does |
|---|---|
| `mode` | `best_effort` never interrupts a session for its recording: when the disk is `freeze_after_s` behind, the server logs `recording behind`, and what it could not keep is noted in the recording as lost. `fail_closed` freezes the session's input at `freeze_after_s` of lag (the page says so, and what was typed meanwhile is dropped, not sent later), and ends the session with `recording_failed` at twice that or at the first lost record. While it is frozen an agent's actions are refused with `recording_behind` (HTTP 503, retryable); its reads go on. |
| `input` | Records what the person in control types in a terminal. Input the target did not echo, such as a password at `sudo`, is withheld and only its length kept. That is a heuristic: treat recorded input as sensitive. |
| `auditor_role` | A person plays their own recordings and their agents'. A person with this role (`salsa user grant EMAIL auditor`) plays everyone's, and reads Live sessions and the Audit log, and changes nothing. Admins read every recording too. The role can't also be one of `[admin] roles` or `[admin] sysadmin_roles`. |
| `agent_rate` | How an agent's desktop is recorded while nobody watches it. `paced`: about two pictures a second outside the agent's own calls, and every picture during a call or while someone watches. `full_rate`: every picture the desktop draws. |
| `audit_track` | A desktop session also encodes a video of its picture as it runs (AV1, two pictures a second at most, fitted into 1920 × 1080). The recording's video is then ready at once; without it the server decodes the recording again the first time the video is asked for. It costs each session some memory and CPU, and makes the recording larger. |
| `checkpoints` | A desktop session also records a snapshot of its picture, every 5 s at most and only when the screen changed. The player shows one at once on a seek, and above its seek bar. |

A lean RDP session records its picture, but neither an audit track nor checkpoints.

### Playing a recording

**Recordings** in the app (`/app/recordings`) lists the recordings you may play; a recording's page
checks it first, whole and against its anchors (below), and says so: "Verified: unchanged since
it was recorded (12 segments, 12 anchored, anchor 34)." One that fails says why and plays nothing.

- **A terminal's or an agent's shell session** plays as a transcript, at 1× to 16×. An agent's
  shows each command and what it printed, and each file it read or wrote, cut at 4 KiB.
  **Download** saves it as an asciicast v2 file, which asciinema plays.
- **A desktop's** has two tabs. **Video** plays an MP4 (AV1, with the session's sound) that the
  server makes the first time it is asked for and keeps in `video/ID.mp4`; it needs a browser that
  decodes AV1. **Exact replay** decodes the recorded picture itself in the page, with the
  pointer drawn where it went.
- **An agent's desktop** also lists **What the agent did**: each call and each confirmation, in
  order. A click on one seeks there, and opens its arguments, its result and the screen it saw.
  What an agent typed with `type_secret` is grey in the video and the replay, as it was in the
  agent's own screens.

The same reads are API operations (`api/openapi.json`): `recording_list`, `recording_get`,
`recording_cast`, `recording_records`, `recording_lines`, `recording_video`,
`recording_checkpoint`, `recording_trajectory` and `recording_image`, under `/api/v1/recordings`.
Every playback is in the audit log as `recording.played`.

### Listing, checking and exporting from the shell

On the server, as the user that runs `salsa serve` (add `--state-dir DIR` unless
`SALSA_STATE_DIR` is set or the state directory is the default):

```sh
salsa recording list                              # newest first, each with its state
salsa recording verify s-…                        # complete, incomplete, or what is wrong with it
salsa recording export s-… > s.cast               # asciicast v2
salsa recording export s-… --format jsonl > s.jsonl   # every record, byte for byte
salsa recording export s-… --format mp4 > s.mp4   # a desktop's video (AV1, sound as Opus)
salsa recording export s-… --format trajectory --images DIR > s.jsonl   # an agent's calls
```

`list` shows each recording as `complete`, `incomplete` (being written, or its writer died),
`live` (being written on another node), `missing` (its file is gone from the spool), `removed`
(its node was removed) or `invalid`. `list` and `verify` take `--json`.

`verify` checks the header, every segment's seal and its place in the chain, then the anchors: a
segment changed, removed, reordered or added fails it, and it exits 1 naming the segment. A
recording that fails exports nothing. Every export is in the audit log as `recording.exported`.

**The trajectory** is the record of what an agent did and on what grounds, as JSON Lines: a first
line naming the recording; then a line per call (its tool, arguments, outcome, the SHA-256 of each
image its reply carried, the observation the act was based on and the confirmation it ran under),
a line per change of a confirmation (`pending`, `confirmed`, `declined`, `used` or `stale`, with
the screen the person was shown) and a line per mark the agent drew; then an end line with the
counts. `--images DIR` writes every image once, as `SHA256.png` or `SHA256.jpg`, so each hash in
the lines names a file you can open.

## Anchors, witnesses and the audit log

**The audit log** is in the store (`salsa.db`), one hash-chained entry per event: sessions opened
and closed, recordings played and exported, sign-ins, changes to targets, people, roles and
secrets, agents' decisions and confirmations, and more, each with who did it. It never holds a
secret's value. Admins and auditors read it in the app's **Audit log** (`/app/audit`), or with the
API's `audit_list` and `audit_export`. On the server:

```sh
salsa audit list --limit 50     # the newest entries; 100 by default, 0 for all
salsa audit verify              # the chain, and the heads the anchors hold
```

**An anchor** ties the recordings and the audit log together. Every 5 s, when something changed,
the server signs a Merkle root over each recording's newest segment on disk and the audit log's
newest entry, chained to the anchor before it, and appends it to `anchors/anchors.jsonl`. The
signing key is `keys/anchor.key`. An idle server makes no anchors.

**A witness** keeps a copy of every anchor somewhere the server can't take back. Without one, root
on the server, who holds the anchor key, could rewrite the anchors along with the recordings.
Configure up to 8:

```toml
[[witness]]
name = "nas"
kind = "file"
path = "/mnt/nas/salsa/anchors.jsonl"   # absolute

[[witness]]
name = "siem"
kind = "webhook"
url = "https://siem.example.com/salsa/anchors"   # https only; each anchor is POSTed as JSON
ca_file = "siem-ca.pem"                          # optional: trusted besides the web PKI's roots
```

A file witness on the server's own disk guards against mistakes, not against root: mount it from
another machine, append-only if you can. Every anchor reaches every witness in order, at least
once. A witness that is down is retried, from every second up to every 30 s, and never slows a
session. With no witness, the server's log says at start `no witness: anchors stay on this node`.

### Checking

```sh
salsa anchor status                                      # anchors so far, and each witness's lag
salsa anchor verify --witness /mnt/nas/salsa/anchors.jsonl
```

`salsa anchor verify` checks the anchor log's chain, signatures and roots; that every recording an
anchor names is there with matching segments (one rewritten, cut or deleted is named); and that
the audit log matches the heads the anchors hold. With `--witness` it compares the witness's copy
too: a log rolled back, or remade and signed again with the server's own key, is caught. It exits
1 when anything is wrong, one line for each problem.

What it can't catch: a change in the few seconds between a segment's write and the next anchor, a
recording rewritten before its first anchor, and someone who controls the server and every
witness.

**A recording you delete by hand reads as tampering.** The anchors hold it, so `salsa anchor
verify` names it missing from then on. Move old recordings elsewhere rather than delete them, and
put them back before a check that has to pass.

**Back up together:** the store with `anchors/`, and `keys/anchor.key` with `keys/recording.key`.
A new anchor key makes every earlier anchor fail verification.

**A damaged anchor log** stops `salsa serve` before it listens, with a message naming the file.
Find out what changed with `salsa anchor verify` and a witness's copy, then move the log aside;
the next start begins a new one. Keep the old log and the witness's old copy as evidence, and
start the witness afresh. A torn last line, which a crash leaves, is removed at start and stops
nothing.

**To match a copied text to the audit log,** `salsa audit clipboard FILE` lists the clipboard
transfers that carried exactly FILE's bytes. The log holds a keyed hash of each transfer, never
its content.

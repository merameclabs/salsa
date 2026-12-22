# Vision milestone report

**Measured at:** `c4640764aac940db8e1d40be7d3bf5f5e562afcb`

What each item of [`VISION.md`](../../VISION.md)'s major functionality did, on the release binary,
when all of them first worked end to end, in November 2026: what works, and what one run of the
repository's checks measured. It is a snapshot of that early state (a commit of the history before
the repository was published): the web page it describes has since been replaced by the web app,
and much has been added since (codec passthrough, sound, resizing and HiDPI, keyboard layouts,
Kerberos, desktop playback, an admin UI). [The M1](m1.md), [M2](m2.md) and [M3](m3.md) reports,
and [the product report](product.md), are the later measurements.

The numbers are from one machine, a shared 4-core, 7 GB arm64 VM running the server, its targets
and the browser over loopback, not from the LAN the plan's targets (`docs/PLAN.md` §3, T1–T10) are
set on: each row says which target its limit stands in for. In the tables, `NN/name` is the measure
`name` of the check directory `checks/NN-…`. The run took 1,056 s; every measure was within its
limit.

## Summary

| Item | How it stood |
|---|---|
| 1. Remote machines in the browser | Works end to end: SSH terminals, VNC and RDP desktops, keyboard, mouse and clipboard, walked by the demo. |
| 2. It feels local | Works end to end: WebTransport and V (H.264 through WebCodecs) by default, measured within every limit. |
| 3. Agents as first-class users | Works end to end: a hosted MCP app signs in as Claude Code does, runs commands, edits files, waits for a confirmation, and drives a desktop, in the walk. |
| 4. A person directs and takes over | Works end to end: watch live, take over, hand back, with the agent told in counts; in the walk. |
| M1: identity, policy, recording and sandboxing | Works end to end: OIDC and passkeys, the SSH CA, vaulted credentials, recordings anchored with the audit log, Cedar policy with confirm, the kill switch, sandboxed processes. |

## 1. Remote machines in the browser

### Works now

- **SSH terminals**: a person signs in and clicks a target; the terminal is the
  gateway's own state, synced to the browser, with full fidelity and query answers,
  typeahead and a screen-reader mode.
- **VNC desktops** and **RDP desktops** (with NLA and a pinned
  certificate; Planar, RemoteFX Progressive and ClearCodec decoded at the gateway). `salsa rdp probe` checks an RDP host first.
- **Keyboard, mouse and clipboard**: text typed in any layout, composed text, the keys
  toolbar (Ctrl+Alt+Del, Win, Alt+Tab), and the clipboard both ways under each target's policy.
- **Sign-in** with OIDC or a passkey, roles that give targets, and one
  binary that carries its web client: `just release`, then `salsa serve`.
- **Shown by the walk** (`demo.walk`, on the release binary in login mode from an empty state
  directory): alice signs in with Dex, runs a command in dev-ssh, and on dev-vnc and dev-rdp types
  a command that writes a file on the target, after the canvas matched the X screen at 40 dB or
  more.

### Measured

| Metric | Value | Limit | Stands in for |
|---|---|---|---|
| `01/open_p50` | 31.9 ms | ≤ 300 ms | T4: SSH open < 0.5 s on a LAN |
| `10/login_open_p50` | 23.2 ms | ≤ 70 ms | T4, in login mode |
| `24/desktop_first_frame_p50` (VNC) | 367.1 ms | ≤ 500 ms | T4: first frame < 0.5 s (SSH), < 1.5 s (RDP) |
| `26/rdp_first_frame_p50` | 68 ms | ≤ 800 ms | T4: RDP first frame < 1.5 s |
| `24/desktop_adapter_pss` | 6 MB | ≤ 24 MB | T5: lean session PSS |
| `27/rdp_progressive_fps` | 32.3 fps | ≥ 15 fps | D6: the source keeps pace with the decoder |

Not part of this run: real Windows hosts and the RDP interop matrix, which
[the M2 report](m2.md) covers.

## 2. It feels local

### Works now

- **WebTransport**: the page races WebTransport against WSS, which starts 250 ms later;
  a desktop's video travels on a stream of its own.
- **V: desktops as H.264, decoded with WebCodecs**, with still text refined to near
  lossless; `?egress=rects` gives VNC's exact pixels.
- **Terminal state sync and typeahead**: the browser draws diffs of the
  gateway's terminal, and predicts echo where it safely can.
- **Shown by the walk:** the terminal, the VNC desktop and the RDP desktop each opened with
  `transport: webtransport` and (the desktops) `egress: v` with video frames presented.

### Measured

| Metric | Value | Limit | Stands in for |
|---|---|---|---|
| `25/v_key_to_present_p50` (VNC over V) | 37.4 ms | ≤ 100 ms | T2 (key to photons) needs a camera rig; x11vnc's polling is about 33 ms of it |
| `26/rdp_key_to_present_p50` | 26.3 ms | ≤ 100 ms | T2, as above |
| `25/v_added_latency_p50` | −2.8 ms | ≤ 20 ms | T2v: V ≤ passthrough + 20 ms (V's p50 minus rects' p50, one run: within noise of none) |
| `25/v_gateway_p50` / `p95` | 2.4 / 4.4 ms | ≤ 10 / 20 ms | T2v: the gateway's share of V's 20 ms |
| `02/echo_p50` / `p95` (WSS) | 1.88 / 2.32 ms | ≤ 3 / 6 ms | T3: echo by RTT + 2 ms |
| `28/wt_echo_p50` / `p95` | 1.90 / 2.33 ms | ≤ 3 / 6 ms | T3, over WebTransport |
| `04/predicted_echo_p95` | 15.9 ms | ≤ 20 ms | T3: a predicted echo within one frame |
| `00/hello_rtt_p50` (WSS) / `28/wt_ping_p50` | 0.050 / 0.054 ms | ≤ 2 ms | T1: gateway-added p50 < 0.5 ms |
| `28/lossy_wt_ping_p50` / `lossy_wss_ping_p50` | 41.6 / 41.3 ms | ≤ 60 ms | S3, on an emulated 20 ms, 1 % loss link |
| `25/v_first_frame_p50` | 374.2 ms | ≤ 500 ms | T4: first frame < 0.5 s |
| `28/wt_browser_open_p50` | 35.6 ms | ≤ 300 ms | T4: SSH open < 0.5 s |
| `25/v_encode_cpu` | 2.6 % | ≤ 6 % | T5v: software H.264 ≤ 15 % of a core per 1080p office stream |
| `25/v_text_luma_psnr_min` | 51.4 dB | ≥ 42 dB | T8: text legibility over V |
| `25/v_office_kbps` | 122.5 kbps | ≤ 8000 kbps | the 1080p bitrate rule; T6 is S3's |

Not part of this run: key to photons (T2), real links and firewalls, and a comparison with
Guacamole (T6), for which see [the side-by-side measures](guacamole-measures.md).

## 3. Agents as first-class users

### Works now

- **Commands and files**: `salsa exec`, jobs with output by offset, interactive
  tty jobs read as screens, `fs_read` and `fs_write` with `if_match` and edits, sudo through the
  vault, and the nine MCP tools.
- **From the user's own MCP host**: Salsa is the OAuth authorization server for
  `/mcp`; Claude Code signs in through its CIMD with PKCE and the consent page (with the loopback
  warning); registered apps too (`salsa client add`). Connector tokens for API-side connectors,
  and service principals with DPoP for scripts.
- **Desktops**: `session_open` on a VNC or RDP target returns the screen; `observe` and
  `act` see and drive it.
- **Under a policy**: Cedar decides each action; the built-in policy holds commands,
  file writes and desktop input on targets tagged `prod` for the user's confirmation.
- **Shown by the walk:** a registered app, signed in with an OAuth code flow and PKCE through
  alice's consent page, ran `uname -a` on dev-ssh, created and edited a file with `fs_write`, had
  a command on prod-ssh held (`approval_required`) until alice confirmed it in the page (then it
  ran once), and typed into dev-vnc's xterm with `act`; the audit log has `consent.granted`
  (assurance `loopback`), `policy.decided` held then confirmed, and `approval.decided` via the page.

### Measured

| Metric | Value | Limit | Stands in for |
|---|---|---|---|
| `05/exec_warm_p50` / `p95` | 19.6 / 22.4 ms | ≤ 80 / 150 ms | a warm `salsa exec` ≤ 150 ms |
| `08/mcp_run_warm_p50` | 17.1 ms | ≤ 80 ms | the same, over MCP |
| `19/bearer_run_warm_p50` | 16.0 ms | ≤ 80 ms | the same, as a hosted MCP app |
| `21/policy_run_warm_p50` | 16.1 ms | ≤ 80 ms | the same, through the policy |
| `21/confirm_resume_p50` | 27.7 ms | ≤ 80 ms | a confirmed command runs as a warm one |
| `07/fs_edit_warm_p50` | 8.7 ms | ≤ 100 ms | none for files |
| `30/desk_open_vnc_p50` / `desk_open_rdp_p50` | 470.1 / 184.3 ms | ≤ 1500 ms | T4: an agent's first settled observation < 3 s |
| `30/desk_observe_p50` | 8.3 ms | ≤ 100 ms | T9: observe after act ≤ settle + 100 ms |

Not part of this run: the agent host matrix, which [the M3 report](m3.md) covers.

## 4. A person directs and takes over

### Works now

- **Directing**: a person allows an app on the consent page (narrowing its
  targets), confirms or declines its held calls in the page, and kills or lifts it there.
- **Watching and taking over**: the page lists each agent's live sessions, with
  Watch: a desktop over V with the agent's pointer drawn, or a tty job as a terminal. Take over
  gives the tab the keyboard and pointer, and the agent's calls fail with `control_revoked`; Hand
  back returns it, and `wait_event` tells the agent what happened in counts, never keys, with a
  new step. Pause stops the agent without taking control.
- **Shown by the walk:** alice watched the agent's dev-vnc session, saw its pointer where it moved,
  took over (the agent's `observe` was `control_revoked`), typed a command into the xterm, and
  handed back; the agent's `wait_event` answered `lease_returned` with `took_control` true and at
  least as many key presses as she typed, and nothing of what she typed; its next `act` with the
  new step ran. The audit log has `session.lease` take_over then hand_back by alice.
- **The history**: an agent's recording plays as a transcript of its calls.

### Measured

| Metric | Value | Limit | Stands in for |
|---|---|---|---|
| `31/watch_first_frame_p50` / `p95` | 5.1 / 5.9 ms | ≤ 500 / 1000 ms | T4: first frame < 0.5 s |
| `31/watch_job_first_screen_p50` | 39.4 ms | ≤ 1000 ms | T4: SSH < 0.5 s |
| `31/takeover_echo_p50` / `p95` | 1.58 / 1.69 ms | ≤ 50 / 100 ms | T3: echo by RTT + 2 ms |
| `31/lease_revoke_p50` / `p95` | 1.39 / 2.02 ms | ≤ 50 / 150 ms | T10: a take-over stops the agent as a kill does |
| `22/kill_p99` | 90.9 ms | ≤ 2000 ms | T10: kill ≤ 2 s at p99 |

Not part of this run: watching on real links and hosts, and many watchers per session.

## M1: identity, policy, recording and sandboxing

### Works now

- **Identity**: OIDC sign-in, roles, passkeys, serving beyond loopback with `[tls]`,
  tickets with proof of possession for every SWP connection, and service principals with DPoP.
- **Credentials**: every session logs in with a certificate made for it by Salsa's
  user CA, for one principal; host keys by pin or host CA, never on first use; vaulted passwords,
  one-time codes and sudo secrets.
- **Recording**: every session recorded at the source, sealed and hash-chained in
  the spool; anchors every 5 s binding recordings and the audit log, sent to witnesses; agent
  recordings with every call and reply.
- **Policy**: control as the MCP authorization server, runs and bound jobs, Cedar
  policy with confirm, the kill switch, budgets and rate limits.
- **Sandboxing**: the supervisor, keys process, edge, dialer and one adapter
  per session, each under Landlock and seccomp; per-session uids and cgroups when run as root
  with `[compartments]`. The edge reads no web directory: the web client is in the binary.
- **Shown by the walk:** the audit log and the recordings after the demo hold alice's three
  sessions and the agent's three, recorded under their principals.

### Measured

| Metric | Value | Limit | Stands in for |
|---|---|---|---|
| `12/ticket_connect_p50` | 1.09 ms | ≤ 10 ms | T4: every open pays the ticket path |
| `13/agent_auth_p50` | 0.54 ms | ≤ 10 ms | a token and its proofs per agent run |
| `16/recorded_mb_s` | 90.6 MB/s | ≥ 40 MB/s | a flood recorded without loss |
| `16/durable_p95` | 255.8 ms | ≤ 1000 ms | the recording RPO SLO |
| `17/anchor_delay_p95` | 4728 ms | ≤ 7000 ms | Merkle roots every 5 s |
| `22/kill_p50` / `kill_p99` | 40.9 / 90.9 ms | ≤ 500 / 2000 ms | T10: kill ≤ 2 s at p99 |
| `23/terminal_pss_p50` / `agent_pss_p50` | 3.97 / 2.57 MB | ≤ 14 MB | T5: PSS ≤ 14 MB at p50 |
| `23/vcpu_per_gbps` | 0.78 | ≤ 3 | T5: ≤ 3 vCPU per Gbps relayed |
| `23/density_sessions` | 40 | ≥ 40 | S7: sessions held at once, each kind |

Not part of this run: per-session uids and cgroups on a VM run as root, fuzzing and kill -9,
which [the M1 report](m1.md) covers.

## How this report was made

- A full run of the repository's checks at the commit above; every number is copied from it.
- The walk (`demo.walk`, `checks/32-vision-milestone-one-binary-end/demo.sh`): the release binary,
  hard-linked alone into an empty directory, and `web/tests/demo/vision.spec.ts`'s ten steps; then
  `salsa audit list` and `salsa recording list`.

# Design: security architecture

Part of Salsa's design (`../PLAN.md` §8, D9–D11).

## 1. Threat model

**Adversaries:**
- **Hostile networks.**
- **Hostile targets,** attacking gateway parsers or browser and auditor decoders.
- **Hostile or compromised principals:** users, agents, and prompt-injected agents.
- **Curious operators and admins.**
- **Stolen tokens, tickets or PoP keys.**
- **A compromised gateway node** (root), a **compromised connector**, and a **compromised edge**.

**Boundaries:**
- browser ↔ edge;
- edge ↔ per-session processes;
- adapter ↔ target;
- node ↔ control and keys;
- connector ↔ site.

## 2. Components and what compromise yields

**Read with several nodes** (`reliability-and-scale.md`, "Several nodes", which re-planned the
scale-out after this table was written): there is no connector, and a computer that no node can
dial runs the Salsa client; control is a library in each node's edge, with the store behind it;
a "cell" is the instance; and every node has the instance's keys, in its keys process. Two
boundaries are new, node ↔ node (the relay, each end proving itself with its node's key) and
node ↔ store (which holds no private key and no secret's value in the clear). Joining a node and the relay (`reliability-and-scale.md`,
"Several nodes", points 8 and 4) build their controls. As planned, the store is where a node's
public key is published, so whoever can write the store can add a node the relay will trust, as
they can already change a grant: the store is trusted as control's database is, and with
Postgres it is reached over a network (TLS and a password file). This
table isn't rewritten for them yet.

| Component | Holds | Compromise yields | Controls |
|---|---|---|---|
| **Supervisor** | Listening sockets; the edge end of every adapter socketpair | Input into, and output from, every session on the node | Parses **nothing**. Holds only inherited fds. Uses `SO_PEERCRED` and pidfd checks; no abstract UDS; no `CAP_SYS_PTRACE` |
| **Edge** | TLS keys; live SWP plaintext and in-flight `McpClient` bearer tokens of the sessions it fronts | That content; replay of those tokens within their audience (cell) and TTL (≤ 10 min) | Small pre-auth surface (`reliability-and-scale.md` §1). Tokens are audience-bound per cell. **Per-tenant edge shards** for MSPs. Human input is MACed end to end in Phase 2 (§6), so relays can't inject it |
| **Node agent** | The node's mTLS identity, authorization leases, revocation log, frame budget, Merkle anchoring | Suppressing kills on that node; forging anchors | Minimal and separate. Signed revocation heartbeats; connectors are the second kill path. Anchors are cross-posted to an external witness |
| **Adapter** (one per session) | That session's credentials and protocol state | That one session | Re-exec'd slim binary with its **own uid**. seccomp (no `connect`), landlock, `PR_SET_DUMPABLE=0`, Yama `ptrace_scope` ≥ 2, cgroup. No core dumps (encrypted forensic cores only, §11). `zeroize` |
| **`salsa-frame`** (one per full/strict session) | That session's decoded pixels | That session's pixels and observations | No credentials and no network. Pinned pure-Rust decoders; a licensed H.264 decoder only for the Video profile (as built: OpenH264, C compiled from source, only in a build with the cargo feature `h264`, which no shipped build has). The audit track's and `salsa replay`'s AV1 encoder is libaom (C), which is given the composed picture and none of the target's bytes. `memory.max`. Its outputs (observations, approval screenshots) are **evidence** (§8) |
| **`salsa-encode`, GPU encode broker** | Raw frames | The pixels of sessions it serves | Never parses target bytes. The software encoder is libaom (C, compiled from source into the binary, called through `vendor/salsa-aom`), in `salsa-encode` and in the broker's software stand-in; its input is the picture from a sealed memfd. OpenH264 (C) is there only in a build with the `h264` feature. NVENC is NVIDIA's driver, loaded at run time. Per-tenant brokers (MIG slices). Fixed geometry, sealed memfds, surfaces zeroed on reassignment. Tracks GPU driver advisories (cross-process memory bugs exist) |
| **Dialer** | Route table | Connector-routed: reach within signed dials. Direct routes: the node's network reach | **Destination policy** (tenant CIDRs and domains, resolve-and-pin, deny metadata and link-local addresses and Salsa's own services); runs in its own network namespace; egress firewall |
| **Control** | Policy, inventory, audit index, MCP authorization server | Can authorize sessions (Tier 1) | Admin on its own site, four-eyes, step-up. CIMD fetches go through an isolated egress proxy. Its own audit log is hash-chained and anchored |
| **Keys** (Tier 0) | Ticket signing keys, SSH CAs (KMS), mTLS CA, vault/KMS integration, recording key wrapping | Everything | KMS or HSM; tiny API; separate deployment; M-of-N; key ceremony (§10) |
| **Connector** | Tunnel into a site | Executing signed dials; possible MITM of unauthenticated targets (VNC, TOFU) | Signed dials only. Reverse legs are bound to (tenant, session, nonce) and checked against the connector's tenant mTLS identity. It consumes the revocation log |
| **Browser** | Nothing trusted | n/a | Validated stream (V only in `strict`); separate sites; isolated display worker |

**In M1:**
- The supervisor applies a tree-wide seccomp and Landlock profile before it starts any child, so
  no Salsa process can execute anything but `salsa`, make device nodes, FIFOs, socket files or
  symlinks, bind a TCP port, ptrace, mount, or open a raw or unusual socket, and each child adds a
  profile of its own (the edge can't read `keys/`; the keys process opens no socket).
- Run as root with `[compartments]`, the supervisor keeps only `CAP_SETUID`, `CAP_SETGID` and
  `CAP_KILL`, the keys process, the edge and the dialer run as one unprivileged account, and each
  adapter runs as a free uid of a configured range; unprivileged, every process shares one uid.

**Multi-tenancy:**
- **Isolation:** process-per-session is always on, with per-tenant keys, CAs, connectors and GPU
  brokers.
- **MSP pools:** per-tenant edge shards, or dedicated pools.
- **Residency:** regional MCP and API endpoints, so TLS terminates in-region. Anycast only for
  discovery.

## 3. Credentials

### RDP, by target mode

1. **The user's own credentials:**
   - Kerberos-first CredSSP delegation, as mstsc does;
   - NTLM only by explicit opt-in. Microsoft is turning network NTLM off by default, and Protected
     Users can't use it;
   - a KDC proxy (MS-KKDCP) through the connector.
2. **Vaulted privileged accounts:**
   - **Restricted Admin** (no credentials sent to the target), or **Remote Credential Guard** once
     S6 validates it;
   - otherwise **LAPS** or vault check-out, with rotation after the session;
   - full delegation of a vaulted domain credential only by explicit per-target opt-in.

### RDP rules

- No secret leaves the gateway until the TLS certificate (or Kerberos mutual auth) is validated.
  A host without NLA (xrdp) is a per-target opt-in, `auth = "tls"`: the account goes to the host
  in the Client Info PDU, inside TLS, once the certificate matched its pin
  (`display-and-media.md` §2.1).
- Redirects go only to the allow-set.
- Credentials live only in the adapter for the session's lifetime, because ARC and redirection
  need them. They are zeroized at the end.
- Secret types implement no `Debug`.
- Not used: S4U and keytabs on gateways.

### SSH

- **Certificates:** a per-session ephemeral key, and a CA certificate valid for
  **min(session TTL, 1 h)**, renewed at a third of its life.
  - Compensating controls make the 1 h lifetime acceptable, given that the key never leaves the
    adapter and the adapter is destroyed on kill:
    - **host-bound principals:** for example `db01/alice`, listed in each host's
      `AuthorizedPrincipalsFile`;
    - **no forwarding** and no `permit-user-rc` extensions;
    - `permit-pty` only for interactive sessions; agent exec runs without a PTY;
    - `key_id = user-or-agent/session`.
  - `source-address` is set only where egress isn't shared. Behind a connector every session
    shares its IP.
- **CAs:** one per tenant, held **in KMS** (sshd pins the CA's public key). At about 8 signatures
  per second per 10,000 sessions, that is well within KMS limits.
- **Vault integrations:** LAPS, OpenBao/Vault and CyberArk. No homegrown rotation engine.

### The Salsa client's trust in its server

A Salsa client runs unattended on a computer nobody visits, and holds a token that opens it. It
trusts one certificate by its SHA-256, the pin its enrolment gave it, or else a public
authority's word for the URL's name, as a browser does. A pin alone makes a renewal cut off every
computer; this is how a client follows one.

**The rule:** only the server a client already trusts names the next certificate, over a connection
the client already authenticated.

1. **Named on the link.** The edge sends `{"certificate": {"sha256", "key", "signature"}}` as each
   link opens, and again when the certificate is replaced while it serves. The signature is the
   client build key's (derived from the instance key; the one that signs the client's updates),
   over a context of its own and the SHA-256. The keys process makes it and composes what it signs,
   so the edge can have nothing else signed this way.
2. **Checked.** The client keeps that key from the first signature it takes, for certificates and
   updates alike, and refuses another from then on.
   **What the key signs of builds:** those an admin signs (`salsa target updates sign`), and, with no
   admin, the builds that came with this Salsa: `share/salsa-client` beside the `bin` it runs from,
   and nowhere else (not the state directory, not a `[client] downloads` folder). The keys process
   reads their names and SHA-256s at its start, before its sandbox and before the edge serves, and
   signs those alone when the edge asks: the edge can't read the instance key, nor have another build
   signed. So whoever can change that folder chooses what the fleet runs, as whoever can change the
   `salsa` beside it does: in the container image it is the read-only image; with the quick start it
   is `~/.salsa`, the person's own, whom Salsa runs as. A service of your own should run from a
   folder its user can't write. An admin's `.sig` beside a build is never replaced, and nothing is offered while updates
   are off, the default.
3. **Seen, then moved.** It connects once more, trusting the named certificate alone. Only when
   the server shows it does the pin move, in memory and in its file, and the old one is trusted no
   more; otherwise it looks again every 10 minutes while the link is up.
4. **When the files were replaced already,** which is how an operator does it, the old certificate
   must still authenticate the connection that names the new one. So a start copies the certificate
   it serves from `[tls]`, with its key, to `tls/clients/` in the state directory (0600). Salsa's own
   is copied as Salsa replaces it, or as one in `[tls]` takes its place: until something is replaced,
   the state directory holds its key once. A replaced one is kept 90 days, or until 30 days past
   its end if that is sooner. A client offers its pin in the handshake's ALPN (`salsa-pin/SHA256`,
   beside `http/1.1`, which is what is agreed on), and the server shows it that certificate. Nobody
   else is ever shown a replaced one. A certificate that a public authority vouches for isn't
   copied: its successor needs no naming.
5. **A public authority's certificate** (`--acme`, or one in `[tls]`) in place of a pinned one is
   trusted by the URL's name, and the client drops its pin. From there back to a certificate of
   one's own is a new enrolment.

**What each attacker gets:**

| Who | Against a client that has followed | Against one that hasn't yet |
|---|---|---|
| In the middle, with no key | Nothing: the handshake fails before anything is sent | The same. Asking the server for an old certificate gives its public half |
| With a replaced certificate's key | Nothing: the client no longer trusts it | Can pose as the server to that client and take its token, but not name another certificate: it lacks the build key. It ends when the client reaches the real server, or 30 days past that certificate's end, when the client stops trusting it |
| With the key of the certificate now served | Poses as the server, as with any TLS server, until it is replaced; it can't move the pin, so replacing the certificate shuts it out | The same |
| With the instance key too | Everything: that is the server (section 2) | The same |

Two limits of the second row. A signed statement has no date, so a thief who also has the key of a
later certificate, replaced since, can show the statement that named it; that gains them no longer
than that certificate's end and the 30 days. And a client that never linked to the real server since
it learnt to follow (just enrolled, or just updated) keeps no build key yet, and takes the first it
is shown: a thief who gets in before that can keep it.

After a key leaked, replace the certificate, and enrol again with a new code any computer that
may have been reached through it: a new enrolment voids the old token.

**Fails closed.** A client off through the whole change is shown a certificate it doesn't know. It
sends nothing, says which it was shown and which it trusts, and says to enrol again with a new code;
it keeps its target. A pinned certificate past its end has 30 days of grace, so that an operator a
little late loses no fleet, and so that no pin is trusted for ever.

**Not chosen:**
- **Pinning the key, and keeping it at each renewal,** needs no protocol. But the key could then
  never change: one that leaked would be a way in for as long as the client lived, and an
  operator's own authority often makes a new key each time.
- **A statement anyone can carry** (the new certificate, signed by the build key, taken over a
  connection that isn't trusted yet) would bring back a client that was off for years. It would
  also let a statement signed long ago, for a certificate whose key has leaked since, bring one to
  the thief.
- **Naming the next certificate before it is in place** leaves the operator a step to forget, and
  cuts off every client when they do.

**The authority `salsa cert` makes** (the quick start's, for a name) signs all of a server's
certificates for ten years at once, five of 825 days, each for a time of its own, and its key is
dropped there and then. So a renewal needs no signature, the authority that phones and browsers were
told to trust stays the same, and no key that could sign for another name is ever kept. The other
way, a kept key, would let whoever took it pose as any site to those devices. What it costs: a thief
of the server's files has its certificates to come as well as the one it serves, for the one name;
nothing revokes them but taking the authority out of the devices. Salsa serves the next one in the
last 30 days of the one before, while it runs or as it starts, and only while `cert_file` still holds
one of the same authority's.

**Not covered:** in a cluster with no `[tls]`, each node renews its self-signed certificate on its
own, and a client that followed one node's doesn't know another's (the operator's guide says to use
`[tls]` there). A client from before this ignores the message, and is cut off by a renewal unless it
updated first.

## 4. Tickets, PoP, resume

This is detailed in `transport.md` §4–5 and summarized here:
- PASETO v4.public tickets: single-use, ≤ 60 s, handed off by a one-time code, sent in the first
  frame;
- nonce PoP with WebCrypto, DBSC, DPoP or mTLS;
- resume needs a fresh PoP signature and is authorized locally under the outage model;
- resuming from a new network needs a synchronous control check;
- a WebAuthn assertion with user verification is required per privileged launch, by policy.

## 5. Agent security

The full spec is in `agent-surface.md` §2, §8 and §10. The essentials:
- **MCP authorization server:** SSRF-safe metadata fetching, no DCR, per-user per-client consent,
  `actor_assurance`.
- **Delegation:** `on_behalf_of` only from the token's `act`/`may_act` chain, with the
  intersection of rights.
- **Handles:** bound to (subject, actor, run).
- **Approvals:**
  - screen-bound, and re-verified at execution;
  - form-mode elicitation never counts as `approve`;
  - holds are risk-tiered, never blanket.
- **Secrets:** `type_secret` only for secrets rotated after use, with the region blanked; `sudo`
  through a gateway-built command line; human keystrokes never reach the agent.
- **Lite viewer:** app-only ticket tool, key-bound, view-only, with source-checked postMessage.
- **Targets:** a destination policy for ephemeral and bring-your-own targets; Host-lite enrollment
  with per-instance tokens and signed exec grants.

## 6. Input integrity (Phase 2)

**Mechanism:**
- Human input is MACed **end to end** from the browser to the adapter.
- The key is derived by ECDH with the adapter's ephemeral credential-sealing key, which control
  signs into the ticket.

**Effect:** the edge and supervisor (relays) can't inject keystrokes. They can still observe
output, as the compromise table states.

## 7. `strict` class and fail-closed policies

`strict` is a session class meaning **egress V-only**:
- the V encoder runs out of process, in `salsa-encode` or the broker, so it has never parsed target
  bytes;
- the edge validates V headers;
- audio is **Opus-only**, transcoded, with no AAC passthrough;
- the clipboard is **text-only**;
- print and file transfer follow policy.

**Separate, independent policies:**

| Policy | Values | Effect |
|---|---|---|
| `recording` | `best_effort` / `fail_closed` | `fail_closed` freezes input when spool durability lags by N = 30 s, and terminates the session if that persists |
| `locking` (per role) | `lease` / `fail_closed` | `fail_closed` freezes input at T = 5 min of revocation staleness and terminates at 2T (`reliability-and-scale.md` §2) |

A Domain Admin on a trusted DC can therefore get fail-closed recording and locking without the
V-only egress.

## 8. Recordings and evidence

**Capture:**
- at the source, before any filtering;
- collapse, gap and filter events are logged;
- agent observations that preceded an `act` or approval are stored as **exact bytes**,
  content-addressed.

**Durability:**
- the local fsync'd spool, sized for at least 1 h;
- privileged sessions upload at a **maximum age of 10 s**;
- other sessions upload in objects of 64 MB or more, or after 5 min, whichever comes first. That
  limits what a root attacker can delete on the node.

**Integrity:**
- Merkle roots per node every 5 s;
- countersigned by control with an RFC 3161 timestamp;
- **cross-posted** to the customer's SIEM or an external witness, because control is only Tier 1.

**Confidentiality and retention:**
- per-recording data keys, with per-recording KMS grants for auditor and indexer roles (per
  tenant);
- S3 Object Lock in **compliance** mode;
- retention and erasure by crypto-shredding.

**Playback:**
- auditors get the **audit track** (MP4) by default;
- forensic raw replay runs in a fresh sandbox from the raw source recording;
- every playback is audited.

**Keystrokes:**
- capture is off by default, with redaction at no-echo prompts;
- `type_secret` regions are blanked.

## 9. What is enforceable

| Controls (enforced at the gateway) | Deterrents and attribution | Not claimed |
|---|---|---|
| Clipboard, file and print policy (CLIPRDR, RDPDR, SFTP) · unknown virtual channels denied · terminal side effects · per-action agent policy and screen-bound approvals · destination policy and target reach · TTL, kill and locking · `strict` V-only egress | Visible client watermarks · per-viewer forensic watermarks (Phase 3; need per-viewer encodes, they attribute leaks rather than prevent them) · input-rate caps when inbound transfer is denied · DLP on clipboard text · argv matching | Preventing screen capture or photography · preventing exfiltration of anything visible |

## 10. Web and admin plane, keys

**Sites:**
- Viewer and playback live on **registrable domains separate** from admin and control.
- Admin requires `Sec-Fetch-Site` to be `same-origin` or `none`. A **missing** header is treated
  as cross-site.
- Cookies are `__Host-` prefixed.
- Launch and approval pages send `frame-ancestors 'none'`.
- WebAuthn runs on control's origin.
- Single-domain homelab mode is allowed, with the reduced isolation documented.

**Content security:**
- strict CSP, with `'wasm-unsafe-eval'` only in desktop mode, and Trusted Types;
- target-supplied strings are sanitized;
- COOP/COEP are optional.

**Admin plane:**
- WebAuthn step-up for policy, vault, recordings and live monitoring;
- four-eyes review for policy changes;
- separate sysadmin, auditor and approver roles, with no self-approval;
- control's own admin actions are hash-chained and anchored, with the policy-version hash
  recorded on every decision.

**Break-glass:**
- M-of-N for control.
- **Emergency target access** during a control or IdP outage: offline-signed, short-lived
  emergency tickets, issued M-of-N and alerted.

**Key ceremony:**
- an offline mTLS root;
- SSH CAs generated in an HSM, with dual-CA rotation and a `TrustedUserCAKeys` re-key playbook;
- ticket signing keys held in memory, KMS-wrapped and rotated hourly (as built: each node's own,
  in its memory alone, rotated hourly, with only their public halves in the store, where every
  node of the instance reads them; no KMS wrap yet);
- gateway mTLS certificates valid for 24 h, renewed at a third of their life.

## 11. Incident response for a parser RCE

1. **Identify and quarantine:** find sessions by adapter build. Quarantine means no new joins,
   heightened recording, and seccomp-kill tripwires armed.
2. **Contain new sessions:** they spawn only from patched builds. Policy sets a **maximum adapter
   age** for CVE response, so old adapters don't run for days.
3. **Cycle existing sessions:**
   - RDP via staggered ARC, with a sealed credential hand-off (spaced out to protect the KDCs);
   - SSH sessions end with notice, and agent jobs survive through target-side spools;
   - credentials of affected sessions are **rotated**.
4. **Forensics:** encrypted forensic cores, collected under M-of-N.
5. **Notification:** customers are notified per SLA.

## 12. Visibility, privacy, audit, supply chain, FIPS

**Visibility and privacy:**
- When someone joins a session, all participants get a banner and a participant list.
- **Invisible monitoring is off by default** and configurable per jurisdiction.
- Data residency, legal hold and per-tenant retention are supported.

**Audit:**
- per-node hash-chained audit logs, anchored to control and the witness;
- SIEM over RFC 5425 TLS syslog with a disk queue, and OTLP, in OCSF format;
- target-side correlation: the SSH certificate `key_id`, and the RDP `clientName` session code.

**Supply chain:**
- SLSA L3, Sigstore, `cargo-vet` and `cargo-deny`;
- npm provenance with `--ignore-scripts`;
- continuous fuzzing of every parser;
- a published vulnerability-response SLA.

**FIPS:** not a Phase 1–2 goal. sspi-rs and russh use RustCrypto, and AWS-LC-FIPS 4.x is not yet
certified. The crypto boundary is documented.

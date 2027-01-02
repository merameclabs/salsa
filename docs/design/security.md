# Design: security

What Salsa defends, with what, and where it stops. It is written for someone reviewing Salsa
before trusting it with credentials and sessions: every control named here is in the code, and
[§13](#13-designed-not-built) lists what a reader might expect and Salsa doesn't have.
[The architecture](../PLAN.md) describes the parts this page names. To report a vulnerability,
see [`SECURITY.md`](../../SECURITY.md).

## 1. Threat model

Salsa sits between people and agents on one side and computers on the other, and holds the
credentials of those computers. It is built against:

- **A hostile network** between a browser and Salsa.
- **A hostile target:** an RDP, VNC or SSH server that attacks Salsa's parsers, or tries to
  reach the person's browser through Salsa.
- **A hostile or mistaken principal:** a person with too few rights, an agent that was
  prompt-injected, a stolen token or ticket.
- **A curious administrator,** who shouldn't see someone's screen without that being recorded.

It is not built against root on the machine it runs on, nor against whoever can write its
database: both are Salsa.

**The boundaries** the design defends:
- browser ↔ edge (TLS, sign-in, tickets);
- edge ↔ each session's processes (separate sandboxed processes);
- adapter ↔ target (the adapter parses what the target sends, and holds only its own
  session);
- edge ↔ keys process (the long-lived private keys are in a process with no network);
- node ↔ node, and node ↔ store, in a cluster.

## 2. Processes and what compromise yields

A node is one `salsa serve`. It runs as several processes, all the same binary, each started by
the supervisor with a sandbox of its own. A bug in the code that parses a target's bytes yields
that one session's process, not the node.

![Salsa's processes. The supervisor holds the listening socket, starts every process and reads nothing from the network. The edge serves HTTPS, WSS and WebTransport, the app, the API and MCP, with sign-in, policy and the store, and can't read the keys. The keys process holds the SSH CA, the vault and the recording key, and opens no socket. Each session has an adapter that speaks RDP, VNC or SSH and holds its login, with no files and no network; a desktop session adds a frame process for the picture and an encode process for AV1 video, with no network and no credential. The dialer is the only process that connects to a target, and holds no secret. Each is confined with seccomp and Landlock.](../images/processes.svg)

| Process | Holds | Compromise yields | Controls |
|---|---|---|---|
| **Supervisor** (`salsa serve`) | The listening sockets; the socket ends of sessions kept across an edge restart | The node | Parses no network or target bytes. Applies the tree-wide profile below before it starts any child. As root it keeps `CAP_SETUID`, `CAP_SETGID` and `CAP_KILL` and no other capability |
| **Edge** (one) | The TLS key in memory; every live session's plaintext; sign-in sessions and tokens; the keys that sign tickets and access tokens; secrets in passing, from the keys process to an adapter | Every session the node serves, the secrets it can ask the keys process for, and the power to authorize sessions. Not the private keys below | Can't read `keys/` or `tls/` in the state directory, start a program or a process, or bind a TCP port. Limits on what an unauthenticated peer costs it ([`reliability-and-scale.md`](reliability-and-scale.md) §1). It is the node's largest part and is trusted nearly as the node is |
| **Keys** (one) | In `keys/`: the SSH user CA's key, the instance key, the vault, the key that wraps recordings' keys, the node's key, the key that signs anchors | Everything | Opens no socket and starts no process: it has its own network namespace and seccomp kills `socket`. After its start it reads and writes only the vault's directory. It answers a short list of requests from the edge and signs only messages of the shapes it knows (a certificate from its own template, an anchor, a node's hello) |
| **Dialer** (one) | Nothing lasting | The node's network reach | The only process that connects to a target. Applies the destination policy below and hands the connected socket to the adapter |
| **Adapter** (one a session) | That session's credentials and protocol state | That one session | No file access and no sockets: seccomp kills `socket`, `connect`, `bind`, `listen`, `accept`, `execve` and `fork`. Its own user and network namespaces. Not dumpable. Secrets zeroized when dropped |
| **`salsa frame`** (one a desktop that needs its picture) | That session's decoded pixels | That session's pixels, and what an agent is shown of them | The adapter's profile: no credentials, no network, no files. Rust decoders |
| **`salsa encode`** (with `salsa frame`, while someone views video) | The picture | That session's pixels | Never sees a target's bytes: it reads pictures from a sealed memfd. The encoder is libaom (C) |
| **GPU broker** (none or one, with `[gpu]`) | Pictures of the sessions it encodes | Those sessions' pixels | Never sees a target's bytes. Loads NVIDIA's driver. Surfaces of fixed sizes, zeroed before they serve another session. One process for all its sessions |
| **`salsa agent-run`** (one for each agent run started in the app) | The conversation with the model | That run | The adapter's profile. It reaches only the edge, which calls the model's provider for it and adds the API key: the runner never holds it. Its tool calls pass the same policy as any agent's |
| **`salsa replay`** (short-lived) | One recording being made into a video | That recording | The adapter's profile |
| **Browser** | The page's key for its tickets | That person's sessions | Sees only what Salsa validated and re-emitted, never the target's own byte stream. Content Security Policy and Trusted Types (§10) |

**The tree-wide profile.** Before it starts a child, the supervisor applies a seccomp and
Landlock profile that every process inherits and none can loosen. No Salsa process can execute
anything but `salsa` itself, make device nodes, FIFOs, socket files or symlinks, bind a TCP
port, ptrace or read another process's memory, mount, change namespace, or open a raw or
unusual socket. Core dumps are off for the whole tree. Each child then adds its own profile.

**What depends on the host:**
- **A uid for each session.** Run as root with `[compartments]`, the keys process, the edge and
  the dialer run as one unprivileged account, and each session's processes run as a free uid of
  a configured range. Run unprivileged, every process shares one uid, and the sandboxes above
  are what separates them.
- **Namespaces** need unprivileged user namespaces. Where the host forbids them, Salsa warns
  and runs without them.
- **Memory and CPU limits** (`[cgroups]`, `memory.max` for each kind of process) need a
  delegated cgroup v2 tree. Without one Salsa warns and sets none.
- **Landlock** enforces as much as the kernel supports, and Salsa refuses to start on a kernel
  with none.

**The destination policy.** The dialer refuses the clouds' metadata addresses, link-local and
multicast addresses, the unspecified address, loopback, and Salsa's own listener. Any other
address is allowed for a target an administrator made. A target an agent registers (a sandbox)
must also be in `[sandboxes]`' list of domains and networks, which is empty by default. A name
is resolved once for a session and the address pinned, so a second answer can't move it.

**In a cluster,** every node has the instance's keys in its own keys process, and each node has
a key of its own. Two more boundaries exist:
- **Node ↔ node** (the relay). Each end proves itself with its node key, in a hello bound to
  the TLS connection it rides.
- **Node ↔ store.** The store holds no private key, and secrets in it are sealed under the
  instance key. It does hold each node's public key, the grants and the policy: whoever can
  write the store can add a node the others will trust, as they can change a grant. With
  Postgres the store is reached over a network, with TLS when `[store] ca_file` is set.

A node joins with a token, good for an hour, or with the instance's file. Either carries the
instance's keys to it, sealed under a secret the store never sees.

## 3. Credentials

Credentials for targets are kept in Salsa's vault and never sent to a browser or an agent.

**The vault** is the keys process's: one file a secret in `keys/vault/` (0600, in a 0700
directory), each naming the targets it may be sent to. The files are not encrypted: the
directory's permissions and the keys process's sandbox protect them, and so must whatever backs
up the state directory. In a cluster, copies travel between nodes through the store, sealed with
AES-256-GCM under the instance key. A secret goes from the keys process through the edge to the
session's adapter, and is zeroized there when the session ends. Types that hold a secret print
no value when logged.

### RDP

A target's `auth` says how Salsa signs in:

| `auth` | What happens |
|---|---|
| Kerberos (the default) | CredSSP with Kerberos and no fallback to NTLM. A KDC that the node can't reach directly is reached through a KDC proxy (MS-KKDCP) over pinned TLS |
| `ntlm` | CredSSP with NTLM, for a host outside a domain. Chosen for each target, never fallen back to |
| `tls` | For a host with no network-level authentication (xrdp). The account goes to the host inside TLS |

- **The host is authenticated first.** A target names the SHA-256 of its certificate. The
  adapter checks that pin before any secret leaves the node, in every mode. Salsa doesn't
  check the certificate's chain, name or dates: the pin is the trust.
- **Whose credentials.** A target either prompts the person for theirs, or uses an account
  from the vault.
- **Restricted Admin** is the default for a vaulted account over Kerberos: no credential is
  sent to the host. The connection fails if the host doesn't confirm it. A vaulted account over
  `ntlm` or `tls` is sent to the host, as a prompted one is.
- **Redirection** (a session broker) goes only to hosts the target lists, each with its own
  pin, and one hop.
- **In memory.** The adapter keeps the credentials for the session's life, because a reconnect
  needs them, and zeroizes them at its end.

### SSH

- **A certificate for each session.** The adapter makes an Ed25519 key that never leaves it.
  The keys process signs a certificate for it with Salsa's user CA, valid for `[ssh]
  cert_ttl_s` (an hour by default and at most), renewed at a third of its life while the
  session lasts.
  - **One principal,** `TARGET/USER`: the target's name in Salsa and the account. A host lists
    the principals it accepts in its `AuthorizedPrincipalsFile`, so a certificate for one
    target is of no use at another.
  - **No forwarding** of agents, ports or X11, and no `permit-user-rc`. `permit-pty` only for
    an interactive session.
  - **`key_id`** names who and which session (`user:ID/s:SESSION` or `agent:ID/s:SESSION`), so
    the host's own log can be matched to Salsa's.
- **The CA** is one for the instance. Its private key is a file in `keys/` (0600), held by the
  keys process alone. A host trusts it by its public key (`salsa ca show`).
- **Otherwise** a password from the vault, or keyboard-interactive prompts relayed to the
  person.
- **The host's key** is checked against a pin or a host CA before Salsa signs in. Nothing is
  trusted on first use. One exception is stated: a computer that enrols itself with an
  enrolment key reports its own host key.

### The Salsa client's trust in its server

A Salsa client runs unattended on a computer nobody visits, and holds a token that opens it. It
trusts one certificate by its SHA-256, the pin its enrolment gave it, or else a public
authority's word for the URL's name, as a browser does. A pin alone would make a renewal cut
off every computer. This is how a client follows one.

**The rule:** only the server a client already trusts names the next certificate, over a
connection the client already authenticated.

1. **Named on the link.** The edge sends `{"certificate": {"sha256", "key", "signature"}}` as
   each link opens, and again when the certificate is replaced while it serves. The signature is
   the client build key's (derived from the instance key; the one that signs the client's
   updates), over a context of its own and the SHA-256. The keys process makes it and composes
   what it signs, so the edge can have nothing else signed this way.
2. **Checked.** The client keeps that key from the first signature it takes, for certificates
   and updates alike, and refuses another from then on.
3. **Seen, then moved.** The client connects once more, trusting the named certificate alone.
   Only when the server shows it does the pin move, in memory and in its file, and the old one
   is trusted no more. Otherwise it looks again every 10 minutes while the link is up.
4. **When the files were replaced already,** which is how an operator does it, the old
   certificate must still authenticate the connection that names the new one. So Salsa copies
   the certificate it serves, with its key, to `tls/clients/` in the state directory (0600), at
   its start and whenever the certificate is replaced. A replaced one is kept 90 days, or until
   30 days past its end if that is sooner. A client offers its pin in the handshake's ALPN
   (`salsa-pin/SHA256`), and a handshake that offers a kept certificate's pin is shown that
   certificate. A certificate that a public authority vouches for isn't copied: its successor
   needs no naming.
5. **A public authority's certificate** (`--acme`, or one in `[tls]`) is trusted by the URL's
   name. A pinned client accepts one too, and then drops its pin. From there back to a
   certificate of one's own is a new enrolment.

**The computer's files.** A Salsa client serves the files of the person signed in at its
computer to its server, for the sessions of its desktop: with that person's rights, never the
system's, and not while the screen is locked: the client looks when a stream opens, and again,
at most a second later than the lock, before each listing, file or change that an open stream
begins. Meanwhile an upload under way may still look at names in its own folder, and give its file
one of them. On Linux the sign is systemd's `LockedHint`: for a file server that root's client
started, of the session it was started for, which must also still be that person's and on the
screen; for a client run by a person, of their desktop, and with no desktop there (a server, a
container) nothing is locked. On Windows any one of these refuses: the
service's word, from the lock and unlock events Windows sends it; `LogonUI.exe` in the person's
session; and an input desktop the person can't open. Windows' own flag for a locked session
(`WTSSessionInfoEx`) has no safe crate, and it doesn't document that `LogonUI.exe` is a sign of a
lock. The service's events cover its file servers except for a screen that was locked before the
service started; a client run as a person's own program has the other two signs alone. A
program in the session whose name can't be read isn't taken for `LogonUI.exe`, and another account
could imitate the service's word: each leaves the other signs to refuse. An answer that can't be
read, or doesn't come, counts as locked. Two switches guard them: the connection's `files`
setting in Salsa, which the edge reads before each stream it opens, and only for a files
connection it started itself, never for the adapter that reads the computer's screen; and the
computer's own, `--files off`, which the client keeps to whatever its server asks. A compromised
server reaches the files of every computer that offers them, with nothing to see on its screen.
So an enrolment offers them only when it was made with a client that says so as it enrols: one
made before offers none after its client's update, until `salsa-client run --files on` there
(`run --service --files on` for a service).

**What the build key signs of builds:** those an admin signs (`salsa target updates sign`),
and, with no admin, the builds that came with this Salsa: `share/salsa-client` beside the `bin`
it runs from, and nowhere else. The keys process reads their names and SHA-256s at its start,
before its sandbox, and signs those alone when the edge asks. So whoever can change that folder
chooses what the fleet runs, as whoever can change the `salsa` beside it does: a service should
run from a folder its user can't write. Nothing is offered while updates are off, the default.

**What each attacker gets:**

| Who | Against a client that has followed | Against one that hasn't yet |
|---|---|---|
| In the middle, with no key | Nothing: the handshake fails before anything is sent. (A certificate a public authority issued them for the server's name would pass, as it would with a browser) | The same. Asking the server for an old certificate gives its public half |
| With a replaced certificate's key | Nothing: the client no longer trusts it | Can pose as the server to that client and take its token, but not name another certificate: it lacks the build key. It ends when the client reaches the real server, or 30 days past that certificate's end |
| With the key of the certificate now served | Poses as the server, as with any TLS server, until it is replaced. It can't move the pin, so replacing the certificate shuts it out | The same |
| With the instance key too | Everything: that is the server | The same |

Two limits of the second row. A signed statement has no date, so a thief who also has the key
of a later certificate, replaced since, can show the statement that named it; that gains them
no longer than that certificate's end and the 30 days. And a client that never linked to the
real server since it enrolled keeps no build key yet, and takes the first it is shown.

After a key leaked, replace the certificate, and enrol again, with a new code, any computer that
may have been reached through it: a new enrolment voids the old token.

**Fails closed.** A client that was off through the whole change is shown a certificate it
doesn't know. It sends nothing, says which it was shown and which it trusts, and says to enrol
again. A pinned certificate past its end has 30 days of grace, so that an operator a little
late loses no fleet, and so that no pin is trusted for ever.

**The authority `salsa cert` makes** (for a server on a home network, with a name) signs five
certificates of 825 days at once, each for a time of its own, about ten years in all, and drops
its key there and then. So a renewal needs no signature, the authority that phones and browsers
were told to trust stays the same, and no key that could sign for another name is ever kept.
What it costs: a thief of the server's files has its certificates to come as well as the one it
serves, for the one name, and nothing revokes them but taking the authority out of the devices.

**Not covered:** in a cluster with no `[tls]`, each node renews its self-signed certificate on
its own, and a client that followed one node's doesn't know another's. Use `[tls]` there.

## 4. Tickets, proof of possession, resume

[`transport.md`](transport.md) §4 and §5 have the detail. In short:

- A browser opens a session with a **ticket**: PASETO v4.public, single use, valid for 60 s or
  less, sent in the connection's first message. The page gets it in the answer to its launch,
  or by a one-time code it redeems with a POST. It is never in a URL.
- The ticket is bound to a key the page made (non-extractable WebCrypto, ECDSA P-256). The page
  **proves possession** by signing the edge's nonce, the ticket's hash, the edge's id and the
  transport. A ticket alone opens nothing.
- **A resume** is a new ticket, so a person's rights are read from the store again, and it must
  prove the key that opened the session.
- **Ticket signing keys** are made by each node, live in its memory for an hour, and are
  never written down. Their public halves are in the store.

## 5. Agents

[`agent-surface.md`](agent-surface.md) §2, §8 and §10 have the detail. The essentials:

- **Who an agent is.**
  - A *hosted MCP client* (Claude Code, an MCP host) signs in through Salsa's own OAuth
    authorization server and acts for the person who consented, with that person's rights
    narrowed to the targets they granted. Consent is per person and per client. Clients
    identify themselves by a metadata document Salsa fetches (through the dialer, with no
    redirects, size and time limits, and the destination policy); there is no dynamic client
    registration. Its tokens are bearer tokens, valid for 10 minutes.
  - A *connector token* is for an MCP connector that can only send a fixed token. A person
    makes one in the app, narrowed to the tools and targets they choose, for 5 minutes to 24
    hours, and can revoke it. Salsa stores only its hash.
  - A *service principal* is a program with its own key and roles. Its tokens are bound to
    that key (DPoP).
- **Policy on every action.** Each call is decided by a Cedar policy: allow, deny, or hold for
  a person. The policy that ships allows an agent's calls and holds, for the person's
  confirmation, acting calls on targets tagged `prod`, typing a secret and messaging a person.
  An administrator replaces it. Every decision is in the audit log with the policy's hash.
- **Two kinds of hold.** `confirm` is answered by the person the agent acts for. `approver` is
  answered by another person with the approver role, never by the one whose agent asked.
  An agent's own client can answer a `confirm` through MCP elicitation, never an `approver`
  hold.
- **A confirmation is bound to the screen.** For a desktop action, the person sees the screen
  around the target of the click. When the action runs, Salsa checks that those pixels are the
  ones approved, and refuses if they changed.
- **Handles** to sessions are bound to the principal that opened them.
- **Secrets.** `type_secret` types a vault secret into a desktop without the agent seeing it:
  the value is typed once and not again until an administrator sets a new one, and its region
  of the screen is greyed in what the agent observes and in playback. `sudo` gets its password
  from the vault through a command line Salsa builds. Neither is offered to a hosted client.
- **A person takes over.** While a person drives, the agent's calls are refused, and at
  hand-back it is told how much was done, not what was typed. It then sees the screen as the
  person left it.
- **The live view inside an MCP host** is view-only, opened by a ticket bound to the frame's
  key, and takes messages only from the frame that embeds it.
- **Stopping.** A kill switch ends an agent's sessions and refuses its calls, on every node,
  and `[limits]` and `[budget]` cap what an agent may do and how fast.

**Prompt injection** is not prevented by any of this. A screen or a file can tell an agent to do
something its person didn't ask. The policy, the holds and the recording bound what it can then
do and show what it did.

## 6. Input integrity

Salsa has no end-to-end authentication of a person's input. Keystrokes travel from the browser
over TLS to the edge, which relays them to the session's adapter. A compromised edge could
inject or alter input in the sessions it serves, as the table in §2 says of it.

## 7. Fail-closed policies

Two settings choose what happens when Salsa can no longer do what it promises. Both are for the
whole server.

| Setting | Values | Effect of `fail_closed` |
|---|---|---|
| `[recording] mode` | `best_effort` (the default) / `fail_closed` | A session's input freezes when its recording hasn't reached the disk for `freeze_after_s` (30 s), and the session ends at twice that, or at the first record lost |
| `[outage] locking` | `lease` (the default) / `fail_closed` | When a node can't read the store's kill log, it can't learn that someone was cut off. Input freezes once what the node knows is `stale_after_s` old (5 minutes), and sessions end at twice that |

Under either value of `locking`, a node that has been without the store for `lease_s` (4 hours)
ends its sessions, and past `stale_after_s` it starts, joins and resumes none
([`reliability-and-scale.md`](reliability-and-scale.md) §2).

## 8. Recordings and evidence

Every session is recorded. [`recordings.md`](../recordings.md) describes the format and how to
verify one.

**What is captured:**
- a terminal: the host's output as the adapter received it, before any filtering;
- a desktop: the display stream as the adapter validated and re-emitted it, not the host's raw
  bytes;
- an agent: each call and its answer, byte for byte, so what the agent was shown before it
  acted can be replayed. The screen a person approved is stored under its SHA-256;
- gaps: where records were skipped or lost, the recording says so.

**Durability:** records are written to the state directory and synced. With `[storage]` (an
S3-compatible bucket), a finished part is uploaded when it reaches 64 MiB, after 5 minutes, or
at the session's end. Under `mode = "fail_closed"` it is uploaded every few seconds, so that
what someone with root on the node could delete is short.

**Integrity:**
- Every 5 s a node computes a Merkle root over its recordings and the audit log's head, and
  the keys process signs it (Ed25519). The anchors are appended to a file on the node.
- An anchor proves something to an outsider only when it has left the node. `[[witness]]`
  sends each anchor to a file elsewhere or to a webhook, and `[storage]` puts them in the
  bucket. With neither, someone with root on the node can rewrite recordings and anchors alike.
- The time in an anchor is the node's own clock.

**Confidentiality:**
- Each recording is encrypted with a key of its own (AES-256-GCM), wrapped by a key the keys
  process holds.
- A video made from a recording for playback is kept unencrypted in the state directory
  (0600), so it needn't be made again.
- With `[storage]`, objects are written under S3 Object Lock in compliance mode, for `[storage]
  retain`. Salsa refuses to upload to a bucket without it.

**Playback:**
- A person plays their own recordings. An auditor or an admin plays anyone's, and an auditor
  gets a desktop's video first. Seeing someone else's recording or live screen asks for a recent passkey (§10).
- Every playback and every export is in the audit log.

**What a person typed** is not recorded unless `[recording] input` is on, and then only for
terminals. Text that isn't echoed within a second, as at a password prompt, is stored as its
length. A `type_secret` region is greyed in playback, in the video and in exports, though the
recorded stream beneath still holds those pixels.

## 9. What is enforceable

Salsa says plainly which of its controls hold against a determined person and which don't.

| Enforced at the node | Not claimed |
|---|---|
| Who may open which target, and what an agent may do there (roles, the Cedar policy, holds) | Stopping a person from photographing a screen or retyping what they see |
| Clipboard direction, formats and size, for each target. A DLP webhook (`[dlp]`) that sees each desktop clipboard transfer, and the names and sizes of a desktop's files, first and refuses on a "no", an error or a timeout | Stopping exfiltration of anything visible |
| File transfer direction, for each target | Recognizing a dangerous command: the policy matches a command as text |
| Only the RDP channels Salsa implements are attached; a host's other virtual channels are dropped | |
| What a terminal's escape sequences may do in the browser: clipboard writes refused by default, links limited to `http` and `https`, inline files and graphics refused ([`terminal.md`](terminal.md) §2) | |
| Which addresses a target may be (the destination policy, §2) | |
| The kill switch, and the fail-closed settings of §7 | |

## 10. Web and admin plane, keys

**One origin.** The app, the API, the viewer, playback and the OAuth server are served from the
one public URL. Salsa doesn't split them across sites.

**Requests:** (a file address's are [below](#a-file-address))
- Cookies are `__Host-` prefixed and `HttpOnly`. The session's is `SameSite=Strict`; the
  short-lived ones of a sign-in under way are `Lax`, since the identity provider's redirect
  back is a cross-site navigation. (On `http://localhost`, where browsers don't reliably keep
  `Secure` or `__Host-` cookies, they have plain names.)
- A request that changes something with a cookie must carry `Sec-Fetch-Site: same-origin`. A
  missing header is treated as cross-site. A request with an `Authorization` header (a program,
  not a browser) is exempt, and a WebSocket upgrade must name the right `Origin`.

**Content security,** on every response:

```
default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self';
img-src 'self' data: blob:; connect-src 'self'; worker-src 'self'; object-src 'none';
base-uri 'none'; form-action 'self'; frame-ancestors 'none';
require-trusted-types-for 'script'; trusted-types salsa
```

- `'wasm-unsafe-eval'` is for the terminal's and the codecs' WebAssembly. Nothing else is
  relaxed.
- Trusted Types close the DOM's script sinks. The one policy vouches for a worker's URL.
- `frame-ancestors 'none'` everywhere but the pages made to be framed, which name the origins
  `[embed]` lists.
- Cross-origin isolation (`COOP: same-origin`, `COEP: require-corp`) is sent too. The page
  uses it for memory shared with its worker and works without it.
- Text that comes from a target (a prompt, a clipboard's HTML, a name) is drawn as text or
  rebuilt from an allowlist.

**Signing in:** an identity provider (OIDC), or a passkey with user verification. Salsa keeps no
passwords.

**Kinds of admin.** A role can make someone an *admin* (everything), a *sysadmin* (targets,
secrets, policy, people; no more of the recordings, the audit log or other people's sessions
than anyone has), an *auditor* (reads recordings, the audit log and live sessions; changes
nothing) or an *approver* (decides what the policy holds for one). Only an admin gives or takes
away these roles. Separating the duties is the operator's choice: one admin can hold them all.

**Confirm it's you.** A person's change to the policy, the vault's secrets, or who holds which
role needs a passkey used within the last 10 minutes, and so does seeing someone else's
recording or live screen. A sign-in at the identity provider never counts. `[admin] step_up =
false` turns it off, and a service principal, which has no passkey, is not asked.

**Every admin change** is in the audit log, which is hash-chained and anchored (§8, §12).

**Keys:**

| Key | Where | Life |
|---|---|---|
| Instance key (seals what nodes share; the client build key is derived from it) | `keys/`, the keys process | The instance's |
| SSH user CA | `keys/`, the keys process | The instance's. There is no rotation command: replacing it means giving every host the new public key |
| Vault | `keys/vault/`, the keys process | Until an administrator changes a secret |
| Recordings' wrapping key | `keys/`, the keys process | The instance's |
| Anchor key, node key | `keys/`, the keys process | The node's |
| Ticket and access-token signing keys | The edge's memory | An hour |
| TLS certificate | `[tls]`'s files, ACME, or Salsa's own self-signed (397 days, renewed in its last 30) | |
| WebTransport certificate | The edge's memory | 13 days, replaced after 7 |

All of `keys/` is files on the node's disk. Protect the state directory and its backups as you
would a private key.

### A file address

A VNC computer with neither SSH nor the Salsa client can still move files: the person makes an
address, `https://SALSA/f/CODE`, and opens it in the remote computer's own browser, or with curl
there. Nobody is signed in on that computer, so **the code is the whole right**: whoever has it
takes the files the person offers and can send files to the person. It gives nothing else: no app, no
API, no name of the person or the target, and no list of what was there before.

**What bounds the code:**
- **Guessing.** A code is 10 characters of 32, 50 random bits, short enough to type. An address (IPv6:
  its /64) gets 20 wrong codes, then one every 3 s; a node takes 200 at once, then 20 a second, from
  everyone together. Ten nodes guessed at without pause, with a thousand codes live, hit one every 178
  years on average. An address in `[pre_auth] uncapped`, a proxy's, has only the node's limit. While
  guesses use that up, a new address can't be opened (429); one that is held goes on.
- **One holder.** Whoever opens the address first holds it: a browser by a cookie (`HttpOnly`,
  `SameSite=Strict`, good below that address alone), a command by its network address. Everyone else is
  refused from then on. The person is shown which network address opened it, and is told when another
  tries. So a page loaded twice, or a download that goes on, works, and a link preview (`HEAD`, a
  prefetch) uses nothing up.
- **A short life.** 15 minutes to be opened, then until 30 minutes unused. It ends with the session,
  with the next address, when the person closes it, and when the node's edge restarts, and what is
  moving ends with it.
- **The directions** of the target's `files` setting, and the person's right to the target, are read
  again at each request. `[files] links = false` turns addresses off.
- **Traces.** The store has the code's SHA-256. Salsa's logs, the audit log and error texts never have
  the code or its path, and `Referrer-Policy` keeps it from other sites. The audit log has
  `file.link_made`, `file.link_opened` with the network address, and each file as
  `file.transferred`, `way` `link`. A proxy before Salsa logs paths if it is set to: a code
  in there is over 15 minutes after it was made, or held by who opened it.
- **The page** is HTML with one small script and one style, allowed by their hashes, and loads nothing
  else. Names of files are shown as text, without control and direction characters, and are never part
  of a command it suggests. Every wrong, ended or closed code has the same answer.
- **Cost.** At most 10,000 addresses live, and for each: 64 requests at once, 8 reads, 20 sends on their
  way back with 1 MiB of each held until the person takes it, and after 20 sends one more a second.
  Six of the requests may bring a body, of which up to 6 MiB each is held unread; the next is refused
  (503, try again in 5 seconds) with its body dropped, and so is the body of any other request. So a holder
  costs the edge some 42 MiB in bodies: 120 uploads at once that nobody took raised it by that much.
- **A page an embedder made,** with a file grant, can't make an address: it was lent one session's files, not
  a way in for another computer.

**What a hostile remote computer can do.** It sees all that is offered to it: that is the point, as with
any file put there. It can send files with any name and content: names are made safe, nothing is
saved that the person didn't take, and nothing tells the person what is in a file. It can keep
sends waiting until the limits above, which stops only its own address.

**What someone who sees the code can do** (over a shoulder, on a shared desktop, as a viewer of the session):
- *Before it is opened:* open it first. They then get what is offered, and can send a file in the remote
  computer's name. The person sees an address opened from somewhere else, and their own browser on
  the remote is told that it is open elsewhere. Close it, and make another.
- *After:* nothing from another computer. Someone else **on the same remote computer** can read the
  browser's cookie if they are its administrator or the same account. For a command, the
  holder is a network address: anyone behind the same NAT, or the same proxy before Salsa, who has
  the code gets in too.
- *Later,* from a recording of the session: nothing, since it is over.

**Not defended:** with a self-signed certificate, the remote's browser warns and curl needs `-k`. Whoever
is between the two can then read the files and the code, unless the person compares the certificate's
SHA-256, which the app shows beside the address. Use a certificate the remote trusts.

## 11. Responding to a compromise

What an operator has when something is wrong:

- **Stop an agent, or everything.** The kill switch ends an agent's sessions and refuses its
  calls, on every node. Ending a live session, turning a person off and removing a grant take
  effect within a second on the node that holds the session.
- **Tripwires.** A sandboxed process that makes a system call its profile forbids is killed by
  seccomp. They are always armed.
- **Evidence.** The session's recording up to that moment, the audit log, and the anchors that
  left the node.
- **Rotate.** A new secret in the vault takes effect at the next session. SSH certificates in
  flight expire within the hour. A new TLS certificate is followed by Salsa clients as above.
- **Update.** A node runs one build. Restarting it on a fixed build ends the sessions that
  don't survive a restart ([`reliability-and-scale.md`](reliability-and-scale.md) §1).

There are no core dumps to examine: they are off for every Salsa process.

## 12. Visibility, audit, supply chain, cryptography

**Visibility:**
- When someone watches a session, the person in it is told, and the session lists who watches.
- An admin watching unseen is off by default (`[admin] unlisted_watch`), and has its own audit
  event when on.

**Audit:**
- One audit log for the instance, hash-chained: each entry carries the hash of the one before.
  Its head is in every node's anchors.
- A failed append is logged and doesn't stop the session.
- `[siem]` exports every entry, as OCSF, over TLS syslog (RFC 5425) or OTLP.
- A session can be matched on the target's side: the SSH certificate's `key_id`, and for RDP
  the client name Salsa sends, which is the start of the session's id.

**Supply chain:**
- `cargo deny` checks every dependency against the RustSec advisories and the licence and
  source rules in `deny.toml`, in CI and daily.
- npm packages are installed with `ignore-scripts`.
- Release files and container images carry Sigstore build provenance and an SBOM.
- Salsa's own crates forbid `unsafe`. The bindings to C code (the AV1 encoder, NVIDIA's
  encoder) are vendored crates of their own.
- Fuzz targets exist for four parsers of untrusted bytes: SWP, the terminal's VT stream, RFB
  and RDP graphics. They run briefly in the checks, not continuously.

**Cryptography:** TLS and QUIC use rustls with *ring*. SSH is russh, with *ring* and the
RustCrypto crates. CredSSP and Kerberos are sspi-rs, with the RustCrypto crates. None of it is
FIPS 140 validated.

## 13. Designed, not built

None of the following is in the code, and nothing above depends on it.

- **Keys in a KMS or an HSM,** M-of-N control of them, a key ceremony, CA rotation, and an
  encrypted vault. External vaults (HashiCorp Vault, OpenBao, CyberArk), LAPS, and rotating a
  credential after a session.
- **Tenants:** per-tenant keys, CAs, policies or retention. A Salsa instance is one tenant.
- **A `strict` session class** in which a browser receives only video Salsa encoded, with
  transcoded audio and a text-only clipboard. (A target's clipboard can be set to text only.)
- **End-to-end authentication of input** (§6).
- **Separate sites** for the viewer and the admin plane.
- **Mutual TLS,** for API clients or between nodes, and device-bound session credentials.
- **Remote Credential Guard** for RDP, `source-address` in SSH certificates, and private keys
  in the vault.
- **A passkey at each privileged launch** or on an approver's decision. Four-eyes review of
  policy changes. Break-glass access when the identity provider is down.
- **Fail-closed settings for one role or one target** (§7's are for the server).
- **A trusted timestamp (RFC 3161)** or a second signer on anchors.
- **Erasing a recording by destroying its key,** legal hold, and expiry of recordings. `retain`
  sets the bucket's lock and nothing prunes.
- **Watermarks,** visible or forensic.
- **Limits on typing speed** as a brake on retyping data where the clipboard is closed.
- **Finding or ending sessions by the build that serves them,** and encrypted core dumps for
  forensics.
- **Printing,** and so any policy for it.
- **`cargo vet`,** continuous fuzzing, fuzz targets for the SSH, clipboard, audio and CredSSP
  parsers, and FIPS-validated cryptography.

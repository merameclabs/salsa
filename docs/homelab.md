# Salsa in a homelab

How to run Salsa on a home or lab network, on one host name, and what that costs in isolation.
`just dev-lan` runs this setup on a development machine, with a test CA and a test identity provider.

## Single-domain mode

Salsa's control plane runs inside the edge, so one origin, such as
`https://salsa.home.example:8443`, serves everything:

- the web client and its terminal sessions (SWP, at `/swp`);
- the API (`/api/…`), recordings and their player included;
- signing in, through your OIDC identity provider (`/auth/oidc/…`) or with a passkey
  (`/auth/passkey/…`).

The design (`docs/design/security.md` §10) wants the viewer on one site and admin and control on
another, with WebAuthn on control's own origin. Single-domain mode puts them together. It is
allowed for homelabs, with the reduced isolation below. Separate sites come later (Phase 2).

## What it gives up

- **Injected script would act as you.** If script ever ran in the page (a bug in the client or a
  dependency), it would share the origin with sign-in and the API, so it could do whatever you
  can. With separate sites it would be confined to the viewer.
- **Cookies follow the host name, not the port.** The session cookie, `__Host-salsa_session`, is
  scoped to the host name alone. Any other HTTPS service on the same host name, on any port, gets
  Salsa's cookies. Give Salsa a host name of its own, such as `salsa.home.example`, and nothing
  else.
- **Recordings play on the same origin.** The design plays recordings on a site of their own,
  apart from admin and control. Here the player is a page of the one origin: it plays a
  recording's raw output in the browser's terminal emulator, which takes no input and opens no
  link, but a flaw in that emulator would be exposed to output a recorded program chose. Desktop
  playback decodes recorded target bytes in the page's workers, the WASM codecs and
  WebCodecs, as a live passthrough session does: a flaw there would be exposed to pixels a recorded
  host chose.
- **Passkeys are bound to the host name.** They are registered to `--public-url`'s host (the
  relying party ID). Change that host and every passkey stops working: users sign in through the
  identity provider and add new ones, and a local account with a link that `salsa user link EMAIL
  --public-url URL` prints on the server's computer.

What still holds:

- the Content-Security-Policy and Trusted Types, which keep injected script out of the page;
- the `Sec-Fetch-Site` and `Origin` checks, which refuse cross-site requests to the API and
  sign-in, and cross-origin WebSockets. One WebSocket takes any `Origin` by design: `/swp/live`,
  for live views in MCP hosts (below), whose only credential is a view-only ticket, good once,
  bound to a key the view makes;
- `SameSite=Strict` on the session cookie;
- `frame-ancestors 'none'`, so no other site can frame Salsa (but its iframe page, `/embed/frame`,
  which the origins `[embed]` lists may frame: below);
- one adapter process per session, sandboxed, which alone holds the session's key, and logs in
  with a short-lived certificate for one principal;
- the dialer's destination rules (below).

## Setting it up

Salsa's container image, `merameclabs/salsa`, is the recommended way to run it; the release
binary, installed as a service, is the way without containers, and a build from source the way to
change Salsa ([Running Salsa](guides/operator.md) walks through each, in that order). Either way the
`salsa` binary is all there is: it carries its web client (`salsa version` says `web client: built
in`), so there are no web files to copy or serve. The steps below are what each needs set up,
shown with `salsa serve`'s flags; the container takes the same settings, from its environment
(`SALSA_ACME`) or a mounted config and certificate ([For
others](guides/operator.md#for-others-a-name-and-a-certificate)).

1. **A DNS name for the box,** such as `salsa.home.example`, in your local DNS or each client's
   `/etc/hosts`. The public URL must name a host, not an IP address.
2. **A certificate for that name.** Salsa gets one from Let's Encrypt, and renews it while it
   serves, when the name is in public DNS and its port 443 reaches Salsa:

   ```sh
   salsa serve --listen 0.0.0.0:443 --public-url https://salsa.example.com --acme letsencrypt \
     --acme-email you@example.com --config salsa.toml
   ```

   Let's Encrypt checks the name on its port 443 with the `tls-alpn-01` challenge, which Salsa
   answers on its own listener (port 80 needn't be open): `--listen` on 443, or 443 forwarded to
   Salsa's port. `--acme` takes `letsencrypt`, `letsencrypt-staging` (certificates no browser
   trusts, for trying the setup) or another ACME directory's https URL, with `--acme-ca-file` for
   a private one's own CA. The keys and the certificate are in `acme/` in the state directory, and
   the log says when each certificate comes, when it will be renewed (once a third of its life is
   left), and, when an order fails, why and what to change ([For
   others](guides/operator.md#for-others-a-name-and-a-certificate)). A node of a cluster refuses
   `--acme`.

   **Or a certificate from your own CA,** or one another ACME client renews, in `[tls]`:

   ```toml
   [tls]
   cert_file = "salsa.crt"   # PEM: the certificate first, then any intermediates
   key_file = "salsa.key"    # PEM: its private key (PKCS#8, PKCS#1 or SEC1)
   ```

   Relative paths are relative to the config file. The key file must have mode 0600 (no group or
   other permission bits), the key must be the certificate's, and the certificate must cover
   `--public-url`'s host; Salsa refuses to start otherwise, naming the key and the file. Expiry
   and the chain are your browsers' to judge. A renewed certificate takes effect at the next
   restart; enrolled Salsa clients [follow
   it](guides/operator.md#when-salsas-certificate-is-replaced). `--acme` and `[tls]` together are refused.
3. **The identity provider:** register Salsa as an OIDC client whose redirect URI is
   `https://salsa.home.example:8443/auth/oidc/callback`, and put it in `[oidc]` (`issuer`,
   `client_id`, `client_secret_file`, and `ca_file` if your provider's certificate comes from
   your own CA). Salsa asks for the scopes `openid email profile`. If the provider's client
   allows fewer (Amazon Cognito's, for one), list the ones it allows: `scopes = ["openid",
   "email"]`, `openid` among them. The ID token must say `email_verified: true`.
4. **Serve on the network:**

   ```sh
   salsa serve --listen 0.0.0.0:8443 --public-url https://salsa.home.example:8443 --config salsa.toml
   ```

   `--listen` takes any address (`0.0.0.0` or `[::]` for every interface). Browsers must use the
   public URL: a request naming the box's address instead gets 421, which says where Salsa
   answers. `--dev` never listens beyond loopback. Behind a port forward, the public URL names
   the outside port: `--listen 0.0.0.0:8443 --public-url https://NAME`, with 443 forwarded to
   8443, works.

   **On Ubuntu 24.04 and later,** AppArmor keeps unprivileged processes from using user
   namespaces, which Salsa's keys process and each session's adapter sandbox themselves in: the
   release binary needs an AppArmor profile that allows them for it alone, or it doesn't start
   ([The release binary](guides/operator.md#the-release-binary) has the profile). The container
   needs none: its seccomp profile does that part ([The full
   sandbox](guides/operator.md#the-full-sandbox)).
5. **Targets and people:** `salsa target add NAME --host HOST --port 22 --user USER
   (--host-key SHA256:… | --host-ca FILE) --role ROLE` adds a target, and
   `salsa user grant EMAIL ROLE` lets whoever signs in with that verified email use the targets
   with that role. Salsa keeps no key for a target: every session logs in with an SSH
   certificate made for it (see [Targets and certificates](#targets-and-certificates)), so
   each host trusts Salsa's user CA once.
6. **Targets on the gateway's own host:** the dialer refuses loopback targets (`127.0.0.1`,
   `::1`) unless the config says

   ```toml
   [dialer]
   allow_loopback = true
   ```

   That opens every service listening on the host's loopback interface to anyone who may add a
   target, Salsa's own port excepted. Prefer the host's LAN address for such targets.
7. **Agents:** coding agents and scripts use the agent API (`/api/v1` and `/mcp`) as a service
   principal, with a key of their own and the targets of their roles. On the agent's machine,
   `salsa principal keygen ci.pem >ci.jwk` makes a P-256 key (mode 0600) and prints its public
   JWK; on the gateway, `salsa principal add ci --jwk ci.jwk --role ROLE` registers it
   (`salsa principal list`, `grant`, `revoke` and `remove` manage them), and `salsa principal check ci
   --target NAME` says what it still needs to work there. The agent's machine then needs an agent
   file, whose `url` is the public URL:

   ```json
   {"url": "https://salsa.home.example:8443", "principal": "ci", "key_file": "ci.pem", "ca_file": "ca.pem"}
   ```

   `key_file` and `ca_file` are relative to the agent file; `ca_file` holds the certificates to
   trust (your CA's), or is null for the web PKI's. An admin can do all of this in the app instead:
   Agents, then **Add a service principal**, makes the key in the browser (only its public half
   reaches the server) and offers the key and the agent file to save; run `chmod 600` on the key.
   The same page changes a principal's roles, kills it, lifts its kill and removes it. `salsa exec`, `salsa job`, `salsa fs` and
   `salsa mcp` take it with `--agent-file`, or from `$SALSA_AGENT_FILE`. Each run gets a
   10-minute access token from `POST /oauth/token` (a `private_key_jwt` assertion and a DPoP
   proof) and signs a fresh DPoP proof for every request, so a token copied off the machine is
   useless without the key. Removing the principal refuses its tokens from their next request.

   **Runs and jobs.** A session belongs to its principal and to the **run** that opened it. Over
   MCP a run is named by `run_id`: `RUN/LANE` puts the call in run RUN and lane LANE, while no
   `run_id`, or one without `/`, is the unnamed run, where every `/api/v1` call is too. A handle
   answers only calls of its own run (another run gets `session_expired`), and `open_key` names
   a session only within its run. Subagents that share a run's handle each take a `RUN/LANE` of
   their own, and their acting calls run side by side. A run's name isn't a secret, and Salsa
   can't check it: it keeps one agent's runs apart, so pick an unguessable RUN, such as a UUID.
   A **job** belongs to the principal, run and target of the session that started it, recorded
   in `salsa.db` when it starts: only that principal's sessions on that target, in that run,
   reach it, after a restart too; anyone else gets `not_found`, as for a job the target doesn't
   have. That binding is Salsa's API's: principals that log in as the same target account can
   still reach each other's spool with commands of their own, so give agents accounts of their
   own where that matters.
8. **A firewall** that admits only Salsa's port from the network.
9. **Without `[tls]`,** Salsa serves its self-signed certificate (for `localhost`, `127.0.0.1`
   and `::1`), which browsers on other machines won't trust, and logs a warning at startup:
   `serving beyond loopback with the self-signed certificate`. Use it for a first test only. It
   is kept in `tls/` and is valid 397 days, for TLS server authentication (`serverAuth`), as
   Apple's platforms require. A start within 30 days of its end, or after it, makes a new one
   in its place and logs `renewed the self-signed certificate` (a certificate made before this
   rule, valid until 4096, is replaced at the next start too). Whatever trusted the old one, a
   browser's exception, an OS trust store or `NODE_EXTRA_CA_CERTS`, must be told to trust the
   new one. A server that runs into those 30 days renews it while it serves, within the hour,
   and logs `renewed the self-signed certificate while serving`: new connections get the new one
   with no restart. Admin → Operations shows its SHA-256 and end.

## WebTransport

The page reaches Salsa over **WebTransport** (HTTP/3, on QUIC) where it can, and over **WSS**
(a WebSocket, on TCP) otherwise. A session's details (its toolbar's **Details**) show which:
`Transport: WebTransport` or `Transport: WSS`. Over WebTransport a desktop's picture travels on a stream of its own, so a lost
packet of video doesn't hold up the cursor, the keys or a terminal beside it.

- **How it chooses.** Every connection starts WebTransport first, and WSS a quarter of a second
  later if WebTransport isn't connected by then. The first to connect carries the session.
  Nothing is remembered from one connection to the next, and nothing switches in the middle of
  one.
- **The port is UDP, the same number as HTTPS.** `salsa serve --listen 0.0.0.0:8443` listens on
  TCP 8443 and on UDP 8443. Open UDP in the firewall wherever you open TCP, and forward it
  wherever TCP is forwarded.
  - A front end that passes only TCP (most reverse proxies and tunnels) leaves the page on WSS,
    a quarter of a second later each time it connects. `salsa serve --webtransport off` saves
    that: Salsa binds no UDP socket, and the page uses WSS at once.
  - Where UDP is dropped, the browser's console also shows `Failed to establish a connection to
    https://HOST:PORT/swp` about four seconds after each connection. It is the WebTransport
    attempt the page gave up on: the page closed it when WSS connected, and Chromium still
    reports its handshake's timeout. It is harmless, and `--webtransport off` ends it.
  - If the UDP port is taken when Salsa starts, it serves without WebTransport and warns:
    `WebTransport is off: UDP ADDR can't be bound`.
- **The certificate is Salsa's own, and there is nothing to configure.** QUIC serves a
  certificate the edge makes for itself in memory: valid for 14 days at most, replaced every 7,
  and never written to disk. The page pins it by its hash, which it gets with its ticket over
  HTTPS, so it works the same with the self-signed certificate, a private CA's and a public one.
  `[tls]` isn't used for it: that certificate is for HTTPS and WSS.
- **Forcing one.** `https://HOST:PORT/app/?transport=wss` keeps the app on WSS, and
  `?transport=webtransport` on WebTransport, where it fails rather than fall back (the root,
  `/?transport=wss`, carries it to the app). The app reads it once, when it loads, for every
  session it opens until the next load. They are for
  diagnosis: with the second, a page that can't open a session tells you UDP isn't getting
  through.
- **Browsers.** Chrome and Edge, Firefox, and Safari from 26.4 have WebTransport. A browser
  without it uses WSS, as does one whose network drops UDP.
- **A name that resolves first to an address Salsa doesn't listen on** ends on WSS: `localhost`
  where Salsa listens on 127.0.0.1 only and the machine resolves it to `::1` first, say. Browsers
  try the next address for TCP, and not for WebTransport. Use the address, or listen on both.
- **Trying it.** `SALSA_DEV_WEBTRANSPORT=off just dev-ssh` serves WSS alone.
  `SALSA_DEV_WEBTRANSPORT=blackhole just dev-ssh` binds the UDP socket and never reads it, as
  behind a firewall that drops UDP: the session's details end on `Transport: WSS` a quarter of a
  second later.
  (`--webtransport blackhole` needs `--dev`.)

## Targets and certificates

Every session logs in with a certificate of its own. The session's adapter makes an Ed25519 key
that never leaves its memory, and the keys process (`salsa keys`), the only process that holds
Salsa's SSH user CA, certifies it:

- for one principal, `TARGET/USER`: the target's name in the inventory and its SSH user, so a
  certificate for one host is refused on another;
- with the key ID `user:ID/s:SESSION` (a person's terminal session) or `agent:ID/s:SESSION` (an
  agent's), which the host's sshd logs, so a login on the host names who opened it;
- with `permit-pty` for terminal sessions, no extension for agent sessions, and never port, agent
  or X11 forwarding or `permit-user-rc`;
- valid for at most an hour, `[ssh] cert_ttl_s` (6–3600 seconds, default 3600), from a minute
  before it is signed, for hosts whose clocks run a little behind. The session renews it at a
  third of its life. A connection authenticates once, so a renewal never touches a live session.

```toml
[ssh]
cert_ttl_s = 3600   # a shorter lifetime narrows how long a stolen certificate is useful
```

**On each host,** once:

1. Trust Salsa's user CA. `salsa ca show` prints it (on the gateway, as the user that runs
   `salsa serve`, or with `--state-dir`), and so does an ssh target's form in the app, under
   **User**, beside the target's principal and these two lines; put that line in a file and name
   it in `sshd_config`:

   ```
   TrustedUserCAKeys /etc/ssh/salsa_user_ca.pub
   AuthorizedPrincipalsFile /etc/ssh/principals/%u
   ```

2. List the principals that may log in as each account. `salsa target list` shows each target's
   principal (the `PRINCIPAL` column, or `principal` in `--json`): put it on a line of that
   account's file, such as `/etc/ssh/principals/alice` holding `db01/alice`. sshd reads both
   files at each login, so no restart is needed. A certificate whose principal isn't listed is
   refused, and sshd logs `Certificate does not contain an authorized principal`.
3. Reload sshd once, for the two `sshd_config` lines.

**Host trust.** Salsa never trusts a host key on first use. Each target trusts either:

- **a pin,** `--host-key SHA256:…`, as `ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub` prints
  it on the host. A changed host key blocks the target (`host_key_mismatch`) until you update the
  pin with `salsa target add … --replace`. In the web application, the target form's **Fetch the
  key from the host** (under the pin) asks the server for the key the form's host and port
  present, and shows its type and fingerprint; **Pin this key** puts it in the field. Compare it
  with `ssh-keygen -lf` on the host's console before you pin it: the fetch is how the host answers
  from where Salsa is, which is what a pin is to check. It goes through the dialer, under the
  destination policy, as a session does, stops at the key exchange, and is audited as
  `target.fetched` (`admin_host_fetch` in the API);
- **a host CA,** `--host-ca FILE`, the CA's public key (Ed25519 or ECDSA; `-` reads stdin). The
  host must present a host certificate that CA signed, whose principals include the target's
  `--host` exactly as the inventory has it (an address or a name, compared without regard to
  case), valid now, with no critical option: `ssh-keygen -s host_ca -h -I db01 -n db01.lan
  /etc/ssh/ssh_host_ed25519_key.pub`, and `HostCertificate
  /etc/ssh/ssh_host_ed25519_key-cert.pub` in `sshd_config`. When you rebuild the host, sign its
  new key and Salsa needs no change.

**The CA's key** is a file, `<state>/keys/ssh-user-ca` (mode 0600, in a 0700 directory), beside
its public half `ssh-user-ca.pub`. `salsa serve` makes it at its first start if `salsa ca show`
hasn't. Back it up with the state directory, and keep it 0600: Salsa refuses a key that others
may read. Whoever has it can log in to every host that trusts it, as every listed principal.
Losing it means trusting a new CA on every host.

**Upgrading from static keys.** Targets added before certificates keep their host-key pins and
lose their key files: Salsa no longer reads `private_key_file` or `--key`, and refuses them. Until
a host trusts the CA and lists the target's principal, its sessions fail with `auth_failed`. Once
it does, the old key's line in `authorized_keys` can go.

## Passwords, one-time codes and sudo

Certificates are the default. Some accounts also need a password, a one-time code, or a sudo
password, and Salsa keeps those in its **vault**.

**The vault.** `salsa secret` manages it, on the gateway, as the user that runs `salsa serve` (or
with `--state-dir`). A value is read from stdin and never printed:

```
salsa secret set db01-pass --target db01                  # typed with echo off
printf '%s\n' "$PASS" | salsa secret set db01-pass --target db01 --replace
salsa secret list                                         # names, targets, when; no values
salsa secret remove db01-pass
```

- A secret is **bound** to the targets it may be sent to (`--target`, repeatable): a session gets
  only the secrets of its own target. Bind a secret before or after its target exists. Removing
  a target unbinds its secrets (`salsa target remove`, or Delete in Connections), so that a new
  target of its name, perhaps another host, gets none of them: a secret bound to it alone is
  deleted, and one bound to other targets too stays bound to those.
- Values are 8–1024 bytes of UTF-8, with no NUL, CR or LF. A secret bound only to vnc and rdp
  targets that exist already may be shorter, from 1 byte: a desktop's account password (a Mac's
  can be a few characters), which nothing masks. Add the target first, then its secret. In the
  app's target form, New secret does that for you: a value under 8 bytes for a vnc or rdp target
  that isn't saved yet (or was another kind) saves the target as the form is, then the secret.
  It doesn't save the target when it can tell the secret would be refused (its name is taken, or
  another target it is sent to isn't a vnc or rdp target), and the saved target names the secret.
- Why 8: an agent's session on an ssh target masks every secret bound to the target in its jobs'
  output, and a shorter value would mask common text and could be guessed from what comes back
  masked. A session (or a sudo job) on a target that has a shorter secret bound to it anyway (its
  target became an ssh target since, say) is refused with `auth_failed`, naming the secret.
- A change reaches the next session, and the next sudo job, with no restart.
- The vault is `<state>/keys/vault/`, one file per secret, mode 0600, inside the 0700 `keys/`
  beside the CA's key. Only the keys process reads it. **Back up `keys/`** with the state
  directory, and keep it private: `salsa serve` refuses to start, and sessions fail with
  `internal`, while a vault file is readable by others (`chmod 600` it). The files aren't
  encrypted at rest yet: an external vault (OpenBao, CyberArk) replaces them in a later stage.
- The dev secret file of earlier versions (`[secrets] dev_file`) is gone: `salsa serve` refuses
  `[secrets]`. Move each secret into the vault with `salsa secret set`.

**A target's password.** `salsa target add db01 … --password-ref db01-pass` names the vault
secret that holds the account's password (`password_ref = "db01-pass"` in `--dev`'s `[[target]]`
tables). Sessions offer the certificate first, then the password when the host asks for one, as
for an account whose host has `PasswordAuthentication yes` or `AuthenticationMethods
publickey,password`. Terminal and agent sessions both use it: a target's account is the target's,
not a person's. A `--password-ref` with no secret bound to the target fails with `auth_failed`
before Salsa connects.

**Targets that ask for codes.** A host that asks questions while a session logs in, such as a
one-time code after the certificate (`AuthenticationMethods publickey,keyboard-interactive` with a
PAM module such as `pam_google_authenticator`), shows them in a dialog in the browser: the host's
text as text, masked where the host says so. The answers go to the host and are never logged.

```toml
[ssh]
prompt_timeout_s = 60   # how long a prompt waits for its answer, 5–600 seconds
```

An unanswered prompt fails the session with `auth_timeout`, and a wrong answer with
`auth_failed`: open it again to retry. **Agents can't answer prompts:** an agent session on such a
target fails with `auth_failed`, naming keyboard-interactive. Give agents their own account, one
that logs in with the certificate (and a vaulted password if it needs one).

**Sudo.** `salsa exec --sudo` runs a command as root through the target's sudo (`--sudo-path`,
`/usr/bin/sudo` by default) with `sudo -n`, which suits scoped NOPASSWD rules best. Where sudo
needs a password, put it in the vault, bound to the target, and name it:

```
printf '%s\n' "$SUDO_PASS" | salsa secret set db01-sudo --target db01
salsa exec --sudo --sudo-secret-ref db01-sudo db01 -- systemctl restart nginx
```

The secret is read when the job starts, written to sudo only after its exact prompt appears, and
masked in the job's output. A name that isn't bound to the target is `not_found`.

## VNC desktops

Salsa opens graphical desktops over VNC as it opens terminals: click a `vnc` target, and its desktop
is in the page, with the mouse and the keyboard. Salsa's own RFB client speaks to the VNC server
from the session's adapter, in its sandbox, and the gateway reaches it through its dialer, as for
SSH.

**Adding one.** On the gateway:

```sh
salsa target add desk1 --kind vnc --host 10.0.0.5 --port 5900 --password-ref desk1-vnc --role ops
printf '%s\n' "$VNC_PASS" | salsa secret set desk1-vnc --target desk1
```

A `vnc` target takes `--host`, `--port`, `--user`, `--password-ref`, `--cert-sha256`, `--role` and
`--tag`; the SSH flags (`--host-key`, `--host-ca`, `--max-sessions`, `--sudo-path`, `--osc52`,
`--osc8-scheme`) are refused. In `--dev`'s config:

```toml
[[target]]
name = "desk1"
kind = "vnc"                       # "ssh", "vnc" or "rdp"
host = "10.0.0.5"
port = 5900
password_ref = "desk1-vnc"         # optional: the vault secret for VNC authentication
# cert_sha256 = "…"                # optional: the server's certificate, for VeNCrypt (below)
# cert_ca = '''-----BEGIN CERTIFICATE-----
# …'''                             # or, not both: the CA that signed it, in PEM, or "webpki"
tags = ["lab"]                     # optional, as for ssh targets
```

**A Mac** (macOS Screen Sharing) logs in with a macOS account, over Apple Remote Desktop
authentication: give the target that account's name (its short name, or its full name) with
`--user`, 1 to 63 bytes, and its password as the vault secret. Turn on Screen Sharing in System
Settings → General → Sharing. A `user` needs a `password_ref`.

```sh
salsa target add mac1 --kind vnc --host 10.0.0.7 --port 5900 --user alice --password-ref mac1-pw
printf '%s\n' "$MAC_PASS" | salsa secret set mac1-pw --target mac1
```

**Its password** is a vault secret, bound to the target, like any other. VNC authentication uses
only its first 8 bytes. A target without `password_ref` connects only to a server that asks for
none; one whose server asks for a password fails with `auth_failed`. A target with a `user` uses
Apple Remote Desktop authentication when the server offers it (a Mac does), and VNC authentication
otherwise; Apple's takes the account's password as it is, from 1 to 63 bytes (macOS lets an
account's password be shorter than 8).

**Over TLS (VeNCrypt).** A VNC server with a certificate of its own can speak VeNCrypt's X.509
sub-types: X509None, X509Vnc (VNC authentication inside TLS) and X509Plain (a user and a
password inside TLS). Give the target the SHA-256 of the server's certificate with
`--cert-sha256` (`cert_sha256` in the config), as an rdp target's: Salsa then connects only over
VeNCrypt, and only once the certificate matches; it never falls back to a type without TLS. With a
`user` and a `password_ref`, it takes X509Plain where the server offers it, else X509Vnc. To learn
the pin, open the target once without one, as an admin: the failure, `certificate_mismatch`,
names the SHA-256 of the certificate the server presented (in the page, and in the gateway's log
and an agent's `session_open` too); check it against the server's own
(`openssl x509 -in CERT.pem -outform der | sha256sum`) and pin it. For TigerVNC:

```sh
Xvnc :1 -SecurityTypes X509Vnc -X509Cert /etc/vnc/cert.pem -X509Key /etc/vnc/key.pem -PasswordFile ~/.vnc/passwd
salsa target add desk2 --kind vnc --host 10.0.0.8 --port 5901 --password-ref desk2-vnc \
  --cert-sha256 "$(openssl x509 -in /etc/vnc/cert.pem -outform der | sha256sum | cut -d' ' -f1)"
```

**By a CA, rather than a pin.** Where your VNC servers' certificates come from a CA of your own,
name the CA once instead of pinning each server and pinning it again at every renewal: give the
target the CA's certificate with `--cert-ca FILE` (`-` reads it from stdin; `cert_ca` in the
config and the admin API, its PEM; "Certificate CA" in the connection's form), in place of
`--cert-sha256`. A target has one or the other. The server's certificate must chain to that CA
and carry the target's `--host` as a DNS name (or, for an address, as an IP address) in its
subject alternative names, and be in its dates; Salsa checks it as browsers check a web
server's, with rustls's WebPKI verifier. `--cert-ca webpki` trusts the web PKI's public CAs
instead, for a server whose certificate one of them signed. Anything else is refused as
`certificate_mismatch` before any password leaves Salsa, and the gateway's log says why (another
CA's certificate is `UnknownIssuer`, one for another name `NotValidForName`). As with a pin, the
target then connects only over VeNCrypt's X.509 TLS.

```sh
salsa target add desk3 --kind vnc --host desk3.lab.example --port 5901 --password-ref desk3-vnc \
  --cert-ca /etc/salsa/lab-ca.pem
```

VeNCrypt's anonymous sub-types (TLSNone, TLSVnc, TLSPlain: TigerVNC's default is TLSVnc beside
VncAuth) have no certificate to check, and are refused as `target_unsupported`, and so is Plain,
which would send the password unencrypted. A target over WebSocket (`--url`) pins the WebSocket's
certificate, not the VNC server's, and takes no `--cert-ca`.

**What works:**
- RFB 3.8 (x11vnc, TigerVNC, QEMU, libvncserver and RealVNC all speak it), and the older 3.7 and
  3.3; the checks run x11vnc and TigerVNC's Xvnc, in 3.8 and in 3.3;
- no authentication, VNC authentication, and Apple Remote Desktop authentication (macOS Screen
  Sharing, which speaks RFB 3.889: Salsa answers 3.8); VeNCrypt's X.509 TLS (X509None, X509Vnc
  and X509Plain), pinned or by a CA;
- Tight's lossless forms for a person's sessions (fill, and zlib-compressed rects with the copy,
  palette and gradient filters, over Tight's four zlib streams), which TigerVNC and x11vnc then
  send; ZRLE (zlib-compressed tiles) for an agent's sessions, and for a person's on a server
  without Tight. Salsa decodes both in the sandboxed adapter. Raw and CopyRect too, the server's
  own cursor shape, and the server resizing its desktop;
- Tight's JPEG, for a page that asks for it (`?egress=passthrough`) when its browser is on the
  same LAN as Salsa. By default a VNC desktop comes as the gateway's video on every link, which
  is fewer bytes than Tight's JPEG even on a LAN, with a still screen's text and windows drawn
  exact over it. Asked for, the page opens over V (the gateway's video), and a moment later, once the link proves a
  LAN's (its round trip at most 5 ms), Salsa asks the server for JPEG and passes each JPEG to the
  page as the server made it, a fraction of the lossless bytes for photos and video. Everyone
  else watching, the recording and agents get the picture Salsa decodes from the same JPEGs, as
  V. While a viewer asked for `?egress=rects` (lossless) is attached, the session asks for no
  JPEG, and an agent's session never does: its observations stay exact. A dropped connection
  resumes over V, and comes back to the JPEG at the next refresh. `?egress=v` keeps a page on V;
- the desktop sized to the session panel, in CSS pixels, and following it, where the server takes
  ExtendedDesktopSize's SetDesktopSize (TigerVNC's Xvnc does; x11vnc and a server sharing a real
  screen refuse it, and keep their size). Only the page that opened the session sizes it, as for
  RDP (see "Display size and HiDPI");
- keys as X keysyms (for Unicode typing, x11vnc needs `-add_keysyms`), the mouse and its wheel;
  keys by their scancodes, on a server that takes QEMU's Extended Key Event, and the lock keys
  kept as yours, on one that reports its LED state (QEMU and TigerVNC do both: see "Keyboard and
  clipboard");
- composed text, the toolbar's keys and the clipboard, as text (see "Keyboard and clipboard");
- on a slow link, the server is asked for no picture while more is on its way to your browser
  than your link carries (the gateway measures it as the video arrives), so the desktop stays
  current instead of falling behind; on a fast link nothing waits. With a server that has
  ContinuousUpdates and Fence (TigerVNC and TurboVNC), pictures come as the screen changes, with
  no request for each; x11vnc and the others are asked for each one, as before;
- join and resume, as for terminals: a viewer watches, and only the controller's input counts;
- recording: every desktop session is recorded at the source, as `desktop` in `salsa recording
  list`, anchored like every recording. `salsa recording verify` checks it; it exports with
  `--format jsonl` only, and plays back in the page (see "Recordings").

**What doesn't yet:** VeNCrypt's anonymous TLS (TigerVNC's default is TLSVnc beside VncAuth: Salsa takes VncAuth), Apple's newer security types
(33 and 36, which macOS offers beside ARD), and a scale for the desktop's own text (an X
desktop is sized in CSS pixels, so its text keeps its size on a HiDPI screen, drawn at one CSS
pixel a pixel). Agents open and drive VNC desktops through MCP and the agent API (see
[Agents on desktops](#agents-on-desktops)); jobs and files (`salsa exec`, `shell_run`, `fs_read`,
`fs_write`) need an ssh target.

**A warning:** the VNC protocol is unencrypted unless the server speaks VeNCrypt's X.509 TLS, and
its authentication is a DES challenge and response. Without VeNCrypt, the leg from the gateway to
the VNC server carries the screen and every keystroke in the clear: keep it on a network you
trust, such as the host's loopback (x11vnc's `-localhost`) or a private segment, or pin the
server's certificate (or name its CA).

### Video (V)

By default a desktop reaches the browser as **AV1 video**, which the browser decodes with
WebCodecs: video plays and the screen scrolls smoothly, at a fraction of the bandwidth of every
pixel. Salsa calls this egress **V**.

- **Two more processes per desktop session,** beside its adapter, both sandboxed as the adapter
  is (no file, no network, no credential), each in a cgroup of its own:
  - `salsa frame` keeps the session's decoded picture: it takes the adapter's display stream,
    checks every display rule again, and composes the screen;
  - `salsa encode` turns that picture into AV1 with libaom, in its real-time mode with the
    screen-content tools. It reads the picture from a sealed
    memory file that `salsa frame` writes, so it never parses a byte the desktop sent. On a server
    with an NVIDIA GPU, the GPU encode broker encodes people's desktops instead (see "GPU
    encoding").

  If either dies, the session ends cleanly, with the reason `display_failed`, and the server logs
  `the session's display failed`.
- **The lossless option:** open the session as `https://HOST/app/targets/NAME?egress=rects` to get
  the desktop's exact pixels instead, as compressed rectangles (`Egress: Lossless rectangles` in
  the session's details).
- **Browsers:** the app asks WebCodecs which video it decodes and tells the server. Chrome, Edge
  and Firefox decode AV1, in software and in hardware. Safari decodes AV1 only on a device with
  a hardware AV1 decoder: Apple's M3 and later, iPhone 15 Pro and later. A browser without AV1
  gets rects for a VNC desktop by itself (exact pixels, more bytes on a busy screen), passthrough
  for an RDP desktop (below), and stills as a watcher of an RDP desktop. A VP9 fallback for such
  browsers is planned and not built.
- **Bitrate:** 8 Mbps for a 1920 × 1080 picture, in proportion to the picture's area, from 1 to
  16 Mbps. A 1024 × 768 desktop gets about 3 Mbps.
- **Large desktops:** V goes up to 3840 × 2160 (2160 × 3840 upright). A larger desktop is scaled
  down by the smallest whole factor that fits, each pixel the mean of its block: a 4096 × 2160
  desktop is sent as 2048 × 1080 and drawn over the whole canvas. Use rects for every pixel.
- **Sharp text:** when the screen stops changing, the encoder sends what changed again at its
  finest quality, a band of the screen at a time as the link allows, until its text is close to
  lossless.
- **Its limits:** the adapter of a desktop session takes `[cgroups.full]`, its `salsa frame`
  `[cgroups.frame]`, and its `salsa encode` `[cgroups.encode]` (see "Sandboxes, uids and cgroups").
- **Two encoders, two rungs**: the person who opens a desktop over V has an encoder of
  their own, the `native` rung, which nobody else's join, drop or slow link touches. Everyone else
  who watches over V (your other tabs and devices, your agents' watchers) shares a second encoder,
  the `watch` rung: up to 1920 × 1080 (a 2560 × 1440 desktop is watched at 1280 × 720), at most 30
  frames a second, with three temporal layers, so that a watcher on a slow link skips every other
  frame, then three in four, and its picture keeps moving where it would otherwise stop.
- **Joining:** a joiner sees the desktop at once as a **still** (a JPEG of the picture, at most
  1280 × 720), then moving within about 2 s, when the watch rung's next key frame comes: at most
  one join key frame per rung every 2 s, shared by everyone joining meanwhile. Nobody else's stream
  restarts for it. A rung nobody has watched since its last key frame (the last watcher left, and
  you come back) sends its key frame at once.
- **A slow watcher** drops to 15 frames a second (the frames nobody refers to are skipped for it),
  then to stills while it is far behind, then comes back with a key frame once it has caught up.
  The other watchers, and the person at the keyboard, are untouched.
- **Stills alone:** open a join link with `&egress=stills` added
  (`/app/sessions/ID?kind=desktop&egress=stills`) for a dashboard or a weak device: the desktop as
  a JPEG at most twice a second, while it changes. The session's details read `Egress: Stills`. A
  watcher on V that is getting stills reads `Egress: V (catching up)`, or `V (over capacity)`
  under the frame budget (below).

**A licensing note.** This states what Salsa ships; it is not legal advice.

- **What ships.** V is AV1, encoded with libaom 3.15.3, which is compiled from source into the
  `salsa` binary. libaom is under the BSD 2-Clause licence with the Alliance for Open Media
  Patent License 1.0, whose grant reads: "each Licensor, on behalf of itself and successors in
  interest and assigns, grants Licensee a non-sublicensable, perpetual, worldwide, non-exclusive,
  no-charge, royalty-free, irrevocable (except as expressly stated in this License) patent
  license to its Necessary Claims to make, use, sell, offer for sale, import or distribute any
  Implementation." Both texts are in `NOTICE`. `just release`, the container image, the
  quick-start bundle and the CI release contain no H.264 encoder or decoder.
- **Salsa's own H.264 is an opt-in build feature.** `cargo build --release -p salsa --features
  h264` compiles OpenH264 from source too: an H.264 encoder for V, for a browser without AV1,
  and `salsa frame`'s H.264 decoder, which `[rdp] h264_decoder = "openh264"` then turns on (see
  "H.264 passthrough and the Video profile" under "RDP desktops"). OpenH264's code is
  BSD-licensed; Cisco's statement of royalty coverage is about the OpenH264 binaries Cisco
  itself distributes, and a build from source is not one of them. The feature is for an operator
  who has decided the H.264 licensing question for themselves.
- **A host's own H.264.** An RDP host that encodes its screen as H.264 (the Video profile) is
  relayed to the browser, whose own decoder decodes it. No encoder or decoder of Salsa's is
  involved. With an NVIDIA GPU (see "GPU encoding"), the H.264 is made by the GPU's NVENC, under
  NVIDIA's terms for it.

Two more paths make H.264: `salsa recording export --format mp4` (and the recording's video in the
app) encodes a desktop's recording with the same OpenH264 encoder; and with `[gpu]`, V's H.264 is
NVENC's, encoded in NVIDIA's driver (the note under "GPU encoding" below says what Salsa ships of
that).
And one codec Salsa relays without holding any code for it: a Windows host's AAC sound goes to a
browser that decodes AAC as the host sent it, and into that session's recording and its MP4, with
no AAC encoder or decoder in Salsa. A host or a browser without AAC gets Opus, which Salsa encodes
with libopus.

## RDP desktops

Salsa opens RDP desktops too: click an `rdp` target, and its desktop is in the page. The session's
adapter speaks RDP with IronRDP, in the same sandbox as a VNC session's: it logs in with NLA, asks
for the graphics pipeline (GFX), checks every graphics command, and relays it. The adapter itself
decodes no pixel: it relays what the host sends, once it has checked it. A capable browser gets it
as passthrough, and any other as video (V, below).

**Passthrough**: the host's own codec payloads go to the browser, which decodes and
composes the desktop itself.
- **The browser decodes** with IronRDP's decoders, the ones `salsa frame` runs, compiled to
  WebAssembly, and composes with WebGL2: fills, copies, the bitmap cache and the surfaces' places,
  once a frame. Its picture is `salsa frame`'s, bit for bit. Progressive is decoded in a few
  workers at once, each with a share of the 64-pixel tiles.
- **A capable browser** has WebGL2 and WebAssembly SIMD: current Chrome, Edge and Firefox
  on a desktop. WebCodecs' H.264 is needed only for a host's own H.264 (the Video
  profile, below), which a browser without it is never sent. The app opens an `rdp` target over passthrough there when the
  browser is near Salsa (the same machine, the same LAN, or a link whose round trip Salsa
  measured at 33 ms or less as the connection was made), and the session's
  details read `Egress: Passthrough`. Further away a `full`
  session opens over V instead, `Egress: V`: the gateway's video is paced to the link from its
  first picture and is fewer bytes, where the host's own stream would queue on a link that
  can't carry it; a still screen's text and windows are drawn exact over it. It moves to
  passthrough if the link turns out a LAN's after all, and a passthrough session whose link
  falls short of the host's stream moves to V. `?egress=v` in the app's address (`/app/?egress=v`, read
  when it loads) asks for V instead.
- **Everyone else gets V** (see "Video (V)"): a viewer who joins, a primary that comes back past
  what the gateway kept for it (below), and a browser without WebGL2 or WebAssembly SIMD. A
  viewer whose browser doesn't decode the session's video (AV1: see "Browsers" under "Video
  (V)") gets stills in V's place, and an open that asks for V from such a browser is refused
  (`egress_unsupported`), since an RDP desktop has no rects. `salsa frame` decodes the session's graphics as before, and `salsa encode` makes the
  video. While no V viewer is attached, `salsa encode` is held and encodes nothing. A primary
  that went to V comes back to passthrough at the session's next `Epoch` (below); joiners and
  `lean` sessions stay as they are for now.
- **A dropped connection resumes over passthrough**: the gateway keeps the stream the
  browser hasn't confirmed, up to 1 MiB or 30 s (the replay bound). A primary whose connection
  comes back within that continues where it was, with no repaint. Past it, the primary gets V.
- **A hidden tab** keeps receiving and decoding, and draws nothing; shown again, its picture is
  current at once. After 60 s hidden it is away: it closes its video decoder, the gateway stops
  its passthrough stream, and it comes back on V when shown, then to passthrough at the next
  `Epoch` (below).
- **Failures:** a lost WebGL context, or a passthrough H.264 decoder that fails or that the browser
  reclaims (the Video profile, below), loses the passthrough picture: the page falls back to V,
  then to passthrough at the next `Epoch`. On V, a video decoder the browser reclaims restarts
  from a key frame. None of these ends a `full` session.
- **Back to passthrough at an `Epoch`**: in a `full` session, the opener who asked for
  passthrough and went to V (a page that was away, lost its picture, or resumed past the replay
  bound) returns to passthrough at the session's next `Epoch`, a reset of the host's whole
  graphics pipeline. The session's details read `Egress: V` for a moment, then
  `Egress: Passthrough`.
  - **When none comes on its own,** the page stays on V for the rest of the session, unless the
    target's probe found that its host resets in-channel (see "Profiles, `Epoch`s and the probe's
    stored readiness", below). Then the gateway forces one: it asks the host to reset its graphics pipeline in-channel (a
    re-advertise), at an idle moment (no input for a second, or after 10 s of waiting), at most once
    in 10 minutes, and within 5% of the session's display bytes in an hour; the first of an hour is
    spared that 5%, so a quiet desktop comes back too.
  - **Windows doesn't reset on a re-advertise.** Windows Server 2016 doesn't
    answer it, which costs nothing (the primary stays on V). Windows Server 2025 confirms it with
    no reset, and restarts two things without saying so: the count of decoded frames its acks
    carry, and ClearCodec's V-bar storage. Salsa restarts both with it at any confirm with no
    reset, so the session goes on and draws right, its primary on V (shown on a Server
    2025, build 26100.34034, and Server 2022, build 20348.6019, which does the same). Still no
    `Epoch` comes in-channel, so a target whose `salsa rdp probe --epoch` printed `epoch: no
    in-channel reset` or `epoch: no answer` (below) gets its forced `Epoch`s by an **ARC
    reconnect**: the session disconnects from the host as a client does, dials it again, signs in
    with the session's account and the host's Auto-Reconnect Cookie, and the new connection's
    graphics pipeline is the `Epoch` (a second or more; the page keeps its picture meanwhile, and
    what is typed then is dropped). FreeRDP's stock shadow server, which confirms and draws on, is
    such a host. One that printed `epoch: reset in-channel`, such as the patched shadow
    server `just dev-ssh` runs, gets them in-channel. A Windows host never does: a reset that
    follows its re-advertise is its own (its first logon settling, say), so the probe prints `epoch:
    no in-channel reset (… the reset that followed, repainted in N ms, was Windows' own)` and stores
    no in-channel reset. A target never probed with `--epoch` gets
    none: its primary stays on V. The dev stats' `gfx.reconnects` counts the reconnects.
  - **A host's own reset is followed:** a host that resets its graphics pipeline mid-session, unasked
    (a new capabilities confirm, then a `ResetGraphics`), starts an `Epoch` too, and a primary on V
    comes back at it, with no budget. No Windows Server does, and a resize isn't such a reset (the
    host only changes its layout): on Windows a page sent to V comes back at a forced `Epoch`'s
    ARC reconnect, or, its target never probed with `--epoch`, stays on V for the rest of the
    session, and closing and opening the desktop again starts on passthrough.
  - **A host that closes the graphics channel and opens it again** is followed the same way: the
    new channel's confirm starts an `Epoch`, and the frames the old channel left unacknowledged
    are forgotten with it. A probe's `--record` holds the first channel alone, and its
    `gfx.closed` counts the closes.
  - Watchers and joiners stay on V.
- **Client cost:** the browser does the decoding, so a busy screen costs the person's machine some
  CPU (on a 2022 laptop, a whole-screen 1080p scroll aims at 60% of a core). The gateway relays the
  host's bytes. It acks the host's frames as they leave for the browser's link, ahead of its
  presents, while the browser keeps up and nothing waits in the network, so a long round trip
  doesn't slow the desktop. `salsa frame` (which serves V viewers and agents) never slows it: a
  second behind, it is detached, and a new one starts at the next `Epoch` the forced `Epoch`s'
  budget allows (or the host's own; at once when the person passing through leaves), while V watchers keep their last picture under a line that
  says it is paused, and an agent's observations wait. That needs a host that resets in-channel;
  on any other the acks wait for `salsa frame` while it is a second or more behind.

**H.264 passthrough and the Video profile**. What an RDP host may send is set by the
*profile* the session asks for in its graphics capabilities:

| Profile | What the host sends | Who gets it |
|---|---|---|
| **Text** (the default) | ClearCodec, Planar and Progressive, never H.264 (`AVC_DISABLED`) | every session but those Video takes ("Who stays on Text", below) |
| **Video** (H.264 allowed) | Windows Server without the AVC group policy: ClearCodec and Progressive, as under Text (no H.264 on any build of "Tested hosts", below). With the `AVC444ModePreferred` group policy: the whole screen as H.264 from Windows' software encoder (AVC444 on Server 2016, AVC444v2 from 2019) | a person's rdp session opened over passthrough, of a target whose Video probe found AVC allowed, and either sent H.264 or is opened at a device pixel ratio of 2 or more ("Choosing it", below): a `lean` session on any server, a `full` one only on a server with `[rdp] h264_decoder` ("Which sessions", below) |

- **What it gives:** the host encodes the screen as H.264 (Windows Server with the group policy),
  the gateway checks it and passes it through, and the browser decodes it with WebCodecs, in
  hardware where it can, instead of decoding Progressive in WebAssembly. On a 1080p test host
  playing a video, H.264 took a twentieth of Progressive's bytes.
- **Which sessions:** the builds Salsa ships have no H.264 decoder, so there the Video profile
  is a **`lean`** session's (a `lean` target's, or a lean launch: see "Session classes and `[cgroups]`"). The
  gateway checks the host's H.264 and relays it to the browser's own WebCodecs decoder, and
  decodes none of it. Such a session has no `salsa frame`, and can't be given one: nobody can
  join it (the join is refused `lean_session`), since `salsa frame` couldn't draw its picture. A
  `full` rdp session, which watchers can join and agents can observe, takes the Text profile.
- **Setting it up:** set the target's class to `lean`, then probe the host as Video, with
  `--epoch` ("Choosing it", below).
- **A `full` session on Video needs a build with Salsa's own H.264.** `salsa frame` decodes a
  `full` session's graphics (for watchers, agents' observations and a primary that went to V),
  and with Video that includes the host's H.264. Only a build with the cargo feature `h264` has
  a decoder for it: OpenH264 compiled from source, inside `salsa frame`'s sandbox (see the
  licensing note under "Video (V)", and "Build from source" in the
  [operator guide](guides/operator.md#build-from-source)). On such a build, in `salsa.toml`:

  ```toml
  [rdp]
  h264_decoder = "openh264"
  ```

  A build without the feature refuses the key when it loads its config: ``[rdp] h264_decoder:
  this build of Salsa has no H.264 decoder of its own (it is built without the cargo feature
  `h264`): remove the key, and an RDP host's AVC reaches a browser over passthrough, which
  decodes it itself``.
- **Not with a GPU's encoder yet** (a `full` session on an `h264` build): on Windows Server 2022
  with an NVIDIA T4 (NVENC), a Video session's display ends (`display_failed`): the GPU's
  AVC444v2 has a view that OpenH264 can't decode. Such a host works with the Text profile.
- **What it costs the server** (a `full` session on an `h264` build)**:** `salsa frame` decodes every frame in software. The design's estimate
  for a full-motion 1080p60 AVC444 session is 0.7–1.4 cores and 30–60 MB more; on a 7-core arm64 VM a
  1080p AVC420 desktop playing a 640 × 360 video at 30 fps cost `salsa frame` about 6% of a core.
  Give `[cgroups.frame]` the CPU it needs on a Video server.
- **Choosing it:** probe each host with the Video profile (see "Probing a host"):
  `salsa rdp probe win1 --profile video` says `profile: video (the host allows AVC)`, and an
  `h264:` line with what it sent when H.264 came. No `h264:` line means the host sent none, though
  its confirm allows it: every Windows Server without the AVC group policy, and GNOME Remote
  Desktop without a GPU ("Tested hosts"). `(the host declined AVC)` is a host whose confirm has
  `AVC_DISABLED`. In a build without the `h264` feature the probe reports all of this and counts
  the H.264 views, but draws none of them: its `desktop.png` lacks those regions. The probe stores what it found for the target, and the target's sessions follow
  it from their next open: Video for a host that sent H.264 (Windows with the group policy saves 2
  to 5 times the bytes there), and for one that only allows it, when the person's screen has a
  device pixel ratio of 2 or more (where Text's codecs' bytes grow with the pixels); Text
  otherwise, as for a target never probed as Video. See "Profiles, `Epoch`s and the probe's stored
  readiness", below.
- **Who stays on Text:** an opener that asks for V (`?egress=v`, or a browser without WebGL2,
  WebAssembly SIMD or WebCodecs' H.264), agents' desktops, VNC desktops, a `full` session on a
  server without `[rdp] h264_decoder` (every server of a build Salsa ships), and a `lean` session
  whose host was never asked for an `Epoch` as Video (an `--epoch` probe with `--profile video`
  stores what it found, a reset in-channel or not: either way its `Epoch`s come, the second by
  ARC): a `lean` page that was away, or lost its decoders, gets a fresh H.264 picture only at an
  `Epoch` of its own. A `lean` session of a host that was asked takes Video by
  the rule in the table. A session keeps its profile for its whole life: joins, resumes
  and returns don't change it.
- **AVC444** is shown as its *main view*, a 4:2:0 picture: the browser (and `salsa frame`, where it has a decoder) decode its
  auxiliary view (the extra colour) and don't draw it, so fine coloured text is a little softer than
  on the host. Full-colour recombination is later work.
- **Colours** are BT.709 at full range, as RDP's H.264 is: the gateway tags the stream so, and
  `salsa frame` converts as FreeRDP's client does.
- **What loses the picture** (in the browser, not the session): no decoder configuration the
  browser supports for the host's stream, a decoder that fails (Chrome reclaiming an idle one
  among them), or a frame with no picture a second after it went in. The page then drops its
  passthrough picture and says so (`Lost`), and in a `full` session the primary goes to V and
  comes back to passthrough at the next `Epoch` (above), where the host starts its H.264 afresh
  from a key frame. A `lean` session's page asks for an `Epoch` of its own.
- **What a host must do:** start each surface's H.264 with a key frame (an IDR with its SPS and
  PPS), also after a reset. One that doesn't breaks the protocol (`target_protocol`, below).

**Adding one.** On the gateway:

```sh
salsa target add win1 --kind rdp --host win1.corp.example --port 3389 --user alice \
  --password-ref win1-pw --cert-sha256 0123…cdef --realm CORP.EXAMPLE \
  --kdc https://dc1.corp.example/KdcProxy --kdc-cert-sha256 4567…89ab --role ops
printf '%s\n' "$RDP_PASS" | salsa secret set win1-pw --target win1
```

An `rdp` target takes `--host`, `--port` (RDP's usual port is 3389), `--user`, `--password-ref`,
`--cert-sha256`, `--role` and `--tag`; the first five are required (a `--credentials prompt`
target takes no `--user` or `--password-ref`), and the SSH-only flags are refused. It logs in with
Kerberos unless it opts in to NTLM, so it also takes its realm and KDC (see "RDP credentials"
below). In `--dev`'s config:

```toml
[[target]]
name = "win1"
kind = "rdp"
host = "10.0.0.6"
port = 3389
user = "alice"                     # USER or USER@REALM (an NTLM target's: also DOMAIN\USER)
password_ref = "win1-pw"           # the vault secret with the account's password
cert_sha256 = "0123…cdef"          # the server's TLS certificate pin
realm = "CORP.EXAMPLE"             # the Kerberos realm
kdc = "tcp://dc1.corp.example"     # the KDC, or a KDC proxy: https://HOST/KdcProxy
spn_host = "win1.corp.example"     # the host's DNS name, as its host is an address
tags = ["lab"]                     # optional
```

- **The user** is `USER` or `USER@REALM` in the target's realm, for Kerberos; an NTLM target's is
  `USER`, `DOMAIN\USER` or `USER@DOMAIN` (1–256 bytes), and `USER@DOMAIN` goes to the server as it
  is, as the user.
- **The login** is NLA (CredSSP): Kerberos by default, NTLM by opt-in, with the vault's password
  or the person's own account. "RDP credentials" below has the rules. A server that doesn't offer
  NLA is refused (`target_unsupported`), and a refused login is `auth_failed`.
- **The certificate pin** is the trust: the SHA-256 of the RDP server's TLS certificate (of its
  DER), 64 hex digits, in either case, colon-separated or not, as FreeRDP prints it. Nothing of the
  login leaves the gateway until the server's certificate matches it, and nothing is trusted on
  first use.

**Finding the pin.** In the web application, the target form's **Fetch the certificate from the
host** (under the pin) shows the certificate the form's host and port present (its subject,
issuer, validity and SHA-256), and **Pin this certificate** puts its SHA-256 in the field. It
stops at the TLS handshake, which refuses the certificate, so nothing of the login is sent, and it
is audited as `target.fetched`. Check it against the host's own (a self-signed RDP certificate's
thumbprint is in its `Remote Desktop` certificate store) before you save. From a shell, add the
target with any pin, such as 64 zeros, and probe it (see "Probing a host" below):

```sh
salsa target add win1 --kind rdp … --cert-sha256 "$(printf '%064d' 0)"
salsa rdp probe win1 --seconds 1
# salsa rdp probe: certificate_mismatch: the RDP server's certificate isn't the target's pin: it presented 9f2c…41ab
```

The probe stops at the certificate, before anything of the login is sent, and says what the server
presented. Opening the target in the page does the same, and the gateway logs it:

```
INFO … the RDP server's certificate isn't its pin session=s-… presented=9f2c…41ab
```

Check that value against the host before you pin it. On Windows, PowerShell 7 prints it with
`(Get-ChildItem 'Cert:\LocalMachine\Remote Desktop').GetCertHashString('SHA256')`. Windows renews
its self-signed RDP certificate from time to time, and the pin must follow it (`salsa target add …
--replace`). The probe logs in with NTLM vault targets only (below), so for a Kerberos target add
the host first as an `--auth ntlm` target with the 64 zeros, probe it for the pin, then add it
again with `--replace`, its realm, its KDC and the pin. The probe stops at the certificate before
any login, so this works in a domain with NTLM turned off.

**Tested hosts** (the interop matrix, measured in a lab: `docs/reports/m2-interop.json`):

| Host | GFX | Text profile | Video profile | A re-advertise (`salsa rdp probe --epoch`) | Notes |
|---|---|---|---|---|---|
| Windows Server 2016 (14393) | 10.2 | works: ClearCodec, Progressive, a few uncompressed rects | works: AVC444 with the AVC GPO; without it, no H.264 | no answer; the session goes on | its caps ceiling is 10.2 |
| Windows Server 2019 (17763) | 10.6 | works | works: AVC444v2 with the GPO | confirmed, no reset: drawing then breaks | maps surfaces with `MapSurfaceToScaledOutput` at their own size |
| Windows Server 2022 (20348) | 10.6 | works | works: AVC444v2 with the GPO; with a GPU (NVENC) the session's display ends | confirmed, no reset: drawing then breaks | as 2019 |
| Windows Server 2025 (26100) | 10.7 | works | works: AVC444v2 with the GPO | confirmed, no reset: drawing then breaks | |
| GNOME Remote Desktop 46.3 | 10.7 | works: Progressive | works: Progressive (no H.264 without a GPU) | resets in-channel when asked as Video; as Text, refuses the client's confirm on a reactivation | ignores `DesktopScaleFactor` |
| xrdp 0.9.24 | — | refused: no NLA | — | — | no login without NLA yet |

Every Windows Server sends 11 frames unacknowledged, then waits for the acks (W; GNOME 6). None
sends AVC420. Desktop Windows 10 and 11 and KRDP haven't been run.

### RDP credentials

An RDP login is CredSSP: the gateway authenticates the account to the host, and then,
unless the target's logon is Restricted Admin, hands it the password.

- **Kerberos is the default.** A target names its realm (`--realm`, stored uppercased) and its
  KDC (`--kdc`): a KDC over TCP, `tcp://HOST[:PORT]` (port 88 by default), or a KDC proxy
  (MS-KKDCP, Windows Server's KDC Proxy Server) over HTTPS, `https://HOST[:PORT]/PATH`, with the
  SHA-256 of its certificate (`--kdc-cert-sha256`, as `--cert-sha256` takes it). Salsa reaches
  the KDC through its dialer, as it reaches the host: the destination policy applies to it, and
  its address is pinned for the session apart from the host's. The service is `TERMSRV/<name>`,
  so a target whose `--host` is an address gives the host's DNS name as `--spn-host`. One realm a
  target: cross-realm referrals, KDC discovery and shared realm settings come in Phase 2.
- **NTLM only by opt-in:** `--auth ntlm` (`auth = "ntlm"`), which takes no realm, KDC or SPN host.
  It is never a fallback: a Kerberos target whose KDC is down fails (`target_unreachable`, naming
  the KDC) even when its host would take NTLM. Targets added before this version read as NTLM, the
  login they had, and `salsa target list --json` shows `"auth": "ntlm"` for each. A standalone
  Windows host's local account logs in
  with `--auth ntlm`.
- **A host without NLA (xrdp):** `--auth tls` (`auth = "tls"`), an opt-in too, which takes no
  realm, KDC or SPN host, and only `--logon delegate`. Salsa asks the host for TLS alone, checks
  its certificate against `--cert-sha256`, and only then sends the account in the Client Info PDU
  for the host's own logon. xrdp says nothing of a wrong password on the wire: it shows its
  "Connection Log" window, which Salsa recognizes, so the open fails `auth_failed` as an NLA
  target's does. Such an open waits for the host's desktop: it goes on at the first picture that
  can't be xrdp's own screen (a wallpaper, a panel or a window at the screen's top or left edge),
  and a second after the desktop is drawn where its edges are one plain colour, as xrdp's own
  are. A lean one opens full, as on a legacy host. `salsa rdp probe`
  takes such a target, ends `auth_failed` on that window, and reports
  whether its host draws without the graphics pipeline (xrdp 0.9 does: its sessions are full,
  served as V; a lean target on it opens full). Such a host may draw with Bitmap Updates, or with
  RemoteFX or NSCodec surface bits, which Salsa advertises: all are served as V.
- **Whose credentials:** the vault's (`--user` and `--password-ref`), or, with `--credentials
  prompt`, the person who opens the target's: the page's sign-in dialog asks for a user and a
  password before the host is dialed (`Your account for <host> (<REALM>)`), as mstsc does. One
  round: a wrong password ends the open, and the person opens it again. Agents can't open a prompt
  target (`invalid_request`). `[ssh] prompt_timeout_s` (default 60) is how long the dialog waits.
- **The logon:** `--logon restricted-admin` sends the host no password: it logs the user on from
  the Kerberos (or NTLM) authentication alone. It is the default for vaulted Kerberos accounts, so
  a vaulted domain password stays on the gateway. The account must be an administrator on the host,
  and the host must allow it (`HKLM\System\CurrentControlSet\Control\Lsa\DisableRestrictedAdmin`
  = 0); a host that doesn't offer it is refused before any login (`target_unsupported`). `--logon
  delegate` sends the password, so that the session has single sign-on onward; it is the default
  for a person's own account and for NTLM targets. Protected Users: see "What was tried", below.
- **The password** never enters IronRDP's configuration: CredSSP alone carries it, and it is
  zeroized as soon as CredSSP ends. Nothing of the login leaves the gateway until the host's
  certificate matches its pin, and nothing of Kerberos reaches a KDC proxy until its certificate
  matches its own.
- **Clock skew:** Kerberos refuses a clock more than 5 minutes off (`KRB_AP_ERR_SKEW`). Keep the
  gateway's clock in sync with the domain's.
- **The errors a login shows,** each with the Kerberos error's name: a wrong password
  (`KDC_ERR_PREAUTH_FAILED`), an unknown or revoked account (`KDC_ERR_C_PRINCIPAL_UNKNOWN`,
  `KDC_ERR_CLIENT_REVOKED`), an unknown service (`KDC_ERR_S_PRINCIPAL_UNKNOWN`: check the SPN
  host), an expired password (`KDC_ERR_KEY_EXPIRED`) and skew are `auth_failed`. A KDC the policy
  denies is `target_denied`; one that doesn't answer, or a proxy that answers another status than
  200, is `target_unreachable`; a proxy whose certificate isn't its pin is
  `certificate_mismatch`, and the gateway logs what it presented.
- **What a login reports:** the gateway's log has an `rdp login` line (mechanism, logon, account,
  KDC requests, CredSSP's time), the dev stats have `login`, and the audit's `session.opened`
  names the account (`ssh_user`, for historical reasons).
- **`salsa rdp probe`** logs in with NTLM vault targets only, for now: it refuses a Kerberos
  target (its sandbox can't reach the KDC yet) and a prompt target.

An AD example: a member server reached by
its address, through the DC's KDC proxy, as a vaulted administrator with Restricted Admin:

```sh
salsa target add member --kind rdp --host 10.0.1.20 --port 3389 --spn-host member.corp.salsa.test \
  --realm CORP.SALSA.TEST --kdc https://dc.corp.salsa.test/KdcProxy --kdc-cert-sha256 "$KPIN" \
  --user pat --password-ref pat-pw --cert-sha256 "$MPIN" --role ops
salsa target add member-me --kind rdp --host 10.0.1.20 --port 3389 --spn-host member.corp.salsa.test \
  --realm CORP.SALSA.TEST --kdc tcp://10.0.1.10 --credentials prompt --cert-sha256 "$MPIN" --role ops
```

**What was tried** (in a lab, on Windows Server 2025's AD): Kerberos logged in through the KDC proxy (KPSSVC) and over TCP, for a
plain user and for a Protected Users member, with both logons, and for a person's own account; it
kept working with NTLM turned off in the domain, where an `--auth ntlm` target then fails
(`auth_failed`). Protected Users members need Kerberos (they can't use NTLM); Restricted Admin and
delegation both work for them. Restricted Admin for an account that isn't an administrator on the
host passes CredSSP: Windows refuses it inside the session, so the open succeeds and the desktop
shows Windows' own refusal ("Account restrictions are preventing this user from signing in"), until
Windows ends the session about 30 seconds later. Windows tells the client nothing else, so Salsa
can't fail such an open: its log has no `rdp logon complete` line for the session, which a sign-in
that works gets once Windows has logged the account on. Give Restricted Admin targets administrator
accounts.

In development, `just dev-ssh`'s `dev-rdp` logs in with Kerberos, through the dev realm's KDC
proxy (`salsa-dev testenv kdc`), with Restricted Admin; `dev-rdp-you` is the same desktop, asking
you for an account (alice, whose password file `just dev-ssh` names).

**What works**: what a Windows host sends under the Text profile, which asks for no
H.264 (the Video profile adds H.264, above). The adapter checks and relays every one of these, and
`salsa frame` decodes them:

- **the codecs:** ClearCodec (text and icons), Progressive (RemoteFX Progressive, for images),
  Planar and Uncompressed, and Alpha, which carries opacity only;
- **fills and copies:** rects filled with one colour, and rects copied within a surface or from
  one to another;
- **the bitmap cache:** bitmaps Windows stores and pastes from, up to RDP's 100 MB.

FreeRDP's shadow server (`freerdp-shadow-cli`) works too, with Planar or with Progressive.
**Windows Server 2016, 2019, 2022 and 2025 have been run** in a lab on AWS ("Tested hosts",
above): each opens, and `salsa frame` draws its Text recordings as FreeRDP does. The gate replays
their recordings (`testdata/rdp/gfx/hosts/`). FreeRDP's own decoders judge the Text ones. They
have no H.264, so the H.264 ones are judged in the page: its picture is within 33 dB of
`salsa frame`'s. Desktop Windows 10 and 11 haven't been run. Probe a host before you rely on it.

Keys go in physical or translated mode (see "Keyboard and clipboard"): by default the page sends
the keys themselves where the browser tells it your layout, and the session connects with that
layout; elsewhere it sends the character a key types, and Salsa finds its key in the US layout.
The mouse, its wheel and the host's cursor work; join, resume and recording work as for VNC
desktops, and a host that resizes its desktop is followed. The page asks the host for a desktop the
size of its session panel when it opens the session, and again when the panel changes size (see
"Display size and HiDPI" below); a host that shares a fixed screen, as the stock shadow server
does, keeps its own size.

**What still ends a session:**

- **RemoteFX inside the graphics pipeline, in a lean session** (`target_unsupported`): a full
  session advertises RemoteFX, and a host that sends it inside the pipeline (FreeRDP's shadow
  server does, with its GFX RemoteFX on) is served over V from its first such frame, which only the
  server draws, the opener too. A lean session has nothing to draw it with, so it doesn't advertise
  RemoteFX (or NSCodec), and such a host sends it what passthrough serves; only a host that sends
  RemoteFX unasked ends it.
- **A redirection Salsa doesn't follow** (`target_unsupported` or `target_denied`): an RD
  Connection Broker sending the session to a host that isn't one of the target's session hosts,
  or by address alone; see "An RDS farm behind a broker" below.
- **A codec payload over 16 MiB** (`target_unsupported`). One over 1 MiB is relayed in parts
  (SWP's `CodecPart`): the shadow server sends its whole screen as one bitmap, so a screen of
  changing text at 4096 × 2160 sends payloads of about 10 MB, and is drawn. The probe's report says
  how large a host's payloads get (`gfx.payload_max`): Windows Server 2025's stayed under 700 KB
  at 7680 × 4320.
- **A payload its decoder refuses** (`display_failed`), and a command that breaks the protocol,
  such as a rect outside its surface or a paste from an empty cache slot (`target_protocol`).
- **A first H.264 frame that isn't a key frame** (`target_protocol`, Video profile): a surface's
  first H.264 frame, after its creation or after an `Epoch`, must be an IDR with its SPS and PPS.
  Recovering from such a host (by a reconnect) isn't built yet. H.264 from a host that confirmed
  `AVC_DISABLED`, or under the Text profile, is `target_unsupported`.

Also not yet: redirection. Agents open and drive RDP desktops through MCP and the agent
API (see [Agents on desktops](#agents-on-desktops)); jobs and files need an ssh target.

**RDP desktops come as passthrough or V, never as rects:** the rects path decodes only its own
zstd tiles, so a page opened with `?egress=rects` gets `egress_unsupported`.

**To try it:** `just dev-ssh` also serves RDP desktops, each an X desktop with an xterm
shared by FreeRDP's shadow server, logged in as `salsa` and pinned to its testenv's certificate:
`dev-rdp`, which sends Planar (the vault's `dev-rdp-password`), and `dev-rdp-progressive`, which
sends Progressive, a whole screen a frame (the vault's `dev-rdp-progressive-password`). Both open
over passthrough in a capable browser; `SALSA_DEV_RDP_CLASS=lean just dev-ssh` runs them `lean`
(see "Session classes and `[cgroups]`"). Both run a patched shadow server that resets in-channel
when a client re-advertises, which no Windows Server does (see "Tested hosts"), so that a page sent
to V comes back to passthrough; it prints `rdp hosts: reset in-channel (the patched shadow
server)`. `SALSA_DEV_RDP_RESET=0 just dev-ssh` runs the stock one,
a host that doesn't reset (`rdp hosts: stock (no in-channel reset, and no sound on dev-rdp)`).

A third desktop, `dev-rdp-avc` (the vault's `dev-rdp-avc-password`), sends H.264 to a session of
the Video profile: AVC420, or AVC444 with `SALSA_DEV_RDP_AVC=444 just dev-ssh` (its line says which).
It always runs the patched shadow server, which restarts its H.264 with a key frame after a reset.
`just dev-ssh` probes dev-rdp-avc as Video once the server is up, printing a line `rdp readiness:
dev-rdp-avc: video allowed, H.264 sent; …`, so a `lean` session of it takes the Video profile: the
gateway relays the host's H.264 to the browser and decodes none of it (`rdp profile: video for a
lean session, …`). A `full` session's needs `salsa frame`'s H.264 decoder, which the build that
ships doesn't have: `SALSA_DEV_H264=1 just dev-ssh` builds Salsa with it (the cargo feature
`h264`), sets `[rdp] h264_decoder`, and prints `rdp profile: video (salsa frame decodes H.264 with
OpenH264)`. `dev-rdp` and `dev-rdp-progressive` still send Planar and Progressive,
since their hosts decline H.264. `SALSA_DEV_RDP_PROFILE=text just dev-ssh` keeps the Text profile
(`rdp profile: text`).

### An RDS farm behind a broker

A Remote Desktop Services farm is reached through its RD Connection Broker: the broker takes the
login, picks a session host (the one where the person already has a session, or the least
loaded), and redirects the client there. Add the broker as the target, and list the session hosts
its redirect may send a session to, each by the DNS name the broker gives it and with the SHA-256
of its own certificate (each session host presents its own; `salsa rdp probe` on a target of the
host's own prints it):

```sh
salsa target add farm --kind rdp --host broker.corp.example --port 3389 \
  --user 'CORP\svc-salsa' --password-ref farm-pw --auth ntlm \
  --cert-sha256 BROKER_SHA256 \
  --session-host rdsh1.corp.example=RDSH1_SHA256 \
  --session-host rdsh2.corp.example:3389=RDSH2_SHA256
```

In the config it is `session_hosts = ["rdsh1.corp.example=…", …]` in the `[[target]]` table, and
in the admin API's `RdpSettings` an array `session_hosts` of `{host, port, cert_sha256}`. The port
is the target's without one.

- **Followed by name alone, and only to a listed host.** The broker's redirect names the host by
  its FQDN, which is what Kerberos builds the service principal from (`TERMSRV/<FQDN>`). A
  redirect to a host that isn't listed ends the open with `target_denied`, and one that gives an
  address without an FQDN with `target_unsupported`. The dialer checks the name against the
  target's list too, and the destination policy applies to the host as to the broker.
- **Each host's own pin.** Nothing of the login reaches a session host until its certificate
  matches its pin; a mismatch is `certificate_mismatch`, with the host's SHA-256 in the log.
- **The login is the target's**, Kerberos or NTLM, vaulted or typed by the person: the gateway
  keeps it from the broker's login to the session host's, and then forgets it.
- **Once.** The session host's connection carries the broker's routing token and session id, so
  it attaches the session the broker chose; a second redirect ends the session.
- **The session's code.** Every session's RDP client name is its code: the first 15 characters
  of its id (`s-` and 13 hex digits). The host logs it (`CLIENTNAME` in the session,
  TerminalServices' events), so a host's log line leads to Salsa's session: type the code (in
  either case) in the search (Ctrl K) for its recordings and its audit log, or in Live sessions'
  search, the Recordings search or the audit log's Subject (the API's `subject` and `q` take it
  too).
- **What a refusal says.** The session page and Test connection name the cause after the broker
  (no session hosts listed, an address without a name, a host not listed, a session host's pin, a
  second redirect) and where to fix it; the broker's own steps show as passed.
- `salsa rdp probe` doesn't follow a broker's redirect: probe each session host as a target of its
  own.

### Display size and HiDPI

The desktop fills the session panel at the screen's own pixels, and follows the window.

- **In device pixels:** the page asks for its panel's size in device pixels (`Open.size`), with the
  screen's scale (`Open.scale`, the device pixel ratio in percent). On a HiDPI screen (a Mac's, at
  a ratio of 2) a 1280 × 800 panel asks for 2560 × 1600 at 200%: Windows draws its UI at 200%, so
  it keeps its size on the screen, and the page shows each desktop pixel on one device pixel, so
  text is sharp, one pixel a pixel. An X desktop doesn't apply the scale: its text is half the
  size it is at a ratio of 1.
- **It follows:** a moment (250 ms) after a resize of the window ends, the page asks again, and the
  adapter asks the host on RDP's Display Control channel (MS-RDPEDISP), one change at a time; so
  do full screen, leaving it, and a move to a screen of another ratio. Windows resizes in-channel;
  FreeRDP's shadow server reactivates first; xrdp reactivates and opens its graphics channel
  anew. While a desktop follows a shrinking window the panel scrolls for a moment.
- **A host that sets the size itself:** xrdp in front of a desktop that can't change its size
  (an X server that refuses a new one) sets the session to the desktop's own size, as it opens
  and at each size the page asks for. The session takes that size, and the panel shows it as it
  shows any desktop that isn't the panel's size.
- **Hosts that can't:** a host without the Display Control channel keeps its size, and the panel
  scrolls, or shows black around it.
- **VNC:** a vnc desktop follows the panel too, in CSS pixels at 100% (an X desktop doesn't apply a
  scale), from a moment after the session opens: the adapter asks with ExtendedDesktopSize's
  SetDesktopSize, one change at a time. TigerVNC's Xvnc resizes (`just dev-ssh`'s
  `dev-vnc-tiger`); x11vnc refuses (`dev-vnc`), and keeps its size.
- **The cap:** the page asks for at most 3840 × 2160 pixels, V's limit; a larger panel (a 4K
  screen at 2) asks for that area at its aspect, at a lower scale, and its picture is scaled up.
- **Who decides:** only the page that opened the session (while it is attached, and after it
  resumes) sizes the desktop. A viewer that joins sees it at one CSS pixel a desktop pixel, and
  its panel scrolls; an agent's desktop keeps the size its observations use, even while a person
  holds its lease.
- **What shows it:** the session's details' `Display` gives the desktop's size, and the scale the
  page asked for when it is over 100%: `Display: 2560 × 1600 at 200%`. The session's dev stats
  (`GET /api/dev/sessions/ID/stats` in `--dev`) have `disp`: whether the channel is ready, the
  host's caps, the size wanted, the desktop's, the last layout sent, and how many layouts went,
  were answered and timed out; `null` for an agent's session.

**To try it:** `just dev-ssh`'s `dev-rdp` resizes: its testenv runs TigerVNC's Xvnc with the patched
shadow server's Display Control (`testenv rdp --resize`). Open it in Chrome on a HiDPI screen, or
start Chrome with `--force-device-scale-factor=2`: the details read `Display: W × H at 200%`,
twice the panel's CSS size. Make the window narrower, or click **Full screen**, and the desktop follows.
`SALSA_DEV_RDP_RESET=0 just dev-ssh` runs the stock server on Xvfb, which keeps its size.

### Probing a host

`salsa rdp probe NAME` checks an `rdp` target before users meet it. It connects as a session
would, watches the host's graphics for a few seconds, and writes a readiness report and a picture
of the desktop. Here `win1` is a Windows Server 2025 with a test workload on its screen (the
numbers are the interop matrix's record of it, `docs/reports/m2-interop.json`):

```sh
salsa rdp probe win1 --out win1-probe
# win1 (10.0.0.6:3389): GFX 10.7, desktop 1024x768
# frames: 161 (at most 23 in a second)
# codecs: clearcodec 97 (375560 bytes), progressive 311 (877515 bytes)
# profile: text
# commands: cache_to_surface 2980, delete_encoding_context 311, solid_fill 2, surface_to_cache 1041, surface_to_surface 2
# ended: time
# files: win1-probe/report.json, win1-probe/desktop.png
```

- **It is an admin's tool,** beside `salsa target` and `salsa secret`: it reads the state directory
  itself (`--state-dir`, as they do) and connects from its own process. It doesn't go through
  `salsa serve`, so no session, ticket or spool recording comes of it, and the gateway needn't
  run. Whoever can run it can already read the vault.
- **It logs in to the host as the target's user,** with the vault secret the target's
  `password_ref` names, once the host's certificate matches the pin. On a host that allows one
  session per account, it takes that account's session, as a user's own would.
- **It sends no input:** no key, no pointer move. It watches what the host draws.
- **It is audited:** before it connects, it writes `target.probed` to the audit log, as `cli:UID`,
  with the target as the subject and `{"host", "port", "record"}` (`salsa audit list`).
- **It runs in the adapter's sandbox** (see "Sandboxes, uids and cgroups"), applied after the TCP
  connect and before a byte from the host is read. It decodes with the same code as `salsa frame`.

Its flags:

| Flag | |
|---|---|
| `--seconds N` | How long to watch once the graphics pipeline is open: 1–600, default 10 |
| `--size WxH` | The desktop to ask for: the width 200–8192 and even, the height 200–8192. Default `1024x768` |
| `--out DIR` | The directory for its files, default `rdp-probe-NAME` in the current directory. It is made (0700) if missing, and its files (0600) are replaced |
| `--record` | Also write the graphics stream, to `gfx.sgfx` (below) |
| `--profile text\|video` | The capability sets to advertise, as a session of that profile would: `text` (the default) asks for no H.264, `video` allows it. The report's `gfx.avc` says whether the host allows it |
| `--epoch` | Ask the host once, half-way through `--seconds`, to reset its graphics pipeline in-channel (a re-advertise), as a session's forced `Epoch` does, and report what followed (`epoch`, below). On Windows Server 2019, 2022 and 2025 this breaks the probe's session, which ends `display` (below); Server 2016 doesn't answer it |
| `--epoch-profile text\|video` | With `--epoch`: the profile whose capability sets the re-advertise names, `--profile`'s by default. Another profile asks whether the host takes changed flags mid-session: the report's `epoch.profile` and `epoch.avc` say what the confirm allowed |
| `--window` | Stop acknowledging graphics frames once, a quarter of the way through `--seconds`, for 3 s or until no frame has come for 1 s, then acknowledge them all at once: the report's `window.w` is W, the frames the host sends unacknowledged before it waits. It can't be used with `--epoch` |
| `--json` | Print the report on stdout, one line, instead of the summary |
| `--state-dir DIR` | The gateway's state directory, as for `salsa target` |

Its files, in `--out`:

- **`report.json`:** the report below.
- **`desktop.png`:** the desktop as the probe last drew it. It stays empty if no frame ended.
- **`gfx.sgfx`,** with `--record`: the host's graphics stream.

The report:

```json
{
  "target": "win1", "profile": "text", "host": "10.0.0.6", "port": 3389, "windows": true,
  "ended": "time", "detail": null,
  "seconds": 10.002, "connect_ms": 1000, "first_frame_ms": 1982,
  "requested": [1024, 768],
  "desktop": {"width": 1024, "height": 768},
  "fps_max": 23,
  "gfx": {"caps": "10.7", "profile": "text", "avc": false,
          "h264": {"views": 0, "idr": 0, "sps": 0, "codec": null,
                   "lc": {"both": 0, "main": 0, "aux": 0}, "poc_types": {"0": 0, "1": 0, "2": 0}},
          "frames": 161, "dropped": 2, "acked": 161, "unacked_max": 1,
          "codecs": {"clearcodec": 97, "progressive": 311},
          "codec_bytes": {"clearcodec": 375560, "progressive": 877515},
          "payload_max": 53054,
          "commands": {"cache_to_surface": 2980, "delete_encoding_context": 311, "solid_fill": 2,
                       "surface_to_cache": 1041, "surface_to_surface": 2},
          "cache": {"slots": 1041, "bytes": 17055744},
          "unframed": 0, "replaced": 0, "wire_bytes": 948174,
          "epochs": 1, "readvertises": 0, "resets": 0, "unreset": 0, "clear_resets": 0, "closed": 0,
          "queue_depth": {"last": 0, "max": 0}, "suppressed": false, "suppress_outputs": 0},
  "epoch": null,
  "window": null,
  "decode_ms": {"clearcodec": {"n": 97, "p50": 0.032, "p95": 0.221},
                "progressive": {"n": 311, "p50": 0.834, "p95": 2.29}},
  "picture": {"width": 1024, "height": 768, "sha256": "…"},
  "sandbox": {"landlock": "full", "seccomp": true, "namespaces": "user,net"},
  "files": {"report": "report.json", "png": "desktop.png", "record": null}
}
```

| Field | |
|---|---|
| `target`, `host`, `port` | The target probed, and where it connected |
| `windows` | The host named Windows as its platform when it connected. A reset that follows a Windows host's re-advertise is its own, never an answer: the probe stores no in-channel reset for it, whatever `epoch.reset` says |
| `profile` | The profile advertised (`--profile`): `text` or `video` |
| `ended`, `detail` | Why it stopped, and what was said (below). `detail` is null for `time`, and never holds pixels |
| `seconds` | The time watched, from the moment the graphics pipeline opened |
| `connect_ms` | From the TCP connect to the host's `CapabilitiesConfirm`: the pipeline is open. Null if it never came |
| `first_frame_ms` | From the TCP connect to the end of the first frame. Null if none ended |
| `requested` | The size `--size` asked for |
| `desktop` | The size the host gave: its last `ResetGraphics` |
| `fps_max` | The most frames that ended within any one second. A Windows host without `DWMFRAMEINTERVAL` set stops at 30 |
| `gfx.caps` | The graphics pipeline's version the host confirmed: `10.2` to `10.7` |
| `gfx.profile`, `gfx.avc` | The profile advertised, and whether the host's latest confirm allows H.264 (it has no `AVC_DISABLED`): always false under Text |
| `gfx.h264` | The H.264 frames (views) relayed, those that were key frames (IDR), the SPSs the gateway rewrote, and the newest SPS's codec string (`avc1.42c01f`); zeros and null when none came. An AVC444 frame may hold two views. `lc` counts the AVC444 frames by what they carry (`both` views, the `main` view only, the `aux` view only), and `poc_types` the SPSs by their `pic_order_cnt_type` (`"0"`, `"1"`, `"2"`), which sum to `sps` |
| `gfx.frames`, `dropped`, `acked`, `unacked_max` | The host's frames; those that changed nothing and were dropped; those acknowledged; and the most that waited for their acknowledgment at once |
| `gfx.codecs`, `codec_bytes`, `payload_max` | By codec (`clearcodec`, `progressive`, `planar`, `uncompressed`, `alpha`, and with the Video profile `avc420`, `avc444` and `avc444v2`): the payloads relayed, their bytes, and the largest one. Only codecs seen are listed |
| `gfx.commands` | The fills, copies and cache commands seen: `solid_fill`, `surface_to_surface`, `surface_to_cache`, `cache_to_surface`, `evict_cache`, `delete_encoding_context`, and `map_surface_to_scaled_output` (Windows Server 2019 and 2022 send it) |
| `gfx.cache` | The bitmap cache at the end: filled slots, and their bytes |
| `gfx.unframed`, `replaced` | Drawing commands that came outside a frame, and surfaces the host made again under an id in use. Both are relayed |
| `gfx.wire_bytes` | The graphics channel's bytes as the host sent them, compressed |
| `gfx.epochs`, `readvertises`, `resets`, `unreset`, `clear_resets`, `closed` | The `Epoch`s, the first included; the re-advertises sent (`--epoch`); the resets the host made, in the channel or by opening it again; the confirms after the first that no reset followed, and the ClearCodec payloads given `FLAG_CACHE_RESET` after one (the host started its V-bar storage again unsaid); and the times the host closed the graphics channel after it opened |
| `gfx.queue_depth`, `suppressed`, `suppress_outputs` | A session's flow-control counts (the last and the largest `queueDepth` its acks carried, whether the host's output is suppressed, and the Suppress Output PDUs sent). A probe's are 0 and false |
| `epoch` | Null without `--epoch`. `readvertised_ms`: from the pipeline's opening to the re-advertise (null if the watch ended first). `confirm_ms`: from it to the host's confirm, and `caps` the version that confirm names. `reset`: true when the host reset (a `ResetGraphics` followed the confirm), false when it confirmed and drew on, null when nothing came. `repaint_ms`: from the re-advertise to the new epoch's first frame, null without a reset. `profile`: the profile the re-advertise asked as (`--epoch-profile`), and `avc` whether the confirm allows AVC (it has no `AVC_DISABLED`); both null when no confirm came |
| `window` | Null without `--window`. `held_at_ms`: from the pipeline's opening to the hold. `held_ms`: its length. `w`: the most frames unacknowledged at any moment of it. `stalled`: true when it ended because the host stopped sending for 1 s (the host waited: `w` is its window), false when it lasted 3 s. `resumed_ms`: from the release to the next frame, null if none came |
| `decode_ms` | By codec (`planar`, `clearcodec`, `progressive`, `h264`): how many payloads were decoded (of the last 1,000), and their decode times in ms |
| `picture` | The desktop drawn: its size, and the SHA-256 of its RGB bytes. Null if no frame ended |
| `sandbox` | The sandbox applied: `landlock` `full` or `partial`, and `namespaces` `user,net`, or `none (ERRNO)` where the host forbids unprivileged user namespaces |
| `files` | The files written, by name. `record` is `gfx.sgfx` with `--record` |

**Reading it for a host that doesn't work.** The probe exits 0 when `ended` is `time`. Otherwise
it exits 1 with `salsa rdp probe: ENDED: DETAIL` on stderr, and the report is written all the same:

| `ended` | It means |
|---|---|
| `time` | It watched for `--seconds`: the host's graphics are relayed and decoded |
| `closed` | The host closed the connection first: it logged the account off, say |
| `signed_in_elsewhere` | The account signed in from somewhere else, which took its desktop: Windows gives an account one at a time |
| `unsupported` | The host sent something Salsa doesn't relay yet. `detail` names it: a codec never advertised, a payload over 16 MiB |
| `protocol` | The host sent something Salsa's checks refuse. `detail` names the command and the rule. On a Windows host this is a finding worth reporting, with the recording |
| `display` | A codec payload didn't decode, or a display rule broke. `detail` names the rule. The same |
| `certificate_mismatch` | The host's certificate isn't the pin. `detail` holds the SHA-256 it presented |
| `auth_failed` | The host refused the login: the user or the vaulted password |
| `target_unreachable`, `target_closed`, `target_unsupported`, `target_protocol` | Before the graphics pipeline opened: no connection within 10 s, or no pipeline within 15 s; the host closed it; the host offers no NLA or no graphics pipeline; or its connection sequence broke |

**Whether a host sends H.264.** With `--profile video` the summary's `profile:` line says what the
host made of it, and an `h264:` line follows when H.264 came; the exit status doesn't change, since
a host that sends no H.264 is a finding, not a failure. Windows Server 2025 with the AVC group
policy, in 15 s of the test workload:

```sh
salsa rdp probe win1 --seconds 15 --profile video
# …
# codecs: avc444v2 169 (525682 bytes)
# profile: video (the host allows AVC)
# h264: avc1.4d401f, 169 views (2 IDR)
```

Windows' software encoder sends the main view only, so views equal payloads; its codec string is
`avc1.4d401f` (Server 2016: `avc1.42c01f`, as AVC444, with both views in one frame). The same
host without the policy prints
`profile: video (the host allows AVC)`, Text's codecs and no `h264:` line: its sessions get Text's
codecs even on a Video server. `profile: video (the host declined AVC)` is a host whose confirm
has `AVC_DISABLED`, and a probe without `--profile` says `profile: text`. In a build with the
`h264` feature `desktop.png` is drawn from the
H.264's main view, as `salsa frame` draws it; in any other the probe counts the views and draws
none, so `desktop.png` lacks the regions H.264 covered (all of it, where the host sends the whole
screen so). A recording made with `--record --profile video`
replays with `salsa-dev gfx replay FILE --profile video`.

**Whether a host resets in-channel.** With `--epoch` the summary gains one line. A host that
doesn't reset is a finding, not a failure: the line alone doesn't change the exit status. On
Windows Server 2025 (2019 and 2022, which confirm 10.6, print the same `epoch:` line):

```sh
salsa rdp probe win1 --seconds 12 --epoch
# …
# epoch: no in-channel reset (10.7 confirmed, then drawing went on)
# ended: time
```

- **`epoch: no in-channel reset`** is a host that confirmed the re-advertise and sent no
  `ResetGraphics`: its sessions' `Epoch`s are ARC reconnects. On Windows Server 2025 the
  probe then draws on to its end (`ended: time`), as a session with forced `Epoch`s goes on. The
  report's `epoch` has `"reset": false` and the confirm's time, `gfx.unreset` is 1, and
  `gfx.clear_resets` is 1 once a ClearCodec payload came after the confirm.
- **`epoch: no answer`** is a host that confirmed nothing before the watch ended: Windows Server
  2016, whose probe runs to its end (`ended: time`). GNOME Remote Desktop prints it too, with
  `ended: protocol`: asked as Text, it refuses the reactivation.
- **`epoch: reset in-channel (10.7), repainted in 74 ms`** is a host that resets: the patched
  shadow server `just dev-ssh` runs, and GNOME Remote Desktop asked as Video (`--epoch-profile
  video`). The report's `epoch` has `"reset": true` and `repaint_ms`, and
  `gfx.epochs` is 2 with `gfx.resets` 1.

The probe stores what followed (see "Profiles, `Epoch`s and the probe's stored readiness"): a
target's sessions get forced `Epoch`s for the profile they run once it was asked, in-channel where
it printed `epoch: reset in-channel`, and by an ARC reconnect where it printed no reset or no
answer, as every Windows Server does ("Tested hosts", above). A recording made
with `--record --epoch` replays to the same frames and `Epoch`s.

With `--epoch-profile` other than `--profile`, the epoch line ends with what the host made of the
changed flags: `; asked as video: the confirm allows AVC`, or `; asked as video: the confirm keeps
AVC_DISABLED`.

**A host's window (W).** With `--window` the summary gains one line:

```sh
salsa rdp probe win1 --seconds 12 --window
# …
# window: 11 frames unacknowledged, then the host waited, resumed in 47 ms
```

`window: W frames unacknowledged, then the host waited` is a host that stopped sending at W, as
every Windows Server does at 11 (GNOME Remote Desktop at 6). `window: W frames unacknowledged in
3000 ms, and the host didn't wait` is one that kept sending through the whole hold, as FreeRDP's
shadow server does, and `, no frame after the release` one that sent nothing more before the
watch ended. **W needs a moving screen:** the hold can't tell a host that waits from one with
nothing to draw, so a W below what the host sends in about half a second (`frames` over `seconds`,
divided by two) is a still screen, not a window. One reading has no explanation: one run
measured W 1 on both Server 2016 cells, in probes that drew 128 and 192
frames in 12 s. The record, five probes of a fresh Server 2016 and the later runs all
measured 11.

A report written before the graphics pipeline opened has `seconds` 0, `fps_max` 0, an empty
`decode_ms`, and null for `connect_ms`, `first_frame_ms`, `desktop`, `gfx` and `picture`.

**Recordings.** With `--record`, the probe also writes the graphics channel's messages, as the
host sent them, to `gfx.sgfx`. **A recording holds what was on the screen** while the probe
watched: treat it as you would a screenshot of the host, and keep it where its `0600` mode means
something. Only the probe's `--record` writes one; a session never records the channel's raw
bytes. To look at one, or to send it with a report of a host that failed:

```sh
salsa-dev gfx replay win1-probe/gfx.sgfx --png /tmp/win1.png   # the summary again, and the picture
salsa-dev gfx replay win1-probe/gfx.sgfx --json                # ended, detail, gfx, picture, …
```

`salsa-dev` is the developers' tool, built with the repository (`cargo build -p salsa-dev`). A
replay runs the recording through the code a session runs, so a host that fails in a session fails
the same way in the replay.

## Keyboard and clipboard

A desktop in the page, VNC or RDP, takes any text you can type, and shares text with your own
clipboard.

**Typing.** Click into the desktop and type. On a VNC desktop a key goes as the character it
types, so your own keyboard layout decides what arrives.

- **On a VNC server that takes QEMU's Extended Key Event** (QEMU's own, and TigerVNC's) a key
  goes with the physical key that typed it too. QEMU types the physical key, in the guest's
  layout: set the guest's layout to yours, as for a keyboard plugged into it.
  TigerVNC's Xvnc types the character, as before, unless it runs with `-RawKeyboard`.
- **The lock keys follow yours** on a VNC server that reports its keyboard's lights (QEMU's and
  TigerVNC's): when the desktop takes the keyboard, and before a key once Caps Lock, Num Lock or
  Scroll Lock on the server differs from yours (another viewer, or a program, changed it), Salsa
  presses that lock key on the server to set it back.
- **x11vnc types a character only if the X keyboard has a key for it,** unless it runs with
  `-add_keysyms`, which adds one for each character it is sent: without it, a character the
  keyboard lacks (`é` and `€` on a US one, and composed text) doesn't arrive, and nothing says
  so. Start x11vnc with `-add_keysyms`.

- **Composed text** reaches the desktop too: what an IME, an emoji picker or a dead key produces
  comes through a hidden text field in the desktop view, and is typed one character at a time.
- **A character that needs Shift and comes without it** (`$`, `(`, a capital), as an on-screen
  keyboard or a browser automation tool such as Playwright sends it, is typed with Shift around
  it, in either mode below and on VNC: not as the bare key under it (`4`).
- **An RDP desktop has two modes,** and **Keyboard layout** in the app's **Preferences** chooses
  between them. The layout is fixed when the session opens: a change applies to the next one.
  - **Physical mode** sends the physical keys (scancodes), and the host's own layout turns them
    into characters, as it would for a keyboard plugged into it. The session connects with your
    layout, so Windows loads it, and programs that read keys rather than characters work. It types
    exactly what your keycaps say only when the host's layout is yours, which connecting with it
    asks for.
  - **Translated mode** sends characters: Salsa finds each one's key in the host's layout (US)
    and presses it. A character that layout lacks (`é`, `日`, `😀`), or one whose Shift state
    isn't the host's, goes as a Unicode event instead, which Windows types as it is. A host that
    doesn't advertise Unicode events gets none, and FreeRDP's shadow server ignores them.
  - **Automatic, the default,** detects your layout in Chrome and Edge (from
    `navigator.keyboard.getLayoutMap()`) and types in physical mode with it. Where nothing is
    detected it types in translated mode: in Firefox and Safari, which can't tell, and on a layout
    it doesn't know, which includes a Mac's layouts (macOS reports some keys differently). Choose
    your layout in Preferences to type in physical mode there anyway, or **Translated (any
    layout)** to always type in translated mode.
  - **Eight layouts:** English (US), English (UK), German, French, Spanish, Italian, Swedish and
    Japanese (JIS, which connects as a Japanese 106/109-key keyboard). Another layout types in
    translated mode, with the host on US.
  - **The old page's `?keyboard=physical`** and **`?keyboard=translated`** are gone with it: the
    app takes the mode from Preferences alone (a layout is physical mode with it).
  - **Windows keeps a session's layout.** The layout a session connects with applies when Windows
    logs the account on. Opening the desktop again while that session is still logged on (a
    closed tab leaves it disconnected, and Windows gives the account the same session back)
    keeps the layout it logged on with, whatever the new page names. Physical mode then types
    by the session's layout, and translated mode, which presses keys as US places them, mistypes
    on a session that logged on with another layout: German's `z` comes out as `y`. So after
    changing the mode, the layout or the browser, sign the Windows session out (Start, then sign
    out) and open the desktop again.
  - **A session you join or take over** (a join link, an agent's session you watch) is typed in
    translated mode: the page doesn't know the layout it opened with.
  - **The lock keys are synchronized:** each time the desktop takes the keyboard (a click into
    it, or coming back to the window), the page sends the host your Caps Lock, Num Lock and
    Scroll Lock, so a Caps Lock you changed elsewhere is right on the desktop too.
  - Composed text goes as text in both modes, and the session's details show its mode:
    `Keyboard: Physical, German`, `Keyboard: Physical` or `Keyboard: Translated`.
- **AltGr works on Windows browsers.** Windows reports AltGr as Control plus Right Alt; the page
  tells the two apart (a Control followed within 50 ms by Right Alt is AltGr) and sends AltGr
  alone, so a German AltGr+Q types `@` instead of arriving as Ctrl+Alt+Q. A Control pressed alone
  on Windows reaches the desktop up to 100 ms later, or at once with the next key.
- **Cmd as Ctrl** (in Preferences: Automatic, On or Off) sends the Cmd key (the Windows key on
  other keyboards) as Control. It is on by default on a Mac, so that Cmd+C, Cmd+V and Cmd+Z do
  on a Windows or Linux desktop what they do on the Mac, instead of reaching it as the Windows key.
  Only the key changes: Cmd+V still pastes your own clipboard first. On a Mac the page also lets
  go of keys pressed while Cmd was held when Cmd is released, since macOS never says they were.
  The toolbar's **Win** button still sends the Windows key.

**Keys your browser keeps.** A toolbar above the desktop has five buttons: **Ctrl+Alt+Del**,
**Win**, **Alt+Tab**, **Paste** and **Full screen**. The first three send their keys to the
desktop, which your own machine or browser would otherwise take.

- **Ctrl+Alt+Shift+Enter gives the keyboard back to the page.** The desktop takes every key,
  Tab included, so this chord is the way out without a mouse: focus moves to the toolbar's first
  button, and from there Tab leaves the desktop like any other part of the page. In a terminal the
  same chord moves focus to the session's Close button. In full screen it leaves full screen
  first.
- **The page asks before it is left** while it controls a desktop: Ctrl+W, Ctrl+T and Ctrl+N
  belong to the browser and can't be sent to the desktop, so a slip of the hand asks first
  instead of ending the session. In full screen on Chrome and Edge they do reach the desktop.

**Full screen.** **Full screen** in the toolbar fills the screen with the session: its bars and
toolbar at the top, on black, and the desktop below them at its own size (it keeps its size,
scrolling if it is larger than the screen). The button then reads **Exit full screen**.

- **Chrome and Edge lock the keyboard** in full screen: Esc, Alt+Tab, the Windows key, Ctrl+W and
  the browser's other shortcuts reach the desktop instead of your browser or system. **Hold Esc
  for two seconds** to leave full screen; one press of Esc goes to the desktop.
- **Firefox (151 and later) and Safari (26.4 and later, on macOS)** lock the browser's own keys
  in full screen, but not your system's: Cmd+Tab, Alt+Tab and the Windows key still go to your
  system. Holding Esc leaves full screen there too. Other browsers give the desktop the whole
  screen without a lock, and Esc leaves at once.
- **Ctrl+Alt+Shift+Enter** always leaves full screen, and so do the button, the session's end and
  another person taking control.

**The clipboard carries text, and on RDP HTML and images.**

- **Paste with the browser's own chord:** Ctrl+V (Cmd+V on a Mac), Shift+Insert, or the browser's
  menu. The page sends your clipboard to the desktop first, then the keystroke, so the
  desktop's program pastes what you copied. No permission prompt appears.
- **HTML and images (the rich clipboard)** cross with the text, both ways, on an RDP desktop:
  formatted text copied in a browser or Word pastes formatted into WordPad or Word on the
  desktop, and a screenshot or a picture copied in Paint reaches your clipboard as an image.
  The gateway's RDP process makes the formats Windows uses ("HTML Format" and `CF_DIB`) from
  the browser's (`text/html` and `image/png`) and back, in its sandbox: it strips the HTML of
  anything that fetches or acts (scripts, `file:` links, `\\server\share` paths, a web
  image's address, any style with a URL), as pasting such HTML could send your Windows
  credentials to another machine; and it reads an image only up to 3840 × 2160 pixels (a
  larger one, a 5K screenshot, is left out of the paste before Windows is offered it: "Left out
  the image: it is too large for this target"). A VNC desktop takes the text of a rich paste,
  and an image alone gets "Left out the image: this desktop can't take it". Where your browser
  refuses to write an image or HTML, the toast's button writes every format.
- **A format that can't cross is left out, and the rest goes:** an image over the target's
  limit, HTML over 1 MiB, or a format the target doesn't take. The toast names the format left
  out for its size ("Left out the image: …"), or the one refused when nothing was left
  ("Blocked: this target doesn't accept pasted images"); a format the target doesn't take
  beside one it does is left out silently, as its settings ask.
- **Text copied on the desktop reaches your clipboard.** After a copy keystroke (Ctrl+C, Ctrl+X,
  Ctrl+Insert) the page waits up to two seconds for the desktop's text; a copy that copied
  nothing leaves your clipboard as it was. Text copied another way (a menu, a mouse selection in
  an xterm) is written when it arrives.
- **A toast asks for a click** where the browser refuses the write, which it may when the page
  has had no keystroke or click of yours for a while: "The desktop copied text." Its **Copy it
  here** button writes the text.
- **A toast says why** when a transfer is refused: the target's policy, the
  size, a desktop that copies more than twice a second, or a desktop with no clipboard at all.
- **Paste from this computer**, in the session's menu, is for a device whose browser chord can't
  paste (a tablet, or a browser menu that doesn't reach the page). It reads your clipboard, its
  text, HTML and image (the browser asks once for permission to read it), sends it to the
  desktop as a paste does, then presses
  Shift+Insert, which pastes in Windows' edit fields and consoles and in X programs. "Your
  clipboard has no text" when there is none, "Blocked: the browser didn't let the page read your
  clipboard" when the permission is refused, and the size toast for a format over its limit
  (text or HTML over 1 MiB, an image over 8 MiB), which is left out while the rest is sent. The
  target's policy decides the paste as it decides any.

**The policy is per target.** `salsa target add` takes four flags for a `vnc` or `rdp` target (an
`ssh` target refuses them), `--dev`'s config the keys `clipboard`, `clipboard_max_bytes`,
`clipboard_formats` and `clipboard_max_image_bytes`, and the API a target's `clipboard`:

```sh
salsa target add win1 --kind rdp … --clipboard both|to-remote|from-remote|off \
  --clipboard-max-bytes 65536 --clipboard-formats text-html-image \
  --clipboard-max-image-bytes 4194304
```

- **`--clipboard`** says which directions carry text: `both` (the default), `to-remote` (you may
  paste in, and nothing comes out), `from-remote`, or `off`. With `off` an RDP session has no
  clipboard channel at all.
- **`--clipboard-max-bytes`** is the most UTF-8 bytes one transfer's text, or its HTML, may
  carry: 1 to 1,048,576, the default.
- **`--clipboard-formats`** says which formats cross: `text`, `text-html`, `text-image` or
  `text-html-image`, the default. `--clipboard-formats text` keeps the clipboard to
  text alone: the gateway leaves the other formats out of every transfer, and an RDP session
  never asks the desktop for them.
- **`--clipboard-max-image-bytes`** is the most bytes of one transfer's image, as a PNG: 1 to
  8,388,608, the default. An image over it is left out, with a notice, and the text and HTML
  with it still cross; so is a text or HTML over `--clipboard-max-bytes`.
- The gateway enforces both, for every transfer, and only the session's controller sends or
  receives text: a viewer who joins sees neither.
- **Every transfer is in the audit log:** `clipboard.transferred` with its direction, its
  formats (`text,html,image`) and its size, and `clipboard.blocked` with the reason and the
  formats refused (an image left out of a transfer for its size is an entry of its own beside
  the transfer's). Neither ever
  holds the content, and no log line does.
  `salsa audit list` shows them.
- **Each entry holds each format's HMAC** (`"hmac": {"text": "…"}`): the HMAC-SHA256 of its
  bytes under a key of your installation's own, the same on every node. Holding a leaked text,
  you find the transfers that carried it, on a node, with
  `salsa audit clipboard leaked.txt` (or `-` for standard input): it prints the text's HMAC and
  each clipboard entry with a format of exactly those bytes (a file an editor saved ends with a
  newline the copied text seldom had: `printf '%s' TEXT | salsa audit clipboard -`). It reads the node's
  `keys/instance.key`, so run it as the user `salsa serve` runs as.

**A DLP webhook** decides each transfer, both ways, after the target's own policy. Name it in the
config:

```toml
[dlp]
url = "https://dlp.example.com/salsa/clipboard"   # https only
ca_file = "dlp-ca.pem"   # optional: certificates trusted besides the web PKI's roots
timeout_ms = 2000        # optional: 100–10000
send = "content"         # optional: "content", or "digest" for each format's SHA-256 and size alone
```

The gateway POSTs each transfer as JSON:

```json
{"version": 1, "direction": "to_remote", "session": "…", "target": "win1", "person": "alice",
 "formats": [{"format": "text", "bytes": 5, "sha256": "…", "content": "hello"},
             {"format": "image", "bytes": 1234, "sha256": "…", "content_base64": "iVBOR…"}]}
```

and lets it cross only when the answer is a 2xx with `{"allow": true}`, its end marked by a
`Content-Length` or a chunked body (one that ends by closing the connection, as Python's
`http.server` sends unless told its length, is an error). Anything else refuses it,
and so does an error, a webhook that is down, or no answer within `timeout_ms`: the clipboard
fails closed. The person sees *Blocked: the data-loss check didn't allow this paste* (or *copy*),
and the audit log has a `clipboard.blocked` entry with the reason `dlp`; the gateway's log says
why at `warn` when the webhook didn't answer. While the webhook decides a paste, the keys typed
after it wait, so the paste's keystroke never reaches the desktop before its text: a slow webhook
is felt as typing lag after each paste. A copy from the desktop (a mouse selection is one on VNC)
holds nothing up: your keys and pointer go on while the webhook decides it.

**VNC's clipboard.** With a server that has RFB's Extended Clipboard (TigerVNC does), the text
is UTF-8 in both directions: `héllo ✓ 世界` arrives as it left. What you paste stays with the
gateway until a program on the desktop asks for it, so it is there only while your session is open,
and TigerVNC drops a paste of 262,144 bytes or more without saying so unless it runs with a larger
`-MaxCutText`. On a target whose policy doesn't let text be copied out (`to-remote` or `off`), the
gateway never asks TigerVNC for what the desktop copies: the text stays on the desktop, and you
see *Blocked: this target doesn't allow copying text out*.

With a server that has only RFB's own cut text (x11vnc), the clipboard is Latin-1 text: a character
outside it arrives as `?`, in either direction. x11vnc has two habits of its own: it holds
back what the desktop copies for 15 seconds after a viewer connects, except a mouse selection;
and it needs `X11VNC_AVOID_WINDOWS=never` in its environment to take a paste in the first seconds
of a session. That variable also starts x11vnc's XFIXES cursor at once, and with it the picture
can lag by seconds after a new viewer's first click and keys: `-noxfixes` avoids that, and x11vnc
then draws its own approximation of the cursor. `just dev-ssh`'s `dev-vnc` runs with both.

Text a desktop copies that is over 1 MiB doesn't arrive, from either kind of server: a toast
reads `Blocked: the copied text is too large`, and the session goes on.

**To try it:** `just dev-ssh`, then click `dev-vnc`. `SALSA_DEV_CLIPBOARD=to-remote just dev-ssh`
(or `from-remote`, `off`) sets the policy of every dev desktop. `dev-rdp`'s shadow server
has no clipboard channel, so a paste there says "This desktop has no clipboard". A Windows host
has one.

- **The keyboard on `dev-rdp`:** in Chrome on a US keyboard, with Preferences' Keyboard layout
  on `Automatic (detect the layout)`, `dev-rdp`'s details read `Keyboard: Physical, English (US)`.
  Choose another layout in Preferences, close and open it again: the session's dev stats
  (`curl -sk https://127.0.0.1:8443/api/dev/sessions/ID/stats | jq .keyboard`) show the layout it
  connected with, `{"layout": "de", "klid": 1031, "type": 4, "subtype": 0}` for German, and
  `keys.syncs` counts the lock states sent.
- **The shadow server's log:** `just dev-ssh`'s `dev-rdp` line names it: `; log PATH`. FreeRDP's
  shadow server ignores the client's layout (its X server's US layout makes the characters), and
  Unicode and synchronize events, writing a line for each one it ignores:
  `grep -c x11_shadow_input_unicode_keyboard_event PATH` counts composed text typed in a German
  session (a press and a release per character), and
  `grep -c x11_shadow_input_synchronize_event PATH` the lock states sent. A Windows host acts on
  all three.

## Sound

An RDP desktop's sound plays in the browser. A VNC desktop has none: RFB carries no
sound.

- **How it travels.** The gateway takes the host's sound over RDPSND as PCM, and turns it into
  Opus in 20 ms frames, at 96 kbit/s. Over WebTransport each frame goes as a datagram with a copy
  of the frame before it (RED), so a lost datagram is rebuilt from the next one: about 200 kbit/s.
  Over the WebSocket the frames ride the connection itself, reliable, without the copy: about 100
  kbit/s. The page decodes them off its main thread and plays them through a small buffer that
  follows the network's jitter (40 ms at least over WebTransport, 80 over the WebSocket), and tells
  the host how long each block waits before it is heard, as RDP's Wave Confirms expect. (Guacamole
  sends 16-bit PCM: 1,411 kbit/s.)
- **A host's AAC passes through.** When the browser that opens the desktop decodes AAC (Chrome,
  Edge and Safari do; the page asks WebCodecs), the gateway takes a host's AAC before its PCM and
  sends it on as the host sent it, with no transcoding: Windows Server 2025 offers it, and picks a
  rate between 16 and 192 kbit/s for each block (about 96 kbit/s on a quiet link). The page decodes
  it and resamples it to 48 kHz. A browser that joins such a session without AAC hears nothing
  while the host sends it; a host without AAC, or a browser that opens the desktop without it,
  gets Opus as above.
- **Mute.** **Mute sound** in the session's menu silences the page (the host keeps playing), and is
  checked while it holds. Whether a new desktop starts muted is Preferences' **Sound in new
  desktops**, kept with your account. A viewer (a join link) hears the sound too, and can mute it.
- **The session's details' `Sound`** says what the sound does: `None` until the first sound
  arrives, then
  - `Playing`;
  - `Muted`;
  - `Click the desktop to play`: the browser held the page's sound until a click, as browsers do
    for a page that opened a desktop without one (a join link opened at load). A click on the
    desktop starts the sound.
- **What has no sound:** an agent's session takes none from the host, and no session takes any from
  an rdp target whose sound is off: **Sound** Off in the admin's form, `salsa target add …
  --audio off`, `audio = "off"` in its `[[target]]` table, or Guacamole's `disable-audio` brought
  in by the import. The gateway then joins no sound channel (neither RDPSND's static channel nor
  its dynamic ones), so whoever opens it hears nothing, whatever their Mute says: the Session
  menu has no Mute, and the details' `Sound` stays `None`.
- **Windows hosts** send their sound only to a client that also joins device
  redirection (RDPDR), and then on RDPSND's dynamic channels (`AUDIO_PLAYBACK_DVC` and
  `AUDIO_PLAYBACK_LOSSY_DVC`) rather than its static one. So a person's session joins RDPDR,
  announcing no device: no drive, printer, port or smart card reaches the host. The gateway takes
  the host's sound on whichever channels it uses. Windows Server 2025 starts it a few seconds after
  the logon, and offers AAC, PCM and ADPCM; the gateway takes AAC for a browser that decodes it,
  else PCM.
- **Recordings hold the sound**: every Opus frame the gateway made, or AAC block the
  host sent, whether or not a browser asked for it, and the page's player plays it with the
  picture at 1× (not at other speeds). The recording's video (its MP4) carries it too: Opus, or
  AAC as an `mp4a` track.
- **The host's formats.** The gateway takes the host's AAC (for a browser that decodes it) and its
  16-bit PCM, nothing else. The session's dev stats
  (`curl -sk https://127.0.0.1:8443/api/dev/sessions/ID/stats | jq .audio`, in `--dev`) list
  what the host offered (`offered`, each `{"tag", "channels", "rate", "bits"}`; tag 41222 is
  AAC), whether the opener's browser plays AAC (`aac`), the format it sends (`format`), whether the
  gateway had to assume the host's Training (`assumed_training`, true with FreeRDP's own
  servers), the waves taken and confirmed, the frames sent (`frames`, of which AAC `aac_frames`),
  and the page's last reported delay (`delay_ms`). `audio_out` counts the frames sent as
  datagrams, on the stream, and dropped, the AAC frames a viewer without AAC missed
  (`unplayable`), and the viewers that asked for sound.

**To try it:** `just dev-ssh`. Its `dev-rdp:` line ends with `; audio FIFO`, the FIFO the local
desktop's shadow server plays sound from, and the `dev-rdp's sound:` line gives the command that
plays a tone into it: `target/debug/salsa-dev tone --out FIFO --hz 440 --ms 30000`. Open `dev-rdp`
in the browser and run it: a 440 Hz tone for 30 s. (`SALSA_DEV_RDP_RESET=0 just dev-ssh` runs the
stock shadow server, which has no sound source.) Its server offers PCM, so the page gets Opus;
`SALSA_DEV_RDP_AAC=1 just dev-ssh` makes it offer AAC as Windows does, and the session's dev stats
then show `format.tag` 41222 and `aac_frames` growing while the tone plays.

## Agents on desktops

An agent sees and drives a `vnc` or `rdp` desktop as it runs commands on an `ssh` target: over
MCP (`session_open`, `observe`, `act`) or the REST API (`POST /api/v1/sessions`, then
`…/observe` and `…/act`).

**Opening.** `session_open` on a vnc or rdp target opens a desktop session for the agent, with
the target's password and recording as a person's desktop has, and returns the screen as a PNG
image (a JPEG when the PNG is over `max_bytes`, below) with the session's handle. REST's `POST /sessions` answers as for an ssh session; the
client then calls `observe` for an image. The session answers once its first picture is drawn
and the screen has settled: 300 ms without a change (2 s on a Windows server, whose first logon
shows still screens after it logs on), with no Progressive tile still being refined, Windows'
logon done and not a screen of one colour (see "Settling", below), taking the screen anyway 10 s after the first picture (`settle.settled: false`); with
no picture within 10 s of connecting the open fails with `target_unavailable`. The agent itself has no clipboard. A person can watch it,
and take it over, with the clipboard while they hold it: see the next section.

**Idle sessions suspend.** An agent session (desktop or terminal) with no call for
`idle_ttl_ms` (10 minutes by default), while the agent holds it and no one watches it (a page's
Watch, or an MCP host's live view), suspends:
its connection to the target ends (and a desktop's display processes and its place in the frame
budget), the audit says `session.closed` `suspended`, and it keeps its handle, its steps and its
jobs, which keep running on the target. The agent's next call on it reconnects it first (a new
session id, `session.opened` with the same handle), and its MCP result ends with `resumed=true`
(over REST, the first success carries `Salsa-Resumed: true`; see below); an
`act` on an observation from before is `stale_observation`. A reconnect that fails answers the
call's error and leaves the session suspended; one whose target is gone ends it. A session
suspended for a day ends. The app's Inbox says so in a suspended session's row ("Suspended after
idling"), and its Watch reconnects it first, as the agent's next call would. A session whose
connection to its target is lost (a sandbox its provider paused, a machine that restarted)
suspends the same way at once, rather than ending: a call that was waiting on it answers
`target_unavailable`, the server's log says the session `lost its connection`, and the next call
reconnects it. The Inbox's row says which: "Suspended: its connection to the target was lost"
(`GET /me/agent-sessions` has each session's `suspended_reason`, `idle` or `lost`).

**The image profile.** `image: {width, height}` at open (each 200 to 2000; default 1366 x 768)
is the largest image the session returns, fixed for the session: the screen is scaled down into
it, keeping its aspect, never up. An RDP session asks its server for that size (the width rounded
down to even), so its images are its screen; a VNC desktop has the size its server has.

**Coordinates.** `act` (and `observe`'s `region`) take `space`:
- `image`, the default: the pixels of the session's whole-screen image, as `session_open`,
  `observe` and `act` return it. A region's image has its own pixels, which `act` never takes.
- `screen`: the desktop's pixels.
- `norm1000`: 0 to 999 on each axis, whatever the size.

**`observe`** returns the screen again: all of it, or a `region` (in `space`) at full detail;
`if_changed_since: FRAME` leaves the image out while the screen is unchanged since that frame;
`max_bytes` caps the image: a PNG over it comes as a JPEG (`mime_type` `image/jpeg`, from the
stills' encoder at falling qualities), and one over it as a JPEG too is left out; `draw_cursor`
draws the pointer's last position as an arrow. A busy screen (photos, a video) at a large profile
can pass the default cap, 3 MiB, as a PNG, and so comes as a JPEG with no `max_bytes` at all:
send each image with its `mime_type`.
Each observation says its `frame`, the screen's size, the region, the pointer and why an image was
left out. `settle` (the same members as `act`'s, below; `until` `quiet` by default) waits for the
screen to settle first; it waits out what is already animating unless that is in `ignore`
(`active_regions` show where).

**Whether the desktop still answers.** A VNC server that has stopped with its connection open looks
like a calm screen. So an agent's look asks it for one pixel, and waits for the answer (3 s at most)
only when the last one is older than ten seconds. Without one, `silent_ms` says how long the
desktop hasn't answered, and the picture is the last one, which may be old. It is null for a desktop
that answers, and always for RDP, which has no such question: a stopped RDP desktop isn't told apart.

**Events and active regions.** Every observation (the open's, `observe`'s, `act`'s) carries
`events`: `unsolicited_change` (a rectangle of what changed on the screen since the session's last
observation without the agent's own acts) and `display_changed` (the screen has a new size, and
the new whole-screen image's), each reported once, by the next observation; the open's carries
none. `active_regions` are the rectangles that change by themselves now (3 or more changes outside
the agent's acts in 3 s: a video, a clock, a blinking caret), each with its rate in `hz` (on a
desktop that is `paced`, below, as last measured, every 10 s or so). What
still blinks so is no `unsolicited_change`. The summary line ends with `settled=`, `waited_ms=` (how
long the settle waited, where there was one) and `events=`.

**`act`** runs 1 to 32 actions in order: `move`, `click` (button, count), `down` and `up`, `drag`
(a path, with a pause at each point), `scroll` (wheel notches), `key` (a chord such as
`ctrl+shift+t`), `key_down` and `key_up`, `type` (text) and `wait`. Nothing runs unless every
action is valid, and what the act still holds at its end (keys, buttons) is released, also when
its client goes away or the agent is killed. A session's acts run one at a time. Then `return`:
`screenshot` (the default) returns the screen once it has **settled**; `crop` returns the area
around the pointer, settled alike; `none` returns nothing and doesn't wait.

**Settling.** `settle: {until, min_ms, quiet_ms, timeout_ms, ignore}`, every member optional,
says what settled means. Changes are found on 64 x 64 tiles of the decoded screen, timed from the
act's last input:
- `until`: `change_then_quiet` (an act's default) waits for a change, then `quiet_ms` (default
  300) without one; `quiet` waits for `quiet_ms` without a change; `change` answers at the first
  change. `min_ms` (default 0) is the least wait.
- A Windows Progressive tile that is still being refined holds `quiet` until its final pass, or
  2 s after its last pass.
- A screen of one colour (every whole 64 x 64 tile alike, as Windows' black screen while it logs
  on or reconnects) is never settled, whatever `until` says: the settle waits for it to be drawn,
  or answers `settled: false` at the timeout. Nor is a Windows session's screen before Windows
  says its user is logged on (RDP's logon notification, at most 60 s after it connects): its
  logon screens (Welcome, Applying user settings) stand still for seconds.
- Animations that were already running before the act (a video, a clock, a blinking caret) don't
  hold it; one the act starts does. `ignore` lists up to 16 more rectangles (in `space`) to leave
  out.
- At `timeout_ms` (default 2,000; clamped to the call's wait cap less the act's own waits) the
  screen is taken anyway, with `settle.settled: false`. A slow program needs a longer
  `timeout_ms`; the `wait` action is still there for a fixed pause.
- Settled means no change for `quiet_ms`, not that the program has finished: a busy host that
  pauses longer than that between parts of one repaint (Windows under heavy load, say) can answer
  `settled: true` before the last part. Raise `quiet_ms` for such a host.

The observation's `settle` says `until`, `settled`, `changed` and `waited_ms`.

**Stale screens.** Over MCP, the first act after the agent last looked at the screen (an
observation returned in its lane: `session_open`'s, `observe`'s, an `act`'s) runs only if the
screen under its targets is as the agent saw it: the tile under each point it names (each `x, y`,
each drag point, or the pointer for a click without one), less its `settle.ignore` and the active
regions, once the screen has stopped changing (at most 300 ms). A tile the agent's looks saw
blinking (a caret) that stopped in its other state is as the agent saw it. Otherwise nothing runs, and the
call fails with `stale_observation` (retryable) and the new screen, which the agent looks at
before it acts again; the acts after the first aren't checked. A change of the screen's size makes
every act stale, until the agent has seen the new screen. REST acts aren't checked (REST has no
steps).

**Typing.** On VNC each character goes as its keysym, which x11vnc types whatever it is
(`method_used: keysym`). On RDP to Windows each goes as a Unicode event, so the text is right in a
session whose person signed in with another keyboard layout, which Windows keeps (US keys would
type `yebra` for `zebra` on a German one). On other RDP servers a character the US layout has goes
as its key (with Shift where it needs it), and one it lacks as a Unicode event, which FreeRDP's
shadow server ignores. `method_used` is `scancode` when every character went as a key, `unicode`
when none did, and `mixed` otherwise (Return and Tab always go as keys). A `key` is always keys,
placed as on a US keyboard: on a German session `ctrl+z` presses the key that types `y` there.

**The policy** decides every call: `observe` as the action `observe`, and `act` as `keyboard`
when it presses a key or types, else as `pointer`, with the act's summary (such as
`click 960,540 left x1; type "ls\n"`, in screen pixels) as `context.command`. The built-in
policy's `confirm-prod` holds `pointer` and `keyboard` on targets tagged `prod` for the user's
confirmation, and shows the summary on the confirmation; `observe` isn't held. An action without
x, y acts where the pointer is when the call is checked, which the summary names, and the act
moves there first; a confirmation is for that summary, so if the pointer has moved by the time
the agent repeats the call, it names another position and waits for its own confirmation.

**The window an act is in.** An act's decision also knows the title of the window it is in as it
is decided, as `context.window`: such as `Submit CHG0001 for approval · Change desk -
Chromium`. A policy can then hold one page of one application, whether the agent presses its
shortcut or clicks its button, and leave the rest of the desktop alone, where tagging the target
`prod` would hold every act. Salsa reads the title from the desktop's X server, so for a Linux
(or other X11) desktop whose display you name, by the target's name, in the config file (both
modes), or, for a Windows desktop, from a reader you install there:

```toml
[x_displays]
desk = ":3"                    # served from Salsa's own machine: its socket is /tmp/.X11-unix/X3
lab-desk = "lab-ssh:1"         # display :1 of the machine the ssh target lab-ssh reaches
win-desk = "win-ssh:windows"   # the Windows desktop of win-ssh's account, from its window reader
```

**A desktop on Salsa's own machine** (`":N"`): Salsa connects to the display's socket with no
authorization, so the X server must accept local clients without a cookie (Xvfb and x11vnc as
`salsa-dev testenv vnc` starts them do).

**A desktop on another machine** (`"SSH_TARGET:N"`): add an ssh target for the same machine, as
the account whose desktop it is (the one the VNC server runs as), and name it before the display.
When an agent opens the desktop, Salsa also opens an agent session on the ssh target, as the same
agent (audited as one, with the desktop session's handle, recorded, and ended with the desktop
session); the agent needs no role on the ssh target, and the session runs only Salsa's own reader,
never the agent's commands. For each act it runs `python3` there, which connects to the display's
socket (`/tmp/.X11-unix/XN`) and passes the account's X cookie for the display (from
`~/.Xauthority`, as a VNC server's session and `startx` keep it, or GDM's
`/run/user/UID/gdm/Xauthority`), so the machine needs `python3`, which Linux desktops have. Salsa's
certificates never allow forwarding, and this needs none. A read takes a few round trips to the
machine (a held click on a lab machine in AWS, the whole call, took under half a second). A
Wayland desktop has no X server to ask.

**A Windows desktop** (`"SSH_TARGET:windows"`, an rdp target): RDP carries no title, and an ssh
session on Windows can't see a desktop (it runs in session 0), so Salsa's window reader runs in
the account's own session and hands the titles to the ssh session on a named pipe that only the
account may open (and Salsa takes the titles only from a pipe the account, or an administrator,
made). On the Windows machine, with OpenSSH Server running:

1. Add an ssh target for the machine, as the account the rdp target logs in as, and name it
   before `:windows` in `[x_displays]`, by the rdp target's name. Windows' OpenSSH Server trusts
   Salsa's CA as any host does ([above](#targets-and-certificates)): the two lines in
   `C:\ProgramData\ssh\sshd_config`, with their files under `C:\ProgramData\ssh\`, then
   `Restart-Service sshd`.
2. Install the reader, as an administrator, naming that account:

   ```sh
   salsa window-reader > salsa-window-reader.ps1
   scp salsa-window-reader.ps1 ADMIN@WINHOST:
   ssh ADMIN@WINHOST powershell -ExecutionPolicy Bypass -File salsa-window-reader.ps1 -Install -User ACCOUNT
   ```

   It copies itself to `C:\ProgramData\Salsa\window-reader.ps1` and registers the scheduled task
   `SalsaWindowReader`, which starts it at each of the account's logons, hidden, in that session.
   A session already open gets it with `Start-ScheduledTask SalsaWindowReader`, as the
   administrator. As the account, `powershell -ExecutionPolicy Bypass -File
   C:\ProgramData\Salsa\window-reader.ps1 -Check` prints the foreground window's title, or why
   it can't; `-Uninstall` removes it.

When an agent opens the desktop, Salsa opens the agent session on the ssh target as above, and
starts one PowerShell there (about a second, once) that relays each act's question to the reader
and its answer back. The window an act is in is the top-level window at the act's first point,
else the foreground window, as Windows names it (Chrome's ends ` - Google Chrome`). Until the
account has logged on over RDP, or while its desktop is locked, there is no reader or no window,
and the title is `""`. One reader runs per account, so the account should have one RDP session
at a time (Windows Server's default).

An act that starts
with the pointer at a point (a click, a move, a scroll, a drag) is in the top-level window at that
point, the one it clicks in, wherever the pointer was before; any other act (keys first) is in
the window with the input focus, or with no window manager, whose focus follows the pointer, the
window under the pointer. A title is read as the X server holds it: UTF-8, Latin-1, or
`COMPOUND_TEXT` (xterm's, Tk's and Motif's titles outside Latin-1) in the ISO 8859 sets; a title
in a set of two bytes (Chinese, Japanese, Korean `COMPOUND_TEXT`) isn't read. For every other
desktop (one `[x_displays]` doesn't name), and when the read fails (it gives up after
2 s) or the title can't be read,
`context.window` is `""`: a hold by title that must never miss holds `""` too
(`context.window == "" || context.window like "…"`). A title holds a page, not a button: where an
application's submit shares its page with the filling of the form, a hold on that page's title
holds each act there. An act of several steps can reach the page and act on it (a click on its
link, a wait, then its shortcut), so the title is read again where an act's window may have
changed: after a click, a button, a drag, a key or a typed Return or Tab (once the waits that
follow it are over), after a wait (the page an earlier act's click opened may have loaded
meanwhile), and before a pointer action at a point of its own. Where it has changed, the
rest of the act is decided as an act of its own in that window; allowed, it goes on, and held or
denied, the act stops there: its result's `actions` says how many ran, and `stopped` why. A hold
there makes no confirmation: the agent sends what didn't run again, and that act is held as any
is. A key sent before the page it opens has loaded still goes to the page it leaves, and is
decided there. The confirmation shows the window (**In the window:**), and confirms the act
in that window only: the same act in another window waits for its own confirmation.

**Kills, budgets and recordings** cover desktop sessions as they cover ssh ones: a kill ends the
agent's desktop sessions (an act in flight releases what it holds), `[limits] sessions` counts
them and `calls_per_minute` counts `observe` and `act`, and each session is recorded as a desktop
recording that also holds every call and reply byte-exact, the PNGs the agent got included (but
for a live view's `live_view_ticket` calls: "Recordings").

**`Salsa-Resumed`.** Over REST, the first successful (2xx) answer for a session after it resumed
carries the header `Salsa-Resumed: true`, and no other answer has it: the session is a new
connection to the target, so a client looks at a desktop again before it acts. A call that fails
right after the resume leaves it for the next success, and `session_open`'s reuse of a suspended
session's `open_key` says it too. REST and MCP share it: whichever answers the session first after
the resume says it (MCP as `resumed=true`), and the other doesn't. The recording keeps no
response headers, so it isn't there.

**Your own agent loop.** The Python SDK (`sdk/python`, [its README](../sdk/python/README.md))
points a loop written on a vendor's computer-use API at a desktop: `ClaudeComputer` for
Anthropic's computer toolset and the older `computer_20251124` tool, `computer_tool` and
`SalsaMCPServer` for OpenAI's Agents SDK, `GeminiComputer` for Gemini's Interactions API in its
desktop environment. Each sends the model's actions as MCP `act`s at the session's step. Claude's
and Gemini's adapters send one per model turn that has actions (a Claude turn of only
`screenshot`, `zoom` or `cursor_position` sends none), with the turn's first call id as its
`call_id`. OpenAI's sends a computer call's actions at the call's end and at each `screenshot`
action within it, so an unflagged call may be several acts, with no `call_id` (the Agents SDK
gives a `Computer` no id); a call a safety check flags is held whole, whatever its screenshots,
and carries the call's id. Actions over one act's limits (32 actions, 25 s of waits) go as several
acts, `call_id.0`, `call_id.1`, …, never parting a held key or button from its release.
The page watches, pauses and takes over the session as any other, and the model's safety checks
wait in **Confirmations** for the person (who can confirm only for `--dev`'s agent; a service
principal's are refused). No adapter tells the model an action ran that didn't, nor acknowledges
a check whose act didn't run. `sdk/python/examples/` has a loop for each vendor.

**To try it:** `just dev-ssh`, then use `salsa mcp` from an MCP client on `dev-vnc` or
`dev-rdp`; `SALSA_DEV_TAGS=prod just dev-ssh` tags the desktops too, so an act there waits for
the page's confirmation.

## Agent hosts

Which MCP hosts reach Salsa, and how to set each up. A host matrix tested them: the table at the
end is its record, `docs/reports/s8.json`.

**Two ways in.**
- **`salsa mcp`,** on stdin and stdout, for a host that starts its servers as processes. It acts
  as its agent file's service principal (`--agent-file`), or beside `salsa serve --dev` as its dev
  agent (`--state-dir DIR`). It speaks MCP 2026-07-28. A host that opens with `initialize` (MCP
  2025-11-25 or 2025-06-18, as VS Code, Cursor, the MCP TypeScript SDK and Python `mcp` 1.x
  clients do) gets that protocol instead: `salsa mcp` answers `initialize` itself, carries each
  request to `salsa serve` as MCP 2026-07-28, and asks the host to confirm a held call with
  `elicitation/create`. It serves such a host `initialize`, `ping`, `tools/list` and
  `tools/call`, and one that declares MCP Apps (VS Code does) the live view too, as `/mcp` does
  ([Live views in MCP hosts](#live-views-in-mcp-hosts)): `resources/list`, `resources/read`, and
  the two app-only tools.
- **`https://NAME/mcp`,** over HTTP, for hosted hosts, in login mode: MCP 2026-07-28 ([Hosted MCP
  clients](#hosted-mcp-clients)), and 2025-11-25 or 2025-06-18 with a bearer token, for the tools
  alone: no live view, and a held call answers `approval_required`.

**A program that reads `structuredContent`** asks for it: `"salsa/structuredContent": true` in the
request's `_meta`, the header `Salsa-Structured-Content: true`, or `salsa mcp --structured`. An
answer had it unasked before, so an upgrade needs this change in a program that reads it and
isn't built on Salsa's SDK. A host with a model needs nothing: its model gets the text and the picture
([why](guides/agents.md#connecting-another-mcp-client)).

**Setting each host up:**
- **Claude Code:** locally, `claude mcp add salsa -- /path/to/salsa mcp --agent-file
  /path/to/agent.json`, or in a project's `.mcp.json`: `{"mcpServers": {"salsa": {"command":
  "/path/to/salsa", "args": ["mcp", "--agent-file", "/path/to/agent.json"]}}}`. Hosted: `claude
  mcp add --transport http salsa https://NAME/mcp`, then `/mcp` → Authenticate. It asks you to
  confirm a held call with Salsa's URL: open it, and Confirm in Salsa's page.
- **VS Code:** over HTTP, as you ([Connecting another MCP
  client](guides/agents.md#connecting-another-mcp-client)); or, as a service principal, a
  workspace's `.vscode/mcp.json`: `{"servers": {"salsa": {"type": "stdio", "command":
  "/path/to/salsa", "args": ["mcp", "--agent-file", "/path/to/agent.json"]}}}`. Then
  MCP: List Servers → salsa → Start Server, and in Copilot Chat's Agent mode turn salsa's tools
  on. It asks you to confirm a held call with Salsa's URL, as Claude Code does.
- **Cursor:** `~/.cursor/mcp.json`: `{"mcpServers": {"salsa": {"command": "/path/to/salsa",
  "args": ["mcp", "--agent-file", "/path/to/agent.json"]}}}`.
- **Codex:** `codex mcp add salsa -- /path/to/salsa mcp --agent-file /path/to/agent.json`, and, for
  `codex exec`, one setting ([Connecting another MCP
  client](guides/agents.md#connecting-another-mcp-client)).
- **Claude Desktop:** a local server in its `claude_desktop_config.json`, as Claude Code's
  `.mcp.json` above (`salsa mcp`), or the claude.ai connector, which it shares.
- **The OpenAI Agents SDK:** `MCPServerStdio(params={"command": "/path/to/salsa", "args":
  ["mcp", "--agent-file", "/path/to/agent.json"]}, client_session_timeout_seconds=60)` for the
  shell and file tools (its default timeout, 5 s, is shorter than a command may take), or the
  Python SDK's `SalsaMCPServer`; desktops through the Python SDK's `SalsaComputer` ("Agents on
  desktops", above). Its model gets an image as a `data:` URL.
- **claude.ai:** a custom connector with the URL `https://NAME/mcp` ([Hosted MCP
  clients](#hosted-mcp-clients)).
- **The Anthropic MCP connector** (the Messages API's `mcp_servers`): a connector token minted in
  the page, with shell and file tools only ([Connector tokens](#connector-tokens)).
- **Not tried since `/mcp` serves them:** ChatGPT's developer-mode connectors and OpenAI's hosted
  MCP call over MCP 2025-11-25 over HTTP, which `/mcp` didn't speak when they were tested (the
  table below). An agent with a shell of its own reaches targets with `salsa exec` instead (`salsa agent-guide` prints the
  snippet for its instructions).

**Waits.** A call waits at most 25 s (`wait_event`, `shell_run`'s `yield_ms`, `observe`'s and
`act`'s settle); past that the result says `status=running` (or a pending handle), and the agent
continues with `wait_event`. A host whose `clientInfo.name` is `mcp`, the Python `mcp` package's
default (openai-agents' `MCPServerStdio` sends it, with a 5 s read timeout), waits at most
4,000 ms. In the config file (both modes), `[[mcp.client]]` sets one client's cap by its
`clientInfo.name`, `max_wait_ms` from 1000 to 25000, and replaces the built-in one: for a host
whose own tool-call timeout is shorter than Salsa's waits, set its cap below that timeout. The
name is the host's own report, so a cap is a courtesy to it and never a security decision. Admin
→ Settings lists the rows a server started with:

```toml
[[mcp.client]]
name = "mcp"
max_wait_ms = 20000
```

**Tested hosts** (the record is `docs/reports/s8.json`):

| Host | Protocol | Path | Tools | Images | Status | Evidence |
|---|---|---|---|---|---|---|
| Claude Code (local) | 2026-07-28 | salsa mcp (stdio) | all | yes | pass | Claude Code 2.1.308 itself (nixpkgs'), driven by a scripted model; not yet run with its real model |
| claude.ai and Claude Desktop (remote connector) | 2026-07-28 | /mcp (HTTP, OAuth) | all | yes | not_run | not yet run on these scenarios (an earlier run on the hosted path passed: CIMD sign-in, a shell call, a refresh after 17½ minutes) |
| ChatGPT (developer-mode connectors) | unverified | /mcp (HTTP, OAuth) | shell and files first | no | not_run | not yet run |
| VS Code | 2025-11-25 | salsa mcp (stdio), its 2025-11-25 front | all | yes | pass | VS Code 1.142.0's handshake through the front (initialize from "Visual Studio Code" 1.142.0, 10 tools), and the MCP TypeScript SDK 1.32.2's client for every scenario; not yet run with Copilot |
| Cursor | 2025-11-25 | salsa mcp (stdio), its 2025-11-25 front | all | yes | not_run | not yet run in Cursor itself (its MCP client is the TypeScript SDK's: the VS Code row) |
| OpenAI Agents SDK | 2026-07-28 | salsa mcp (stdio), MCPServerStdio | all | yes | pass | openai-agents 0.20.0's MCPServerStdio with Python mcp 2.2.0; not yet run with a real OpenAI model |
| Anthropic MCP connector (API-side) | 2026-07-28 | /mcp (HTTP, connector token) | shell and files | no | not_run | not yet run on these scenarios (an earlier run passed over 2026-07-28: a shell call; fs_write not offered; the next request refused after Revoke) |
| OpenAI hosted MCP (API-side) | 2025-11-25 calls | /mcp (HTTP, connector token) | none | no | not_served | an earlier run: it lists tools over 2026-07-28 but calls them over 2025-11-25 (initialize, then the HTTP+SSE GET) |

## Watching and taking over

A person watches an agent's session live in the app, takes over at any moment, and hands it back.

**Finding sessions.** The app's **Inbox** lists, under the confirmations, each of your agents' live
sessions: since when, the agent, the target, the kind, who is in control (`The agent is in
control.`, `Paused: no one is in control.`, `A person is in control.`) and the agent's request for a
person. A desktop session has a **Watch** button; a terminal session has one per tty job (each
`shell_run` with `tty`) whose program still runs, **Watch COMMAND**. A job without a terminal can't
be watched: `shell_write` reads it.

**Watching.** Watch opens the session in a workspace tab of its own, read-only:
- **a desktop** over V, with the agent's pointer drawn where it is (its X cursor shape, or an
  arrow), at most 30 times a second. The agent's video encoder runs only while someone watches.
  Each of the agent's actions shows over the desktop as it goes, sent to every watcher just before
  its input (SWP's `Act`): a ripple where a click lands (its button and count), a press or a
  release, a drag's path, a scroll's direction, and a chip for the keyboard: a key or a chord by
  its name (`Ctrl+S`), typed text as how many characters (the text never leaves the server), a
  `type_secret` as "typed a secret". Each fades in about a second. Nothing is sent when no one
  watches. **Follow along**, a toggle in the bar, slows the agent while any watcher's tab has it on:
  each click, press, release, drag or scroll (and a `type_secret`'s click) first shows its target
  (the pointer glides there, the spot is marked) and its input goes 600 ms later. The pace is the
  session's, kept by the node that holds it (a watcher on another node reaches it through the
  relay); it ends when the last watcher with it on turns it off or leaves. The agent's calls take
  that much longer, none is refused, and the act's settle and screen binding are as without it.
- **a tty job** as a terminal: a watch session, a terminal session on the job's target logged in
  as your own (your certificate, the target's vaulted password if it names one), that replays the
  job's output from its start and follows it, at the job's size (the tab scrolls when it is
  smaller). While you hold it, the job's terminal fits your tab, as a terminal of your own does:
  resizing the tab resizes the job (its program sees the new size, as `stty size` says), every
  other watcher follows, and the agent's next screen view is at it; the job keeps it when you hand
  back. Another watcher's resize changes nothing. While you hold it, what you type shows at once over a slow link, underlined until the
  job echoes it, as in a terminal of your own (typeahead, above 30 ms of round trip). One watch session serves every watcher of a job, and ends a minute
  (`--session-linger`) after the last one leaves, or as soon as the job ends: its tab says the
  session ended, and the job is no longer listed (its output is in the session's recording).
  A target whose login asks you keyboard-interactive questions (a code after your certificate)
  asks them as a terminal of your own does, in a dialog, when your Watch opens the watch session:
  answered, the tab shows the job. Whoever else clicks Watch meanwhile waits for that answer (it
  is never asked of anyone else, since the session logs in as you); a wrong one fails the watch
  with `auth_failed`, and the tab's Reopen asks again.

**Take over, Hand back, Pause.** A bar above the desktop or the terminal (outside them) says who
is in control, and offers what the lease allows:
- **Take over** gives this tab the keyboard and pointer. The agent's calls on the session fail
  with `control_revoked`; an `act` it was running stops at once and lets go of what it held; a job
  it started keeps running. Only the holder's input reaches the target; when the lease leaves it,
  the keys and button it held are released.
- **On a desktop the holder has its clipboard,** as on a desktop of their own (see "Keyboard and
  clipboard"), under the target's `--clipboard` and `--clipboard-max-bytes`, its transfers audited
  as theirs. No one else has it: another watcher's paste goes nowhere and it gets none of the
  desktop's text, and what the desktop copies while the agent or no one is in control reaches no
  one. When the holder leaves the lease (Hand back, Pause, someone else's Take over, a timeout),
  text they pasted is cleared from the desktop's clipboard before the agent acts again, so neither
  the agent nor the next person can paste it. So it is when the agent's session ends while they
  hold it (its run stopped or closed, the session suspended, the server stopped or restarted):
  the desktop is cleared before the session's connection to it closes. A session that ended where
  nothing could reach the desktop (the server killed, its connection to the desktop lost) is
  cleared by the next: an agent's desktop session, as it opens, clears the text a session's paste
  left on the desktop's clipboard, when the target's `--clipboard` lets text reach it.
- **A click or a key takes over** (the person's `input_takes_over` preference, on by default):
  in a tab watching an agent's desktop that no person holds, a press of the mouse's buttons or a
  key on the desktop is a Take over, and is itself sent nowhere; the next ones reach the target.
  Escape twice within a second is a Pause there. Moving the pointer, a modifier alone and the
  escape chord change nothing, and a desktop another person holds is taken only by Take over.
- **Pause** stops the agent without giving anyone control: its acting calls (`shell_run`,
  writing to a job, `fs_write`, `act`) fail with `paused`, and its reads go on.
- **Hand back** returns control to the agent. Its old steps no longer work (`precondition_failed`,
  as their first number is the lease's count of changes), and `wait_event` with only the handle
  answers `lease_returned` with what the person did (whether they took control, and how many
  keys, buttons and pastes, never which), a new screen on a desktop, and the step to use. An agent
  that got `control_revoked` or `paused` waits that way.

**When the policy asks for a watcher.** A policy can let an agent act on a session only while a
person watches it (`@require_observer`, in "Agent policy and confirmations"). The agent's call is
then refused with `observer_required` until you open the session's Watch tab, and again when you
put that tab out of view: you needn't take over, only watch.

If the holder's tab closes, reloads or loses its network, the lease stays the holder's for
`--session-linger` (60 s by default), so a page whose connection dropped can resume and keep it.
After that the session is paused until someone hands it back.

**A take-over times out.** A holder who sends the session none of their input (no key, pointer
move or paste) for `salsa serve --lease-idle MS` (ten minutes by default; `0` never) hands it back
on their own: the lease goes back to the agent as at a Hand back (`lease_returned`, a request they
took `done`), audited as the lease op `timed_out` by them. A holder whose tab closed is
paused at `--session-linger`, as above, unless `--lease-idle` is the shorter. The session's Close button in the
holder's tab ends the watch and pauses the session at once. The agent's idle TTL doesn't run while
it isn't in control, or while someone watches, and starts afresh at the hand-back. Watch on a
suspended session (see "Agents on desktops") reconnects it first; a session whose reconnect fails
can't be watched until it succeeds. The Inbox row's Pause and Hand back
do the same as the bar's, for a session no one watches.

**Who.** The user the agent acts for (the apps they granted and their connector tokens, and in
`--dev` the dev user), and an admin, for any agent's session. Anyone else's list doesn't have the
session, and their watch or lease is refused as for a session that doesn't exist.
- **An admin** finds every agent's session in **Live sessions**, with **Watch**: a desktop by its
  handle, a terminal session by its newest tty job whose program still runs (one with none has no
  Watch). The watch is the same tab, with the same bar: an admin takes over, pauses and hands back
  as the agent's person does, on a tty job on any target (an admin sets who may use each). Their
  watch is audited as `session.watched` (its owner the agent, its subject the agent's session), and
  their lease changes as theirs. Service principals' sessions act for no user, so no one's Inbox
  lists them: an admin watches and takes them over from Live sessions, and takes a request of
  theirs for a person there. An MCP host that shows apps shows such a session's live view
  without Pause or Take over ("Live views in MCP hosts"), since no one would be told of the
  pause.

**Who else is here**. Every session shows, in a line above its screen, who is attached
to it as soon as there are two or more: `Watching (3): Ann (in control, you), Ann, Bo`, each by
their name (else their email, else their id; `dev` in `--dev`), `(in control)` for whoever holds
control and `(you)` for this tab. When someone starts watching, a toast says so for 5 s: `Ann
started watching`. This holds for every kind of session: your desktops and terminals, your agents'
desktops, and tty jobs' watch sessions. You attach to your own sessions (from another tab or
device, by the join link), you and admins watch your agents' sessions, and an admin watches
yours. No one watches invisibly: every attachment is listed, in Live sessions too (a terminal
agent session's, those watching its tty jobs).
A live view in an MCP host (below) is listed as `NAME (live view)`. Its NAME is the agent's, not
a person's: `dev` in `--dev`, and otherwise the id the agent acts under (an app's is about
`mc-…/for:u-…`), since the view's ticket is the agent's.

**When an agent asks for a person**. An agent that needs you for what it must not or
can't do itself (a sign-in, a second factor, a CAPTCHA, an approval) calls `request_human` with a
kind (`login`, `2fa`, `captcha`, `approval` or `other`) and a reason. Its session pauses at once
(the lease op `request`), and you are told:
- **in the app's Inbox,** in the session's row: Salsa's own sentence for the kind (`The agent asks
  you to sign in.`), then the agent's reason, quoted under `In the agent's words (Salsa hasn't
  checked them):`. The reason is shown as plain text, never as markup, and Salsa hasn't checked it:
  a model could write anything there, so never enter a code or a password because a reason says
  so without knowing why;
- **in the tab's title:** `(N) ` before it while N of your agents' sessions have a request no one
  has taken yet;
- **in the lease bar** of a tab watching the session, and in the live view of an MCP host that
  shows one.

Watch the session, **Take over**, do what is needed, and **Hand back**: the agent's `wait_event`
says `lease_returned`, with `took_control=true` and the request `done`. **Hand back** without
taking over declines it (`declined`). A request no one takes over within its `timeout_ms` (10
minutes by default, 10 s to an hour) expires: if its own pause still holds, the session goes back
to the agent (the lease op `expired`, `by=null`), and if a person paused it, it stays paused.
While a request is open, asking again returns it. Each new request is a `session.human_request`
audit entry (actor the agent, detail `{handle, request, kind, reason, timeout_ms}`).

**What you type for a sign-in stays yours.** When you take over an agent's terminal job (its
watch) while its `login` or `2fa` request is open, what the job writes while you hold it (your
password's echo, a code's line, the program's answers) is withheld from the agent's reads of that
job, from just before your take-over until you hand back or leave: each byte is `*` in
its output, its screen leaves them out, and the result says which bytes (`withheld`, and a
`[salsa: …]` line in MCP's text). That holds for a read the agent began before you took over
and that is answered after (a `wait_event` on the job while it waits for you), and for every
session of the agent's run that reads the job, on any node, after Salsa restarts too: what is
withheld is kept with the job's record in the store, and goes with it. If Salsa stops while you
hold the job, the rest of its output stays withheld. A take-over without such a request, or for a CAPTCHA or an
approval, withholds nothing. The job's output is a file in the agent's account on the target
(`~/.salsa/jobs/JOB/out`), which a command of the agent's could still read: sign in where the
agent's account can't read what you type when that matters.

**The audit and the recording.** Each change of the lease is a `session.lease` entry (subject
the agent session, detail `{handle, op, state, epoch, job}`, `op` being `pause`, `take_over`,
`hand_back`, `released`, `request` or `expired`) and a `lease` event in the agent
session's recording, which its playback shows as `lease: OP by WHO, now STATE`. Neither holds a
key or a character. The entry's actor is whoever made the change:
- the person, for what they do in Salsa's page;
- the agent, for `request` and `expired`;
- the agent's principal too for a `pause` made from a live view in an MCP host (its Pause or Take
  over in Salsa, below): that call reaches Salsa through the host, with the agent's credentials,
  so Salsa can't tell who clicked. `wait_event`'s `human_activity.by` then names the agent's
  principal as well.

**The API** (the app's own calls, with your sign-in; `api/openapi.json` has each in full):
- `agent_session_list` (`GET /api/v1/me/agent-sessions`): `{"items": [SESSION…], "next_cursor"}`,
  your agents' live sessions, newest first, a page at a time, each `{handle, agent, agent_name,
  target, kind, created, lease, watch, jobs, request}`: `request` is the open request for a person
  (`{id, kind, reason, state, created, expires_at}`, state `pending` or `taken`), or null.
- `agent_session_lease` (`POST /api/v1/me/agent-sessions/{handle}/lease`) with `{"op": "pause"}`,
  `{"op": "hand_back"}` or `{"op": "take_over", "viewer": VIEWER_ID}`: `{handle, lease, request}`
  once the change is in force (an act in progress stopped). 404 for a session that isn't your
  agents', 409 for a viewer that isn't watching it, or that is a live view.

## Live views in MCP hosts

An MCP host that shows apps (MCP Apps: claude.ai, Claude Desktop, ChatGPT, VS Code, Goose and
others; not Claude Code's CLI) shows Salsa's **live view** of an agent's desktop in the
conversation: under each `session_open` on a vnc or rdp target, and under each `request_human`,
with the request. It shows the desktop as the agent sees it, live, with the agent's pointer, and
says who is in control:
- **Pause** stops the agent, as the Inbox's Pause does: its acting calls fail with
  `paused` until someone hands the session back in Salsa.
- **Take over in Salsa** pauses it too, and opens the session in Salsa's app in your browser
  (the host asks first, or shows the link), where you **Take over** and later **Hand back**, as in
  "Watching and taking over". For an SSH session it opens the app's Inbox, which lists the
  session.

The live view never controls the desktop: it sends no key, click or clipboard, and can't take the
session over. While a person holds the session, it shows `A person is in control. The agent's view
is hidden until they hand back.` and gets no picture or pointer at all: anything the agent's
credentials can open, its live views included, sees nothing of what the person does. That holds
from the moment the take-over is in force, before the agent's act in progress has stopped. At the
hand-back it shows the desktop again, as it is from then on. Its first picture is a still made
after the hand-back, never one made while the person held the session, so it may take up to
half a second; its video then starts from the screen as the person left it.

An SSH session has no desktop: its view offers Pause and Take over in Salsa only. It has no
connection to Salsa either, so it never says who is in control: after its Pause it says that
Salsa was asked to pause the agent, and keeps both buttons (each changes nothing unless the agent
holds the session). A request it shows carries a note that the view can't follow it, and goes
once its time has run out; Salsa's page shows whether it is still open.

**A service principal's session** (in login mode, an agent with an agent file, as `salsa mcp
--agent-file` gives a local host) is in no one's Inbox, so nobody could hand it back. Its live view
is view-only: it shows the desktop and who is in control, and in place of the two buttons says
`Pause and Take over aren't offered here: Salsa's page doesn't show this agent's sessions, so no one
could hand the session back.` The `lease` tool refuses such a session (`precondition_failed`), and
its `request_human` can only expire, since no one can take it over. Stop such an agent in its host,
or with `salsa agent kill`.

**What it needs.** The live view runs in the host's sandboxed frame, on the viewer's own machine,
and connects straight to Salsa over a WebSocket: the viewer's browser must reach
`wss://AUTHORITY/swp/live` with a certificate it trusts. In login mode with `[tls]` (a public
name and a real certificate, as for "Hosted MCP clients"), AUTHORITY is `--public-url`'s host,
with its port unless it is 443. In `--dev` it is the `Host` the MCP request came to (the listen
address, if that header isn't a plain `host[:port]`), which a remote host can't reach, and whose
certificate a browser doesn't trust: live views from a hosted service need login mode. The view asks the server, through the host, for a ticket bound to a key
it makes: view-only, good once within a minute, for that session only, and only at
`/swp/live`. It uses no cookie and stores nothing.

**Only hosts that declare MCP Apps** see the live view's resource (`ui://salsa/live-view`) and
its two app-only tools, `live_view_ticket` and `lease`, which the host never shows the model.
Other clients' tool lists are as before. Connector tokens can't call either.

## The web application

Salsa serves its web application, the app, at `/app/` (`https://salsa.example.com/app/`), and the
server's root (`https://salsa.example.com/`) sends the browser there. The page Salsa served at `/`
before it went with old-page-removed; the links it gave out open the app's view of the same thing:
`/?confirm=ID` a confirmation, `/?consent=ID` an authorization request, `/?join=ID` the session
joined (of its own kind), `/?play=ID` the recording. In the app a person
signs in, finds a target by name and opens a terminal or a desktop, with its status, full screen
and close; it works from the keyboard alone, in a light or dark theme, and down to a tablet's
width. Every address of the app is a link that can be shared or bookmarked
(`/app/targets/dev-ssh` opens that target), and a page that needs a sign-in comes back to itself
after it.

- **Sign-in** is OIDC: the app's Sign in button goes through
  `/auth/oidc/start?return_to=PATH` and the identity provider, and the callback comes back to PATH,
  which must be a path under `/app/` (anything else is refused, so it can't send a browser
  elsewhere). A failed sign-in lands on `/app/sign-in` with its reason. Sign out is in the user's
  menu. With `--dev` there is no sign-in. **Passkeys sign in in the app** too: Sign in with a
  passkey asks the browser for one, and a person adds and removes their own in Preferences
  (Passkeys, below).
- **Its API** is the documented one, `api/openapi.json`: the app calls `/api/v1` with the
  browser's sign-in session as a second security scheme, `session` (the `__Host-salsa_session`
  cookie from a same-origin page), which only the operations that name it accept, and agents keep
  their DPoP tokens. So an embedding site's backend can read the same targets the app reads.
- **Serving it** needs nothing more: the binary's built-in client has it, and `--web-root DIR`
  serves `DIR/app/` the same way. Its files are cached for a year under names that change with
  their content, and the page itself is checked again on every load (`no-cache`).

[The design document](design/web-app.md) has its architecture and conventions.

## Connections in the app

An admin manages the server's targets in the app, under Connections (`/app/admin/targets`): adds
an SSH, a VNC or an RDP target with its credentials, grants it to roles, and edits, duplicates or
deletes it. A user of those roles then finds the target at home and opens it.

- **Who is an admin.** In login mode, the config names the roles whose users are admins:

  ```toml
  [admin]
  roles = ["admin"]      # 1–16 role names
  ```

  Without the table it is `["admin"]`, so a server with no config file has an admin
  role; a config's `[admin]` replaces that default. Then grant one: `salsa user grant alice@example.test admin --state-dir /var/lib/salsa`. It counts
  from the person's next request, and `salsa user revoke` takes it away as fast. A service
  principal with a listed role (`salsa principal add ci --jwk ci.jwk --role admin`) is an admin
  too, for an embedder's backend. A hosted MCP client or a connector token never is, whatever its
  user's roles. `salsa serve --dev` refuses `[admin]`: its browser and its dev principal are
  admins.
- **Admins who can't do everything.** `[admin] sysadmin_roles = ["ops"]` (1–16 role names, none
  of them in `roles`, nor `[recording] auditor_role`) makes sysadmins: a user or a service
  principal with one of them has the admin's pages and the admin API, and no more of the
  recordings, the audit log, the live sessions or another's session than anyone has. With an
  auditor (`[recording] auditor_role`), who reads those and changes nothing, an admin's work is
  two people's. Only an admin gives or takes away a role that makes an admin, a sysadmin or an
  auditor (on a person's page, by a grant to an email, an invitation or a service principal's
  roles), turns off or on a person who holds one, or removes a person or a service principal
  that holds one: a sysadmin's try is 403, with the role named. `salsa user grant` on the host grants any role. Roles shows each role's
  kind.
- **Approvers.** `[admin] approver_roles = ["approve"]` (1–16 role names, in no other list) makes
  approvers: a person with one of them, or an admin, confirms or declines the agents' actions a
  policy holds with `@hold("approver")`, and those of a service principal, which acts for no one,
  but never their own agents' (no self-approval). Only an admin gives or takes the role away.
- **A target and its credentials.** The form shows the members of the kind chosen: the address
  (host and port, or a `wss://` URL for an SSH or VNC target behind a WebSocket), the SSH host's
  key pin or host CA, the RDP certificate's pin, an RDP target's login (Kerberos with its realm and
  KDC, or the NTLM opt-in; the vault's credentials or the person's own), the clipboard, the roles
  and the tags. A password is never typed into the target: the target names a vault secret
  (`password_ref`), and New secret beside that field writes the secret, bound to the target by
  name. The vault sends a secret only to the targets it names, so a duplicated target says when
  its secret isn't bound to it, and Replace value binds it. A secret's value is never shown
  again, and every write carries one.
- **Roles.** A target granted to `lab` is listed for everyone who holds `lab`; with no role, only
  admins see it in Connections, and nobody at home but `--dev`.
- **Test connection.** A saved target's page has **Test connection**, which connects to the host
  as a session does (through the dialer, under the destination policy, with the target's
  credentials as saved), then disconnects, and says what each step did: the host reached, its key
  or certificate the one the target trusts, its credentials taken; or which failed, and the
  host's own account of why (`target_unreachable`, `host_key_mismatch`, `certificate_mismatch`,
  `auth_failed`…). Nothing runs on the host: an SSH target's test signs in for no shell and no
  PTY. Nothing is recorded, and each test is audited as `target.tested` (`admin_target_test` in
  the API). A sign-in only a person can answer isn't tried: an RDP target whose person types
  their account is tested up to its certificate, one that signs in over TLS on its own screen
  (xrdp) up to the connection, and an SSH host that takes the certificate (or the password) and
  goes on to ask keyboard-interactive questions (a code, a PIN) up to them. An SSH host that
  refuses the certificate or the password is a failed sign-in, though it would let a person
  answer keyboard-interactive questions instead (upstream OpenSSH's default allows them). A VNC target with no VeNCrypt pin or CA is reached and signed in to, but
  its identity isn't checked, and the page says so. A target whose saved settings can't make a
  session (a password secret that isn't bound to it, an RDP target with no pin) isn't dialed at
  all: the page names what is missing (`target_incomplete`).
  An RDP target whose session opened is watched for 5 seconds more, as `salsa rdp probe
  --profile video` watches it (every frame acknowledged, no input sent), and the page says what a
  session will get: the graphics pipeline's version the host confirmed, or that it draws without
  one (an older host, such as xrdp 0.9); whether it allows video (AVC) and sent H.264; the codecs
  it sent; and the frame rate (the most frames in any one second: a still desktop draws few).
  What it learnt is kept for the target as the probe keeps it, so testing a target from the app
  refreshes the readiness data its sessions' profile is chosen from (see `salsa rdp probe` above),
  and the page's last line says what is kept now (`probe` in `admin_target_test`'s answer). The
  test's session advertises the codecs a full session does (RemoteFX and NSCodec too), so a host
  that prefers them is reported as a person's full session sees it (a lean target's passthrough
  sessions advertise neither, and such a host sends them another codec). A host that closes the connection while it is watched
  is said to have ended the session (`target_closed`), and only its frames are reported.
- **Edits and deletes** apply to the next session opened. Sessions already open keep what they
  opened with, but a session whose opener the target's roles no longer admit ends within about
  a second (the access sweep): the page says "An admin took away your access to this target,
  which ended this session.", an agent's next call on its handle answers `session_expired` saying
  why, and the audit log's `session.closed` says `access_revoked`. The same holds when a person's
  roles are taken away, in Users or with `salsa user revoke`. Every session on a deleted target
  ends too, at once: the page says "An admin removed this target, which ended this session.", and
  the audit log `target_removed`. Neither page offers Reopen, which could only fail: Back to
  Targets, with the terminal's or desktop's last screen kept under it. A deleted target's vault secrets are unbound from it, so that a new target of its name gets none of them: one bound to it alone is deleted, one bound to other targets too stays theirs, and the delete dialog lists which before you confirm (`salsa target remove` prints them, and the audit's `target.removed` names them). A Salsa client target is the exception: deleting it, or saving it with an address in place
  of its client, ends its open sessions and stops its computer's client, which ends the sessions
  of the ssh targets reached through it too (the dialog and the editor say so first; [the
  operator's guide](guides/operator.md)). Two admins editing one target can't overwrite each other: the second save is refused,
  and Reload shows the first's change.
- **Config targets are read-only there.** A target from `--dev`'s config file shows with the source
  "Config file" (`config` in the API), with a note and no Save or Delete: it changes in that file,
  since the next start would overwrite an edit. Targets added with `salsa target add` (source `cli`)
  and in the app (source `api`) are edited alike through either; agents' sandbox targets never show.
- **For embedders,** every one of these screens is the documented API: `/api/v1/admin/targets`
  and `/api/v1/admin/secrets` (`api/openapi.json`, with `ETag` and `If-Match` for every edit), and
  `@salsa/api`'s `TargetSettingsSchema`, the form's JSON Schema, from which another application
  can build the same form.

## First run and people

A new server is set up from the browser, as a product is.

- **Start it with no config file:**

  ```sh
  salsa serve --public-url https://salsa.example.com --state-dir /var/lib/salsa
  ```

  `--config` is optional, and so is `[oidc]`: without an identity provider, people sign in with
  passkeys. `[admin] roles` is `["admin"]` unless the config says otherwise.
- **The first-run link.** While nobody holds an admin role and no first run has completed,
  `salsa serve` writes one line to stderr as it starts (stdout keeps its JSON line):

  ```text
  salsa serve: first run: open https://salsa.example.com/app/setup#code=K7QM-3XPA-9VHT-2DWR-6NBE to make the first admin
  ```

  The code is new at each start and never logged or audited; it is in the link's fragment, so no
  request line or proxy log holds it. The store keeps its SHA-256 alone, never the code, with the
  name of the node that printed it, so that any node of a cluster takes it: there one node prints
  the link, and each of the others logs which node did (`the first-run link is on node NAME's
  stderr`). Making the first admin removes it.
- **The first admin.** Open the link, type your email and name, and click Make the admin with a
  passkey. The browser makes a passkey; Salsa makes a local account (no identity provider) with it,
  grants its email the first role of `[admin] roles`, and signs you in. First run is then closed
  for good, even if every admin role is later revoked: the CLI recovers a server with no admin.
  An operator who sets Salsa up from the CLI never meets it: `salsa user grant me@example.com
  admin` before or after the start closes it.
- **The checklist.** Home shows an admin "Set up this server": add a connection, set up
  an LLM provider, give people roles, each done or with its link, until all are done or you hide it.
- **Adding the identity provider.** Put `[oidc]` in the config file (Setting it up, above) and
  restart with `--config`: people then sign in through it. A person whose verified email is the
  first admin's has the same roles, since roles go to an email.
- **Users and Roles.** In the app, Users (in the banner, for an admin) lists everyone who has
  signed in, searched by email or name. A user's page changes their roles (granted to their
  verified email, as `salsa user grant` does) and turns them off or on. Roles lists each role with
  the people, agents and targets that hold it; a role exists while something holds it, so give it
  to a user here and to a target in Connections.
- **Inviting someone without the identity provider.** In Users, Invite a person takes their email,
  their name and roles (names separated by spaces), and Make the link shows a link once:
  `https://salsa.example.com/app/invite#code=…`. Give it to them yourself (Copy, then your chat or
  mail): whoever opens it can join as them, so it works once, for seven days, and its code is in
  the fragment, never logged, and stored only as a hash. They open it, click Add a passkey and sign
  in, and the browser makes a passkey: Salsa makes their local account with the email (taken as
  verified) and name you typed, grants the email the roles, and signs them in. Users lists the
  invitations not yet used, an expired one too, with who invited and whether the link still works,
  each with Withdraw, after which its link is refused (as a used one is) and you may invite the
  email again. An email that is a user's already, or that a live invitation names, is refused. A
  link stops working, and Users says why, once someone signs in with its email through the identity
  provider (give them roles on their page instead), or once whoever made it is no longer an admin
  (it would grant their roles): withdraw it, and invite them again. A browser signed in as someone
  else signs out before it can join.
- **A role before someone's first sign-in.** In Roles, Grant a role to an email takes an email and
  roles, as `salsa user grant` does: whoever signs in with that verified email, through the
  identity provider or by an invitation, has them from their first sign-in. A user's page takes
  them away.
- **Turning someone off** ends, at once: their sign-in, and any new one through the identity
  provider or a passkey; their roles, so their targets and admin rights; their hosted MCP clients'
  and connector tokens' calls; every terminal or desktop they or their agents have open, which
  says an admin turned off their account; and the jobs their hosted clients and connector tokens
  started on the targets, which stop as a kill stops them (each agent's sessions on the node that
  answers end first; the jobs its records name elsewhere stop through kill sessions), before the
  answer, with no kill left in force. The answer waits at most 10 s for targets that don't answer,
  and names them (the form, and Users after a removal, say "Couldn't reach …"): a job there runs on
  until you stop it on the target. The audit log says
  `agent.stopped` for each such agent, as the admin, with `because` (`user.disabled` or
  `user.removed`), the sessions and jobs it stopped and the targets that didn't answer. Turning
  them on lets them sign in again with the roles
  they had. You can't turn off your own account or take away your own admin role; another admin,
  or the CLI, can.
- **Removing someone** (Remove, on their page) deletes the account, after a dialog that says what
  goes: what turning off ends is ended and stopped, their roles are revoked from their email, and their
  passkeys, connected apps and connector tokens are deleted, with their preferences, push
  subscriptions, chat links and recent connections. The audit log and their recordings stay,
  naming them by their id from then on (`user.removed` has their email), and so do their skills
  and their agent runs' records. Someone removed who signs in again through the identity
  provider is a new person, with no roles: stop them at the provider too, or turn the account off
  instead, which refuses their sign-in. You can't remove your own account.
- **The CLI still grants and recovers:** `salsa user grant` and `revoke` change the same grants,
  and `salsa user list` shows them. Every change made in the app is in `salsa audit list`, as the
  admin who made it (`role.granted`, `role.revoked`, `user.disabled`, `user.enabled`,
  `user.removed`, `agent.stopped`, `invitation.created` and `invitation.withdrawn`, and `setup.completed` as the first admin), and
  `invitation.accepted` as the person who joined.

## Sessions in the app

The app holds several sessions at once, as a browser holds tabs: open a terminal, a VNC desktop and
an RDP desktop from home, and each becomes a tab of the workspace. The banner's **Sessions (N)**
goes back to them from anywhere in the app, and going home, to Connections or to Preferences, or
Back, leaves every session open. A tab closes with its Close, with Delete on the tab, or when the
page is closed or the person signs out. At most eight sessions are open at once: the ninth target
says so, and opens nothing until one is closed.

- **Switching by keys.** The escape chord (Ctrl+Alt+Shift+Enter, or the person's own) takes the
  keyboard back from a session, ends its full screen (a terminal's or a desktop's), and puts the
  focus on its Full screen button. Shift+Tab reaches the
  tab list, where ArrowLeft and ArrowRight select a tab (its picture shows at once), Home and End
  go to the ends, Enter gives the selected session the keyboard, and Delete closes it. A tab says
  when its session is reconnecting or has ended, and "needs you" while the target asks a sign-in
  question.
- **A background tab** is told it is hidden, as a hidden browser tab is: a desktop draws nothing,
  and after a minute in the background the gateway sends it V (from a passthrough desktop) when it
  comes back. A background tab's sign-in question waits for the person to select it.
- **The Session menu,** while the session is open: Send Ctrl+Alt+Del, Send the Windows key, Send
  Alt+Tab and Paste from this computer (it reads the browser's clipboard, which the browser asks
  permission for) for a desktop this tab controls; Mute for a desktop with sound; Screen reader
  mode for a terminal; Copy join link; Share to watch, for the session's owner; and a desktop's
  Zoom, Fit to window (the default: a desktop larger than the tab's space is scaled down to fit it)
  or Actual size (100%), which scrolls. Mute, Screen reader mode and Zoom change that session
  alone.
- **Details** shows the session's id, its role, the transport (WebTransport or WSS), and a
  desktop's egress (V, Lossless rectangles, Passthrough or Stills), its display's size and scale,
  the keyboard (Physical with its layout, or Translated) and the sound (Playing, Muted, or Click
  the desktop to play, when the browser waits for a click).
- **Notices** show as notifications for 5 s: a blocked link, clipboard write or file transfer, a
  paste or a copy the target's policy refuses. When the browser won't let Salsa write copied text
  to the clipboard, a notification offers it with **Copy it here**. While a recording that must not
  lose input is behind, the bar says input is paused.
- **Join links** (`/app/sessions/ID?kind=terminal` or `?kind=desktop`) open the same session in
  another window or on another device, for the same person: it watches, and the first window says
  who watches. Another person's join is refused, as if the session didn't exist, until the
  session's owner shares it: **Share to watch** in the Session menu (`live_session_share`, audited
  `session.shared`) copies the link and lets anyone who may use the session's target join it as a
  viewer, until it ends; their join is audited `session.watched`. Someone who may not use the
  target is still refused as if it didn't exist. A share can't be taken back while the session
  runs.
- **Preferences** (the user's menu, `/app/preferences`) are kept by the server for each person, so
  they follow them to a new sign-in and another device: the escape chord, the keyboard layout an
  RDP desktop opens with, Cmd as Ctrl, and whether new desktops start muted and new terminals in
  screen-reader mode. **Change** waits for the new chord: two or more of Ctrl, Alt, Shift and Meta
  with one key (Tab and Escape can't be one, so the keyboard is never trapped; Ctrl+Alt with a
  letter is AltGr on many keyboards, so add Shift or Meta). The chord and Cmd as Ctrl reach open
  sessions at once; the rest apply to sessions opened afterwards. Two windows saving at once can't
  overwrite each other: the second is refused, and Reload shows the first's change. The theme stays
  in the browser (the user's menu): it is the device's. For embedders, `GET` and `PUT
  /api/v1/me/preferences` are the documented API.

## Embedding Salsa in another site

Another web application can show Salsa's terminals and desktops in its own pages, with the client
packages in `web/packages`: `@salsa/client` (the sessions Salsa's own page runs on) and
`@salsa/elements` (`<salsa-terminal>` and `<salsa-desktop>`). Their READMEs say how a page uses
them; `web/examples/plain` is a page that does. Salsa admits such a page only through tickets its
site's backend asks for, and only from the origins you list:

```toml
[embed]
origins = ["https://portal.example.com", "http://localhost:8453"]
principals = ["portal"]
```

- **`origins`:** 1–32 exact origins, as browsers send them: `scheme://host[:port]`. The scheme is
  `https`, or `http` for `localhost`, `127.0.0.1` and `[::1]` alone; the host is lowercase; a port
  shows only when it isn't the scheme's default; and there is no path (not even `/`), query,
  fragment, userinfo or `*`. None appears twice, and none is Salsa's own public origin.
- **`principals`:** 1–32 service principals (`salsa principal add`'s names), whose backends may
  mint embed tickets. Names are checked for their form only, so a principal added later works. In
  `--dev` the only one is `dev`, the agent file's principal.
- Both keys are required, and any other key is an error that names it. The table is valid in both
  modes. Without it, nothing embeds Salsa.

**The tickets.** For each attachment its page makes (an open, and a resume after each drop), the
site's backend calls `POST /api/v1/embed/tickets` as a listed principal, with the target, or the
session and slot to resume, the embedder's user (1–128 bytes of text with no control character),
and the browser's public key that the page's session hands it. The answer is a ticket good once,
within a minute, bound to that key, and the `wss://` URL to connect to; the page's session uses
both. The principal opens only targets its roles give it (or its own sandbox targets), and resumes
only the sessions it opened this way for the same user. Anything else is `not_found`, as is every
request on a server without `[embed]` or from a principal it doesn't list. A browser can't call
the endpoint (another `Origin` is `forbidden`, as for the whole agent API), and every request counts
against the principal's `[limits]`.

**The embedder's users' roles.** A ticket request may name a `role` for its user: one of the
principal's own roles (`salsa principal add NAME --jwk FILE --role ROLE`, as many as it may grant).
The ticket then opens only a target that has that role, so a principal with `ops` and `support`
gives a support user only the `support` targets. Another role is `forbidden`.

**The events stream.** A listed principal's backend follows `GET /api/v1/embed/events` (a long poll
by `after`): its sessions started and ended, its runs' confirmations pending, and its runs' states,
its own alone. Salsa keeps each principal's newest 256 events in its store. A follower that missed some
(older than those, or a restart's) is told so (`missed`), with the sessions open now (`sessions`), so the backend can correct its
record of who is connected. [The embedder's guide](guides/embedding.md) has the details.

**A view that takes over.** A ticket request for a run's desktop may add `"control": true`: the view
then takes the session over once the backend also asks for it (`agent_session_lease`), and hands it
back. Only for the runs the principal started; without it, a view only watches
([Taking it over](guides/embedding.md#taking-it-over)).

**Recordings, read by the page.** A listed principal's backend may ask `POST /api/v1/embed/playback`
for a playback grant for one recording it may read: a secret good for that recording alone, for five
minutes, at any node of the instance and after a restart (the store holds its SHA-256, sealed),
whichever node's spool has the recording. The page then reads the recording's records or cast
from Salsa itself, sending `Authorization: Playback GRANT`; `@salsa/client`'s `playbackSource` does
it for `<salsa-player>`. Those two routes, and no other, answer the listed origins with CORS
(`Access-Control-Allow-Origin` naming the page's origin, and a preflight that allows `GET` with
`Authorization`), and from those origins they take a grant alone. Another origin gets no CORS
header and a 403. Each read is audited as the principal's playback.

**A terminal's files, moved by the page.** Likewise `POST /api/v1/embed/files` `{session, user}`
grants a page the moving of one embed terminal session's files, the principal's own for that user:
`session_file_upload` and `session_file_download` take `Authorization: Files GRANT` for that session
alone, answer the listed origins with CORS (`GET` and `POST`, with `Authorization` and
`Content-Type`), and check each transfer as a person's own (the target's `files` setting, the
limits). `@salsa/client`'s `fileGrantSource` does it for `<salsa-terminal>`. Each transfer is
audited as the principal's `file.transferred`, naming the user.

**The origin rule.** At `/swp`, over WSS and WebTransport, in both modes:
- an upgrade from a listed origin is admitted, whatever its `Sec-Fetch-Site` says (the page is on
  another site), and its connection takes only an embed ticket;
- an embed ticket is refused from every other origin, Salsa's own and none included (the log's
  `ticket refused` line says `reason=embed_origin`);
- any other origin is refused at the upgrade, as before.

So the embed path and the page's never mix: nothing a person's cookie can mint (the API's `launch_create`
and `/api/ticket`, which still refuse other origins) is accepted from a listed origin, and no SWP path
reads a cookie. No CORS header is sent but the playback and file grants' (above), and every page's `frame-ancestors 'none'` is unchanged but one's:

**The iframe page.** `/embed/frame` is Salsa's page for a site that would rather frame Salsa than
carry its code: one element filling the frame (a terminal, a desktop or a player), which the
site's page drives by `postMessage`, asking its own backend for each ticket. Its
`frame-ancestors` names exactly the origins `[embed]` lists, so a browser shows it in their pages
alone (without `[embed]`, `'none'`). It connects to `/swp/embed`, on Salsa's own origin, which takes
only embed tickets (and, like `/swp`, refuses any other origin's upgrade; without `[embed]`, every
upgrade). The [embedder's guide](guides/embedding.md) lists its messages.

**What an embedded session records.** It is the principal's session, of kind `terminal` or
`desktop`: recorded and audited as every session is, with the embedder's user in its
`session.opened` (`detail.user`) and its recording's header (`user`). The recordings list shows it
as "NAME for USER". A desktop counts against the frame budget as a person's. It isn't in the agent
API's session list, nor in anyone's page.

**Beyond sessions.** The same backend lists its targets, plays its recordings in
`<salsa-player>` and directs agents (`run_create` and the other runs' operations take its DPoP
token too: its runs have its roles, and it decides their confirmations). The
[embedder's guide](guides/embedding.md) shows each, with the code of three example hosts: a
plain page, a React application, and a server-rendered site that frames the iframe page.

**Watching its agents.** The backend may also mint a view ticket (`{"view": HANDLE}`) for a
desktop session its agent drives (one of its runs, or its own): the page's `<salsa-desktop>` joins
it as a live view, which sees the desktop and who acts on it (`salsa-lease`), and never acts, unless
its ticket has `control` ("A view that takes over", above).

**A kill of the principal** (`salsa agent kill`) stops its runs, ends its open embedded sessions
(they close with `revoked`, and count among the sessions the kill closed), and refuses its new tickets; one it minted before the kill opens
nothing after it.

**What isn't there yet** of the embed kit: watching a run in the iframe page.

### A program of a principal's, called back

`[[webhook]]`, given up to 16 times, names an address that is told when a run of a service principal's
needs a person, and when one ended. It works with or without `[embed]`:

```toml
[[webhook]]
principal = "portal"
url = "https://portal.example.com/salsa"
secret_file = "portal-webhook"
ca_file = "portal-ca.pem"
server = true
```

- **`principal`:** the service principal's name (`salsa principal list`), or `dev` in `--dev`.
- **`url`:** `https`, or `http` for `localhost`, `127.0.0.1` and `[::1]` alone, with no credentials.
  You alone set it, as you set `[siem]`'s and `[dlp]`'s receivers: no person and no agent can, in the
  app or the API. So, as for those, an address inside your own network is one Salsa calls.
- **`secret_file`:** mode 0600, its first line `whsec_` and the base64 of 24 to 64 random bytes, as
  `echo "whsec_$(openssl rand -base64 32)"` prints. The receiver has the same.
- **`ca_file`:** optional: the CA of a receiver the web PKI doesn't vouch for.
- **`server`:** optional, `false` by default: `true` tells it of the server too, `server.disk` when a
  node's disk is nearly full ([when](guides/operator.md#before-the-disk-is-full)). Leave it out for a
  receiver that isn't yours.

Salsa reads them at its start. A message has ids, a state and a link, never the task, the agent's
words, a command or a picture. It is sent within about a second, in order, and again until the
receiver answers 2xx, for up to a day; the queue is the principal's newest 256 events in the store, so
a restart loses none, and a receiver away for longer than either is told that it missed some. Remove
the table when you remove its principal: it sends nothing without one, and one added under the same
name later is told of its own runs there. With several nodes, give each the same table: one node sends at a time, and
another goes on if it dies. The log has `webhook failing` once, with the reason, and `webhook
resumed`. [What each message says](guides/agents.md#being-told-when-a-run-needs-a-person-or-ended) is
in the agents' guide.

## Recordings

Every terminal session is recorded, by its adapter, as it happens: the output the target sent,
before Salsa builds the browser's view from it; the session's resizes; the lines a slow viewer
skipped; when it opened and how it ended; and, if you ask for it, what was typed.

Every agent session is recorded too, in the same spool. Its recording holds every REST and MCP
call made on the session, with the reply the agent got, byte-exact (all but a live view's
`live_view_ticket` calls, whose replies hold a ticket: those are logged, never recorded): the method, the path, the
`traceparent` header and the request body; the reply's status, `Content-Type` and body, an MCP
stream's progress notifications included. No other header is recorded, so never a token or a
proof. It also holds each job's output, whole (read back from the target's job spool when a job
outruns its stream) and masked as results mask it: no vault value that Salsa masks reaches a
recording. File contents (`fs_read`, `fs_write`) and tty screens are recorded as the agent saw
them, which isn't masked: a secret you `cat` through `fs_read` is in the recording.

**Where they live.** `<state>/spool/` (mode 0700) holds one file per session, `ID.rec` (0600),
named by the session's id. Each is sealed with AES-256-GCM under a key made for that recording,
in segments that are hash-chained and synced to disk as they are written, so a crash loses at
most the last fraction of a second. A busy session writes as much as its terminal shows: a large
`cat` or build log is that many bytes. **Nothing deletes recordings by itself,** so the spool
grows with use. Salsa tells every admin before the disk is full, and a recording removed by hand
fails the check of the anchors from then on: both are in the
[operator's guide](guides/operator.md#before-the-disk-is-full).

**Back up `keys/` with the spool.** Each recording's key is wrapped by the gateway's recording
key, `<state>/keys/recording.key` (0600), which `salsa serve` makes at its first start. Without
it no recording can be read, and with it, together with the spool, every one can: keep `keys/`
private, as for the CA and the vault.

**The policy,** in `salsa.toml`:

```toml
[recording]
mode = "best_effort"      # or "fail_closed"
input = false             # true: also record what is typed
freeze_after_s = 30       # fail_closed's N, 5–300
auditor_role = "auditor"  # users with this role may play every recording
agent_rate = "paced"      # or "full_rate" (the default under fail_closed)
audit_track = false       # true: desktops also record a low-rate video of their picture
checkpoints = true        # false: desktops record no display checkpoints (a seek's snapshots)
```

- **`mode`:** `best_effort` never interrupts a session for its recording: if the disk falls 30 s
  behind it logs `recording behind`, and records it could not keep are dropped and noted in the
  recording. `fail_closed` freezes the session's input when the recording is `freeze_after_s`
  (30 s) behind, and the page says so; input resumes when the disk catches up, and what was typed
  meanwhile is dropped, never sent later. At twice that (60 s), or at the first record it can't
  keep, the session ends with `recording_failed`. An agent session's actions (`shell_run`,
  `shell_write` with `chars`, `eof` or `signal`, `fs_write`, and a desktop's `act`) are refused
  meanwhile with `recording_behind` (HTTP 503, retryable; `salsa exec` exits 125 with it), never
  run later; an `act` already running stops, sends nothing more and releases what it holds. Its
  reads (`observe` included), polls and waits carry on.
- **`input`:** off by default. On, what the controller types is recorded, except input the target
  didn't echo, such as a password at `sudo` or `read -s`: that is withheld, and only its length
  kept. This is a heuristic: typed text counts as echoed when the output that follows holds its
  characters in order (after an Enter, only when they come next, before a new line), so treat
  recorded input as sensitive anyway. A key's release (which a program using the kitty keyboard
  protocol asks for) is recorded only when its press was.
- **`auditor_role`:** a user may play their own recordings (and their hosted clients' and
  connector tokens'), and a user with this role (granted with `salsa user grant EMAIL auditor`) may
  play everyone's. An admin (a role of `[admin] roles`) reads every recording as an auditor does;
  an auditor who isn't an admin changes nothing, and a sysadmin (`[admin] sysadmin_roles`) plays
  their own alone. It is no role of `[admin] roles` or `[admin] sysadmin_roles`: the server
  refuses to start with a role of two kinds.
- **`agent_rate`:** how an agent's RDP or VNC desktop is recorded while no one watches it. `paced`
  (the default under `best_effort`): outside the agent's own calls the gateway takes about two of
  the host's pictures a second, so a screen that animates on its own (a clock, a spinner, a video)
  costs the host, the gateway and the recording about two pictures a second; during an `act`, until
  its screen settles, an `observe`, and while anyone watches, every one. On RDP the picture an agent
  observes is then at most about half a second old; on VNC the call first asks the host for what it
  held back. `full_rate` (the default under `fail_closed`) records every picture the host draws.
- **`audit_track`:** off by default. On, a desktop session (any but a lean RDP one, which has no
  `salsa frame`) also records its audit track: `salsa frame` encodes the picture it already keeps
  as AV1 while the session runs, two pictures a second at most, each only when the screen
  changed, and a key frame each minute, fitted into 1920 × 1080. The recording's video (below)
  is then muxed from it at once, where without it the gateway decodes the whole recording again
  the first time the video is asked for (about 30 s for 3 minutes of a busy RDP desktop). Measured
  while the track was H.264, it cost each session about 30 MB more of `salsa frame`'s memory at
  1080p, and about 1.5% of a core while the screen changes (one encode at most twice a second),
  and the recording grew by the video, about 90 kbit/s for office work; those figures haven't been
  measured again with the AV1 encoder. What an agent's `type_secret` typed is grey in it as in the
  agent's screens (below), painted as it is encoded: a recording made before this greys nothing
  in a video muxed from its track.
- **`checkpoints`:** on by default. A desktop session (any but a lean RDP one) also records
  display checkpoints: every 5 s at most, and only when the screen changed, `salsa frame`
  snapshots the picture it keeps as zstd-compressed 64 × 64 tiles, a tile that is the same as
  another stored once; a full one at least each minute while the screen changes, and in between
  only the tiles changed since the last. The forensic replay shows one at once on a seek (below),
  and above its seek bar. They cost a terminal-like desktop about 20 kbit/s of recording while it
  changes, nothing while it doesn't, and under a millisecond of `salsa frame`'s time each.

**Desktop recordings** (VNC's and RDP's, a person's and an agent's) hold the picture as the
adapter sent it to the browser (every codec, H.264 included), the cursor's shape, the pointer's
positions as the controller's input moved it, a person's RDP session's sound, and an agent's calls
and replies. They never hold keystrokes.

**Recordings in the app**. Recordings, in the app's banner for everyone signed in,
lists the recordings you may read, newest first: yours and your agents', or every one for an
admin or an auditor (the list says which). Find them by who or target, by target, by kind
(terminal, agent or desktop) and by day (From and To are your own local days, To not before
From); the filters are
the page's URL, so a search is a link. A recording's page shows its details and whether it
verifies, checked whole and against every anchor that holds it ("Verified: 12 segments, 12
anchored by anchor 34."); one that fails says why and plays nothing. Its player plays a terminal's
or an agent's transcript, or a desktop with its pointer, at 1× to 16×, with Download for a cast;
beside an agent's desktop, its calls and the recording's marks are listed, and a click (or Enter)
on one pauses and seeks there. The same reads are API operations under `/api/v1/recordings`:
`recording_list` (with `q`, `principal`, `target`, `kind`, `since` and `until`), `recording_get`
(with its verification), `recording_cast`, `recording_records` and `recording_lines`, by a
browser's sign-in or a service principal's DPoP token, each playback audited as
`recording.played`.

**Watching them.** The app's **Recordings** (`/app/recordings`) lists the recordings you may play,
each with its kind (Terminal, Agent or Desktop); a recording's page (`/app/recordings/ID`) replays
it in the browser, at 1× to 16×, with a seek bar, and saves a terminal's or an agent's as an
asciicast v2 file, which asciinema plays. An agent
session plays as a transcript: each command it ran and what it printed, how it ended, each file it
read or wrote (cut at 4 KiB), and why a call failed. The JSONL export has every byte of its calls. Every
playback is logged (`recording played`).

A desktop recording's page has two tabs. **Video** plays its video, an MP4 that the gateway makes
the first time it is asked for: from its audit track, when `audit_track` recorded a whole one, at
once; else from the recording's records (a fresh `salsa replay`, a batch
`salsa frame` in the same sandbox, decodes the display stream again and encodes two pictures a
second at most, each the desktop as it was then, with a key frame at least each minute, and the
session's sound; what an agent's `type_secret` typed is grey in it, as in the player
below): the browser's own player plays it, seeks it at once, and plays its sound at every
speed. The video is AV1 in an MP4 (an `av01` track), which a browser plays where it decodes AV1
(see "Browsers" under "Video (V)"). A recording whose audit track was made as H.264, before
Salsa's video was AV1, is muxed as it is (an `avc1` track), and still exports and plays. The
records of a `full` session of the Video profile hold the host's H.264, which only a build with
the `h264` feature can replay into a video; the forensic replay, in the page, decodes it with
the browser's decoder. The video is kept in `STATE/video/ID.mp4`. A live session's is made of what is recorded so far
each time the player starts, and kept for that playback while it asks for it (ten minutes after
its last request). When the player fails, the page asks the gateway again: a video it couldn't
make says why, with a Try again button; when the video is there, the player starts again by itself,
from where it was. An agent's desktop recording lists, under its video, **what the agent did**: each
call (`M:SS · #N TOOL · OUTCOME`) and each change of an approval it met (`M:SS · approval ID ·
STATUS`), in the recording's order. A click on a row seeks the video there, and the row the video
has reached is marked as it plays; each row opens to its body: a call's arguments, its result or
error, and the images its reply carried (what an observation saw), each opening whole; an
approval's status, call, action and the screen it was held on. Where each act's pointer went (a
click, a press, a move, a scroll, a drag's path) is drawn over the video for two seconds after the
act. The list is the API's `recording_trajectory` (`GET /api/v1/recordings/{id}/trajectory`), the
lines `salsa recording export --format trajectory` writes, read only from the segments that hold
them; its images, `recording_image` (`GET /api/v1/recordings/{id}/image?sha256=HEX`). Each is
audited as `recording.played` (format `trajectory`), an image only when its reader wasn't sent that
recording's trajectory in the last ten minutes. An auditor (or an admin) who opens someone else's
desktop recording sees the Video tab first. **Forensic replay**, the other tab and everyone else's first, is the desktop player (an old
page's link to one, `/?play=ID&kind=desktop`, opens that page too): the desktop as it was, decoded in the page as a live
session's is, with play, pause, 1× to 16× and a seek bar, the pointer drawn where it went, and
what an agent's `type_secret` typed painted over in the grey the agent saw: each field it typed
into from its typing, then what each screen the agent took greyed, until its next one (the field
where it moved, a terminal's echo where it scrolled; a seek from any time greys what was greyed
then). The
sound plays at 1× to 8×, its pitch kept at 2× and over (time-stretched, in step with the picture);
at 16× it is silent, and the player says so under its state. An agent's desktop recording lists the agent's calls beside the desktop
(`M:SS · #N TOOL · STATUS`), with the recording's marks (input paused and resumed, records lost, the
lease's changes); a click on a row seeks to it. **A seek shows the desktop at once** when the
recording has display checkpoints (`checkpoints`, above): the newest snapshot before the target
shows over the desktop while the records decode from the session's start, or from its last `Epoch`
(a resize, a viewer joining, a host resetting its graphics), and the exact picture takes its
place when they reach the target: a few seconds a minute of busy 1080p, much less for a still
desktop. Resting the pointer on the seek bar shows the snapshot of that moment above it, with its
time. Seeking back asks the gateway again, which answers from the verification it made at the
first request (the segments a live recording added since verified first) and reads only the
segments it sends, each checked against the hash it verified. The page fetches it with the API's
`recording_records` (`GET /api/v1/recordings/{id}/records[?from_ms=T]`), which verifies the whole
recording and its anchors before it sends a byte, then streams its records from the `Epoch` that
T's picture needs; each request is audited as `recording.played` (format `records`). A snapshot is
the API's `recording_checkpoint` (`GET /api/v1/recordings/{id}/checkpoint?at_ms=T`), audited as
`recording.played` (format `checkpoint`) once a playback. `salsa recording export --format jsonl`
names the desktop's records `display`, `cursor`, `pointer`, `audio`, `audit` and `checkpoint`. The video is the API's `recording_video` (`GET /api/v1/recordings/{id}/video`, with
ranges); a playback is audited as `recording.played` (format `mp4`): a request from its first
byte, or any range after ten minutes with none, not a player's seeks within it. It is made
from the recording when it is played, not recorded beside it at the source. On the gateway, as the
user that runs `salsa serve`:

```sh
salsa recording list                    # newest first: target, owner, when, length, state
salsa recording verify s-…              # complete, incomplete (live, or its writer died), or not
salsa recording export s-… > s.cast     # asciicast v2; --format jsonl for every byte, for audits
salsa recording export s-… --format trajectory --images DIR > s.jsonl   # an agent's calls, call by call
salsa recording export s-… --format mp4 > s.mp4   # a desktop's video (AV1), for any player that plays AV1
```

**The evidence of an agent's desktop acts.** An agent session's recording also says what each act
was based on, and what each person confirmed:

- an `evidence` event when an MCP act's inputs go: `{"event": "evidence", "call": N, "step":
  "E.F.S", "based_on": {"frame": F, "sha256": S} | null, "approval": "ap-…" | null}`, the act's
  call, its lane's step, the observation it was based on (its frame, and its image's SHA-256,
  which the reply that returned it carried) and the confirmation it ran under;
- an `approval` event at each change of a confirmation: its id, `status` (`pending`,
  `confirmed`, `declined`, `used` or `stale`), the `call` that made, decided or used it (null
  for your decisions on the page), `via` (`page` or `client`), and the `action`; the `pending`
  one also has the `command`, the observation it was held on (`based_on`), the `screen` you saw
  (its step, size, image's SHA-256 and the targets) and the model's `safety_checks`;
- the screen itself, the exact PNG you saw, as `image` records (its SHA-256, an offset and a
  piece of at most 64 KiB) before its `pending` event, once per recording for each SHA-256.

`salsa recording export ID --format trajectory --images DIR` lays the session out call by call,
as JSON Lines: a first line naming the recording; then, in the order they happened, a line per
call (its tool, its MCP arguments or REST body, its status and outcome: `complete`, `error`,
`input_required`, `rpc_error` or `incomplete`, its error's code and message, its result without
image bytes, the SHA-256 of each image its reply carried, and its `step`, `based_on` and
`approval` from its `evidence` event) and a line per `approval` event; and an end line counting
the calls, approvals and images. Every image (each one a reply carried, and each approval's
screen) is written once to DIR (made 0700) as `SHA256.png`, or `SHA256.jpg` for a JPEG (an
observation whose PNG was over `max_bytes`; `based_on.mime_type` and a screen's `image.mime_type`
say which), so `based_on.sha256` and a screen's `image.sha256` name a file you can open. The export is verified as the others are, and audited
(`recording.exported`, format `trajectory`).

**Skipped lines.** When a browser can't keep up with a flood, the gateway skips lines, and the
terminal shows a faint `--- N lines skipped ---` line in their place. While the session is live,
click that line (Shift-click while a program such as `htop` tracks the mouse): in the app, a
dialog lists the N lines, a thousand at a time, rebuilt by the session's own adapter from its
recording; from the keyboard, the session menu's Skipped lines… opens the newest gap, and the
dialog's Skipped select picks another. Lines printed a moment ago may not be in the recording
yet: the dialog then says "The recording doesn't hold the rest of these lines yet.", and its Show
more button asks again. A person watching an agent's terminal job reads its skipped lines the
same way: they are in the recording of the job's watch session, the terminal that whoever watched
it first opened on its target. A session that has
ended can't: the dialog links to the recording instead, whose player shows every line.

**What `verify` catches.** It checks the header and every segment's seal and place in the chain,
so a changed, removed, reordered, inserted or appended segment fails it, naming the segment, and
the page refuses to play that recording. A crash leaves a short last segment, which reads as
incomplete, not as tampering. Then it checks the recording against its anchors (next step): once
a segment is anchored, a recording cut before it, or rewritten consistently by someone who holds
`keys/` and the spool, such as root on the gateway, fails too, naming the segment and the anchor.

## Live sessions and the audit log in the app

An admin and a user holding `[recording] auditor_role` (`auditor` by default) read two views of
the app, and the operations under `/api/v1` behind them (`api/openapi.json`'s "Live sessions and
the audit log"):

- **Live sessions** (`/app/live`, `GET /api/v1/live-sessions`): every session running now, a
  person's terminal or desktop and an agent's, with who opened it, its target, when, and who is
  attached; the page reads it again every 2 s. An admin's home says how many are live.
  - **Screen:** each row shows the session's thumbnail, read every second
    (`GET /api/v1/live-sessions/ID/thumbnail`): a desktop's newest still (`image/jpeg`) or a
    terminal's screen as text (`text/plain`), with its age (the header `Salsa-Age-Ms`). Reading a
    desktop's thumbnail has it make stills, at most two a second, for the next 5 s, so a desktop
    that keeps changing shows at most about a second old. Reads aren't audited, as the list's
    aren't; an agent's shell session has no screen to show.
  - **Watch** (an admin, a person's session): the admin joins it as a viewer, through the same
    join as a join link's; the session's participant list names them to everyone in it. The audit
    log has `session.watched` (actor the admin, subject the session, `detail` its owner and target).
  - **Watch unlisted** (an admin, any session's, off by default): where `salsa.toml` has
    `[admin]` with `unlisted_watch = true` (for example a compliance review), Live sessions offers
    it beside **Watch**. It is a watch like the other one, but the people in the session aren't
    shown it: not in its participant list, no toast, and not among Live sessions' participants.
    It is still on the record. The audit log has `session.watched_unlisted` (its actor, subject and
    `detail` as `session.watched`'s), and the session's recording has a marker,
    `watched unlisted by ID`. Without the setting no one can watch unlisted: the server refuses
    a launch that asks for one (`403`), as it does an admin's unlisted watch of their own session
    and anyone else's. Acting still shows: an unlisted admin who takes over an agent's session is
    in control as any watcher is, and the agent's person sees that a person took over (not who),
    and the audit log has the take-over by the admin.
  - **End** (an admin): `POST /api/v1/admin/live-sessions/ID/end`. Everyone attached gets
    `Closed` with the reason `ended_by_admin` ("An admin ended this session."); an agent's session
    closes as if its target went. The audit log has `session.ended` by the admin, then
    `session.closed` with `ended_by_admin`.
- **The audit log** (`/app/audit`, `GET /api/v1/audit`): newest first, filtered by `action` (one,
  or a family such as `session`), `actor` (an id, or a user's email), `subject`, and `since` and
  `until`. `GET /api/v1/audit/export` with the same filters answers JSON Lines, oldest first, the
  app's **Export as JSON Lines**; each export is audited as `audit.exported`.

An auditor who isn't an admin reads both, and every admin operation refuses them. `salsa audit
list` and `salsa audit verify` read the same log on the gateway.

## Anchors, witnesses and the audit log

Every 5 s, when something changed, `salsa serve` makes an **anchor**: a Merkle root over each
recording's newest durable segment and the audit log's newest entry, chained to the anchor before
it, and signed by the gateway's anchor key, `<state>/keys/anchor.key` (0600), which only the keys
process holds. Anchors are appended to `<state>/anchors/anchors.jsonl`. An idle gateway makes
none.

**Why a witness, and where.** Root on the gateway holds the anchor key too: it could rewrite the
anchors along with the recordings, or roll the log back. A witness keeps a copy of every anchor
somewhere the gateway can't take back: another disk or host, or your SIEM. Configure one or more
(at most 8) in `salsa.toml`:

```toml
[[witness]]
name = "nas"
kind = "file"
path = "/mnt/nas/salsa/anchors.jsonl"   # absolute; its directory must exist

[[witness]]
name = "siem"
kind = "webhook"
url = "https://siem.example.com/salsa/anchors"   # each anchor POSTed as JSON; any 2xx is taken
ca_file = "siem-ca.pem"                         # optional: trusted besides the web PKI's roots
```

A file witness on the gateway's own disk only guards against mistakes, not against root: mount it
from elsewhere, append-only if you can. Every anchor reaches every witness in order, at least
once; one that is down is retried, from 1 s up to every 30 s, and never slows or stops a session.
With no witness, `salsa serve` warns at start that anchors stay on the gateway.

**Checking.** On the gateway:

```sh
salsa anchor status                                   # anchors so far, and each witness's lag
salsa anchor verify --witness /mnt/nas/salsa/anchors.jsonl
salsa recording verify s-…                            # its second line: how many segments anchored
salsa audit verify                                    # the audit log's chain and anchored heads
```

`salsa anchor verify` checks the log's chain, signatures and roots; that every recording an
anchor names is there, its segments matching (a recording rewritten, cut or deleted is named);
and that the audit log matches the heads the anchors hold. With `--witness`, it compares the
witness's copy: a local log rolled back, or remade and re-signed with the gateway's own key, shows
as anchors the log lacks, or two different anchors with one number. A witness's copy also checks
a single recording without the others: `salsa recording verify --json` prints each leaf's
inclusion proof.

**What isn't caught:** whatever changes in the few seconds between a segment's write and the next
anchor; a recording rewritten before its first anchor; and an attacker who controls the gateway
and every witness.

**Deleting a recording by hand now reads as tampering:** the anchors hold it, so `salsa anchor
verify` names it missing. Retention and deletion that record what they remove come later; until
then, keep the spool, or accept that message.

**The audit log** lives in `salsa.db`, hash-chained, one entry per row: sessions opened and closed
(terminal and agent, and why they ended), recordings played (through the page) and exported (with
`salsa recording export`), and changes made with `salsa target`, `salsa user`, `salsa principal`
and `salsa secret`, each with who made it (a user's or principal's id, `dev`, or `cli:UID`); and
for agents, among others, their sessions' lease changes (`session.lease`) and requests for a person
(`session.human_request`, with the agent's reason). It never holds a secret's value. `salsa audit list` shows the newest entries; `salsa audit verify`
catches an entry edited, removed, or rewritten with every later hash fixed. Back up `salsa.db`
with `anchors/`, and `keys/anchor.key` with `keys/recording.key`: replacing the anchor key makes
every earlier anchor fail verification.

**A damaged anchor log** (a line that doesn't parse, or a chain that doesn't follow) stops `salsa
serve` before it listens, naming the file and the anchor. Find out what changed with `salsa anchor
verify` and your witness's copy, then move the log aside (`mv anchors/anchors.jsonl
anchors/anchors.jsonl.damaged`): the next start begins a new log at anchor 1, its first anchor
holding every recording in the spool. Your witnesses then hold two anchors numbered 1, which
`--witness` reports: keep the old copy with the damaged log as evidence, and start the witness
afresh. A torn last line, which a crash leaves, is removed at start without stopping it.

## Passkeys

Passkeys are in the app: Sign in with a passkey on its sign-in page, and Passkeys in Preferences
(from the user's menu) to add and remove your own. Through the API they are `/api/v1/me/passkeys`,
for a signed-in browser alone.

- **Adding one:** sign in, then click `Add a passkey` within 10 minutes of signing in. Later, sign in again first: a session that was stolen hours ago can't
  plant a passkey of its own.
- **Signing in with one:** click `Sign in with a passkey` and use it alone; the identity provider
  isn't asked. Passkeys need user verification (a PIN or biometric) and are discoverable, so no
  user name is typed.
- **Listing and removing:** the passkey list shows when each was added and last used, with a
  `Remove` button. A removed passkey stays on the authenticator, but Salsa no longer accepts it.
- **A local account keeps one:** the first admin, made at first run (First run and people, below),
  has no identity provider, so Salsa refuses to remove their last passkey: add another first. When
  none works any more (the server's name changed, or the device is lost), `salsa user link [EMAIL]
  --public-url URL` on the server's computer prints a link that adds one to the account and signs
  them in: once, within a day, the account's earlier link withdrawn (`sign_in_link.created`, then
  `passkey.added`, in the audit log). With no email it is the first admin's.
- **They need a certificate your browsers trust:** WebAuthn works only on secure origins. Use
  `[tls]` with a certificate from a CA your browsers trust.
- **Cutting someone's access:** a passkey sign-in doesn't ask the identity provider, so disabling
  the user there doesn't stop it. Turn them off in the app's Users (First run and people, below),
  which ends every way in at once, or run `salsa user revoke EMAIL ROLE…`: it applies at their next
  request, however they signed in. Their roles keep following the email of their last sign-in
  through the identity provider.
- **Signing out doesn't end live terminal sessions** yet: they go on until they close.

## Hosted MCP clients

In login mode Salsa is an OAuth authorization server for MCP hosts (MCP 2026-07-28): an app
signs in to `https://NAME/mcp` as the user who consents, and drives Salsa's MCP tools as that
user. `--dev` has none of it.

- **claude.ai:** add a custom connector with the URL `https://NAME/mcp`. Connect opens Salsa's
  consent page, where you sign in, see `Claude` and `Its identity comes from claude.ai`, and
  Allow; claude.ai comes back connected. It needs `NAME` reachable from the internet over HTTPS,
  with a certificate from a public CA (`[tls]`), and an IPv4 address (an A record).
  - **How it names itself:** claude.ai's `client_id` is
    `https://claude.ai/oauth/mcp-oauth-client-metadata`, and it returns to
    `https://claude.ai/api/mcp/auth_callback`. Claude Code's is different (below).
  - **What the firewall must admit:** your browser opens the sign-in and consent pages, and,
    when a conversation shows a live view, connects to `wss://NAME/swp/live` and opens
    `https://NAME/app/…` to take over ("Live views in MCP hosts").
    Anthropic's servers make the connector's check, the token requests and every `/mcp` call.
    A firewall that admits only your own address must also admit Anthropic's outbound ranges
    (`160.79.104.0/21` and `153.61.208.0/20` in November 2026), listed at
    <https://platform.claude.com/docs/en/api/ip-addresses>.
  - **Refresh:** claude.ai refreshes its token before it expires, without asking you again. A
    restart of Salsa doesn't end its token.
- **Claude Code:** `claude mcp add --transport http salsa https://NAME/mcp`, then `/mcp` →
  Authenticate. It opens the consent page in your browser and finishes on `localhost`. With a
  private CA (or `just dev-login`'s certificate), start it with `NODE_EXTRA_CA_CERTS=CA.pem`, or
  it never connects.
- **How an app registers:** a host such as claude.ai or Claude Code names itself by its **Client
  ID Metadata Document** (CIMD): an `https` URL, such as
  `https://claude.ai/oauth/claude-code-client-metadata`, whose JSON gives its name and where it
  returns. Salsa fetches it each time a signed-in user opens one of its requests, never before,
  and keeps no copy. There is no dynamic client registration.
- **Pre-registering an app** that has no CIMD:
  `salsa client add NAME --redirect-uri URI [--redirect-uri URI]… [--display-name TEXT]`. NAME is
  its `client_id`; each redirect URI is `https`, or `http` on `localhost`, `127.0.0.1` or `[::1]`,
  whose port the app may change. `salsa client list [--json]` shows every app, registered and
  CIMD, with how many users granted it; `salsa client remove CLIENT_ID` removes one (a name or a
  CIMD URL) and revokes every grant it had: its tokens are refused at their next request. A CIMD
  app can come back with a new consent.
- **Consent:** the app's consent page (`/app/consent/ID`) shows the app's name and `client_id`,
  where its identity comes from (the CIMD URL's host, or `Registered by your administrator`), where
  it returns, and the targets it will use, as you. An app that returns to `localhost` gets a
  warning: any program on your computer can claim to be it, so allow it only if you just started the
  sign-in. The consent is remembered per user and app: an app that returns to an `https` URL gets
  its next code without asking, unless it asks for the page again; a `localhost` one always asks.
- **Narrowing an app's targets:** each target on the consent page has a box, all checked at
  first (or, when you narrowed the app before, the targets you left it). Uncheck some and Allow:
  the app may use only the checked ones, and Connected apps shows `· only dev-ssh, …` after it.
  Allowing again with every box checked widens it back. The app's next `session_open` follows
  the new consent; sessions already open keep their target until they end. Its rights are
  always your targets, read at every request, ∩ the consent's: losing a role takes a target
  away from every app.
- **Tokens:** an app gets a Bearer token for 10 minutes, good only at `https://NAME/mcp` (its
  audience), never at `/api/v1`, and a refresh token that rotates at each use and lasts 30 days.
  A code or a refresh token used twice revokes the consent: an app that retries a refresh after a
  network error has to be allowed again. Refresh tokens are stored only as their hashes, and codes
  as theirs, sealed. Access tokens aren't stored: each node signs them with keys of its own and
  publishes the keys' public halves in the store, so any node of the instance takes a token, and a
  restart of Salsa doesn't end it: it lives its 10 minutes. To end an app's tokens at once, revoke
  it (below), or remove the app (`salsa client remove`); a service principal's, kill or remove the
  principal.
- **What an app may do:** it acts as `mc-…/for:u-…`, the app for the user: the user's targets,
  read at every request, and the MCP tools, but never a job with `sudo_secret_ref` nor an act's
  `type_secret` (the tool error `forbidden`). Its sessions belong to that pair: another app of the same user, the same app for
  another user, a service principal and the user's browser can't drive them. Its recordings list
  as `APP for EMAIL`, and the user sees them; its certificates' key IDs are
  `agent:mc-…/for:u-…/s:s-…`.
- **Revoking:** **Connected apps**, in the app's **Your agents** (`/app/me/agents`), lists the apps
  you allowed, since when and when each was last used; `Revoke` ends its tokens at their next
  request and closes its open sessions (their jobs keep running). The audit log has
  `consent.granted` and `consent.revoked`, and `client.added` and `client.removed` for `salsa
  client`.
- **`[oauth]`**, optional:

  ```toml
  [oauth]
  cimd = true              # false: only pre-registered apps
  ca_file = "cimd-ca.pem"  # PEM certificates trusted for CIMD fetches, besides the web PKI's
  ```

- **What the egress refuses:** CIMD documents are fetched only through the dialer, which resolves
  the name, checks every address, and connects only to checked ones. It refuses the whole fetch
  when any address is in an RFC 6890 special-use range (0.0.0.0/8, 10/8, 100.64/10, 127/8,
  169.254/16, 172.16/12, 192.168/16, the documentation and benchmarking ranges, multicast,
  240/4 and broadcast; for IPv6 `::`, `::1`, IPv4-mapped and NAT64 addresses, 2001::/23, 2002::/16,
  fc00::/7, fe80::/10, ff00::/8 and the rest of IANA's registry), a cloud's metadata service, or
  Salsa's own listener. `[dialer] allow_loopback` and `--dev` don't apply. It follows no
  redirect, takes only a 200 JSON answer of at most 5,120 bytes within 5 s, and dials one host at
  most 20 times a minute. A refusal shows on the consent page as `invalid_client: the app's
  client_id can't be used (REASON): …`, and the server logs `egress refused` and `client
  refused`. So a CIMD app must be served from a public address.

### Connector tokens

API-side MCP connectors call `/mcp` from the vendor's servers with a static token, and can't
sign in as you: the **Anthropic MCP connector** (the Messages API's `mcp_servers`) and
**OpenAI's hosted MCP** (the Responses API's `mcp` tool). For them, mint a narrow **connector
token** in the page:

- **Minting:** under Connected apps, **New connector token**: a name, the tools it may call
  (`shell_run`, `shell_write`, `fs_read`, `fs_write`, `wait_event`; `session_open` and
  `session_close` always), the targets (some of yours), and how long it lives: 1, 8 or 24 hours,
  **24 hours at most**. Create shows the token, `salsa_ct_…`, **once**: Copy it then. You may
  hold 50 unexpired tokens.
- **What it may do:** it works only at `https://NAME/mcp`, its audience, never at `/api/v1`. It
  acts as **`ct-…/for:u-…`**, the token for you: your targets, read at every request, ∩ its
  targets, and only its tools: `tools/list` lists those, any other is the tool error
  `forbidden`, and a target outside them is `not_found`. Never `sudo_secret_ref` nor
  `type_secret`. Its sessions,
  recordings (`NAME for EMAIL`) and certificates' key IDs (`agent:ct-…/for:u-…/s:s-…`) name it.
- **Revoking:** the token's **Revoke** in Connected apps ends it at its next request and closes
  its open sessions (their jobs keep running). Salsa stores only the token's SHA-256 and checks
  the store at every request, so a token survives a restart of Salsa and a revoked one is
  refused at once (`request refused`, reason `unknown`). The audit log has
  `connector_token.created` and `connector_token.revoked`.
- **The Anthropic MCP connector:** in a Messages API request, with the MCP connector's beta
  header (`anthropic-beta: mcp-client-2026-09-15` in platform.claude.com's docs in November 2026;
  older guides name `mcp-client-2025-11-20`):

  ```json
  "mcp_servers": [{"type": "url", "url": "https://NAME/mcp", "name": "salsa",
                   "authorization_token": "salsa_ct_…"}]
  ```

- **OpenAI's hosted MCP:** in a Responses API request, a tool
  `{"type": "mcp", "server_label": "salsa", "server_url": "https://NAME/mcp",
  "headers": {"Authorization": "Bearer salsa_ct_…"}, "require_approval": "never"}`.
- **Before you rely on it:** both call from the vendor's network, so `NAME` must be reachable
  from the internet over HTTPS with a public CA's certificate, and both must speak MCP
  2026-07-28, the one revision Salsa serves. Treat these entries as the vendors' documented shapes
  ("Agent hosts", above, says what has been run). Images don't reach these
  models: the tools are text only.

## Agent policy and confirmations

Every agent call that acts on a target, whoever makes it (a service principal, a hosted MCP
client, a connector token, `--dev`'s dev agent), over MCP or the REST API, is decided by a
[Cedar](https://www.cedarpolicy.com/) policy before it reaches the target: **allow**, **deny**,
or **hold** it until the user the agent acts for confirms it. Polls, waits, closing a session and
listing sessions decide nothing: they read or end the agent's own work. Neither do
`request_human`, which asks for a person and acts on no target, and a live view's two calls
(`live_view_ticket`, `lease`), which watch the session or pause it.

- **Action classes:** `session.open`; `shell.run` (a command); `secret.sudo` (a command through
  sudo, with the vault secret `sudo_secret_ref` names); `shell.write` (input, EOF or a signal to a
  running job); `file.read`; `file.write`; and, on a desktop, `observe`, `pointer` and `keyboard`
  (see "Agents on desktops"), and `secret.type` (an act's `type_secret`, below).
- **What a decision knows:** `salsa policy schema` prints it. The principal is a `Salsa::Agent`
  with `kind` (`dev`, `service`, `client` or `connector`), `name` (the service principal's name,
  the client's `client_id`, the connector token's name, or `dev`), `user` (the email of the user
  it acts for, or `""`) and `assurance`, how sure Salsa is of a hosted client's identity, from
  its grant: `registered` for an app the admin added with `salsa client add` that returns to an
  `https` URL, `cimd` for a CIMD app that returns to an `https` URL (claude.ai), and `loopback`
  for any app that returns to `localhost`, CIMD or registered (Claude Code), since any program on
  the user's computer can claim to be it. It is `""` for other agents.
  The resource is a `Salsa::Target` with `kind` and `tags`. The context is the call: `command`,
  `path`, `secret_ref`, `signal`, `tty` and, for a desktop's `pointer` and `keyboard`, `window`,
  the title of the window the act is in (see "Agents on desktops": `""` where Salsa can't read it),
  and for `secret.type` `region`, the field it types into in screen pixels (`{x, y, width,
  height}`, all 0 for every other action). The agent's and the target's attributes come from
  Salsa's store and the agent's token, never from what the agent sends; only the call's do.
- **Holds:** a permit annotated `@hold("confirm")` holds what it allows for the user the agent
  acts for to confirm; `@hold("approver")`, for an approver other than them (see "Approvers").
  A forbid always wins.
  Hold what matters, by tag, class and path, never everything that looks destructive: blanket
  holds train people to click Confirm without reading.
- **Grace holds:** a permit annotated `@hold("grace")` holds what it allows for a few seconds and
  then lets it run, unless a person stops it: a chance to stop a step, not an approval. The grace
  is `@grace("Ns")`, 1 to 30 seconds (5 without it); of several grace holds the longest counts,
  and a `@hold("confirm")` or `@hold("approver")` among the call's holds makes it a confirmation
  as before. While it
  waits, the person the agent acts for sees "The agent will … in N s" counting down in their
  Inbox, in the session's Watch tab and on an agent run's row in Runs, with **Stop** (the agent hears it was declined, as a
  declined confirmation, and nothing runs) and **Go now**; a desktop act's targets are marked on
  the desktop for everyone who watches it. When no one stops it, it runs: a desktop act only if
  the screen under its targets is still as it was when it was held, as a confirmed act (else
  `stale_observation`, saying it was held for its grace). The agent's call simply takes longer (MCP's `act`, `shell_run`…: no `approval_required`, no
  `wait_event`), and it waits and runs the same when no one watches. The audit log has
  `policy.decided` `held`, then `grace_elapsed`, or `approval.decided` `declined` by whoever
  stopped it and `declined`. The built-in policy has none. A REST call, which can't wait for a
  person, is refused under a grace hold as under a confirmation; a service principal's, which acts
  for no one, waits out its grace in the approvers' Inbox, where they may stop it (no one is
  notified of a grace hold: it asks no one).
  ```cedar
  // Keyboard input to targets tagged mail waits 5 s, so a watching person can stop a message.
  @id("grace-mail-keys")
  @hold("grace")
  @grace("5s")
  permit (principal, action == Salsa::Action::"keyboard", resource)
  when { resource.tags.contains("mail") };
  ```
- **Watched only** (`require_observer`): a permit annotated `@require_observer` allows what it
  matches only while a person watches the agent's session in a visible tab. With no one watching,
  the call is refused with `observer_required` (retryable: the same call works once someone
  watches) before anything runs and before any hold asks anyone, and its message tells the agent
  to ask for a watcher. It is checked at every call, so hiding the tab brings the refusal back.
  - **Who counts:** a person signed in to Salsa, with the session open in a tab of theirs (see
    "Watching and taking over"): the person the agent acts for, or an admin. On a desktop that is
    its Watch tab; on a shell session it is the Watch tab of one of its terminal (tty) jobs, which
    stands for the whole session. A session with nothing to watch (a shell session with no tty
    job running) has no watcher, so a rule on `shell.run` that should let the agent start the job
    to be watched leaves those out: `when { !context.tty }`.
  - **Visible** is what the browser says of the page: a tab behind another, a minimized window,
    and a session behind another tab of Salsa's own workspace are hidden. A tab that is closed,
    or whose connection stops answering, watches no longer.
  - **What doesn't count:** the agent's own live view (in an MCP host or an embed), which the
    agent's own credentials open, so it proves no person; and an admin's unlisted watch, which no
    one else may learn of.
  - `session.open` is never refused this way: nothing can be watched before it opens.
  ```cedar
  // On targets tagged prod, an agent uses the pointer and the keyboard only while a person
  // watches.
  @id("watched-prod")
  @require_observer
  permit (principal, action in [Salsa::Action::"pointer", Salsa::Action::"keyboard"], resource)
  when { resource.tags.contains("prod") };
  ```
- **The built-in policy** (`salsa policy show --built-in`): every action an agent's rights
  allow, with commands, sudo, input, file writes and a desktop's pointer and keyboard held on
  targets tagged `prod`. A signal, which can only stop a job, isn't held.

**Tagging targets:** `salsa target add NAME … --tag prod [--tag pci]…` (with `--replace`, the tags
are replaced too: no `--tag` clears them), or `tags = ["prod"]` in `--dev`'s `[[target]]`.
`salsa target list` shows them. A tag is read at each decision: a tag added while a session is
open applies at its next call.

**Writing a policy:** start from the built-in one, and add what you need. Three examples:

```cedar
// No agent wipes a directory anywhere.
@id("no-rm-rf")
forbid (principal, action == Salsa::Action::"shell.run", resource)
when { context.command like "*rm -rf*" };

// Writing under /etc on any target waits for the user's confirmation. On pci targets, only
// an app with assurance "registered" may act; the others may only read (and see a desktop): a
// CIMD app such as claude.ai ("cimd") and any app that returns to localhost, such as Claude Code
// ("loopback").
@id("confirm-etc")
@hold("confirm")
permit (principal, action == Salsa::Action::"file.write", resource)
when { context.path like "/etc/*" };

// Whatever an agent does on a change's submit page, a click or a key, waits for the user's
// confirmation: its window's title names the page.
@id("confirm-submit")
@hold("confirm")
permit (principal, action in [Salsa::Action::"pointer", Salsa::Action::"keyboard"], resource)
when { context.window like "Submit CHG* for approval*" };

@id("apps-read-only-on-pci")
forbid (principal, action in [Salsa::Action::"shell.run", Salsa::Action::"secret.sudo",
                               Salsa::Action::"shell.write", Salsa::Action::"file.write",
                               Salsa::Action::"pointer", Salsa::Action::"keyboard"], resource)
when {
  principal.kind == "client" && principal.assurance != "registered" &&
  resource.tags.contains("pci")
};
```

- `salsa policy check FILE` (or `-` for stdin) checks it without storing it, and prints
  `ok: N policies (sha256 …)`. It refuses a file that doesn't parse, or doesn't validate against
  the schema (a typo such as `resource.tag` is named), a template, a `@hold` other than
  `"confirm"` or on a forbid, a `@require_observer` with a value or on a forbid, two policies with
  one `@id`, and a file over 64 KiB: each problem on a line of its own.
- `salsa policy set FILE` checks it and stores it as the next version, `policy version N (sha256
  …)`: the next decision uses it, with no restart. Older versions stay in `salsa.db`, as history.
  `salsa policy show [--json]` prints the policy in force byte for byte, so `sha256sum` of it is
  its hash.
- **In the app:** an admin's Agents, then Policy, shows the policy in force with its schema,
  checks a text, and saves it as the next version (`admin_policy_get`, `admin_policy_check` and
  `admin_policy_put`, by the policy's tag), as `salsa policy set` does.
- **No matching permit is a deny:** an empty policy denies everything. A stored version that
  can't be used (only an edited `salsa.db` makes one) denies every decision, and the server logs
  `policy unusable` until you set one.

**Who confirms:**

- A **hosted client** (`mc-…/for:u-…`) or a **connector token** (`ct-…/for:u-…`): the user it
  acts for. An MCP client that can ask its user gets Salsa's confirmation as an MCP
  `input_required`: a URL to the confirmation in Salsa's app, `https://NAME/app/confirmations/ap-…`,
  when it declares URL elicitation, else a yes/no form. **Claude Code** shows the URL: open it in
  your browser (signed out, it goes through Salsa's sign-in and back; the page checks it's yours),
  read what the agent wants to do, and click Confirm; Claude Code's retry then runs it, once. A client that can't ask gets the tool
  error `approval_required` with the URL; it waits with `wait_event` (`approval_id`) and makes the
  same call again. A form's yes counts as a confirmation, by the client; the audit log says so
  (`via` `client`), since it is the host, not Salsa, that shows the form.
- **The app:** while actions wait for you, the **Inbox**'s **Confirmations** lists them
  (the agent, the action, the target, the command with any shell, working directory and
  environment it sets, or the path, and the agent's own justification, shown as its words, not
  Salsa's), with **Confirm** and **Decline**; the Inbox's link in the banner carries their
  count, and the tab's title starts with it, `(N) Targets · Salsa` (N counts your agents' requests
  for a person too: "When an agent asks for a person"). A confirmation waits 5 minutes (`[policy] confirm_ttl_s`, 10–3600); a confirmed action
  must then run within that time. A decline sticks until then: the same call is refused.
- **`--dev`:** the dev agent's held calls wait in the app's Inbox, which has no sign-in: there,
  confirmations guard against an agent's mistakes, not against another program on the machine.
- **Service principals** act for no one: what a policy holds of their MCP calls waits for an
  approver (see "Approvers"), in each approver's Inbox ("For an approver: the agent NAME asks"),
  and a grace hold of theirs waits out its grace there, where an approver may stop it. The REST
  API (`salsa exec`, `salsa fs`) can't ask: a held REST call is `policy_denied` (`this action
  needs confirmation, which only the MCP tools can ask for`). Write their policy so it never
  holds what they need over REST.
- Pending confirmations live in the server's memory: a restart drops them, and the agent's next
  call asks again.

**Confirming a desktop act** (a `pointer` or `keyboard` act over MCP):

- **You see its screen:** the confirmation shows the desktop as it was when the act was held
  (an act held within 2 s of the session's last act is held 2 s after it, so that what that act
  made the page draw late, a spelling underline under the user name it typed, say, is on it),
  with a numbered marker (1, 2, …) on each place the act clicks, drags or scrolls, in the
  Inbox and on the confirmation's own page (`/app/confirmations/ID`). An act of keys and text alone shows the screen with
  no marker, and says `It runs only if nothing on this screen changes but what animates.`
- **It runs only on that screen:** the confirmation binds the act's step (no other act ran in its
  lane, the agent saw no newer screen (one that differs from the last it counted only where
  something blinks, a caret blinking in another field, say, doesn't count, nor does one that
  shows only what the confirmation's screen showed, a spelling underline drawn before the hold,
  say, nor does that caret
  once it stops blinking, back as it was or after the agent saw it blink in both its states (a
  caret the agent's own act drew, blinking after, counts as seen in the state the act's screen
  showed); a change it saw animating counts once
  it has settled on something new, whether the agent looks again or the act runs), and the session's lease didn't change: no person paused,
  took over or handed back, and the agent asked for no person, nor did such a request run out) and the tiles of the screen under its targets; for keys and text alone, the whole
  screen but the tiles that were animating (and when the whole screen was animating, all of it:
  a confirmation never binds nothing). Both are checked again when the act runs, after you
  confirm. When the screen changed in the second before the act was held, the hold watches it
  for about a second more: a tile under the act that changes and comes back, as a caret just
  drawn begins to blink, may show either of the states it blinked between when the act runs
  (the user name's caret in the password box's row, say), and no other. It also binds the places it acts, as the markers show them: a click without a
  position acts where the pointer is, so if the pointer has moved since, the confirmation doesn't
  carry over, and the call asks you again with the new place marked. If the step or the tiles
  changed (a dialog appeared under the click while the confirmation waited, say), nothing runs: the confirmation reads `stale`, the agent gets `stale_observation` with
  the new screen, and its next call asks you again, showing that screen. A clock in a corner
  changes the whole screen, so a key's confirmation across a minute turning is stale: do it
  again.
- **`model_safety`:** an agent loop whose model raises its own safety checks (OpenAI's computer
  use loop does) passes them in `act`'s `model_safety`. Such an act is held for your confirmation
  whatever the policy allows (a policy's deny still denies it), and the confirmation lists them
  under `The model flagged this action:`, as the model's text. Service principals and the REST
  API can't confirm it: it is `policy_denied`. Confirmed, the act's result returns them as
  `acknowledged`, which the agent loop sends back to the model.
- **`type_secret`:** an agent types a vault secret into a desktop's field without seeing it:
  `act` with the one action `{"type": "type_secret", "ref": NAME, "region": {x, y, width,
  height}}`. Only a secret set with `--typeable` and bound to the target is typed (`printf '%s'
  "$OTP" | salsa secret set desk1-otp --target desk1 --typeable`), and each value once: `salsa
  secret list` shows it `typed …` until you give it a new value (`--typeable --replace`). Make it a
  secret that is changed after use, such as a one-time password: what is typed can show on the
  screen. The act is `secret.type`, which the built-in policy holds for your confirmation on
  every target (`confirm-secret-type`); the confirmation names the secret, shows the field as a
  box on its screen around the click's marker (the item's `screen.region`), and binds the field's
  tiles, and the act clicks the field's centre, then types the value as `type` types. A policy
  may forbid it (by `context.secret_ref`, `context.region`), and one that allows it without a
  hold types only into a field template (below). Hosted apps, connector tokens, runs and the
  REST API can't use it.
  The value is in no result, log or recording (the recording marks the field, `secret_typed`),
  and the field is blanked, a flat grey, in every screen Salsa takes of the desktop for an agent
  until it is gone. The recording marks where that blank ended too (`secret_field_gone`, at the
  first screen Salsa took after the field went), and what each screen Salsa takes for the agent
  greyed, when it differs from the last (`secret_blanks`: the fields where they are, and the boxes
  of what the typing drew where Salsa found it). Its desktop player and both its videos (from the
  records, and from an `audit_track`) grey the same: the field where it was typed from its
  typing, then what each screen greyed until the next one, to the recording's end if the session
  ended first. Between two of the agent's screens, Salsa finds what the typing drew again as the
  picture changes (at most 10 times a second and a fifth of the time, and once before each
  audit-track picture and checkpoint: a pass over a 1080p picture takes about 25 ms) and marks
  where it went, so a terminal's echo that the next
  lines scroll is grey at its new place in the player and the videos within about a tenth of a
  second of the move, and in the `audit_track`'s pictures and the seek bar's thumbnails (display
  checkpoints, greyed as they are taken) from the first that shows it. The fields stay where the
  last screen had them until the next one, so the line a scrolled echo left (the new prompt) is
  grey until then.
  A new session on a desktop where an earlier one typed greys, from its first screen, what that
  screen greyed. The recorded desktop still holds what the screen showed (the dots, an echo), which the
  forensic export (`--format jsonl`) keeps. Salsa finds the field by what is above and below it (a terminal's lines, a
  form's label; not what the typing drew there, such as a terminal's cursor), never by what it
  shows: its password shown by a Show button, its text selected,
  or the whole page selected, stays grey. When what is around it moves (a form scrolled, a terminal's lines),
  the grey moves with it, and the terminal's new prompt in the field's old place shows. The field
  is gone once what is around it is nowhere (the page or the dialog went, the terminal scrolled it
  off); a form's answer printed under it doesn't end it. A field with nothing around it Salsa can
  tell (a blank screen) is gone when most of the screen around it changes, or all of the field's
  place and some of what is around it. Salsa compares 64 × 64-pixel tiles there, so the grey can
  stay over a field's neighbours on a mostly blank screen until more of it changes. What the
  typing drew (an echo, a password's dots, in the field or wherever a terminal's cursor was; not
  the lines a terminal only scrolled while it typed, nor what the act's click took from the field
  that had the focus, its focus ring (square, rounded or a pill's), caret, spelling underline or
  the thicker line under a Material-style field, so the user name an agent typed there stays
  readable) stays blanked wherever it is, in every agent
  session on that desktop, a new or reopened one too, through any node of a cluster, and after the
  server restarts (Salsa keeps each desktop's blanks in its store, sealed: where the fields and
  what was typed are, by their pixels' hashes, never the value, for 30 days after they last
  changed): after the field is gone, and after a terminal scrolled it or a form moved it, Salsa
  finds its pixels, their shapes when they are drawn in other colours (a terminal's selection,
  its reverse video, with nothing around it), or what was around them when they are selected in
  a browser, and greys them there. Another page whose fields are where the form's were, with other
  labels, isn't taken for it: nothing of it is grey. What an app shows of the value in other pixels it can't follow:
  a form that sends it in its address shows it in the address bar once sent, in another font.
  That is why only values changed after use are typed: what shows once the form took it is spent.
  A secret that won't be typed (not typeable, typed already, not bound to the target) is refused
  at once, before anyone is asked to confirm it.
- **Field templates: `type_secret` without a person.** An agent that signs in on a schedule
  (a one-time password every night) would need you to confirm every sign-in. Instead, confirm it
  once, and register the field you confirmed as a template of the target while the server keeps
  the confirmation (until 10 minutes after it expires): on the confirmation's page in the app,
  once you confirmed it, **Remember this field** takes a name (`login-otp`) and registers it, if
  you are an admin. The target's page in Admin lists its field templates (the field, the screen,
  the confirmation each came from, and when), each with **Remove**; so do `salsa template list
  desk1` (names and dates) and `salsa template remove desk1 login-otp`. Through the admin API, with
  the confirmation's id (the `ap-…` in its address):

  ```sh
  curl --json '{"approval": "ap-…"}' -H 'If-None-Match: *' \
    -X PUT …/api/v1/admin/targets/desk1/templates/login-otp
  ```

  (`admin_field_template_put`, an admin's. As every edit of the admin API, it needs a
  precondition, else 428: `If-None-Match: *` creates, and `If-Match` with the template's `etag`
  replaces it.) `GET …/templates` lists them, each with its `etag`, and a `DELETE` with it removes
  one (`$etag` is the template's `etag` as the list gives it, its quotes included):

  ```sh
  curl -H "If-Match: $etag" -X DELETE …/api/v1/admin/targets/desk1/templates/login-otp
  ```

  The template is the field the confirmation marked, the screen's size and the 64 × 64-pixel tiles
  under the field as you saw them. From then on a `type_secret` on desk1 into that field (or a part
  of it), on a screen of that size whose tiles there look as they did, is decided with
  `context.template` set to `"login-otp"` (`""` when no template matched), and checked again just
  before it types: if the field changed, nothing is typed and the vault releases nothing
  (`stale_observation`). The built-in policy still holds every `secret.type`; lift its hold where
  your template matched by giving `confirm-secret-type` an `unless`:

  ```cedar
  @id("confirm-secret-type")
  @hold("confirm")
  permit (principal, action == Salsa::Action::"secret.type", resource)
  unless { resource == Salsa::Target::"desk1" && context.template == "login-otp" };
  ```

  A `type_secret` allowed without a hold where no template matched is still refused
  (`policy_denied`). The recording's `secret_typed` names the template it was typed under.
- **The screen is kept in memory only while the confirmation waits or is confirmed;** once it is
  used, declined, stale or expired, the server drops it, and the session's recording keeps it
  (see "Recordings").

**The audit:** every decision appends `policy.decided` (the agent, the target, the action, the
session's handle, `allow`, `held`, `confirmed`, `grace_elapsed` (a grace hold no one stopped),
`denied`, `declined`, `no_approver`, `stale`
(a confirmed act that ran nothing because its screen or step changed) or `unobserved` (a call a
`@require_observer` permit allows only while a person watches, refused because no one did), the
SHA-256 of the policy that decided, the determining policies' ids, the arguments' hash, and the
confirmation's id); a confirmation or a decline appends `approval.decided`, by you (`via` `page`)
or by the agent's client (`via` `client`); `salsa policy set` appends `policy.set` with the new
hash and the previous one. No entry holds the command or the path: the agent's recording holds
the call, and the arguments' hash links them. `salsa audit list --json | jq '.entries[] |
select(.action == "policy.decided")'` shows them.

## Stopping agents and limiting them

An agent is anything that calls Salsa's MCP server or agent API: a hosted MCP client acting for
a user (`mc-…/for:u-…`), a connector token (`ct-…/for:u-…`), a service principal (`sp-…`), or
`--dev`'s `dev`. Any of them can be **killed**: stopped at once, until a person lifts the kill.

**From the app:** **Your agents** (in the user menu) lists the agents that act for you (the apps
you granted and your connector tokens; `--dev`, which has no sign-in, has none), each with its
open sessions and running jobs. **Kill** asks nothing more, since **Lift the kill** undoes it: the
app then says what it stopped, `Killed NAME: 1 session closed, 2 jobs stopped.`, and the agent's
state reads `Killed WHEN` with Lift the kill. A kill an administrator made reads `Killed WHEN by
WHO: only an admin can lift it`, without Lift the kill.

**From the app** (an admin): Agents lists the service principals, each with Kill (a reason is
optional) or Lift, and **Agents killed now** lists every kill in force, a person's apps and
connector tokens too, each with Lift (`admin_kill_list`, `admin_agent_kill`, `admin_agent_lift`).

**From the CLI** (on the server, as the admin): `salsa agent kill ID [--reason TEXT]` kills any
agent, `salsa agent lift ID` lifts any kill, and `salsa agent killed [--json]` lists the kills in
force, with who made them, when, why, and what they stopped. ID is the agent's id, as
`salsa audit list` and the server's log name it. The reason (at most 200 characters) is shown to
the agent in every refusal. `kill` waits up to `--wait-ms` (5000 by default) for the running
server to enforce it, then prints `killed ID: N sessions closed, M jobs stopped`.

**What a kill does,** within 2 s on a reachable target:

- every later call of the agent is refused first, before anything else it would do:
  `agent_killed` (MCP's tool error, REST's 403, `salsa exec`'s exit 125), not retryable. Its
  calls in flight end with the same refusal, and its pending confirmations are withdrawn;
- its sessions close, in every run, ahead of whatever they had queued;
- every job it has running on a target is stopped by its **process group**: TERM, then KILL a
  second later for a group that is still there. That covers the jobs its sessions launched,
  recorded or not, and the jobs Salsa's records name on targets where it has no session open,
  through a short-lived session of its own. Queued jobs never start.

Nothing else is touched: the agent's grant or token keeps working after a lift, other agents and
people's terminal sessions go on, and the recordings end as any close ends them. A lift restarts
nothing: closed sessions stay closed, stopped jobs stay stopped.

**What a kill can't stop:** a process that left its job's process group (with `setsid`, or as a
daemon), and a sudo job's root command that ignores TERM (sudo passes TERM on, but KILL reaches
only sudo). Salsa has no containment on targets: for those, use the target's own tools.

**Kills last:** they are kept in `salsa.db`, so they survive restarts. A kill made with the CLI
while `salsa serve` is down (`killed ID; salsa serve will enforce it when it runs`) is enforced
when the server starts: the agent's recorded jobs are stopped then. A target that doesn't answer
within 10 s is **unreached**: the page and the CLI name it (`couldn't reach T1`), the server logs
`agent kill unreached`, and its jobs keep running; Salsa doesn't try it again later.

**Limits:** `[limits]` gives every agent the same budgets, counted per agent id in the server's
memory, so a restart refills them:

```toml
[limits]
calls_per_minute = 1200  # each agent's calls, MCP and REST: 1–100000
sessions = 40            # each agent's open sessions: 1–1000
jobs = 64                # each agent's running and queued jobs: 1–10000
runs = 16                # each person's agent runs going at once: 1–1000
run_wait_s = 604800      # an agent run's longest wait_for, in seconds: 60–2592000 (30 days)
run_provider_wait_s = 600  # how long an agent run asks its LLM provider again: 10–86400
run_unanswered_s = 86400   # how long a person's run waits on an unconfirmed action: 0–2592000
run_checks_per_s = 200     # the instance's checks of waiting agent runs a second: 1–100000
```

- A call over a budget is refused before the policy decides it, and runs nothing:
  `rate_limited`, retryable, with when to retry (MCP's `retry_after` and `limit`; REST's 429
  with `Retry-After`; the message ends `retry after S s`). The calls budget refills
  continuously; a session or a job frees its place when it ends (retry after 5 s).
- Reusing a session by `open_key` is never refused, and a session that ends no longer counts its
  jobs.
- **Choosing them:** the defaults are a few times what a busy agent does (Salsa's own heaviest
  test makes about 400 calls in a few seconds). Lower `calls_per_minute` to slow a runaway loop
  sooner; keep `sessions` and `jobs` above what your agents run at once, which a session's
  `max_sessions` (the target's channels) already bounds per session. `salsa exec` makes two calls
  a run.
- **`runs`** bounds one person's agent runs going at once, on every node together; one more is
  refused (400, `you have 16 runs going, the most at once`). A run costs memory and a process, not
  much CPU: "What agents' runs take" in the operator's guide has numbers to raise it by.
- **`run_wait_s`** bounds one wait of an agent run's (its model's `wait_for`, in
  the app's Agents): the model may ask for less, never more. A sleeping run holds no model call;
  its token budget still holds, so a long wait that checks often on a desktop (each check is a
  screenshot compared, no model call) costs nothing until it wakes. Its checks share one session,
  kept open between them while they come at most a minute apart (a wait that checks less often
  opens one at each check and holds none between them): a check costs the store about 5
  transactions.
- **`run_unanswered_s`** is how long a person's run stays put on an action that nobody confirmed in
  time (`[policy] confirm_ttl_s`), a day by default: it asks its model nothing meanwhile, so it
  spends no tokens, but it counts among its person's `runs`. Its session stays open only as long as
  an idle one does. Its person asks again, and the action is held anew, or declines it. Past the
  limit the run ends failed, saying what wasn't done. With 0 it doesn't wait: the model hears that
  nobody answered, and goes on. So does an embedder's run (a service principal's), whatever the
  limit.
- **`run_checks_per_s`** bounds the checks of every waiting run together, for the whole
  instance: each node takes its share, divided by the nodes up. A check that comes due while
  they are taken waits its turn, and the run's card in Runs says how long it waited. The
  default, 200 a second, is about 1,000 store transactions a second: what one Postgres carries
  beside the sessions of a thousand people (`docs/reports/scale.md`). Raise it with the
  database's room; 1,000 runs that each check every 2 s want 500.
- **`run_provider_wait_s`** bounds how long an agent run asks its LLM provider again while the
  provider can't answer: a rate limit (429), an overload (Anthropic's
  529), another server error (5xx), a timeout or a connection that failed. Salsa waits the
  answer's `retry-after` (at least a second), else 2 s, doubling up to a minute, and asks the
  same request again; the run is **Retrying** meanwhile, each pause a step. Past the limit (or
  when the provider asks for a longer wait than it), the run fails and says so. A 400, 401, 403 or
  404 fails it at once: asking again can't mend a wrong key or model. The server logs each try (`the provider couldn't answer`).

**The audit:** each kill appends `agent.killed` (who killed it, `cli:UID` or the user's `u-…`, the
agent's id, the kill's number and reason), each lift `agent.lifted`, and each session a kill
closed ends with `session.closed` and the reason `killed`. What a kill stopped is in `salsa agent
killed`. Rate limiting isn't audited; the server logs `agent rate limited` at most once a minute
per agent and limit.

## The frame budget

Desktops cost the server most: each desktop session runs a `salsa frame` that decodes it, and V
encodes it once more per rung. The server keeps a **frame budget** so that it stays
within what it can do, and degrades watchers before anyone at a keyboard.

```toml
[budget]
desktops = 28        # desktop sessions with a salsa frame at once (1-10000).
                     # Default: one per 256 MiB of the host's memory, at least 4
encode_units = 36    # V encoding at once, in units of 640 x 360 at 30 frames a second
                     # (1-1000000). Default: 9 per CPU
lean_launch = true   # false: refuse a person's rdp desktop at_capacity instead of opening it
                     # lean when every place is taken. Default: true
```

Every key is optional; a bad value is a config error that names the key and its range.

- **Units:** a rung's picture at its frame rate, in 640 × 360 at 30 frames a second, rounded up: a
  1024 × 768 desktop costs 4 at 30 frames a second and 2 at 15; 1920 × 1080 costs 9 and 5; 3840 ×
  2160 costs 36.
- **Desktops:** a vnc session, a `full` rdp session or an agent's desktop holds a place from its
  open until its processes have ended (a `lean` rdp session holds none). An open beyond
  `desktops` starts nothing: a person's page shows the error `at_capacity` ("the server runs its
  most desktop sessions at once ([budget] desktops = N); try again later"), and an agent's
  `session_open` is `rate_limited` (REST 429, `Retry-After: 5`, `limit` `desktops`).
- **A lean launch:** with every place taken, a person's rdp desktop that the web app opens
  (over passthrough) opens `lean` instead of `at_capacity`, unless `lean_launch = false`: its
  adapter alone, holding no place, as a `lean` target's session. It records no display
  checkpoints or audit track, and someone else can watch it only once a place has freed (a join
  before that is refused `at_capacity`) and where `salsa rdp probe --epoch` found that its host
  resets. A vnc desktop, an rdp one opened over V, a `tls` target's and a host that draws
  without the graphics pipeline need `salsa frame`, and are refused as before. Its dev stats say
  `video.promotion.launched` `at_capacity` (`class` for a `lean` target's session).
- **A person's own encoder is never degraded:** the opener's native rung always runs at full
  rate, whatever it costs; `desktops` bounds how many there are. Only text that changes with
  nobody at the keys goes at most 15 frames a second (a log scrolling in a terminal), as a
  terminal paces its output: from a key or a pointer move, for 250 ms, every picture goes at once.
  A video or an animation is never paced: it keeps every picture the desktop draws.
- **The watch rungs fit in what is left.** Each runs at `full` (30 frames a second), `half_rate`
  (15) or `off`. When the natives and the watch rungs cost more than `encode_units`, the watch
  rung at the best level, then the costliest, then the newest session's, steps down a level, until
  they fit. A level falls at once and rises a step at a time, every 2 s at most. At `off` its
  watchers get stills (`Egress: V (over capacity)` in their session's details) until there is
  room again. The server logs `watch rung level` at each change.
- **What is in use:** in `--dev`, `GET /api/dev/budget` gives `{"desktops": {"used", "max"},
  "encode_units": {"used", "max"}, "rungs": [{"session", "rung", "level", "units", "picture",
  "encoder"}]}`, and each session's dev stats show its rungs (`video.rungs`) and slots
  (`video.slots`). A desktop the GPU encode broker encodes (see "GPU encoding") holds a place, but
  its rungs count 0 units (`encoder` `broker`), and its watch rung stays at `full`.

The edge keeps this budget for its own node from these fixed costs. The node agent will keep it
from measured capacity, across nodes.

**Resyncs** (storm control): a desktop's viewers that come back at once (every open page after the
edge was killed and started again) each need a fresh picture: a key frame on V, a full repaint
otherwise. The server gives them out at a pace, so that a thousand desktops resuming don't burst
a picture each:

```toml
[resync]
events_per_s = 50          # fresh pictures a second, a second's worth at once (1-100000)
bytes_per_s = 50000000     # their key frames' bytes a second (100000-100000000000)
```

A page waiting for its turn keeps its last picture. In `--dev`, `GET /api/dev/resyncs` gives the
rates, how many were let through (`taken`) and asked again later (`held`), the key frames' bytes
(`charged_bytes`), and the most of each any second saw (`peak_events_per_s`, `peak_bytes_per_s`).

## GPU encoding

On a server with an NVIDIA GPU, **the GPU encode broker** (`salsa broker`) encodes
people's desktops over V on the GPU with NVENC, instead of a `salsa encode` each. It keeps each
desktop's picture in surfaces on the GPU, updates them from the damaged areas `salsa frame` names,
and has NVENC convert the colour and encode H.264 High with CABAC, for both rungs. What the person
sees is as before: first frame, typing, refinement, joins, watchers, the frame budget. NVENC makes
H.264 where `salsa encode` makes AV1 (AV1 from NVENC is future work), so the broker takes a
desktop only when the browser of the person who opens it decodes H.264; the session's watchers
then get H.264 too, and one that can't decode it gets rects or stills. It costs
the server's CPU far less per stream, and adds a little less latency. S9's record (below) has the numbers.

```toml
[gpu]
backend = "nvenc"                 # required: "nvenc", or "software" (a stand-in for tests, --dev only)
device = 0                        # the CUDA device: 0-15. Default 0
driver_dir = "/opt/salsa-nvidia"  # optional: a directory holding the driver's libcuda.so.1,
                                  # libnvidia-encode.so.1 and libnvidia-ml.so.1 (NVML, for the
                                  # telemetry), and no libc.so.6. Unset: the loader's own paths
preset = "p1"                     # NVENC's preset, "p1" (fastest) to "p7". Default "p1"
sessions = 20                     # people's desktops the broker encodes at once: 1-1024. Default 20 (S9's)

[cgroups.broker]                  # the broker's cgroup, as the other classes' (16-65536, 8-4096, 5-6400)
memory_max_mib = 2048
pids_max = 256
cpu_percent = 400
```

A bad value is a refusal at start that names the key and its range, as the other tables' are.
`preset` and `driver_dir` apply to `nvenc` only.

- **What it encodes:** people's desktops (a vnc session, or a `full` rdp session, that a person
  opened in the browser), up to `[gpu] sessions` at once. The supervisor logs `display attached
  session=S process=broker pid=P device=N` for each, and `display detached session=S
  process=broker reason=closed` (or `failed: …`) when it ends.
- **What keeps its own `salsa encode`:**
  - a desktop whose opener's browser doesn't decode H.264, with `nvenc`: its `salsa encode` makes
    AV1;
  - an agent's desktop: it is encoded only while someone watches it, and many idle agent desktops
    would fill the broker's places (no log line: it is the normal case);
  - a person's desktop beyond `[gpu] sessions`: `gpu broker full (N of N); session S gets its own
    salsa encode`;
  - a desktop the broker refused, or didn't answer within 2 s: `gpu broker refused session S:
    REASON; it gets its own salsa encode`;
  - every desktop when the GPU or its driver is missing: at start, `gpu broker unavailable:
    REASON; desktops encode in software` (the reason names `libcuda.so.1`,
    `libnvidia-encode.so.1` or the device); `salsa serve` starts and serves V in software;
  - every desktop after the broker died: `gpu broker exited code=C signal=S; desktops encode in
    software from now`. The desktops it encoded end with `display_failed`, as if their `salsa
    encode` had died; the others go on. It isn't started again until salsa serve restarts.
- **At start** it logs `gpu broker ready backend=nvenc device=0 name="NVIDIA L4" driver="…"
  preset=p1 sessions=20 pid=P` before the startup line, or the `unavailable` line above.
- **Its telemetry:** with `[telemetry]`, the desktops it encodes against `[gpu] sessions`, and on
  NVENC the GPU's encoder use, memory and NVENC sessions, which it reads through NVML every 5 s
  ([Telemetry and flight records](guides/operator.md#telemetry-and-flight-records)). Without
  NVML it logs `no GPU telemetry: …` once at start and encodes as before.
- **Its sandbox** is the adapter's (no network, and no file but those below), plus, with `nvenc`,
  what NVIDIA's driver needs: read access to the directories that hold the driver's libraries
  (with a `driver_dir` of symlinks, the directories their targets are in: on Ubuntu, with
  `/opt/salsa-nvidia`, that is the whole of `/usr/lib/x86_64-linux-gnu`; with no `driver_dir`,
  the loader's standard directories), and to the C library's `libdl.so.2`, `libpthread.so.0` and
  `librt.so.1`, which they name; `/proc/driver/nvidia` and its own `/proc/self/maps`; read, write
  and device ioctls on the NVIDIA device nodes (`/dev/nvidiactl`, `/dev/nvidia-uvm`,
  `/dev/nvidia-uvm-tools`, `/dev/nvidiaN`), since the driver's library talks to its kernel module
  by ioctls on them alone; and UNIX sockets only, which it may bind and listen
  on, because the driver listens on an abstract socket of its own, in the broker's private
  network namespace, where nothing else can reach it. It can't connect anywhere (the driver's
  look for an MPS daemon gets an error) or start a program (the driver's attempt to run
  `nvidia-modprobe` gets an error, and it goes on). It runs as `[compartments] user` in
  privileged mode, in the cgroup `broker` under salsa serve's when cgroups are delegated. Each
  desktop it encodes gets surfaces of fixed sizes, zeroed whenever they pass from one desktop (or
  rung) to another.

### The driver

The broker loads NVIDIA's driver at run time; the `salsa` binary links none of it.

- **Ubuntu:** install the newest `-server` driver
  branch that `ubuntu-drivers list --gpgpu` offers, with its NVENC library
  (`libnvidia-encode-NNN-server`) and its utilities, and reboot. Make `/dev/nvidia-uvm` at every
  boot (`nvidia-modprobe -u -c=0`, from a systemd unit): without it the driver runs the setuid
  `nvidia-modprobe` itself, which the broker's sandbox refuses. A Salsa built with Nix can't use
  `/usr/lib/x86_64-linux-gnu` as its `driver_dir`, since that would load Ubuntu's glibc into a Nix
  glibc process: make a directory of symlinks to the driver's libraries alone (`libcuda.so.1`,
  `libcuda.so`, `libnvidia-encode.so.1`, `libnvidia-encode.so`, `libnvidia-ptxjitcompiler.so.1`
  and `libnvcuvid.so.1`, which `libnvidia-encode.so.1` needs), such as `/opt/salsa-nvidia`, and
  set `driver_dir` to it.
  `salsa serve` refuses a `driver_dir` that holds `libc.so.6`, and so do `salsa gpu check` and
  `bench` for `--driver-dir`.
- **NixOS:** with `hardware.nvidia` enabled (and `hardware.graphics`), the driver's libraries are
  in `/run/opengl-driver/lib`: set `driver_dir = "/run/opengl-driver/lib"`, or leave it unset.
- **GeForce cards** allow 8 NVENC sessions per system, and each desktop with a watcher uses two:
  set `sessions = 4` there. Datacenter GPUs (the L4, A10, …) have no such limit.

### Checking a GPU, and sizing `sessions`

`salsa gpu check` tells you whether a GPU works with the broker, and what it produces:

```sh
salsa gpu check --driver-dir /opt/salsa-nvidia
salsa gpu check --driver-dir /opt/salsa-nvidia --json
```

It runs nine checks (`load`, `caps`, `zeroing`, `colour`, `stream`, `keyframe`, `layers`, `cap`,
`refine`), a line each, `ok` or `FAIL`, and exits 0 when all pass, 1 when one fails, and 2 when
the GPU or its driver is unavailable (saying why). `--device N` (0–15) picks another GPU and
`--preset pN` another preset. `--driver-dir` is checked as `[gpu] driver_dir` is (an absolute
directory holding `libcuda.so.1` and no `libc.so.6`), and a refusal is a usage error, exit 2. `salsa gpu check --backend software` checks the stand-in, anywhere
(it refuses `--preset` and `--driver-dir`, as `[gpu]` does with `backend = "software"`). The
stand-in makes what `salsa encode` would, AV1 with libaom, in NVENC's colour; its `caps` line
reads `libaom, the stand-in: AV1 Main, RGBA input, pictures up to 3840x2400 both ways; temporal
SVC: supported`.

The check decodes what the encoder made, to measure its colour and to show that the stream
decodes without its upper layer. NVENC's stream is H.264, which only a build with the `h264`
feature decodes (see the licensing note under "Video (V)"). In any other build, `colour` reports
what the stream's VUI says and that it was not decoded and not measured, and `layers` counts the
droppable access units and doesn't decode the rest; both say ``this build has no H.264 decoder
(the cargo feature `h264`)``. The stand-in's AV1 is decoded in every build.

`salsa gpu bench` measures how many streams the GPU carries:

```sh
salsa gpu bench --driver-dir /opt/salsa-nvidia --streams 40
salsa gpu bench --driver-dir /opt/salsa-nvidia --streams 80 --content office --fps 15
```

It encodes N streams at once (`--size`, 1920x1080 by default) for `--seconds` (20), and prints
JSON with each stream's achieved rate, the encode time, the bitrate, and `kept_up`: true when
every stream kept its rate and encoded within its frame time. Raise `--streams` until `kept_up` is
false. **Set `[gpu] sessions`** to half the largest office count that kept up at 15 frames a second
(a desktop with a watcher encodes two streams), or fewer if the GPU serves other work.

### The colour, and the stats

NVENC converts the desktop's RGB to YUV itself, on the GPU, as BT.601 at limited range; the broker
says so in the stream (its VUI) and in V's `VideoConfig` (`color: bt601-limited`), and the page's
decoder is configured with it, so colours show as the X screen has them. A `salsa encode` stream
is BT.709 at full range, as before. The dev stats (`--dev`, `GET /api/dev/sessions/S/stats`) say
which: `video.encode.encoder` is `{"kind": "process", "backend": "libaom"}` for a `salsa encode`
and `{"kind": "broker", "backend": "nvenc", "device": 0, "name": "NVIDIA L4", "driver": "…",
"preset": "p1"}` for the broker; `video.encode.color` is `bt709-full` or `bt601-limited`; a
broker session's stats add `upload_us` (its pictures' copies to the GPU) and `broker`
(`sessions` attached, and its `surfaces`: `in_use`, `free`, `zeroed`). `pid`, `pss_kb` and
`cpu_ms` are the broker process's.

**A licensing note.** NVENC is NVIDIA's encoder, in NVIDIA's driver, under NVIDIA's license: Salsa
ships no encoder code for it, only the bindings that call the driver at run time
(`vendor/moq-nvenc`, MIT). Installing the driver is the operator's step, under its own terms.

### S9: software V or the GPU

S9 compared software V with the broker on an NVIDIA L4 (AWS `g6.xlarge`, 4 vCPU), at NVENC's
presets P1 and P4: `docs/reports/s9.md` gives the method, the numbers and the decision, and
`docs/reports/s9.json` the record. On that host, at P1 (the default preset); the latency is the
mean of 21 runs, because one run's p50 varies by several milliseconds from session to session,
and the ranges in brackets are five instances' (the record and four repeats, in
`docs/reports/s9-repeats/`):

The software column was measured with OpenH264, which `salsa encode` used then; it now encodes
AV1 with libaom, whose costs are in `docs/design/display-and-media.md` §7.2 ("Why AV1:
measurements"), and S9 has not been run again with it.

| | Software (OpenH264) | GPU broker (P1) |
|---|---|---|
| V's added latency over the rects path, p50 | + 7.7 ms (+ 3.6 to + 7.7) | + 5.4 ms (+ 1.4 to + 5.6) |
| Text legibility (minimum luma PSNR) | 52.6 dB | 48.1 dB |
| CPU per office 1080p stream | 6.4% of a core (6.4 to 9.3) | 0.6% (0.5 to 0.8) |
| A join's IDR | 727 KB, 23.8 ms | 41 KB, 2.3 ms |
| Full-motion 1080p30 streams | 0 | 20 (30 at times: the boundary) |
| Office 1080p streams at 15 fps | 14 | 40 |

**What to run.** Software V meets its own targets (at most + 20 ms, at most 15% of a core per office
stream), so it stays the default, and a server without a GPU serves V well. **For V-heavy pools,
use the broker** on a server with an NVIDIA GPU: almost no CPU per stream, a far cheaper join,
and slightly less latency (about 1.5 ms a key on average over the five instances). It stays short of the plan's own GPU targets (50 full-motion or 100 office streams
per GPU): the L4 carried 20 and 40 on a 4-vCPU host. `[gpu] sessions` defaults to 20, half the
L4's office capacity at P1 (a desktop with a watcher encodes two streams); size it for your own GPU
with `salsa gpu bench`. P4 encodes no more legibly than P1 here, and carries fewer streams.

## Sandboxes, uids and cgroups

`salsa serve` is a tree of processes: the **supervisor** (`salsa serve` itself), which starts the
**keys process** (the only one that holds the SSH user CA, the vault, and the recording and anchor
keys), the **edge** (HTTPS, the page, SWP, the API and MCP), the **dialer** (the only one that
connects to targets), and one **adapter** per session, with a desktop session's `salsa frame` and
`salsa encode` (see "Video (V)"). Each runs in a sandbox cut to what it does, so a bug in one of
them yields that process's reach and no more.

**The tree.** The supervisor applies its profile before it starts any child, and every child
inherits it: seccomp filters and Landlock rulesets pass to children and can only be added to. Then
each child adds its own. What each may do:

| Process | Files (Landlock) | Network | Programs and processes | Other |
|---|---|---|---|---|
| **Every process** (the supervisor's profile) | may execute `salsa` alone; may make no device node, FIFO, socket file or symlink | no TCP port bound; sockets only UNIX, IP (not raw or packet) and route netlink | no ptrace, no mounts, no `setns`; no kernel modules, BPF, io_uring, keyrings, reboot or swap; no signal or abstract UNIX socket outside the tree | no core dumps, no new privileges; stays dumpable |
| **Keys** | reads `keys/vault/`, nothing else, after its start | none: any socket kills it | starts none: `execve` or `fork` kills it | its own user and network namespaces; not dumpable |
| **Edge** | `salsa.db` (with `-wal`, `-shm`); `spool/` and `anchors/` (read, write, create, remove); each file witness's file (write); the web root, only with `--web-root` (read); the resolver's files (read). **Not** `keys/` or `tls/`, and no new file in the state directory | connects (the OIDC provider, webhook witnesses), accepts on the listener it inherits, and serves QUIC on the UDP socket it inherits; never listens | starts none | stays dumpable |
| **Dialer** | reads `salsa.db` (with `-wal`; writes its `-shm`, as SQLite's readers do) and the resolver's files, nothing else | connects; never listens or accepts | starts none | stays dumpable |
| **Adapter** (one per session), and a desktop's `salsa frame` and `salsa encode` | none | none of its own: its target connection comes from the dialer | starts none | its own user and network namespaces; not dumpable |

The supervisor binds the UDP socket for WebTransport beside the listener, on the same address and
port number, before its own sandbox, and the edge alone inherits it (its fd 7, unless
`--webtransport off`). The edge's profile is unchanged by it: a socket that is already bound needs
nothing the profile refuses, and the QUIC certificate and its key are made in memory.

The resolver's files are `/etc/hosts`, `/etc/resolv.conf`, `/etc/nsswitch.conf`,
`/etc/host.conf` and `/etc/gai.conf`, those that exist, each by the file it leads to. Where
`/etc/resolv.conf` leads into a resolver's own directory beneath `/run` (systemd-resolved's
`/run/systemd/resolve/`, resolvconf's, NetworkManager's), the edge and the dialer may read that
directory's files instead: the resolver writes its file anew when it restarts, and a rule on the
old file would leave every name lookup failing until Salsa restarted. A `resolv.conf` that is a
file in `/etc` itself keeps a rule of its own (a rule on `/etc` would grant all of it), so when a
tool replaces it with a new file (NetworkManager on Rocky, Alma or RHEL; Debian 11's
dhclient-script at each lease) the running edge and dialer can't read it. `salsa serve` looks every
2 s, and when any of the resolver's files is no longer the one they were granted, it restarts
itself in place, as `systemctl restart` would but on the same listener: every process stops as for
SIGTERM, ending its sessions as any restart does, and starts again
a few seconds later, its log saying `the resolver's files were replaced`. It restarts at most once
every 10 s. A tool that rewrites the file in place (dhcpcd, Debian 12's dhclient-script) needs
none. The edge makes every file of its start
(the store, `spool/`, `anchors/`, a missing file witness's file) before its sandbox, which then
lets it write them but not make others: a witness file deleted while the edge runs comes back only
at a restart, and until then that witness is down. Each process applies its profile while it is
one thread, before it reads anything a peer sends.

**`salsa rdp probe`** (see "Probing a host") isn't part of the tree: an admin runs it, and
`salsa serve` needn't be running. It applies the adapter's profile to itself, under the name
`probe`: no file, no TCP connection of its own, no program started, its own user and network
namespaces, not dumpable.

- Before the sandbox, while it is one thread: it reads the target and its secret from the state
  directory, opens its output files, writes the audit entry, and connects to the host.
- After it: TLS with the pin, the login, and everything the host sends. The probe can then only
  read and write the socket and the files it already holds.
- If the sandbox can't be applied, the probe stops (`salsa rdp probe: the sandbox: …`) before it
  reads a byte from the host. Its report's `sandbox` says what was applied: `landlock` `full` or
  `partial`, and `namespaces` `user,net`, or `none (ERRNO)` where the host forbids unprivileged
  user namespaces.

**The log.** Each process logs one line as its sandbox is applied:

```
sandbox applied process=edge profile=4f0c2e9a1b7d3a55 landlock=full landlock_abi=8 seccomp=on namespaces=off capabilities=none dumpable=true oom_score_adj=0 core_limit=0
```

- `process` is `supervisor`, `keys`, `edge`, `dialer`, `adapter`, `frame` or `encode` (an
  adapter's, a `frame`'s and an `encode`'s line names its `session` too).
- `profile` is a digest of the profile's description: the first 16 hex digits of its SHA-256.
- `landlock=partial` (at warn) means the kernel's Landlock is older than the profile asks (ABI 6),
  and enforces only part of it. A kernel without Landlock, or any other failing step, stops the
  process: `the sandbox: …`, and `salsa serve` doesn't serve.
- `namespaces` is `user,net` for the keys process, the adapters and the display processes, `none
  (ERRNO)` (at warn) where the host forbids unprivileged user namespaces, and `off` for the rest.
  In a container under Docker's default seccomp profile it is `none (EPERM: Operation not
  permitted)`: that profile refuses `unshare`. The image's own profile (`salsa seccomp-profile`)
  allows the one call they make, and gives them `user,net` there too ([The full
  sandbox](guides/operator.md#the-full-sandbox)).
- `capabilities` is `none`; `none (bounding set kept)` for a process that can't empty its
  bounding set (unprivileged, without a user namespace; with no new privileges it grants
  nothing); or the privileged supervisor's `setuid,setgid,kill`.
- `oom_score_adj` is the process's, which it set as it applied its sandbox, so that the OOM killer
  picks a session's processes first and the supervisor and the edge last: `-900` for the
  supervisor and the edge where they may lower it (root, before the supervisor drops its
  capabilities, or a service manager that started them there: `OOMScoreAdjust=-900`), and else
  what `salsa serve` was started with; above that, the keys process and the dialer `100`, the GPU
  broker `300`, and each adapter, display process, agent run's runner and probe `500`, each counted
  from what `salsa serve` was started with when that is above 0 (a desktop's user services start
  at 100, and their adapters are then at 600).

**Checking a profile.** `salsa-dev sandbox PROCESS` (a developer tool, not shipped) builds the
profile of `supervisor`, `keys`, `edge`, `dialer`, `frame` or `encode` from the inputs `salsa
serve` gives it, with the process's own code, applies it to itself, and tries one thing:

```sh
salsa-dev sandbox edge --state-dir ~/.local/state/salsa --dev read ~/.local/state/salsa/keys/anchor.key
# {"process":"edge","profile":"…","op":"read",…,"ok":false,"errno":"EACCES","status":null}
salsa-dev sandbox edge --state-dir ~/.local/state/salsa --dev exec /bin/true; echo $?
# 159: seccomp killed it (the shell may say Bad system call)
salsa-dev sandbox supervisor --program target/debug/salsa exec /bin/sh   # "errno":"EACCES"
```

Its ops are `read`, `append`, `create`, `list`, `exec`, `connect`, `bind`, `socket KIND`
(`unix`, `inet`, `udp`, `raw`, `netlink-route`, `netlink-audit`, `packet`), `mkfifo`, `symlink`,
`ptrace PID` and `signal PID`. `--describe` prints the profile's description and digest instead,
applying nothing: the same digest as the live process's `sandbox applied` line means the probe
tested what runs.

**Without root (the default),** every process of the tree runs as the user who started
`salsa serve`. The sandboxes still hold, but the processes share one uid: an adapter that escaped
its sandbox could signal or read its siblings as that user could. The log says `compartments off`
with the uid. `salsa serve` refuses `[compartments]` when it doesn't run as root.

**As root with `[compartments]`,** each adapter gets a uid of its own:

```toml
[compartments]
user = "salsa"                  # the account the keys process, the edge and the dialer run as
adapter_uids = "200000-209999"  # each adapter runs as a free uid of the range, with the gid of
                                # the same number
```

- The supervisor binds the listener and sets cgroups up as root, then keeps only `CAP_SETUID`,
  `CAP_SETGID` and `CAP_KILL` (it stays uid 0, to write its cgroups' files). No child runs as
  root: the keys process, the edge and the dialer run as `user` (its uid and primary gid, no
  supplementary groups), and each adapter as the lowest free uid of `adapter_uids`, held until
  the adapter is reaped. Adapters on different uids can't signal, trace or read each other. With
  every uid in use a new session fails: `no free uid in [compartments] adapter_uids (N in use)`.
- `salsa serve` checks the table before it starts anything, and refuses: root without
  `[compartments]` (`only the supervisor runs as root`); a missing or unknown key; a `user` that
  isn't an account, or is uid 0; a range that isn't `FIRST-LAST` within 1000–4294967294, or that
  holds `user`'s uid or gid; and a state directory that is missing or isn't `user`'s.
- The log says `compartments enabled` with the user, its uid and gid, and the range.
- The state directory belongs to `user`, and the config and `[tls]`'s files must be readable by
  it. Adapters read no file.

Setting it up:

```sh
useradd --system --home-dir /var/lib/salsa --shell /usr/sbin/nologin salsa
install -d -o salsa -m 0700 /var/lib/salsa
install -d -m 0755 /etc/salsa
install -o root -g salsa -m 0640 salsa.toml /etc/salsa/salsa.toml   # with [compartments]
sudo -u salsa salsa ca show --state-dir /var/lib/salsa              # the CA your hosts trust
```

```ini
# /etc/systemd/system/salsa.service
[Unit]
Description=Salsa gateway
After=network-online.target
# It starts again however often it fails, with nobody there to start it.
StartLimitIntervalSec=0

[Service]
# As root: salsa serve keeps CAP_SETUID, CAP_SETGID and CAP_KILL, and starts no child as root.
ExecStart=/opt/salsa/bin/salsa serve --state-dir /var/lib/salsa --config /etc/salsa/salsa.toml --public-url https://salsa.example:8444 --listen 0.0.0.0:8444
# salsa serve alone in its cgroup, with the controllers it gives each session.
Delegate=cpu memory pids
KillMode=mixed
# A server that exits 1 after a process of its tree died (or is killed) starts again: systemd
# kills what is left of the tree first, and the start after a crash is clean.
Restart=on-failure
RestartSec=1s

[Install]
WantedBy=multi-user.target
```

Then `systemctl daemon-reload && systemctl enable --now salsa`. To run unprivileged instead,
set `User=salsa` in `[Service]` and leave `[compartments]` out.

**Session classes and `[cgroups]`.** When `salsa serve` runs alone in a delegated cgroup v2 (a
systemd service with `Delegate=`, as above), each session's adapter gets a cgroup of its own with
its class's limits, and the log says `cgroups enabled` (with `cpu=true` when the `cpu` controller
is delegated too). Otherwise it says `cgroups unavailable`, and adapters share the server's
cgroup. A person's terminal session is class `terminal`; an agent's session, and the short
sessions a kill opens, are class `agent`; a desktop session is class `full`, whose display
processes (see "Video (V)") take `frame` and `encode`, or, for a target whose class is `lean`,
class `lean` (below):

```toml
[cgroups.terminal]          # each terminal session's adapter
memory_max_mib = 128        # memory.max, in MiB: 16–65536
pids_max = 32               # pids.max: 8–4096
cpu_percent = 100           # cpu.max: 5–6400 (100 is one CPU), over a 20 ms period

[cgroups.agent]             # each agent session's adapter, kill sessions included
memory_max_mib = 256
pids_max = 32
cpu_percent = 100

[cgroups.full]              # each desktop session's adapter
memory_max_mib = 128
pids_max = 32
cpu_percent = 100

[cgroups.lean]              # each lean rdp session's adapter, which runs alone
memory_max_mib = 128
pids_max = 32
cpu_percent = 100

[cgroups.frame]             # each desktop session's salsa frame: its picture, twice
memory_max_mib = 384        # (the largest desktop, 8192 x 4096, is 128 MiB a copy)
pids_max = 16
cpu_percent = 100

[cgroups.encode]            # each desktop session's salsa encode: its encoders, twice a 4K
memory_max_mib = 1024       # desktop's (422 MiB), and two CPUs for a key frame's rows
pids_max = 16
cpu_percent = 200
```

A desktop session's three cgroups are `S`, `S.frame` and `S.encode`, for its session id S. A
display process killed for memory logs `display process killed by the OOM killer` with its
`process` (`frame` or `encode`), and ends its session with `display_failed`.

- Every key is optional, in both modes, and the values shown are the defaults: at least twice
  what the heaviest sessions of `salsa-dev bench density` use (a terminal session flooding 64 MB
  peaks at about 4 MiB of anonymous memory and 6 tasks; an agent session reading a 16 MiB file
  and a 32 MB job, about 18 MiB and 5 tasks). A recording's page cache counts towards
  `memory.max`, but the kernel reclaims it rather than killing for it.
- A value out of its range, an unknown key or an unknown class stops `salsa serve`, naming it:
  `[cgroups.terminal] memory_max_mib is 8; it must be an integer from 16 to 65536`.
- Each session's cgroup also gets `memory.swap.max` 0 and `memory.oom.group` 1, and the adapter
  `adapter started` line names its `class` and `uid`.
- **A target's class:** `full` (the default) or
  `lean`, given by `salsa target add --class lean`, the admin's form (Session class), the API's
  `class`, or `class = "lean"` in an rdp `[[target]]` table; any other value is refused
  (`target "win1": class must be one of full, lean; got "medium"`), as is the key on another kind
  of target. `[rdp]` holds `h264_decoder` alone (below): `[rdp] class`, `profile` and `epochs`,
  which chose for the whole server before, stop `salsa serve` with where each went (`[rdp] class
  was removed: a target has a class of its own (…)`).

  ```sh
  salsa target add win1 --kind rdp … --class lean
  ```

  - **What `lean` saves:** a person's rdp session that opens over passthrough runs its adapter
    alone, with `[cgroups.lean]`'s limits: no `salsa frame` and no `salsa encode`, so the server
    does no pixel work for it; it relays the host's bytes. Its `adapter started` line says
    `class=lean`.
  - **What it costs:** only the opener views the session. A join is refused with `lean_session`,
    unless the target's `--epoch` probe asked its host for an `Epoch` (it makes one in-channel, or
    by an ARC reconnect where it doesn't reset): then a join promotes the session to `full` at an
    `Epoch`, its display processes started, and they stop 10 s after the last joiner left. A
    Video session (the host sends H.264) is promoted only on a server with `[rdp] h264_decoder`,
    which `salsa frame` needs to draw it; elsewhere its joins are refused `lean_session`.
  - **A dropped connection:** the session waits for its opener for the session linger
    (`--session-linger`, 60 s by default), and a resume within the replay bound continues over
    passthrough. Past it, where the target's host makes an `Epoch` (its `--epoch` probe stored
    what it found for the session's profile: in-channel, or by ARC), the replay buffer is dropped, and the resume
    comes back over passthrough at an `Epoch` the session asks the host for, as does a resume
    from a page that lost its picture; elsewhere it is refused with `lean_session`. An opener who
    never comes back ends the session, audited as `session.closed` with reason `linger` (the host
    keeps its own logged-in session, which a new open finds as it was).
  - **An away page** (hidden 60 s): the gateway asks the host to stop drawing (Suppress Output),
    and the host repaints when the page is shown again, over passthrough; in a Video session, at
    an `Epoch` of the session's own, since the page closed its H.264 decoders while away.
  - **A lost picture** (a lost WebGL context, a reclaimed H.264 decoder): where the host makes an
    `Epoch` (in-channel, or by an ARC reconnect on a host that doesn't reset, as every Windows
    Server), the page comes back over passthrough at an `Epoch` the session asks for (a second
    or so; the dev stats' `video.epochs.forced` counts it). Where the target was never probed with
    `--epoch`, or when the host refuses the `Epoch` or doesn't answer (in 10 s, or 30 s for a
    reconnect), the session ends with the reason `display_lost`; opening the target again starts
    a new one on the host's same logon.
  - **Who always gets `full`:** agents' desktops (an agent reads `salsa frame`), and an open from a
    browser that asks for V, such as one without WebGL2, WebAssembly SIMD or WebCodecs: it runs
    `full` from its start, whatever the target's class.
- **`[rdp] h264_decoder`**, in both modes: absent (the default) or `"openh264"`: `salsa
  frame`'s H.264 decoder, which a `full` session of the Video profile needs. Only a build with
  the cargo feature `h264` takes it, and no build Salsa ships has the feature: any other stops
  on ``[rdp] h264_decoder: this build of Salsa has no H.264 decoder of its own (it is built
  without the cargo feature `h264`): remove the key, and an RDP host's AVC reaches a browser over
  passthrough, which decodes it itself``. See "H.264 passthrough and the Video
  profile" under "RDP desktops". `salsa serve` stops on `[rdp] h264_decoder is "ffmpeg"; it must be
  "openh264"`.
- **Profiles, `Epoch`s and the probe's stored readiness.** `salsa rdp probe`
  stores what it found of a target's host, for the address it probed, and prints it last (`stored
  for win1: video allowed, H.264 sent; epoch as text: not probed; epoch as video: no in-channel
  reset`; not with `--json`). A target's **Test connection** in the app stores what a `--profile
  video` probe does, and its page shows the same line. Each probe adds what it asked to what
  earlier probes of the same address found; a probe of another address (the target was edited) starts again, and a session
  ignores what was stored for an address that isn't the target's. A person's session reads it when
  it opens:
  - **its profile:** Video under "H.264 passthrough and the Video profile"'s rule, from what a
    `--profile video` probe stored; Text for a target never probed as Video;
  - **its forced `Epoch`s:** once an `--epoch` probe asked as the session's profile (Text, or
    Video with `--profile video` or `--epoch-profile video`): in-channel where it printed `epoch:
    reset in-channel`, and by an ARC reconnect where it didn't ("Back to passthrough at an
    `Epoch`", under "RDP desktops"). A re-advertise that got no reset, no answer, or ended the
    probe's session counts as no reset: Windows Server 2019, 2022 and 2025, whose session a
    re-advertise corrupts or ends, and Server 2016, which doesn't answer, get ARC reconnects;
    GNOME Remote Desktop resets in-channel as Video only. A target never probed with `--epoch` gets
    none, the default. The dev stats' `video.epochs.mode` says `"off"`, `"in-channel"` or
    `"reconnect"`; with `"off"` `gfx.readvertises` and `gfx.reconnects` stay 0.
  - `lean` sessions have no forced `Epoch`s: they ask for one only when their page needs it (under
    "Session classes and [cgroups]"), where the host was asked for one as the session's profile. A Kerberos target can't be probed
    with `salsa rdp probe` yet (the probe's sandbox can't reach the KDC), so its sessions run Text
    with no forced `Epoch` until its Test connection in the app (whose session reaches the KDC as
    any session does) stores what a Video probe would.
- **Out of memory:** an adapter that outgrows `memory.max` is killed alone, and the server logs
  `adapter killed by the OOM killer` (at warn) with its `session`, `class` and `memory_max` in
  bytes. Its session ends as for any adapter's death: a terminal closes with `adapter_failed`,
  and an agent session ends, its handle answering `session_expired`. Raise the class's
  `memory_max_mib` if your sessions need more.

## WebSocket targets and sandboxes

Some machines are reachable only through an HTTPS front: a sandbox service such as E2B publishes
each port of a sandbox at `https://PORT-ID.e2b.app`, and serves VNC and SSH inside WebSockets
there. Salsa speaks RFB (VNC) or SSH inside a WebSocket, as noVNC does through websockify and
`ssh` does through websocat, so such a machine is a target like any other.

**Adding one.** `--url` takes the place of `--host` and `--port`, for ssh and vnc targets (not
rdp):

```sh
salsa target add e2b-desk --kind vnc --url wss://6080-SANDBOXID.e2b.app/websockify \
  --header e2b-traffic-access-token=e2b-token
printf '%s' "$TOKEN" | salsa secret set e2b-token --target e2b-desk
salsa target add e2b-shell --kind ssh --url wss://8081-SANDBOXID.e2b.app/ \
  --user user --host-key SHA256:… --header e2b-traffic-access-token=e2b-token
```

- **`--url`** is `wss://HOST[:PORT]/PATH[?QUERY]` (port 443 by default; `ws://` is refused). The
  dialer dials HOST and PORT with its usual checks (below, "What Salsa won't connect to").
- **`--header NAME=SECRET_REF`** (at most 8) adds a header to the WebSocket upgrade; its value is
  the vault secret SECRET_REF bound to the target (`salsa secret set SECRET_REF --target TARGET`),
  read at each session's open. A ref that isn't bound fails the open `auth_failed`, and the server
  logs `target header secret unavailable`. `Host`, `Origin`, `Connection`, `Upgrade`,
  `Content-Length`, `Transfer-Encoding` and `Sec-WebSocket-*` can't be set. A value never reaches
  a log, the audit or a recording.
- **Trust:** `--cert-sha256 HEX` pins the WebSocket server's certificate (its SHA-256); without
  it, the server's certificate must chain to a public CA (the web PKI, compiled into the adapter)
  and name HOST. A certificate that doesn't verify fails the open: `certificate_mismatch` in the
  page, `host_key_mismatch` for an agent.
- **The upgrade** offers the subprotocol `binary` and sends no `Origin` and no cookie. A 401 or
  403 answer is `auth_failed` (a wrong token); any other answer fails the open as an unreachable
  target: `target_unreachable` in the page, `target_unavailable` for an agent.
- **E2B's two recipes:** a desktop runs websockify on port 6080 in front of x11vnc (noVNC's
  `novnc_proxy`), reached at `wss://6080-ID.e2b.app/websockify`; SSH runs `websocat -b
  --exit-on-eof ws-l:0.0.0.0:8081 tcp:127.0.0.1:22` in the sandbox, reached at
  `wss://8081-ID.e2b.app/`. A sandbox created with `allowPublicTraffic: false` wants the header
  `e2b-traffic-access-token` with the token its SDK returned. An ssh sandbox's sshd must trust
  Salsa's user CA (`salsa ca show`) for the principal `NAME/USER`, as any ssh target's.

People open such a target from the page like any other: its desktop or terminal, watched, taken
over and recorded as usual. In `--dev`, `[[target]]` takes `url`, `headers` (a table of header
name = vault secret ref) and `cert_sha256` the same way.

**Agents' sandbox targets.** An agent that makes its own sandbox opens it through Salsa:
- **Registered over REST:** `POST /api/v1/targets` with `name` (`sbx-…`), `kind` (`ssh` or
  `vnc`), `url` (`wss://…` or `tcp://HOST:PORT`), an ssh sandbox's `user` and `host_key_sha256`,
  optional `cert_sha256`, `headers` (the values themselves, such as E2B's token), a vnc
  sandbox's `password`, and `ttl_ms` (default an hour). The answer gives an ssh sandbox's
  `principal` and `user_ca`, what its sshd must accept. `DELETE /api/v1/targets/NAME` removes it.
- **Registered from a shell:** `salsa sandbox add` and `salsa sandbox remove` do the same as an
  agent file's principal (found as `salsa exec` finds it; the server's URL is `--server-url`,
  since `--url` is the sandbox's). Values never go on the command line: each `--header` names a
  header, and its value is a line of stdin, in the flags' order, then one line for `--password`.
  Exactly that many lines, each 1–1,024 bytes of printable ASCII, or it exits 2 and registers
  nothing; with neither flag, stdin isn't read. It prints `registered NAME: KIND at URL until
  TIME` (`replaced` for your own name again), and an ssh sandbox's `principal:` and `user CA:`
  lines; `--json` prints the API's answer. No value read from stdin is printed or logged.

  ```sh
  printf '%s\n' "$TOKEN" | salsa sandbox add sbx-desk --kind vnc \
    --url wss://6080-SANDBOXID.e2b.app/websockify --header e2b-traffic-access-token
  salsa sandbox add sbx-shell --kind ssh --url wss://8081-SANDBOXID.e2b.app/ --user user \
    --host-key-sha256 SHA256:… --ttl-ms 7200000
  salsa sandbox remove sbx-desk
  ```
- **Opened for one session:** MCP's `session_open` with `ephemeral` in place of `target`
  (`kind`, `url`, and the same optional fields but `headers` and `password`, which never pass
  through MCP): the sandbox is registered for that session and goes when it ends.
- **Who:** `--dev`'s agent and service principals, both ways. A hosted MCP client whose grant
  names no targets only with `ephemeral`, since it doesn't reach `/api/v1`: it can open a sandbox
  with public traffic and no VNC password, but not a private one. A connector token, or a hosted
  client whose grant names targets, can't. Each principal holds at most 16 at once.
- **The owner alone** uses one: no other principal's agent or page lists, opens or removes it
  (in `--dev` the agent and the app's user are both `dev`, so the app lists them). A hosted app's
  sessions on its own sandbox are in its user's Inbox like its others, watched and taken
  over there, terminal jobs included. An admin's `salsa target list` shows every sandbox target,
  with SOURCE `agent`; `--json` adds its `owner` and `expires_at`.
- **The end of one:** at its TTL, at its owner's removal, at the end of the session it was opened
  for, or when the server restarts: a sandbox target is a row in `salsa.db`, and the server removes
  every one before it serves, audited `restart`, since the values below were in its memory alone.
  Then its owner's agent sessions on it end. A session's end removes only the target it registered:
  a target registered again under that name since stays.
- **Held values:** its header values and password stay in the server's memory only, never in
  `salsa.db`, the vault, a log, the audit or a recording, and are forgotten when it goes. A sandbox
  target gets no vault secrets: a secret bound to an `sbx-` name never reaches it.
- **An admin** may `salsa target remove` one too. As for any target, its sessions stay open until
  closed, and their calls are refused (`policy_denied`: the target isn't in the inventory any
  more); one that is suspended ends at its next call. The server forgets the held values within a
  second (it logs `held values forgotten`).

**`[sandboxes]`** says where sandboxes may be, in both modes. Without it (or with both lists
empty), agents can register none (`target_denied`):

```toml
[sandboxes]
domains = ["*.e2b.app"]     # names a sandbox's host may have; at most 64
cidrs = ["192.0.2.0/24"]    # addresses a sandbox may be at; at most 64
max_ttl_s = 86400           # the longest TTL an agent may ask: 60–604800, this by default
```

A domain is a lowercase name, optionally starting `*.` (which matches `a.e2b.app` and
`a.b.e2b.app`, not `e2b.app`); a CIDR has its host bits zero. A bad entry stops `salsa serve`.
The dialer resolves a sandbox's host at each session's open (and resume), pins what it found, and
connects only if every address passes: in a listed CIDR, or a public address of a listed
domain's name. A listed name at a private address (10/8, 172.16/12, 192.168/16, 100.64/10,
loopback, fc00::/7) is denied `private`; anything else `unlisted`. Registration already refuses
an address literal, or (with no CIDRs) a name, that can't pass.

## Proxmox consoles

A Proxmox VE guest's console is a target too: a VM's screen opens as a desktop, and a container's
console as a terminal, as the Console in Proxmox's own interface shows them. Salsa reaches the
node's API (port 8006), never the guest: it needs no VNC server, no sshd and no network in the
guest, and shows a VM from its firmware's first screen.

**Adding one.** The target's `--url` is the guest's `vncwebsocket` in the Proxmox API, and its
`Authorization` header's secret is an API token:

```sh
salsa target add pve-web --kind vnc \
  --url wss://pve.example:8006/api2/json/nodes/NODE/qemu/100/vncwebsocket \
  --header Authorization=pve-token --cert-sha256 HEX --role ops
salsa target add pve-ct --kind ssh \
  --url wss://pve.example:8006/api2/json/nodes/NODE/lxc/101/vncwebsocket \
  --header Authorization=pve-token --cert-sha256 HEX --role ops
printf 'PVEAPIToken=%s=%s' 'salsa@pve!console' "$TOKEN_SECRET" |
  salsa secret set pve-token --target pve-web --target pve-ct
```

- **The URL** names the node (NODE, as Proxmox lists it), the guest's kind (`qemu` for a VM, `lxc`
  for a container) and its ID, with no query. Any other `wss://` URL is a WebSocket target as
  above, not a console; one elsewhere under `/api2/json/nodes/` (a trailing `/`, an ID that
  isn't a number, a query) is refused, with the shape a console's URL has.
- **`--kind vnc`** is a VM's screen: a desktop, for people and for agents. A container's console
  isn't one: Proxmox serves a container's screen over VNC with a sign-in Salsa doesn't speak, so
  `salsa target add` refuses it and says to make it an ssh target.
- **`--kind ssh`** is a terminal: a container's console (what `pct console` shows, a login
  prompt as a rule), or a VM's serial port (`qemu`; a VM without one says `unable to find a serial
  interface` in the terminal, and the session ends). There is no SSH in it, so the target takes no
  `--user`, host key, password secret, `--max-sessions`, `--sudo-path` or `--files`, its sessions
  move no files, and agents open no session on it (`invalid_request`): an agent's shell jobs need
  the guest's own sshd, as an ssh target. `salsa target list` shows it with no user and no
  principal.
- **The token** is a Proxmox API token (Datacenter → Permissions → API Tokens). It needs
  `VM.Console` on the guest (`/vms/ID`); with `VM.Audit` too, Salsa says that a guest isn't running
  before it asks for its console. The vault secret holds the header's whole value,
  `PVEAPIToken=USER@REALM!TOKENID=SECRET`. On the node, for one that can do nothing else:

  ```sh
  pveum user add salsa@pve
  pveum role add SalsaConsole --privs "VM.Console VM.Audit"
  pveum acl modify /vms/100 --users salsa@pve --roles SalsaConsole
  pveum user token add salsa@pve console --privsep 0   # prints the secret once
  ```
- **Trust:** a node's own certificate is signed by its cluster's CA, not a public one: pin it with
  `--cert-sha256` (`openssl x509 -in /etc/pve/local/pve-ssl.pem -outform der | sha256sum` on the
  node). A node with a public certificate (ACME) needs no pin.
- **At each open** Salsa's dialer connects to the node, under its usual checks (below), for the
  guest's status, then a console ticket (`vncproxy` for a VM's screen, `termproxy` for a
  terminal), then the WebSocket with that ticket. A ticket opens one connection, within seconds;
  it and the token never reach the page, a log, the audit or a recording. The server logs
  `proxmox ticket` (the host, node, guest and which proxy), or `proxmox refused` with why.
- **When it doesn't open,** the page says why: the guest isn't running; Proxmox refused the token
  (wrong, expired, or without `VM.Console` on the guest); or Proxmox didn't open the console for
  another reason (no such guest on that node, as a rule: the server's log has Proxmox's own
  words, and an agent's error carries them). Without `VM.Audit` Proxmox gives a stopped VM a
  ticket and then only ends its console, which Salsa reports as the last of these. The
  connection's **Test connection** says the same.
- **A console is the guest's own:** one left logged in is still logged in for the next person
  who opens it, as in Proxmox's interface. Log out before you close it.
- **In the app** (Connections → **Add a connection**): kind VNC or SSH, **Connect over**
  WebSocket, the URL, an upgrade header `Authorization` with its value secret, and the
  certificate pin; for a terminal, **Trust the host by** is **Nothing: a Proxmox console**,
  which takes the SSH account's fields away (Save refuses it at the URL when that isn't a
  console's). In `--dev`, `[[target]]` takes the same `url`, `headers` and `cert_sha256`.

Checked against Proxmox VE 8.4, with a token of `root@pam`, one of a user with `VM.Console` alone,
and a privilege-separated one.

## What Salsa won't connect to

The dialer checks each target's addresses before it connects, and refuses:

- **Salsa's own port** on loopback, on its listen address, and, when Salsa listens on `0.0.0.0`
  or `::`, on every address of the host's interfaces (read at each new session, so an address
  the host gains later counts). A target can't loop back into Salsa itself;
- **cloud metadata services** (169.254.169.254 and the like), **link-local** addresses
  (169.254.0.0/16, fe80::/10), **multicast** and broadcast, and **unspecified** addresses
  (0.0.0.0/8, `::`);
- **loopback** (`127.0.0.0/8`, `::1`), unless `[dialer] allow_loopback = true`.

An agent's sandbox target (above) must also pass `[sandboxes]`, after those rules: an address in
a listed CIDR, or a public address of a name a listed domain matches. A listed name at a private
address is refused (`private`), and any other address too (`unlisted`); one refused address
refuses the target. A sandbox target past its TTL is refused. Other targets keep the rules above
alone.

A refused target's session says `Salsa won’t connect to this target’s address.` (to an admin, which
addresses, and to change the address under Connections or the server's configuration), and the
server logs `dial denied` with the address and the rule.

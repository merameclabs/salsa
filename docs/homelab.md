# Salsa in a homelab

For someone who runs Salsa at home or in a small lab: one machine, one host name, a handful of
computers behind it. It says what each of your computers becomes in Salsa, what a home network
changes about the setup, and what running everything on one name costs in isolation.

[Running Salsa](guides/operator.md) installs it (the container, the release binary, or a build from
source) and takes it [from the quick start to your other
computers](guides/operator.md#from-the-quick-start-to-your-other-computers). This page starts where
that one stops.

## What your computers become

| You have | Add it as | It needs | More |
|---|---|---|---|
| A Linux server, a Raspberry Pi, a VM with sshd | An SSH target | Its sshd trusts Salsa's CA | [Targets and certificates](#targets-and-certificates) |
| Windows Pro or Server | An RDP target | Remote Desktop on, port 3389 reachable from Salsa | [RDP desktops](desktops.md#rdp-desktops) |
| Windows Home, or a computer Salsa can't reach | A Salsa client target | The Salsa client, which dials out to Salsa | [A Windows computer](guides/admin.md#a-windows-computer) |
| A Linux desktop | A VNC or an RDP target, or a Salsa client target | A VNC server, xrdp or GNOME Remote Desktop | [A Linux desktop](guides/admin.md#a-linux-desktop), [Desktops](desktops.md) |
| A Mac | A VNC target | Screen Sharing on | [VNC desktops](desktops.md#vnc-desktops) |
| A Proxmox VE guest | Its console: a VNC target (a VM's screen) or a terminal (a container) | An API token | [Proxmox consoles](#proxmox-consoles) |

People open them in the browser, and agents work on them through the same server, under a policy
you write ([Directing agents](guides/agents.md)).

## Setting it up

The `salsa` binary is all there is: it carries its web client. The steps are shown with `salsa
serve`'s flags; the container takes the same settings from its environment (`SALSA_PUBLIC_URL`,
`SALSA_ACME`, `SALSA_WEBTRANSPORT`) and a mounted config.

1. **A name for the machine,** such as `salsa.home.example`, in your router's DNS or each client's
   `/etc/hosts`. The public URL must name a host, not an IP address: passkeys are bound to the
   name. Give Salsa a name of its own, shared with no other service
   ([why](#what-it-gives-up)).
2. **A certificate for that name.** One of:

   - **Let's Encrypt's,** when the name is in public DNS and its port 443 reaches Salsa. Salsa
     gets it and renews it while it serves, and port 80 needn't be open:

     ```sh
     salsa serve --listen 0.0.0.0:443 --public-url https://salsa.example.com \
       --acme letsencrypt --acme-email you@example.com
     ```

   - **One Salsa makes,** for a name no public authority sees:

     ```sh
     salsa cert salsa.home.example --out /etc/salsa
     ```

     It writes `cert.pem` and `key.pem` for `[tls]`, and `ca.pem`, which each phone and computer
     that opens Salsa must trust once ([how, on each
     system](guides/operator.md#from-the-quick-start-to-your-other-computers)).
   - **Your own CA's,** or one another ACME client renews, in the config file:

     ```toml
     [tls]
     cert_file = "salsa.crt"   # PEM: the certificate first, then any intermediates
     key_file = "salsa.key"    # PEM: its private key, mode 0600
     ```

     Relative paths are relative to the config file. Salsa refuses to start if the key file is
     readable by group or others, if the key isn't the certificate's, or if the certificate
     doesn't cover `--public-url`'s host.

   `--acme` and `[tls]` together are refused. With neither, Salsa serves a self-signed
   certificate for `localhost`, which browsers on other machines won't trust and passkeys don't
   work with; it warns `serving beyond loopback with the self-signed certificate`.
3. **Serve on the network:**

   ```sh
   salsa serve --listen 0.0.0.0:8443 --public-url https://salsa.home.example:8443 --config salsa.toml
   ```

   Without `--listen`, Salsa listens on `127.0.0.1:8443` alone. Browsers must use the public URL:
   a request that names the machine's address instead is answered 421, with where Salsa answers.
   Behind a port forward, the public URL names the outside port: `--listen 0.0.0.0:8443
   --public-url https://NAME`, with 443 forwarded to 8443. Forward UDP too
   ([WebTransport](#webtransport)).
4. **The first admin.** While nobody holds an admin role, `salsa serve` prints a first-run link
   on stderr. Open it and make a passkey: that account is the admin
   ([First run](guides/admin.md#first-run)). There is nothing else to set up for sign-in: people
   you invite sign in with passkeys too ([People and roles](guides/admin.md#people-and-roles)).
   If you run an OIDC identity provider, register Salsa as a client whose redirect URI is
   `https://salsa.home.example:8443/auth/oidc/callback` and name it in `[oidc]` (`issuer`,
   `client_id`, `client_secret_file`, and `ca_file` when the provider's certificate is from your
   own CA). Its ID token must say `email_verified: true`.
5. **Targets and people.** Admins add targets in the app, under Connections
   ([Connections](guides/admin.md#connections)), or on the server:

   ```sh
   salsa target add pi --host pi.home.example --port 22 --user alice \
     --host-key SHA256:… --role home
   salsa user grant alice@example.com home
   ```

   `salsa user grant EMAIL ROLE` lets whoever signs in with that verified email use the targets
   of that role, and `salsa user revoke EMAIL ROLE` takes it away at their next request.
6. **Targets on Salsa's own machine.** Salsa refuses to connect to loopback addresses
   (`127.0.0.1`, `::1`) unless the config says

   ```toml
   [dialer]
   allow_loopback = true
   ```

   That opens every service on the machine's loopback interface to anyone who may add a target.
   Prefer the machine's LAN address for such targets.
7. **Agents.** A script or a coding agent on another machine uses Salsa as a service principal,
   with a key of its own and the targets of its roles. On the agent's machine:

   ```sh
   salsa principal keygen ci.pem >ci.jwk     # a P-256 key (mode 0600); prints its public half
   ```

   On Salsa's:

   ```sh
   salsa principal add ci --jwk ci.jwk --role home
   salsa principal check ci --target pi      # what it still needs to work there
   ```

   The agent's machine then needs an agent file, whose `url` is the public URL:

   ```json
   {"url": "https://salsa.home.example:8443", "principal": "ci", "key_file": "ci.pem", "ca_file": "ca.pem"}
   ```

   `key_file` and `ca_file` are relative to the agent file; `ca_file` holds the certificates to
   trust (`salsa cert`'s `ca.pem`, or your CA's), or is null for a publicly trusted one. `salsa
   exec`, `salsa job`, `salsa fs` and `salsa mcp` take the file with `--agent-file`, or from
   `$SALSA_AGENT_FILE`. An admin can do the same in the app: Agents, then **Add a service
   principal**. [Directing agents](guides/agents.md) goes on from here.
8. **A firewall** that admits only Salsa's port from the network, TCP and UDP.

## WebTransport

The page reaches Salsa over **WebTransport** (HTTP/3, on QUIC) where it can, and over **WSS** (a
WebSocket, on TCP) otherwise. Over WebTransport a desktop's picture travels on a stream of its
own, so a lost packet of video doesn't hold up the pointer or the keys. A session's **Details**
shows which it got.

- **The port is UDP, the same number as HTTPS.** `salsa serve --listen 0.0.0.0:8443` listens on
  TCP 8443 and on UDP 8443. Open and forward UDP wherever you open and forward TCP.
- **There is no certificate to configure.** QUIC serves a short-lived certificate Salsa makes for
  itself in memory, and the page pins it by a hash it gets over HTTPS. `[tls]` isn't used for it.
- **How the page chooses.** It starts WebTransport first, and WSS a quarter of a second later if
  WebTransport hasn't connected; the first to connect carries the session. A browser where
  WebTransport lost remembers that for an hour and uses WSS at once meanwhile.
- **Safari, and every browser on an iPhone or iPad,** uses WSS alone.
- **Behind a front end that passes only TCP** (most reverse proxies and tunnels), run `salsa serve
  --webtransport off`: Salsa binds no UDP socket, and the page uses WSS at once. A proxy must
  pass TLS through to Salsa whole ([Behind a proxy](guides/operator.md#behind-a-proxy-you-already-run)).
- **If the UDP port is taken** when Salsa starts, it serves without WebTransport and warns
  `WebTransport is off: UDP ADDR can't be bound`.
- **To diagnose,** `https://HOST:PORT/app/?transport=webtransport` makes the app use WebTransport
  or fail, and `?transport=wss` keeps it on WSS. With the first, a session that can't open tells
  you UDP isn't getting through.

## Targets and certificates

Salsa keeps no key for an SSH target. Every session logs in with a certificate made for it, signed
by Salsa's SSH user CA:

- for one principal, `TARGET/USER`: the target's name in Salsa and its SSH user, so a certificate
  for one host is refused on another;
- with the key ID `user:ID/s:SESSION` (a person's session) or `agent:ID/s:SESSION` (an agent's),
  which the host's sshd logs, so a login on the host names who opened it;
- with no port, agent or X11 forwarding;
- valid for at most an hour. `[ssh] cert_ttl_s` shortens it (6 to 3600 seconds, 3600 by default).

**On each host,** once:

1. Trust Salsa's user CA. `salsa ca show` prints it (on Salsa's machine, as the user that runs
   `salsa serve`, or with `--state-dir`), and so does an SSH target's form in the app. Put that
   line in a file and name it in `sshd_config`:

   ```
   TrustedUserCAKeys /etc/ssh/salsa_user_ca.pub
   AuthorizedPrincipalsFile /etc/ssh/principals/%u
   ```

2. List the principals that may log in as each account. `salsa target list` shows each target's
   principal: put it on a line of that account's file, such as `/etc/ssh/principals/alice`
   holding `pi/alice`. A certificate whose principal isn't listed is refused, and sshd logs
   `Certificate does not contain an authorized principal`.
3. Reload sshd, for the two `sshd_config` lines. The principals files are read at each login.

**Host trust.** Salsa never trusts a host key on first use. Each target trusts either:

- **a pin,** `--host-key SHA256:…`, as `ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub` prints
  it on the host. In the app, the target form's **Fetch the key from the host** shows the key the
  host presents to Salsa, and **Pin this key** takes it: compare it with `ssh-keygen -lf` on the
  host's own console first. A changed host key blocks the target (`host_key_mismatch`) until you
  update the pin (`salsa target add … --replace`, or the form);
- **a host CA,** `--host-ca FILE`, the CA's public key. The host must present a host certificate
  that CA signed, whose principals include the target's `--host` exactly as you gave it. When you
  rebuild the host, sign its new key and Salsa needs no change.

**The CA's key** is `keys/ssh-user-ca` in the state directory (mode 0600), beside its public half
`ssh-user-ca.pub`. Back it up with the state directory. Whoever has it can log in to every host
that trusts it, as every listed principal; losing it means trusting a new CA on every host.

## Passwords, one-time codes and sudo

Certificates are the default. Some accounts also need a password, a one-time code or a sudo
password.

**The vault** holds passwords. `salsa secret` manages it on Salsa's machine, and **Set a password** in
a target's form does the same in the app. A value is read from stdin and never printed:

```sh
salsa secret set pi-pass --target pi                 # typed with echo off
printf '%s\n' "$PASS" | salsa secret set pi-pass --target pi --replace
salsa secret list                                    # names, targets, when; no values
salsa secret remove pi-pass
```

- A secret is **bound** to the targets it may be sent to (`--target`, repeatable): a session gets
  only the secrets of its own target. Removing a target unbinds its secrets, and deletes one
  bound to it alone.
- Values are 8 to 1024 bytes of UTF-8 with no line break. One bound only to VNC and RDP targets
  that exist already may be as short as 1 byte, for a desktop account's short password: add the
  target first, then its secret.
- The vault is `keys/vault/` in the state directory, one file per secret, mode 0600. The files
  are not encrypted: back up `keys/` with the state directory and keep it private. Salsa refuses
  to start while a vault file is readable by others.

**A target's password.** `salsa target add pi … --password-ref pi-pass` names the secret that holds
the account's password. An SSH session offers the certificate first, then the password when the
host asks for one. A `--password-ref` with no secret bound to the target fails with `auth_failed`
before Salsa connects.

**Hosts that ask for a code.** A host that asks questions while a session logs in, such as a
one-time code after the certificate (`AuthenticationMethods publickey,keyboard-interactive`), shows
them in a dialog in the browser. The answers go to the host and are never logged. A prompt waits
60 seconds (`[ssh] prompt_timeout_s`, 5 to 600), then the session fails with `auth_timeout`.
**Agents can't answer prompts:** give an agent an account that logs in with the certificate alone,
or with a vaulted password.

**Sudo.** `salsa exec --sudo` runs a command as root through the target's sudo, with `sudo -n`,
which suits scoped NOPASSWD rules. Where sudo needs a password, put it in the vault, bound to the
target, and name it:

```sh
printf '%s\n' "$SUDO_PASS" | salsa secret set pi-sudo --target pi
salsa exec --sudo --sudo-secret-ref pi-sudo pi -- systemctl restart nginx
```

The secret is masked in the job's output.

## Proxmox consoles

A Proxmox VE guest's console is a target: a VM's screen opens as a desktop, and a container's
console as a terminal, as the Console in Proxmox's own interface shows them. Salsa reaches the
node's API (port 8006), never the guest: the guest needs no VNC server, no sshd and no network,
and a VM shows from its firmware's first screen.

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

- **The URL** names the node (as Proxmox lists it), the guest's kind (`qemu` for a VM, `lxc` for a
  container) and its ID.
- **`--kind vnc`** is a VM's screen, for people and for agents. A container has none Salsa can
  show: make it an ssh target.
- **`--kind ssh`** is a terminal: a container's console, or a VM's serial port. There is no SSH in
  it, so the target takes no `--user`, host key or password, moves no files, and agents open no
  session on it: an agent's shell needs the guest's own sshd, as an ordinary SSH target.
- **The token** is a Proxmox API token. It needs `VM.Console` on the guest; with `VM.Audit` too,
  Salsa can say that a guest isn't running. The secret holds the header's whole value,
  `PVEAPIToken=USER@REALM!TOKENID=SECRET`. On the node, for a token that can do nothing else:

  ```sh
  pveum user add salsa@pve
  pveum role add SalsaConsole --privs "VM.Console VM.Audit"
  pveum acl modify /vms/100 --users salsa@pve --roles SalsaConsole
  pveum user token add salsa@pve console --privsep 0   # prints the secret once
  ```
- **Trust.** A node's own certificate is signed by its cluster's CA, not a public one: pin it with
  `--cert-sha256` (`openssl x509 -in /etc/pve/local/pve-ssl.pem -outform der | sha256sum` on the
  node). A node with a public certificate needs no pin.
- **When it doesn't open,** the page says why: the guest isn't running, Proxmox refused the token,
  or Proxmox didn't open the console for another reason, which the server's log has in Proxmox's
  own words (`proxmox refused`).
- **A console is the guest's own:** one left logged in is still logged in for the next person who
  opens it. Log out before you close it.
- **In the app:** Connections, **Add a connection**, kind VNC or SSH, **Connect over** WebSocket,
  the URL, an upgrade header `Authorization` with its secret, and the certificate pin. For a
  terminal, **Trust the host by** is **Nothing: a Proxmox console**.

Checked against Proxmox VE 8.4.

## What Salsa won't connect to

Salsa checks each target's addresses before it connects, and refuses:

- **its own port,** on loopback, on its listen address and, when it listens on `0.0.0.0` or `::`,
  on every address of the machine;
- **cloud metadata services** (169.254.169.254 and the like), **link-local** addresses
  (169.254.0.0/16, fe80::/10), **multicast** and broadcast, and **unspecified** addresses
  (0.0.0.0/8, `::`);
- **loopback** (127.0.0.0/8, `::1`), unless `[dialer] allow_loopback = true`.

Any other address, private or public, is allowed. A refused target's session says `Salsa won’t
connect to this target’s address.`, and the server logs `dial denied` with the address and the
rule. Targets that agents register for themselves pass a stricter list ([WebSocket targets and
sandboxes](server-reference.md#websocket-targets-and-sandboxes)).

## Passkeys

People sign in with passkeys, with or without an identity provider beside them
([Passkeys](guides/user.md#passkeys)). What a home server changes:

- **They are bound to the host name** of `--public-url`. Change the name and every passkey stops
  working. `salsa user link EMAIL --public-url URL`, on Salsa's machine, then prints a link that
  adds a new passkey to that account and signs its person in: once, within a day. With no email
  it is the first admin's.
- **They need a certificate the browser trusts.** WebAuthn doesn't work on a page with a
  certificate warning.
- **A local account keeps one.** An account made by the first-run link or an invitation has no
  identity provider, so Salsa refuses to remove its last passkey. A lost device is the case for
  `salsa user link`.
- **Adding one** is allowed within 10 minutes of signing in; later, sign in again first.
- **A passkey sign-in doesn't ask the identity provider,** so disabling someone there doesn't stop
  it. Turn them off in the app's Users, or run `salsa user revoke EMAIL ROLE`.

## The web application

Salsa serves its web application at `/app/`, and the server's root sends the browser there. Every
address in it is a link that can be shared or bookmarked (`/app/targets/pi` opens that target),
and a page that needs a sign-in comes back to itself afterwards. [Using Salsa](guides/user.md) is
the guide for the people who use it, and [Administering Salsa](guides/admin.md) for its admins.

The app calls the same documented API that agents and embedding sites use (`api/openapi.json`),
with the browser's sign-in session in place of an agent's token.

## Single-domain mode

A home install serves everything from one origin, such as `https://salsa.home.example:8443`:

- the web application and its sessions (`/app/`, `/swp`);
- the API (`/api/…`), recordings and their player included;
- signing in, with a passkey (`/auth/passkey/…`) or through an identity provider
  (`/auth/oidc/…`).

One origin is simple to run, and it is the only way Salsa serves today. Separate sites for the
viewer and for sign-in and administration are designed and not built ([the security
design](design/security.md#13-designed-not-built)); the next section says what one origin costs.

## What it gives up

- **Injected script would act as you.** If script ever ran in the page (a bug in the client or a
  dependency), it would share the origin with sign-in and the API, and could do whatever you can.
- **Cookies follow the host name, not the port.** The session cookie, `__Host-salsa_session`, is
  scoped to the host name alone, so any other HTTPS service on the same name, on any port, is
  sent Salsa's cookies. Give Salsa a host name of its own.
- **Recordings play on the same origin.** The player decodes recorded output in the page, as a
  live session does, so a flaw in the terminal emulator or a codec would be exposed to what a
  recorded program or host chose to send.

What still holds:

- a Content-Security-Policy and Trusted Types, which keep injected script out of the page;
- `Sec-Fetch-Site` and `Origin` checks, which refuse cross-site requests to the API and sign-in;
- `SameSite=Strict` on the session cookie;
- `frame-ancestors 'none'`: no other site can frame Salsa, except the embed page for the origins
  you list ([Embedding Salsa in another site](server-reference.md#embedding-salsa-in-another-site));
- one sandboxed process per session, which logs in with a short-lived certificate for one
  principal;
- the destination rules [above](#what-salsa-wont-connect-to).

## Reference

| Page | What it covers |
|---|---|
| [Desktops: VNC and RDP](desktops.md) | Each kind of desktop target: its settings, the host's setup, credentials, keyboard, clipboard and sound |
| [Agents: hosts, policy and limits](agent-reference.md) | Connecting agent hosts, the policy language, confirmations, the kill switch |
| [Recordings and the audit log](recordings.md) | What is recorded, playing and exporting it, checking the audit log |
| [Server reference](server-reference.md) | Embedding, the frame budget, GPU encoding, sandboxes, WebSocket targets |

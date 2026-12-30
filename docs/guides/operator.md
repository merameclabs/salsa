# Running Salsa

From nothing to people using Salsa in the browser: what to install, the first run, targets,
people, and what they see. Each section is short and links [Salsa in a homelab](../homelab.md),
the reference, for the details. [Directing agents](agents.md) covers AI agents. To try Salsa on one
machine first, for yourself alone, the README's [Quick start](../../README.md#quick-start) is three
commands.

Salsa runs three ways. Choose the first unless it can't serve you:

- **[Its container image](#salsa-in-a-container),** `merameclabs/salsa`: the recommended way. One
  `docker run`, or a compose file, with its state in a volume, and an update is a new image on the
  same volume.
- **[The release binary](#the-release-binary)**, when you can't run containers, or want Salsa under
  your own service manager: one file and the GCC runtime library beside it, installed as a systemd service, on a host
  with glibc 2.39 or newer.
- **[A build from source](#build-from-source)**, when you change Salsa, or need a build the release
  doesn't make (for an x86_64 CPU without AVX2): the binary or the image of a commit of yours.

## What you need

- **A Linux host with Docker Engine,** or rootless Podman 5 or later ([With Podman](#with-podman)),
  arm64 (aarch64) or amd64 (x86_64 with AVX2: Intel Haswell, AMD Excavator or newer), and Docker
  Compose 2.23.1 or later to run [several containers as one
  instance](#several-containers-as-one-instance). The release binary needs no Docker, but glibc
  2.39 or newer ([The release binary](#the-release-binary)).
- **One port,** TCP and UDP with the same number (8443 below). HTTPS and WSS use TCP;
  WebTransport is QUIC, on the UDP side. Open both in the firewall
  ([WebTransport](../homelab.md#webtransport)).
- **An OIDC identity provider,** if people are to sign in with it, that says their email is
  verified (Keycloak, Authentik, Dex, Google, Microsoft Entra ID and the like). Without one, people
  sign in with passkeys alone.
- **A DNS name,** to serve others beyond the host's loopback: Salsa gets the certificate for it
  from Let's Encrypt, or takes yours (`[tls]`) ([For
  others](#for-others-a-name-and-a-certificate)).
- **The targets:** SSH hosts, VNC servers and RDP hosts that Salsa's host can reach.

## From the quick start to your other computers

The quick start leaves Salsa on `http://localhost:8443`, which this machine alone reaches: no other
computer can enrol, and a phone can't open it. To open it to them, keeping its people, connections
and recordings, give it a **name** they find this machine by, and a **certificate** for it. An
address won't do for the name: a passkey belongs to one.

1. **Choose the name.** A DNS name of yours that leads to this machine; its name in a private
   network such as a VPN's; or, on a home network, one your router's DNS gives, or `MACHINE.local`
   where this machine announces it (Avahi does). Try it from the other computer: `ping NAME`.
2. **Stop Salsa (Ctrl-C), and run the quick start again with the name:**

   ```sh
   curl -fsSL https://github.com/merameclabs/salsa/releases/latest/download/quick-start.sh |
     SALSA_PUBLIC_URL=https://salsa.home.example:8443 sh
   ```

   It now listens on every address of this machine, over HTTPS alone, with a sign-in. Let port 8443
   in, TCP and UDP, if this machine has a firewall. The certificate is, in this order:
   - **Let's Encrypt's,** with `SALSA_ACME=letsencrypt` beside the URL, when port 443 of the name
     reaches this machine's 8443 from the internet; the URL then has no port ([For
     others](#for-others-a-name-and-a-certificate) has the details).
   - **Yours,** named in `[tls]` of `~/.salsa/salsa.toml`: from your own CA, or a VPN that gives its
     machines certificates.
   - **One it makes for the name,** when there is neither. No browser knows who made it, so each phone
     and computer you browse from is told once, in the next step.
3. **With the certificate it made: trust `~/.salsa/tls/ca.pem`** on each phone and computer you
   open Salsa from. Get the file there by a way you trust (a USB stick, `scp`, AirDrop), not from a
   page the browser warns about. Passkeys work on no page with a certificate warning.
   - Windows: double-click it (named `ca.crt`), Install Certificate, Trusted Root Certification
     Authorities.
   - macOS: open it in Keychain Access, and set it to Always Trust.
   - iPhone and iPad: open it, install the profile in Settings, then turn it on in General, About,
     Certificate Trust Settings.
   - Android: Settings, search for "CA certificate", Install.
   - Linux: Chrome's and Firefox's own settings, Certificates, Authorities, Import.

   It vouches for this one server: the key that signed was thrown away once it had signed this
   server's certificates for the next ten years, so nobody can make another with it. A Salsa client needs none of this: the command the app shows
   has the certificate's pin.
4. **Open the link it prints,** and make a passkey: your passkey was for `localhost`, and doesn't
   work under the new name. The link signs you in to the account you have, once, within a day.
   Others you had invited each need one: `salsa user link EMAIL`, as the quick start prints it.
5. **Enrol the other computer:** the app's connection now has **Make an enrolment code** ([A
   computer with no inbound port](#a-computer-with-no-inbound-port-the-salsa-client)).

Later runs keep to the name, with nothing to say again. The certificate it made is renewed with
nobody doing anything, while Salsa runs or as it starts: one lasts 825 days (Apple's most), and gives
way in its last 30 to the next of those made with it. **Phones, browsers and Salsa clients have
nothing to trust again** for ten years, as the authority stays the same; the quick start prints until
when, and Admin → Operations says so from 14 days before. Then a run of the quick start makes another
authority, to trust once more on each phone and computer you browse from; the Salsa clients follow
by themselves ([When Salsa's certificate is replaced](#when-salsas-certificate-is-replaced)). If this
machine was broken into, make a new one at once: delete `~/.salsa/tls`, run the quick start, and take
the old authority out of each phone and computer, since whoever has its files can pose as this
server, to those that trust it, for those ten years. To go back,
`SALSA_PUBLIC_URL=http://localhost:8443` in front of `sh` serves this machine alone again, and your
first passkey works there. Before you give anyone else an admin role, take `allow_loopback = true`
out of `~/.salsa/salsa.toml`: with it, whoever adds connections reaches every service on this
machine's own `127.0.0.1`.

**With the container,** `docker rm -f salsa` (the volume keeps everything), run it again as [For
others](#for-others-a-name-and-a-certificate) says, and make yourself the link:

```sh
docker exec salsa salsa user link
```

It is for the first admin, and `docker exec salsa salsa user link EMAIL` for anyone else. Where
Let's Encrypt can't reach you, `salsa cert NAME --out DIR` makes `[tls]`'s `cert.pem` and `key.pem`
and the `ca.pem` to trust, as the quick start's, with those that follow in `next/`: keep the directory
whole, and Salsa goes on to each in its time. It only reads them, so the directory may be read-only:

```sh
sudo install -d -o 10001 -g 10001 -m 0755 /etc/salsa
docker run --rm -v /etc/salsa:/out merameclabs/salsa cert salsa.home.example --out /out
```

### Keeping it running

The quick start's Salsa ends with its terminal: closing the window or logging out stops it. Agents'
runs aren't lost by that, but nothing happens until it runs again. To keep it running, make it a
service of yours, on a machine with systemd:

```sh
curl -fsSL https://github.com/merameclabs/salsa/releases/latest/download/quick-start.sh |
  SALSA_SERVICE=on sh
```

(Stop a Salsa that runs in a terminal first, with Ctrl-C.) It prints the same steps, and ends; Salsa
runs on, as your user, from the same `~/.salsa`, and starts again if it fails. It needs no root.

**When you log out, it stops, and it starts when you next log in,** unless your user *lingers*:
systemd then runs your services from the machine's start, with nobody logged in. That is a setting
of the machine's, for all your user's services, so the quick start only tells you the command. (Any
login of yours counts, the `ssh -L` from another computer and Salsa's own sessions on this machine
too: while a run works or waits here as you, Salsa stays up.)

```sh
sudo loginctl enable-linger "$USER"     # disable-linger takes it back
```

- **Update, or start it after a stop:** run the quick start again, as before. It downloads first, then
  stops Salsa for the second or so it takes to put the new one in place. A run that fails leaves it
  running as it was. (In a terminal, stop it first with Ctrl-C.)
- **Go back,** when the newer one misbehaves: the quick start again, with `SALSA_BACK=on` before `sh`.
  It puts back the program that the last update replaced, which it kept in `~/.salsa/before`, on
  everything as it is now; run so again, it returns to the newer. If that isn't enough, [Going
  back](#going-back) has the store as it was too.
- **Stop, start, look:** `systemctl --user stop salsa-quick-start` (`start`, `status`). A stopped
  one starts again with your next login, or the machine if you linger; `systemctl --user disable
  salsa-quick-start` prevents that.
- **The log:** `tail -F ~/.salsa/salsa.log`, and `salsa.log.1` for the one before: the start
  before's, or, once the log reaches 10 MB, what it held until then. The two never take much more
  than 20 MB.
- **A name, or localhost again:** `SALSA_PUBLIC_URL` as above, with nothing to stop first.
- **A changed `salsa.toml`:** `systemctl --user reload salsa-quick-start`, which ends nobody's
  terminal ([The release binary](#the-release-binary) says what else it does).
- **The certificate it made for a name** is renewed by itself, under the authority your phones and
  computers trust already, for ten years.
- **Back to a terminal:** `SALSA_SERVICE=off` in place of `on` takes the service away, and runs Salsa
  until Ctrl-C.
- **Remove it all:** `systemctl --user stop salsa-quick-start`, `systemctl --user disable
  salsa-quick-start`, then `rm -rf ~/.salsa`, which deletes your connections and recordings too.

**What a stop and a start do to agents' runs:** a run at work goes on from its last saved step, on a
new session: the model is told that the call it was in may or may not have finished, and looks
again. A run that waits keeps its wait and its deadline, and wakes when it would have; if that time
passed while Salsa was down, it looks at once. People's open sessions end, and are opened again.
Enrolled computers link again within a minute.

## Salsa in a container

One container serves Salsa, with its state in a volume. The image is `merameclabs/salsa`, on Docker
Hub, for arm64 and amd64 under one name: `docker run` takes the host's.

The image holds the `salsa` binary and the libraries it links, and nothing else: no shell and no
package manager. It runs as the user `salsa` (uid and gid 10001), never root, and keeps its state
in `/var/lib/salsa`, a volume. Port 8443 is TCP (HTTP) and UDP (WebTransport).
`/etc/salsa/salsa.toml` is a config with no table in it, which you can replace with your own. An
image you build from a checkout carries the same name ([Build from source](#build-from-source)),
so every command below runs it as it is under Docker ([Podman](#with-podman) needs it tagged first).

**Its tags.** `latest` is the newest release, and the commands below run it. A version,
`merameclabs/salsa:0.2.0-dev.N`, is one release and only ever that one: name it in place of
`merameclabs/salsa` to choose when you update. `sha-COMMIT` (its first 12 characters) is the image
of that commit. `docker exec salsa salsa version` says which version and commit run, and the
image's labels (`org.opencontainers.image.version` and `.revision`) say so without starting it.
Each release's [release binary](#the-release-binary) is from the same commit.

**The amd64 image needs AVX2** (Intel Haswell, AMD Excavator or newer): on an older CPU it can stop
with an illegal instruction. Build one for that CPU from source.

It was walked on Docker Engine on Linux (Ubuntu 24.04, arm64 and amd64:
[the walk](../reports/containers.md); Debian 13, arm64), and under rootless Podman 5 and 6 on Fedora 44 and 45
(arm64: [With Podman](#with-podman)). Docker Desktop on a Mac hasn't been tried yet.

### For yourself, on the Docker host

```sh
docker run --rm merameclabs/salsa seccomp-profile > salsa-seccomp.json
docker run -d --name salsa --restart unless-stopped \
  --read-only --cap-drop ALL --security-opt no-new-privileges \
  --security-opt seccomp=salsa-seccomp.json \
  -p 127.0.0.1:8443:8443 -p 127.0.0.1:8443:8443/udp \
  -v salsa:/var/lib/salsa merameclabs/salsa
timeout 10 docker logs -f salsa 2>&1 | grep -m 1 'first run: open'
```

The first line writes the image's seccomp profile to `salsa-seccomp.json`, and `--security-opt`
gives it to the container: Docker's default profile with one call added, so that Salsa's sandbox
keeps all its walls in the container ([The full sandbox](#the-full-sandbox)). Docker reads the
file when it makes the container, so a restart doesn't need it again. Without that option the
container runs all the same, under Docker's default profile, with one wall less.

The line above it hardens the container as operators do, and as Kubernetes' restricted Pod
Security Standard asks: Salsa needs none of what it takes away ([The full
sandbox](#the-full-sandbox)).

- `--read-only`: the image's files can't be changed. Salsa writes only its volume, and needs no
  `--tmpfs`.
- `--cap-drop ALL`: no capability, even to a program that would gain one.
- `--security-opt no-new-privileges`: no process in the container gains a privilege by running a
  program (a setuid one, or one with file capabilities).

The last line waits for the first-run link, `http://localhost:8443/app/setup#code=…`, and prints
it (Salsa writes it within a second; `timeout` ends the wait after 10 s). Open it in a
browser on the Docker host, type your email and name, and make a passkey: you are the first admin.
Then add a connection (Connections, Add a connection) and open it, as in the README's
[quick start](../../README.md#quick-start), steps 2 to 5, the last two for an agent. From inside the container, the Docker
host is the container's gateway, `172.17.0.1` on Docker's default network. With the browser on
another computer, reach Salsa through SSH and open the link there as it is
(`ssh -N -L 8443:127.0.0.1:8443 DOCKER_HOST`).

Salsa serves plain HTTP here, with no certificate to trust: browsers count `http://localhost` as a
secure context, so passkeys work there. In a container, the listener can't be loopback, or Docker's
published port wouldn't reach it. So the image runs `salsa serve --container`, which serves
`http://localhost` to the Docker host alone: to connections from the container's gateway (where
Docker brings the host's connections to a port published on `127.0.0.1`) and from loopback. A
connection from another address is closed, and the log says so (`a plain HTTP connection from
beyond the container's host refused`). That is what a port published on every address of the host
(`-p 8443:8443`) brings from the network, so publish it on `127.0.0.1` as above. A runtime that
brings every connection through the gateway, wherever it comes from, leaves the `127.0.0.1` in `-p`
the only guard: keep it.

**To use another port,** publish it, and give Salsa the public URL with that port, in its
environment (`-e`):

```sh
docker run -d --name salsa --restart unless-stopped \
  --read-only --cap-drop ALL --security-opt no-new-privileges \
  --security-opt seccomp=salsa-seccomp.json \
  -p 127.0.0.1:9443:8443 -p 127.0.0.1:9443:8443/udp \
  -e SALSA_PUBLIC_URL=http://localhost:9443 \
  -v salsa:/var/lib/salsa merameclabs/salsa
```

**The container is set up from its environment,** and its command stays the image's own (`salsa
serve --container`, on port 8443 in the container, with its state in `/var/lib/salsa` and its
config in `/etc/salsa/salsa.toml`): give nothing after the image's name. `salsa serve` reads these
variables, each where no flag gives its setting (`salsa serve --help` names them):

- `SALSA_PUBLIC_URL`: the URL browsers use (`--public-url`). The image's is
  `http://localhost:8443`.
- `SALSA_WEBTRANSPORT`: `off` for a front that passes only TCP (`--webtransport`).
- `SALSA_INSTANCE_FILE`: the instance's file, for a node of a cluster (`--instance-file`): a path
  to a secret, never the secret itself.

The log says at the start which settings came from there (`settings from the environment:
SALSA_PUBLIC_URL=http://localhost:9443 (--public-url)`), and a wrong value is refused naming its
variable. No variable takes a password or a key: `docker inspect` shows a container's environment
to anyone who may run it, so secrets stay in files (a mounted file, a Docker secret) that the
config names.

### For others: a name and a certificate

A server that other people use takes a DNS name and a certificate for it. Salsa gets its own from
Let's Encrypt and renews it while it serves: give the name, publish the port as 443, and set
`SALSA_ACME`:

```sh
docker run -d --name salsa --restart unless-stopped \
  --read-only --cap-drop ALL --security-opt no-new-privileges \
  --security-opt seccomp=salsa-seccomp.json \
  -p 443:8443 -p 443:8443/udp \
  -e SALSA_PUBLIC_URL=https://salsa.example.com \
  -e SALSA_ACME=letsencrypt -e SALSA_ACME_EMAIL=you@example.com \
  -v salsa:/var/lib/salsa merameclabs/salsa
```

- **The name** is in public DNS, pointing at the Docker host, and the host's port 443 reaches the
  container from the internet: Let's Encrypt checks the name there before it gives the certificate,
  with the `tls-alpn-01` challenge, which Salsa answers on its own port. Port 80 needn't be open.
  A proxy in front must pass TLS through whole ([Behind a proxy](#behind-a-proxy-you-already-run)).
- **`SALSA_ACME`** is `letsencrypt`, `letsencrypt-staging` (Let's Encrypt's staging directory,
  whose certificates browsers don't trust: for trying the setup without its [rate
  limits](https://letsencrypt.org/docs/rate-limits/)), or another ACME directory's https URL.
  For a private ACME server (step-ca, say), mount its CA and name it with
  `SALSA_ACME_CA_FILE=/etc/salsa/acme-ca.pem`. `SALSA_ACME_EMAIL` is optional: the address the
  ACME server writes to about the account. Changing `SALSA_ACME` (from staging to `letsencrypt`,
  once the setup works) orders a certificate from the new directory at the next start.
- **The first certificate** comes within seconds of the start, and the log says so: `ACME: serving
  a new certificate name=salsa.example.com … not_after=… renew_at=…`. Until it comes, Salsa serves
  its self-signed one. Each is renewed once a third of its life is left (about 30 days before a
  Let's Encrypt certificate ends), with no restart: sessions go on, and new connections get the new
  certificate.
- **When it fails,** the log says why, what to change, and when Salsa tries again (after 2
  minutes, doubling up to an hour, or later if the ACME server asks):
  `ACME: the order failed … why=salsa.example.com doesn't reach this Salsa: the ACME server's check
  failed (connection: …) change=point salsa.example.com's DNS at this host, and let its port 443
  reach Salsa's listener …`. A rate limit, a name the server won't issue for, and a directory
  Salsa can't reach each say so. A certificate Salsa has goes on being served until it ends.
- **Its keys,** the ACME account's and the certificate's, are in the volume, in `acme/` (mode
  0600, readable by the container's user alone), and in a [backup](#backing-up). `salsa serve`'s
  `--acme`, `--acme-email` and `--acme-ca-file` are the same settings.
- **Not for a cluster:** a node of [several containers as one
  instance](#several-containers-as-one-instance) refuses `SALSA_ACME` at the start, and serves the
  certificate from files. ACME across nodes would need the certificate and its key kept in the
  store, sealed, for every node to serve; one node at a time ordering it; and the challenge's
  answer in the store too, since the ACME server's check reaches whichever node the front sends
  it to.

**Certificate files instead,** for a certificate from your own CA, or one another ACME client
renews (or `salsa cert`'s: [From the quick
start](#from-the-quick-start-to-your-other-computers)): put the config, the certificate and its key in a directory, the key readable by the
container's user alone:

```sh
sudo install -d -m 0755 /etc/salsa
sudo install -m 0644 salsa.toml salsa.crt /etc/salsa/
sudo install -o 10001 -g 10001 -m 0600 salsa.key /etc/salsa/
```

with, in `salsa.toml`, at least:

```toml
[tls]
cert_file = "salsa.crt"
key_file = "salsa.key"
```

Then publish the port on every address, and give the public URL:

```sh
docker run -d --name salsa --restart unless-stopped \
  --read-only --cap-drop ALL --security-opt no-new-privileges \
  --security-opt seccomp=salsa-seccomp.json \
  -p 8443:8443 -p 8443:8443/udp \
  -e SALSA_PUBLIC_URL=https://salsa.home.example:8443 \
  -v salsa:/var/lib/salsa -v /etc/salsa:/etc/salsa:ro merameclabs/salsa
```

A renewed certificate takes effect at the next restart (`docker restart salsa`), or by itself within
the hour once the one before is in its last 30 days. An `https` public
URL with neither `SALSA_ACME` nor `[tls]` is refused at the start: Salsa's own certificate is a
self-signed one for `localhost`, which browsers refuse, and passkeys with it (`salsa serve:
SALSA_PUBLIC_URL "https://…" is https, which in a container needs [tls]…`, exit 2).

### Behind a proxy you already run

Salsa ends TLS itself, with the certificate of [For others](#for-others-a-name-and-a-certificate).
So a proxy you already run (Traefik, Caddy, nginx) passes Salsa's connections through whole, chosen
by the name the browser asks for (SNI), as the cluster's front does ([The
front](#several-containers-as-one-instance)): Traefik's TCP router with `HostSNI` and
`tls.passthrough`, nginx's `stream` with `ssl_preread`, Caddy's `layer4` app. Salsa then sees every
connection come from the proxy's address, and the public URL names the proxy's port
(`https://salsa.home.example` when it listens on 443). List that address in `[pre_auth] uncapped`
([Connections before sign-in](#connections-before-sign-in)): else everyone's new connections share
one address's allowance.

**WebTransport doesn't go through such a proxy:** it is QUIC, over UDP, which these proxies' TCP
passthrough doesn't carry. Add `-e SALSA_WEBTRANSPORT=off` to the `docker run` of [For
others](#for-others-a-name-and-a-certificate), and pages reach Salsa over WSS with no WebTransport
tried first.

**A proxy that ends TLS itself** and speaks plain HTTP to Salsa isn't supported: Salsa serves plain
HTTP to `http://localhost` alone, and refuses it from beyond the container's host.

### With Docker Compose

The same container, from `tools/container/compose.yaml`:

```yaml
# Salsa in one container (docs/guides/operator.md, "Salsa in a container"): in this file's
# directory, `docker run --rm merameclabs/salsa seccomp-profile > salsa-seccomp.json` once, then
# `docker compose up -d --wait`, then `docker compose logs salsa | grep 'first run: open'` for the
# first-run link.
services:
  salsa:
    image: merameclabs/salsa:latest
    restart: unless-stopped
    # A read-only root, no capability and no new privileges: Salsa writes only its volume, and
    # needs none of what these take away ("The full sandbox").
    read_only: true
    cap_drop: [ALL]
    security_opt:
      - no-new-privileges:true
      # Docker's default seccomp profile, and unshare for the sandbox's own user and network
      # namespaces ("The full sandbox"). Without this line Salsa runs all the same, with less.
      - seccomp=salsa-seccomp.json
    environment:
      # The URL browsers use. For another port, change it here and the host's port (the first
      # number) below; for others, see "For others".
      SALSA_PUBLIC_URL: http://localhost:8443
    ports:
      # The Docker host's loopback alone: Salsa serves http://localhost to the host, and refuses
      # a connection from the network. For a server others use, see "For others".
      - "127.0.0.1:8443:8443/tcp"
      - "127.0.0.1:8443:8443/udp"
    volumes:
      - salsa:/var/lib/salsa
volumes:
  salsa:
```

In the directory that holds it:

```sh
docker run --rm merameclabs/salsa seccomp-profile > salsa-seccomp.json
docker compose up -d --wait
docker compose logs salsa | grep 'first run: open'
```

`--wait` returns once Salsa answers its health check, a second or two after the start, by which
time the first-run link is in its log. Compose reads `salsa-seccomp.json` from the compose file's
directory, and refuses to make the container without it (`opening seccomp profile
(salsa-seccomp.json) failed: … no such file or directory`): write it there, or take out the
`seccomp=` line to run under Docker's default.

To change the port, change `SALSA_PUBLIC_URL` and the host's port in `ports:` together. To serve
others, as in [For others](#for-others-a-name-and-a-certificate): `SALSA_PUBLIC_URL` with the
name, the ports on every address (`"8443:8443/tcp"`), and the `/etc/salsa` volume
(`/etc/salsa:/etc/salsa:ro`). The image's command stays its own: a `command:` isn't needed.

### With Podman

Podman runs the same image rootless, as your own user, with no daemon: the commands above with
`podman` in place of `docker`, and three changes.

- **The image by its full name,** `docker.io/merameclabs/salsa`. Podman asks which registry a
  short name means, and without a terminal to ask on it refuses (`short-name resolution enforced
  but cannot prompt without a TTY`). An image you built has another name once `podman load` has it:
  `podman tag localhost/merameclabs/salsa docker.io/merameclabs/salsa`.
- **Kept up by your user's systemd:** with no daemon, the container runs under your user's
  services, which systemd stops when your last session ends, unless lingering is on for your user
  (`sudo loginctl enable-linger "$USER"`, which most distributions leave off). With it on, the
  container outlasts your logout, and `--restart` starts it again when it stops; but nothing
  starts it when the machine starts. A Quadlet unit does, below.
- **The host, from inside the container,** isn't its gateway. Podman's network (pasta, its
  default) gives the container the host's own address, and names the host
  `host.containers.internal`, a link-local address that Salsa refuses to dial, as it refuses every
  link-local one. Other computers are reached as under Docker. To make the host itself a
  connection, add `--network pasta:--map-gw`: the container's gateway (the host's, `ip route show
  default`) then reaches the host as its loopback does, so a service the host keeps on 127.0.0.1
  is reachable too. In the unit below, that is `Network=pasta:--map-gw`.

For yourself, as under Docker, with lingering on first:

```sh
sudo loginctl enable-linger "$USER"
podman run --rm docker.io/merameclabs/salsa seccomp-profile > salsa-seccomp.json
podman run -d --name salsa --restart unless-stopped \
  --read-only --cap-drop ALL --security-opt no-new-privileges \
  --security-opt seccomp=salsa-seccomp.json \
  -p 127.0.0.1:8443:8443 -p 127.0.0.1:8443:8443/udp \
  -v salsa:/var/lib/salsa docker.io/merameclabs/salsa
timeout 10 podman logs -f salsa 2>&1 | grep -m 1 'first run: open'
```

Salsa serves `http://localhost:8443` to the host alone, as under Docker. Pasta brings the host's
connection to the port published on 127.0.0.1 from the container's own address, which Salsa
serves; a connection from the network keeps its address, and is refused. `podman exec salsa salsa
user list` runs the CLI, and `podman ps` shows `(healthy)`.

**To serve again after the machine restarts,** with no one logged in: the same container as a
Quadlet unit, `tools/container/salsa.container`, which systemd starts with your user's services.

```ini
# Salsa in one container under rootless Podman, started at boot (docs/guides/operator.md, "With
# Podman"): a Quadlet unit. In ~/.config/containers/systemd/ beside the image's seccomp profile,
# with lingering on for your user, then `systemctl --user daemon-reload` and
# `systemctl --user start salsa`.
[Unit]
Description=Salsa

[Container]
ContainerName=salsa
Image=docker.io/merameclabs/salsa:latest
# A read-only root, no capability and no new privileges: Salsa writes only its volume, and needs
# none of what these take away ("The full sandbox").
ReadOnly=true
DropCapability=ALL
NoNewPrivileges=true
# Docker's default seccomp profile, and unshare for the sandbox's own user and network namespaces
# ("The full sandbox"). Without this line Salsa runs all the same, with less.
SeccompProfile=%h/.config/containers/systemd/salsa-seccomp.json
# The URL browsers use. For another port, change it here and the host's port (the second number)
# below.
Environment=SALSA_PUBLIC_URL=http://localhost:8443
# The host's loopback alone: Salsa serves http://localhost to the host, and refuses a connection
# from the network.
PublishPort=127.0.0.1:8443:8443/tcp
PublishPort=127.0.0.1:8443:8443/udp
Volume=salsa:/var/lib/salsa

[Service]
Restart=always

[Install]
WantedBy=default.target
```

Put it in `~/.config/containers/systemd/`, beside the profile, let your user's services run
without a login (`loginctl enable-linger`, as an admin), and start it:

```sh
mkdir -p ~/.config/containers/systemd
cp salsa.container ~/.config/containers/systemd/
podman run --rm docker.io/merameclabs/salsa seccomp-profile > ~/.config/containers/systemd/salsa-seccomp.json
sudo loginctl enable-linger "$USER"
systemctl --user daemon-reload
systemctl --user start salsa
timeout 10 podman logs -f salsa 2>&1 | grep -m 1 'first run: open'
```

The unit names the container `salsa` and the volume `salsa`, so it takes over from the `podman
run` above: `podman rm -f salsa` first, and the volume, with everything in it, is kept.
`systemctl --user stop salsa` stops it, `systemctl --user restart salsa` restarts it (on a newer
image, once `podman pull` has it: [Updating](#updating)), and `journalctl --user -u salsa` has its
log. Quadlet takes no `enable`: its `[Install]` line starts it at boot.

### Stopping, starting and updating

- **`docker stop salsa`** sends SIGTERM: Salsa stops within 2 s (Docker waits 10 s before it
  kills), and the next start is a clean one. The log says nothing of an unclean shutdown.
- **`docker start salsa`,** or a new container on the same volume (`docker rm salsa`, then the
  `docker run` again): everything is kept, the admin's passkey, the people, the connections, the
  recordings and the audit log. While the server has no admin, each start prints a new first-run
  link.
- **To update,** see [Updating](#updating) below: a backup first, then the newer image on the
  same volume.
- **The health check** is the image's own (`salsa healthcheck`, which asks `/healthz`): `docker
  ps` shows `(healthy)`, and `docker inspect --format '{{.State.Health.Status}}' salsa` says so.
- **The CLI** runs in the container, on the volume's state with no `--state-dir`: `docker exec
  salsa salsa user list`, `docker exec salsa salsa ca show`.
- **Refused at the start, with the reason:** a volume the container's user can't write (a host
  directory that isn't uid 10001's: `salsa serve: the state directory /var/lib/salsa isn't
  writable: it belongs to uid 0 …`; a volume Docker makes is the image's user's), and an `https`
  public URL without `[tls]` (above). With `--restart unless-stopped`, Docker starts it again and
  again with more time between tries, and `docker logs salsa` shows the reason each time.

### Backing up

One command, while Salsa runs and people use it:

```sh
(umask 077; docker exec salsa salsa store backup > salsa-backup.tar)
```

It writes one file, a tar, with what a restore needs: the store (copied as one consistent
snapshot while the server writes, never half a write), the keys, the certificate, the anchors, the
recordings, and the node's name. The flight records are left out. It says on stderr what it took
(`backed up /var/lib/salsa: the store (schema version 55, audit entries 1–11), keys/, anchors/,
spool/ (2 recordings); …`). `--no-recordings` leaves the recordings out, for a large spool, or one
that `[storage]` keeps in a bucket already ([Recordings in a bucket](#recordings-in-a-bucket)).
With Compose, `docker compose exec -T salsa salsa store backup > salsa-backup.tar`.

**Keep it as you would the keys themselves:** whoever has it can sign in to every host that trusts
Salsa's CA, and read the vault's passwords. The `umask 077` makes the file yours alone (mode
0600). It isn't encrypted; for a copy kept off the host, encrypt it on its way, with
[age](https://age-encryption.org) for one: `docker exec salsa salsa store backup | age -p >
salsa-backup.tar.age`, and to restore, `age -d salsa-backup.tar.age | docker run --rm -i -v
salsa-restored:/var/lib/salsa merameclabs/salsa store restore`.

**To restore,** onto a new volume (or on another Docker host), then start Salsa on it:

```sh
docker run --rm -i -v salsa-restored:/var/lib/salsa merameclabs/salsa store restore < salsa-backup.tar
```

The same `docker run` as above with `-v salsa-restored:/var/lib/salsa` then serves it: the same
server, whose admins sign in with the same passkeys, with its people, connections, secrets,
recordings and audit log, and the anchors that sign them. A restore writes into an empty volume
only (`isn't empty (it holds salsa.db): restore into a new, empty state directory`), refuses a
file that isn't a backup, or one cut short or changed since it was taken (a backup ends with a
digest of all it holds: `the backup is cut short after keys/anchor.key, without its
salsa-backup-end.json`, as a full disk or an interrupted copy leaves it), and checks the audit log
against its anchors before it writes anything
(`audit entries 1–11: ok; anchored through entry 11 (anchor 8)`; a backup of an older schema is
checked by `docker exec salsa salsa audit verify` once it serves). The sessions that were open when
the backup was taken are closed at the first start, as after a power cut. What happened after the
backup isn't in it: take one before each change you may want to undo, and on a schedule.

### Updating

```sh
docker tag merameclabs/salsa merameclabs/salsa:before
docker pull merameclabs/salsa
(umask 077; docker run --rm -v salsa:/var/lib/salsa merameclabs/salsa store backup > before-update.tar)
docker stop salsa && docker rm salsa
docker run --rm merameclabs/salsa seccomp-profile > salsa-seccomp.json
```

then the same `docker run` as before: the new container starts on the same volume, and everything
is kept, the passkeys, the people, the connections, the recordings and the audit log. The first line
keeps the older image under a name of its own, `merameclabs/salsa:before`, to go back to: the pull
takes its name away, and `docker image prune` would then delete it. The backup is
taken by the newer image, from the volume, while the older one still runs: so it works with an
image from before `salsa store backup` too. (`docker pull` of a version you pinned,
`merameclabs/salsa:0.2.0-dev.N`, and that tag in `docker run`; for an image you built, `docker
load` it instead of the pull: it moves `merameclabs/salsa:latest` to it.) The profile is written
again because a newer image can need a call more ([The full sandbox](#the-full-sandbox)).

When the newer release changes the store's schema, its first start moves the store to the new one,
in one transaction, before it serves. First it keeps a backup of the store as it was, by itself, in
the state directory's `before-update/` ([Going back](#going-back)), which needs the size of
`salsa.db` free, and keeps it.

Nothing answers until then. The log says how large the store is before the copy begins, and every 5
seconds how much of it is copied, so a slow start isn't taken for a stuck one. The quick start shows
those lines and waits for as long as they go on; the image's health check stays `starting` for up to
10 minutes, so `docker compose up -d --wait` waits too. How long it takes is the disk's to say: a
store of 1.25 GB (two million audit entries) took 1 to 4 seconds on a virtual machine's SSD, the 4
with none of it in memory yet, and 11 and 20 seconds there while the disk was still busy with other
writes. By reckoning, not measured, 10 GB take 10 to 30 seconds on such a disk when it is idle, and
over two minutes on one that reads and writes 150 MB a second. A store that another node or command
has open is copied twice, which takes several times as long and twice the room; the log says how far
each copy is.

When the backup can't be kept (a full disk: `No space left on device`), it says so and doesn't start,
with the store as it was: make room, or start the older one. With Compose:

```sh
docker tag merameclabs/salsa merameclabs/salsa:before
docker compose pull
(umask 077; docker compose run --rm -T salsa store backup > before-update.tar)
docker run --rm merameclabs/salsa seccomp-profile > salsa-seccomp.json
docker compose up -d --wait
```

### Going back

This holds for the quick start, the release binary and the image alike; the commands are the image's.

The image you updated from runs on the volume the newer one moved, as it is: a store takes the
version it was at before an update beside its own ("Upgrading a cluster"), so run it again, by the
name [Updating](#updating) gave it. Nothing done since is lost:

```sh
docker stop salsa && docker rm salsa
docker run --rm merameclabs/salsa:before seccomp-profile > salsa-seccomp.json
```

then the same `docker run` as before, with `merameclabs/salsa:before` in place of
`merameclabs/salsa`. With Compose, give the older image its name back, and make the container again:

```sh
docker tag merameclabs/salsa:before merameclabs/salsa:latest
docker run --rm merameclabs/salsa seccomp-profile > salsa-seccomp.json
docker compose up -d --wait
```

Salsa clients link to the older server as they are. With their updates on, they take the builds that
came with it, as they took the newer ones ([Updating a fleet's
clients](#updating-a-fleets-clients)); with updates off, they keep what they run.

Two things to know first. An older image stops at the start on a setting it doesn't know (such as
`[limits] runs`), and names it: take out of the config file what you added since the update. And a
skill changed on an older image that keeps no earlier versions of skills loses the words it had:
the newer image's list of its versions has a gap there.

An image older than that doesn't: it stops at the start, with the reason, before it
serves anything (`salsa.db has schema version 55; this salsa knows 53, and the store takes the
salsa of schema versions 54 to 55: a newer salsa moved it, and this one can't run on it. Run a
salsa the store takes: …; on one server, that salsa again, or restore the backup taken before the
update ("Going back"): before-update/ in the state directory holds the one Salsa kept`; an image from before two versions on
one store says only `salsa.db has schema version 55; this salsa knows 54`, and refuses any newer
store). Restore the backup taken before the update onto a new volume, and run the older image on
that:

```sh
docker run --rm -i -v salsa-before:/var/lib/salsa merameclabs/salsa store restore < before-update.tar
docker stop salsa && docker rm salsa
```

then the same `docker run` as before, with `-v salsa-before:/var/lib/salsa` and the older image,
`merameclabs/salsa:before` or its version's tag (`merameclabs/salsa:0.2.0-dev.N`), in place of
`merameclabs/salsa`. Any image with `salsa store
restore` restores the backup, the newer too: a restore moves nothing to another schema. What was
done on the newer image since is lost; keep its volume until you are sure.

With Compose, restore onto the new volume with the same `docker run`, then name that volume in
`compose.yaml`, in place of the `salsa:` at its end:

```yaml
volumes:
  salsa:
    name: salsa-before
    external: true
```

and give the older image its name back and make the container again, by the two commands with
Compose above. The newer volume stays, under the name `docker volume ls` shows (`DIRECTORY_salsa`).

**With no backup of your own,** the state directory holds the one Salsa kept before it last moved the
store: `before-update/schema-N.tar`, N being the schema version it was at. It is a `salsa store
backup` without the recordings, which no update changes: copy those across after the restore. With
the quick start, and Salsa stopped:

```sh
cd ~/.salsa && mv state state-newer
bin/salsa store restore state-newer/before-update/schema-*.tar --state-dir state
cp -a state-newer/spool state/
```

then the quick start with `SALSA_BACK=on`, for the program of that time. With the image, copy the
backup out of the container (running or stopped), restore it onto a new volume, and stream the
recordings across from one container to the other, which keeps them Salsa's own (copied to a folder
of yours and back they would be yours, and Salsa couldn't read them):

```sh
docker cp salsa:/var/lib/salsa/before-update .
docker run --rm -i -v salsa-before:/var/lib/salsa merameclabs/salsa store restore < before-update/schema-N.tar
docker stop salsa && docker rename salsa salsa-newer
docker create --name salsa-copy -v salsa-before:/var/lib/salsa merameclabs/salsa
docker cp salsa-newer:/var/lib/salsa/spool - | docker cp -a - salsa-copy:/var/lib/salsa
docker rm salsa-copy
```

then the `docker run` on `salsa-before`, as above, and `docker rm salsa-newer` once you are sure.
With Compose, in the compose file's directory, where the container has a name of Compose's own:

```sh
docker compose stop
docker cp "$(docker compose ps -aq salsa):/var/lib/salsa/before-update" .
docker run --rm -i -v salsa-before:/var/lib/salsa merameclabs/salsa store restore < before-update/schema-N.tar
docker create --name salsa-copy -v salsa-before:/var/lib/salsa merameclabs/salsa
docker cp "$(docker compose ps -aq salsa):/var/lib/salsa/spool" - | docker cp -a - salsa-copy:/var/lib/salsa
docker rm salsa-copy
```

then `salsa-before` in `compose.yaml`, and the older image, as above. What was done since the
update isn't in it, and stays in `state-newer` until you delete that. Restore the backup whole, never `salsa.db` alone: the anchors beside a newer store say
that an older one was cut short.

**Reading a store moves nothing.** A list from a newer `salsa` than the store's (`salsa target list`)
reads a copy of it, in memory, and leaves the store as it is. The copy is as big as `salsa.db`, audit
log and all: one of 1 GB took 1 GB of memory and 3 s. A store at the same schema as the `salsa` that
lists it is read where it is, with no copy. A command that changes something moves the store first,
as a start does, keeps the same backup, and says so.

### The full sandbox

The container runs with no `--privileged`, under Docker's AppArmor profile and a seccomp profile:
the image's own (`--security-opt seccomp=salsa-seccomp.json`, as above), or Docker's default
without that option. Never give it `seccomp=unconfined`, `--privileged` or `--cap-add`. The
commands above harden it further, and Salsa runs the same with or without that:

- **`--read-only`:** the root is read-only, so nothing in the container can change the image's
  files: a process that got past its sandbox can't plant a program or a library for the next one
  to run. Salsa writes only its volume (its temporary files too: the image's `TMPDIR` is
  `/var/lib/salsa`). Salsa's checks start the image with a read-only root, so a change that
  writes anywhere else doesn't land.
- **`--cap-drop ALL`:** the container's bounding set is empty, so no program it runs can gain a
  capability, a setuid or a file capability's. Salsa runs as uid 10001 and holds none in any case.
  Its sandbox's own user namespaces still start whole (a new user namespace has every capability
  within it, whatever its parent's bounding set), and each process empties its own set as it
  starts.
- **`--security-opt no-new-privileges`:** the container's first process, and so every process in
  it, can't gain a privilege by running a program. Each of Salsa's processes sets it for itself as
  well, before its filters.

Each process's `sandbox applied` line in `docker logs` says what holds ([Sandboxes, uids and
cgroups](../homelab.md#sandboxes-uids-and-cgroups)):

- **Landlock and seccomp hold in every process** (`landlock=full seccomp=on`): each process reads
  and writes only its own files, the keys process opens no socket, and an adapter, `salsa frame`
  and `salsa encode` open no socket, start no program and read no file, as outside a container.
- **With the image's profile, the keys process, the adapters and the display processes have their
  own user and network namespaces** (`namespaces=user,net`), as outside a container: a second wall
  behind seccomp. A process that got past its filter would still reach no network, and hold no
  uid but its own.
- **Under Docker's default profile they go without** (`namespaces=none (EPERM: Operation not
  permitted)`, at warn): Docker's default allows `unshare` only to a container given
  `CAP_SYS_ADMIN`. An agent's adapter or a desktop's display process that got past seccomp would
  then reach what the container's network reaches, as the container's user.
- **Every process shares the container's user** (`compartments off uid=10001`), as `salsa serve`
  run without root does: `[compartments]` needs root, which the image doesn't run as.
- **No process holds a capability** (`capabilities=none`). Without `--cap-drop ALL`, the
  processes that make no namespaces of their own (the supervisor, the edge and the dialer; under
  Docker's default profile, every process) say `capabilities=none (bounding set kept)`: they hold
  none either, but can't empty the bounding set Docker gave the container.
- **`cgroups unavailable`:** the session classes' limits don't apply. Docker's own limits on the
  container (`--memory`, `--cpus`) hold for all of Salsa.

**What the profile adds to Docker's default.** `salsa seccomp-profile` prints Docker's default
profile as Docker Engine 29.10.2 builds it in (moby/profiles' seccomp v0.3.0), with one rule added
at its end and nothing else changed:

```json
{
	"names": ["unshare"],
	"action": "SCMP_ACT_ALLOW",
	"args": [{"index": 0, "value": 1342177280, "op": "SCMP_CMP_EQ"}],
	"comment": "Salsa: its sandbox's own user and network namespaces, and no other"
}
```

`1342177280` is `CLONE_NEWUSER | CLONE_NEWNET` (`0x50000000`): `unshare` with exactly those two
flags, which each of those processes calls once as it starts, before its own seccomp filter, which
then kills `unshare` for the rest of its life (the edge's and the dialer's kill it from their
start). Everything else Docker's default refuses stays refused: a user or network namespace alone,
one with a mount, PID, IPC, UTS or cgroup namespace, `setns`, `mount`, and `clone` with namespace
flags. What it costs: any process in the container may make a user and a network namespace, which
opens more of the kernel to it, the reason Docker's default refuses it. In Salsa's container
every process is Salsa's, and each holds its own filter.

It held on Ubuntu 24.04, whose `kernel.apparmor_restrict_unprivileged_userns = 1` restricts user
namespaces, under Docker's AppArmor profile. A host that turns user namespaces off
(`user.max_user_namespaces = 0`) gives `namespaces=none` with the profile too, and Salsa runs as
under Docker's default.

The profile is a copy of the default of the Docker it was made from: a newer Docker's default may
allow calls that this one doesn't, which no Salsa process needs. `tools/container/seccomp.py`
makes it again from a newer one, and says how. A newer image may bring a newer profile: run
`docker run --rm merameclabs/salsa seccomp-profile > salsa-seccomp.json` again with each image,
before the new container.

### Several containers as one instance

`tools/container/cluster/compose.yaml` runs one instance as three nodes ([Nodes](#nodes)) on
Postgres ([The store on Postgres](#the-store-on-postgres)), behind a front that every browser
reaches: five containers on one Docker host, with Docker Compose 2.23.1 or later (it uses inline
configs). Each node has a volume of its own and starts from the instance's file ([Adding a
node](#adding-a-node)): nothing is typed on a node, and nothing is set per node but its service.

A cluster serves HTTPS, never plain HTTP, since its nodes speak to each other over TLS. So it needs
what a server for others needs ([For others](#for-others-a-name-and-a-certificate)): a DNS name
that reaches the Docker host, and a certificate and key for that name that the browsers trust
(passkeys refuse a certificate they don't). Put `compose.yaml` and the nodes' config,
`tools/container/cluster/salsa.toml`, in a directory of its own on the Docker host, with the
certificate beside them as `salsa.crt`, and there, with the key's file `salsa.key`:

```sh
docker run --rm merameclabs/salsa seccomp-profile > salsa-seccomp.json
echo 'SALSA_NAME=salsa.home.example' >.env
sudo install -d -o 10001 -g 10001 -m 0700 secrets
sudo install -o 10001 -g 10001 -m 0600 salsa.key secrets/tls-key
openssl rand -base64 32 | sudo install -o 10001 -g 10001 -m 0600 /dev/stdin secrets/store-password
docker run --rm -v "$PWD/secrets:/secrets" merameclabs/salsa node file /secrets/instance --new
docker compose up -d --wait
docker compose logs | grep 'first run: open'
```

`salsa-seccomp.json` is the image's seccomp profile, which each node takes as one container does
([The full sandbox](#the-full-sandbox)). `.env` names the instance (`SALSA_NAME`; `SALSA_PORT` too, when it isn't 8443): its public URL is
`https://salsa.home.example:8443`, which the front publishes on every address of the Docker host.
`secrets/` holds the instance's three secrets, each a file only the image's user (uid 10001) reads:
the TLS key, Postgres's password, and the instance's file. Compose gives each node and Postgres
the ones it needs as Docker secrets (files in `/run/secrets`, which Compose mounts as they are on
the host, owner and mode too): none of them is in `compose.yaml`, an image, or a container's
environment. Postgres makes its role with the password from the same file
(`POSTGRES_PASSWORD_FILE`), and the nodes log in with it (`[store] password_file`).

The first node up makes the instance's keys, the others join (`docker compose logs` says `made a new
instance` once, and `joined the instance`), and one of them prints the first-run link: open it, and
make the first admin as on one server. `docker compose ps` shows the five containers, the nodes
`(healthy)`, and the CLI runs in any node's container:

```sh
docker compose exec node-1 salsa node list
```

lists three nodes `serving`, each named by its hostname, which is its service's name, and four hex
digits (`node-1-ac21`), at the address the others reach it at (`node-1:8443`, by that name on the
compose network). Its volume keeps both: the same container started again is the same node.

**The front** is HAProxy, passing each new TCP connection whole, TLS and all, to the node with the
fewest connections among those whose `/readyz` answers `ok`. It asks each node every 2 s, so a node
that is stopped, drained or not started yet gets no new connection; the connections it has go on.
It finds the nodes by a name they all have on the compose network (`nodes`), so a node added is in
it with no change to the front. TLS ends at each node, which serves the instance's one certificate
(`[tls]`, the same files on each). Nodes see every connection come from the front's address.

**WebTransport doesn't go through the front:** HAProxy carries TCP, and WebTransport is QUIC, over
UDP. So the nodes run with `SALSA_WEBTRANSPORT: "off"`, and pages reach their sessions over WSS, through
the front, with no WebTransport tried first. A front that passed UDP wouldn't be enough: a page's
QUIC connection is a connection of its own, which the front may send to another node than the
session's, and a session reached through another node is always reached over WSS ([Adding a
node](#adding-a-node)). WebTransport across a cluster needs each node at a URL of its own, which
this compose file doesn't give.

**Postgres** is on a network of its own (`store`, `internal`), which only the nodes reach, with its
data in a volume. The nodes reach it with no TLS, as that network doesn't leave the Docker host.

**Adding a node:** copy a node's service and its volume in `compose.yaml`, with the next number:

```yaml
  node-4:
    <<: *node
    hostname: node-4
    volumes: [node-4:/var/lib/salsa]
```

and `node-4:` under `volumes:`, then `docker compose up -d`. The new node joins from the
instance's file, and the front sends it connections once its `/readyz` says `ok`.

**When a node's container dies,** Docker starts it again (`restart: unless-stopped`); one stopped by
hand (`docker kill`, `docker stop`) starts with `docker compose up -d`. A node away for 15 s is
given up by the others: its sessions end (`node_lost`), and the other nodes' go on ([When a node
dies](#when-a-node-dies)). Started again on its volume, it is the same node. A node whose volume
was removed is a new node when it starts (`node-3-d6d0`), and the old one shows `gone` until you
remove it. **A node's volume holds its recordings,** which play through any node while it is up:
removing the volume removes them, unless `[storage]` keeps them in a bucket ([Recordings in a
bucket](#recordings-in-a-bucket)). Once the old node is removed, its recordings are listed
`removed` (Node removed in the app), with their length and size, and opening one says its node was
removed rather than waiting for it.

**Removing a node:** drain it, stop its container, remove it from the instance, then its volume,
and take its service and volume out of `compose.yaml`:

```sh
docker compose exec node-1 salsa node drain node-4-1a2b
docker compose exec node-1 salsa node list
docker compose rm --stop --force node-4
docker compose exec node-1 salsa node remove node-4-1a2b
docker volume rm salsa_node-4
```

Stop it once `salsa node list` says `drained` ([Draining a node](#draining-a-node)).

**Backing it up:** the database's dump, which `pg_dump` takes while the nodes run, one node's
`keys/`, and `secrets/`, each readable by you alone (`umask 077`). With the dump and the instance's
file, a node on a new volume has the instance's keys again, as below; `keys/` holds them too, for a
node started without the file.

```sh
umask 077
docker compose exec -T postgres pg_dump --username salsa --format custom salsa >salsa.dump
docker compose cp node-1:/var/lib/salsa/keys salsa-keys
sudo tar -czf salsa-secrets.tar.gz secrets
sudo chmod 0600 salsa-secrets.tar.gz
```

Keep the dump apart from the other two: with the store, each opens the instance's keys. The
recordings are in the nodes' volumes, not in these: keep them in a bucket (`[storage]`) to have
them after a volume is lost, or copy each node's out as "Going back" does, below. To restore, on new volumes (`docker compose down --volumes`, or another
Docker host with `secrets/` put back): start Postgres alone, restore the dump into its new, empty
database, then the rest. Each node joins from the file as a new node: remove the old ones, which
`salsa node list` shows `gone`.

```sh
docker compose up -d --wait postgres
docker compose exec -T postgres pg_restore --username salsa --dbname salsa --no-owner <salsa.dump
docker compose up -d
```

**Upgrading:** one node at a time, with no session cut, whether or not the new release changes
the store's schema ([Upgrading a cluster](#upgrading-a-cluster) says what holds meanwhile). Pull
the new image first (for an image you built, `docker load` it instead: it moves
`merameclabs/salsa:latest` to it), keeping the older one's name, and take the database's dump:
Salsa keeps no copy of a store on Postgres. A node's container goes on running the image it was made
from until it is made again, so nothing changes yet:

```sh
docker tag merameclabs/salsa merameclabs/salsa:before
docker compose pull node-1
(umask 077; docker compose exec -T postgres pg_dump --username salsa --format custom salsa >before-update.dump)
docker run --rm merameclabs/salsa seccomp-profile > salsa-seccomp.json
```

Then each node in turn, here `node-2`, by its name in `salsa node list` (`node-2-ac21`): drain it,
and once `salsa node list` says `drained` for it, make its container again on the new image, on
the same volume, and undrain it once it is `(healthy)`:

```sh
docker compose exec node-2 salsa node drain node-2-ac21
docker compose exec node-2 salsa node list
docker compose up -d --wait --no-deps node-2
docker compose exec node-2 salsa node undrain node-2-ac21
```

The node starts drained, as the same node. When the release changes the store's schema, the first
node made again brings the store to it before it serves, and the others run on beside it until
their turn (`salsa node list`'s `VERSION` shows the store version each node runs). Until the last
node is made again, name the node in each `docker compose up`: a plain `docker compose up -d` makes
every node still on the old image again at once, undrained, and ends their sessions.

**From a release before nodes of two versions on one store** (store version 65 or older in
`VERSION`), an upgrade that changes the schema can't go node by node: `docker compose up` says the
first node `is unhealthy`, and `docker compose logs node-2` names the older nodes it waits for.
Sessions end, once: `docker compose stop node-1 node-3`, and the new node, which Docker keeps
starting, moves the store and serves within a minute; then `docker compose up -d --wait` makes the
others again, and undrain `node-2`.

**Going back** needs no dump: give the older image its name back, then each node in turn by the
same four commands.

```sh
docker tag merameclabs/salsa:before merameclabs/salsa:latest
docker run --rm merameclabs/salsa seccomp-profile > salsa-seccomp.json
```

**Going back to an image the store no longer takes** (one older than the one you updated from, or
one of store version 65 or older; its node's log says so) takes the dump, and ends every session.
Restore it on new volumes, never beside the nodes' old ones: their anchors are newer than the dump,
and `salsa audit verify` would say for good that the audit log was changed. The recordings are in
the old volumes, so bring each node's across, with the name and keys that make it the same node.
First copy them out:

```sh
umask 077
docker compose stop
mkdir nodes
for n in node-1 node-2 node-3; do for f in keys node spool; do
  docker compose cp $n:/var/lib/salsa/$f - >nodes/$n-$f.tar || echo "$n $f: NOT COPIED"
done; done
ls -l nodes
```

`nodes/` now holds the instance's keys: keep it as you would `secrets/`. With nine files there and
none `NOT COPIED`, remove the old volumes, with what was done since the update, and put it all back
under the older image:

```sh
docker tag merameclabs/salsa:before merameclabs/salsa:latest
docker run --rm merameclabs/salsa seccomp-profile > salsa-seccomp.json
docker compose down --volumes
docker compose create
for n in node-1 node-2 node-3; do for f in keys node spool; do
  docker compose cp -a - $n:/var/lib/salsa <nodes/$n-$f.tar
done; done
docker compose up -d --wait postgres
docker compose exec -T postgres pg_restore --username salsa --dbname salsa --no-owner <before-update.dump
docker compose up -d --wait
```

The nodes keep their names, and `salsa recording list` shows the recordings again (those made
since the update too). A node that was drained when the dump was taken starts drained: undrain it.

## The release binary

Choose it when the host can't run containers, or you want Salsa under your own service manager. It
is what the quick start's command installs: `salsa-linux-ARCH.tar.gz`, the `salsa` binary with the
GCC runtime library it loads (libgcc_s) beside it. It needs nothing else but the
host's glibc, 2.39 or newer (Ubuntu 24.04, Debian 13, Fedora 40 and later), on aarch64, or x86_64
with AVX2.

Each release of the image has one of the release binary, from the same commit, in [the
repository's releases](https://github.com/merameclabs/salsa/releases) on GitHub:
`salsa-linux-aarch64.tar.gz`, `salsa-linux-x86_64.tar.gz`, the quick start's `quick-start.sh`, the
SDKs and a web page's packages ([Agents and code of your own](agents.md), [Installing the
packages](embedding.md#installing-the-packages)), and the `SHA256SUMS` of all but `quick-start.sh`. `releases/latest/download/` is the newest, the image's `latest`;
`releases/download/v0.2.0-dev.N/` is that version's.

Download it with its checksums, check it, and unpack it into `/opt/salsa`:

```sh
base=https://github.com/merameclabs/salsa/releases/latest/download
curl -fL -O "$base/salsa-linux-$(uname -m).tar.gz" -O "$base/SHA256SUMS"
sha256sum -c --ignore-missing SHA256SUMS
sudo tar -xzf "salsa-linux-$(uname -m).tar.gz" -C /opt
/opt/salsa/bin/salsa version
```

`/opt/salsa/bin/salsa` finds its libraries in `/opt/salsa/lib`, beside it. `/opt/salsa/LICENSE` is
Salsa's licence, and `/opt/salsa/NOTICE` names the works of others the binary and those libraries
carry. `/opt/salsa/THIRD-PARTY-NOTICES` has the copyright notices and the licence texts of every
work the binary is built from, and `/opt/salsa/licences/` the licences of the libraries (GCC's:
the GNU General Public License 3 with the GCC Runtime Library Exception), with a `README` that
says where their source is. In the image, all of these are in `/usr/share/doc/salsa`, where
`licences/` covers every library the image holds (glibc, GCC's runtime libraries, zlib, Libidn2,
libunistring and the CA certificates). Keep them with the binary when you pass it on. The binary
has the first three built in as well: `salsa licences` prints them (`salsa licences NOTICE`, one of
them), a running server serves them to anyone at `/licences/LICENSE`, `/licences/NOTICE` and
`/licences/THIRD-PARTY-NOTICES`, and the app's user menu has **Third-party notices**. Then a user for it, its
state directory and its config (an empty one serves with none: [First run](#first-run) says what
goes in it):

```sh
sudo useradd --system --home-dir /var/lib/salsa --shell /usr/sbin/nologin salsa
sudo install -d -o salsa -g salsa -m 0700 /var/lib/salsa
sudo install -d -m 0755 /etc/salsa
sudo install -o root -g salsa -m 0640 /dev/null /etc/salsa/salsa.toml
```

**On Ubuntu 24.04 and later,** AppArmor keeps programs from using user namespaces
(`kernel.apparmor_restrict_unprivileged_userns = 1`), and Salsa's keys process and each session's
adapter sandbox themselves in one. Without the rule below Salsa doesn't start: it logs `salsa keys:
the sandbox: writing "deny" to /proc/self/setgroups: Permission denied`. Allow them for Salsa's
binary alone with a profile, `/etc/apparmor.d/salsa`, naming its path:

```
abi <abi/4.0>,
include <tunables/global>

profile salsa /opt/salsa/bin/salsa flags=(unconfined) {
  userns,
  include if exists <local/salsa>
}
```

and load it with `sudo apparmor_parser -r /etc/apparmor.d/salsa`. The keys process's line, and
each session's, then says `sandbox applied … namespaces=user,net`.

**The service,** `/etc/systemd/system/salsa.service`, with your public URL and `[tls]` in the
config to serve others ([For others](#for-others-a-name-and-a-certificate) says what they need);
for yourself alone, `--listen 127.0.0.1:8443 --public-url http://localhost:8443`, which serves plain
HTTP to this host, as the quick start does:

```ini
[Unit]
Description=Salsa
After=network-online.target
Wants=network-online.target
# It starts again however often it fails, with nobody there to start it.
StartLimitIntervalSec=0

[Service]
User=salsa
ExecStart=/opt/salsa/bin/salsa serve --listen 0.0.0.0:8443 --public-url https://salsa.home.example:8443 --state-dir /var/lib/salsa --config /etc/salsa/salsa.toml
# salsa serve alone in its cgroup, with the controllers it gives each session.
Delegate=cpu memory pids
KillMode=mixed
Restart=on-failure
RestartSec=1s
# systemctl reload: a new edge, which every person's terminal moves to.
ExecReload=/bin/kill -HUP $MAINPID
# The OOM killer picks salsa serve and its edge last, and each session's processes first.
OOMScoreAdjust=-900

[Install]
WantedBy=multi-user.target
```

```sh
sudo systemctl daemon-reload
sudo systemctl enable --now salsa
sudo timeout 10 journalctl -fu salsa | grep -m 1 'first run: open'
```

The last line prints the first-run link ([First run](#first-run)). To run Salsa as root with a uid
of its own for each session's processes (`[compartments]`), see [Sandboxes, uids and
cgroups](../homelab.md#sandboxes-uids-and-cgroups). **To update,** download and check the newer
tarball as above, then `sudo rm -rf /opt/salsa`, unpack it again, and `sudo systemctl restart
salsa`: the state directory and the config are kept. (`sudo mv /opt/salsa /opt/salsa-before` in
place of the `rm` keeps the older release at hand.) Take a backup first ([The state
directory](#the-state-directory)); the release you updated from runs on the store the newer one
moved, and going back further is a restore, as in [Going back](#going-back).

**To apply a changed `salsa.toml` without ending anyone's terminal,** `sudo systemctl reload
salsa` (SIGHUP to `salsa serve`). A new edge starts beside the serving one and reads the config and
the web root afresh; once it has started, the serving edge hands it over. First it answers the
requests it has: a page's or an agent's request in flight, and one on a connection just opened,
is answered, and a page's long poll answers at once; the next request reaches the new edge. Then
each terminal a person has open on a target of the config, each agent's ssh session there, and
each person's desktop there that would outlive the edge's death (see [When a process
dies](#when-a-process-dies)) moves to the new edge, and the page resumes it at once, showing at
most "reconnecting" for a moment. The old edge then exits (the log says `the new edge is ready,
with the sessions the old one handed over`). The rest ends as a crash ends it: a desktop that
wouldn't outlive the edge's death, sessions on sandbox targets, an agent's call still running a
second after the hand-over began, and the confirmations this node held for agents' calls: a
person who opens one then reads that there is no such confirmation, and the agent's next call is
held anew, with a confirmation of its own. A config the new edge refuses changes nothing: the log says why (`the new
edge didn't start, and the serving one serves on`), and everything goes on as it was. What
`salsa serve` itself and its dialer read at their start (`--listen`, `[compartments]`,
`[cgroups]`, `[gpu]`, `[dialer]`) takes a restart. A reload runs the same `salsa` binary: a new
release takes a restart, as above.

## Build from source

Choose it when you change Salsa, or need a build the release doesn't make: for an x86_64 CPU
without AVX2, say. It needs Linux, aarch64 or x86_64, with [Nix](https://nixos.org/download/) and
flakes enabled:

```sh
git clone https://github.com/merameclabs/salsa.git
cd salsa
nix develop
just release
```

`just release` builds the web client, then `target/release/salsa` with the client inside it. That
one file is all Salsa is: there are no web files to copy. `salsa version` says so on its second
line, `web client: built in (N files, B bytes)`. It links the Nix store of the machine that built
it, so run it there (or where that store path exists). For another host, build what the release
publishes, from your commit:

- **`just image`:** the image, `target/image/salsa-0.2.0-linux-arm64.tar.gz` (about 52 MB), for the
  architecture of the machine that built it (`arm64` on aarch64, `amd64` on x86_64). Copy it to the
  Docker host and load it there (a host's `uname -m` of `aarch64` takes the `arm64` image, and
  `x86_64` the `amd64` one):

  ```sh
  docker load -i salsa-0.2.0-linux-arm64.tar.gz
  ```

  It is `merameclabs/salsa:0.2.0` and `merameclabs/salsa:latest` there, the published image's name,
  so [Salsa in a container](#salsa-in-a-container)'s commands run it as written. A `docker pull`
  of the published image would replace it.
- **`just bundle`:** the release binary's files in `target/quick-start/`, `salsa-linux-ARCH.tar.gz`
  and `SHA256SUMS`, which install as [The release binary](#the-release-binary) says.

**On x86_64,** `just release` builds for `x86-64-v3` (AVX2), so that `salsa frame`'s Progressive
decode can use AVX2. For an older CPU, `just release_x86_cpu=x86-64 image` (or `bundle`, or
`release`) builds for any x86_64.

**Both architectures:** each recipe builds for the machine it runs on, so build once on an
aarch64 machine and once on an x86_64 one, from the same commit. With `SALSA_COMMIT` set to the
commit's hash, `salsa version` in each image names it.

**The video codec, and a licensing note.** Salsa compiles libaom into the binary, for desktops
as AV1 video. libaom is under the BSD 2-Clause licence with the Alliance for Open Media Patent
License 1.0; both texts are in `NOTICE` and in `THIRD-PARTY-NOTICES`. `just release`, `just image`
and `just bundle` build no H.264 encoder or decoder.

Salsa's own H.264 is a cargo feature, off by default. In the dev shell:

```sh
just web-build
cargo build --release --locked -p salsa --features h264
```

That build also compiles OpenH264 from source. It makes desktops' video as H.264 for a browser
that doesn't decode AV1, and it takes `[rdp] h264_decoder = "openh264"`, with which `salsa frame`
decodes an RDP host's H.264 for a `full` session. Cisco's statement of royalty coverage is about
the OpenH264 binaries Cisco distributes, and a build from source is not one of them: the feature
is for an operator who has decided the H.264 licensing question for themselves
([Video (V)](../homelab.md#video-v)). `just web-build` comes first so that the binary carries the
web client, as `just release`'s does; `salsa version` says whether it does.

With `[gpu]`, NVIDIA's driver (NVENC) encodes desktops' video as H.264 for the browsers that
decode it. A Windows host's AAC sound is relayed as the host sent it, not encoded or decoded by
Salsa; Opus is the sound otherwise.

## First run

What `salsa serve` takes, as the release binary's service or a build of yours runs it. The
container runs the same command with the image's flags, and takes a config of yours as [For
others](#for-others-a-name-and-a-certificate) mounts it: what is said here of the first-run link
and the config holds there too.

Salsa needs a **state directory** (mode 0700; `salsa serve` makes what it needs inside). It can
start with nothing else, and be set up from the browser:

```sh
salsa serve --listen 0.0.0.0:8443 --public-url https://salsa.home.example:8443 \
  --state-dir /var/lib/salsa
```

While the server has no admin, it writes one line to stderr as it starts, the **first-run link**:

```text
salsa serve: first run: open https://salsa.home.example:8443/app/setup#code=K7QM-3XPA-9VHT-2DWR-6NBE to make the first admin
```

Open it, give your email and name, and make a passkey: you are the server's first admin, a local
account that signs in with passkeys, and home lists what is left to set up. The code is new at
each start and is never logged or stored; a `salsa user grant EMAIL admin` closes first run
instead, for a server set up from the CLI. [First run and people](../homelab.md#first-run-and-people)
has the details.

The **config file** (`--config`) is optional. Every table in it is optional too, `[oidc]` included:
without an identity provider, people sign in with passkeys alone. `[admin] roles` is `["admin"]`
when the config has no `[admin]` (and with no config at all); a config's `[admin]` replaces it. A
config with an identity provider:

```toml
[oidc]
issuer = "https://id.home.example"
client_id = "salsa"
client_secret_file = "oidc-secret"   # relative to this file

[tls]
cert_file = "salsa.crt"
key_file = "salsa.key"               # mode 0600

[dialer]
allow_loopback = false               # true only for targets on Salsa's own host

[admin]
roles = ["admin"]                    # users and service principals with one of these roles
                                     # manage targets, secrets and people in the app; 1-16
                                     # roles; ["admin"] when the table is absent
```

Register Salsa with the provider with the redirect URI
`https://salsa.home.example:8443/auth/oidc/callback`. Then:

```sh
salsa serve --listen 0.0.0.0:8443 --public-url https://salsa.home.example:8443 \
  --state-dir /var/lib/salsa --config /etc/salsa/salsa.toml
```

It prints one JSON line on stdout when it listens,
`{"event":"listening","url":…,"swp":…,"webtransport":…,"pid":…,"version":"0.2.0"}`, and logs to
stderr. `--public-url` is the URL people use; its host must be a name, not an
address. It is `https`, but for one case: `http://localhost[:PORT]` with a loopback `--listen`
(`127.0.0.1:8443`), as [the quick start](../../README.md#quick-start) runs it. Then Salsa serves
plain HTTP to this machine alone, with no certificate (browsers count `http://localhost` as secure,
so passkeys work), refuses `[tls]`, and names its cookies `salsa_session` without `Secure`, which
Safari would drop there. A browser elsewhere reaches it through `ssh -L`. Run it as a service
as [The release binary](#the-release-binary) does.
`salsa serve` also takes its sockets from systemd (socket activation). Add a `salsa.socket` unit with
`ListenStream=` set to `--listen`'s address, and `ListenDatagram=` on the same address for
WebTransport. systemd then holds the port while `salsa serve` is stopped, and nothing else can take
it. `salsa serve` serves on those sockets and doesn't bind its own. When the socket listens on an
address other than `--listen`'s, `salsa serve` refuses to start and names both addresses.

One flag is for developing the web client only: `--web-root DIR` serves a Vite build from DIR
instead of the client built in (the MCP live view's file, `mcp-app/live-view.html`, is read from
DIR too, and never served as a page). A DIR with no `app/index.html` (an older build, of the old
page alone) serves no app: `/` answers 503 and says so. You never need it to run Salsa.

## Terminals: SSH targets

Salsa keeps no key for a target. Each session logs in with a short-lived SSH certificate signed
by Salsa's user CA, for the principal `NAME/USER` (the target's name and its account).

1. Print the CA on the Salsa host:

   ```sh
   salsa ca show --state-dir /var/lib/salsa
   ```

2. On each SSH host, trust it and list who may log in as each account, in `sshd_config`:

   ```
   TrustedUserCAKeys /etc/ssh/salsa_user_ca.pub
   AuthorizedPrincipalsFile /etc/ssh/principals/%u
   ```

   with the CA's line in the first file, and `db01/alice` in `/etc/ssh/principals/alice`.
   An admin adding the target in the app finds all three in its form, under **User**, each with
   **Copy**: the CA's line, the principal and the two lines (`admin_ssh_user_ca_get` in the API).
3. Add the target, pinning its host key (or trusting a host CA with `--host-ca FILE`), with the
   roles that may use it:

   ```sh
   salsa target add db01 --host db01.lan --port 22 --user alice \
     --host-key SHA256:R5rP/6FhSz8C0UPf7ZfNM2/KxLPVSQBgzSlJvvO4kIg --role ops --state-dir /var/lib/salsa
   ```

[Targets and certificates](../homelab.md#targets-and-certificates) has the details; passwords,
one-time codes and sudo are in
[Passwords, one-time codes and sudo](../homelab.md#passwords-one-time-codes-and-sudo).

## Desktops: VNC and RDP targets

A desktop's password lives in Salsa's vault, bound to its target. Values come from stdin and are
never printed. Add the target, then its password:

```sh
salsa target add lab-vnc --kind vnc --host 10.0.0.5 --port 5900 --password-ref lab-vnc-password \
  --role ops --state-dir /var/lib/salsa
salsa secret set lab-vnc-password --target lab-vnc --state-dir /var/lib/salsa
```

An RDP target also names its account, and pins its server's TLS certificate (`--cert-sha256`,
the SHA-256 of its DER): nothing is trusted on first use. To find the pin, add the target with 64
zeros and probe it. `salsa rdp probe` stops at the certificate, before anything of the login is
sent, and says what the server presented:

```sh
salsa target add win1 --kind rdp --host 10.0.0.6 --port 3389 --user alice --password-ref win1-password \
  --cert-sha256 "$(printf '%064d' 0)" --auth ntlm --role ops --state-dir /var/lib/salsa
salsa secret set win1-password --target win1 --state-dir /var/lib/salsa
salsa rdp probe win1 --seconds 1 --state-dir /var/lib/salsa
# salsa rdp probe: certificate_mismatch: … it presented 9f2c…41ab
```

That is a standalone host's local account, which logs in with NTLM (`--auth ntlm`). Check the pin
against the host, add the target again with `--replace` and `--cert-sha256` set to it, and probe
again: it reports the desktop and writes a PNG of it.

A host in an Active Directory domain logs in with Kerberos, Salsa's default: add it with its realm
and KDC, a KDC over TCP or a KDC proxy with its certificate's pin (see [RDP
credentials](../homelab.md#rdp-credentials)):

```sh
salsa target add win2 --kind rdp --host win2.corp.example --port 3389 --user alice \
  --password-ref win2-password --realm CORP.EXAMPLE --kdc https://dc1.corp.example/KdcProxy \
  --kdc-cert-sha256 "$KPIN" --cert-sha256 "$PIN" --role ops --state-dir /var/lib/salsa
```

The probe logs in with NTLM targets only for now (it can't reach a KDC yet), so find a Kerberos
host's pin by probing it as an `--auth ntlm` target with the 64 zeros, then add it again with
`--replace`, its realm, its KDC and the pin; or read it from the host's `Cert:\LocalMachine\Remote
Desktop`. The probe stops at the certificate before any login, so this works with NTLM turned off
in the domain.

[VNC desktops](../homelab.md#vnc-desktops), [RDP desktops](../homelab.md#rdp-desktops) and
[Probing a host](../homelab.md#probing-a-host) cover what each supports.

An SSH or VNC host reachable only through an HTTPS front (an E2B sandbox's ports, say) is added
with `--url wss://HOST[:PORT]/PATH` in place of `--host` and `--port`: Salsa speaks SSH or VNC
inside the WebSocket, as websocat and websockify serve them. `--header NAME=SECRET_REF` adds a
header to the upgrade from a vault secret bound to the target (E2B's
`e2b-traffic-access-token`), and `--cert-sha256` pins the front's certificate (else it must be
publicly trusted):

```sh
salsa target add e2b-desk --kind vnc --url wss://6080-SANDBOXID.e2b.app/websockify \
  --header e2b-traffic-access-token=e2b-token --role ops --state-dir /var/lib/salsa
salsa secret set e2b-token --target e2b-desk --state-dir /var/lib/salsa
```

Agents may also bring sandboxes of their own, registered for themselves alone, but only where the
config's `[sandboxes]` allows: its `domains` (such as `*.e2b.app`) and `cidrs` are where a
sandbox may be, and `max_ttl_s` the longest it may stay. Without it, agents can't. The dialer
resolves each sandbox's host when a session opens and refuses any address outside the lists, a
listed name at a private address included. See [WebSocket targets and
sandboxes](../homelab.md#websocket-targets-and-sandboxes).

### A computer with no inbound port: the Salsa client

A computer that Salsa can't dial (behind NAT, or with every inbound port closed) runs the Salsa
client, `salsa-client`, which dials out to Salsa over HTTPS and offers the computer's own VNC
server through that link. People and agents then open it as any VNC desktop, under the same roles,
policy and recording. On Linux the computer needs a VNC server listening on its loopback address,
such as `x11vnc -localhost -display :0 -forever -shared`: the client reaches `127.0.0.1:5900`
unless `--vnc HOST:PORT` says otherwise. On Windows the client needs none: it offers the computer's
own screen (the primary monitor), keyboard and mouse itself (`--vnc builtin`, its default there),
with nothing listening on a port.

Salsa serves the client's builds from a directory the config names, as
`/download/salsa-client-OS-ARCH` (`salsa-client-linux-x86_64`, `salsa-client-linux-aarch64`,
`salsa-client-windows-x86_64.exe`). `just client-downloads DIR` puts this machine's architecture's
build there: a release build, stripped, that runs on any Linux with glibc 2.34 or newer (Ubuntu
22.04, Debian 12, RHEL 9 and Amazon Linux 2023 on), with nothing of Nix's; and the Windows build,
cross-built here (`just client-windows`), which runs on Windows 10, Server 2016 and newer with
nothing installed. Beside the builds it puts `LICENSE`, `NOTICE` and `THIRD-PARTY-NOTICES`: the
client's licence, and the notices and licence texts of what it is built from. Whoever downloads a
build has them too: the server serves its own copies at `/licences/LICENSE`, `/licences/NOTICE`
and `/licences/THIRD-PARTY-NOTICES`, to anyone, as it serves the download; the app links to them
beside each download, and `salsa-client licences` prints the ones built into the client.

```toml
[client]
downloads = "/opt/salsa/downloads"
```

With no such table, Salsa offers the builds that came with it: the quick start and the container
image carry the Linux build of their own architecture and the Windows one (in `share/salsa-client`,
beside the binary's `bin`).

In the app, an admin adds a target under **Connections** with **vnc** and **Connect over: Salsa
client**. Saving it opens its editor at **Its computer**: **Make an enrolment code** shows the
code, the download links, and the command to run on the computer, with Salsa's URL, the code and
`--pin`, the SHA-256 of Salsa's certificate, which the client trusts besides the web's certificate
authorities. The code works once, for an hour. Once the computer runs it, the editor says the
computer enrolled and its client is connected, and the Connections list's pill says **Client
connected** (or **Not enrolled**, or **Client offline**). The CLI does the same:

```sh
salsa target add desk --kind vnc --client --role ops --state-dir /var/lib/salsa
salsa target code desk --state-dir /var/lib/salsa   # the code, and the command to paste there
# on the computer:
curl -fLo salsa-client https://salsa.example.com/download/salsa-client-linux-x86_64
chmod +x salsa-client
./salsa-client enrol https://salsa.example.com CODE --pin SHA256 --service
```

`salsa target code` prints the last line whole, with the address and the pin the server wrote in its
state directory (`served.json`) as it started. A server that only `http://localhost` reaches, or a
state directory no server has started on, is said in its place.

(`curl` refuses a certificate that Salsa made, as the web's authorities don't know it: give it that
server's `ca.pem` with `--cacert ca.pem`, or download the client in a browser and copy it over.)

**On Linux, `--service` keeps the client running.** Without it, it ends with its terminal and doesn't
come back when the computer restarts. On a computer that is enrolled already, `./salsa-client run
--service` does the same, with no new code. It needs systemd, and copies itself to where it stays, so
the download can be deleted:

- **As yourself,** it is a service of yours, `salsa-client`, run from `~/.local/share/salsa-client/`.
  It stops when you log out and starts when you log in, unless your user lingers (`sudo loginctl
  enable-linger "$USER"`, which it tells you and doesn't do): then it runs from the computer's start.
  `systemctl --user status salsa-client` shows it, and `journalctl --user -u salsa-client` its log.
- **As root** (`sudo ./salsa-client enrol … --service`), it is a service of the computer's, run from
  `/usr/local/bin/` at each start, whoever is logged in; the same commands without `--user`.

It starts again whenever it fails. When the computer is removed in Salsa, the client stops and takes
its service away. The VNC server it reaches is yours to start with the computer.

On Windows, as the account whose desktop Salsa is to reach, in PowerShell:

```powershell
curl.exe -fLo salsa-client-windows-x86_64.exe https://salsa.example.com/download/salsa-client-windows-x86_64.exe
.\salsa-client-windows-x86_64.exe enrol https://salsa.example.com CODE --pin SHA256
```

Or open the downloaded program: it asks for the command the app shows, to paste there.

**What Windows says of the download.** The client isn't signed with a publisher's certificate, so
Windows doesn't know it. `curl.exe`, as above, meets none of these; a browser's download does:

- **Edge** says it "isn't commonly downloaded" and keeps it only when told to. Point at it in
  Downloads, open its **...** menu, choose **Keep**, then the arrow beside **Delete**, and **Keep
  anyway**. The dialog gives its publisher as Unknown. With Salsa's own certificate, Edge first
  says "Your connection isn't private".
- **Windows** may show "Windows protected your PC" when it is opened: **More info**, then **Run
  anyway**. Microsoft Defender may hold it for a scan of some seconds first.
- **Smart App Control**, on some Windows 11 computers, blocks programs it doesn't know however they
  came, and has no exception for one program. Use RDP there, or turn it off for the whole computer
  (Windows Security, App & browser control) if you accept that.

Check that the file is the one your server gives before you allow it: `Get-FileHash
salsa-client-windows-x86_64.exe` in PowerShell prints its SHA-256, to compare with `sha256sum` of
the file in the server's `[client] downloads`.

`salsa target code` prints the pin of the certificate the server has, `[tls]`'s too, as the app does.
Leave `--pin` out for one that the web's authorities sign.

The client keeps its enrolment in `~/.config/salsa-client/client.json` (0600), or on Windows in
`%APPDATA%\Salsa\client.json`; `salsa-client run` connects with it again after a restart, and
`salsa-client run --vnc HOST:PORT` saves a VNC server that moved (no new code needed). On Windows
`enrol` also keeps a copy of the client in `%LOCALAPPDATA%\Salsa` and names it under
`HKCU\Software\Microsoft\Windows\CurrentVersion\Run` (**Salsa client**), so that it starts,
minimized, at each logon of that account, and offers that account's desktop. With nobody logged on
it doesn't run. While a session of it is open, the computer doesn't lock for being idle (the
screen saver's lock, the machine inactivity limit): a session quiet for 30 s gets a pointer move of
no distance, which Windows counts as input. A lock that doesn't wait for that (Windows key+L, a
policy, `LockWorkStation`) can't be undone through a client enrolled this way, since it runs in the
account's session and Windows' sign-in prompt is on a desktop it can't send input to: people see
the lock screen, or, while a screen saver that locks runs (on a desktop of its own, which the client
can't read either), the last picture a session had before it (black, when none was open), and
someone unlocks it at the computer itself. The same goes for the prompt that asks to allow a
change (User Account Control): neither a person nor an agent sees it or can answer it. The picture
says so over itself: that Windows shows a screen Salsa can't, and to answer it at the computer.
Enrol with `--service` (below) where agents install programs or change the computer's settings. `--vnc builtin` is Windows' alone:
elsewhere the client refuses it before it uses the code.

**As a Windows service.** Add `--service` to the command and run it as an administrator (in a
PowerShell opened with **Run as administrator**), and the client runs as the Windows service
**Salsa client** (`SalsaClient`) instead, as LocalSystem, from each start of the computer:

```powershell
.\salsa-client-windows-x86_64.exe enrol https://salsa.example.com CODE --pin SHA256 --service
```

It then serves whoever is at the computer's console, and the screens Windows keeps from an
account's programs: the sign-in screen before anyone has logged on, the lock screen, and a screen
saver that locks. **Send Ctrl+Alt+Del** in the session's menu (or an agent's `key
ctrl+alt+Delete`) reaches Windows as the real one, so a person or an agent unlocks a locked
computer through Salsa: the lock screen, Ctrl+Alt+Del, the password, the desktop. The session
follows the console: signing in to an account that is still signed in from elsewhere (over RDP,
say) shows that account's desktop a second or two later, and when its person signs in over RDP
again, Windows gives them the desktop and the session shows the sign-in screen. The client never
moves anyone itself, but Windows gives an account one desktop, so signing in at the console as
someone who is at work over RDP takes it from them. To send Ctrl+Alt+Del, the
install sets the policy that lets services send Ctrl+Alt+Del (`SoftwareSASGeneration`, keeping any
value that allows it already) and copies the client to `%ProgramFiles%\Salsa`, where only
administrators write. The enrolment is kept in `%ProgramData%\Salsa\client.json`, which only the
system and administrators may read, beside the service's log (`client.log`). Run again with a new
code, the command replaces the enrolment and the program; a refused code leaves the service running
as it was. It takes the place of the account's start at logon: the service serves that account's
desktop too. Removing the target deletes the service, as it deletes the Run value otherwise; the
program stays in `%ProgramFiles%\Salsa`.

Removing the target ends its sessions and the client's link: the client deletes its enrolment (on
Windows, its start at logon too) and exits 3. So does saving it with an address in place of its
client (another **Connect over** or kind in the editor, which asks first, or `salsa target add
--replace` with `--host`). A computer that enrols with a new code takes the target, and shuts out
the computer enrolled before (making the code alone shuts out nothing).

**Its terminal.** The same client also carries a shell, over the same link, from the computer's
own sshd: add an **ssh** target with **Connect over: Salsa client** and, as its **Computer**, the
name of the vnc target that enrolled it. No second enrolment, and no inbound port. Salsa logs in
as to any ssh target, with certificates from its user CA (`salsa ca show`) for the principal
`NAME/USER`, so the computer's sshd trusts that CA as any target's does; the host key is trusted
by its pin alone, which `ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub` prints on the
computer. The client reaches `127.0.0.1:22` unless `--ssh HOST:PORT` says otherwise, and `--ssh
off` offers no shell (`salsa-client run --ssh …` saves a change, as `--vnc` does). Removing the
vnc target, or giving it an address, ends the terminal's sessions too.

```sh
salsa target add desk-sh --client-of desk --user alice --host-key SHA256:… --role ops \
  --state-dir /var/lib/salsa
```

### When Salsa's certificate is replaced

An enrolled client trusts Salsa by the certificate it was enrolled with, its `--pin`, and follows it
to the next one by itself:

- **Salsa's own certificate** (with no `[tls]`) and `salsa cert`'s are renewed while it serves, and
  your own is replaced by you: put the new files in place and restart Salsa, or reload it. Either way
  the server tells each client over the link the client already trusts, and the client then trusts
  the new one alone: `this client trusts … from now on, and no longer …`.
- **A computer that was off** follows when it comes back, for 90 days after the change (or until 30
  days past the old certificate's end, if that is sooner). Salsa keeps the old certificate that long,
  in `tls/clients/`, and shows it to such a client alone.
- **A computer that was off for longer** isn't let in and sends nothing. Its log says `the server
  shows the certificate …, not the one this client trusts`. Make it a new code (its connection,
  **Make an enrolment code**) and run the command there; it stays the same connection.
- **Let's Encrypt's, or another public authority's,** is trusted as a browser does, and its renewals
  need nothing. A client enrolled before with a pin moves to one by itself. From a public
  authority's to one of your own, enrol again.
- **If the certificate's key leaked,** replace it, and enrol again with a new code each computer that
  was off since: until such a computer reaches Salsa again, whoever has the old key and controls its
  network can pose as Salsa to it.

A client older than this feature doesn't follow: let it [update](#updating-a-fleets-clients) before you
replace the certificate, or enrol it again after. Replace a certificate before it ends; a client
trusts it for 30 days more, and no longer.

### Enrolling many computers

For a fleet, one **enrolment key** enrols every computer, with the same command on each, fit for a
script or a software-distribution tool: no target is added and no code made for each. An admin
makes the key for a folder (**Folders**, under [People and roles](#people-and-roles)): each
computer that enrols with it becomes a client target named from its host name, in that folder,
under the folder's grants. The key says
what the computers offer (`--offers desktop`, `shell` or `both`, from one enrolment), how many it
enrols (`--cap`, 100 unless given), how many a minute (`--per-minute`, 60), when it ends
(`--expires`, `7d`), and whether each computer waits for an admin (`--admit`). It is shown once,
with the whole command for each computer, the server's address and pin in it, as a code's is:

```sh
salsa target key add floor-3 --offers both --shell-user ops --cap 500 --state-dir /var/lib/salsa
salsa target key list --state-dir /var/lib/salsa            # each key: folder, maker, enrolled
salsa target key revoke ek-… --state-dir /var/lib/salsa     # no computer enrols with it now
```

**Names.** A computer's target is its host name's first part, lowercased: `PC-0417.corp.example`
is `pc-0417`. A second computer of the same name gets `pc-0417-2`, the next `pc-0417-3`, and so
on; a name is cut to leave room for those and its shell's (63 characters at most). With a shell,
its target is `NAME-shell` (`pc-0417-shell`), an ssh target through the computer's client, as
above. A host name that can't name a target (an `_` in it, say) is refused on the computer, before
anything is sent: `--name NAME` gives it another.

**On Linux**, as root, so that the client can write the shell's principal for the sshd (the
computer's sshd trusts Salsa's user CA, `salsa ca show`, with `TrustedUserCAKeys`, and reads
`AuthorizedPrincipalsFile /etc/ssh/salsa_principals/%u`):

```sh
curl -fLo /usr/local/bin/salsa-client https://salsa.example.com/download/salsa-client-linux-x86_64
chmod +x /usr/local/bin/salsa-client
mkdir -p /etc/ssh/salsa_principals
salsa-client enrol https://salsa.example.com --key sek_… --pin SHA256 \
  --principals /etc/ssh/salsa_principals/ops --service
```

The client sends the pin of the sshd's host key, from `/etc/ssh/ssh_host_ed25519_key.pub` unless
`--host-key PIN|FILE` names another, and adds `pc-0417-shell/ops` to the `--principals` file.
Without `--principals` it prints that line, for you to add. `--service` runs it from now on and at each
start of the computer; the same command again keeps the enrolment, and leaves the service running.

**On Windows**, in PowerShell as the account whose desktop Salsa is to reach (`--ssh off` unless
the computer runs Windows' OpenSSH server, whose host key is in `%ProgramData%\ssh`). With
`--ssh off` a key that offers both enrols the computer's desktop alone, so one key serves a fleet of
Linux and Windows computers; a key that offers only the shell refuses it (16):

```powershell
curl.exe -fLo salsa-client.exe https://salsa.example.com/download/salsa-client-windows-x86_64.exe
.\salsa-client.exe enrol https://salsa.example.com --key sek_… --pin SHA256 --ssh off --no-run
Start-Process -WindowStyle Minimized "$env:LOCALAPPDATA\Salsa\salsa-client.exe" run
```

`--no-run` exits once enrolled; without it, `enrol` connects and keeps running. On Windows it
starts at each logon of the account either way.

**Run again**, the same `enrol` on a computer that is enrolled with that server (a boot script, a
deployment tool's next run) sends nothing: it says which target it is, exits 0 (or, without
`--no-run`, connects as that target), and never makes a second one. To enrol a computer again (into
another key's folder, say), remove its enrolment file first: the `saved in` path `enrol` printed
(`~/.config/salsa-client/client.json`, root's `/root/.config/…`; on Windows
`%APPDATA%\Salsa\client.json`). A computer removed from Salsa deletes that file itself, and enrols
again at the next run.

**Exit codes**, so a script can tell each way it failed: 0 enrolled, 1 another error (the
server unreachable, say), 2 a usage error, 10 no such key, 11 the key was revoked, 12 it ended,
13 it is at its cap, 14 its rate (the client waits that out for up to `--wait` seconds, 300 unless
given, before it gives up, as it waits out a server whose store is busy for a moment), 15 a host name that can't name a target, 16 no host key for a key that
offers the shell (or `--ssh off` for a key that offers only the shell). Each prints why.

**A leaked key** enrols at most its cap, and no more than its rate a minute; each server works on
at most 16 enrolments at once and answers the rest "try again", so a flood leaves it answering
everyone else. Revoke it: no computer enrols with it from then on, and those it enrolled stay.

**Admission.** With `--admit`, each computer waits: it is enrolled and its client connects, but
nobody may open it, admin or not, until an admin admits it. `salsa target waiting` lists them,
`salsa target admit NAME` puts it (and its shell) in the key's folder, and `salsa target refuse
NAME` removes its targets: its client is told so, deletes its enrolment and exits 3. An admin does the
same in the app: Connections' **Enrolment keys** makes, lists and revokes keys, and a waiting
computer's row has **Admit** and **Refuse** ([the admin's guide](admin.md#enrolment-keys-many-computers-at-once));
so does the admin API (`admin_client_key_list`, `admin_client_key_make`, `admin_client_key_revoke`,
`admin_client_waiting_list`, `admin_client_admit`, `admin_client_refuse`).

Each enrolment is in the audit log as `client.enrolled`, with the computer's host name, the key's
id, its folder and its shell; making and revoking a key are `client_key.made` and
`client_key.revoked`, and an admission `client.admitted` or `client.refused`.

**How many a server holds.** An idle client's link costs a server about 40 kB of memory and
almost no CPU, and nothing of its store while it is idle; it is one open file. The server raises
its own limit of open files to the most the system allows it (systemd's default for a service is
524,288), so set `LimitNOFILE=` in its unit only to go past that. When a server restarts, its
computers come back over a few seconds, each after a wait of its own, and the server links them a
few at a time, so that people signing in meanwhile are answered: on a small machine 5,000 were all
back within 5 s ([the scale report](../reports/scale.md) has the numbers).

### Updating a fleet's clients

A computer's Salsa client updates itself from its server once you turn updates on:

```sh
salsa target updates set on --state-dir /var/lib/salsa
salsa target updates show --state-dir /var/lib/salsa
```

With the container image and the quick start that is all: the client's builds come with Salsa, which
signs them itself, so each update of the server brings the fleet its clients. In a container it is
`docker exec salsa salsa target updates set on`. A `[client] downloads` folder of your own takes the
place of those, and you sign each build in it, as below. Each client learns over its link that the server offers
another build, fetches it from the server (`/download/salsa-client-linux-x86_64`), checks that its
SHA-256 is the one offered and that the server's key signed it, and, once no session of its is open,
runs it on trial: the new build links, and only then takes the old one's place (the process goes on
as the new program, the same process to systemd). Nobody visits a computer, and no open session is
cut: a computer with one takes the build after it closes.

**Builds of your own,** in `[client] downloads`:

```sh
just client-downloads ~/salsa-builds                # or the folder the new builds are in
salsa target updates sign ~/salsa-builds/salsa-client-linux-x86_64 --state-dir /var/lib/salsa
cp ~/salsa-builds/salsa-client-linux-x86_64.sig /srv/salsa/downloads/
cp ~/salsa-builds/salsa-client-linux-x86_64 /srv/salsa/downloads/
```

`sign` writes `salsa-client-linux-x86_64.sig` beside the build, with the instance's client build
key (derived from its instance key, so every node of a cluster signs alike, and none keeps a file of
it), and records that key's public half, which each client keeps from its first link. Sign each
build before it is in `[client] downloads`, and copy its `.sig` there before it: a build the key
didn't sign (none, an old `.sig`, another server's) is refused by the clients offered it, which
stay on their build and log why, and halts it. With updates on, a build copied there before its
`.sig` may be offered in between, and halted.

**On, off, or a share.** `set on` offers each system's build to two computers first, and to the
rest once one of them linked on it; every idle client is on it within a minute or two after that.
`set 10%` lets no more than a tenth of each system's computers take it (counting those on it
already; with fewer than ten, none of them, which `set` and `show` say); `set 30%` moves it on,
then `set on` finishes. `set off` (the default) offers nothing, and a client keeps the build it
has: one that fetched a build and waits for its session to end drops it, and runs on as it is.

**A build that fails.** A client that can't take a build (its signature doesn't hold, or the new
build doesn't link within a minute: it exits at its start, say) stays on, or goes back to, its own
build, links again, and tells the server, which offers that build to no client from then on, on any
node: `show` says `halted: SHA256 (pc-0417 couldn't take it, …: why)`, and the audit log has
`client.update_failed`. Put a good build in its place and sign it, then `set on` (or a share)
again: choosing again lifts the halt.

**What runs where.** `show` counts the fleet's computers by system, version and build, as each
client said as its link last opened (`--json` for a script). A client replaces its own file, so
it needs to be able to write its folder: `/usr/local/bin` for a client run as root, as above. On
Windows, the client that starts at logon (its copy in `%LOCALAPPDATA%\Salsa`) updates the same way:
the new build starts as a new process, and the old one exits. A client older than updates, and the
Windows service (`--service`), say nothing of their build and are offered none: replace those by
hand, once.

## People and roles

People are whoever signs in, through the identity provider or with a passkey; a role gives them
the targets that have it. An admin manages them in the app's **Users** (their roles, and turning
someone off, which ends their sign-in and every session they and their agents have open), invites
someone with no identity provider (a link, used once, that makes their account with a passkey), and
sees each role's holders in **Roles**, where a role is granted to an email before anyone has signed
in with it ([First run and people](../homelab.md#first-run-and-people)). The CLI changes the same
grants:

```sh
salsa user grant alice@example.test ops --state-dir /var/lib/salsa
```

They sign in at the public URL with the provider, and may then add a passkey
([Passkeys](../homelab.md#passkeys)). `salsa user revoke` takes a role away at the next request.

**Folders.** Targets can be put in a tree of folders, as Guacamole's connection groups are, and a
role granted on a folder gives its holders every target in it and in the folders below it:

```sh
salsa target add db01 --host db01.lan --port 22 --user alice --host-key SHA256:… \
  --group floor-3/east --state-dir /var/lib/salsa
```

`--group` makes the folder, and its parents, if they aren't there. In the app, an admin manages
them in Connections: New folder makes one in the folder browsed, each folder's menu sets its Roles,
renames, moves or removes it (one that holds anything is removed only once the dialog has said
what, and its connections go to its parent), and a connection's editor puts it in a folder (its
Folder field). People browse their folders on Targets and search inside one, and the task box's
picker says each target's folder. The same are the admin API's (`/api/v1/admin/target-groups`, in
the [API's document](../../api/openapi.json)), as is putting a target in one (`POST
/api/v1/admin/targets/NAME/group`), and `GET
/api/v1/targets?group=floor-3&deep=true` lists a folder's targets. A target moved out of a folder,
or a folder's role taken away, ends the sessions that only it allowed, as a role taken from a
person does. A per-action policy names a target's folder as `resource.group`, or a folder with
everything below it as `resource.groups.contains("floor-3")`.

A role `[admin] roles` lists (`admin` by default) makes its holders admins, who manage the targets
and their secrets in the app instead of with `salsa target` and `salsa secret`, and its people:
[Connections in the app](../homelab.md#connections-in-the-app).

**Targets and secrets from another machine.** `salsa target add`, `list` and `remove`, and `salsa
secret set`, `list` and `remove`, also work on a running server from anywhere, through its admin
API: give `--agent-file FILE` in place of `--state-dir`, the agent file of a service principal that
holds an admin role ([Setting it up](../homelab.md#setting-it-up), step 7, says how to make one).
Scripts that provision targets from an inventory (Ansible, Terraform's `local-exec`) run them where
they run:

```sh
salsa principal add inventory --jwk inventory.jwk --role admin --state-dir /var/lib/salsa  # once, on the server
salsa target add db01 --host db01.lan --port 22 --user alice --host-key SHA256:… --role ops \
  --agent-file inventory.json
printf %s "$DB01_PASSWORD" | salsa secret set db01-password --target db01 --agent-file inventory.json
salsa target list --json --agent-file inventory.json   # the admin API's list, every page
```

The flags and their checks are the same; the server checks again, applies the change, and audits it
as the principal. A principal without an admin role is refused (`salsa target: forbidden: you aren't
an admin of this server: …`, exit 1), as is an add of a name that is taken, unless `--replace`.
Over HTTP, `--json` prints the admin API's answers (`admin_target_list` and `admin_secret_list`,
`{"items":[…],"next_cursor":null}`), `target remove` doesn't list the secrets it unbound, and
`secret set --typeable` isn't taken: set a typeable secret on the server.

**Admins who can't do everything.** For a team, give the two halves of an admin's work to
different people:

```toml
[admin]
roles = ["admin"]            # admins: everything
sysadmin_roles = ["ops"]     # sysadmins: the settings, and nothing an auditor reads
approver_roles = ["approve"] # approvers: confirm others' agents' actions held for an approver

[recording]
auditor_role = "auditor"     # auditors: read everything, change nothing (the default name)
```

A **sysadmin** (a person or a service principal) has the admin's pages and the admin API
(connections, secrets, people, agents, the policy), and no more of the recordings, the audit log,
the live sessions or another's session than anyone has. An **auditor** (a person) reads every
recording, the audit log and the live sessions, and changes nothing. An **approver** (a person)
confirms or declines the agents' actions a policy holds with `@hold("approver")`, and every
action held of a service principal's, but never their own agents' ([the admin's
guide](admin.md#approvers)). An **admin** does all three, and
alone gives or takes away a role of these four kinds, in the app, the API or an invitation: a
sysadmin can't make themselves, a colleague or a service principal an admin or an auditor, nor
turn one off or remove one. `salsa user grant`, on the server's host, grants any role. A role is one kind at
most: the server refuses to start, with the reason, when a role is in two of `[admin] roles`,
`[admin] sysadmin_roles`, `[admin] approver_roles` and `[recording] auditor_role` (an admin
already reads what an auditor does, and is an approver). Roles shows each role's kind.

**Step-up.** An admin's risky changes in the app (the agents' policy, a secret of the vault, a
person's roles or account, removing a person, a role granted to an email, an invitation, a
service principal) need a
passkey the admin used in the last 10 minutes. Signing in with a passkey counts; signing in through the
identity provider doesn't, so the app asks: **Confirm it's you**, then the browser's passkey
prompt, then the change is made. An admin with no passkey is sent to Preferences to add one first
(within 10 minutes of signing in). Service principals (their own keys) are never asked, nor is
anything that stops or ends something (killing an agent, ending a session).

Seeing someone else's screen needs the same passkey, of an admin and of an auditor: playing a
recording that isn't theirs (its list and its details show without one), **Watch** on a person's
or an agent's session in Live sessions, and the pictures of the screens there, which read **Needs
your passkey** until **Confirm it's you**. What the passkey opened stays open to that sign-in for
an hour: a recording plays on, a watch joins again after a reload and plays its session's
recording (a person's or an agent's) and reads the lines its terminal skipped (an agent's
terminal job's are in the recording of its watch session, which whoever watched it first
opened), and Live's pictures keep coming; another recording or
another watch asks again once the passkey is more than 10 minutes old. A person's own sessions
and recordings and their agents' never ask. Nor does joining a session its owner shared with them
(they may use its target, as anyone it is shared with must), or reading the lines that watch
skipped; its picture in Live, its recording and an unlisted watch of it are an admin's to see,
and ask. The audit log has each confirmation (`step_up.confirmed`) beside what it opened
(`recording.played`, `session.watched`). To turn it all off:

```toml
[admin]
step_up = false
```

## Using it in the browser

[Using Salsa](user.md), the user's guide, walks a person through the app, and [Administering
Salsa](admin.md), the administrator's guide, an admin from first run to people with roles.

Salsa's web application, the app, is at `/app/`, and the server's root (`https://NAME/`) opens it:
sign in, search the targets a person's roles give them and open a terminal or a desktop, from the
keyboard alone if you like, in a light or dark theme
([The web application](../homelab.md#the-web-application)). A link the old page gave out (a
confirmation's `/?confirm=…`, a join link's `/?join=…`) opens the same thing in the app.

- **The transport:** a session's details (its Session menu's Details) say `Transport: WebTransport`
  where UDP gets through, and `Transport: WSS` (a WebSocket) otherwise, a quarter of a second
  later.
  Browsers try only the first address of a name for WebTransport: use a name that resolves to an
  address Salsa listens on ([WebTransport](../homelab.md#webtransport)).
- **Desktops** come as AV1 video decoded by the browser (`Egress: V` in the session's details).
  `?egress=rects` in the session's address gives a VNC desktop's exact pixels instead. Chrome,
  Edge and Firefox decode AV1; Safari does only on a device with a hardware AV1 decoder (Apple's
  M3 and later, iPhone 15 Pro and later). A browser without it gets a VNC desktop's exact pixels
  by itself (`Egress: Lossless rectangles`) and an RDP desktop as passthrough
  ([Video (V)](../homelab.md#video-v)).
- **RDP desktops** come as passthrough in a capable browser (`Egress: Passthrough`: WebGL2,
  WebAssembly SIMD and WebCodecs), the host's own codecs decoded in the page
  ([RDP desktops](../homelab.md#rdp-desktops)); `?egress=v` asks for video instead.
- **VNC desktops** on the same LAN as Salsa come as passthrough a moment after they open
  (`Egress: Passthrough`), the server's own JPEG for photos and video decoded in the page
  ([VNC desktops](../homelab.md#vnc-desktops)); `?egress=v` keeps video.
- **The keys toolbar** above a desktop sends Ctrl+Alt+Del, Win and Alt+Tab, which your own
  machine would otherwise take.
- **The clipboard** carries text both ways, and on RDP HTML and images, as each target's
  `--clipboard` and `--clipboard-formats` policy allows, and a DLP webhook of yours (`[dlp]`) can
  decide each transfer, failing closed; `salsa audit clipboard FILE` finds the transfers that
  carried a leaked text ([Keyboard and clipboard](../homelab.md#keyboard-and-clipboard)).

Another web application can show Salsa's terminals and desktops in its own pages, from the origins
and with the service principals you list: [Embedding Salsa in another site](../homelab.md#embedding-salsa-in-another-site).
The [embedder's guide](embedding.md) shows how such an application lists targets, opens sessions,
plays recordings and directs agents.

### An application that signs its users in with Guacamole's encrypted JSON

An application that puts Apache Guacamole in front of its own users with Guacamole's encrypted
JSON extension (`guacamole-auth-json`) moves to Salsa by changing the address it posts to and sends
its users to. Its backend keeps its key and its JSON: Salsa takes the same blob, as Guacamole 1.6
does, and Salsa's recording, audit log and dialer apply to what it opens.

Give Salsa the key, in a file only Salsa's user reads, and where its connections may go:

```sh
cat guacamole-json-key            # the same 32 hex digits as Guacamole's json-secret-key
chmod 600 guacamole-json-key      # openssl rand -hex 16 makes a new one
```

```toml
[guacamole_json]
secret_key_file = "guacamole-json-key"  # relative to the config
trusted_networks = ["10.0.0.0/8"]       # optional: where a blob may be posted from (absent: anywhere)
domains = ["*.hosts.example.com"]       # where its connections may go, by [sandboxes]' rules
cidrs = ["10.20.0.0/16"]
allow_no_expiry = false                 # optional
```

The backend posts its blob, as Guacamole's manual makes it (`tools/guacamole-json/encrypt-json.sh`
is the manual's recipe), and sends its user's browser to `https://NAME/?token=TOKEN`:

```sh
curl -s https://NAME/api/tokens --data-urlencode "data=$(tools/guacamole-json/encrypt-json.sh "$KEY" user.json)"
# {"authToken":"…","username":"alice","dataSource":"json","availableDataSources":["json"],"salsa":{…}}
```

`https://NAME/?data=BLOB` signs the browser in too, as Guacamole's page does. The browser gets
Salsa's own sign-in, which lasts as long as `[login] session_ttl_s`; one connection opens at once,
and several are listed. The token is spent at its first use, within 10 minutes: the backend posts
the blob again for another. Beside Guacamole's members, the answer's `salsa` names the target each
connection opened as, with what Salsa does differently, and each connection it refused, with why.

The person is the sign-in, named by the JSON's `username` and the key's id (`gk-…`) in Live, the
recordings and the audit log (`login.signed_in` with method `guacamole_json`, its connections and
the refused ones; `login.failed` with the reason of each refused blob or token: `bad_signature`,
`expired`, `no_expiry`, `untrusted_network`, `token_spent`, `token_expired`…). It reaches the connections
its JSON lists and nothing else: no target a role gives, no page of an admin's, no agent, no one
else's session. Its connections are targets of its own, which end with it, mapped as `salsa import
guacamole` maps a connection (SSH, VNC and RDP), their passwords in the vault.

**Where Salsa is stricter than Guacamole:**

- **Pins.** An SSH connection needs its `host-key`, and an RDP one a SHA-256 in
  `cert-fingerprints`; `ignore-cert` and `cert-tofu` don't stand in for one. Both are Guacamole's
  own parameters, so a blob that pins is still a good blob for Guacamole. A connection without its
  pin is refused by name, and the blob's others open. Salsa asks an SSH host for its Ed25519 key
  first and checks it against `host-key`'s key; Guacamole 1.6 asks for ECDSA P-256 first. On a
  host with both, as OpenSSH has by default, give Salsa the Ed25519 line (`ssh-keyscan -t ed25519
  HOST`): the ECDSA line Guacamole opens with opens nothing in Salsa (`host_key_mismatch`), and the
  Ed25519 one nothing in Guacamole ([the comparison with Guacamole 1.6](../reports/guacamole-json.md)).
- **`expires`.** A blob without one is refused unless `allow_no_expiry = true`: once in a proxy's
  log or a browser's history, a blob with none is a sign-in forever.
- **`domains` and `cidrs`.** With neither, a key's connections reach nothing, so a leaked key can't
  turn Salsa into a way into every network it reaches. A connection to an address they don't list
  is refused by name, and the dialer checks each address again when it dials.
- **SSH by Salsa's certificate.** An SSH connection logs in as its `username` with Salsa's
  short-lived certificate ([Terminals: SSH targets](#terminals-ssh-targets)), never with the
  JSON's `password` or `private-key`. Its target, and so its certificate's principal, is named at
  each sign-in (`gj-XXXXXXXX-NAME/USER`, NAME from the connection's name), so no
  `AuthorizedPrincipalsFile` lists it ahead: beside the file, let the host admit the account's
  JSON principals of a certificate of Salsa's CA by a command, in `sshd_config`:

  ```
  AuthorizedPrincipalsCommand /usr/local/sbin/salsa-json-principals %u %t %k
  AuthorizedPrincipalsCommandUser nobody
  ```

  ```sh
  #!/bin/sh
  # /usr/local/sbin/salsa-json-principals: the certificate's principals gj-XXXXXXXX-NAME/USER
  printf '%s %s\n' "$2" "$3" | ssh-keygen -L -f /dev/stdin 2>/dev/null |
    awk '/^ +Principals:/ { p = 1; next } /^ +[A-Z][a-z]+ Options:/ { p = 0 } p { print $1 }' |
    grep -xE "gj-[0-9a-f]{8}-[a-z0-9-]+/$1" || true
  ```

  Whoever holds the key then reaches that account on that host, as a blob with its password
  would through Guacamole: list in `cidrs` only the hosts that should take it.
- **No merging with a Salsa user.** A `username` that is a Salsa user's email gets none of that
  user's access; Guacamole would add the database user's of that name.
- **A join is a watcher's.** A join that Guacamole would let type (no `read-only: true`) still
  watches; the answer and the audit log say so (below).
- **`singleUse` needs `expires`.** A `singleUse` blob without one is refused (`no_expiry`), as
  Guacamole refuses it, even with `allow_no_expiry`; so is a `singleUse` connection, by name. And
  a `singleUse` connection, once opened, spends its whole blob (below), where Guacamole spends
  only the connection, within the one sign-in.
- **Not yet:** Guacamole's REST API beyond `/api/tokens`, a join in the application's frame
  (a join opens at the top level), and asking an SSH host for the type of key `host-key` holds.

`trusted_networks` is checked against the address the request came from: behind a proxy or a load
balancer, that is the proxy's.

**Watching another person's connection (`id` and `join`).** As with Guacamole, an application lets
a second person into a first person's connection (a teacher watching a student's desktop, support
looking at a customer's): the first blob's connection has an `id`, and the second blob's has
`join` with that id, and its `parameters`, in place of a protocol and a host:

```json
{"username": "student", "expires": 1767225600000, "connections": {
  "Desk": {"id": "student-42", "protocol": "vnc", "parameters": {"hostname": "10.20.0.7", "port": "5900"}}}}
{"username": "teacher", "expires": 1767225600000, "connections": {
  "Watch": {"join": "student-42", "parameters": {"read-only": "true"}}}}
```

The second browser lands on the session the connection with that id has open (the newest, when it
was opened more than once), as a watcher: what it types and points reaches nothing. The first sees
who watches, as with any join, and the watch is in the audit log as `session.watched`. An id
belongs to its key: only a sign-in under the same key joins it. A join with no session open (not
yet opened, or ended), or of an id no sign-in of the key has, opens nothing: the browser is at the
sign-in, told the session to watch isn't open, and the audit log has `login.failed` with reason
`join_not_open`. The answer names each join and what Salsa does with it (`salsa.connections.NAME`:
`{"join": ID, "notes": […]}`), and so does `login.signed_in`'s `joins`. A blob whose only
connection is a join opens it; in a blob of several, the list shows its own connections. Taking
over someone else's session stays as Salsa has it: a person takes over from an agent, not from
another person.

**Opening once (`singleUse`).** A blob with `"singleUse": true` signs in once: posted again, or
opened again in `?data=`, to any node, it is refused (`single_use_spent`) until its `expires`. A
connection with `"singleUse": true` opens once: a second open of it is refused with why, and from
then on its blob is refused too, until its `expires`. The spent mark is in the store, so every node
refuses it.

#### In the application's own page, at Guacamole's addresses

An application that shows Guacamole in an `<iframe>` of its own page, at Guacamole's client
address, changes only its host. Salsa answers at Guacamole's addresses:

| Guacamole's address | Salsa |
|---|---|
| `POST /guacamole/api/tokens` | as `POST /api/tokens`, the same answers |
| `/guacamole/#/client/ID?token=TOKEN` | the connection ID names, opened (ID is Guacamole's client ID: the base64 of the connection's name, `c` and `json`, NUL-separated) |
| `/guacamole/#/?token=TOKEN` | the one connection opened, or the list of several |
| `data=BLOB` in place of `token=TOKEN` | the blob posted, then as its token |

List the application's origin in `[embed]`, the origins that may frame Salsa's iframe page (the
embedder's guide, [Embedding](embedding.md)); a page on any other origin gets no frame:

```toml
[embed]
origins = ["https://portal.example.com"]
principals = ["portal"]   # the table needs one; a frame of Guacamole's address mints no embed ticket
```

```html
<iframe src="https://NAME/guacamole/#/client/V2ViIDEAYwBqc29u?token=TOKEN"
        allow="clipboard-read; clipboard-write" width="1024" height="768"></iframe>
```

The page at `/guacamole/` needs no cookie, so a browser that withholds third-party cookies shows it:
it spends the token itself (posting it to `/guacamole/api/tokens`, as Guacamole's page does) and
holds the sign-in's session in its memory, sending it as `Authorization: Guacamole SESSION` to open
its connection (which is all that header opens). It takes the token out of its address once read.
The frame shows the connection alone, filling it, with its keyboard, pointer and clipboard (a page
that frames it allows the clipboard with `allow`, as above). An ID that names none of the sign-in's
connections opens nothing, and the frame says why: a connection Salsa refused at the sign-in is
named with why when the page posted the blob itself (`data=`). A connection that never opens (its
target refused the sign-in, or can't be reached) says why. When the session ends (Guacamole's
disconnect, or the remote side's, or the sign-in's expiry), the frame says that the session has
ended: never Salsa's sign-in page. Opened again (a reload), the spent token opens nothing: the
application gets a new one, as it would build a new frame. An application that points the same
frame at another of these addresses (its `src` changed, which changes only the part after `#`, so the
browser doesn't load the page again) is followed, as Guacamole's page follows it: a new token
signs in afresh and opens what the address names in place of what was shown, and a client ID with no
token opens that connection of the sign-in the frame holds. At the top level, the same addresses work
the same way.

## Agents

AI agents use Salsa as people do, through MCP and an API: they run commands, read and write
files, and see and drive desktops, as the user who allowed them or as a service principal.
[Directing agents](agents.md) connects one and gives it a task. Tag the targets that matter
(`salsa target add … --tag prod`): the built-in policy holds an agent's commands, file writes and
desktop input there until its user confirms them in the app's **Inbox**. **Your agents**
(`/app/me/agents`) has **Kill**, which stops an agent at once ([Stopping agents and limiting them](../homelab.md#stopping-agents-and-limiting-them)).

A policy can also hold one page of one application on a desktop, by the title of the window an
act is in, rather than every act on a desktop tagged `prod`. Salsa reads that title from a
desktop whose display the config names, by the target's name: an X display on its own machine,
or on another reached over an ssh target there, or a Windows desktop whose account runs Salsa's
window reader (`salsa window-reader` prints it, and says how to install it):

```toml
[x_displays]
desk = ":3"                    # at most 256 targets; Salsa connects to /tmp/.X11-unix/X3 with no cookie
lab-desk = "lab-ssh:1"         # display :1 of the machine the ssh target lab-ssh reaches
win-desk = "win-ssh:windows"   # the Windows desktop of win-ssh's account
```

[The window an act is in](../homelab.md#agents-on-desktops) says what the policy then sees.

**Agents Salsa starts itself.** Under Agents, **LLM providers**, an admin sets up a provider:
Anthropic's Messages API (or a gateway, or a compatible endpoint, at another base URL), its
model, the roles whose people may use it, a token budget per run, and its API key. The key goes to
the keys process's vault and is never shown again, logged or audited; changing a provider's
base URL needs the key again, so that a kept key never goes to a new address. A gateway whose
certificate a private CA signed (a company's LLM gateway, a proxy that puts the key in) needs that
CA's certificate in the provider's **CA certificates** (PEM): it is trusted for that provider
alone, beside the web PKI's roots, and changing it needs the key again too. The field takes at
most 64 KiB: paste the private CA alone, not a system's whole bundle (which `salsa provider set
--ca-file`, below, takes, keeping what the web PKI lacks). Saving a
provider asks it for a short answer, and the page says whether it came, or why not (without the CA,
`UnknownIssuer`, and the setting to change); its row's **Test** asks again. A person then types a task
in the **Agent** panel beside a session (the session toolbar's Agent button), and an agent on that
provider carries it out on that target: [Directing agents](agents.md#agents-salsa-starts-the-agent-panel).
Each run is a process of its own (`salsa agent-run`) that reaches nothing but the server: the
server sends its requests to the provider through the dialer, with the key, and runs its actions
as the person's own agent, so the policy, confirmations, kills and recordings apply to it. A
person has at most 16 runs going at once (`[limits] runs` sets another number, 1 to 1000; "What
agents' runs take", below, says what one costs), and turning a user off stops theirs. A run that ends
(stopped, above all) stops the command it was running on an SSH target. When a provider answers
200 with something that isn't a Messages answer (a gateway's sign-in page, a wrong base URL), the
run fails and says so, and the server logs `the provider's answer isn't a Messages answer` with
the provider's name: check its base URL.

**Speech to text.** Under the same page, **Speech to text** chooses the provider that transcribes
what people say aloud: an OpenAI provider (its transcription endpoint, with `gpt-4o-transcribe`
unless you name another model) or a Gemini one (its model hears audio); Anthropic's API takes no
audio. Then the people who may use that provider (its roles) see a microphone beside New task,
home's task box and the agent panel's task and message boxes: the browser records a clip of at
most two minutes, Salsa sends it to the provider through the dialer as a run's requests go, and
the words land in the box, where the person reads, edits and sends them. Nothing is sent to an
agent by the microphone alone, and the clip and its words are never stored, recorded, audited or
logged; only what the person sends is, as any message is. A person may send 10 clips a minute (on
each node). The choice is audited (`speech.set`); removing the provider turns speech off. The API
is `admin_speech_get`, `admin_speech_put` and `speech_transcribe`.

**Providers from the command line.** `salsa provider` sets up the same providers, beside `salsa
target` and `salsa secret`, with the key on stdin (typed with echo off at a terminal, never an
argument); each change is audited as `cli:UID` (`provider.set`, `provider.removed`), never with the
key, and a running server uses it from its next run:

```sh
salsa provider kinds                    # the kinds the runner speaks: anthropic
salsa provider set claude --kind anthropic --model claude-opus-5-5 --role ops --state-dir /var/lib/salsa
salsa provider set claude --kind anthropic --model claude-opus-5-5 --role ops \
  --base-url https://llm-gw.internal.example/anthropic --ca-file /etc/ssl/certs/ca-certificates.crt \
  --replace --state-dir /var/lib/salsa
salsa provider list --state-dir /var/lib/salsa    # settings, and when the key was set; --json too
salsa provider remove claude --state-dir /var/lib/salsa
```

Without `--base-url` a provider has its vendor's own address (`https://api.anthropic.com`);
`--run-tokens` is a run's budget (2,000,000). People with one of its `--role`s may run tasks on it
(with none, only `salsa serve --dev`'s user may). `--ca-file` is a PEM file of the CA certificates
it trusts beside the web PKI's: those the web PKI already holds are left out, so a system's bundle
gives the private CA in it (`list --json` has each one's SHA-256). A name taken is refused without `--replace`,
which replaces the settings and the key together.

**Notifications.** A person turns notifications on in Preferences, in each browser of theirs, and
their runs' news (a confirmation held, a reply or a person asked for, a run ended) reaches that
browser through Web Push with Salsa's tab closed. The server signs each message with its push key
(VAPID), which the keys process makes in the vault (`keys/vault/push.key`) at its first use and
never lets out; a new key would end every browser's subscription. It encrypts each message for its
browser, and sends it to the browser's push service (Google's for Chrome, Mozilla's for Firefox,
Apple's for Safari) through the dialer: over HTTPS, to public addresses alone, as an OAuth client's
metadata fetch is, so Salsa's host must reach those services. A message holds the run's task (its
first line), its target, what it needs and a link: never the held action, the agent's words, a
secret or a screenshot. A push service of your own (or a test stand-in) on a private or loopback
address is listed in the config, and is then dialed as an LLM provider is:

```toml
[notify]
push_services = ["https://push.internal.example"]   # at most 8 origins; http: allowed for these
```

The server logs `notification sent` (or why not) with the person and the push service's origin,
never the subscription's address.

A restart of the server (an upgrade) notifies nobody again. A run that waited for its person goes
on waiting for the same thing: its agent asks again, and an action that was held is held again,
as a new confirmation (a call's confirmation doesn't outlive the node it was held on). Its person has that notification
already, so none is sent. A confirmation's notification from before the restart then opens a page
that says the server restarted, with a link to the Inbox, where the confirmation held now is.

Nor does a run notify again when nobody came in time, whether it stays put on an action nobody
confirmed (`[limits] run_unanswered_s`) or its agent asks for the same thing again: a
person who is away for hours gets one notification of it, and one when the run ends, which says that
nobody came.

**Notifications by e-mail.** A person with no browser that has notifications on (a phone without
the app, a browser that refuses them, someone who never turned them on) gets the same news by
e-mail instead, for the kinds they chose in Preferences, once a mail server is set up. It
goes to the email of their account, as your identity provider gave it, and only once it said the
email is verified; a service principal gets none. A mail says what the browser notification says,
with the link to the confirmation (or the run) at the server's public URL.

An admin sets the mail server in the app: **Agents**, **Settings**, **Mail server** (its host,
security, port, a user and their password, and the address mail comes from). The password goes
to the keys process's vault, as an LLM provider's key does, and is never shown, logged or audited
again; a new host, port, security or user needs it again. **Send a test mail** mails your own
verified email at once and says what came of it: sent, or the mail server's refusal, a TLS
failure, or that you have no verified email. A change takes effect at the next mail, with no
restart. The API is `admin_mail_get`, `admin_mail_put`, `admin_mail_delete` and `admin_mail_test`;
each change is audited (`mail.set`, `mail.removed`).

Or name it in the config, which wins over the app's while it is there (the page says so). Put the
account's password in a file only Salsa's user reads (`chmod 600`):

```toml
[smtp]
host = "smtp.example.com"
port = 587                                # 587 for starttls, 465 for tls, 25 for none, by default
security = "starttls"                     # starttls (the default), tls, or none
user = "salsa@example.com"                # optional, with password_file
password_file = "/etc/salsa/smtp-password" # the first line is its password
from = "salsa@example.com"                # the address notifications come from
```

The dialer dials that server, and no other, as it dials an LLM provider: its addresses are
checked by the destination policy (a server on this machine needs `[dialer] allow_loopback`).
`starttls` refuses a server that doesn't offer STARTTLS, and the certificate is checked against
the web PKI's roots, so a private relay with its own CA is reached with `none`, which takes no
user (its password would cross in the clear). Nothing is retried or queued: the server logs
`notification mailed`, or `notification not mailed` and why, with the person's id and never their
address. `tools/harness/smtp-service` is a mail server stand-in for tests (`security = "none"`).

**Microsoft Teams.** With a Teams bot, a person's runs' news reaches their Teams chat with it too
(for the kinds they chose), a held confirmation's card there has **Confirm** and **Decline**, and a
run can message a person there (`message_person`, held for its person by the built-in policy's
`confirm-message`). Register an Azure Bot (multi-tenant, or single-tenant with its tenant below),
give it a client secret, turn on its Microsoft Teams channel, and set its messaging endpoint to
`PUBLIC_URL/teams/messages`. Then put the secret in a file only Salsa's user reads (`chmod 600`),
and name both in the config:

```toml
[teams]
app_id = "00000000-0000-0000-0000-000000000000"   # the bot's Microsoft App ID
app_password_file = "/etc/salsa/teams-bot-secret"  # the first line is its client secret
tenant = "contoso.onmicrosoft.com"                  # a single-tenant bot's; botframework.com by default
```

**Someone who isn't a Salsa user.** A run's message may also go to people your organisation's
Teams has but Salsa doesn't (a manager who approves change requests): list their addresses, or
their domains, in `other_recipients`, and name your tenant (its id or domain), whose directory
Salsa finds them in. Every other address is refused before the run's person is asked to confirm.

```toml
[teams]
# app_id and app_password_file as above
tenant = "contoso.onmicrosoft.com"
other_recipients = ["cab-manager@contoso.example", "contoso.example"]   # an address, or a domain's
```

A domain allows its own addresses, not its subdomains' (`@contoso.example` is the same entry).
Salsa looks the address up in Microsoft Graph (`mail` or `userPrincipalName`), so the bot's app
registration needs Graph's **User.Read.All** application permission, with an admin's consent, and
Salsa's host must reach `graph.microsoft.com`. Once the message is confirmed, the bot opens a chat
with that person (the Bot Framework's createConversation), which Teams allows only once the bot's
Teams app is installed for them: install it for everyone, or for those people, in the Teams admin
center. The settings page lists the entries; the audit's `person.messaged` names the address.

Install the bot's Teams app for your people (a Teams app package whose bot is this app id). Each
person links their account from Preferences (**Link Microsoft Teams**, then `link CODE` to the
bot); a link and an unlink are audited (`chat.linked`, `chat.unlinked`), and so is each message a
run sends (`person.messaged`: to whom, and its length). Salsa's host must reach
`login.microsoftonline.com`, `login.botframework.com` and the Bot Framework's service URLs
(`smba.trafficmanager.net`) over HTTPS, through the dialer, as it reaches push services; the bot's
endpoint takes only requests the Bot Framework signed for this app id. A held confirmation's card
says all of what is held (its action, its command and what it runs with, what it writes), with
what would show as nothing written out (`[U+202e]`, `[40 line breaks]`), since a person confirms
from it. When that is over 2,000 characters the card says it is cut and has no **Confirm**: **Open
in Salsa** shows the whole and confirms it there. A desktop act's screen is in Salsa alone. So, unlike a browser notification, it goes to your organisation's Teams. So does what the agent
says when it asks a question, asks for a person or is done (cut at 2,000 characters), as a person
answers from the card (**Send reply**) and can stop the run there (**Stop run**). No screenshot
goes to a chat. To keep all of those words out of Teams, set `agent_words = false`
([below](#keeping-the-agents-words-out-of-a-chat)). The server logs `teams
notification sent` and `teams message sent` (or why not). `tools/harness/teams-service` is a
stand-in of the Bot Framework for tests (`bot_framework = "http://127.0.0.1:PORT"`).

**Slack and Discord.** The same bot, in Slack or Discord or both, beside Teams or instead of it:
a person's runs' news reaches their direct messages with the bot, a held confirmation's message
there has **Confirm** and **Decline**, a run's question takes its reply there, **Stop run** stops
it, and a run's `message_person` to a Salsa user goes to the
chat they linked last (Slack's and Discord's reach Salsa's users alone; `other_recipients` is
Teams'). Each person links their account from Preferences (**Link Slack**, **Link Discord**); a
link, an unlink and each message are audited as Teams' are (`chat.linked`, `chat.unlinked`,
`person.messaged` with its `chat`).

- **Slack:** create a Slack app. Under OAuth & Permissions give its bot the scopes `chat:write`,
  `im:history` and `users:read`, and install it to your workspace: its **Bot User OAuth Token**
  (`xoxb-…`) is the bot token. Under App Home turn on the Messages tab (people write to it there).
  Under Event Subscriptions set the request URL to `PUBLIC_URL/slack/events` and subscribe the bot
  to `message.im`; under Interactivity & Shortcuts set the same URL. Its **Signing Secret** (Basic
  Information) signs every request: the endpoint takes those alone, within five minutes of their
  time. A person sends `link CODE` to the app in its Messages tab.
- **Discord:** create an application in Discord's developer portal, add its bot to a server your
  people are in (the bot reaches people it shares a server with), and set its Interactions Endpoint
  URL to `PUBLIC_URL/discord/interactions` (Discord checks it when you save, so Salsa must be up
  with `[discord]` first). Its application id and public key are on General Information, its token
  under Bot. Salsa registers the application's `/link` command the first time a person asks for a
  code; a person runs `/link CODE` in a direct message with the bot.

```toml
[slack]
bot_token_file = "/etc/salsa/slack-bot-token"            # the first line is the bot token
signing_secret_file = "/etc/salsa/slack-signing-secret"  # the first line is the signing secret

[discord]
application_id = "1234567890123456789"
public_key = "…"                                   # 64 hex digits, from General Information
bot_token_file = "/etc/salsa/discord-bot-token"    # the first line is the bot's token
```

Each file is read only by Salsa's user (`chmod 600`). Salsa's host must reach `slack.com` and
`discord.com` over HTTPS, through the dialer. A message says what is held as text that never
renders as markup (Slack's `plain_text` and preformatted text, Discord's code blocks), and mentions
no one. The settings page shows both tables, their secrets never. The server logs `chat
notification sent` and `chat message sent` (or why not), with the chat. `tools/harness/slack-service`
and `tools/harness/discord-service` are stand-ins of each for tests (`api =
"http://127.0.0.1:PORT"`).

### Keeping the agent's words out of a chat

Where your organisation doesn't want what an agent reads or writes to reach the chat's service, set
`agent_words = false` in that chat's table (`[teams]`, `[slack]` or `[discord]`; each has its own,
`true` by default) and restart Salsa:

```toml
[slack]
# bot_token_file and signing_secret_file as above
agent_words = false
```

Its messages then leave out what the agent said (its question, why it asks for a person, its
result) and what is held (the action and its command), and say that they do. The run's task (its
first line, the person's own words), its target and what it needs stay, as in a browser
notification; so do **Decline**, **Stop run** and the reply field. **Confirm** doesn't: no one is
asked to approve words the chat keeps from them, so **Open in Salsa** shows what is held and
confirms it there. A message a run sends someone (`message_person`) is not a notification and still
carries its words, once its person confirms it: to stop those too, deny them in the
[policy](../homelab.md#agent-policy-and-confirmations).

### Telling a program of your own

A program that starts runs as a service principal can be told, by a signed request to its own
address, when one needs a person and when one ended. You name the address, as nobody else can:
[A program of a principal's, called back](../homelab.md#a-program-of-a-principals-called-back).

## Watching and taking over

A person watches an agent's session live from the app's **Inbox**, takes over the keyboard and
pointer at any moment, and hands control back. [Directing agents](agents.md#watching-and-taking-over)
says what the agent sees; [Watching and taking over](../homelab.md#watching-and-taking-over) has
the details.

## Recordings and the audit log

Every session, a person's or an agent's, is recorded on the Salsa host, and every change made
through Salsa is in a hash-chained audit log:

```sh
salsa recording list --state-dir /var/lib/salsa
salsa audit list --limit 50 --state-dir /var/lib/salsa
```

`salsa recording list` reads the store's index of the recordings, which the server writes as each
starts and ends, and the spool's: a recording whose file was removed by hand is listed `missing`.
The first start after an upgrade indexes what the spool already holds: a big spool goes on being
indexed while the server serves (its log says `recordings indexed` when it is done), and its older
recordings join the list meanwhile.

People find and play recordings in the app's Recordings (`/app/recordings`): their own and their
agents', and every one for an admin or an auditor (`[recording] auditor_role`, `auditor` by
default), who reads but changes nothing. A recording's page says whether it verifies, and plays it:
terminal sessions' and agent sessions' as transcripts, and desktop sessions' (VNC and RDP, with the
pointer, the sound and an agent's calls) in the desktop player, with a seek bar. Every playback is in the audit log.

Admins and auditors also have **Live sessions** (`/app/live`): every session running now, with
who, where, since when and who is attached, and a thumbnail of each one's screen, followed as
sessions start and end. An admin watches a
person's session from there (they join it as a viewer, and everyone in it sees their name) and
ends any session (its people are told an admin ended it); both are audited. The **Audit log**
(`/app/audit`) finds entries by what, who and when, and saves what it finds as a JSON Lines file
(`audit.jsonl`); an auditor reads both and changes nothing. Signed anchors bind the
recordings and the log, and witnesses keep copies elsewhere
([Recordings](../homelab.md#recordings),
[Anchors, witnesses and the audit log](../homelab.md#anchors-witnesses-and-the-audit-log)).

### The audit log in a SIEM

Name your SIEM's syslog receiver in the config file, and every audit entry goes to it, oldest
first, as RFC 5425 syslog over TLS (octet-counted RFC 5424 messages, facility `log audit`), each
entry an [OCSF](https://schema.ocsf.io/) 1.3 API Activity event:

```toml
[siem]
host = "siem.example.com"   # a name or an IP address
port = 6514                 # optional: 6514 by default
ca_file = "siem-ca.pem"     # optional: the CA of a receiver the web PKI doesn't vouch for
```

A message looks like `<110>1 2026-12-05T10:20:30Z gw1 salsa - role.granted - {OCSF event}`: the
action is the message's MSGID, and the event's `metadata.uid` is the entry's `seq`, `actor.user.uid`
who did it, `resources` what it was done to, and `unmapped.detail` the entry's own detail. The audit
log is the queue: while the SIEM is down the entries wait in `salsa.db` and nothing else waits for
them, and when it is back they follow in order. A connection that breaks has its last batch sent
again, so a SIEM may see an entry twice (the same `metadata.uid`). Where the export has got to, and
its last error, are in `anchors/siem.json` in the state directory (`delivered` is the last `seq`
sent); `audit export failing` and `audit export resumed` are in the server's log. A new `[siem]`
address gets the whole log from the first entry.

A SIEM or collector that takes OpenTelemetry's OTLP rather than syslog gets the same entries as
OTLP log records: give `otlp` instead of `host` and `port` (one or the other).

```toml
[siem]
otlp = "https://collector.example.com:4318"   # https only; the entries go to its /v1/logs
ca_file = "collector-ca.pem"                   # optional, as above
```

Each entry is one log record, its body the same OCSF event as a structured value, its time the
entry's, and `salsa.audit.seq` and `salsa.audit.action` its attributes; the resource names the
service (`service.name` `salsa`), the node (`service.instance.id`) and the host (`host.name`). Up
to 256 entries go in one export, oldest first, and the collector's 2xx answer is its receipt: an
entry arrives twice only when that answer was lost. The queue, `siem.json` (its `address` the
`…/v1/logs` URL), the log lines and several nodes are as above; the failure names the HTTP status
and the collector's message. Entries a collector says it rejected (OTLP's partial success) aren't
sent again, as the protocol asks: `audit export: the collector rejected entries` in the log says
how many, between which `seq`s, and why.

With several nodes ("Nodes", below), give each the same `[siem]`: one node exports at a time, and
the store keeps where it has got to, so the SIEM gets each entry once. Which node it is, is in its
`siem.json` (`"exporting": true`) and its log (`audit export: this node exports`). When that node
dies, another takes the export over once its lease runs out, within 15 s (the time after which
the nodes give a silent node up), and carries on from the last batch the dead node recorded: the
SIEM may then see the batch the dead node was sending a second time, at most 256 entries, each with
its `metadata.uid`. A node that stops cleanly hands the export over at once.

### What recordings take

Every session is recorded to `spool/` in the state directory, and Salsa never removes a recording:
how long to keep them is yours to decide. What they take is what limits a small server that runs
agents ([What agents' runs take](#what-agents-runs-take) has numbers), so give the state directory a
disk that holds as many days as you keep. Salsa says [when it will be full](#before-the-disk-is-full).

**What an agent's desktop records** is about two pictures a second while no one watches it and none
of the agent's calls is under way, on RDP and on VNC: a video or an animation the agent isn't looking
at then costs a fifteenth of what it would. Whoever opens the desktop to watch it gets every picture
from then on. The agent hardly notices: on VNC each of its calls sees the screen as it is, for one
round trip more to the desktop's server, and a tenth of a second more for an act that comes just after
the screen changed; on RDP an `observe` that doesn't wait for the screen to settle may show it as it
was up to half a second before. To record every picture the desktop draws, watched or not, say so in
the config:

```toml
[recording]
agent_rate = "full_rate"   # "paced" by default, but "full_rate" with mode = "fail_closed"
```

A person's own session is always recorded whole.

**On a full disk** sessions under way go on, but what they do is no longer recorded (`recording
write failed` in the log; a session whose recording policy is `fail_closed` freezes instead), and no
new one opens: a run fails with `No space left on device`. Once there is room, new sessions open and
are recorded again with no restart. To make room, move old `spool/ID.rec` files elsewhere, or remove
them: each is then listed `missing`. With a [bucket](#recordings-in-a-bucket), `salsa recording
uploads` says which are whole in it, and `salsa recording fetch` brings one back.

**A recording that is gone fails the check of the anchors, from then on.** `salsa audit verify` still
passes, but `salsa anchor verify` ends with exit code 1 and `recording ID is missing, but anchor N
holds its segment K`, and so does `salsa recording verify ID`: Salsa can't tell your own clean-up
from someone's tampering, and nothing in the audit log says who removed it. So move the files rather
than remove them, keep a note of what you moved, when and why, and put them back in `spool/` before a
check that has to pass.

### Before the disk is full

Salsa measures how fast the disk with `spool/` fills, and tells you when it will be full at that pace:
**full within two days, or low** (less than a tenth free, and less than 20 GB), is news. It is told
again when a quarter of the time last told is left, so at about 48, 12 and 3 hours and in the last one,
and not in between. A disk that fills in hours is told of once there is an hour to measure.

- **By e-mail**, to every admin and sysadmin with a verified email, when a mail server is set up
  (`[smtp]`, or in the app under Admin), and in each browser where they turned notifications on. No
  preference turns this one off.
- **To a program of yours**, as `server.disk`, at a
  [`[[webhook]]`](../homelab.md#a-program-of-a-principals-called-back) with `server = true`.
- **On the [Operations page](#what-needs-you-the-operations-page)**, first of all, and in the log, once a
  day while it lasts.

The pace is the faster of two: the last hour's, taken by its slower half, so that one large copy
doesn't count, and the last day's, so that a quiet night doesn't hide a busy day. In a cluster each node
tells of its own disk.

### Recordings in a bucket

Recordings are kept on the Salsa host, so whoever is root there could delete them. Name an
S3-compatible bucket and every recording leaves the host as it is written, with the signed anchor
log that proves it, each object under S3 Object Lock in **compliance** mode: no one, the bucket's
owner included, can delete or change it until its retention ends.

```toml
[storage]
bucket_url = "https://acme-recordings.s3.us-east-2.amazonaws.com"   # or https://HOST[:PORT]/BUCKET
region = "us-east-2"
access_key_id = "AKIA…"
secret_access_key_file = "s3-secret"   # its first line; mode 0600, relative to the config
retain = "365d"                         # how long each object is locked: m, h, d or y
prefix = "gw1/"                         # optional: before every key, one per Salsa host
ca_file = "storage-ca.pem"              # optional: the CA of a bucket the web PKI doesn't vouch for
```

Make the bucket with Object Lock enabled (`aws s3api create-bucket … --object-lock-enabled-for-bucket`):
Salsa reads that setting and uploads nothing to a bucket without it. Its key needs `s3:PutObject`,
`s3:PutObjectRetention`, `s3:GetBucketObjectLockConfiguration`, `s3:ListBucketVersions`, and for
`fetch` below `s3:GetObjectVersion`; give it no delete permission. Compliance mode can't be undone,
so try a short `retain` on a test bucket first.

A recording goes in parts, `PREFIX/recordings/ID/OFFSET` (the part's first byte in the file), and
the anchor log as `PREFIX/anchors/OFFSET`. A session whose recording policy is `mode =
"fail_closed"` is privileged: its recording is at most 10 seconds behind. Any other goes when 64 MiB
of it wait, every 5 minutes, and when the session ends. While the bucket is down sessions go on, the
recordings wait in the spool, and the upload catches up when it is back (`recording upload
failing` and `recording upload resumed` are in the server's log). To see how far it has got, and
what waits:

```sh
salsa recording uploads --state-dir /var/lib/salsa
```

The bucket says where the upload goes on, not the host: after a restart, a failed upload or a
changed `prefix`, Salsa lists what the bucket holds of each recording that isn't whole there and of
the anchor log, and sends what follows it. It never writes a part a second time (each upload is
conditional, `If-None-Match: *`, which S3 and the stores compatible with it refuse for a key that
holds an object). So give each Salsa host a `prefix` of its own: an anchor log that another host,
or a log since moved aside, left under the same prefix is not this host's to go on from, and
`uploads` says `the anchor log stopped` until the prefix is changed.

To read a recording back from the bucket, and check the host's copy against it:

```sh
salsa recording fetch s-… --config /etc/salsa/salsa.toml --state-dir /var/lib/salsa
```

It reads each part's first version, which Object Lock keeps as it was put even if someone with the
key wrote a newer one over it (it says so), and only the parts that run on from byte 0 to the
recording's end: a key someone put beside them or after them is named and left out. With the recording in the spool it checks that the
spool's copy starts with the bucket's, and exits 1 if it was cut or changed; without it, it puts the
bucket's copy back in the spool, where `salsa recording verify` checks it against its anchors and
the app plays it. `--out FILE` writes it elsewhere.

## The state directory

It holds everything Salsa keeps:

- `salsa.db`: the targets, users, roles, apps, approvals and the audit log (SQLite);
- `keys/`: the SSH user CA, the vault (a 0700 directory), the signing keys, the instance key
  (`instance.key`, which seals what the nodes of a cluster keep the same in the store) and the
  node key (`node.key`, this node's own, which the other nodes know it by), mode 0600 each, except
  the CA's public half, `ssh-user-ca.pub` (0644);
- `tls/`: the self-signed certificate, when there is no `[tls]`; `clients/`, once there is
  a `[tls]` or a certificate was replaced, a copy of the one Salsa serves and of those it replaced
  lately, each with its private key (0600), for [the Salsa
  clients that pinned them](#when-salsas-certificate-is-replaced); and `quic-secret` (0600), this
  node's own, from which its WebTransport derives its stateless-reset and token keys: an edge
  restarted in place has the same, and its WebTransport clients resume at once. A new one is made
  if it is deleted; the clients connected then wait for their idle timeout, once;
- `spool/`: the recordings;
- `anchors/`: the signed roots that bind the recordings and the audit log, where the SIEM
  export has got to (`siem.json`), how fast the disk fills (`disk.json`), and the upload to `[storage]`'s bucket (`storage.json`, and
  `storage-done`, the recordings the bucket holds whole);
- `flight/`: the flight records of sessions that failed, or that you asked for;
- `before-update/`: a backup of the store as it was before an update last moved it, that one alone,
  without the recordings ([Going back](#going-back)). It holds the keys, and the vault with its
  passwords: mode 0600, in a 0700 directory. Delete it once you are sure of the update;
- `node`: this server's name as a node of the instance, made at its first start, and
  `store-path`, where its store is when `[store] path` or `[store] url` puts it elsewhere
  (below): the file's path, or the database's URL and its password file's path (never the
  password).

Keep it 0700, owned by the user that runs `salsa serve`. Back it up with `salsa store backup`,
while the server runs, as the user that runs it ([Backing up](#backing-up) says what it holds
and how to keep it):

```sh
(umask 077; sudo -u salsa salsa store backup --state-dir /var/lib/salsa > salsa-backup.tar)
```

(`--out FILE` writes it to a new file of mode 0600 instead.) To restore, into an empty state
directory of that user's, before `salsa serve` starts on it:

```sh
sudo install -d -o salsa -g salsa -m 0700 /var/lib/salsa
sudo -u salsa salsa store restore --state-dir /var/lib/salsa < salsa-backup.tar
```

The restore puts the store at `salsa.db` in the state directory, whatever `[store] path` said:
take `[store] path` out of the config before `salsa serve` starts on it, or `salsa serve` opens
the file that names, and not the one restored. A copy of
the directory taken while the server runs isn't a backup: the store can be caught in the middle
of a write. Whoever has `keys/` can log in to every host that trusts the CA.

With several nodes (below), every node's `keys/` holds the same instance key, CA, recording key and
vault, and the store holds the vault sealed under the instance key. So back up the store, and one
node's state directory (its `keys/` and `tls/`); a lost node needs no backup of its own, since a new
one joins with a token or the instance's file. The store without a node's `keys/`, or the
instance's file, opens none of what it holds. A store on
Postgres is backed up as a database is ("The store on Postgres", below).

### Nodes

Each `salsa serve` is a **node** of its instance; one server is an instance of one node, with
nothing to configure. `salsa node list` (or the API's `GET /admin/nodes`) shows each node: its
name, the address the others reach it at, its version and the store's schema version, when it
started and was last seen, its sessions, agent runs and Salsa client links, the room its
`[budget]` has left, its clock against the store's, its key, and its state: `serving`, `draining`
or `drained` ("Draining a node", below), or `gone` (stopped, or not seen for 15 s). An admin sees the
same on the app's **Nodes** page (Administration), with each node's Drain and Undrain.

```toml
[store]
path = "/var/lib/salsa-store/salsa.db"   # the instance's store, when it isn't salsa.db in the state directory

[node]
name = "a"                     # this node's name (default: the machine's name and four hex digits, kept in STATE/node)
address = "10.0.0.5:8443"      # where the other nodes reach it (default: its listener's)
```

Two `salsa serve` on one machine, each with a state directory of its own and the same `[store]
path`, are two nodes of one instance: the second joins with a token (below). Each one's start tidies only what is its own: the sessions it had open, its agent runs,
its agents' sandbox targets, the confirmations its agents' calls were held on. A confirmation is
the store's: a person confirms or declines it through any node (the Inbox, a notification's link,
Teams), and the call held on another node goes on; of two decisions at once, one is made. A
recording stays in the spool of the node that made it, and the store indexes every node's: each
node's Recordings, and `salsa recording list` given a node's state directory, list them all. Any
node plays, verifies and exports any of them: a node that hasn't the file asks the node that has
it, over the nodes' link, and `salsa recording verify` and `export` given any node's state
directory print what they print on the node that made the recording, checked against that node's
anchors. While that node is away, the recording's page says which node it is on, and plays once
that node is back; a node that is gone for good takes its spool with it, unless `[storage]` keeps
the recordings in a bucket. Nodes on more than one machine share a Postgres store (`[store] url`:
"The store on Postgres", below): a node that starts on a SQLite store whose other live nodes are on another machine
refuses to, and says so; a network filesystem is not a way to share a SQLite file. A node whose
clock is more than 5 s from the store's says so at its start and in the list: keep every node's
clock right (NTP). Which nodes are gone is the store's clock's to say, never one machine's against
another's.

Every node writes the one audit log in the store, which stays one hash chain however many append at
once: `salsa audit verify` given any node's state directory checks it whole. Each node anchors
what it recorded, and the audit log's head, in an anchor log of its own (`anchors/` in its state
directory), signed with an anchor key of its own; `salsa anchor verify` given any node's state
directory checks every node's: this node's from its files, and each other node's anchor log, the
audit heads it anchored and each recording it names, read over the nodes' link. A node that is
away can't be checked, and the command fails naming it. Give each node the same `[[witness]]`
webhook, and it gets every node's anchors, each node's told apart by its `kid`; a file witness is
one node's, so give each node a path of its own. What the instance does once, it does once
whatever the number of nodes: the hourly purge of old jobs' records and login mode's sweep of
expired sign-ins are done by whichever node finds them due, and the SIEM export by one node at a
time ("The audit log in a SIEM", above).

### Adding a node

A new node joins with one token, which carries the instance's keys to it: nothing is copied by hand.
On a running node:

```sh
salsa node token --state-dir /var/lib/salsa
```

It prints a token (`snj_…`), good once, for an hour, and the command for the new machine. There,
with the first node's config file (the store's place is in it) and a new state directory:

```sh
salsa serve --join snj_… --config /etc/salsa/salsa.toml --state-dir /var/lib/salsa-2 --listen 0.0.0.0:8443 …
```

The rest of its flags are the first node's (`--public-url`, …); its own `[node] name` and `address`,
when you set them, go in its own copy of the config. Before the new node starts, `--join` writes the instance's keys into
its state directory: the instance key, the SSH user CA, the recording key, and the self-signed
certificate. Then the node takes the vault from the store. A token that isn't one, a wrong one, one
used already and one older than its hour are refused, with the reason, before the new state
directory holds anything; so is a state directory that already holds keys. The token is as good as
the instance's keys for its hour: pass it as you would a secret.

**From the instance's file.** A node that a container platform or an autoscaler starts has nobody
to make a token and type it. Give it the instance's file instead: made once, the same file for
every node, and a node whose state directory is new becomes a node of the instance at its start,
with nothing typed. For a new instance, make it before any node runs; it needs no node and no
store:

```sh
salsa node file /etc/salsa/instance --new
```

Then start each node from it, each on a new state directory of its own, with the instance's config
file:

```sh
salsa serve --instance-file /etc/salsa/instance --config /etc/salsa/salsa.toml --state-dir /var/lib/salsa --listen 0.0.0.0:8443 …
```

The first node to start on the empty store makes the instance's keys (its log says `made a new
instance`) and keeps them in the store, sealed under the file's secret, which the store never sees;
each other node takes them from there (`joined the instance`). Nodes started at the same moment make
one instance. A node whose state directory holds the keys already (a restarted container whose
volume was kept) starts as before. One whose state directory is new (a replaced container, an
autoscaler's new machine) joins as a new node, with a key of its own, and the node it replaced shows
`gone` until `salsa node remove` takes it out (below). The file is refused, with the reason, before
the state directory holds anything when the node can't read it, when it is damaged, and when it is
another instance's: that refusal names the file (`sif-…`) and the instance (`ik-…`). A `--new`
file names no instance, so check the config file's `[store]` before the first start: a node given
it on another store, an empty one (a mistyped database, a volume the nodes don't share), makes a
second, separate instance there, with keys of its own.

For an instance that runs already, make its file on one of its nodes:

```sh
salsa node file /etc/salsa/instance --state-dir /var/lib/salsa
```

That file names its instance, and never makes one: a node given it on a store that holds no
instance is refused, naming the instance and the store it opened. Give each node a config file
whose `[store]` (`path` or `url`) is the instance's store, which the command names: with no
`--config`, a new node's store is its own state directory's `salsa.db`, which holds no instance.

**Keep the file as you keep a node's `keys/`:** with the store, it opens the instance's keys. Give it
to the nodes as a secret (a Docker secret, or a file only `salsa serve`'s user reads), never in an
argument or the environment: `--instance-file` takes its path, and only the node's start reads it.
Keep a copy apart from the store's backups. With both, a node started on a new state directory has
the instance's keys again though every node's state directory was lost; anyone who has both has the
keys too.

**Changing the file.** Make a new one on a node, as above, at a new path. The instance's keys are
sealed in the store under the new file, and the old file's copy goes: a new node given the old file
is refused, saying when it was replaced, and a node that holds the keys already still starts with
it, and says so in its log. Give every node the new file (with Docker, a new secret, and each node's
container started again with it), then destroy the old one. Changing the file doesn't change the
instance's keys: whoever had the old file and the store before had them, as with a copy of a node's
`keys/`.

**The keys stay the same on every node.** A secret, a provider's key or the mail server's password
saved through any node, in the app, the API or the CLIs (`salsa secret`, `salsa provider` on that
node's state directory), reaches every other node within a few seconds. The store holds each sealed
under the instance key, which only the nodes' keys processes hold: no secret's value and no
private key is in the store in the clear. A node whose `keys/` aren't the instance's (a state
directory started on its own, then pointed at the store) is refused at its start, and says to join.

**One certificate:** without `[tls]`, every node serves the instance's one self-signed certificate,
which came with the token, so a browser's exception and a Salsa client's `--pin` hold whichever node
answers. A node renews it on its own when fewer than 30 days of its 397 remain (at a start, or
within the hour while it serves), so a cluster that
lives longer than that should use `[tls]`. With `[tls]`, give each node its own copy of the
certificate and key files, issued for the instance's one name (the public URL's host).

**Each node's own key.** Besides the instance's keys, which every node shares, each node makes a
key of its own at its first start (`keys/node.key`, which no token carries), and the store keeps its
public half: `salsa node list` shows its id (`KEY`, `nk-…`), and `--json` the public key too. A node
proves itself to another with a hello signed by that key, which the other checks against the store:
one from a name with no key, signed by another key, or more than a minute off its clock, is refused.

**Any node answers for a session another holds.** A session lives on the node its connection
reached when it opened. A person's later connection to it (a resume after the page's link dropped,
a watch from Live sessions) and a request about it (its thumbnail, a file sent to its target or
fetched from it, an admin's End) can reach any node, which carries it to the session's node over
the **relay**: the node's dialer connects to the other node's `[node] address`, TLS 1.3, and each
node proves itself to the other with a hello signed by its key and bound to that connection. The
session's node then checks the person's sign-in and rights itself, as for a direct request, so the
person sees no difference; Live sessions on any node lists every node's sessions, with who is
attached to each as its node says (`Unknown` when that node doesn't answer within 2 s). So each node's
`address` must be one the other nodes reach, on the port it listens on (the listener's, by
default: set `address` when that isn't what the others see, as behind NAT or when it listens on
`0.0.0.0`), and nodes speak to each other only over HTTPS, never a plain-HTTP public URL. A
request that says it is relayed is refused unless a node's hello came first on its connection.
When the session's node stops or dies, a page attached through another node is told the session
ended (`The server that held this session stopped`), not left to time out. A session reached
through another node is reached over WSS, never WebTransport.

**Straight to the session's node (optional).** Give each node a public URL of its own, and a
person's page connects straight to the node that holds the session, with no second hop, and keeps
WebTransport:

```toml
[node]
url = "https://n2.salsa.example.com"   # this node's own public URL: https, a name and a port, no path
```

A ticket to resume, join or watch a session on a node with a URL names that URL (and the
certificate that node's WebTransport serves), with the instance's URL beside it; the page connects
there, and when it can't (a wrong name, a port the firewall closes) it falls back to the instance's
URL and the relay within its usual connect time, and the session's Details say which path it took.
The app and everything else stay on the instance's one URL: at a node's own URL only a session's
connection is served (`/swp` and WebTransport), from a page of the instance's origin (its `Origin`
the public URL's), for a session that node holds; anything else there is 421, and a ticket for
another node's session is refused. What each node's URL needs:

- **A name** that browsers resolve to that node, not to the load balancer: `n1.salsa.example.com`,
  `n2.salsa.example.com`, … (a DNS record for each).
- **A certificate** for it, on the node's listener: one certificate whose names are the instance's
  and every node's (`salsa.example.com` and `*.salsa.example.com`, a wildcard), given to every
  node in `[tls]`. The ACME certificate (`SALSA_ACME`) names the public URL alone, so it doesn't serve
  a node's URL: use `[tls]` files there. WebTransport pins the node's own certificate, whatever its
  name.
- **Its port open** to browsers, TCP and UDP (WebTransport is QUIC), as the load balancer's is.

It is optional: nodes with no `url` are reached through the instance's URL and the relay, as above,
and the two can be mixed. Behind a load balancer, WebTransport needs it: a balancer that sends a
page's QUIC to whichever node its hash picks reaches a node whose certificate the ticket didn't
pin. Each node counts what its relay carried (`salsa.relay.carried`, by `kind`: `connection` or
`request`, in `[telemetry]`), so a cluster whose pages go straight to their nodes shows few
carried connections.

An agent's session is carried the same way. Its MCP and REST calls name its handle, and the node a
call reaches carries it whole to the session's node, which checks the agent's token and runs it
there: a retry with the same step and `call_id` that reaches another node still runs once, and a
long `wait_event` waits on the session's node. An open with an `open_key` reaches the session it
reuses, wherever that is, and an open of an agent's sandbox target the node it was registered
through, which holds its header values and password. `salsa exec` and `salsa job`, an agent's
list of its sessions, an MCP host's live view, and a person's watch, take-over and hand-back of an
agent's session work through any node, and Live sessions lists every node's agent sessions too.
When the session's node is gone, a call on it answers `session_expired`; when that node doesn't
answer, `busy`, to try again.

A **Salsa client** links to whichever node its URL reaches (give it the instance's URL, behind a
load balancer, so that it reaches another when one is down), and the store says which node holds
its link. A session through any node reaches the computer: that node asks the link's node for the
stream, and the stream the client dials back, to whichever node, is carried to the session's. One
link for a computer in the whole instance: a second client of the same enrolment, on any node,
takes the link (the first exits 4); a removal, or an enrolment with a new code, through any node,
the app's or the CLI's, ends the old client's link on its node within a few seconds (exit 3). A new
code alone ends no link: the client enrolled before stays linked until a computer enrols with it. The Connections pill says
**Client connected** whichever node serves the page. A node that stops asks its clients to link
again at once, to another node; when a node dies, each of its clients links to another within its
next wait (about a second at first, doubling to 30 s, at random in the upper half of each, so that
thousands of clients don't come back in the same instant). An idle link costs the store nothing.

**Adding a node adds its capacity.** A desktop opens on the node its connection reached when that
node has room in its `[budget] desktops`; else on the node up with the most room left, as `salsa
node list` shows it (each node writes its room in the store as it changes), reached through the
relay: the person, the agent or the agent run (which that node then drives) sees only a session
that opened. That node holds the desktop's place as the open arrives; when it has none left after
all (another open took it a moment before) or doesn't answer, the open goes to the next node with
room, so desktops opened at the same moment all open while any node has room. A node that has
written no row for 6 s is tried last. A desktop is refused (`at_capacity` for a person, `rate_limited` for an agent) only when
every node up is full, and a node that is gone is given nothing. A terminal takes no place in the
budget, and opens where its connection reached. While more than one node is up, an agent's
`[limits]` hold for the instance as a whole, counted in the store: its `sessions` exactly, whichever
nodes its opens reach, and its `calls_per_minute` out of one bucket for all its calls, so three
nodes give it 60 a minute, not 180. Its `jobs` are still counted on each node.

### When a node dies

A node that stops answering is **given up** by the others 15 s after its last beat, as a
restart of one server ends what it held and no more. One node does it, whichever sees it first
(its log: `gave up a node that stopped answering`, with what it took):

- **Its sessions end.** Their target legs died with the node: each is closed in the audit log
  `node_lost`, once, by the node that gave it up, and Live sessions lists them no more. A page
  that was on one, directly or through another node, says the node that held it stopped, and its
  Reopen opens a new session on a node that is up. An agent's handle on it answers 410
  `session_expired` through any node, and its agents' sandbox targets are removed (`target.removed`
  `node_lost`).
- **Its agent runs go on**, from the node that gave it up, as a restart resumes them: each says
  `resumed`, a run asleep wakes at the time it was given, a run that waited for a confirmation
  holds its call again (one entry in the Inbox, and no second notification), and a run its person
  stopped stays stopped. The confirmations held on the node are forgotten, as its own restart
  forgets them, and an embedder's events stream says `missed`, then lists the sessions open now.
- **When it comes back,** started again on its state directory, it is the same node: it takes
  back nothing that moved, and closes nothing a second time.

A node that only stood still (a machine paused, a store it couldn't reach) stops driving its runs
by its own clock once it hasn't reached the store for 10 s, before the others give it up: a run
has one driver. If they gave it up meanwhile, it finds out at its next beat, logs `the other nodes
gave this node … up`, acts on nothing they took, and its edge starts again in its place, as after a
crash, without the sessions the audit log says ended. All the nodes paused together (the machine
they run on, or every one of their machines) give no one up: a node counts another silent only for
the time it was awake itself.

### Removing a node

To take a node out of the instance, so that the others trust it no more, run on any node:

```sh
salsa node remove n2 --state-dir /var/lib/salsa
```

Its row and its key leave the store: `salsa node list` no longer shows it, and the other nodes
refuse its hellos. The recordings it made stay listed, `removed` (Node removed in the app), and
their pages and `salsa recording verify` say that node was removed: their files were in its state
directory's spool. A recording it was making when it stopped has the length and size it wrote as it
stopped. With `[storage]`, `salsa recording fetch` puts one back in a node's spool from the bucket,
and that node plays it. A node that is up is removed only with `--force`, since it stops and its sessions
end; without it, the command says what it holds:

```sh
salsa node remove n2 --force --state-dir /var/lib/salsa
```

If it is running, it finds out at its next beat (within 2 s), says why in its log and stops, exit 3.
Its state directory never starts again: its start is refused, naming `--join`, exit 3 too (a
service manager should leave it stopped: `RestartPreventExitStatus=3` in a systemd unit). To add that machine
again, join it as a new node, with a new token or the instance's file and a new state directory, as
above; it may take the same name. Removing a node doesn't take back what it was given: it still has the instance's keys and
the store's address. For a machine that may be in someone else's hands, also take its access to the
store away (its Postgres role, or the SQLite file's machine), change the instance's secrets, and
change the instance's file if it had one.

### Draining a node

To stop a node without cutting anyone off (to upgrade it, or its machine), drain it first, through
any node, or with the Nodes page's **Drain**:

```sh
salsa node drain n2 --state-dir /var/lib/salsa
```

Within 2 s it takes nothing new: a session, an agent's session or an agent run that reaches it opens
on a node that serves (over the relay, as for a full node), and a Salsa client's new link is
refused (503), so the client links again, after its wait, through its URL. Its `GET /readyz`
answers 503 `draining` (and `stopping` as it stops), where `/healthz` stays `ok`: **point your load
balancer's health check at `/readyz`**, so that it sends the node no new connection. What it holds
goes on: its sessions and runs to their end, and each client link that carries a stream of its own
sessions until that stream ends. Its idle client links are told to link again at once, to another
node. A client stream it carries for another node's session (a computer whose client dialed back
through it) moves to another node, as the client dials it again through its URL, with no byte lost
and no break in the session: a `salsa-client` from before this release ignores the ask, and the
drain waits for that stream to end. `salsa node list` says `draining` and what is left (`draining
(1 session, 1 run)`), then `drained` once nothing is: then stop it. A node started again stays
drained until you undrain it:

```sh
salsa node undrain n2 --state-dir /var/lib/salsa
```

**Unless your balancer cuts what an unhealthy node carries.** An AWS Network Load Balancer resets
every connection to a target its health check finds unhealthy, unless its target group turns that
off (`target_health_state.unhealthy.connection_termination.enabled = false`), and a `TCP_UDP` target
group, the one that carries HTTPS and WebTransport on one port, can't turn it off: in a test cluster on AWS, a
drain behind one cut every terminal and desktop on the node (`docs/reports/scale.md`). Behind such a balancer, check `/healthz` instead, which stays `ok` while a node drains:
the balancer then still sends the draining node some new connections, and it sends each new session
to a node that serves, over the relay, and refuses each new client link, as above. A node that dies
fails `/healthz` as it fails `/readyz`. Take the node out of the target group once it is drained.

The last node serving is drained only with `--last` (the Nodes page asks first): with no other node
to take what reaches it, it goes on opening new sessions itself until another node serves. An agent
run that lasts for days keeps its node draining all that while: stop the run, or let its node be
given up (a run another node gives up goes on from there).

### Upgrading a cluster

Upgrade the nodes one at a time, with no session cut, whether or not the new release changes the
store's schema (`salsa node list`'s `VERSION` column shows the store version each node runs):

1. `salsa node drain n2 --state-dir /var/lib/salsa`, and wait until `salsa node list --state-dir
   /var/lib/salsa` says `drained` for it.
2. Stop it (`systemctl stop salsa`, or SIGTERM to its `salsa serve`).
3. Put the new `salsa` (and `salsa-client` downloads, if you serve them) in place, and start it on
   the same state directory. It starts drained. When the release changes the store's schema, this
   first upgraded node brings the store to the new one, in one transaction, before it serves, and
   the nodes not yet upgraded run on beside it: the store takes two adjoining versions, the one it
   was at before the upgrade and the new one. Sessions, agent runs and client links go on across
   the two, each node reaching the others' over the relay as before. On a shared SQLite file, that
   node first keeps a backup of the store in its own state directory's `before-update/`; on
   Postgres it keeps none, and its log says that the store moved and how to go back: take one with
   `pg_dump` before you begin. While the store moves, for well under a
   second, the other nodes' writes wait for it.
4. `salsa node undrain n2 --state-dir /var/lib/salsa`: it serves again, and its `/readyz` says
   `ok`.
5. The next node, the same way. The CLIs of either release work on the store meanwhile.

Change skills once every node is upgraded: a node not yet upgraded answers a newer page's request
that it doesn't know with 401, which sends the page to the sign-in, and what was typed there is lost.

A new node of the new release joins once one node runs it: until then, `salsa serve --join` refuses
the older store and leaves it as it was.

To go back, do the same with the older release, node by node: it still runs on the store. No dump is
needed, and a dump goes back only with new state directories for the nodes: beside newer anchors,
`salsa audit verify` fails for good. To keep a node's name and recordings, copy `keys/`, `node` and
`spool/` from its old state directory into the new one before it starts, and nothing else.

Finish one upgrade before you start the next: the store takes the release it was at before the
upgrade and the new one, no older. A node of an older release refuses to start and says which
versions the store takes (`/var/lib/salsa-store/salsa.db has schema version 72; this salsa knows
70, and the store takes the salsa of schema versions 71 to 72: …`): upgrade it. And an upgraded
node doesn't bring the store to a schema that a node still running couldn't run on: it refuses to
start, and names those nodes (`… is at schema version 71, and this salsa's is 72: brought to it,
the store would take the salsa of schema versions 71 to 72, and these nodes run on it with an
older one (n3 at 10.0.0.7:8443, schema version 70). Upgrade them to …`). That is a node left over
from the upgrade before (upgrade it first), or a release whose notes say it removes what an older
one reads, and which release to go through first. A release from before nodes of two versions on
one store takes, after a schema change, the store it moved alone: the refusal names its older
nodes, and the upgrade from it goes on once they are stopped.

### The store on Postgres

One server keeps its store in `salsa.db`. For nodes on more than one machine, the store is a
Postgres database (version 13 or later) that every node reaches, and the nodes share no file at
all. Salsa makes its tables at the first node's start, in the database's default schema.

**Make the database,** as Postgres's superuser (`sudo -u postgres` on most systems): a role for
Salsa with a password, and a database it owns.

```sh
createuser --pwprompt salsa
createdb --owner salsa salsa
```

**The password** goes in a file of its own, which only the user that runs `salsa serve` reads; the
config names the file, and the URL holds no password (Salsa refuses one that does):

```sh
install -m 0600 /dev/null /etc/salsa/store-password
printf '%s\n' 'the password' >/etc/salsa/store-password
```

**The config,** the same `[store]` on every node:

```toml
[store]
url = "postgres://salsa@db.internal:5432/salsa"   # USER@HOST[:PORT]/DATABASE
password_file = "/etc/salsa/store-password"       # the login's password (SCRAM-SHA-256), if it needs one
connections = 6                                   # the most this node's server holds at once (default 6, up to 64)
```

A Unix socket's directory is the host, escaped (`postgres://salsa@%2Fvar%2Frun%2Fpostgresql/salsa`),
and then a login Postgres trusts by the user needs no password file. Over a network, turn TLS on
(below).

**TLS to the database.** The database's server needs a certificate for the name the nodes reach it
by (`db.internal` here), signed by a CA whose certificate the nodes are given. With a CA of your
own:

```sh
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -days 3650 \
  -subj "/CN=salsa store CA" -keyout store-ca.key -out store-ca.pem \
  -addext basicConstraints=critical,CA:TRUE -addext keyUsage=critical,keyCertSign,cRLSign
openssl req -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -subj "/CN=db.internal" \
  -keyout server.key -out server.csr
printf 'subjectAltName=DNS:db.internal\nextendedKeyUsage=serverAuth\n' >server.ext
openssl x509 -req -in server.csr -CA store-ca.pem -CAkey store-ca.key -days 825 \
  -extfile server.ext -out server.crt
```

Put `server.crt` and `server.key` in Postgres's data directory (the key 0600, owned by the user
Postgres runs as), turn TLS on in `postgresql.conf`, and let the nodes in over TLS alone, with
SCRAM, in `pg_hba.conf` (the network is the nodes'), then reload (`SELECT pg_reload_conf()`):

```
# postgresql.conf
ssl = on
ssl_cert_file = 'server.crt'
ssl_key_file = 'server.key'

# pg_hba.conf
hostssl salsa salsa 10.0.0.0/8 scram-sha-256
```

Each node is given the CA's certificate (`store-ca.pem`, PEM: one or more certificates; never its
key) and names it in `[store]`, with `sslmode=verify-full` in the URL:

```toml
[store]
url = "postgres://salsa@db.internal:5432/salsa?sslmode=verify-full"
password_file = "/etc/salsa/store-password"
ca_file = "/etc/salsa/store-ca.pem"   # relative paths are the config file's
```

A node with `ca_file` asks for TLS, verifies the server's certificate against that CA and the URL's
host name, and binds its SCRAM login to the TLS channel (`SCRAM-SHA-256-PLUS`, which Postgres
offers over TLS), so a server in the middle can't relay it. It refuses, with the reason, a server
that doesn't speak TLS (`it doesn't speak TLS`), a certificate the CA didn't sign (`isn't signed by
a CA of [store] ca_file`) and one for another name (`is for another host name (…), not
db.internal`): a node won't start, and a CLI says so. The URL names the server as its certificate
does: by `db.internal`, not its address, unless the certificate names that. `sslmode` may be left
out (`ca_file` alone means `verify-full`) or be `require` (the same with `ca_file`); with no
`ca_file`, `require` and `verify-full` are refused, as Salsa takes no certificate it can't verify,
and so are `verify-ca` (it skips the host name), `disable`, `allow` and `prefer` with `ca_file`,
and TLS over a Unix socket, where Postgres speaks none. The CA is read when the node starts:
replace the file and restart the node.

To see a node's own connection is TLS, from the database (`psql` as its superuser):
`SELECT usename, ssl, version FROM pg_stat_ssl JOIN pg_stat_activity USING (pid) WHERE
application_name = 'salsa'`.

Start each node with that config: the first as in "First run", the others with `--join` ("Adding a
node"). `path` and `url` are one store each, so a `[store]` has one of them.

**The CLIs** reach the store that the config names, with `--config`:

```sh
salsa target list --config /etc/salsa/salsa.toml --state-dir /var/lib/salsa
```

On a node's machine `--state-dir` alone finds it too: the node's start wrote where its store is in
the state directory (`store-path`), and the CLI reads the password file and the CA file named
there. The CLIs that
use the instance's keys (`salsa secret`, `salsa ca`, `salsa provider set` and `remove`) still need a
node's state directory, and refuse one that isn't (`isn't a node's state directory of this store's
instance`). Given `--state-dir` alone, a node's own directory (it holds the instance key) is taken
as it is, so `salsa ca show` there works while the database is away; given `--config`, they read the
store to compare its instance with the directory's.

**What a node's connections add up to.** A node holds at most `connections` (default 6) for its
server, and one more for its dialer: 7 by default. A CLI command holds one or two while it runs. Ten
nodes at the default hold 70, which fits Postgres's default `max_connections` (100, of which 3 are
kept for superusers) with room for the CLIs and your own `psql`. For more nodes, lower
`connections` or raise `max_connections`: nodes × (`connections` + 1), and some room, must fit.

**A backup is now two things:** the database's dump, which `pg_dump` takes while the nodes run (it
reads one snapshot), and one node's state directory's `keys/` and `tls/`, which hold the keys that
open what the store holds sealed. Each node's `node.key` is its own: a node that is lost joins
again.

**An update copies nothing here.** The backup that a first start on a newer release keeps in
`before-update/` is of a SQLite store alone. A store on Postgres moves to the new schema with no copy
of the database, the keys or anything else, and the start's log says so: take the two above before you
update.

```sh
pg_dump --format=custom --file salsa.dump "postgres://salsa@db.internal/salsa"
tar -C /var/lib/salsa -czf salsa-keys.tar.gz keys tls
```

To restore, into a new, empty database that the role owns, before any node starts on it:
`pg_restore --no-owner --dbname "postgres://salsa@db.internal/salsa" salsa.dump`, and the keys
into a state directory. A server on SQLite moves to Postgres with `salsa store copy` ("From one
machine to several", below).

**When Postgres goes away** (stopped, restarted, or the network to it down), the nodes carry on by
themselves; nobody restarts them.

- **People's sessions already open go on:** a terminal echoes, and closing one works. What the
  sessions write to the audit log meanwhile waits in each node's queue, in order, and is written
  when the database is back; a node stopped meanwhile loses what it holds (`audit entries lost`).
- **What needs the database is refused**, saying so: a person's launch reads "the server can't reach
  its database right now", and the API answers 503 `store_away`, which is retryable. A page whose
  connection dropped keeps trying to resume its session. An agent's calls are checked against the
  database each time (each DPoP proof is used once), so they are refused meanwhile, 503
  `store_away` over REST and MCP, and a token request 503 `temporarily_unavailable`: never as bad
  credentials, so an agent waits and tries again with the token it has. Its open sessions stay
  open.
- **When it is back,** the next request connects anew and works: a connection Postgres closed is
  dropped, never reused. A database that stops answering without closing its connections (a
  network that drops packets) fails a request within 30 s.
- **For long,** it is the outage model's: past `stale_after_s` (5 minutes by default) the node is
  fenced, and so on ("When the server can't read its revocations", below).

`salsa audit verify` after a long outage shows the log whole, the entries made meanwhile in it.

**A SQLite store that is slow, or held, answers the same way.** One server on SQLite writes its
changes together: the calls that changed something wait for one sync of the disk between them, so
200 agents opening sessions in the same second, or agents that ask for a token with every call,
are all answered on a disk whose sync takes 4 ms, and a sync that stalls for seconds holds the
calls made meanwhile and answers them when it ends. A change is still on disk before its caller
hears of it. What the server can't wait out is the file's write lock held for longer than 5 s:
another process's long transaction on `salsa.db`, or a `salsa` command whose own write met a
stalled disk. What needed the store then is refused 503 `store_away` (a token request 503
`temporarily_unavailable`), which says to try again, never 500; the audit's entries wait in their
queue and are written when the lock is free; and the next request works.

### What agents' runs take

**A server of 2 CPUs and 4 GB carried 40 agent runs at once**, each a step every 5 s, on computers
other than the server, with their recordings. Measured in December 2026 on an AWS `c7i.large` (2 vCPU
of amd64, 3.8 GB, a 30 GB disk), with SQLite and a scripted model that took 5 s for each step; a
model that takes longer asks less of the server ([the report](../reports/scale.md) has the rest):

| Runs at once | CPU, of the whole machine | Salsa's memory | Recordings and store |
|---|---|---|---|
| 1 on SSH | under 1% | 70 MB | 10 to 20 MB an hour |
| 16 on SSH | 3% | 190 MB | 0.3 GB an hour |
| 40 on SSH | 15% | 390 MB | 0.7 GB an hour |
| 1 on a desktop (VNC, 1280x800) | 1% | 200 MB | 0.15 GB an hour |
| 14 on desktops | 11% | 750 MB | 2 GB an hour |
| 20 on desktops | 16% | 1.2 GB | 3 GB an hour |
| 40 on desktops | 32% | 1.9 GB, 0.7 GB of the machine's left | 6 GB an hour |

- **The disk is what ends first:** at 40 desktop runs, a 30 GB disk is full in under five hours.
  Size it by the last column and the days you keep ("What recordings take", above). A desktop that
  changes more than these did (a terminal) records more. The store grew by 150 MB an hour of 30
  runs, over a third of it the models' conversations, which are no longer kept once a run ends.
  Its steps are kept. A store from before that update drops the old ones in the minutes after its start;
  its file stays the size it was, and new runs fill the room.
- **Memory** grows with the first 500 runs after a start, whose steps the server keeps at hand: by
  260 to 360 MB for runs of about 50 steps, and little after that.
- **Two limits come before the machine's**, and both are yours to raise: 16 runs going for each
  person (`[limits] runs`), and the desktops this server opens at once (`[budget] desktops`, 14 on
  this machine unless you set it). A run whose first desktop finds no place waits for one, and says
  so.
- **Not measured:** RDP desktops, larger screens, people watching many of them at once, and
  desktops that play video.

### From one machine to several

**First, whether you need to.** One server on SQLite carries a lot: on one machine of 16 vCPU and
64 GB, with an office's mix, about 1,000 sessions of the `lean` class (bound by the network, at 3
Mbps or less each on average), 250 to 400 of `full` with text at 1080p (bound by memory), 30 to 100
of `full` with full-motion video (bound by the CPU), and 50 to 100 per GPU of `strict` (the plan's
§5.3, indicative). Below that, one machine is the simpler thing to run: one process, one file to
back up, nothing to install. Several nodes are for more than one machine carries, or for an
instance that goes on when a machine is lost.

**The way there doesn't start over:** the store moves to Postgres whole, and the server keeps its
state directory. Every person keeps their passkeys and roles, every target, secret, skill and
provider stays, the audit log's chain goes on unbroken, the recordings stay where they are and play,
an enrolled Salsa client links again with no new code, and an agent run asleep on a wait wakes at the
time it was given.

1. Make the database, its password file and (over a network) its TLS, as in "The store on
   Postgres" above. It must be empty: the copy makes the tables.
2. Stop `salsa serve`. The copy refuses while a node of the store is up, naming it (a node killed
   rather than stopped counts as up for 15 s after its last beat).
3. Copy the store, as the user that runs `salsa serve`:

   ```sh
   salsa store copy --from /var/lib/salsa \
     --to "postgres://salsa@db.internal:5432/salsa?sslmode=verify-full" \
     --password-file /etc/salsa/store-password --ca-file /etc/salsa/store-ca.pem
   ```

   `--to`, `--password-file` and `--ca-file` are what `[store]`'s `url`, `password_file` and
   `ca_file` will say. It says what it copied: each table's rows, the audit log's length and its
   newest entry's hash, the same on both, and the schema's version. It copies into an empty
   database only, and refuses one that holds anything, naming what (a Salsa store copied there
   before, it says, is this instance's). The copy is one transaction: interrupted (the command
   killed, the database's connection lost), it leaves the database empty, and you run it again.
   `salsa.db` is left as it was.
4. Put the store in the config, and start `salsa serve` as before, on the same state directory,
   whose keys, recordings and anchors stay where they are:

   ```toml
   [store]
   url = "postgres://salsa@db.internal:5432/salsa?sslmode=verify-full"
   password_file = "/etc/salsa/store-password"
   ca_file = "/etc/salsa/store-ca.pem"
   ```

   ```sh
   salsa audit verify --state-dir /var/lib/salsa
   ```

   checks the audit log's chain from its first entry, across the copy (`audit entries 1–N: ok`,
   and how far the anchors bind it).
5. Add the other nodes, each on a machine of its own with this config: `salsa node token
   --state-dir /var/lib/salsa` on this one, then `salsa serve --join snj_… --config
   /etc/salsa/salsa.toml --state-dir /var/lib/salsa-2 …` on the new one ("Adding a node").
   `salsa node list --state-dir /var/lib/salsa` shows both, `up`.

There is no way back: nothing copies a store on Postgres to SQLite. Keep `salsa.db` until the store
on Postgres has served, as a fallback: going back to it (the `[store]` taken out of the config)
loses what was written on Postgres since.

## What needs you: the Operations page

Admin → Operations (`/app/admin/operations`, the API's `admin_operations_get`; an admin's or a
sysadmin's) says first what needs you, a line each, or that nothing does, and then:

- **Confirmations waiting:** each approver with agents' calls held for them, how many, and since
  when, whichever node holds the call.
- **The HTTPS certificate:** self-signed, `[tls]`'s or the ACME server's, its SHA-256 (what a Salsa client pins) and
  when it ends. A self-signed one is renewed while the server runs, within the hour of its last 30
  days (`salsa serve` writes the new files to `tls/`, which the edge's sandbox can't). A `[tls]`
  one is yours to replace: from 14 days before its end the page says so first, and the log says
  `the [tls] certificate nears its end` once a day. Replace `cert_file` and `key_file`, then
  restart `salsa serve`: the edge reads them only at its start. With `--acme` (`SALSA_ACME`), the
  ACME server's, which Salsa renews itself: the page says so first once a renewal is an hour late
  (its orders have failed: the log's `ACME: the order failed` says why), and while no certificate
  from the ACME server has come yet and browsers are shown the self-signed one.
- **The store, from this node:** whether the node is fenced, how old its last good reading of the
  kill log is, and `[outage]`'s settings ([When the server can't read its revocations](#when-the-server-cant-read-its-revocations)).
- **The node's disk:** what is free on the disk that holds its state directory, and when it is full
  at today's pace. Once that is within two days, or less than a tenth of it is free, and less than
  20 GB, the page says so first, the log says `the state directory's disk is nearly full` once a day,
  and you are told ([Before the disk is full](#before-the-disk-is-full)).

The certificate, the outage model and the disk are those of the node that answered; in a cluster,
each node has its own.

## Connections before sign-in

A connection holds a little of the server before it has proved anything: its TLS or QUIC
handshake, its first request, a session's `Hello`. Salsa bounds what one address can hold that
way, so that a flood of connections from one address that never sign in leaves everyone else's
sessions as they were:

```toml
[pre_auth]
per_address = 64        # connections one address (IPv6: its /64) may have before they
                        # authenticate (1-1000000)
quic_retry_above = 256  # QUIC handshakes under way beyond which a new client first proves its
                        # address (0-1000000)
uncapped = ["127.0.0.1", "::1"]  # addresses no cap applies to: a proxy before Salsa
```

- **A connection is unproven** from its accept until its first request begins (over TCP), or
  until its WebTransport session request is answered (over QUIC); and a WSS or WebTransport
  session until its ticket is accepted. The TLS handshake has 5 s, the first request 5 s after it,
  the QUIC handshake with the session request 5 s, and a session's `Hello` 5 s: one that misses
  its deadline is closed.
- **Past `per_address`** a TCP connection is closed as it is accepted, a WebSocket upgrade answered
  429, and a QUIC connection from an address it has proved refused. One that hasn't proved its
  address (its source could be forged, to shut out the address it names) is asked to, with a
  QUIC Retry, as every new one is while `quic_retry_above` handshakes are under way.
- **What was refused is counted:** `pre-auth refusals` in the log (at warn, at most every 10 s,
  with the counts since the last line by transport and reason, and the address of the latest),
  and `salsa.pre_auth.refused` and `salsa.pre_auth.retried` in the [telemetry](#telemetry-and-flight-records).
- **`uncapped`** replaces the default list. The host's own loopback addresses are on it because a
  proxy on the host, and a developer's tools, connect from them; list a proxy elsewhere too
  ([Behind a proxy you already run](#behind-a-proxy-you-already-run)), or `[]` for none. In a
  cluster on several machines, list the nodes' addresses as well: a node opens a connection to
  another for each session it carries there, and after a node's restart many pages resume at
  once.

## Telemetry and flight records

Name an OpenTelemetry collector, and the server sends it its metrics over OTLP/HTTP (JSON), every
`interval_s`, and each call an agent makes as a span:

```toml
[telemetry]
otlp = "https://collector.example.com:4318"   # https only: metrics go to /v1/metrics under it,
                                               # spans to /v1/traces
ca_file = "collector-ca.pem"                   # optional: its CA, when the web PKI doesn't vouch for it
interval_s = 60                                # optional: 1 to 3600
```

They are `salsa.sessions.open` (now, by `kind`: terminal, desktop or agent),
`salsa.sessions.opened` and `salsa.sessions.closed` (since the server started, by `kind`, and by
`reason` for a close), `salsa.pre_auth.refused` (connections refused before they authenticated,
since the server started, by `transport`, `tcp` or `quic`, and `reason`, `per_address` or
`deadline`) and `salsa.pre_auth.retried` (QUIC clients asked to prove their address: [Connections
before sign-in](#connections-before-sign-in)), and with `[siem]` `salsa.audit.export.lag`, the
audit entries the SIEM hasn't had yet. No label names a session, a person or a target. The resource names the node
(`service.instance.id`, its `[node] name`) and the host (`host.name`). With several nodes, each
sends the sessions it holds, as a series of its own: sum `salsa.sessions.open` over
`service.instance.id` for the instance's, which counts each session once, wherever it was reached.
Only the node exporting to the SIEM sends `salsa.audit.export.lag`. A collector that is down is said once in
the log (`telemetry export failing`, naming the endpoint that failed: `/v1/metrics` or
`/v1/traces`), and nothing waits for it. Each endpoint's export goes whatever came of the other's:
a backend that takes traces alone still gets the spans.

**With a GPU** (`[gpu]`, [GPU encoding](../homelab.md#gpu-encoding)), while its encode broker is
ready, the metrics say how full it is: `salsa.gpu.broker.sessions`, the desktops it encodes now,
and `salsa.gpu.broker.capacity`, `[gpu] sessions`. On NVENC the broker also reads the GPU through
NVML every 5 s: `hw.gpu.utilization` with `hw.gpu.task` `encoder` (the encoder's busy share, 0 to
1), `hw.gpu.memory.usage` and `hw.gpu.memory.limit` (bytes), and `salsa.gpu.encoder.sessions`,
`salsa.gpu.encoder.fps` and `salsa.gpu.encoder.latency` (µs): NVENC's sessions on the GPU, every
process's, with their mean rate and latency. Each is a gauge labelled by the GPU alone (`hw.id`,
`gpu0` for CUDA device 0; `hw.name`; `salsa.gpu.backend`). NVML is `libnvidia-ml.so.1`, which
`[gpu] driver_dir` must hold beside `libcuda.so.1`; where it doesn't load, the broker logs `no GPU
telemetry: …` once and encodes as before, and only the broker's two metrics are sent. A reading the
GPU doesn't give (a GeForce's encoder statistics, say) is left out rather than sent as 0.

**Agents' calls are spans**, so that an agent's work shows in your traces beside the rest of your
systems. Every call recorded on an agent session (REST, MCP, or a run's in the app) is one span
named `execute_tool TOOL` (`execute_tool shell_run`), of kind server, from the request's arrival to
the end of its reply, with the OpenTelemetry GenAI conventions' attributes:

| Attribute | Value |
|---|---|
| `gen_ai.operation.name` | `execute_tool` |
| `gen_ai.tool.name` | the tool: `session_open`, `shell_run`, `act`… |
| `gen_ai.conversation.id` | the run's name, when the session is in a named run (a `run_id`'s `RUN`, or a run in the app) |
| `error.type` | on a call that failed, with the span's status `ERROR`: Salsa's error code (`policy_denied`, `session_expired`…), a JSON-RPC error's number, `incomplete` when the client went before the reply ended (or before it began, or the call's run was stopped), or `_OTHER` |
| `salsa.call.outcome` | `complete`, `error`, `rpc_error`, `input_required` (the call asked for a confirmation) or `incomplete`: the trajectory export's word |
| `salsa.session.id`, `salsa.call` | the session, and the call's number in its recording: `salsa recording export --format trajectory` has that call's arguments and result |
| `salsa.target`, `salsa.principal.id` | the target's name, and the id of the principal whose session it is |
| `salsa.api`, `salsa.run.id` | `rest` or `mcp`, and the call's `run_id` when it has one |
| `http.response.status_code` | a REST call's HTTP status, when its reply began |
| `mcp.method.name`, `jsonrpc.request.id` | an MCP call's: `tools/call`, and its JSON-RPC id (one of up to 128 bytes) |

A span never holds a call's arguments, its result or an error's message: those are in the
recording alone.

- **In the caller's trace.** An agent that sends a W3C trace context with a call (the `traceparent`
  header, or for MCP `params._meta.traceparent`, where a traced MCP client puts it) gets the call's
  span as a child of its own span, in its trace. When the context says the caller didn't sample
  the trace, the call has no span.
- **Without one,** the calls of a named run are one trace, and the calls of a session in no named
  run are one trace, each a root span: a run's work reads as one.
- **Several nodes:** a call's span comes from the node that holds its session
  (`service.instance.id`), whichever node the agent reached.
- **Delivery:** spans go after each interval's metrics, and sooner once 512 wait. Up to 2,048 wait
  for a collector that is down; past that the oldest are dropped, and the log says how many once
  an export goes through (`telemetry spans dropped`). A span the collector took but didn't answer
  for can arrive twice, with the same span id. What waits when the server stops is sent once
  more as it does; spans aren't kept across a restart.

The server also keeps a **flight record** of each open session: its last 256 events, at debug
level from Salsa's own code whatever the log's level. When a session ends in a failure (its adapter,
its recording or its display failed, or an error), its record is written to
`flight/SESSION.jsonl` in the state directory, its first line saying which session and why. To
have every open session's record written now (a session that misbehaves but hasn't failed):

```sh
touch /var/lib/salsa/flight/dump   # written within a second; the server removes the file
```

The newest 100 records are kept. They can name what the log at its usual level doesn't, so they
are as private as the state directory.

## When a process dies

`salsa serve` is a tree of processes: the supervisor (`salsa serve` itself), the keys process, the
edge (which serves the page and the API), the dialer (which opens connections to targets), one
adapter per session, and for each person's desktop `salsa frame` and `salsa encode` (or the GPU
broker, with `[gpu]`). When one of them dies, killed or crashed, this is what happens, and what to
do:

| Process | What happens | What to do |
|---|---|---|
| The supervisor (`salsa serve`) | Every other process dies with it at once. Open sessions end; browsers show the session closed. | Start `salsa serve` again (the systemd unit below does). |
| The keys process | serve logs `the keys process exited`, shuts the edge down as for a stop (sessions close with `shutdown`), and exits 1 within 2 s. | Start it again. |
| The edge | serve logs `the edge exited` and starts another edge at once (`another edge is ready in the dead one's place`), which serves the same port. People's terminal sessions go on: their shells stay where they were, and each open page resumes its session within seconds. So do agents' sessions on your targets: an agent's handle answers on the new edge as before, its jobs never stopped, and only the calls in progress at the death fail (the agent calls again). Agent runs go on on the same runner, with nothing done twice: a run that was waiting for its model gets the answer, and a command the run was waiting on is reported to the model as interrupted (it may or may not have finished), so the model checks before it goes on. A person watching an agent's job in a terminal goes on watching it, and one who had taken the agent's session over still holds it: the agent waits until they hand it back (if their page doesn't come back within `--session-linger`, the session is paused, as when they close it). People's desktops on your targets go on too, on the same remote session: the new edge starts each one's display again, and each open page resumes it within seconds from a fresh picture. A thousand of them resume at the pace of `[resync]` (about 50 a second by default), each keeping its last picture until its turn. A person's rdp desktop that runs lean, one whose host can't make a fresh picture when asked (an rdp target no readiness probe found to reset or reconnect), agents' desktops, sessions on agents' sandbox targets and suspended agent sessions end (their audit entries close with `unclean_shutdown`). A sixth death within 10 minutes stops serve as below: `the edge died 5 times within 600s; stopping`, and it exits 1 within 2 s. So does an edge that can't start again within 60 s. | Nothing, unless serve stopped: then start it again, and read the log above `the edge exited` for why the edge died. |
| The dialer | serve logs `the dialer exited`, shuts the edge down as for a stop, and exits 1 within 2 s. | Start it again. |
| An adapter | Its session alone ends: a terminal with `adapter_failed`, an agent's handle answers 410 `session_expired` after it. Other sessions go on. Its recording verifies `incomplete`. | Nothing: open the session again. |
| `salsa frame` or `salsa encode` | Its desktop session ends with `display_failed` within 5 s; its recording verifies complete. Others go on. | Nothing: open the desktop again. |
| The GPU broker | The desktops it encodes end with `display_failed`; serve logs `gpu broker exited …; desktops encode in software from now`, and later desktops get their own `salsa encode`. | Restart `salsa serve` when convenient, to use the GPU again. |

Only the edge is restarted in place, and only terminal sessions survive it, people's and agents', with agent runs' runners,
and people's desktops whose host makes a fresh picture when asked. A display process that dies is
started again at the session's next picture where its host makes one, and otherwise ends its
session.

How much each death costs is measured: `docs/reports/slo.md` is the SLO report of the chaos
suite, which kills the supervisor, the keys process, the edge, the dialer and an adapter under
people's terminal sessions (not yet `salsa frame`, `salsa encode` or the GPU broker) and says how
many sessions each ended, how soon the rest resumed, how soon a new session could be opened, and
how much of what a person saw the recording lacked. Run it yourself from a checkout's dev shell,
after `cargo build --release`: `target/release/salsa-dev bench chaos --report slo.md` (about 15 s;
`--fault NAME`, repeatable, runs only `adapter`, `edge`, `keys`, `dialer` or `supervisor`).

### When the server can't read its revocations

A server that can't tell whether someone was revoked must not go on as if nobody was. Salsa reads
its store's **kill log** (the kills and lifts of agents) ten times a second, and knows how old its
last good reading is. (A SQLite store that nothing is committed to is not read ten times a second: the server waits
for a write to the store's file and reads then, so a kill is seen as it is written, and it
still reads once a second.) What it does depends on that age. `[outage]` sets it:

```toml
[outage]
stale_after_s = 300   # T, 5 to 3600 s: past it the server is fenced
locking = "lease"     # or "fail_closed": freeze input at T, end every session at twice T
lease_s = 14400       # 10 to 86400 s, more than T: every session ends once the reading is this old
```

| The reading's age | What the server does |
|---|---|
| T (`stale_after_s`) | It is **fenced**: it opens, resumes and joins nothing, and logs `the node is fenced` (at warn) with the age. A person's page says the server can't check access right now, and an agent's open gets 503 `target_unavailable`, which is retryable. With `locking = "fail_closed"`, every session's input is frozen as well: a person's page says input is paused (what they type is dropped, never written later), and an agent's calls on its open sessions get the same 503. |
| 2 × T, with `locking = "fail_closed"` | Every session ends: a person's page says the server couldn't check for too long, an agent's handle is gone, and each `session.closed` in the audit log has the reason `store_lost`. The log says `sessions ended: the store is lost` (at error). |
| `lease_s` | Every session ends the same way, whatever the locking. |

Admin → Operations shows the node that answered it: fenced or not, how old its last good reading
is, and `[outage]`'s settings. When the log is read again, the server logs `the fence lifted`; under `fail_closed` frozen
sessions get their input back, with a notice, and nothing typed meanwhile arrives. A machine that
was suspended counts the time it slept.

What stops the readings is a store that can't be read: the log says `kill log unreadable`, with
the store's error, once a minute while it lasts. On one machine that is a damaged or missing
`salsa.db`; look there first. Until T nothing changes for anyone, so a store that is away for a
moment (a backup's lock, a slow disk) is never noticed.

`lease` suits most servers: sessions ride out a short outage and end after four hours of one. Use
`fail_closed` where a session that can't be revoked must not go on, at the price that an outage of
ten minutes ends everyone's work.

**A stop takes at most 2 s, even when the disk doesn't answer.** A stop (SIGTERM, Ctrl-C,
`systemctl stop`) gives up on each write that the state directory's disk doesn't finish in time,
and logs what it gave up:

- every session still open ends, a person's as an agent's: each adapter writes its recording's
  last segment within 1 s, or leaves the recording to verify `incomplete` (`recording ended …
  complete=false`), and its row in the store is ended with the recording's length and size, so
  that no node lists it `live` once this one is gone;
- the edge writes what it has queued for the audit log within 1.4 s, or logs `audit entries lost
  count=N`;
- at 1.6 s, `salsa serve` kills the edge if it is still there (`the edge didn't exit within 1.6s;
  killing it`).

A process caught inside a write to a disk that doesn't answer can't end until the write returns,
SIGKILL or not. At 1.7 s, `salsa serve` stops waiting for such processes. It logs `stopping without
reaping …` with each one's name and pid, and exits 1. Each of them dies once its write returns. If
the edge is among them, it keeps the port until then, and a new `salsa serve` can't listen on it.
What to do: look at the disk (`dmesg`, `iostat -x 1`). Start `salsa serve` again once `ps` no longer
shows the processes it named.

**One `salsa serve` runs on a state directory at a time.** A second refuses to start, says which
directory it is and exits 1: `a salsa serve already runs on the state directory …`. Stop the first,
or give the second a directory of its own (`--state-dir`, or a volume of its own for a container);
nodes that share a store on Postgres each have their own. The lock goes with the process, so a
server that was killed never keeps the next one out, and the `salsa` commands run beside the server
as ever. On a file system without locks (some network ones) `salsa serve` says it can't tell, and
starts.

An older release started the second server too, and both wrote the anchor log. The next start then
refuses with `anchor N: it is on line M: … it and the anchor on line N both follow anchor N-1, as
when two servers ran on this state directory at once: the anchor log is damaged`. That is what two
servers leave, but it proves nothing about who wrote the file: anyone who can write it can make it
look so. So first see that it fits: two servers ran then (the service's log, `docker ps -a`), and
if you have a witness, that its copy holds the anchors up to N-1. Then, with no `salsa serve`
running:

```sh
cd /var/lib/salsa/anchors
mv anchors.jsonl anchors.jsonl.two-servers   # keep it: it is the evidence up to anchor N-1
```

and start `salsa serve`. It begins a new anchor log, whose first anchors hold every recording still
in the spool and the audit log's head as they are now. What that log can't show is that they were
the same before it began: keep the old one for that. A witness that has the old anchors reports two
different anchors with the same number from then on, so give a file witness a new path; and
recordings uploaded to a bucket need a new `prefix` (`uploads` says so).

**A start after a crash needs no clean-up by hand**, after any of these or a power loss. Started
again on the same state directory, `salsa serve`:

- closes in the audit log every session the crash left open, with `session.closed` reason
  `unclean_shutdown` (its owner as actor), and logs `audit: closed N sessions an unclean shutdown
  left open`;
- removes the spool's `.ID.rec.tmp` files, recording headers never put in place (`spool: removed
  N temporary files`), and the empty per-session cgroups of the old run (`cgroups: removed N
  directories a previous run left`), so the GPU broker starts again too;
- anchors, within seconds, every whole segment of the recordings the crash cut short: they
  verify `ok`, `incomplete`;
- keeps every agent's job reachable: a job is recorded before its command starts, so a detached
  job, even one still in its first wait when the server died, is read to its end with `salsa job
  TARGET:JOB` (and stopped with `salsa agent kill`).

What the edge had queued for the audit log in the last milliseconds before a SIGKILL is lost; a
clean stop writes it. To check a state directory after a crash (each command is read-only, safe
while the server runs, and exits 1 on damage):

```sh
salsa audit verify --state-dir /var/lib/salsa
salsa anchor verify --state-dir /var/lib/salsa
salsa recording list --state-dir /var/lib/salsa
salsa recording verify REC --state-dir /var/lib/salsa
```

Under systemd, the unit in [Sandboxes, uids and cgroups](../homelab.md#sandboxes-uids-and-cgroups)
has `Restart=on-failure` and `RestartSec=1s`: when `salsa serve` exits 1 or is killed, systemd
kills what is left of the tree (`KillMode=mixed`) and starts it again a second later, and the start
is clean as above.

## Trying it on one machine

From a checkout, in the dev shell of [Build from source](#build-from-source):

- `just demo` builds the release binary and serves the vision demo on https://localhost:8446 in
  login mode, from a fresh state directory: sign in as alice@example.test with the password
  `password`, and open dev-ssh, prod-ssh, dev-vnc and dev-rdp, which run on the same machine.
  Ctrl-C stops everything. Its certificate is self-signed: accept it in the browser. If the page
  ends on `Transport: WSS` (a session's Details), the browser tried `localhost`'s `::1` first: map `localhost` to
  127.0.0.1 for it (Chromium's `--host-resolver-rules="MAP localhost 127.0.0.1"`).
- `just dev-ssh` serves https://127.0.0.1:8443 in `--dev` mode, with no sign-in, and the same
  kinds of targets.

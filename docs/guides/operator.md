# Running Salsa

For the operator: the person who installs Salsa, gives it a name and a certificate, and keeps it
running. This page takes you from nothing to a server that people and agents use. To try Salsa on
one machine, for yourself alone, start at the README's [Quick
start](../../README.md#quick-start).

Salsa is one program, `salsa`, and runs three ways. Choose the first unless it can't serve you:

- **[Its container image](#salsa-in-a-container),** `merameclabs/salsa`: one `docker run`, or a
  compose file, with its state in a volume. An update is a new image on the same volume.
- **[The release binary](#the-release-binary),** when you can't run containers, or want Salsa under
  your own service manager: one file and the GCC runtime library beside it, as a systemd service.
- **[A build from source](#build-from-source),** when you change Salsa, or need a build the release
  doesn't make (for an x86_64 CPU without AVX2).

Once it runs, the rest of this page sets it up: [the first admin and the config
file](#first-run), [what to check before others use it](#before-others-use-it),
[connections](#terminals-ssh-targets), [people](#people-and-roles), and [what to back
up](#the-state-directory). The operator's other pages go deeper, one subject each:

| Page | What it covers |
|---|---|
| [Keeping Salsa running](operator-upkeep.md) | The Operations page, a changed config without a restart, what happens when a process dies or the store can't be read, connection limits before sign-in, sizing |
| [Recordings, the audit log and telemetry](operator-records.md) | What recordings take, a full disk, recordings in an S3 bucket, the audit log in a SIEM, OpenTelemetry metrics and traces |
| [The Salsa client](operator-clients.md) | Computers Salsa can't dial: enrolling one, enrolling a fleet, updating the fleet's clients |
| [Agents: providers, notifications and chat](operator-agents.md) | Model providers, speech to text, Web Push and e-mail, Microsoft Teams, Slack and Discord |
| [Several nodes](operator-cluster.md) | One instance on more than one machine: nodes, the store on Postgres, draining and upgrading, the compose cluster |
| [Guacamole's encrypted JSON](operator-guacamole-json.md) | An application that signs its users in to Guacamole with `guacamole-auth-json`, pointed at Salsa |
| [Configuration and CLI reference](operator-reference.md) | Every flag of `salsa serve`, every table of the config file, every command |

[Administering Salsa](admin.md) is for the admin who works in the app, and [Salsa in a
homelab](../homelab.md) sets Salsa up on a home or lab network.

## What you need

- **A Linux host,** arm64 (aarch64) or amd64 (x86_64 with AVX2: Intel Haswell, AMD Excavator or
  newer). For the image: Docker Engine, or rootless Podman 5 or later. For the release binary: glibc
  2.39 or newer (Ubuntu 24.04, Debian 13, Fedora 40 and later).
- **One port,** TCP and UDP with the same number (8443 below). HTTPS and WSS use TCP;
  WebTransport is QUIC, on the UDP side. Open both in the firewall
  ([WebTransport](../homelab.md#webtransport)).
- **A DNS name,** to serve anyone beyond the host itself. Salsa gets the certificate for it from
  Let's Encrypt, or takes yours ([For others](#for-others-a-name-and-a-certificate)). An IP
  address won't do: a passkey belongs to a name.
- **An OIDC identity provider,** only if people are to sign in with one (Keycloak, Authentik, Dex,
  Google, Microsoft Entra ID and the like); it must say their email is verified. Without one,
  people sign in with passkeys alone.
- **The targets:** SSH hosts, VNC servers and RDP hosts that Salsa's host can reach, or computers
  that run [the Salsa client](operator-clients.md) and reach Salsa instead.

## Salsa in a container

One container serves Salsa, with its state in a volume. The image is `merameclabs/salsa` on Docker
Hub, for arm64 and amd64 under one name.

<!-- unpublished-note -->
> [!NOTE]
> Salsa's container image, release and packages are not published yet, so the commands here that
> pull `merameclabs/salsa`, download a release or install a published package don't work today.
> What works today is a build from source, in a clone of the repository:
> `nix develop -c just demo-local` runs Salsa on this machine with three targets, and
> `nix develop -c just release` builds the binary.

- **What is in it:** the `salsa` binary and the libraries it links, and nothing else: no shell and
  no package manager. It runs as the user `salsa` (uid and gid 10001), never root.
- **Where things are:** the state in `/var/lib/salsa`, a volume; the config in
  `/etc/salsa/salsa.toml`, which has no table in it until you mount your own; port 8443, TCP
  (HTTP) and UDP (WebTransport).
- **Its tags:** `latest` is the newest release, and the commands below run it. A version,
  `merameclabs/salsa:0.2.0-dev.N`, is one release and only ever that one: name it in place of
  `merameclabs/salsa` to choose when you update. `sha-COMMIT` (the commit's first 12 characters)
  is the image of that commit. `docker exec salsa salsa version` says which version and commit
  run.
- **The amd64 image needs AVX2:** on an older CPU it can stop with an illegal instruction. Build
  one for that CPU [from source](#build-from-source).
- **Where it was tried:** Docker Engine on Ubuntu 24.04 (arm64 and amd64), and rootless Podman 5
  and 6 on Fedora 44 and 45 (arm64). Docker Desktop on a Mac hasn't been tried.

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

1. The first line writes the image's seccomp profile to `salsa-seccomp.json`: Docker's default
   profile with one call added, which Salsa's own sandbox needs ([The full
   sandbox](#the-full-sandbox)).
2. The second starts Salsa, hardened: a read-only root (Salsa writes only its volume), no
   capability, and no process that can gain a privilege.
3. The last prints the first-run link, `http://localhost:8443/app/setup#code=…`. Open it in a
   browser on the Docker host, type your email and name, and make a passkey: you are the first
   admin.

The README's [quick start](../../README.md#quick-start) goes on from there: a first connection,
its terminal, and an agent's first task. From inside the container, the Docker host is
`172.17.0.1` on Docker's default network. With the browser on another computer, reach Salsa
through SSH and open the link there as it is (`ssh -N -L 8443:127.0.0.1:8443 DOCKER_HOST`).

**Plain HTTP, to the Docker host alone.** Browsers count `http://localhost` as a secure context,
so passkeys work there with no certificate. The image runs `salsa serve --container`, which serves
`http://localhost` only to connections the host itself makes, and closes one from any other
address (the log says `a plain HTTP connection from beyond the container's host refused`). Keep
the `127.0.0.1` in `-p`: with some runtimes it is the only guard.

**To use another port,** publish it, and give Salsa the public URL with that port:

```sh
docker run -d --name salsa --restart unless-stopped \
  --read-only --cap-drop ALL --security-opt no-new-privileges \
  --security-opt seccomp=salsa-seccomp.json \
  -p 127.0.0.1:9443:8443 -p 127.0.0.1:9443:8443/udp \
  -e SALSA_PUBLIC_URL=http://localhost:9443 \
  -v salsa:/var/lib/salsa merameclabs/salsa
```

**The container is set up from its environment.** Give nothing after the image's name: its
command stays the image's own. `salsa serve` reads `SALSA_PUBLIC_URL`, `SALSA_ACME`,
`SALSA_ACME_EMAIL`, `SALSA_ACME_CA_FILE`, `SALSA_WEBTRANSPORT` and `SALSA_INSTANCE_FILE`, each
where no flag gives its setting ([the reference](operator-reference.md#salsa-serve) has each).
The log says at the start which settings came from there, and a wrong value is refused naming its
variable. No variable takes a password or a key: `docker inspect` shows a container's environment
to anyone who may run it, so secrets stay in files that the config names.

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
- **`SALSA_ACME`** is `letsencrypt`, `letsencrypt-staging` (whose certificates browsers don't
  trust: for trying the setup without Let's Encrypt's [rate
  limits](https://letsencrypt.org/docs/rate-limits/)), or another ACME directory's https URL. For
  a private ACME server (step-ca, say), mount its CA and name it with
  `SALSA_ACME_CA_FILE=/etc/salsa/acme-ca.pem`. Changing `SALSA_ACME` orders a certificate from the
  new directory at the next start.
- **The first certificate** comes within seconds of the start, and the log says so: `ACME: serving
  a new certificate name=salsa.example.com …`. Until it comes, Salsa serves a self-signed one. Each
  certificate is renewed once a third of its life is left, with no restart: sessions go on.
- **When it fails,** the log says why, what to change, and when Salsa tries again (after 2
  minutes, doubling up to an hour, or later if the ACME server asks). A certificate Salsa has goes
  on being served until it ends.
- **Its keys,** the ACME account's and the certificate's, are in the volume, in `acme/`, and in a
  [backup](#backing-up).
- **Not for a cluster:** a node of [several containers as one
  instance](operator-cluster.md#several-containers-as-one-instance) refuses `SALSA_ACME` at the
  start, and serves the certificate from files.

**Certificate files instead,** for a certificate from your own CA, or one another ACME client
renews. Put the config, the certificate and its key in a directory, the key readable by the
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

A replaced certificate takes effect at the next restart (`docker restart salsa`). An `https` public
URL with neither `SALSA_ACME` nor `[tls]` is refused at the start (exit 2): in a container Salsa's
own certificate is a self-signed one for `localhost`, which browsers refuse, and passkeys with it.

**No public name?** On a home network or a VPN, where Let's Encrypt can't reach the server,
`salsa cert` makes the certificate and an authority for your phones and computers to trust: [A
certificate for a private name](#a-certificate-for-a-private-name).

### Behind a proxy you already run

Salsa ends TLS itself. So a proxy you already run (Traefik, Caddy, nginx) passes Salsa's
connections through whole, chosen by the name the browser asks for (SNI): Traefik's TCP router with
`HostSNI` and `tls.passthrough`, nginx's `stream` with `ssl_preread`, Caddy's `layer4` app.

- **The public URL** names the proxy's port (`https://salsa.home.example` when it listens on 443).
- **Salsa sees every connection come from the proxy's address.** List that address in `[pre_auth]
  uncapped` ([Connections before sign-in](operator-upkeep.md#connections-before-sign-in)): else
  everyone's new connections share one address's allowance.
- **WebTransport doesn't go through such a proxy:** it is QUIC, over UDP, which TCP passthrough
  doesn't carry. Add `-e SALSA_WEBTRANSPORT=off`, and pages reach Salsa over WSS with no
  WebTransport tried first.
- **A proxy that ends TLS itself** and speaks plain HTTP to Salsa isn't supported: Salsa serves
  plain HTTP to `http://localhost` alone.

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
      # 8443) below; for others, see "For others".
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

`--wait` returns once Salsa answers its health check, by which time the first-run link is in its
log. Compose reads `salsa-seccomp.json` from the compose file's directory, and refuses to make the
container without it.

To serve others, as in [For others](#for-others-a-name-and-a-certificate): `SALSA_PUBLIC_URL` with
the name, the ports on every address (`"8443:8443/tcp"`), and the `/etc/salsa` volume
(`/etc/salsa:/etc/salsa:ro`).

### With Podman

Podman runs the same image rootless, as your own user, with no daemon: the commands above with
`podman` in place of `docker`, and three changes.

- **The image by its full name,** `docker.io/merameclabs/salsa`: without a terminal to ask on,
  Podman refuses a short name. An image you built has another name once `podman load` has it:
  `podman tag localhost/merameclabs/salsa docker.io/merameclabs/salsa`.
- **Kept up by your user's systemd:** with no daemon, the container runs under your user's
  services, which systemd stops when your last session ends unless lingering is on for your user
  (`sudo loginctl enable-linger "$USER"`). With it on, the container outlasts your logout, but
  nothing starts it when the machine starts. A Quadlet unit does, below.
- **The host, from inside the container,** isn't its gateway: Podman names the host
  `host.containers.internal`, a link-local address, which Salsa refuses to dial. To make the host
  itself a connection, add `--network pasta:--map-gw` (in the unit below, `Network=pasta:--map-gw`):
  the container's gateway (`ip route show default`) then reaches the host as its loopback does.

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

Salsa serves `http://localhost:8443` to the host alone, as under Docker. `podman exec salsa salsa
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
# The URL browsers use. For another port, change it here and the host's port (the first 8443)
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

Put it in `~/.config/containers/systemd/`, beside the profile, and start it:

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

### Stopping, starting and the CLI

- **`docker stop salsa`** stops Salsa within 2 s. **`docker start salsa`,** or a new container on
  the same volume, keeps everything: the passkeys, the people, the connections, the recordings and
  the audit log.
- **The health check** is the image's own: `docker ps` shows `(healthy)`.
- **The CLI** runs in the container, on the volume's state: `docker exec salsa salsa user list`.
  Every `salsa …` command on the operator's pages runs that way in a container, without its
  `--state-dir`.
- **Refused at the start, with the reason** in `docker logs salsa`: a volume the container's user
  (uid 10001) can't write, and an `https` public URL with no certificate.

### Backing up

One command, while Salsa runs and people use it:

```sh
(umask 077; docker exec salsa salsa store backup > salsa-backup.tar)
```

It writes one tar with what a restore needs: the store (one consistent snapshot), the keys, the
certificate, the anchors, the recordings, and the node's name. `--no-recordings` leaves the
recordings out, for a large spool, or one that `[storage]` keeps [in a
bucket](operator-records.md#recordings-in-a-bucket). With Compose, `docker compose exec -T salsa
salsa store backup > salsa-backup.tar`.

**Keep it as you would the keys themselves:** whoever has it can sign in to every host that trusts
Salsa's CA, and read the vault's passwords. The `umask 077` makes the file yours alone. It isn't
encrypted; for a copy kept off the host, encrypt it on its way ([age](https://age-encryption.org)
is one way: `docker exec salsa salsa store backup | age -p > salsa-backup.tar.age`).

**To restore,** onto a new volume (or on another Docker host), then start Salsa on it:

```sh
docker run --rm -i -v salsa-restored:/var/lib/salsa merameclabs/salsa store restore < salsa-backup.tar
```

The same `docker run` as before, with `-v salsa-restored:/var/lib/salsa`, then serves it: the same
server, whose admins sign in with the same passkeys. A restore writes into an empty volume only,
and checks the audit log against its anchors before it writes anything. What happened after the
backup isn't in it: take one on a schedule, and before each change you may want to undo.

### Updating

```sh
docker tag merameclabs/salsa merameclabs/salsa:before
docker pull merameclabs/salsa
(umask 077; docker run --rm -v salsa:/var/lib/salsa merameclabs/salsa store backup > before-update.tar)
docker stop salsa && docker rm salsa
docker run --rm merameclabs/salsa seccomp-profile > salsa-seccomp.json
```

then the same `docker run` as before: the new container starts on the same volume, and everything
is kept. The first line keeps the older image under a name of its own, `merameclabs/salsa:before`,
to [go back](#going-back) to. The profile is written again because a newer image can need a call
more. (With a version you pinned, pull that tag and name it in `docker run`; for an image you
built, `docker load` it instead of the pull.)

With Compose:

```sh
docker tag merameclabs/salsa merameclabs/salsa:before
docker compose pull
(umask 077; docker compose run --rm -T salsa store backup > before-update.tar)
docker run --rm merameclabs/salsa seccomp-profile > salsa-seccomp.json
docker compose up -d --wait
```

**When the newer release changes the store's schema,** its first start moves the store to the new
one before it serves. First it keeps a backup of the store as it was, by itself, in the state
directory's `before-update/`, which needs the size of `salsa.db` free. Nothing answers until
then: the log says how much is copied, and the image's health check stays `starting` for up to 10
minutes. When the backup can't be kept (a full disk), Salsa says so and doesn't start, with the
store as it was: make room, or start the older image.

**From 0.2.0 or before, RDP and VNC desktops begin to move files.** Before you update, look at each
desktop's clipboard setting:

- A desktop you already have moves files in the directions its clipboard does, and follows that
  setting until you give it a File transfers setting of its own: one whose clipboard is off moves
  none. To close files and keep the clipboard, open the desktop under Connections after the update,
  and set **File transfers** to off.
- A desktop you add later has a setting of its own: both ways, unless you or its clipboard setting
  say less.
- A computer whose Salsa client was enrolled before offers no files until its owner runs
  `salsa-client run --files on` there
  ([Its files](operator-clients.md#its-files)).

### Going back

**One release back, nothing is lost.** The image you updated from runs on the volume as the newer
one left it: a store takes the release it was at before an update beside the new one.

```sh
docker stop salsa && docker rm salsa
docker run --rm merameclabs/salsa:before seccomp-profile > salsa-seccomp.json
```

then the same `docker run` as before, with `merameclabs/salsa:before` in place of
`merameclabs/salsa`. With Compose, give the older image its name back, and make the container
again:

```sh
docker tag merameclabs/salsa:before merameclabs/salsa:latest
docker run --rm merameclabs/salsa seccomp-profile > salsa-seccomp.json
docker compose up -d --wait
```

An older image stops at the start on a config setting it doesn't know, and names it: take out of
the config file what you added since the update. Salsa clients link to the older server as they
are.

**Further back is a restore.** An image older than the one you updated from stops at the start,
before it serves anything, and says which releases the store takes (`salsa.db has schema version
72; this salsa knows 70, and the store takes the salsa of schema versions 71 to 72: …`). Restore
the backup taken before the update onto a new volume, and run the older image on that:

```sh
docker run --rm -i -v salsa-before:/var/lib/salsa merameclabs/salsa store restore < before-update.tar
docker stop salsa && docker rm salsa
```

then the same `docker run` as before, with `-v salsa-before:/var/lib/salsa` and the older image.
What was done on the newer image since is lost; keep its volume until you are sure. With Compose,
name the restored volume in `compose.yaml`, in place of the `salsa:` at its end (`name:
salsa-before` and `external: true` under it).

**With no backup of your own,** use the one Salsa kept before it last moved the store:
`before-update/schema-N.tar` in the state directory, N being the schema version it was at. It
has no recordings, which no update changes: copy those across after the restore, from one
container to the other.

```sh
docker cp salsa:/var/lib/salsa/before-update .
docker run --rm -i -v salsa-before:/var/lib/salsa merameclabs/salsa store restore < before-update/schema-N.tar
docker stop salsa && docker rename salsa salsa-newer
docker create --name salsa-copy -v salsa-before:/var/lib/salsa merameclabs/salsa
docker cp salsa-newer:/var/lib/salsa/spool - | docker cp -a - salsa-copy:/var/lib/salsa
docker rm salsa-copy
```

then the `docker run` on `salsa-before` with the older image, and `docker rm salsa-newer` once you
are sure. Restore a backup whole, never `salsa.db` alone: the anchors beside a newer store say
that an older one was cut short.

### The full sandbox

The container runs with no `--privileged`, under Docker's AppArmor profile and a seccomp profile.
Never give it `seccomp=unconfined`, `--privileged` or `--cap-add`: it needs none of them. Each of
Salsa's processes then sandboxes itself, and its `sandbox applied` line in `docker logs` says what
holds ([Sandboxes, uids and cgroups](../server-reference.md#sandboxes-uids-and-cgroups)):

| The log says | What it means |
|---|---|
| `landlock=full seccomp=on` | Every process reads and writes only its own files, and makes only the system calls it needs, as outside a container. |
| `namespaces=user,net` | With the image's seccomp profile: the keys process, each session's adapter, the display processes and agent runs have user and network namespaces of their own, a second wall behind seccomp. |
| `namespaces=none (EPERM: Operation not permitted)` | Under Docker's default profile, or on a host that turns user namespaces off: Salsa runs all the same, without that second wall. |
| `compartments off uid=10001` | Every process shares the container's user: `[compartments]` needs root, which the image doesn't run as. |
| `cgroups unavailable` | The session classes' limits don't apply. Docker's own limits on the container (`--memory`, `--cpus`) hold for all of Salsa. |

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

`1342177280` is `CLONE_NEWUSER | CLONE_NEWNET`: `unshare` with exactly those two flags, which each
of those processes calls once as it starts, before its own seccomp filter forbids `unshare` for
the rest of its life. Everything else Docker's default refuses stays refused. What it costs: any
process in the container may make a user and a network namespace, which opens more of the kernel
to it. In Salsa's container every process is Salsa's, and each holds its own filter.

A newer image may bring a newer profile: write it again with each image, as [Updating](#updating)
does.

## The release binary

Choose it when the host can't run containers, or you want Salsa under your own service manager. It
is `salsa-linux-ARCH.tar.gz`: the `salsa` binary, the GCC runtime library it loads beside it, and
the Salsa client's builds it offers for download. It needs nothing else but the host's glibc, 2.39
or newer, on aarch64, or x86_64 with AVX2.

Each release has one, from the same commit as its image, in [the repository's
releases](https://github.com/merameclabs/salsa/releases), with the `SHA256SUMS` of its files.
`releases/latest/download/` is the newest; `releases/download/v0.2.0-dev.N/` is that version's.

<!-- unpublished-note -->
> [!NOTE]
> Salsa's container image, release and packages are not published yet, so the commands here that
> pull `merameclabs/salsa`, download a release or install a published package don't work today.
> What works today is a build from source, in a clone of the repository:
> `nix develop -c just demo-local` runs Salsa on this machine with three targets, and
> `nix develop -c just release` builds the binary.

**1. Download it, check it, and unpack it** into `/opt/salsa`:

```sh
base=https://github.com/merameclabs/salsa/releases/latest/download
curl -fL -O "$base/salsa-linux-$(uname -m).tar.gz" -O "$base/SHA256SUMS"
sha256sum -c --ignore-missing SHA256SUMS
sudo tar -xzf "salsa-linux-$(uname -m).tar.gz" -C /opt
/opt/salsa/bin/salsa version
```

`/opt/salsa/bin/salsa` finds its libraries in `/opt/salsa/lib`, beside it. `LICENSE`, `NOTICE`,
`THIRD-PARTY-NOTICES` and `licences/` are Salsa's licence and those of the works it carries: keep
them with the binary when you pass it on.

**2. Make a user for it, its state directory and its config** (an empty one serves: [First
run](#first-run) says what goes in it):

```sh
sudo useradd --system --home-dir /var/lib/salsa --shell /usr/sbin/nologin salsa
sudo install -d -o salsa -g salsa -m 0700 /var/lib/salsa
sudo install -d -m 0755 /etc/salsa
sudo install -o root -g salsa -m 0640 /dev/null /etc/salsa/salsa.toml
```

**3. On Ubuntu 24.04 and later, let it use user namespaces.** AppArmor keeps programs from them
there (`kernel.apparmor_restrict_unprivileged_userns = 1`), and Salsa's keys process and each
session's adapter sandbox themselves in one. Without the rule below Salsa doesn't start: it logs
`salsa keys: the sandbox: writing "deny" to /proc/self/setgroups: Permission denied`. Allow them
for Salsa's binary alone with a profile, `/etc/apparmor.d/salsa`, naming its path:

```
abi <abi/4.0>,
include <tunables/global>

profile salsa /opt/salsa/bin/salsa flags=(unconfined) {
  userns,
  include if exists <local/salsa>
}
```

and load it with `sudo apparmor_parser -r /etc/apparmor.d/salsa`.

**4. Make it a service,** `/etc/systemd/system/salsa.service`, with your public URL. As printed
below it serves others over HTTPS, so give it a certificate first: put `[tls]` in
`/etc/salsa/salsa.toml`, or add `--acme letsencrypt` to the `ExecStart` line ([For
others](#for-others-a-name-and-a-certificate) says what each needs). For yourself alone, `--listen
127.0.0.1:8443 --public-url http://localhost:8443` in its place serves plain HTTP to this host,
with nothing more to set up.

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

The last line prints the first-run link ([First run](#first-run)).

- **To update,** download and check the newer tarball as above, take a backup ([The state
  directory](#the-state-directory)), then `sudo rm -rf /opt/salsa`, unpack it again, and `sudo
  systemctl restart salsa`. The state directory and the config are kept. (`sudo mv /opt/salsa
  /opt/salsa-before` in place of the `rm` keeps the older release at hand: it runs on the store
  the newer one moved, as in [Going back](#going-back).)
- **To apply a changed `salsa.toml` without ending anyone's terminal,** `sudo systemctl reload
  salsa` ([A changed config without a restart](operator-upkeep.md#a-changed-config-without-a-restart)
  says what a reload carries over, and what takes a restart).
- **Socket activation:** `salsa serve` takes its sockets from systemd when a `salsa.socket` unit
  has `ListenStream=` set to `--listen`'s address, and `ListenDatagram=` on the same address for
  WebTransport. systemd then holds the port while `salsa serve` is stopped.
- **As root, with a uid of its own for each session's processes** (`[compartments]`): [Sandboxes,
  uids and cgroups](../server-reference.md#sandboxes-uids-and-cgroups).

## From the quick start to your other computers

The README's [quick start](../../README.md#quick-start) script installs the release binary in
`~/.salsa` and leaves Salsa on `http://localhost:8443`, which that machine alone reaches. To open
it to your other computers and your phone, keeping its people, connections and recordings, give
it a **name** they find the machine by, and a **certificate** for it.

1. **Choose the name.** A DNS name of yours that leads to this machine; its name in a private
   network such as a VPN's; or, on a home network, one your router's DNS gives, or `MACHINE.local`
   where this machine announces it (Avahi does). Try it from the other computer: `ping NAME`.
2. **Stop Salsa (Ctrl-C), and run the quick start again with the name:**

   ```sh
   curl -fsSL https://github.com/merameclabs/salsa/releases/latest/download/quick-start.sh |
     SALSA_PUBLIC_URL=https://salsa.home.example:8443 sh
   ```

   It now listens on every IPv4 address of this machine (`0.0.0.0`), over HTTPS alone, with a
   sign-in. Let port 8443 in, TCP and UDP, if this machine has a firewall. The certificate is one
   of:
   - **Let's Encrypt's,** with `SALSA_ACME=letsencrypt` beside the URL, when port 443 of the name
     reaches this machine's 8443 from the internet; the URL then has no port ([For
     others](#for-others-a-name-and-a-certificate) has the details).
   - **Yours,** named in `[tls]` of `~/.salsa/salsa.toml` (and no `SALSA_ACME`: the two together
     are refused).
   - **One it makes for the name,** when there is neither. No browser knows who made it, so each
     phone and computer you browse from is told once: [A certificate for a private
     name](#a-certificate-for-a-private-name), with `~/.salsa/tls/ca.pem`.
3. **Open the link it prints,** and make a passkey: your passkey was for `localhost`, and doesn't
   work under the new name. The link signs you in to the account you have, once, within a day.
   Others you had invited each need one: `salsa user link EMAIL`, as the quick start prints it.
4. **Enrol the other computer:** the app's connection now has **Make an enrolment code** ([The
   Salsa client](operator-clients.md)).

Later runs keep to the name. Before you give anyone else an admin role, take `allow_loopback =
true` out of `~/.salsa/salsa.toml`: with it, whoever adds connections reaches every service on
this machine's own `127.0.0.1`.

To go back, `SALSA_PUBLIC_URL=http://localhost:8443` in front of `sh` serves this machine alone
again, and your first passkey works there. That run deletes the certificate it made and its
authority.

**With the container,** `docker rm -f salsa` (the volume keeps everything), run it again as [For
others](#for-others-a-name-and-a-certificate) says, and make yourself the link:

```sh
docker exec salsa salsa user link
```

It is for the first admin, and `docker exec salsa salsa user link EMAIL` for anyone else.

### A certificate for a private name

Where Let's Encrypt can't reach the server (a home network, a VPN), `salsa cert NAME --out DIR`
makes what `[tls]` needs, `cert.pem` and `key.pem`, and `ca.pem`: an authority for your phones and
computers to trust. The quick start runs it for you, into `~/.salsa/tls`. For a container:

```sh
sudo install -d -o 10001 -g 10001 -m 0755 /etc/salsa
docker run --rm -v /etc/salsa:/out merameclabs/salsa cert salsa.home.example --out /out
```

then name `cert.pem` and `key.pem` in `/etc/salsa/salsa.toml`'s `[tls]`, and run the container
with the certificate's files ([For others](#for-others-a-name-and-a-certificate)).

**Trust `ca.pem` on each phone and computer you open Salsa from.** Get the file there by a way you
trust (a USB stick, `scp`, AirDrop), not from a page the browser warns about. Passkeys work on no
page with a certificate warning.

| On | Do this |
|---|---|
| Windows | Double-click it (named `ca.crt`), Install Certificate, Trusted Root Certification Authorities. |
| macOS | Open it in Keychain Access, and set it to Always Trust. |
| iPhone and iPad | Open it, install the profile in Settings, then turn it on in General, About, Certificate Trust Settings. |
| Android | Settings, search for "CA certificate", Install. |
| Linux | Chrome's and Firefox's own settings: Certificates, Authorities, Import. |

- **It vouches for this one server:** the authority's key was thrown away once it had signed this
  server's certificates for the next ten years, so nobody can make another with it.
- **Nothing to do for ten years.** Each certificate lasts 825 days, and Salsa moves to the next
  in the last 30 days of each, while it runs. Keep the directory whole (the later ones are in
  `next/`). The Operations page says when the authority nears its end; then run `salsa cert` again,
  and trust the new `ca.pem`.
- **A Salsa client needs none of this:** the command the app shows has the certificate's pin, and
  clients follow a renewed certificate by themselves ([When Salsa's certificate is
  replaced](operator-clients.md#when-salsas-certificate-is-replaced)).
- **If the machine was broken into,** make a new authority at once (delete the directory, and run
  `salsa cert` or the quick start again), and take the old authority out of each phone and
  computer: whoever has its files can pose as this server, to those that trust it, until it ends.

### Keeping it running

The quick start's Salsa ends with its terminal: closing the window or logging out stops it. To
keep it running, make it a service of yours, on a machine with systemd:

```sh
curl -fsSL https://github.com/merameclabs/salsa/releases/latest/download/quick-start.sh |
  SALSA_SERVICE=on sh
```

(Stop a Salsa that runs in a terminal first, with Ctrl-C.) It prints the same steps, and ends; Salsa
runs on, as your user, from the same `~/.salsa`, and starts again if it fails.

**When you log out, it stops, and it starts when you next log in,** unless your user lingers:
systemd then runs your services from the machine's start, with nobody logged in.

```sh
sudo loginctl enable-linger "$USER"     # disable-linger takes it back
```

| To | Do this |
|---|---|
| Update, or start it after a stop | Run the quick start again, as before. It downloads first, then stops Salsa for the second or so it takes to put the new one in place. |
| Go back, when the newer one misbehaves | The quick start again, with `SALSA_BACK=on` before `sh`. It puts back the program that the last update replaced, kept in `~/.salsa/before`; run so again, it returns to the newer. [Going back](#going-back) has the rest. |
| Stop, start, look | `systemctl --user stop salsa-quick-start` (`start`, `status`). `systemctl --user disable salsa-quick-start` keeps it from starting at your next login. |
| Read the log | `tail -F ~/.salsa/salsa.log`, and `salsa.log.1` for the one before: the start before's, or, once the log reaches 10 MB, what it held until then. |
| Apply a changed `salsa.toml` | `systemctl --user reload salsa-quick-start`, which ends nobody's terminal. |
| Go back to a terminal | `SALSA_SERVICE=off` in place of `on` takes the service away, and runs Salsa until Ctrl-C. |
| Remove it all | Stop and disable the service, then `rm -rf ~/.salsa`, which deletes your connections and recordings too. On Ubuntu, also `sudo apparmor_parser -R /etc/apparmor.d/salsa-quick-start` and `sudo rm` that file. |

[Stopping and starting](operator-upkeep.md#stopping-and-starting) says what a stop and a start do
to open sessions and agents' runs.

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
it, so run it there. For another host, build what the release publishes, from your commit:

- **`just image`:** the image, `target/image/salsa-0.2.0-linux-arm64.tar.gz`, for the architecture
  of the machine that built it (`arm64` on aarch64, `amd64` on x86_64). Copy it to the Docker host
  and load it there:

  ```sh
  docker load -i salsa-0.2.0-linux-arm64.tar.gz
  ```

  It is `merameclabs/salsa:0.2.0` and `merameclabs/salsa:latest` there, the published image's name,
  so [Salsa in a container](#salsa-in-a-container)'s commands run it as written. A `docker pull`
  of the published image would replace it.
- **`just bundle`:** the release's files in `target/quick-start/`: `salsa-linux-ARCH.tar.gz`,
  `SHA256SUMS` and `quick-start.sh`, which install as [The release binary](#the-release-binary)
  says.

**On x86_64,** `just release` builds for `x86-64-v3` (AVX2). For an older CPU, `just
release_x86_cpu=x86-64 image` (or `bundle`, or `release`) builds for any x86_64.

**Both architectures:** each recipe builds for the machine it runs on, so build once on an
aarch64 machine and once on an x86_64 one, from the same commit.

**The video codec, and a licensing note.** Salsa compiles libaom into the binary, for desktops
as AV1 video. libaom is under the BSD 2-Clause licence with the Alliance for Open Media Patent
License 1.0; both texts are in `NOTICE` and in `THIRD-PARTY-NOTICES`. `just release`, `just image`
and `just bundle` build no H.264 encoder or decoder.

Salsa's own H.264 is a cargo feature, off by default. In the dev shell (`just web-build` first,
so that the binary carries the web client):

```sh
just web-build
cargo build --release --locked -p salsa --features h264
```

That build also compiles OpenH264 from source. It makes desktops' video as H.264 for a browser
that doesn't decode AV1, and takes `[rdp] h264_decoder = "openh264"`, with which Salsa decodes an
RDP host's H.264 itself. Cisco's statement of royalty coverage is about the OpenH264 binaries
Cisco distributes, and a build from source is not one of them: the feature is for an operator who
has decided the H.264 licensing question for themselves ([Video (V)](../desktops.md#video-v)).
Separately, `[gpu]` has NVIDIA's driver (NVENC) encode desktops' video as H.264 in any build
([GPU encoding](../server-reference.md#gpu-encoding)).

## First run

What `salsa serve` takes, as the release binary's service or a build of yours runs it. The
container runs the same command with the image's flags, and takes a config of yours as [For
others](#for-others-a-name-and-a-certificate) mounts it: what is said here of the first-run link
and the config holds there too.

Salsa needs a **state directory** (mode 0700; `salsa serve` makes what it needs inside). It can
start with nothing else, for yourself on this machine, and be set up from the browser:

```sh
salsa serve --listen 127.0.0.1:8443 --public-url http://localhost:8443 --state-dir /var/lib/salsa
```

While the server has no admin, it writes one line to stderr as it starts, the **first-run link**:

```text
salsa serve: first run: open http://localhost:8443/app/setup#code=K7QM-3XPA-9VHT-2DWR-6NBE to make the first admin
```

Open it, give your email and name, and make a passkey: you are the server's first admin, a local
account that signs in with passkeys, and home lists what is left to set up ([Administering
Salsa](admin.md) goes on from there). The code is new at each start and is never logged or stored.
A `salsa user grant EMAIL admin` closes first run instead, for a server set up from the CLI.

**`--public-url`** is the URL people use; its host must be a name, not an address. With
`http://localhost[:PORT]` and a loopback `--listen`, as above, Salsa serves plain HTTP to this
machine alone, with no certificate (browsers count `http://localhost` as secure, so passkeys
work), and refuses `[tls]`. Every other public URL is `https`, and needs a certificate browsers
trust before anyone can make a passkey: `--acme letsencrypt` on the command, or `[tls]` in the
config ([For others](#for-others-a-name-and-a-certificate) says what each needs). With neither,
an `https` server outside a container serves a self-signed certificate that Salsa makes and
renews, which browsers warn about and passkeys refuse.

```sh
salsa serve --listen 0.0.0.0:8443 --public-url https://salsa.example.com --acme letsencrypt \
  --state-dir /var/lib/salsa
```

(Let's Encrypt checks the name on its port 443, which must reach this listener: forward 443 to
8443, or have systemd hold port 443 for the service with a `salsa.socket` unit.)

**The config file** (`--config`) is optional, and so is every table in it. A config with an
identity provider, and a certificate of your own:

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

Without `[oidc]`, people sign in with passkeys alone, and an admin invites each one. The
[reference](operator-reference.md#the-config-file) lists every table, with its keys and defaults,
and every flag of `salsa serve`.

## Before others use it

A server on `http://localhost` is safe by where it listens. Before you open one to other people,
check each of these:

- **A name and a certificate browsers trust:** Let's Encrypt's, yours in `[tls]`, or `salsa
  cert`'s with its authority trusted on each device ([For
  others](#for-others-a-name-and-a-certificate)). Passkeys work on nothing less.
- **The port, TCP and UDP, open** to the people who use it, and to no one else if you can.
- **`[dialer] allow_loopback` is not `true`,** unless Salsa's own host is a target you mean
  every admin to reach.
- **The container is hardened as the commands above write it,** or the service runs as a user
  of its own: never `--privileged`, never root without `[compartments]`.
- **The state directory is 0700,** and [backed up](#the-state-directory) on a schedule, to
  somewhere you keep as you keep keys.
- **Every SSH target has a pinned host key, and every RDP target a pinned certificate.** Salsa
  trusts nothing on first use.
- **Roles are narrow:** a role per group of connections, and few admins ([People and
  roles](#people-and-roles)). Admins' risky changes ask for a recent passkey, unless you turned
  that off.
- **Connections that matter are tagged `prod`,** so that an agent's commands, file writes and
  desktop input there wait for its person's confirmation ([Agents](#agents)).
- **Someone will hear when it needs them:** a mail server set up, so that admins are told
  before the disk is full ([Before the disk is
  full](operator-records.md#before-the-disk-is-full)), and a look at the Operations page now and
  then ([Keeping Salsa running](operator-upkeep.md)).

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
   **Copy**.
3. Add the target, pinning its host key (or trusting a host CA with `--host-ca FILE`), with the
   roles that may use it:

   ```sh
   salsa target add db01 --host db01.lan --port 22 --user alice \
     --host-key SHA256:R5rP/6FhSz8C0UPf7ZfNM2/KxLPVSQBgzSlJvvO4kIg --role ops --state-dir /var/lib/salsa
   ```

   `ssh-keyscan -t ed25519 db01.lan | ssh-keygen -lf -` prints the pin.

**A Windows host** has OpenSSH Server as an optional feature, whose `sshd_config` is in
`%ProgramData%\ssh`. Put the CA's line in `salsa_ca.pub` there, `win1/alice` in `principals\alice`,
and these two lines above any `Match` block, then restart the `sshd` service:

```
TrustedUserCAKeys __PROGRAMDATA__/ssh/salsa_ca.pub
AuthorizedPrincipalsFile __PROGRAMDATA__/ssh/principals/%u
```

Windows Server 2025 lets in administrators and the group OpenSSH Users alone (`AllowGroups`), and
refuses anyone else's certificate until they are in it: `Add-LocalGroupMember 'OpenSSH Users' alice`.
An RDP desktop can then move its files over this target, much faster than RDP does
([Administering Salsa](admin.md#connections), **Move files over SSH**).

An admin does all of this in the app instead, under Connections ([Administering
Salsa](admin.md#connections)). [Targets and certificates](../homelab.md#targets-and-certificates)
has the details; passwords, one-time codes and sudo are in [Passwords, one-time codes and
sudo](../homelab.md#passwords-one-time-codes-and-sudo).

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

A host in an Active Directory domain logs in with Kerberos, Salsa's default: add it with
`--realm` and `--kdc` in place of `--auth ntlm` ([RDP credentials](../desktops.md#rdp-credentials)
has the command). The probe doesn't log in to a Kerberos target: find such a host's pin by probing
it as an `--auth ntlm` target with the 64 zeros, which stops at the certificate before any login.

- **What each kind supports:** [VNC desktops](../desktops.md#vnc-desktops), [RDP
  desktops](../desktops.md#rdp-desktops) and [Probing a host](../desktops.md#probing-a-host).
- **A computer Salsa can't dial** (behind NAT, or with every inbound port closed) runs the Salsa
  client, which dials out to Salsa and offers its desktop and its shell: [The Salsa
  client](operator-clients.md).
- **An SSH or VNC host behind an HTTPS front** (an E2B sandbox's ports, say) is added with `--url
  wss://HOST[:PORT]/PATH` in place of `--host` and `--port`, and agents may register sandboxes of
  their own where `[sandboxes]` allows: [WebSocket targets and
  sandboxes](../server-reference.md#websocket-targets-and-sandboxes).

## People and roles

People are whoever signs in, through the identity provider or with a passkey; a role gives them
the targets that have it. An admin manages them in the app ([Administering
Salsa](admin.md#people-and-roles)): their roles, turning someone off (which ends their sign-in and
every session they and their agents have open), and inviting someone with no identity provider (a
link, used once, that makes their account with a passkey). The CLI changes the same grants:

```sh
salsa user grant alice@example.test ops --state-dir /var/lib/salsa
```

`salsa user revoke` takes a role away, and ends within seconds the sessions that only it allowed.

**Folders.** Targets can be put in a tree of folders, as Guacamole's connection groups are, and a
role granted on a folder gives its holders every target in it and in the folders below it.
`--group floor-3/east` on `salsa target add` puts a target in one, making the folder and its
parents if they aren't there; an admin manages them in Connections ([Folders](admin.md#folders)).

**Admins who can't do everything.** For a team, give the halves of an admin's work to different
people:

```toml
[admin]
roles = ["admin"]            # admins: everything
sysadmin_roles = ["ops"]     # sysadmins: the settings, and nothing an auditor reads
approver_roles = ["approve"] # approvers: confirm others' agents' actions held for an approver

[recording]
auditor_role = "auditor"     # auditors: read everything, change nothing (the default name)
```

[Kinds of admin](admin.md#kinds-of-admin) says what each may do. A role is one kind at most: the
server refuses to start, with the reason, when a role is in two of these lists. `salsa user
grant`, on the server's host, grants any role.

**Step-up.** An admin's risky changes in the app, and seeing someone else's screen, need a passkey
used in the last 10 minutes ([Confirm it's you](admin.md#confirm-its-you)). Service principals are
never asked, and each confirmation is in the audit log (`step_up.confirmed`). To turn it all off:

```toml
[admin]
step_up = false
```

**Targets and secrets from another machine.** `salsa target add`, `list` and `remove`, and `salsa
secret set`, `list` and `remove`, also work on a running server from anywhere, through its admin
API: give `--agent-file FILE` in place of `--state-dir`, the agent file of a service principal that
holds an admin role ([Setting it up](../homelab.md#setting-it-up) says how to make one). Scripts
that provision targets from an inventory (Ansible, Terraform's `local-exec`) run them where they
run:

```sh
salsa principal add inventory --jwk inventory.jwk --role admin --state-dir /var/lib/salsa  # once, on the server
salsa target add db01 --host db01.lan --port 22 --user alice --host-key SHA256:… --role ops \
  --agent-file inventory.json
printf %s "$DB01_PASSWORD" | salsa secret set db01-password --target db01 --agent-file inventory.json
salsa target list --json --agent-file inventory.json
```

The server checks each change again, applies it, and audits it as the principal. A principal
without an admin role is refused, as is an add of a name that is taken, unless `--replace`. Over
this path `secret set --typeable` isn't taken: set a typeable secret on the server.

## Using it in the browser

The app is at `/app/`, and the server's root (`https://NAME/`) opens it ([The web
application](../homelab.md#the-web-application)). [Using Salsa](user.md) walks a person through
it, and [Administering Salsa](admin.md) an admin. What an operator is asked about most:

- **The transport:** a session's details (its Session menu's Details) say `Connection: WebTransport`
  where UDP gets through, and `Connection: WSS` (a WebSocket) otherwise. Browsers try only the
  first address of a name for WebTransport: use a name that resolves to an address Salsa listens
  on ([WebTransport](../homelab.md#webtransport)).
- **Desktops** come as AV1 video decoded by the browser (`Picture: V` in the session's details).
  Chrome, Edge and Firefox decode AV1; Safari does only on a device with a hardware AV1 decoder
  (Apple's M3 and later, iPhone 15 Pro and later). A browser without it gets a VNC desktop's exact
  pixels (`Picture: Lossless rectangles`) and an RDP desktop as passthrough (`Picture:
  Passthrough`), the host's own codecs decoded in the page ([Video (V)](../desktops.md#video-v),
  [RDP desktops](../desktops.md#rdp-desktops)).
- **The clipboard** carries text both ways, and on RDP HTML and images, as each target's
  `--clipboard` and `--clipboard-formats` allow; a DLP webhook of yours (`[dlp]`) can decide each
  transfer ([Keyboard and clipboard](../desktops.md#keyboard-and-clipboard)).

Another web application can show Salsa's terminals and desktops in its own pages: [Embedding
Salsa](embedding.md). One that signs its users in to Apache Guacamole with Guacamole's encrypted
JSON moves to Salsa by changing the address it posts to: [Guacamole's encrypted
JSON](operator-guacamole-json.md).

## Agents

AI agents use Salsa as people do, through MCP and an API: they run commands, read and write
files, and see and drive desktops, as the user who allowed them or as a service principal.
[Directing agents](agents.md) connects one and gives it a task. What the operator does for them:

- **Tag the targets that matter** (`salsa target add … --tag prod`): the built-in policy holds an
  agent's commands, file writes and desktop input there until its user confirms them in the app's
  **Inbox** ([Agent policy and
  confirmations](../agent-reference.md#agent-policy-and-confirmations)).
- **Know the kill switch:** **Your agents** (`/app/me/agents`) has **Kill**, which stops an agent
  at once, and `salsa agent kill ID` does the same from the server ([Stopping agents and limiting
  them](../agent-reference.md#stopping-agents-and-limiting-them)).
- **Set up a model provider,** if people are to give tasks to agents Salsa starts itself, and the
  ways a run reaches its person when it needs them: browser notifications, e-mail, Microsoft
  Teams, Slack or Discord. [Agents: providers, notifications and chat](operator-agents.md) has
  each.
- **Size the server for them:** [what agents' runs take](operator-upkeep.md#what-agents-runs-take).

## Watching and taking over

A person watches an agent's session live from the app's **Inbox**, takes over the keyboard and
pointer at any moment, and hands control back. [Directing agents](agents.md#watching-and-taking-over)
says what the agent sees; [Watching and taking over](../agent-reference.md#watching-and-taking-over)
has the details.

## Recordings and the audit log

Every session, a person's or an agent's, is recorded on the Salsa host, and every change made
through Salsa is in a hash-chained audit log:

```sh
salsa recording list --state-dir /var/lib/salsa
salsa audit list --limit 50 --state-dir /var/lib/salsa
```

People find and play recordings in the app's Recordings (`/app/recordings`): their own and their
agents', and every one for an admin or an auditor. Admins and auditors also have **Live sessions**
(`/app/live`), every session running now, and the **Audit log** (`/app/audit`). Signed anchors bind
the recordings and the log, and witnesses keep copies elsewhere ([Recordings](../recordings.md#recordings),
[Anchors, witnesses and the audit log](../recordings.md#anchors-witnesses-and-the-audit-log)).

Salsa never removes a recording: how long to keep them, and where, is yours to decide.
[Recordings, the audit log and telemetry](operator-records.md) says what they take, what happens
on a full disk, and how to keep them in an S3 bucket and send the audit log to a SIEM.

## The state directory

It holds everything Salsa keeps. Keep it 0700, owned by the user that runs `salsa serve`: whoever
has `keys/` can log in to every host that trusts the CA.

| In it | What it is |
|---|---|
| `salsa.db` | The store (SQLite): targets, users, roles, approvals and the audit log. |
| `keys/` | The SSH user CA, the vault, the signing keys, the instance key and this node's own key, mode 0600 each (the CA's public half, `ssh-user-ca.pub`, 0644). |
| `tls/` | The self-signed certificate, when there is no `[tls]`; `clients/`, the certificates [Salsa clients pinned](operator-clients.md#when-salsas-certificate-is-replaced); and `quic-secret`, from which WebTransport resumes after an edge starts again. |
| `acme/` | The ACME account's key and the certificate's, with `--acme`. |
| `spool/` | The recordings. |
| `anchors/` | The signed roots that bind the recordings and the audit log, and where the SIEM export (`siem.json`), the bucket upload (`storage.json`) and the disk's pace (`disk.json`) have got to. |
| `flight/` | The [flight records](operator-records.md#flight-records) of sessions that failed. |
| `video/` | Recordings rendered as MP4. |
| `before-update/` | A backup of the store as it was before an update last moved it, without the recordings ([Going back](#going-back)). It holds the keys and the vault. Delete it once you are sure of the update. |
| `node`, `store-path`, `served.json` | This server's name as a node; where its store is, when `[store]` puts it elsewhere (never a password); and the URL and certificate it last served. |

**Back it up with `salsa store backup`,** while the server runs, as the user that runs it
([Backing up](#backing-up) says what the file holds and how to keep it):

```sh
(umask 077; sudo -u salsa salsa store backup --state-dir /var/lib/salsa > salsa-backup.tar)
```

(`--out FILE` writes it to a new file of mode 0600 instead.) A copy of the directory taken while
the server runs isn't a backup: the store can be caught in the middle of a write.

**To restore,** into an empty state directory of that user's, before `salsa serve` starts on it:

```sh
sudo install -d -o salsa -g salsa -m 0700 /var/lib/salsa
sudo -u salsa salsa store restore --state-dir /var/lib/salsa < salsa-backup.tar
```

The restore puts the store at `salsa.db` in the state directory, whatever `[store] path` said:
take `[store] path` out of the config before `salsa serve` starts on it.

With several nodes, and with the store on Postgres, a backup is the database's dump and one node's
keys: [Several nodes](operator-cluster.md#backing-up-a-cluster).

## Trying it on one machine

From a checkout, in the dev shell of [Build from source](#build-from-source):

- `just demo-local` serves this machine as three targets, a shell and one desktop over VNC and
  RDP, on https://127.0.0.1:8447 with no sign-in: the quickest look, and the place to try an
  agent ([Directing agents](agents.md#try-it-on-this-machine-the-local-demo)).
- `just demo` serves a demo with a sign-in on https://localhost:8446: sign in as
  alice@example.test with the password `password`, and open dev-ssh, prod-ssh, dev-vnc and
  dev-rdp, which run on the same machine.
- `just dev-ssh` serves https://127.0.0.1:8443 in `--dev` mode, with no sign-in, and the same
  kinds of targets.

Each builds what it needs, serves a certificate it made itself (accept it in the browser), and
stops with Ctrl-C. [Development recipes](../dev-recipes.md) has the rest.

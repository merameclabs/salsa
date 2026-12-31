# Salsa

AI agents that use computers the way people do, with a person in charge. Salsa reaches desktops
and terminals over RDP, VNC and SSH and puts them in a browser tab: an agent clicks, types and runs
commands there, and you watch it live, confirm what matters, take over, and hand back. With no
agent at all, it is a modern Apache Guacamole that feels local. One container serves it, for arm64
and amd64 (x86_64 with AVX2), with its state in a volume.

## Quick start

On a Linux machine with [Docker Engine](https://docs.docker.com/engine/install/):

```sh
docker run --rm merameclabs/salsa seccomp-profile > salsa-seccomp.json
docker run -d --name salsa --restart unless-stopped \
  --read-only --cap-drop ALL --security-opt no-new-privileges \
  --security-opt seccomp=salsa-seccomp.json \
  -p 127.0.0.1:8443:8443 -p 127.0.0.1:8443:8443/udp \
  -v salsa:/var/lib/salsa merameclabs/salsa
timeout 10 docker logs -f salsa 2>&1 | grep -m 1 'first run: open'
```

The first line writes the image's seccomp profile, which keeps all of Salsa's sandbox in the
container; the second starts Salsa on `http://localhost:8443`, with its state in the volume
`salsa`, a read-only root, no capability and no new privileges; the last prints the first-run
link. Open it to make the first admin with a passkey. With the browser on another computer, reach
Salsa through SSH from there, `HOST` being this machine's address:

```sh
ssh -N -L 8443:127.0.0.1:8443 HOST
```

[The README's quick start](https://github.com/merameclabs/salsa#quick-start) goes on from there
to a first connection and its terminal in the browser.

## Tags

- `latest`: the newest release.
- `0.2.0-dev.N`: one release, and only ever that one. Pin it to choose when you update. Its
  `salsa version` names it and its commit, and so do its labels
  (`org.opencontainers.image.version`, `org.opencontainers.image.revision`).
- `sha-COMMIT`: the image built from that commit (its first 12 characters).

Each is both architectures under one name: `docker pull` takes the host's.

## More

[Salsa in a container](https://github.com/merameclabs/salsa/blob/main/docs/guides/operator.md#salsa-in-a-container)
has the rest: a server for others with a name and a certificate, Docker Compose, updating, and
several containers as one instance. [The release
binary](https://github.com/merameclabs/salsa/blob/main/docs/guides/operator.md#the-release-binary)
runs Salsa without Docker, from the same release.

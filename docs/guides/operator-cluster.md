# Several nodes

For the operator whose Salsa has outgrown one machine, or must go on when a machine is lost: one
instance as several `salsa serve`, the **nodes**, on one store. This page has the store on
Postgres, moving a running server to it, adding, draining, upgrading and removing nodes, and a
compose file that runs three nodes on one Docker host. [Running Salsa](operator.md) sets up the
one server this starts from.

## Whether you need them

One server on SQLite carries a lot: [what agents' runs take](operator-upkeep.md#what-agents-runs-take)
has what a small one was measured at. One machine is the simpler thing to run: one process, one
file to back up, nothing to install. Several nodes are for more than one machine carries, or for
an instance that goes on when a machine is lost.

What a cluster gives up:

- **The store is Postgres,** which you run and back up. Nodes on more than one machine share no
  file: a network filesystem is not a way to share a SQLite store, and a node that finds another
  machine's node on its SQLite store refuses to start.
- **HTTPS with certificate files.** Nodes speak to each other over TLS, so a cluster never serves
  plain HTTP, and a node refuses `--acme`: give every node the same `[tls]` files.
- **WebTransport needs a URL for each node** ([Straight to the session's
  node](#straight-to-the-sessions-node)). Behind one load balancer alone, sessions run over WSS.

## Nodes

Each `salsa serve` is a node of its instance; one server is an instance of one node, with nothing
to configure. `salsa node list` (or the app's **Nodes** page, under Administration) shows each
node: its name, the address the others reach it at, its version and the store's schema version,
its sessions, agent runs and Salsa client links, the room its `[budget]` has left, its clock
against the store's, its key, and its state:

| State | Meaning |
|---|---|
| `serving` | It takes new sessions. |
| `draining` | It takes nothing new, and still holds something ([Draining a node](#draining-a-node)). |
| `drained` | It holds nothing: safe to stop. |
| `gone` | Stopped, or not seen for 15 s. |

```toml
[node]
name = "a"                     # this node's name (default: the machine's name and four hex digits, kept in STATE/node)
address = "10.0.0.5:8443"      # where the other nodes reach it
```

Without `address`, a node that listens on one address is reached there, and one that listens on
`0.0.0.0` by the machine's name and its port: set `address` when the other nodes can't resolve or
reach that (behind NAT, say). Keep every node's clock right (NTP): a node whose clock is more
than 5 s from the store's says so at its start and in the list.

What several nodes share, and what stays each node's own:

- **The store, and the instance's keys.** Every node's `keys/` holds the same instance key, SSH
  user CA, recording key and vault. A secret, a provider's key or the mail server's password saved
  through any node reaches every other within a few seconds, sealed in the store under the
  instance key: no secret's value is in the store in the clear.
- **One audit log,** one hash chain however many nodes append: `salsa audit verify` given any
  node's state directory checks it whole.
- **Recordings stay in the spool of the node that made them.** The store indexes every node's,
  and any node lists, plays, verifies and exports any of them, asking the node that has the file.
  While that node is away, the recording's page says which node it is on. A node that is gone for
  good takes its spool with it, unless `[storage]` keeps the recordings [in a
  bucket](operator-records.md#recordings-in-a-bucket).
- **Each node anchors what it recorded,** in an anchor log of its own, signed with a key of its
  own; `salsa anchor verify` given any node's state directory checks every node's, and fails
  naming a node that is away. Give each node the same `[[witness]]` webhook; a file witness is one
  node's, so give each node a path of its own.
- **Each node's own key** (`keys/node.key`), made at its first start, which the other nodes know
  it by (`KEY` in `salsa node list`).
- **What the instance does once, it does once:** the SIEM export goes from one node at a time, and
  an agent's `[limits]` hold for the instance as a whole (its `sessions` exactly, and its
  `calls_per_minute` out of one bucket: three nodes give it 1,200 a minute by default, not 3,600).

## The store on Postgres

For nodes on more than one machine, the store is a Postgres database that every node reaches. It
was tried with Postgres 16 and 17. Salsa makes its tables at the first node's start, in the
database's default schema.

**1. Make the database,** as Postgres's superuser: a role for Salsa with a password, and a
database it owns.

```sh
createuser --pwprompt salsa
createdb --owner salsa salsa
```

**2. Put the password in a file of its own,** which only the user that runs `salsa serve` reads.
The URL holds no password: Salsa refuses one that does.

```sh
install -m 0600 /dev/null /etc/salsa/store-password
printf '%s\n' 'the password' >/etc/salsa/store-password
```

**3. Name it in the config,** the same `[store]` on every node:

```toml
[store]
url = "postgres://salsa@db.internal:5432/salsa?sslmode=verify-full"   # USER@HOST[:PORT]/DATABASE
password_file = "/etc/salsa/store-password"   # the login's password (SCRAM-SHA-256)
ca_file = "/etc/salsa/store-ca.pem"           # the CA that signed the database's certificate
connections = 6                               # the most this node's server holds at once (default 6, up to 64)
```

A Unix socket's directory is the host, escaped (`postgres://salsa@%2Fvar%2Frun%2Fpostgresql/salsa`),
and then a login Postgres trusts by the user needs no password file and no TLS.

**TLS to the database.** Over a network, give the database's server a certificate for the name the
nodes reach it by (`db.internal` here), and each node the CA that signed it, as `ca_file` (PEM;
never the CA's key). A node with `ca_file` asks for TLS, verifies the server's certificate against
that CA and the URL's host name, and binds its SCRAM login to the TLS channel, so a server in the
middle can't relay it. `sslmode` may be left out: `ca_file` alone means `verify-full`, and Salsa
refuses a mode that would take a certificate it can't verify. The CA is read when the node starts.

On the database's side, turn TLS on in `postgresql.conf` (`ssl = on`, `ssl_cert_file`,
`ssl_key_file`) and let the nodes in over TLS alone, with SCRAM, in `pg_hba.conf`:

```
hostssl salsa salsa 10.0.0.0/8 scram-sha-256
```

To see that a node's connection is TLS, from the database: `SELECT usename, ssl, version FROM
pg_stat_ssl JOIN pg_stat_activity USING (pid) WHERE application_name = 'salsa'`.

**The CLIs** reach the store that the config names, with `--config`:

```sh
salsa target list --config /etc/salsa/salsa.toml --state-dir /var/lib/salsa
```

On a node's machine `--state-dir` alone finds it too. The CLIs that use the instance's keys
(`salsa secret`, `salsa ca`, `salsa provider set` and `remove`) need a node's state directory.

**How many connections.** A node holds at most `connections` (default 6) for its server, one
more for its beat, and one for its dialer. Ten nodes at the default hold 80, which fits Postgres's
default `max_connections` (100). For more nodes, lower `connections` or raise `max_connections`.

**When Postgres goes away** (stopped, restarted, or the network to it down), the nodes carry on by
themselves; nobody restarts them.

- **Sessions already open go on:** a terminal echoes, and closing one works. What they write to the
  audit log meanwhile waits in each node's queue, in order, and is written when the database is
  back; a node stopped meanwhile loses what it holds (`audit entries lost`).
- **What needs the database is refused, saying so:** a person's launch reads that the server can't
  reach its database right now, and the API answers 503 `store_away`, which is retryable (a token
  request, 503 `temporarily_unavailable`): never as bad credentials, so an agent waits and tries
  again with the token it has.
- **When it is back,** the next request connects anew and works. A database that stops answering
  without closing its connections fails a request within 30 s.
- **For long,** past `[outage] stale_after_s` (5 minutes by default) the node is fenced ([When the
  server can't read its revocations](operator-upkeep.md#when-the-server-cant-read-its-revocations)).

## From one machine to several

The way there doesn't start over: the store moves to Postgres whole, and the server keeps its
state directory. Every person keeps their passkeys and roles, every target, secret, skill and
provider stays, the audit log's chain goes on unbroken, the recordings stay where they are, and an
enrolled Salsa client links again with no new code.

1. Make the database, its password file and (over a network) its TLS, as above. It must be empty:
   the copy makes the tables.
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
   newest entry's hash, the same on both. The copy is one transaction: interrupted, it leaves the
   database empty, and you run it again. `salsa.db` is left as it was.
4. Put `[store]` in the config, and start `salsa serve` as before, on the same state directory.
   Then check the audit log's chain from its first entry, across the copy:

   ```sh
   salsa audit verify --state-dir /var/lib/salsa
   ```

5. Add the other nodes, each on a machine of its own with this config, as below. `salsa node list
   --state-dir /var/lib/salsa` shows each, `serving`.

There is no way back: nothing copies a store on Postgres to SQLite. Keep `salsa.db` until the store
on Postgres has served, as a fallback: going back to it (the `[store]` taken out of the config)
loses what was written on Postgres since.

## Adding a node

A new node needs the instance's keys. It gets them one of two ways: a token made by a running
node, or the instance's file.

### With a token

On a running node:

```sh
salsa node token --state-dir /var/lib/salsa
```

It prints a token (`snj_…`), good once, for an hour, and the command for the new machine. There,
with the first node's config file (the store's place is in it) and a new state directory:

```sh
salsa serve --join snj_… --config /etc/salsa/salsa.toml --state-dir /var/lib/salsa-2 --listen 0.0.0.0:8443 …
```

The rest of its flags are the first node's (`--public-url`, …). Before the new node starts,
`--join` writes the instance's keys into its state directory. A token used already or older than
its hour is refused, and so is a state directory that already holds keys. The token is as good as
the instance's keys for its hour: pass it as you would a secret.

### From the instance's file

A node that a container platform or an autoscaler starts has nobody to make a token and type it.
Give it the instance's file instead: made once, the same file for every node. For a new instance,
make it before any node runs:

```sh
salsa node file /etc/salsa/instance --new
```

For an instance that runs already, make its file on one of its nodes:

```sh
salsa node file /etc/salsa/instance --state-dir /var/lib/salsa
```

Then start each node from it, each on a state directory of its own, with the instance's config
file:

```sh
salsa serve --instance-file /etc/salsa/instance --config /etc/salsa/salsa.toml --state-dir /var/lib/salsa --listen 0.0.0.0:8443 …
```

- **The first node to start on an empty store** makes the instance's keys (its log says `made a
  new instance`) and keeps them in the store, sealed under the file's secret; each other node
  takes them from there (`joined the instance`).
- **A node whose state directory holds the keys already** (a restarted container whose volume was
  kept) starts as before. One whose state directory is new joins as a new node, and the node it
  replaced shows `gone` until `salsa node remove` takes it out.
- **A `--new` file names no instance,** so check the config's `[store]` before the first start: a
  node given it on another, empty store (a mistyped database) makes a second, separate instance
  there.
- **Keep the file as you keep a node's `keys/`:** with the store, it opens the instance's keys.
  Give it to the nodes as a secret (a Docker secret, or a file only `salsa serve`'s user reads),
  never in an argument or the environment. Keep a copy apart from the store's backups.
- **To change the file,** make a new one on a node, at a new path, give every node the new file,
  then destroy the old one. A new node given the old file is then refused.

### One certificate

Give each node its own copy of the `[tls]` certificate and key files, issued for the instance's
one name (the public URL's host). Without `[tls]`, every node serves the instance's one
self-signed certificate, which came with the token, so a Salsa client's `--pin` holds whichever
node answers; browsers warn about it.

## How the nodes share the work

**Any node answers for a session another holds.** A session lives on the node its connection
reached when it opened. A later connection to it (a resume, a watch from Live sessions) and a
request about it can reach any node, which carries it to the session's node over the **relay**:
TLS 1.3 to the other node's `[node] address`, each node proving itself with its key. The person
sees no difference, but a session reached through another node runs over WSS, never WebTransport.
When the session's node stops or dies, a page attached through another node is told the session
ended (`The server that held this session stopped`).

**An agent's session is carried the same way.** Its MCP and REST calls name its handle, and the
node a call reaches carries it to the session's node: a retry with the same `call_id` that reaches
another node still runs once. When the session's node is gone, a call on it answers
`session_expired`; when that node doesn't answer, `busy`, to try again.

**A Salsa client** links to whichever node its URL reaches (give it the instance's URL), and a
session through any node reaches the computer. A node that stops asks its clients to link again at
once, to another node; when a node dies, each of its clients links to another within its next
wait (about a second at first, doubling to 30 s).

**Adding a node adds its capacity.** A desktop opens on the node its connection reached when that
node has room in its `[budget] desktops`; else on the node with the most room left, reached
through the relay. A desktop is refused (`at_capacity` for a person, `rate_limited` for an agent)
only when every node up is full. A terminal takes no place in the budget, and opens where its
connection reached.

**In a cluster on several machines, list the nodes' addresses in `[pre_auth] uncapped`:** a node
opens a connection to another for each session it carries there ([Connections before
sign-in](operator-upkeep.md#connections-before-sign-in)).

### Straight to the session's node

Give each node a public URL of its own, and a person's page connects straight to the node that
holds the session, with no second hop, and keeps WebTransport:

```toml
[node]
url = "https://n2.salsa.example.com"   # this node's own public URL: https, a name and a port, no path
```

What each node's URL needs:

- **A name** that browsers resolve to that node, not to the load balancer (a DNS record for each).
- **A certificate** for it: one certificate whose names are the instance's and every node's
  (`salsa.example.com` and `*.salsa.example.com`), given to every node in `[tls]`.
- **Its port open** to browsers, TCP and UDP.

The app and everything else stay on the instance's one URL: at a node's own URL only a session's
connection is served. When the page can't connect there (a wrong name, a closed port) it falls
back to the instance's URL and the relay, and the session's Details say which path it took. It is
optional, and nodes with and without a `url` can be mixed. Each node counts what its relay carried
(`salsa.relay.carried` in [telemetry](operator-records.md#telemetry)), so a cluster whose pages go
straight to their nodes shows few carried connections.

## Draining a node

To stop a node without cutting anyone off (to upgrade it, or its machine), drain it first, through
any node, or with the Nodes page's **Drain**:

```sh
salsa node drain n2 --state-dir /var/lib/salsa
```

Within 2 s it takes nothing new: a session or an agent run that reaches it opens on a node that
serves, and a Salsa client's new link is refused, so the client links again elsewhere. What it
holds goes on: its sessions and runs to their end. `salsa node list` says `draining` and what is
left (`draining (1 session, 1 run)`), then `drained` once nothing is: then stop it. A node started
again stays drained until you undrain it:

```sh
salsa node undrain n2 --state-dir /var/lib/salsa
```

- **Point your load balancer's health check at `/readyz`,** which answers 503 `draining` (and
  `stopping` as it stops) where `/healthz` stays `ok`: the balancer then sends the node no new
  connection.
- **Unless your balancer cuts what an unhealthy node carries.** An AWS Network Load Balancer
  resets every connection to a target its health check finds unhealthy, and a `TCP_UDP` target
  group can't turn that off: in a test cluster on AWS, a drain behind one cut every terminal and
  desktop on the node ([the scale report](../reports/scale.md)). Behind such a balancer, check
  `/healthz` instead: the draining node then still gets some new connections, and sends each new
  session to a node that serves, over the relay.
- **The last node serving** is drained only with `--last`: with no other node to take what
  reaches it, it goes on opening new sessions itself.
- **An agent run that lasts for days** keeps its node draining all that while: stop the run, or
  stop the node and let the others give it up (the run goes on from another node).

## Upgrading a cluster

Upgrade the nodes one at a time, with no session cut, whether or not the new release changes the
store's schema (`salsa node list`'s `VERSION` column shows the store version each node runs). On
Postgres, take a `pg_dump` first: Salsa keeps no copy of a store there.

1. `salsa node drain n2 --state-dir /var/lib/salsa`, and wait until `salsa node list` says
   `drained` for it.
2. Stop it (`systemctl stop salsa`).
3. Put the new `salsa` in place, and start it on the same state directory. It starts drained. When
   the release changes the store's schema, this first upgraded node brings the store to the new
   one before it serves, and the nodes not yet upgraded run on beside it: the store takes two
   adjoining versions, the one it was at before the upgrade and the new one.
4. `salsa node undrain n2 --state-dir /var/lib/salsa`: it serves again, and its `/readyz` says
   `ok`.
5. The next node, the same way.

- **Finish one upgrade before you start the next.** The store takes the release it was at before
  the upgrade and the new one, no older: a node of an older release refuses to start and says
  which versions the store takes. And an upgraded node doesn't bring the store to a schema that a
  node still running couldn't run on: it refuses to start, and names those nodes.
- **A new node of the new release** joins with `--join` once one node runs that release.
- **To go back,** do the same with the older release, node by node: it still runs on the store. A
  dump goes back only with new state directories for the nodes, since their anchors are newer
  than the dump: copy `keys/`, `node` and `spool/` from each old state directory into the new one
  before it starts, and nothing else.

## When a node dies

A node that stops answering is **given up** by the others 15 s after its last beat, as a restart
of one server ends what it held and no more.

- **Its sessions end.** Each is closed in the audit log with `node_lost`. A page that was on one
  says the node that held it stopped, and its Reopen opens a new session on a node that is up. An
  agent's handle on it answers 410 `session_expired`.
- **Its agent runs go on,** from the node that gave it up, as a restart resumes them: a run asleep
  wakes at the time it was given, a run that waited for a confirmation holds its call again (one
  entry in the Inbox, and no second notification), and a run its person stopped stays stopped.
- **When it comes back,** started again on its state directory, it is the same node: it takes
  back nothing that moved, and closes nothing a second time.

A node that only stood still (a machine paused, a store it couldn't reach) stops driving its runs
once it hasn't reached the store for 10 s, before the others give it up: a run has one driver. All
the nodes paused together give no one up.

## Removing a node

To take a node out of the instance, so that the others trust it no more, run on any node:

```sh
salsa node remove n2 --state-dir /var/lib/salsa
```

Its row and its key leave the store, and the other nodes refuse it. A node that is up is removed
only with `--force`, since it stops and its sessions end: it finds out at its next beat (within
2 s), says why in its log and stops, exit 3. Its state directory never starts again (a service
manager should leave it stopped: `RestartPreventExitStatus=3` in a systemd unit). To add that
machine again, join it as a new node on a new state directory; it may take the same name.

- **Its recordings stay listed,** as `removed` (Server removed in the app): their files were in its
  spool. With `[storage]`, `salsa recording fetch` puts one back in another node's spool from the
  bucket.
- **Removing a node doesn't take back what it was given:** it still has the instance's keys and
  the store's address. For a machine that may be in someone else's hands, also take its access to
  the store away, change the instance's secrets, and change the instance's file if it had one.

## Backing up a cluster

A backup is two things: the database's dump, which `pg_dump` takes while the nodes run, and one
node's `keys/` and `tls/`, which hold the keys that open what the store holds sealed (or the
instance's file, with which a new node has those keys again).

```sh
pg_dump --format=custom --file salsa.dump "postgres://salsa@db.internal/salsa"
tar -C /var/lib/salsa -czf salsa-keys.tar.gz keys tls
```

Keep the two apart: together they open the instance's keys. A lost node needs no backup of its
own, since a new one joins. The recordings are in each node's spool, not in these: keep them in a
bucket (`[storage]`) to have them after a node is lost.

To restore, into a new, empty database that the role owns, before any node starts on it:
`pg_restore --no-owner --dbname "postgres://salsa@db.internal/salsa" salsa.dump`, and the keys
into a state directory.

**An update copies nothing here.** The backup that a first start on a newer release keeps in
`before-update/` is of a SQLite store alone: take the dump before you update.

## Several containers as one instance

`tools/container/cluster/compose.yaml` runs one instance as three nodes on Postgres, behind a
front that every browser reaches: five containers on one Docker host, with Docker Compose 2.23.1
or later. Each node has a volume of its own and starts from the instance's file: nothing is typed
on a node.

<!-- unpublished-note -->
> [!NOTE]
> Salsa's container image, release and packages are not published yet, so the commands here that
> pull `merameclabs/salsa`, download a release or install a published package don't work today.
> What works today is a build from source, in a clone of the repository:
> `nix develop -c just demo-local` runs Salsa on this machine with three targets, and
> `nix develop -c just release` builds the binary.

It needs what [a server for others](operator.md#for-others-a-name-and-a-certificate) needs: a DNS
name that reaches the Docker host, and a certificate and key for that name that the browsers
trust. Put `compose.yaml` and the nodes' config, `tools/container/cluster/salsa.toml`, in a
directory of its own on the Docker host, with the certificate beside them as `salsa.crt`, and
there, with the key's file `salsa.key`:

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

- `salsa-seccomp.json` is the image's seccomp profile, which each node takes as one container
  does ([The full sandbox](operator.md#the-full-sandbox)).
- `.env` names the instance (`SALSA_NAME`; `SALSA_PORT` too, when it isn't 8443): its public URL
  is `https://salsa.home.example:8443`, which the front publishes on every address of the Docker
  host.
- `secrets/` holds the instance's three secrets, each a file only the image's user (uid 10001)
  reads: the TLS key, Postgres's password, and the instance's file. Compose gives each node and
  Postgres the ones it needs as Docker secrets: none of them is in `compose.yaml`, an image, or a
  container's environment (from a checkout, `tools/container/no-secrets` looks for them there on
  the Docker host).

One of the nodes prints the first-run link: open it, and make the first admin as on one server.
`docker compose ps` shows the five containers, the nodes `(healthy)`, and the CLI runs in any
node's container:

```sh
docker compose exec node-1 salsa node list
```

lists three nodes `serving`, each named by its hostname and four hex digits (`node-1-ac21`). Its
volume keeps both: the same container started again is the same node.

**The front** is HAProxy, passing each new TCP connection whole, TLS and all, to the node with the
fewest connections among those whose `/readyz` answers `ok`. It asks each node every 2 s, so a node
that is stopped, drained or not started yet gets no new connection. TLS ends at each node. Nodes
see every connection come from the front's address.

**WebTransport doesn't go through the front:** HAProxy carries TCP. So the nodes run with
`SALSA_WEBTRANSPORT: "off"`, and pages reach their sessions over WSS.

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

**When a node's container dies,** Docker starts it again (`restart: unless-stopped`). Started again
on its volume, it is the same node. A node whose volume was removed is a new node when it starts,
and the old one shows `gone` until you remove it. **A node's volume holds its recordings:**
removing the volume removes them, unless `[storage]` keeps them in a bucket.

**Removing a node:** drain it, stop its container, remove it from the instance, then its volume,
and take its service and volume out of `compose.yaml`. Stop it once `salsa node list` says
`drained`:

```sh
docker compose exec node-1 salsa node drain node-4-1a2b
docker compose exec node-1 salsa node list
docker compose rm --stop --force node-4
docker compose exec node-1 salsa node remove node-4-1a2b
docker volume rm salsa_node-4
```

**Backing it up:** the database's dump, one node's `keys/`, and `secrets/`, each readable by you
alone:

```sh
umask 077
docker compose exec -T postgres pg_dump --username salsa --format custom salsa >salsa.dump
docker compose cp node-1:/var/lib/salsa/keys salsa-keys
sudo tar -czf salsa-secrets.tar.gz secrets
sudo chmod 0600 salsa-secrets.tar.gz
```

Keep the dump apart from the other two. To restore, on new volumes (`docker compose down
--volumes`, or another Docker host with `secrets/` put back): start Postgres alone, restore the
dump into its new, empty database, then the rest. Each node joins from the file as a new node:
remove the old ones, which `salsa node list` shows `gone`.

```sh
docker compose up -d --wait postgres
docker compose exec -T postgres pg_restore --username salsa --dbname salsa --no-owner <salsa.dump
docker compose up -d
```

**Upgrading:** one node at a time, with no session cut ([Upgrading a
cluster](#upgrading-a-cluster) says what holds meanwhile). Pull the new image first, keeping the
older one's name, and take the database's dump. A node's container goes on running the image it
was made from until it is made again, so nothing changes yet:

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

Until the last node is made again, name the node in each `docker compose up`: a plain `docker
compose up -d` makes every node still on the old image again at once, undrained, and ends their
sessions.

**Going back** needs no dump: give the older image its name back, then each node in turn by the
same four commands.

```sh
docker tag merameclabs/salsa:before merameclabs/salsa:latest
docker run --rm merameclabs/salsa seccomp-profile > salsa-seccomp.json
```

**Going back to an image the store no longer takes** (one older than the one you updated from; its
node's log says so) takes the dump, and ends every session. Restore it on new volumes, never
beside the nodes' old ones: their anchors are newer than the dump, and `salsa audit verify` would
say for good that the audit log was changed. The recordings are in the old volumes, so bring each
node's across, with the name and keys that make it the same node. First copy them out:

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

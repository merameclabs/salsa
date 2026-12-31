# Guacamole's encrypted JSON

For the operator of an application that puts Apache Guacamole in front of its own users with
Guacamole's encrypted JSON extension (`guacamole-auth-json`). Such an application moves to Salsa
by changing the address it posts to and sends its users to. Its backend keeps its key and its
JSON: Salsa takes the same blob, as Guacamole 1.6 does, and Salsa's recording, audit log and
dialer apply to what it opens. [The same blobs at both](../reports/guacamole-json.md) compares
the two, answer by answer.

## Setting it up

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

The person is the sign-in, named by the JSON's `username` and the key's id (`gk-…`) in Live
sessions, the recordings and the audit log (`login.signed_in` with method `guacamole_json`;
`login.failed` with the reason of each refused blob or token: `bad_signature`, `expired`,
`no_expiry`, `untrusted_network`, `token_spent`, `token_expired`…). It reaches the connections its
JSON lists and nothing else: no target a role gives, no page of an admin's, no agent, no one
else's session. Its connections are targets of its own, which end with it, mapped as `salsa import
guacamole` maps a connection (SSH, VNC and RDP), their passwords in the vault.

## Where Salsa is stricter than Guacamole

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
  short-lived certificate ([Terminals: SSH targets](operator.md#terminals-ssh-targets)), never with the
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
  watches; the answer and the audit log say so ([below](#watching-another-persons-connection)).
- **`singleUse` needs `expires`.** A `singleUse` blob without one is refused (`no_expiry`), as
  Guacamole refuses it, even with `allow_no_expiry`; so is a `singleUse` connection, by name. And
  a `singleUse` connection, once opened, spends its whole blob ([below](#opening-once)), where Guacamole spends
  only the connection, within the one sign-in.
- **Not yet:** Guacamole's REST API beyond `/api/tokens`, a join in the application's frame
  (a join opens at the top level), and asking an SSH host for the type of key `host-key` holds.

`trusted_networks` is checked against the address the request came from: behind a proxy or a load
balancer, that is the proxy's.

## Watching another person's connection

As with Guacamole, an application lets a second person into a first person's connection (a
teacher watching a student's desktop, support looking at a customer's): the first blob's
connection has an `id`, and the second blob's has `join` with that id in place of a protocol and
a host:

```json
{"username": "student", "expires": 1767225600000, "connections": {
  "Desk": {"id": "student-42", "protocol": "vnc", "parameters": {"hostname": "10.20.0.7", "port": "5900"}}}}
{"username": "teacher", "expires": 1767225600000, "connections": {
  "Watch": {"join": "student-42", "parameters": {"read-only": "true"}}}}
```

The second browser lands on the session the connection with that id has open (the newest, when it
was opened more than once), as a watcher: what it types and points reaches nothing. The first sees
who watches, and the watch is in the audit log as `session.watched`.

- **An id belongs to its key:** only a sign-in under the same key joins it.
- **A join with no session open** (not yet opened, or ended) opens nothing: the browser is told
  the session to watch isn't open, and the audit log has `login.failed` with reason
  `join_not_open`.
- **The answer names each join** and what Salsa does with it (`salsa.connections.NAME`: `{"join":
  ID, "notes": […]}`).

## Opening once

A blob with `"singleUse": true` signs in once: posted again, or opened again in `?data=`, it is
refused (`single_use_spent`) until its `expires`. A connection with `"singleUse": true` opens
once: a second open of it is refused with why, and from then on its blob is refused too. The
spent mark is in the store, so every node refuses it.

## In the application's own page, at Guacamole's addresses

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

What the frame does:

- **It needs no cookie,** so a browser that withholds third-party cookies shows it: the page
  spends the token itself and holds the sign-in in its memory.
- **It shows the connection alone,** filling the frame, with its keyboard, pointer and clipboard
  (the framing page allows the clipboard with `allow`, as above).
- **It says why nothing opened:** an ID that names none of the sign-in's connections, a connection
  Salsa refused at the sign-in, or a target that can't be reached.
- **When the session ends,** it says that the session has ended: never Salsa's sign-in page. A
  reload opens nothing, since the token is spent: the application gets a new one.
- **A changed `src`** (another of these addresses in the same frame) is followed, as Guacamole's
  page follows it: a new token signs in afresh and opens what the address names.

At the top level, the same addresses work the same way.

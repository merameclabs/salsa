# The same Guacamole JSON blobs at Guacamole 1.6 and at Salsa

An application that signs its users in to Apache Guacamole with the encrypted JSON extension
(`guacamole-auth-json`) moves to Salsa by changing the address it posts to: Salsa takes the same
blob ([the operator's guide](../guides/operator.md#an-application-that-signs-its-users-in-with-guacamoles-encrypted-json)).
Salsa's own tests make their blobs by the recipe in Guacamole's manual. This report is the same
claim against Guacamole itself: one set of blobs, posted to both products' `/api/tokens` on one
host in a test lab, in December 2026, and what each answered.

## How it was run

The pair: Apache's `guacamole/guacamole:1.6.0` and `guacamole/guacd:1.6.0` images with the JSON
extension turned on (`JSON_SECRET_KEY`, `JSON_TRUSTED_NETWORKS`), and a Salsa built from this
repository, with `[guacamole_json]` on the same key and the same trusted networks (the host,
Docker's networks and the lab's subnet), on one host; the same SSH, VNC and RDP targets behind both.
The run's script
made the blobs under the pair's key by the manual's recipe, had the host post each to Salsa and then
to Guacamole, as an application's backend would, and read each answer: a sign-in (its username,
data sources, and the connections its token lists: Guacamole's REST API, Salsa's
`salsa.connections`) or a refusal, with the line of each product's log that says why. One blob was
posted from a machine outside those networks, which neither trusts. Then a token of each product opened the pinned SSH
connection, and the `singleUse` one, in headless Chromium, at Guacamole's client address on each
(`/guacamole/#/client/ID?token=…`), and a line typed into each wrote a file on the SSH host, which
the run read back. The `singleUse` blob was then posted again.

The run: `6cba9a`, 2026-12-22 04:23 UTC; Salsa 0.1.0 (commit b86fdc7dc5e4d01e09f34c896cc5a26bdaf412de), Guacamole 1.6.0 (guacamole/guacamole:1.6.0, guacamole-auth-json).

The run's every answer, its log lines and each case's JSON (passwords left out) are in
[`guacamole-json.json`](guacamole-json.json).

## What each answered

`stricter` names the bullet of the operator's guide, "Where Salsa is stricter than Guacamole", that
says Salsa answers otherwise there by design; `same` is the same answer (both signed in with the
same username and connections, or both refused).

<!-- json-auth table:begin -->
| Case | Salsa | Guacamole 1.6.0 | Salsa's reason (its log) | Guacamole's reason (its log) | Verdict |
|---|---|---|---|---|---|
| The SSH host, its `host-key` the Ed25519 key (`ssh-pinned`) | signed in: Shell | signed in: Shell |  | User "ssh-6cba9a" (authenticated by "json") successfully authenticated from 172.18.0.1 | same |
| The SSH host, its `host-key` the ECDSA key (`ssh-pinned-ecdsa`) | signed in: Shell | signed in: Shell |  | User "ecdsa-6cba9a" (authenticated by "json") successfully authenticated from 172.18.0.1 | same |
| `expires` a minute ago (`expired`) | refused: 403 `INVALID_CREDENTIALS` | refused: 403 `INVALID_CREDENTIALS` | `expired` | Authentication has failed for address "172.18.0.1" (current total failures: 1/5). | same |
| The VNC desktop (`vnc`) | signed in: Desk | signed in: Desk |  | User "vnc-6cba9a" (authenticated by "json") successfully authenticated from 172.18.0.1 | same |
| One bit of the blob changed (`tampered`) | refused: 403 `INVALID_CREDENTIALS` | refused: 403 `INVALID_CREDENTIALS` | `bad_signature` | Signature of submitted data is incorrect. | same |
| The RDP desktop (NLA), pinned by its `cert-fingerprints` (`rdp-pinned`) | signed in: Windows | signed in: Windows |  | User "rdp-6cba9a" (authenticated by "json") successfully authenticated from 172.18.0.1 | same |
| Sealed under another key (`other-key`) | refused: 403 `INVALID_CREDENTIALS` | refused: 403 `INVALID_CREDENTIALS` | `bad_signature` | Decryption of received data failed: javax.crypto.BadPaddingException: Given final block not properly padded. Such issues can arise if a bad key is used during d | same |
| SSH, VNC and RDP in one blob (`all-three`) | signed in: Desk, Shell, Windows | signed in: Desk, Shell, Windows |  | User "three-6cba9a" (authenticated by "json") successfully authenticated from 172.18.0.1 | same |
| The SSH host with no `host-key`, beside the pinned VNC one (`ssh-unpinned`) | signed in: Desk | signed in: Desk, Shell |  | User "unpinned-6cba9a" (authenticated by "json") successfully authenticated from 172.18.0.1 | stricter: Pins |
| No `expires` (`no-expires`) | refused: 403 `INVALID_CREDENTIALS` | signed in: Shell | `no_expiry` | User "noexpiry-6cba9a" (authenticated by "json") successfully authenticated from 172.18.0.1 | stricter: `expires` |
| An SSH host outside `[guacamole_json]`'s `cidrs`, beside the pinned one (`outside-cidrs`) | signed in: Shell | signed in: Elsewhere, Shell |  | User "outside-6cba9a" (authenticated by "json") successfully authenticated from 172.18.0.1 | stricter: `domains` and `cidrs` |
| A connection with an `id`, for the join below (`join-first`) | signed in: Shell | signed in: Shell |  | User "student-6cba9a" (authenticated by "json") successfully authenticated from 172.18.0.1 | same |
| A `join` of that `id`, read-only (`join`) | signed in: Watch | signed in: Watch |  | User "teacher-6cba9a" (authenticated by "json") successfully authenticated from 172.18.0.1 | same |
| Posted from outside the trusted networks (`untrusted`) | refused: 403 `INVALID_CREDENTIALS` | refused: 403 `INVALID_CREDENTIALS` | `untrusted_network` | Authentication has failed for address "203.0.113.7" (current total failures: 1/5). | same |
| A `singleUse` connection, before it is used (`single-use`) | signed in: Shell | signed in: Shell |  | User "once-6cba9a" (authenticated by "json") successfully authenticated from 172.18.0.1 | same |
| The same blob again, once its connection was opened (`single-use-again`) | refused: 403 `INVALID_CREDENTIALS` | signed in: Shell | `single_use_spent` | User "once-6cba9a" (authenticated by "json") successfully authenticated from 172.18.0.1 | stricter: `singleUse` needs `expires` |

| In a browser, at Guacamole's client address | Salsa | Guacamole 1.6.0 |
|---|---|---|
| The SSH host, its `host-key` the Ed25519 key (`ssh-pinned`) | opened; the line typed in it ran on the host | didn't open: page.waitForFunction: Timeout 45000ms exceeded. (the page: Connection Error An internal error has occurred within the Guacamole server, and the connection has been terminated. If the problem persists, please notify your system administrator, or check your sys) |
| The SSH host, its `host-key` the ECDSA key (`ssh-pinned-ecdsa`) | didn't open: page.waitForFunction: Timeout 45000ms exceeded. | opened; the line typed in it ran on the host |
| A `singleUse` connection, before it is used (`single-use`) | opened; the line typed in it ran on the host | didn't open: page.waitForFunction: Timeout 45000ms exceeded. (the page: Connection Error The requested connection does not exist. Please check the connection name and try again. ReconnectLogout) |
<!-- json-auth table:end -->

## What it shows

- **The format is the same.** Both products signed in, with the same username and the same
  connections, every blob sealed by the manual's recipe under the shared key: SSH, VNC and RDP
  (NLA, its certificate pinned) alone and together, a connection with an `id`, its `join`, and a
  `singleUse` connection. Both refused the expired, the tampered, another key's and the untrusted
  blob, with the same answer (403, `INVALID_CREDENTIALS`), which tells the poster nothing more; each
  says why in its own log.
- **Where Salsa is stricter, it is where the guide says.** An SSH connection without its
  `host-key` (Pins), a blob with no `expires`, a host outside `[guacamole_json]`'s `cidrs`, and a
  `singleUse` blob posted again once its connection was opened, which Guacamole signs in again
  with a fresh connection (`singleUse` needs `expires`: Salsa spends the whole blob).
- **Guacamole lists its other data sources.** The pair's Guacamole also has its PostgreSQL
  extension, so every sign-in's `availableDataSources` has `postgresql` and `postgresql-shared`
  beside `json`. A Guacamole with the JSON extension alone lists `json`, as Salsa does; the
  comparison sets the pair's other two aside.
- **The SSH host key: each opens with a different line.** Salsa's SSH client asks the host for
  its Ed25519 key first, Guacamole 1.6's (libssh2) for ECDSA P-256 first, and each checks the key
  it gets against `host-key`'s one line. So on a host with both keys, as OpenSSH has by default,
  the Ed25519 line opens the connection in Salsa and not in Guacamole ("Host key does not match
  known hosts entry"), and the ECDSA line the reverse (`host_key_mismatch`). Two lines in
  `host-key` open nothing in Guacamole, which reads one. The guide's Pins says to give Salsa the
  Ed25519 line. If Salsa asked the host for the type of key the line holds, the line an
  application gives Guacamole would work in Salsa too; it doesn't yet.
- **SSH by Salsa's certificate.** Salsa logs in to the SSH host with its own certificate, never
  the blob's password, for a principal named at each sign-in. The pair's Linux target admits those
  principals by the `AuthorizedPrincipalsCommand` the guide gives; without it, Salsa's token opens
  nothing on a host that only Guacamole's password reaches.
- **`singleUse` is spent at the connect in both,** even a connect that fails: Guacamole's
  `singleUse` connection, pinned by the Ed25519 line it doesn't take, failed its first connect,
  and its page's reconnect was told the connection doesn't exist.

Both products answered alike in every case not listed above.

# Administering Salsa

This guide is for the administrator of a Salsa server: the person who decides which machines it
reaches, who may open them, and what agents may do there. The work is done in the web
application, at `/app/` on your server. Installing the server, its config file and TLS are in
[Running Salsa](operator.md); what your users see is in [Using Salsa](user.md).

A new server takes four steps to be useful to a team:

1. [Make the first admin](#first-run), with the link the server prints.
2. [Add a connection](#connections): an SSH server, or a VNC or RDP desktop.
3. [Let people in and give them roles](#people-and-roles), so that they may open it.
4. [Set up a model provider](#model-providers), so that they can give agents tasks.

After that, an admin's pages are in two groups of the navigation: **Oversight** (what goes on
now, and what went on) and **Administration** (what the server is set up with):

| Page | What you do there |
|---|---|
| **Live sessions** | See every session running now, watch one, end one ([below](#live-sessions-and-the-audit-log)) |
| **Audit log** | Find who did what, and export it ([below](#the-audit-log)) |
| **Connections** | Add and change the machines, their folders, and the computers that run the Salsa client ([below](#connections)) |
| **Users** | Invite people, give them roles, turn them off or remove them; **Roles** is its second tab ([below](#people-and-roles)) |
| **Agents** | Agents with a key of their own, the policy, people's MCP clients and tokens, model providers, settings ([below](#agents-access)) |
| **Nodes**, **Operations** | The server's own health ([below](#nodes-and-operations)) |

The pictures are of a test server on which the first admin, `root@example.test`, adds a terminal
`web-1` and a desktop `desk-1` for the role `ops`, sets up a model provider for `ops`, and gives
`ops` to `alice@example.test`.

## First run

Start the server on an empty state directory: its container on a new volume
([Salsa in a container](operator.md#salsa-in-a-container)), or the release binary as

```sh
salsa serve --listen 0.0.0.0:8443 --public-url https://salsa.example.com:8443 \
  --state-dir /var/lib/salsa --config /etc/salsa/salsa.toml
```

While nobody is an admin, it writes the **first-run link** to its log as it starts (stderr;
`docker logs salsa` in the container):

```text
salsa serve: first run: open https://salsa.example.com:8443/app/setup#code=K7QM-3XPA-9VHT-2DWR-6NBE to make the first admin
```

Open the link. The page, **Set up Salsa**, takes the code from it. Type your email and your name,
and press **Add a passkey and continue**:

![Set up Salsa: its steps, Your admin passkey then Set up this server; your email and your name, and Add a passkey and continue](images/admin-first-run.png)

Your browser makes a passkey, and you are signed in as the server's first admin, a local account
that signs in with that passkey. Add a second passkey on another device, in **Preferences**, so
that losing this one doesn't lock you out.

- The code is new at each start and is never stored. Once there is an admin, the link no longer
  works. Opened without its code (`/app/setup`), the page asks for it as **First-run code**.
- To make the first admin from the server's shell instead:
  `salsa user grant you@example.com admin --state-dir /var/lib/salsa` (in the container,
  `docker exec salsa salsa user grant you@example.com admin`).

Your home page, **Targets**, now shows **Set up this server**: the three things left to do, each
with its link and what it is for, and how many are done.

![Home with Set up this server, 0 of 3 done: Add a connection, Set up a model provider, and Give people roles, and Hide at its end](images/admin-checklist.png)

On a server that is yours alone there is nobody to give roles to: **Hide** puts the list away.

[![The Set up Salsa card with the first-run code filled in; an email and a name are typed and Make the admin with a passkey opens the app with its Set up this server list. Add a connection: name web-01, host and port, Fetch the key from the host shows the key's fingerprint, Pin this key, a user, Save. On Targets, web-01 opens a terminal and git log prints.](https://github.com/merameclabs/salsa/raw/docs-media/first-run.webp)](https://github.com/merameclabs/salsa/raw/docs-media/first-run.webm)

From a new server's first-run link to a first terminal: the admin made with a passkey, a
[connection added](#add-a-connection) with its host key fetched and pinned, and its terminal
opened. The forms are played at 1.5×, the terminal in real time. The host here already trusts
Salsa's SSH user CA, so nobody in the clip does the form's **Set up the host for Salsa's
sign-in** step, which a host of yours needs once.

## Connections

A **connection** is a machine people and agents open, and how Salsa reaches it: an SSH server (a
terminal), or a VNC or RDP desktop. The people who may open it see it as a **target**, on
**Targets**. **Connections** lists them all, with each one's kind, address, how its host is
trusted and its roles.

### Add a connection

**Add a connection** opens the form. It asks three things: where the machine is, how Salsa
signs in, and who may open it. It shows only the fields its **Kind** needs, and keeps what few
people change folded under **More options**. **Save** and **Save and test** stay at the foot of
the view as you scroll.

![New connection: web-1, an SSH connection on 127.0.0.1, its user, its host key pin, and the role ops](images/admin-new-target.png)

**Where it is**

- **Name**: 1 to 63 lowercase letters, digits and dashes. People see it.
- **Kind**: SSH, VNC or RDP.
- **Connect over**: **TCP**, with the **Host** and the **Port** (which starts as the kind's usual
  one: 22, 5900 or 3389); **WebSocket**, with a `wss://` URL, for a host behind one such as a
  Proxmox guest's console; or **Salsa client**, for a computer Salsa can't reach
  ([below](#a-computer-with-no-inbound-port)).
- **Host trust**. Salsa trusts nothing on first use, so a connection needs its host's pin, and a
  wrong pin refuses the session.
  - SSH: the **Host key pin** (`SHA256:…`, as `ssh-keygen -lf` prints it), or a host CA's public
    key. **Fetch the key from the host**, over the pin's field in a new form, shows the key the
    host presents now.
  - RDP: the **Certificate pin (SHA-256)**. **Fetch the certificate from the host** shows the one
    it presents.
  - Compare what was fetched with the host's own before you pin it. On Windows, PowerShell run as
    an administrator prints the certificate's SHA-256:
    `(Get-ChildItem 'Cert:\LocalMachine\Remote Desktop').GetCertHashString('SHA256').ToLower()`.
  - A VNC desktop over TCP has no pin to give unless it serves TLS: the list says **Not
    verified**, since the protocol can't prove the host.

**How Salsa signs in**

- **User**: the account Salsa logs in as.
- **SSH** needs no password or key. Salsa logs in with a short-lived certificate from its own CA,
  which the host must trust once. Under **Password**, **Set up the host for Salsa's sign-in**
  shows the three things to put on the host, each with **Copy**: the CA's public key, this
  connection's principal (`NAME/USER`), and two lines for `sshd_config`
  ([Terminals: SSH targets](operator.md#terminals-ssh-targets) explains them). It is open on a new
  connection with no password, and when a test's sign-in is refused; its heading folds it.
- **VNC and RDP** take a password from Salsa's vault. **Password** says **No password** until
  **Set a password** writes one as a secret bound to this connection; nobody sees it again. The
  list then shows the secret's name, never the password, and nothing is typed there.
- **Protocol**, for RDP: **Kerberos** for a computer in a domain, with its realm and KDC;
  **NTLM** for a Windows computer in none (a PC at home, a server in a workgroup, a cloud VM).

**Who may open it**

- **Roles**: who may open it ([People and roles](#people-and-roles)). A new connection starts
  with your own roles. With no role, nobody sees it on Targets.
- **Folder**: the path of its folder, such as `floor-3/east`, made if it isn't there
  ([Folders](#folders)).
- **Tags**, such as `prod`: the agents' policy reads them. Unless you change the policy, an
  agent's commands, typing and clicks on a connection tagged `prod` wait for its person's
  confirmation ([Policy](#policy)).

**More options** holds what a session may do, and its limits. Its defaults suit most connections;
on a saved connection it is open from the start when one of them was changed.

- **Clipboard**, for a desktop: both directions, one, or off, and the largest transfer.
- **Sound**, for RDP: **Off** for a desktop nobody should hear (a kiosk, a shared lab machine).
  Salsa then doesn't take the host's sound at all.
- **File transfers**: what people may move in their sessions: upload and download, one of them, or
  off, whatever way the files go. Each transfer, and each one refused, is in the audit log as
  `file.transferred`, with the way it went. A desktop saved before it had this setting follows its clipboard: where the
  clipboard is off, so are files, until you choose.
- **Move files over SSH**, for a desktop: an SSH connection, as a rule to the same computer, whose
  SFTP shows the desktop's folders and moves its files. Without it an RDP desktop moves files by its
  clipboard and a drive, and a VNC desktop, unless it is reached through the Salsa client, by a short
  address that its person opens there, in a browser that isn't signed in. `file.link_made` and
  `file.link_opened` in the audit log say when, and from which network address. To have no such
  addresses on your server, set `[files] links = false`
  ([what an address allows](../design/security.md#a-file-address)).
  Whoever may open the desktop gets those files, as that connection's account: they need no right to
  open the SSH connection, and get no terminal on it. Files go over it in the directions that both
  the desktop's **File transfers** and the SSH connection's own allow: turn the SSH connection's off,
  and every desktop that uses it stops moving files over it. An SSH connection in use this way can't
  be deleted until the desktop names another, or none.

**Save**, and the list says "Saved web-1". What the server refuses is listed over the form and
said under its field, until you change that field. In the pictures' walk, a second connection
`desk-1` is a VNC desktop with the role `ops` and the tag `prod`.

### Test, change, rename and delete

Open a connection from the list to change it. Edits apply to the next session opened.

- **Test connection**, on a saved connection's page, connects as a session would and says how far
  it got: the host reached, its key or certificate the trusted one, the credentials taken.
  Nothing runs on the host. It tests the connection as saved, not the form's unsaved changes:
  **Save and test**, beside **Save**, saves them and shows the test's result on the connection's
  page. A test that passes offers **Open NAME**, the connection's session.
- **Duplicate**, in a row's menu in the list, copies a connection into a new form. Its secret isn't bound to the
  copy until you **Change the password**.
- **Rename** gives it a new name. Its secrets, roles and folder go with it, a policy that names it
  is saved as a new version with the new name, and its recordings and audit entries are found by
  either name. Sessions open on it end. An SSH host must accept the new principal, `NEW/USER`,
  before the next session. A Salsa client's connection can't be renamed.
- **Delete** removes it. Sessions open on it end within seconds ("An admin took away your access
  to this target"), and a secret bound to it alone is deleted with it: the dialog lists them.
- Connections from the server's config file say **From the server's config file** beside their
  name and can't be changed here. Those added with `salsa target add` can.

### Folders

Folders group connections as a tree, at most 8 deep, and a role given to a folder may open every
connection in it and in the folders below it. People browse the same folders on Targets.

- **New folder**, in Connections, makes one in the folder you are browsing. A connection's
  **Folder** field puts it in one.
- Each folder's menu has **Roles**, **Rename**, **Move** and **Remove**. Removing a folder keeps
  its connections: they go to its parent.
- Moving a connection out of a folder, or taking a role from the folder, ends the sessions that
  only that role allowed.

### A computer with no inbound port

A computer behind NAT, or with no port Salsa can reach, runs the **Salsa client**, which connects
out to Salsa and carries the desktop.

1. Add a VNC connection, and set **Connect over** to **Salsa client**. **Save**.
2. Its page opens at **Its computer**. Press **Make an enrolment code**: it shows a one-time
   code, good for an hour, the client's download, and the command to run on that computer, with
   Salsa's address, the code and the pin of Salsa's certificate.
3. Run the command on the computer. A Linux computer needs a VNC server on its own loopback
   address (`x11vnc -localhost -display :0 -forever -shared`); a Windows one needs nothing more.

The page then says the computer enrolled and its client is connected, and the list's pill says
**Client connected** (**Not enrolled** before, **Client offline** while the client isn't
running). Deleting the connection ends its sessions and stops the client.

The computer must be able to reach Salsa's address. A Salsa at `http://localhost`, as the quick
start leaves it, answers its own machine alone and says so in the code's place:
[open it to your other computers](operator.md#from-the-quick-start-to-your-other-computers)
first.

**Its terminal too.** The same client carries that computer's SSH server, with no second code:
add an SSH connection, set **Connect over** to **Salsa client**, and as its **Computer** give the
name of the VNC connection that enrolled it. The computer's SSH server must trust Salsa's CA as
any other does. Pin its host key as `ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub` prints it
there (nothing fetches it for you here). Deleting the VNC connection ends the terminal's sessions
too.

More on the client (its flags, running it as a service) is in
[the operator's guide](operator-clients.md).

### A Windows computer

There are two ways in:

| | RDP | The Salsa client |
|---|---|---|
| Needs | Salsa reaches the computer's port 3389 | No inbound port |
| Shows | A desktop of the account's own | The desktop on the computer's own screen, shared with whoever sits there |
| Windows Home | No: it takes no RDP | Yes |

For RDP:

1. On the computer, turn on **Settings**, **System**, **Remote Desktop**. The account needs a
   password, and is an administrator or in the group **Remote Desktop Users**.
2. In Salsa, add an RDP connection with the computer's address. For a computer in no domain
   choose **NTLM** as its protocol. Kerberos, the default, is for a domain's.
3. Fetch its certificate, compare it ([above](#add-a-connection)), and pin it. Windows makes
   itself a new one every six months: sessions are then refused until you compare and pin that
   one.
4. Give the account's user name and, with **Set a password**, its password.

What to expect of Windows:

- **One desktop for each account.** Signing in over RDP takes the desktop from wherever the
  account was signed in before, its own screen included. Give an agent an account of its own when
  it shouldn't take its person's desktop, and one for each agent that works at the same time.
- **The first sign-in is slow.** Windows makes the account's profile, which may show a wait or a
  black screen for a minute.
- **User Account Control** ("Do you want to allow this app to make changes?") shows in the
  session, and an agent asks you before it answers. Windows closes the prompt after two minutes:
  if it has gone when you come, hand back and tell the agent to open it again. Through the Salsa
  client the prompt shows only where the client was enrolled with `--service`
  ([the operator's guide](operator-clients.md#as-a-windows-service));
  without it, the prompt must be answered at the computer.
- **Other keyboard layouts.** The text an agent types is right whatever the layout. Its
  shortcuts (`Ctrl+Z`) are right too when the account's desktop was signed in through Salsa, or
  through the Salsa client. On a desktop that another program or the computer itself signed in,
  Windows doesn't tell Salsa the layout, and an agent's shortcuts are placed as on a US keyboard:
  sign the account out once, and in again through Salsa.

### A Linux desktop

What to add depends on the desktop, and the way in must be turned on at the computer first:

- **GNOME** (Ubuntu's and Fedora's own): **Settings**, **System**, **Remote Desktop** turns on
  GNOME Remote Desktop, and shows the user name and password it takes, which are its own and not
  the account's. In Salsa add an **RDP** connection with **NTLM**, fetch its certificate and pin
  it, and give that user name and password. (Tried with GNOME Remote Desktop 46.) GNOME runs a
  Wayland session, of which x11vnc shows nothing.
- **A desktop on X11** (XFCE, MATE, Cinnamon): install `x11vnc`, choose a password with
  `x11vnc -storepasswd ~/.vncpw`, and in that desktop run
  `x11vnc -display :0 -rfbauth ~/.vncpw -forever -shared -add_keysyms`. In Salsa add a **VNC**
  connection with the computer's address, and that password with **Set a password**; **User** stays
  empty. x11vnc sends the screen and keys unencrypted, so do this only on a network you trust.
- **Elsewhere, or with no inbound port:** the same x11vnc with `-localhost` in place of
  `-rfbauth ~/.vncpw`, and the Salsa client beside it
  ([above](#a-computer-with-no-inbound-port)), which carries it encrypted.

An agent works in the desktop that is on the screen, with whoever sits there.

### Enrolment keys: many computers at once

For a fleet, one **enrolment key** enrols every computer with the same command, by hand or from a
deployment tool, with no connection added or code made for each. **Enrolment keys**, beside **New
folder** in Connections, lists the keys: each one with who made it and when under it, its folder, what its computers
offer, how many it has enrolled, and whether it still enrols (**Until** a date, **Revoked**,
**Ended** or **Full**).

**Make a key** asks for:

- **Folder**: where its computers go (made if it isn't there). That folder's roles may use them.
- **Each computer offers**: its desktop, its shell, or both. With a shell, the **Shell user**
  Salsa logs in as to each computer's SSH server, which must trust Salsa's CA.
- **When a computer enrols**: it joins the folder at once, or it waits for an admin to admit it.
- How long it **Lasts** (an hour to a year).
- Under **More options**: **Most computers** and **Most a minute**.

The key is shown once, with the client's downloads and the command to run on each computer: copy
it then, as Salsa keeps only its hash. Each computer becomes a connection named from its host
name (its shell's is `NAME-shell`). **Revoke** stops the key enrolling more; the computers it
enrolled stay.

A key that waits for an admin enrols each computer as **Waiting for an admin** in the list, and
nobody can open it yet. **Admit**, on its row, puts it in the key's folder. **Refuse**, in its
**⋯** menu, removes it, and its client is told so and stops.

The same from the command line, with each command's flags and the client's exit codes, is in
[Enrolling many computers](operator-clients.md#enrolling-many-computers).

### The clients' versions

Each connected client's row in Connections shows its version and build under its pill, and a line
above the list counts the fleet by build and says whether clients update themselves. When a
computer couldn't take a new build, an alert there names the build, the computer and the reason,
and no computer is offered that build until updates are set again. Turning updates on, and
rolling a build out to a share of the fleet, is the operator's
[Updating a fleet's clients](operator-clients.md#updating-a-fleets-clients).

## People and roles

A **role** is a name, such as `ops`. A person who holds a role may open the connections, and the
folders, that have it. Roles are granted to an email, so whoever signs in with that verified
email has them. A role exists while a person, an agent or a connection holds it: there is nothing
to create first.

### Let people in

There are two ways for people to sign in, and a server may use both:

- **An identity provider** (OIDC). Put `[oidc]` in the config file and restart
  ([Running Salsa](operator.md#first-run) has the settings). People then sign in with their usual
  account, and appear in **Users** at their first sign-in, with no roles.
- **An invitation**, when there is no identity provider or for someone outside it. In **Users**,
  **Invite a person** takes their email, their name and the roles they should have, and makes a
  link. Give them the link yourself: it is shown once, works once, and lasts seven days. With it
  they add a passkey, which makes their account. **Invitations**, below the users, lists those
  not yet used, each with **Withdraw**.

### Give a person roles

**Users** lists everyone who has signed in, with their email, their roles, their last sign-in and
their status. Search by name or email, and open a person's page. It says how they sign in, and
under **What they can open** each role they hold with the connections that admit it:

![User alice@example.test: her details, the roles ops, saved, and her account Active](images/admin-user.png)

Type the roles, separated by spaces, and press **Save**. They count from the person's next
request: when alice reloads, Targets lists `web-1` and `desk-1`
([the user's guide](user.md#opening-a-connection)). Taking a role away ends the sessions, theirs
and their agents', that only it allowed.

For someone who hasn't signed in yet, **Roles** has **Grant a role**, to an email: they have the
roles from their first sign-in. From the server's shell, the same is
`salsa user grant alice@example.test ops --state-dir /var/lib/salsa`.

**Roles** also lists each role, with the kind of admin it makes under its name, if any, and the
people, agents and connections that hold it.

### Turn someone off, or remove them

On a person's page:

- **Account: Turned off**, then **Save**, signs them out at once, ends every session they or
  their agents have open, stops the jobs their agents started, and refuses any new sign-in until
  you turn the account on again. Their roles are kept for then.
- **Remove** deletes the account, for someone who has left. It does all of the above, takes
  their roles away from their email, and deletes their passkeys, connected apps and connector
  tokens. The audit log and their recordings stay. If they sign in again through the identity
  provider they are a new person with no roles, so stop them at the provider too.

If a target didn't answer when Salsa stopped their agents' jobs there, the page names it: stop
the job on that target yourself.

You can't turn off or remove your own account, or take away your own admin role. Another admin
can.

### Kinds of admin

Four kinds of role carry more than access to connections. The server's config names which roles
they are ([the operator's guide](operator.md#people-and-roles)), and **Roles** shows each role's
kind.

| Kind | Config | May |
|---|---|---|
| **Admin** | `[admin] roles` (`["admin"]` by default) | Everything in this guide, including every recording, the audit log, the live sessions and watching another person's session |
| **Sysadmin** | `[admin] sysadmin_roles` (none by default) | Manage connections, secrets, people, agents and the policy. Sees no more of the recordings, the audit log, the live sessions or another's session than anyone does |
| **Auditor** | `[recording] auditor_role` (`auditor` by default) | Read every recording, the audit log and the live sessions. Changes nothing |
| **Approver** | `[admin] approver_roles` (none by default) | Confirm or decline the agents' actions the policy holds for an approver ([below](#approvers)), never their own agents'. An admin is an approver too |

Only an admin gives or takes away a role of one of these kinds, or turns off or removes someone
who holds one. So a sysadmin can't make themselves an admin or an auditor, and what they change
is in the audit log for an auditor to read.

### Confirm it's you

Risky changes need your passkey, used in the last 10 minutes: a person's roles or account,
removing them, a role granted to an email, an invitation, a secret, the agents' policy, a service
principal. Having signed in with the passkey counts. Otherwise Salsa asks, **Use your passkey**,
and then makes the change. If you sign in through the identity provider and have no passkey yet,
it sends you to **Preferences** to add one. Seeing other people's screens asks the same way
([below](#live-sessions-and-the-audit-log)). A server can turn this off
([the operator's guide](operator.md#people-and-roles), "Step-up").

## Moving from Guacamole

`salsa import guacamole` brings an Apache Guacamole's connections, users and groups into Salsa. It
runs on the server's machine, from a dump of Guacamole's database (1.x, PostgreSQL or MySQL) or
from its `user-mapping.xml`:

```sh
pg_dump guacamole_db > guacamole.sql        # or: mysqldump guacamole_db > guacamole.sql
salsa import guacamole guacamole.sql --dry-run --state-dir /var/lib/salsa
salsa import guacamole guacamole.sql --state-dir /var/lib/salsa
```

With Guacamole's Docker images, dump from its database's container
(`docker compose exec postgres pg_dump -U guacamole_user guacamole_db > guacamole.sql`).
`--dry-run` writes nothing and prints what the import would do; the run prints what it did, and
`--json` prints that report as one object. Run it as often as you like: a second run adds what
the first skipped, and keeps the connections and secrets that exist as they are.

| In Guacamole | In Salsa |
|---|---|
| An SSH, VNC or RDP connection | A connection named after it (`Web 1` becomes `web-1`), with its host, port and account. Its password goes to the vault as `web-1-password`, bound to it alone |
| An RDP or VNC connection's SFTP | An SSH connection of its own, `web-1-files`, with the desktop's directions, which the desktop moves its files over. An SSH connection to the same host and account is used instead, where its own File transfers allow as much. Nobody gets a role on the new one |
| A connection group | A folder (`Floor 3/East` becomes `floor-3/east`) with its connections in it |
| A user group | A role, `guac-` and its name (`Ops` becomes `guac-ops`), on its connections |
| A user's own connections | A role of theirs, `guac-user-` and their name |
| A user | Their roles, granted to their email |
| Telnet and Kubernetes connections | Skipped |
| Passwords of users, admin permissions, balancing, sharing profiles, concurrency limits | Not imported. The report lists each |

What to know before you run it:

- **Each connection needs its host's pin**, since Salsa trusts a host only by its pin. An SSH
  connection's `host-key` and an RDP connection's SHA-256 `cert-fingerprints` give it. A
  connection with neither is skipped and reported, and so is a desktop's SFTP with no
  `sftp-host-key`: give its pin and run the import again, with `--pin web-1=SHA256:…` (what `ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub` prints on the
  host) or, for RDP, the certificate's SHA-256 in hex.
- **SSH connections log in with Salsa's certificates.** Add the key `salsa ca show` prints to
  each host's `TrustedUserCAKeys`, and the principal `web-1/USER` to its
  `AuthorizedPrincipalsFile` ([Terminals: SSH targets](operator.md#terminals-ssh-targets)).
  Until then, a password from the vault is tried after the certificate.
- **RDP connections** log in with NTLM, as Guacamole does. One with no account in Guacamole asks
  the person who opens it for theirs.
- **People sign in anew.** A user's email is Guacamole's email address, else a user name that is
  an email, else the user name at `--email-domain example.com`. Each person signs in with your
  identity provider, or with a passkey from an invitation, and has their roles from the first
  sign-in. A user with no email is reported: grant their roles yourself. A turned-off user or
  group gets nothing, nor does a user whose account has expired.
- **Nested groups count**: a member of a member group gets both roles.
- **Folder permissions carry over.** A role that may see a connection group and use every
  connection in it and below it is granted on the folder, so its people also get what you put in
  the folder later. A role that may use only some of them keeps those connections one by one. A
  balancing group becomes a folder, with each of its connections a connection of its own. A
  group nested more than 8 deep puts its connections in its folder at that depth.
- **Other settings** map where Salsa has them: the switches of SFTP and of an RDP drive become
  **File transfers** (off where Guacamole had neither),
  `disable-copy` and `disable-paste` the clipboard's direction, `disable-audio` an RDP
  connection's **Sound** off. The report names every one it leaves out or does its own way.
- **Nobody becomes an admin or an auditor.** Grant those roles yourself.

What is there already is left alone:

- A connection of the same name that the import didn't add is kept as it is, and gets no roles
  and no password, since it may be another host. The report says what it lacks: if it is the same
  host, give it those `guac-` roles and the **Password** secret the report names, and run the
  import again.
- A secret of the same name is kept unless it is bound to that connection and holds Guacamole's
  password. Otherwise the password goes to `web-1-password-2`, and the report says so.
- A folder of the same path keeps its grants and gets none. The report names the roles on it
  that reach what the import puts in it.

## Live sessions and the audit log

Admins and auditors see both pages.

### Live sessions

**Live sessions** shows every session running now as a card: a picture of its screen, kept up to
date (a terminal's is what is written on it), who opened it, the target and its kind, since when,
who is in control and who is watching.
One word beside the name says its state: **Watched** (someone is watching it), **Connected**
(someone is in control of it and no one watches), or **Unattended** (no one is attached, as when an
agent works alone).

![Live sessions: alice's terminal on web-1 as a card, with its screen, Watch and End](images/admin-live.png)

- **Watch** joins a session as a viewer. Everyone in it sees your name. Its bar says
  **View only**, beside who is watching and who is in control, and **Live sessions** there brings
  you back here.
- **End** ends it after you confirm, and its people are told an admin ended it.
- The search box finds sessions by who, whose, the target or the server that holds them. The
  list beside it keeps one kind: people's terminals, people's desktops, agents' sessions, or the
  agents' sessions waiting for a person.
- **Table** lists them in rows, for many at once. The newest 50 show first, and **Show
  more** adds 50 at a time, up to 200.

Watching and ending are audited. A server whose config sets `[admin] unlisted_watch = true` also
offers **Watch unlisted**, which joins without showing your name to the session's people; the
audit log records it as `session.watched_unlisted`.

**Seeing someone else's screen takes your passkey**, used in the last 10 minutes (signing in with
it counts; signing in through the identity provider doesn't). Until then each picture reads
**Needs your passkey**, and the page has **Confirm it's you**. **Watch** asks the same way, and
so does playing a recording that isn't yours, in **Recordings**. What you confirmed stays open to
your sign-in for an hour. Ending a session never asks, nor does joining one its owner shared with
you.

### The audit log

The **Audit log** has everything the server audited, newest first: first run (`setup`), people
turned off and on and invited (`user`, `invitation`), roles granted and taken away (`role`),
targets and secrets changed (`target`, `secret`), sessions opened and ended (`session`), recordings
played (`recording`), agents' decisions and confirmations (`policy`, `approval`), kills (`agent`),
sign-ins (`login`), passkeys added and removed (`passkey`), passkey confirmations (`step_up`), an
agent's refused key or token (`credential`), and more. Each entry says how long ago it happened
(hover for the exact time), who did it, and what in a few words (hover for the action's name).
Find entries by **What** (an action such as `session.ended`, or a family such as `session`, the
word in brackets above), **Who** (an email or an id), **Subject** and dates. **Export as JSON
Lines** saves what was found.

About sign-ins:

- `login.signed_in` says how (the identity provider or a passkey) and from which address;
  `login.ended` says why (signed out, expired, replaced by a new sign-in in the same browser, or
  turned off by an admin). Both have the sign-in's id (`ls-…`) as their **Subject**, so a search
  for it finds the two.
- `login.failed` says how it was tried, from where and why. Repeats are counted: the first
  failure from an address is written at once, and the others of the following minute as one more
  entry that says how many (`tries`). Refused passkey confirmations and agents' credentials are
  counted the same way.
- The address is the one Salsa's server sees: behind a proxy, the proxy's.

Admins and auditors also see every recording, in **Recordings**
([the user's guide](user.md#recordings)). Sending the audit log to a SIEM is in
[the operator's guide](operator-records.md#the-audit-log-in-a-siem).

## Agents' access

**Agents** is where you decide what agents may do. Its tabs:

| Tab | What it holds |
|---|---|
| **Agents** | Agents that run on their own and sign in with a key of their own, such as a CI job. The CLI, the config file and the API call one a *service principal* |
| **Providers** | Model providers: the models Salsa starts agents on ([below](#model-providers)) |
| **Apps** | The apps (MCP clients) people have connected (Claude Code, claude.ai and others) |
| **Tokens** | Connector tokens: every person's tokens for MCP connectors that send a fixed token |
| **Policy** | The rules for each agent action on a target: allow, deny, or hold for a person |
| **Settings** | The mail server, and what the server started with |

An agent a person directs (in the app, or through an MCP client they connected) acts for that
person, and may use only the targets their roles give them. An agent with a key of its own (a
service principal) acts for no one and has roles of its own.

### Stop an agent

Every kind of agent has **Kill**, which closes its sessions, stops its jobs and refuses its calls
at once, with an optional reason that its refusals and the audit log repeat. While any
kill is in force, **Agents killed now**, on the **Agents** tab, lists them all, of every kind,
with **Lift the kill**. People can kill their own agents too, on **Your agents**.

### Agents with a key of their own

This is for an agent that runs without a person, not the way to give an agent a task yourself:
for that, people need a provider ([below](#model-providers)), and until one exists the **Agents**
tab says so, with **Set up a provider**.

**Add an agent** takes a name and roles (and, under **More options**, the path of a CA file,
when the server's certificate isn't from a public CA). Your browser makes its key, and Salsa
keeps only the public half: save the key and the agent file it offers, into one directory on
the agent's machine, and `chmod 600` the key (each command it shows has **Copy** beside it).
The agent then runs
`salsa exec --agent-file FILE TARGET -- COMMAND`, or an MCP client starts
`salsa mcp --agent-file FILE`
([Connecting another MCP client](agents.md#connecting-another-mcp-client)).

Each row has **Kill**, and in its **⋯** menu:

- **What it needs** takes a target and lists, in the order to do it, what the agent still lacks
  before it can work there, with a button to each fix. `salsa principal check` says the same on
  the server.
- **Change roles**, which counts from its next call.
- **Remove**, after which its key and agent file stop working for good.

### Policy

The policy is written in [Cedar](https://www.cedarpolicy.com/). It decides each agent action on a
target: allow it, deny it, or hold it. **Check** reads your text and reports its problems, and
**Save as the next version** puts it in force at once, from every agent's next action. Under
the field, **How a policy holds an action** lists the annotations below, **An example** is a
policy to start from, and the schema, **What a decision knows**, lists the actions and what a
rule can test (the target's name, tags and folder, the command, a desktop window's title).

Until you save one, the built-in policy is in force. It allows what an agent's roles allow, and
holds for the confirmation of the person the agent acts for:

- on a target tagged `prod`: running a command, typing into a job, sudo, writing a file, and
  using a desktop's pointer or keyboard (seeing the desktop isn't held);
- on any target: sending a message to a person, and typing a secret from the vault into a
  desktop.

A `permit` holds what it allows when it carries one of these annotations:

| Annotation | What happens to the action |
|---|---|
| `@hold("confirm")` | Waits for the person the agent acts for to confirm it |
| `@hold("approver")` | Waits for an approver who isn't that person ([Approvers](#approvers)) |
| `@hold("grace")` | Waits a few seconds (`@grace("5s")`, at most 30 s) for a watching person to stop it, then runs |
| `@require_observer` | Is allowed only while a person watches the session |

People answer what is held for them in their **Inbox**, beside the session, or in a chat they
linked ([the user's guide](user.md#answering-a-confirmation)).

On a desktop connection's page, **Field templates** lists the fields an agent may type a vault
secret into without asking again. One is added when a person confirms such typing and chooses
**Remember this field**; **Remove** takes it away.

### Approvers

A policy can put a second person behind a risky act. With `@hold("approver")` on its permit, an
action waits for an approver who isn't the person the agent acts for:

```cedar
@id("second-person")
@hold("approver")
permit (principal, action == Salsa::Action::"shell.run", resource)
when { resource.tags.contains("db") };
```

- Such an action waits in every approver's **Inbox**, which says whose agent asks ("For an
  approver: alice@example.test's agent asks"), with **Confirm** and **Decline**. Each approver
  is told of it as of their own: a browser notification, a linked chat, else an email.
- The first decision counts. The audit log's `approval.decided` names who made it, and so do the
  run's steps.
- The person whose agent asks sees it in their own Inbox as waiting for an approver, without the
  buttons, and can't decide it anywhere else.
- When both a `confirm` and an `approver` hold match, the approver's wins.
- A service principal acts for no one, so every action the policy holds of its waits for an
  approver. A grace hold of its waits out its grace in the approvers' Inbox, where they may stop
  it.

Approvers are the people who hold a role in `[admin] approver_roles`, and the admins
([Kinds of admin](#kinds-of-admin)). With `salsa serve --dev`, which has no other person, an
action held for an approver is refused (`policy_denied`).

### Sign-in pages

An agent Salsa starts is told what to do where something asks it to sign in: it presses a button that
takes no secret by itself ("Continue as alice"), and asks its person for anything else. It uses a
password only when they gave it to it for that sign-in, in their own words, and never one it came
across or one the browser has filled in. On an SSH host Salsa holds it to that: a program's prompt for
a password, a passphrase or a code takes no text from the agent that its person didn't say. On a
desktop Salsa sees a picture, so there it is the policy that can hold it, by the page's title:

```cedar
// On a sign-in page an agent types nothing, and a press waits for its person.
@id("sign-in-type")
forbid (principal, action == Salsa::Action::"keyboard", resource)
when { context.window like "*Sign in*" || context.window like "*Log in*" };

@id("sign-in-press")
@hold("confirm")
permit (principal, action == Salsa::Action::"pointer", resource)
when { context.window like "*Sign in*" || context.window like "*Log in*" };
```

Put in the titles your own systems show. It works where Salsa can read the window's title
([`[x_displays]`](operator.md#agents)); elsewhere the title is `""`. An act that starts on another page
and lands on this one stops there. The person isn't held by it: they take over and sign in.

### People's MCP clients and tokens

- **Apps** lists the apps (MCP clients) people have connected. Each person allows an app for
  themselves, and it then acts for them. **Pre-register an app** adds one that can't publish a
  metadata document of its own. **People's agents**, below, lists each person's agent of each
  client, with **Kill**. **Remove** removes a client and every person's consent to it.
- **Connector tokens** lists every person's tokens, with **Kill** and **Revoke**. A person makes
  one on **Your agents**.

Connecting a client is in [Directing agents](agents.md).

### Settings

**Settings** starts with the **Mail server**: the SMTP host, its security, an optional user and
password, and the **From** address, with **Send a test mail**. With one set, a person whose
browser shows no notifications gets their runs' news by email. A `[smtp]` table in the server's
config wins over what is set here.

Below it, read-only and without secrets, is **What this server started with** from its config
file and flags: each agent's limits and the frame budget, and the rest under **Everything else**.
Change those in the config file, and restart.

## Model providers

A provider is a model Salsa starts agents on: a person types a task, and an agent on a provider
their roles may use does it ([the user's guide](user.md#directing-an-agent)). A new server has
none, and until it has one nobody can give an agent a task in Salsa. Agents that people connect
themselves, such as Claude Code, don't need one.

Under **Agents**, **Providers**, press **Set up a provider**:

![Set up a provider: the API Anthropic and its key, the name claude, the model claude-opus-5-5, the base URL, the role ops, the tokens per run and no CA certificates](images/admin-provider.png)

Choose the **API**, paste its **key**, and press **Set up**. The rest is filled in, under **More
options**, and you may change it:

| Field | What to give |
|---|---|
| **API** | Anthropic (the Messages API), OpenAI (the Responses API) or Gemini (the Interactions API). Choosing one fills in a name, a model and the base URL |
| **API key** | Goes to the server's vault and is never shown again |
| **Name** | Lowercase letters, digits and hyphens, such as `claude` |
| **Model** | Such as `claude-opus-5-5`, `gpt-6.2-sol` or `gemini-3.8-flash` |
| **Base URL** | The vendor's API (`https://api.anthropic.com`, `https://api.openai.com/v1`, `https://generativelanguage.googleapis.com`), or a gateway or compatible endpoint: `https://`, or `http://` on this machine |
| **Roles** | The roles whose people may use it, yours at first. With none, nobody can: the list says **No one yet** under **Who can use it** until you add one |
| **Tokens per run** | A run ends when it has used this many (at least 1000). Cached tokens count as any other |
| **CA certificates** (optional) | For a gateway on a private CA: its certificate in PEM, trusted for this provider alone |

Once it is set up or changed, Salsa asks the provider for a short answer and says whether it
came, or why not: a wrong key, a model it doesn't have, an account with no credit, an address or
a certificate that fails. When a new provider answers, **Give an agent a task** leads back to
home. **Test**, in the row's **⋯** menu, asks again.

**Change** edits a provider. Leave the key empty to keep it; a new base URL or CA needs the key
again, so that a kept key never goes to a new address. **Remove** removes it and its key, and
runs on it end at their next request to it.

**Speech to text**, under the list once there is a provider, lets people say a task or a
message aloud and send what was written down. Choose the provider that transcribes (an OpenAI or Gemini one) and its model.
Salsa keeps no recording of what was said.

## Nodes and Operations

Two pages are about the server itself, and belong with [Running Salsa](operator.md):

- **Nodes** lists each `salsa serve` of this instance, with its state (a dot and a word:
  **Serving**, **Draining**, **Drained**, **Gone**), what it has open and its version.
  **Drain** a node before you stop it: it takes nothing new, and what it holds goes on
  ([Draining a node](operator-cluster.md#draining-a-node)).
- **Operations** says what needs you, or **All good**: agent calls waiting for a confirmation, an
  HTTPS certificate near its end, a disk filling with recordings, a node that can't read its
  store. Each part has its health beside its heading
  ([What needs you](operator-upkeep.md#what-needs-you-the-operations-page)).

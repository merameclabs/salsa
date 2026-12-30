# Administering Salsa

This guide is for the administrator of a Salsa server, working in the web application at `/app/`
on that server. It goes from the server's first start to a person with a role who opens a
connection, then covers what an admin does after that: connections, people, moving from
Guacamole, live sessions and the audit log, agents' access, and LLM providers. Installing Salsa
(its container image, `merameclabs/salsa`, or the release binary as a service), the config file
and TLS are in [Running Salsa](operator.md). What your users see is [the user's guide](user.md).

The pictures come from a walk through the app on a test server: its first admin, `root@example.test`,
adds a terminal `web-1` and a desktop `desk-1` for the role `ops`, sets up an LLM provider for
`ops`, and gives `ops` to `alice@example.test`.

## First run

Start the server on an empty state directory, with your config file if you have one: its
container on a new volume ([Salsa in a container](operator.md#salsa-in-a-container)), or the
release binary as

```sh
salsa serve --listen 0.0.0.0:8443 --public-url https://salsa.example.com:8443 \
  --state-dir /var/lib/salsa --config /etc/salsa/salsa.toml
```

While nobody is an admin, it writes the **first-run link** to its log (stderr; `docker logs salsa`
in the container) as it starts:

```text
salsa serve: first run: open https://salsa.example.com:8443/app/setup#code=K7QM-3XPA-9VHT-2DWR-6NBE to make the first admin
```

Open the link in your browser. Its page, **Set up Salsa**, has the code filled in from the link,
and its steps show where you are: **Your admin passkey** now, then **Set up this server**.
Type your email and your name, and press **Make the admin with a passkey**:

![Set up Salsa: its steps, Your admin passkey then Set up this server; the first-run code, the email and the name, and Make the admin with a passkey](images/admin-first-run.png)

Your browser makes a passkey, and you are signed in as the server's first admin: a local account
that signs in with that passkey (add a second one in Preferences, on another device, so that
losing this one doesn't lock you out). The code is new at each start and is never stored or
logged; once first run is done, the link no longer works. If you would rather set the server up
from its shell, `salsa user grant you@example.com admin --state-dir /var/lib/salsa` makes an admin
and closes first run (`docker exec salsa salsa user grant you@example.com admin` in the
container).

Home now shows **Set up this server**, the three things to do, each done or with its link,
and how many are done:

![Home with Set up this server, 0 of 3 done: Add a connection, Set up an LLM provider, and Give people roles](images/admin-checklist.png)

1. **Add a connection** ([below](#connections)).
2. **Set up an LLM provider** ([below](#llm-providers)). With these two, you can give an agent a task
   from home.
3. **Give people roles** ([below](#people-and-roles)). On a server that is yours alone, there is
   nobody to give them to: **Hide this list** hides it.

People sign in with their usual account once Salsa has an **identity provider**: put `[oidc]` in the
config file and restart with `--config` ([Running Salsa](operator.md#first-run) has the table).
Without one, people sign in with passkeys, and each needs an invitation from you.

## Connections

A **connection** is a machine people and agents open, and how Salsa reaches it: an SSH server (a
terminal), or a VNC or RDP desktop. People see it as a **target**, on Targets.
**Connections** in the navigation (at the side of the page, under **Administration**) lists them, with their kind, address, how
the host is trusted, roles and source. **Add a connection**, at the top, opens the form, in three
parts: what it reaches, how Salsa signs in, and its policy.

![New connection: web-1, an SSH connection on 127.0.0.1, its user, its host key pin, and the role ops](images/admin-new-target.png)

- **Name**: 1 to 63 lowercase letters, digits and dashes. People see it; **Rename** changes it (below).
- **Kind**: SSH, VNC or RDP. The form shows what that kind needs.
- **Address**: the host and port over TCP (the port starts as the kind's usual one), or a `wss://` URL for a host behind a WebSocket. A VNC
  desktop Salsa can't reach (behind NAT, no inbound port) connects over **Salsa client**, and so
  does that computer's terminal: see below.
- **User**: the account Salsa logs in as.
- **Credentials.** An SSH connection logs in with a short-lived certificate from Salsa's own CA, so
  no password or key is stored: the SSH server must trust that CA once. Under **User**, the form
  shows what its host needs, each with **Copy**: the CA's public key (what `salsa ca show`
  prints) for `/etc/ssh/salsa_user_ca.pub`, this connection's principal (`NAME/USER`) for the
  account's file in `/etc/ssh/principals/`, and the two `sshd_config` lines that name them (see
  [Terminals: SSH targets](operator.md#terminals-ssh-targets)). A VNC or
  RDP password is a secret in Salsa's vault: **New secret** beside **Password secret** writes it,
  bound to this connection, and nobody sees it again.
- **Host trust**: an SSH host's key pin (`SHA256:…`, as `ssh-keygen -lf` prints it) or its host
  CA; an RDP host's certificate pin. Nothing is trusted on first use, so a wrong pin refuses the
  connection. **Fetch the certificate from the host** shows the one an RDP host presents: compare its SHA-256 with
  the host's own before you pin it. On Windows, PowerShell run as an administrator prints that:
  `(Get-ChildItem 'Cert:\LocalMachine\Remote Desktop').GetCertHashString('SHA256').ToLower()`.
- **Protocol**, for RDP: Kerberos for a computer in a domain, with its realm and KDC; NTLM for a
  Windows computer that is in none (a PC at home, a server in a workgroup, a cloud VM).
- **Roles**: who may open it ([People and roles](#people-and-roles)). A new connection starts with
  yours. With no role, only admins
  see it here, and nobody at home.
- **Tags**, such as `prod`: the agent policy reads them. By default an agent's actions on a
  `prod` connection wait for its person's confirmation.
- **Clipboard**, for a desktop: both directions, one, or off, and the largest transfer.
- **Sound**, for RDP: on, or off for a desktop whose sound nobody should hear (a kiosk, a shared
  lab machine, a server). Off, Salsa doesn't take the host's sound at all, so whoever opens it
  hears nothing, whatever their own Mute says. From the CLI, `salsa target add … --audio off`.
- **File transfers**, for SSH: what people may move from a terminal's Session menu (and an
  embedding page from its terminal): upload and download, one of them, or off. Each transfer, and each one refused, is in the audit log as
  `file.transferred` ("Moved a file in a session"). From the CLI, `salsa target add … --files off`.

**Save**. The list says "Saved web-1". In the walk, a second connection `desk-1` is a VNC desktop
with the role `ops` and the tag `prod`.

From the list, **Duplicate** copies a connection into a new form (its secret isn't bound to the copy
until you **Replace value**), and the row's **⋯** menu has **Edit**, **Duplicate** and **Delete**,
which removes it: sessions open on it end within seconds (theirs read "An admin took away your
access to this target"), and no new one opens. **Rename**, on a connection's page, gives it a new name: its
secrets, roles and folder go with it, a policy that names it names it by the new name (a new
version, `policy.set`), and its recordings and audit entries are found by either name (Recordings'
**Target**, the audit log's **Subject**). Sessions open on it end, as a deletion's do. An SSH
host must accept the new principal, `NEW/USER`, before the next session; a Salsa client's
connection can't be renamed. The audit log says `target.renamed` ("Renamed a connection"). **Host trust** says
**Not verified** for a VNC desktop over TCP, whose protocol can't prove the host. Edits apply to the next session opened. Connections from the config file show "Config file"
as their source and can't be changed here; those added with `salsa target add` can.

A computer whose ports Salsa can't reach runs the **Salsa client**, which connects out to Salsa:
add a VNC connection and set **Connect over** to **Salsa client**. Saving it opens its editor at
**Its computer**, where **Make an enrolment code** shows a one-time code (good for an hour), the
client's download, and the command to run on that computer, with Salsa's address, the code and
the pin of Salsa's certificate. The computer must reach that address: a
Salsa on `http://localhost`, as the quick start leaves it, answers its own machine alone, so
it says so in the code's place until you [open it to your other
computers](operator.md#from-the-quick-start-to-your-other-computers). A
Linux computer needs a VNC server on its own loopback address; a Windows one needs nothing more. Once it runs, the editor says the computer enrolled and its client is connected, and the list's pill
says **Client connected** (**Not enrolled** before, **Client offline** while it isn't running).
The pill follows the client while the list is open: it changes within a few seconds of the client
stopping or starting, with no reload. A connection changed elsewhere meanwhile (another tab,
another admin, the CLI) shows its new settings, and one deleted elsewhere stays in its place and
says **Deleted** until the list loads again.
Deleting such a connection ends its open sessions, and the client stops.

The same client carries that computer's terminal, with no second code: add an SSH connection,
set **Connect over** to **Salsa client**, and as its **Computer** give the name of the VNC
connection that enrolled it. Its sessions reach the computer's own SSH server through the client,
which must trust Salsa's CA as any SSH server does; pin its host key as
`ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub` prints it on that computer (there is no
**Fetch** here). The list shows its address as **Salsa client of** that connection. Deleting the
VNC connection ends the terminal's sessions too.

### A Windows computer

There are two ways in. **RDP**, when Salsa reaches the computer's port 3389, gives an account a
desktop of its own. The **Salsa client** (above) needs no inbound port and shows the desktop that
is on the computer's own screen, which you and an agent then share with whoever sits there. Windows
Home takes no RDP, so use the client there.

For RDP:

1. On the computer, turn on **Settings**, **System**, **Remote Desktop**. The account needs a
   password, and is an administrator or in the group **Remote Desktop Users**.
2. In Salsa, add an RDP connection with the computer's address. For a computer in no domain choose
   **NTLM** as its protocol; Kerberos, the default, is for a domain's.
3. Fetch its certificate, compare it (above), and pin it. Windows makes itself a new one every six
   months: sessions are then refused until you compare and pin that one.
4. Give the account's user name and, with **New secret**, its password.

What to expect of Windows:

- **One desktop for each account.** Signing in over RDP takes the desktop from wherever the account
  was signed in before, its own screen included. Give an agent an account of its own when it
  shouldn't take its person's desktop, and one for each agent that works at the same time.
- **The first sign-in is slow.** Windows makes the account's profile, which may show a wait or a
  black screen for a minute.
- **"Do you want to allow this app to make changes?"** (User Account Control) shows in the session,
  and an agent asks you before it answers. Windows closes the prompt after two minutes: if it has
  gone when you come, hand back and tell the agent to open it again, or that it may press **Yes**
  itself. Through the Salsa client it shows only where the client was enrolled with `--service`
  ([As a Windows service](operator.md#a-computer-with-no-inbound-port-the-salsa-client)); without
  it, the picture says that the prompt must be answered at the computer, and Windows ignores the
  client's keys and clicks while a program run as an administrator is in front.
- **Another keyboard layout.** What an agent types is right whatever the layout. The keys and
  shortcuts it presses are those they name, `Ctrl+Z` on a German layout too, when the account's
  desktop was signed in through Salsa: Windows keeps the layout of the connection that signed it
  in, and Salsa remembers it. Windows doesn't tell Salsa the layout of a desktop signed in by
  another program or at the computer. An agent's keys are then placed as on a US keyboard, where
  `Ctrl+Z` and `Ctrl+Y` trade places on a German layout: signing the account out once, and in
  again through Salsa, puts it right. Through the Salsa client a shortcut is always the letter it
  names.

### A Linux desktop

What to add depends on the desktop. The way in must be turned on at the computer first:

- **GNOME** (Ubuntu's and Fedora's own): **Settings**, **System**, **Remote Desktop** turns on GNOME
  Remote Desktop, and shows the user name and password it takes, which are its own and not the
  account's. In Salsa add an **RDP** connection with **NTLM**, fetch its certificate and pin it, and
  give that user name and password. (Tried with GNOME Remote Desktop 46, set up from its command
  line.) x11vnc shows nothing of a Wayland session, which is what GNOME runs.
- **A desktop on X11** (XFCE, MATE, Cinnamon): install `x11vnc`, choose a password with `x11vnc
  -storepasswd ~/.vncpw`, and in that desktop run
  `x11vnc -display :0 -rfbauth ~/.vncpw -forever -shared -add_keysyms`. In Salsa add a **VNC**
  connection with the computer's address, and that password with **New secret**; **User** stays
  empty. x11vnc sends the screen and keys unencrypted, so do this only on a network you trust.
- **Elsewhere, or with no inbound port:** the same x11vnc with `-localhost` in place of `-rfbauth
  ~/.vncpw`, and the Salsa client beside it (above), which carries it encrypted.

An agent works in the desktop that is on the screen, with whoever sits there.

### Enrolment keys: many computers at once

For a fleet, one **enrolment key** enrols every computer with the same command, by hand or from a
deployment tool, with no connection added or code made for each. **Enrolment keys**, beside **New
folder** in Connections, lists the keys: each one's folder, what its computers offer, how many it
has enrolled of its most, whether it still enrols (**Until** its end, **Revoked**, **Ended** or
**Full**), and who made it. **Make a key** asks for:

- **Folder**: where its computers go (made if it isn't there). That folder's roles may use them.
- **Each computer offers**: its desktop, its shell, or both, from one enrolment. With a shell,
  the **Shell user** Salsa logs in as to each computer's SSH server, which trusts Salsa's user CA.
- **When a computer enrols**: it joins the folder at once, or it waits for an admin to admit it.
- **Most computers**, **Most a minute** and how long it **Lasts** (an hour to a year).

The key is shown once, with the client's downloads and the command to run on each computer, on
Linux and (when Salsa offers the Windows build) on Windows: copy it then, as Salsa keeps only its
hash. Each computer becomes a connection named from its host name (its shell's is `NAME-shell`).
**Revoke** stops the key enrolling more; the computers it enrolled stay.

A key that asks for admission enrols each computer as **Waiting for an admin** in the list: nobody
opens it, admin or not (a session opened on it says that it waits for an admin). Its row's **Admit** puts it (and its shell) in the key's folder, and its
**⋯** menu's **Refuse** removes its connections: its client is told so and stops. The operator's
guide, [Enrolling many computers](operator.md#enrolling-many-computers), has the same from the
command line (`salsa target key`, `salsa target waiting|admit|refuse`), each command's flags, and
what each of the client's exit codes means.

### The Salsa clients' builds

A computer's Salsa client says its version and build (the first 12 digits of its program's
SHA-256) as it links, and its row in Connections shows them under its pill. Above the list, Salsa
counts the fleet by build and says whether the clients update themselves; when one couldn't take a
new build (it didn't link with it, or its signature didn't hold), an alert says which build, which
computer and why: no computer is offered that build until updates are set again. Turning updates on
and off, signing a build and moving a rollout on are the operator's guide's
[Updating a fleet's clients](operator.md#updating-a-fleets-clients) (`salsa target updates`).

## People and roles

A **role** is a name, such as `ops`. A person who holds a role may open the connections that have it (their targets).
Roles are granted to an email, so whoever signs in with that verified email has them.

**Users** in the navigation lists everyone who has signed in, with their sign-in (identity provider,
or passkey only), roles, last sign-in and status. Search by name or email. A person appears here
after their first sign-in: ask them to sign in once, then open their line:

![User alice@example.test: her details, the roles ops, saved, and her account Active](images/admin-user.png)

Type the roles, separated by spaces, and press **Save**. They count from the person's next
request: when alice reloads, home lists `web-1` and `desk-1`, and she opens them
([the user's guide](user.md#opening-a-connection)). To grant a role to someone who hasn't signed
in yet, use the shell: `salsa user grant alice@example.test ops --state-dir /var/lib/salsa`.

**Account: Turned off** ends at once their sign-in, their roles, their agents' calls and every
session they or their agents have open, stops the jobs their agents started on the targets (as a
kill does, before Save answers: the audit log says `agent.stopped` for each agent), and refuses
any new sign-in until you turn it on again.
The form says so when you choose it, before **Save**, and after it says what ended. A target that
doesn't answer within 10 s is named there ("Couldn't reach lab-ssh to stop their agents' jobs
there"): a job on it runs on until you stop it on the target itself.
You can't turn off your own account (on your own page the form says so when you choose it) or
remove your own admin role; another admin can.

**Remove** deletes the account, for someone who has left. The dialog says what goes before you
confirm: they are signed out at once, what they and their agents have open ends and their
agents' jobs stop, as when you turn them off; their roles are taken away from their email, and their passkeys, connected apps
and connector tokens are deleted. Users then says they were removed, and names any target that
didn't answer: with their agents gone, nothing in Salsa can stop a job there, so stop it on the
target. The audit log and their
recordings stay. If they sign in again through the identity provider they are a new person, with
no roles, so stop them at the provider too (the dialog says so for an account that signs in
through it); to keep the account and its roles for later, turn it off instead. Your own page has no Remove: another admin removes you.

**Roles** lists each role with the kind of admin it makes, if any, and the people, agents and
connections that hold it: the first ten of each, and how many more. **Show more of N** under a
role's connections lists the rest of them. There are four kinds, which the config names
([the operator's guide](operator.md#people-and-roles)):

- **Admin** (`[admin] roles`, `["admin"]` when it says nothing: the first admin holds the first
  of them): everything on this page and the next, the recordings, the audit log and the live
  sessions, and watching another person's session.
- **Sysadmin** (`[admin] sysadmin_roles`, none unless the config lists them): connections,
  secrets, people, agents and the policy, as an admin has them, and no more of the recordings,
  the audit log, the live sessions or another's session than anyone has.
- **Auditor** (`[recording] auditor_role`, `auditor`): reads every recording, the audit log and
  the live sessions, and changes nothing.
- **Approver** (`[admin] approver_roles`, none unless the config lists them): confirms or declines
  the agents' actions the policy holds for an approver ([below](#approvers)), but never their own
  agents'. An admin is an approver too.

Only an admin gives or takes away a role of one of these kinds, or turns off or removes a person
(removes an agent) that holds one: a sysadmin who tries is told so where they try. So someone you make a sysadmin
can't make themselves an admin or an auditor, and what they change is in the audit log for an
auditor to read.

**Confirm it's you.** Saving someone's roles or account, removing them, granting a role to an email, inviting
someone, a secret, the agents' policy or an agent's roles needs your passkey, used in the last 10
minutes. Having signed in with it counts; otherwise Salsa asks: **Use your passkey**, and the change is made. If you sign
in through the identity provider and have no passkey, it sends you to **Preferences** to add one,
then you make the change again ([the operator's guide](operator.md#people-and-roles) says how to
turn this off).

## Moving from Guacamole

`salsa import guacamole` brings an Apache Guacamole's connections, users and groups into Salsa, on
the server's machine, from a dump of Guacamole's database (1.x, PostgreSQL or MySQL) or from its
`user-mapping.xml`:

```
pg_dump guacamole_db > guacamole.sql        # or: mysqldump guacamole_db > guacamole.sql
salsa import guacamole guacamole.sql --dry-run --state-dir /var/lib/salsa
salsa import guacamole guacamole.sql --state-dir /var/lib/salsa
```

With Guacamole's Docker images, dump from its database's container (`docker compose exec postgres
pg_dump -U guacamole_user guacamole_db > guacamole.sql`). `--dry-run` writes nothing and prints
what the import would do; the run prints what it did. What becomes of each thing:

- **A connection** (SSH, VNC or RDP) becomes a connection named after it (`Web 1` becomes
  `web-1`), with its host, port and account, and its password in the vault as
  `web-1-password`, bound to it alone. A secret of that name already in the vault is left as it
  is unless it is bound to that connection and holds Guacamole's password: when it is another
  connection's, or a password an earlier `web-1` had, the password goes to `web-1-password-2`,
  and the report says so. Its other parameters map where Salsa has them (SFTP's
  switches become **File transfers**, off where SFTP was, `disable-copy` and `disable-paste` the clipboard's
  direction, `disable-audio` an RDP connection's **Sound** off); the report names every one it leaves out or does its own way. An RDP connection
  logs in with NTLM, as Guacamole does, and one with no account in Guacamole asks the person who
  opens it for theirs. Telnet and Kubernetes connections are skipped.
- **A host's pin.** Salsa trusts a host only by its pin. An SSH connection's `host-key` and an RDP
  connection's SHA-256 `cert-fingerprints` give it; a connection with neither is skipped, and the
  report says so. Give its pin and run the import again: `--pin web-1=SHA256:…` (what
  `ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub` prints on the host) or, for RDP, the
  certificate's SHA-256 in hex (**Fetch** in a connection's form shows it). A second run adds
  what the first skipped, and keeps the connections and secrets that exist as they are.
- **A connection Salsa has already** (of the same name, made by hand, say) is kept as it is and
  needs no pin. The import gives a connection it didn't add no roles and no password, since it
  may be another host: the report says what it lacks. If it is the same host, give it those
  `guac-` roles and the **Password secret** the report names in its form, and run the import
  again, which puts Guacamole's password in that secret.
- **A group** becomes a role, `guac-` and its name (`Ops` is `guac-ops`), on its connections; a
  user's own connections get a role of theirs, `guac-user-` and their name. Nested groups count:
  a member of a member group gets both roles. A turned-off group or user gets nothing, nor does
  a user whose account expired (its `valid_until` before the day of the import).
- **A user** gets their roles granted to their email: Guacamole's email address, else a user name
  that is an email, else the user name at `--email-domain example.com`. One with none is
  reported, and you grant their roles with `salsa user grant`. Guacamole's passwords aren't
  imported: each person signs in with your identity provider, or with a passkey from an
  invitation (**Invite** in **Users**), and has the roles from their first sign-in.
- **A connection group** becomes a folder (`Floor 3/East` is `floor-3/east`), and each of its
  connections goes in it. A role that may see the group (READ on it) and use every connection
  in it and below it is granted on the folder, the topmost such, instead of on each connection:
  its people use what they could in Guacamole, and what you put in the folder later. A role
  that may use only some of them keeps them as their connections' own; READ on a group alone
  shows it in Guacamole and gives nothing here. A balancing group is a folder too, its
  connections each a connection of its own, and READ on it lets its people use them all. A
  folder of the same path that is there already keeps its grants and gets none: the report
  names the roles on it that reach what the import puts in it. Folders are at most 8 deep: a
  deeper group's connections go in its folder at that depth.
- **Not imported:** admin and auditor permissions (grant an `[admin] roles` role yourself),
  balancing itself, sharing profiles (a join link is always there) and concurrency limits. The
  report lists each.

SSH connections log in with Salsa's certificates: add `salsa ca show`'s key to each host's
`TrustedUserCAKeys`, and the principal `web-1/USER` to its `AuthorizedPrincipalsFile`
([Running Salsa](operator.md)); until then, a vaulted password is tried after the certificate.
`--json` prints the report as one object.

## Live sessions and the audit log

**Live sessions** shows every session running now as a card: a picture of its screen, kept up to
date, who, the target and its kind, since when, who is in control and who is watching. **Show as
Table** lists them in rows instead, for many sessions at once; your browser keeps the choice.
The newest 50 show first, and **Show more** adds 50 at a time, up to 200, with how many are live
above them. **Search** finds sessions by who, whose, the target or the server that holds them, and
**Show** keeps one kind: people's terminals or desktops, agents' sessions, or the agents' sessions
that need a person (a call held for a confirmation, or a request for a person). A search is at
most 128 bytes (fewer characters in some scripts): the field says so past that, and the list stays
as it was until it is shortened. A screen's
picture is kept up to date only while its card is on your screen.

![Live sessions: alice's terminal on web-1 as a card, with its screen, Watch and End](images/admin-live.png)

**Watch** joins a session as a viewer (everyone in it sees your name). **End** ends it after you
confirm, and its people are told an admin ended it. Both are audited.

Seeing someone else's screen takes your passkey, used in the last 10 minutes (signing in with it
counts; signing in through the identity provider doesn't). Until then each picture here reads
**Needs your passkey**, and the page has **Confirm it's you** above them; **Watch** asks the same
way, and so does playing a recording that isn't yours, in **Recordings**. Cancel, and the page
says what it needs, with the button to try again. What you confirmed stays open to your sign-in
for an hour (the pictures, that watch and its session's recording, that recording); ending a
session never asks, nor does joining one its owner shared with you. With no
passkey yet, the dialog sends you to **Preferences** to add one
([Running Salsa](operator.md), "Step-up", has the rule and how a server turns it off).

The **Audit log** has everything the server audited, newest first: first run (`setup`), people
turned off and on and invited (`user`, `invitation`), roles granted and taken away (`role`),
targets and secrets changed (`target`, `secret`), sessions opened and ended (`session`), recordings
played (`recording`), agents' decisions and confirmations (`policy`, `approval`), kills (`agent`),
sign-ins (`login`), passkeys added and removed (`passkey`), passkey confirmations (`step_up`), an
agent's refused key or token (`credential`), and more. A sign-in (`login.signed_in`) says how,
through the identity provider or with a passkey, and the address it came from; its end
(`login.ended`) says why: signed out, expired, replaced by a new sign-in in the same browser, or
the person turned off by an admin. Both have the sign-in's id (`ls-…`) as their **Subject**, so
searching for it finds the two. A sign-in that fails (`login.failed`) says how it was tried, from
where and why, as the address's entry; repeats are counted rather than written one by one: the
first failure from an address is written at once, and the others of the minute after it as one
more entry with how many tries it stands for (`tries`). Refused passkey confirmations and agents'
credentials are counted the same way. The address is the one Salsa's server sees: behind a proxy,
the proxy's.
Each entry says how long ago it happened (hover for the exact time), who did it by their email, and
what in a few words with its kind's icon (hover for the action's name, such as `session.ended`).
Find entries by **What** (an action such as `session.ended`, or a family such as `session`, the
word in brackets above), **Who** (an email or an id), **Subject** and dates;
**Export as JSON Lines** saves what it found. Admins see every recording in **Recordings** too
([the user's guide](user.md#recordings)). A person who holds the auditor role (`auditor` by
default, `[recording] auditor_role`) reads the live sessions, the audit log and every recording,
and changes nothing.

### Approvers

A policy holds an action for the confirmation of the person the agent acts for, or, with
`@hold("approver")` on its permit, for an approver who isn't that person: a second person behind a
risky act, such as anything run on the databases:

```cedar
@id("second-person")
@hold("approver")
permit (principal, action == Salsa::Action::"shell.run", resource)
when { resource.tags.contains("db") };
```

Such an action waits in every approver's **Inbox**, which says whose agent asks ("For an approver:
alice@example.test's agent asks"), with **Confirm** and **Decline**; each approver is told of it as
of their own (their browsers' notifications, their linked chats with the same two buttons, else an
email: [the user's guide](user.md)); the first decision counts, and the audit log's
`approval.decided` names who made it, as do the run's steps to the person whose agent asks. That
person sees it in
their own Inbox as waiting for an approver, without the buttons, and can't decide it any other way
either (their agent's client, their run's page, their chat). When both kinds of hold match, the
approver's wins. A service principal acts for no one, so every action the policy holds of its
waits for an approver; a grace hold of its (`@hold("grace")`) waits out its grace in their Inbox,
where they may stop it, and tells no one, since it runs unless stopped. With `salsa serve --dev`, which has no other person, an action held for an
approver is refused (`policy_denied`).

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

## Agents' access

**Agents** in the navigation is where an admin decides what agents may do. Its pages are tabs
under the page's title, whose main action is at its top right. A state shows as a pill: **Active**
or **Killed**, and a provider's key **Set** or **Not set**. Its pages:

- **Service principals**: agents that run on their own and sign in with a key, such as a CI job.
  **Add a service principal**: its name and roles. Your browser makes its key; save the key and
  the agent file it offers, which Salsa doesn't keep, and `chmod 600` the key. The agent then runs
  `salsa exec --agent-file FILE TARGET -- COMMAND`, or an MCP client starts `salsa mcp --agent-file
  FILE` ([Connecting another MCP client](agents.md#connecting-another-mcp-client)). **Kill** stops it at once (with an optional
  reason), and the row's **⋯** menu has **What it needs**, **Change roles**, for what it may use, and
  **Remove**, which ends it for good. **What it needs** takes a target and says, a line each and in
  the order to do it, what is there and what is still missing before the agent can work on it, with a
  button to each mend: `salsa principal check` says the same on the server. **Agents killed now**, below, lists every kill in force, of every kind, with
  **Lift the kill**.
- **Policy**: the Cedar policy that decides each agent action on a target: allow it, deny it, or
  hold it for its person's confirmation, or for an approver's ([Approvers](#approvers)). The
  built-in policy holds everything on targets tagged `prod`. **Check** reads your text, and **Save
  as the next version** puts it in force. A service principal acts for no one, so what the policy
  holds of its waits for an approver. The schema below the field says what a decision knows.
- **Hosted clients**: the MCP clients people connect (Claude Code, claude.ai and others), each
  allowed by a person for themselves. **Pre-register a client** for one that has no metadata
  document. **People's agents** lists each person's agent of each client, with **Kill**; **Remove**
  removes a client and every person's consent to it.
- **Connector tokens**: every person's tokens for a connector that sends a fixed token, with
  **Kill** and **Revoke**. **New connector token** makes one of your own, on **Your agents**.
- **LLM providers** (below).
- **Settings**: what the server started with, from its config file and flags, without secrets:
  each agent's limits, the frame budget, and the rest. Change them in the config file, and
  restart.

## LLM providers

A provider is a model Salsa starts agents on: a person types a task beside a session, and an
agent on a provider their roles may use does it ([the user's guide](user.md#directing-an-agent)).
Under **Agents**, **LLM providers**, press **Set up a provider**. A new server has none, and until it
has one no person can give an agent a task in Salsa: **Agents** says so at its top, with **Set up a
provider**, and home's **Add a provider** opens the same dialog.

![Set up a provider: the API Anthropic and its key, the name claude, the model claude-opus-5-5, the base URL, the role ops, the tokens per run and no CA certificates](images/admin-provider.png)

Choose the **API**, paste its **key**, and press **Set up**: the rest is filled in.

- **API**: Anthropic (the Messages API), OpenAI (the Responses API) or Gemini (Google's
  Interactions API). Choosing one puts in a name, its model and its base URL, unless you changed them.
- **API key**: it goes to the server's vault and is never shown again. Changing the base URL
  needs the key again, so that a kept key never goes to a new address.
- **Name**, such as `claude`.
- **Model**, such as `claude-opus-5-5`, `gpt-6.2-sol` on OpenAI or `gemini-3.8-flash` on Gemini.
- **Base URL**: the vendor's API (`https://api.anthropic.com`, OpenAI's
  `https://api.openai.com/v1` or Gemini's `https://generativelanguage.googleapis.com`), or a
  gateway or compatible endpoint (`https://`, or `http://` on this machine).
- **Roles**: the roles whose people may use it, yours at first. With none, nobody can.
- **Tokens per run**: a run ends when it has used this many. Runs cache their prompt, so each
  turn reads the turns before it at a fraction of their price (Salsa asks Anthropic for it; OpenAI
  and Gemini cache on their own), and this budget counts a cached token as any other.
- **CA certificates** (optional): for a gateway on a private CA, its certificate in PEM, which
  Salsa trusts for this provider alone.

Once it is set up or changed, Salsa asks the provider for a short answer and says whether it came, or
why not: a wrong key, a model it doesn't have, an account with no credit, an address or a certificate
that fails. **Test**, in the row's **⋯** menu, asks again.

**Change** edits a provider (leave the key empty to keep it), and **Remove** removes it
and its key; runs on it end at their next request to it.

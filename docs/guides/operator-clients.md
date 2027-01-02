# The Salsa client

For the operator with computers that Salsa can't dial: behind NAT, on someone's desk, or with
every inbound port closed. Such a computer runs the Salsa client, `salsa-client`, which dials out
to Salsa over HTTPS and offers the computer's desktop, and its shell, through that link. People
and agents then open it as any other connection, under the same roles, policy and recording.

This page enrols one computer, then a fleet with one key, and keeps the fleet's clients up to
date. [Administering Salsa](admin.md#a-windows-computer) walks an admin through the same in the
app.

## What the computer needs

| Computer | Desktop | Shell |
|---|---|---|
| Linux | A VNC server listening on its loopback address, such as `x11vnc -localhost -display :0 -forever -shared`. The client reaches `127.0.0.1:5900` unless `--vnc HOST:PORT` says otherwise. | The computer's own sshd. The client reaches `127.0.0.1:22` unless `--ssh HOST:PORT` says otherwise; `--ssh off` offers none. |
| Windows 10, Server 2016 and newer | Nothing: the client offers the computer's own screen (the primary monitor), keyboard and mouse itself (`--vnc builtin`, its default there), with nothing listening on a port. | Windows' OpenSSH server, if the computer runs it. |

The Linux build runs on any Linux with glibc 2.34 or newer (Ubuntu 22.04, Debian 12, RHEL 9 and
Amazon Linux 2023 on), on x86_64 and aarch64. The Windows build is for x86_64, and needs nothing
installed.

**Where the builds come from.** Salsa serves them at `/download/salsa-client-OS-ARCH`
(`salsa-client-linux-x86_64`, `salsa-client-linux-aarch64`, `salsa-client-windows-x86_64.exe`).
The container image and the release binary carry the Linux build of their own architecture and
the Windows one, so there is nothing to set up. To serve builds of your own, name their directory
in the config (`just client-downloads DIR`, from a checkout, puts this machine's builds there,
with their licence and notices):

```toml
[client]
downloads = "/opt/salsa/downloads"
```

## Enrolling one computer

In the app, an admin adds a connection under **Connections** with **VNC** and **Connect over:
Salsa client**. Saving it opens its editor at **Its computer**: **Make an enrolment code** shows
the code, the download links, and the command to run on the computer, with Salsa's URL, the code
and `--pin`, the SHA-256 of Salsa's certificate. The code works once, for an hour. Once the
computer runs the command, the Connections list's pill says **Client connected** (or **Not
enrolled**, or **Client offline**). The CLI does the same:

```sh
salsa target add desk --kind vnc --client --role ops --state-dir /var/lib/salsa
salsa target code desk --state-dir /var/lib/salsa   # the code, and the command to paste there
```

`salsa target code` prints the command whole (`./salsa-client enrol URL CODE --pin PIN`), with the
address and the pin of the certificate the server serves. Leave `--pin` out for a certificate that
the web's authorities sign. A server that only `http://localhost` reaches can enrol no other
computer: [give it a name first](operator.md#from-the-quick-start-to-your-other-computers).

### On Linux

```sh
curl -fLo salsa-client https://salsa.example.com/download/salsa-client-linux-x86_64
chmod +x salsa-client
./salsa-client enrol https://salsa.example.com CODE --pin SHA256 --service
```

(`curl` refuses a certificate the web's authorities don't know. With `salsa cert`'s, give it that
server's `ca.pem`: `--cacert ca.pem`. Or download the client in a browser and copy it over.)

**`--service` keeps the client running.** Without it, it ends with its terminal and doesn't come
back when the computer restarts. On a computer that is enrolled already, `./salsa-client run
--service` does the same, with no new code. It needs systemd, and copies itself to where it stays,
so the download can be deleted:

- **As yourself,** it is a service of yours, `salsa-client`, run from `~/.local/share/salsa-client/`.
  It stops when you log out and starts when you log in, unless your user lingers (`sudo loginctl
  enable-linger "$USER"`): then it runs from the computer's start. `systemctl --user status
  salsa-client` shows it, and `journalctl --user -u salsa-client` its log.
- **As root** (`sudo ./salsa-client enrol … --service`), it is a service of the computer's, run from
  `/usr/local/bin/` at each start, whoever is logged in; the same commands without `--user`.

It starts again when it fails. It stays down when the computer was removed in Salsa (the client
then takes its service away) and when another client took the enrolment's link. The VNC server it
reaches is yours to start with the computer.

The client keeps its enrolment in `~/.config/salsa-client/client.json` (0600); `salsa-client run`
connects with it again, and `salsa-client run --vnc HOST:PORT` (or `--ssh`) saves a server that
moved, with no new code.

### On Windows

As the account whose desktop Salsa is to reach, in PowerShell:

```powershell
curl.exe -fLo salsa-client-windows-x86_64.exe https://salsa.example.com/download/salsa-client-windows-x86_64.exe
.\salsa-client-windows-x86_64.exe enrol https://salsa.example.com CODE --pin SHA256
```

Or open the downloaded program: it asks for the command the app shows, to paste there.

`enrol` keeps a copy of the client in `%LOCALAPPDATA%\Salsa` and names it under
`HKCU\Software\Microsoft\Windows\CurrentVersion\Run` (**Salsa client**), so that it starts,
minimized, at each logon of that account, and offers that account's desktop. Its enrolment is in
`%APPDATA%\Salsa\client.json`. With nobody logged on it doesn't run.

**What a client enrolled this way can't show.** It runs in the account's session, so it can't see
or answer the screens Windows keeps from an account's programs: the lock screen, the sign-in
screen, and the prompt that asks to allow a change (User Account Control). The picture says so
over itself, and someone answers at the computer. While a session of it is open, the computer
doesn't lock for being idle. Where agents install programs or change the computer's settings, or
the computer must be unlocked through Salsa, enrol it [as a Windows
service](#as-a-windows-service).

**What Windows says of the download.** The client isn't signed with a publisher's certificate, so
Windows doesn't know it. `curl.exe`, as above, meets none of these; a browser's download does:

- **Edge** says it "isn't commonly downloaded" and keeps it only when told to: in Downloads, its
  **…** menu, **Keep**, then **Keep anyway**.
- **Windows** may show "Windows protected your PC" when it is opened: **More info**, then **Run
  anyway**.
- **Smart App Control**, on some Windows 11 computers, blocks programs it doesn't know however they
  came, and has no exception for one program. Use RDP there, or turn it off for the whole computer
  if you accept that.

Check that the file is the one your server gives before you allow it: `Get-FileHash
salsa-client-windows-x86_64.exe` in PowerShell prints its SHA-256, to compare with `sha256sum` of
the file on the server.

### As a Windows service

Add `--service` to the command and run it as an administrator (in a PowerShell opened with **Run
as administrator**), and the client runs as the Windows service **Salsa client** (`SalsaClient`)
instead, as LocalSystem, from each start of the computer:

```powershell
.\salsa-client-windows-x86_64.exe enrol https://salsa.example.com CODE --pin SHA256 --service
```

- **It serves whoever is at the computer's console,** and the screens Windows keeps from an
  account's programs: the sign-in screen before anyone has logged on, the lock screen, and a
  screen saver that locks.
- **Send Ctrl+Alt+Del** in the session's menu (or an agent's `key ctrl+alt+Delete`) reaches
  Windows as the real one, so a person or an agent unlocks a locked computer through Salsa. For
  that, the install sets the policy that lets services send it (`SoftwareSASGeneration`, keeping
  any value that allows it already).
- **The session follows the console.** Windows gives an account one desktop, so signing in at the
  console as someone who is at work over RDP takes it from them.
- **Where it lives:** the program in `%ProgramFiles%\Salsa`, where only administrators write; the
  enrolment in `%ProgramData%\Salsa\client.json`, which only the system and administrators may
  read, beside the service's log (`client.log`).

Run again with a new code, the command replaces the enrolment and the program; a refused code
leaves the service running as it was. To change what it offers and keep the enrolment, use `run
--service` ([its files](#its-files)).

### Its terminal

The same client also carries a shell, over the same link, from the computer's own sshd: add an
**SSH** connection with **Connect over: Salsa client** and, as its **Computer**, the name of the
connection that enrolled it. No second enrolment, and no inbound port.

```sh
salsa target add desk-sh --client-of desk --user alice --host-key SHA256:… --role ops \
  --state-dir /var/lib/salsa
```

Salsa logs in as to any SSH target, with certificates from its user CA for the principal
`NAME/USER`, so the computer's sshd trusts that CA as any target's does ([Terminals: SSH
targets](operator.md#terminals-ssh-targets)). The host key is trusted by its pin alone, which
`ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub` prints on the computer.

### Its files

The client also serves the computer's files to the sessions of its desktop, over the same link,
with nothing to install and nothing listening on a port: files go up and down in the session's
**Files** as on any other connection, under the connection's own file settings and the same audit.

- **Whose files:** those of the person signed in at the computer, with that person's rights and no
  more. The Windows service, and a client run as root on Linux, start a file server as that person,
  never as the system.
- **Nobody signed in, or the screen locked:** refused, and the session says which. Unlock the
  computer first. A file that is going up or down as the screen locks goes on to its end, and
  nothing new begins: no listing, and no next file of a folder. On Linux the screen is locked when
  the desktop tells systemd so (`LockedHint` in `loginctl show-session`), as GNOME and KDE do; a
  locker that doesn't tell it isn't seen. A client run as root also stops beginning anything once
  the person signs out, or another is at the screen.
  One that a person runs, and keeps running after they sign out, goes on serving their files: stop
  it, or run it as root.
- **Refused as locked though it isn't,** on Windows: lock the computer and unlock it once. The
  service missed the unlock; signing out, or restarting the service, sets it right too.
- **Where uploads go** unless another folder is picked: that person's Downloads, wherever it was
  moved to. On Windows the drives are the top folders, and a name Windows can't hold (`aux`, or one
  with a `:`) is refused, saying why.
- **A new enrolment offers them,** and says so as it enrols. To offer none, give `enrol` `--files
  off`, or `salsa-client run --files off` on an enrolled computer, which the client keeps.
- **A computer enrolled before this** offers none when its client is updated: nobody there agreed
  to it. `salsa-client run --files on`, on that computer, offers them from then on.
- **Where the client is a service,** change it with `salsa-client run --service --files off` (or
  `on`), run as who installed it: root for a service of the computer's on Linux, an administrator
  on Windows, where the service's own program is
  `& "$env:ProgramFiles\Salsa\salsa-client.exe" run --service --files off` in PowerShell. It
  restarts the service, which drops the client's link for a moment.
- **A client from before files** offers none, and the session says that it needs an update:
  [update the fleet's clients](#updating-a-fleets-clients).

### Removing a computer, or enrolling another

- **Removing the connection** ends its sessions and the client's link: the client deletes its
  enrolment (on Windows, its start at logon or its service too) and exits 3. So does saving the
  connection with an address in place of its client. Its terminal's sessions end too.
- **A computer that enrols with a new code takes the connection,** and shuts out the computer
  enrolled before. Making the code alone shuts out nothing.

## When Salsa's certificate is replaced

An enrolled client trusts Salsa by the certificate it was enrolled with, its `--pin`, and follows it
to the next one by itself:

- **Salsa's own certificate** (with no `[tls]`) and `salsa cert`'s are renewed while it serves, and
  your own is replaced by you. Either way the server tells each client over the link the client
  already trusts, and the client then trusts the new one alone.
- **A computer that was off** follows when it comes back, for 90 days after the change (or until 30
  days past the old certificate's end, if that is sooner). Salsa keeps the old certificate that
  long, in `tls/clients/`, and shows it to such a client alone.
- **A computer that was off for longer** isn't let in and sends nothing. Its log says `the server
  shows the certificate …, not the one this client trusts`. Make it a new code (its connection's
  **Enrol a computer again**) and run the command there; it stays the same connection.
- **Let's Encrypt's, or another public authority's,** is trusted as a browser does, and its renewals
  need nothing. A client enrolled before with a pin moves to one by itself. From a public
  authority's to one of your own, enrol again.
- **If the certificate's key leaked,** replace it, and enrol again with a new code each computer that
  was off since: until such a computer reaches Salsa again, whoever has the old key and controls its
  network can pose as Salsa to it.

Replace a certificate before it ends: a client trusts it for 30 days more, and no longer.

## Enrolling many computers

For a fleet, one **enrolment key** enrols every computer, with the same command on each, fit for a
script or a software-distribution tool: no connection is added and no code made for each. An admin
makes the key for a folder: each computer that enrols with it becomes a connection named from its
host name, in that folder, under the folder's grants.

```sh
salsa target key add floor-3 --offers both --shell-user ops --cap 500 --state-dir /var/lib/salsa
salsa target key list --state-dir /var/lib/salsa            # each key: folder, maker, enrolled
salsa target key revoke ek-… --state-dir /var/lib/salsa     # no computer enrols with it now
```

| Flag | Default | What the key says |
|---|---|---|
| `--offers` | `desktop` | What each computer offers: `desktop`, `shell` or `both`, from one enrolment. |
| `--shell-user` | | The account the shell logs in as: required with a shell. |
| `--cap` | 100 | How many computers it enrols, up to 100000. |
| `--per-minute` | 60 | How many a minute. |
| `--expires` | `7d` | When it ends: up to a year. |
| `--admit` | off | Whether each computer waits for an admin ([Admission](#admission)). |

The key is shown once, with the whole command for each computer, the server's address and pin in
it. In the app, Connections' **Enrolment keys** makes, lists and revokes keys ([the admin's
guide](admin.md#enrolment-keys-many-computers-at-once)).

**Names.** A computer's connection is its host name's first part, lowercased:
`PC-0417.corp.example` is `pc-0417`. A second computer of the same name gets `pc-0417-2`, and so
on. Its shell is `NAME-shell` (`pc-0417-shell`), an SSH connection through the computer's client.
A host name that can't name a connection (an `_` in it, say) is refused on the computer, before
anything is sent: `--name NAME` gives it another. (With `--offers shell`, only the shell's
connection goes in the folder.)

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
Without `--principals` it prints that line, for you to add.

**On Windows**, in PowerShell as the account whose desktop Salsa is to reach (`--ssh off` unless
the computer runs Windows' OpenSSH server). With `--ssh off` a key that offers both enrols the
computer's desktop alone, so one key serves a fleet of Linux and Windows computers:

```powershell
curl.exe -fLo salsa-client.exe https://salsa.example.com/download/salsa-client-windows-x86_64.exe
.\salsa-client.exe enrol https://salsa.example.com --key sek_… --pin SHA256 --ssh off --no-run
Start-Process -WindowStyle Minimized "$env:LOCALAPPDATA\Salsa\salsa-client.exe" run
```

`--no-run` exits once enrolled; without it, `enrol` connects and keeps running.

**Run again**, the same `enrol` on a computer that is enrolled with that server (a boot script, a
deployment tool's next run) sends nothing and never makes a second connection: it says which one
it is, and exits 0 (or, without `--no-run`, connects). With `--service` it also restarts the
service, which drops the client's link for a moment and ends the sessions open through it: leave
`--service` out of a command that runs again and again. To enrol a computer again (into another
key's folder, say), remove its enrolment file first: the `saved in` path `enrol` printed. A
computer removed from Salsa deletes that file itself, and enrols again at the next run.

**Exit codes**, so a script can tell each way it failed:

| Code | Meaning |
|---|---|
| 0 | Enrolled. |
| 1 | Another error (the server unreachable, say). |
| 2 | A usage error. |
| 3 | The computer was removed in Salsa. |
| 4 | Another client took this enrolment's link. |
| 10 | No such key. |
| 11 | The key was revoked. |
| 12 | The key ended. |
| 13 | The key is at its cap. |
| 14 | The key's rate: the client waits that out for up to `--wait` seconds (300 unless given) before it gives up. |
| 15 | A host name that can't name a connection. |
| 16 | No host key for a key that offers the shell, or `--ssh off` for a key that offers only the shell. |

**A leaked key** enrols at most its cap, and no more than its rate a minute; each server works on
at most 16 enrolments at once and answers the rest "try again", so a flood leaves it answering
everyone else. Revoke it: no computer enrols with it from then on, and those it enrolled stay.

### Admission

With `--admit`, each computer waits: it is enrolled and its client connects, but nobody may open
it, admin or not, until an admin admits it.

```sh
salsa target waiting --state-dir /var/lib/salsa        # the computers that wait
salsa target admit pc-0417 --state-dir /var/lib/salsa  # it, and its shell, go in the key's folder
salsa target refuse pc-0417 --state-dir /var/lib/salsa # its client deletes its enrolment and exits 3
```

In the app, a waiting computer's row has **Admit** and **Refuse**. The audit log has each
enrolment as `client.enrolled`, with the computer's host name, the key's id and its folder;
`client_key.made` and `client_key.revoked` for a key; and `client.admitted` or `client.refused`.

### How many a server holds

An idle client's link cost a server about 26 kB of memory in the scale test, and almost no CPU;
it is one open file. The server raises its own limit of open files to the most the system allows
it, so set `LimitNOFILE=` in its unit only to go past systemd's default. When a server restarts,
its computers come back over a few seconds: on a small machine 5,000 were all back within 5 s
([the scale report](../reports/scale.md) has the numbers).

## Updating a fleet's clients

A computer's Salsa client updates itself from its server once you turn updates on:

```sh
salsa target updates set on --state-dir /var/lib/salsa
salsa target updates show --state-dir /var/lib/salsa
```

With the container image and the release binary that is all: the client's builds come with Salsa,
which signs them itself, so each update of the server brings the fleet its clients. (In a
container, `docker exec salsa salsa target updates set on`.)

Each client learns over its link that the server offers another build, fetches it from the server,
checks that its SHA-256 is the one offered and that the server's key signed it, and, once no
session of its is open, runs it on trial: the new build links, and only then takes the old one's
place. Nobody visits a computer, and no open session is cut.

| Setting | What it does |
|---|---|
| `set off` | The default: offers nothing, and a client keeps the build it has. |
| `set on` | Offers each system's build to two computers first, and to the rest once one of them linked on it. |
| `set 10%` | Lets no more than a tenth of each system's computers take it; `set 30%` moves it on, then `set on` finishes. |

**A build that fails.** A client that can't take a build (its signature doesn't hold, or the new
build doesn't link within a minute) stays on, or goes back to, its own build, links again, and
tells the server, which offers that build to no client from then on: `show` says `halted: SHA256
(pc-0417 couldn't take it, …: why); set the updates again to lift it`, and the audit log has
`client.update_failed`. Put a good build in its place, then `set on` (or a share) again.

**What runs where.** `show` counts the fleet's computers by system, version and build (`--json`
for a script). A client replaces its own file, so it needs to be able to write its folder:
`/usr/local/bin` for a client run as root. The Windows service (`--service`) is offered no build:
replace it by hand.

**Builds of your own,** in `[client] downloads`, are signed by you, each before it is put there:

```sh
just client-downloads ~/salsa-builds                # or the folder the new builds are in
salsa target updates sign ~/salsa-builds/salsa-client-linux-x86_64 --state-dir /var/lib/salsa
cp ~/salsa-builds/salsa-client-linux-x86_64.sig /srv/salsa/downloads/
cp ~/salsa-builds/salsa-client-linux-x86_64 /srv/salsa/downloads/
```

`sign` writes `salsa-client-linux-x86_64.sig` beside the build, with the instance's client build
key (derived from its instance key, so every node of a cluster signs alike). Copy the `.sig` before
the build: a build the key didn't sign is refused by the clients offered it, and halted.

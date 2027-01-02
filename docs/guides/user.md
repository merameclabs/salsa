# Using Salsa

Salsa puts the computers you work on in your browser: a terminal on a Linux server, a desktop
on a Windows or Linux machine. It also lets an AI agent work on them for you, while you watch,
answer its questions and take over whenever you like.

This guide is for a person using the app. Someone else, your administrator, runs the server and
decides what you may open ([the administrator's guide](admin.md)).

| You want to | Go to |
| --- | --- |
| Get in | [Signing in](#signing-in) |
| Open a terminal or a desktop | [Opening a connection](#opening-a-connection) |
| Use its keys, clipboard and files, or share it | [Working in a session](#working-in-a-session) |
| See what happened in a session | [Recordings](#recordings) |
| Have an agent do a task, and stay in charge of it | [Directing an agent](#directing-an-agent) |
| Teach an agent a task you repeat | [Skills](#skills) |
| Change keys, sound and notifications | [Preferences](#preferences) |
| Connect an agent of your own, or stop one | [Your agents](#your-agents-apps-tokens-and-the-kill-switch) |

The app is at `/app/` on your server: if your administrator gave you `https://salsa.example.com`,
open it, and it takes you to `https://salsa.example.com/app/`. Every page is a link you can
bookmark or share, and a page you open while signed out comes back after you sign in.

Use a current Chrome, Edge or Firefox, or Safari 26 or later. What was tried in which browser is
in [the browser matrix](../reports/browser-matrix.md).

The pictures come from a walk through the app on a test server, whose administrator made `web-1`,
a Linux server with a terminal, and `desk-1`, a Linux desktop, and gave both to
`alice@example.test`.

## Signing in

![The sign-in page: Salsa's card, with Continue with single sign-on, and Use a passkey](images/user-sign-in.png)

- **Continue with single sign-on** takes you to your organisation's sign-in (the same
  account as your other work tools) and back.
- **Use a passkey** uses a passkey you added before ([below](#passkeys)): your device
  asks for your PIN, fingerprint or face, and you type no name or password. On a server with no
  identity provider, a passkey is the only way in.

If a sign-in fails, the page says why, with **Try again**. "An admin has turned off your account"
means what it says: nothing you do here works until your administrator turns it on again.

Your menu is at the foot of the navigation, under your email. It has **Preferences**, **Your
agents**, the theme (Light, Dark or System, kept in this browser), **Third-party notices** (the
licences of the open-source software Salsa is built from) and **Sign out**.

**Signing out, and a sign-in that runs out.** Your sign-in belongs to the browser, so signing out
in one tab signs out its other tabs too. A sign-in also runs out by itself, after 12 hours unless
your administrator set another time. Either way, the terminals and desktops open in that browser
pause, each saying "You’re signed out, so this session is paused". Sign in again, with the
session's **Sign in in a new tab** or in any other tab, and each goes on where it was. Sessions in
another browser, signed in on its own, are not affected.

A task you had typed and not started, and changes to a skill you had not saved, are there again
after a sign-in that ran out, when you sign in on the same page as the same person. The values
typed into a skill's inputs are not kept, since one may be a secret. For the same reason, don't
write a password into a task's own words.

### Passkeys

A passkey signs you in from this device without the identity provider. Add one in
**Preferences**, under **Passkeys**: press **Add a passkey**, and your browser or your phone makes
it. You must have signed in within the last 10 minutes; if not, the page asks you to sign in again
first.

![Preferences, Passkeys: the one just added, with Remove, and Add a passkey](images/user-passkeys.png)

The list says when each passkey was added and last used. **Remove** stops Salsa from accepting
it. A local account (one with no identity provider, such as the server's first administrator)
can't remove its last passkey: add another first.

Some things ask for your passkey again, with **Confirm it's you**: watching someone else's
session or playing their recording, if your role lets you.

## Opening a connection

Home (**Targets** in the navigation, or the Salsa logo) lists the targets your roles give you. A
target is a computer you may open: each shows its name, whether it is a terminal (SSH) or a
desktop (VNC or RDP), and its host. **Open**, or a click anywhere on its card, opens it.

![Home: What should an agent do?, and the targets web-1 (SSH) and desk-1 (VNC), each with its host, under the search field](images/user-home.png)

- **Search targets** finds one by name.
- **Folders**, when your administrator has sorted targets into them, are listed above the targets:
  click one to see what is in it, and the path above it to go back up. A search looks inside the
  folders too.
- **Recent** shows the targets you opened last, newest first (up to six), once you have opened
  some and have more than six targets. The server keeps them, so they are there in another browser too. While Recent shows, the
  full list below it is headed **All targets**. Preferences can hide Recent.
- **Give a task**, on each target, puts it in the task box at the top of the page
  ([Directing an agent](#directing-an-agent)).

"You have no targets yet" means no role of yours has a target: ask an admin.

A terminal opens with the server's shell, a desktop with its screen. Click into it and type as you
would on that machine. If the target asks something as it signs you in (a password, a one-time
code), a dialog headed "*target* asks:" takes your answer.

[![The Targets page; a click on back-office-rdp opens its desktop in a tab. A notes window is dragged off a dispatch board, a note is typed into it, and the board's shipment list is scrolled down and back while its chart keeps moving.](https://github.com/merameclabs/salsa/raw/docs-media/desktop.webp)](https://github.com/merameclabs/salsa/raw/docs-media/desktop.webm)

An RDP desktop (a Linux host's) opened from Targets: a window dragged, a line typed and a list
scrolled, while the page on it keeps updating. Real time.

### Search, from anywhere

**Ctrl+K** (**Cmd+K** on a Mac), or **Search** at the head of the navigation, opens one search for
your targets, your runs (by their task), the app's pages and a few actions: New task, Preferences,
the other theme, Sign out. Before you type, it lists the targets you opened last, then the
actions, then the pages. Type a few letters, move with the arrow keys, press Enter to open the
one marked, Escape to close.

In a session that has the keyboard, Ctrl+K belongs to the remote computer: press **Search**, or
the [escape chord](#the-keyboard-and-the-escape-chord) first. Preferences can turn the key off.

## Working in a session

![A terminal on web-1, its Session menu open: Screen reader mode, Copy join link, Share a watch link, Details and Close, and the escape chord](images/user-terminal.png)

One slim bar above the session has a tab for each session you have open and the session's buttons;
the session has the rest of the window.

**Tabs.** Open another target from home and it becomes a new tab beside the first. Each tab shows
the target's name, its kind and a dot for its state (connecting, open, reconnecting, closed or
failed). The **×** on a tab closes its session. **Sessions (N)** in the navigation takes you back
to your tabs from anywhere in the app, and going to another page leaves them open. Up to eight
sessions are open at once.

**The buttons at the bar's end:**

- **Agent** opens the agent panel beside the session ([Directing an agent](#directing-an-agent)).
- **Ask**, on a desktop where your administrator's policy allows it, asks an agent about what is
  on your screen ([Ask about this screen](#ask-about-this-screen)).
- **Full screen** gives the session the whole screen. In browsers that can lock the keyboard, the
  keys your browser would otherwise take (Escape, Ctrl+W, Alt+Tab) then go to the remote machine.
- **Session menu** (the **⋯** button) has the rest:

| In the Session menu | On | What it does |
| --- | --- | --- |
| **Send Ctrl+Alt+Del**, **Send the Windows key**, **Send Alt+Tab** | a desktop | Sends keys your own computer would keep |
| **Paste from this computer** | a desktop | Pastes your clipboard's text into the desktop |
| **Upload files…**, **Download files…** | both | Chooses files to send, and opens the panel to get them: [Files](#files) |
| **Full screen with the mouse locked** | a desktop | For a program that takes the mouse, such as a game or a 3D view: a click on the desktop locks the mouse to it, and Escape lets it go |
| **Mute sound** | a desktop with sound | Silences it in this tab |
| **Screen reader mode** | a terminal | Lets a screen reader read the terminal's lines |
| **Skipped lines…** | a terminal | Shows lines the terminal skipped ([below](#when-a-terminal-skips-lines)) |
| **Zoom**: **Fit to window**, **Actual size (100%)** | a desktop | Fit (how a desktop opens) shows a large desktop smaller, whole, in the middle of the room it has; actual size scrolls |
| **Copy join link** | both | [Sharing a session](#sharing-a-session) |
| **Share a watch link** | a session you opened | [Sharing a session](#sharing-a-session) |
| **Teach a skill** | a desktop | Records a task as you do it, for an agent to repeat ([Skills](#skills)) |
| **Details** | both | The session's id, whether you control it or watch, how it is connected (WebTransport or WSS), and on a desktop its picture's kind, size, keyboard and sound |
| **Close** | both | Ends the session |

The menu is in groups, a line between them: what goes to the remote computer, how its screen
shows, showing it to others, and the session itself. It offers only what applies: a session you only
watch has no keys to send, and a target whose settings allow no uploads has no **Upload files…**.

### The keyboard and the escape chord

While a session has the keyboard, every key goes to it, Tab included. The escape chord,
**Ctrl+Alt+Shift+Enter**, takes the keyboard back and leaves full screen: the focus goes to the
session's Full screen button, and Tab and Shift+Tab move through the app again. The Session menu
and Full screen's tooltip show the chord, and you can change it in
[Preferences](#preferences).

From the keyboard, after the escape chord: Shift+Tab reaches the tabs, the Left and Right arrows
choose one, Enter gives it the keyboard, Delete closes it.

### The clipboard

- **Paste** into a session with your usual keys (Ctrl+V, or Cmd+V on a Mac), or with **Paste from
  this computer** on a desktop.
- **Copy**: what you copy on a desktop reaches your clipboard. In a terminal, text you select with
  the mouse is copied.
- On a Windows desktop, formatted text and pictures cross too, both ways.

If your browser refuses to let Salsa write to your clipboard, a notice offers **Copy it here**.
Each target's settings decide which ways the clipboard may go, and a notice says when something
was blocked.

### Files

Files of any size go both ways, and so do whole folders. **Files**, beside Full screen, opens a
panel that starts with what this computer can do. A session with no **Files** button moves none:
its settings turn files off, or you are only watching.

**Send files.** Drop them on the session, or choose them with **Upload files** or **Choose files**
in the panel.

- On a terminal, they go to the folder the panel shows, or to your home folder before you open it.
- On a Windows desktop, they go on its clipboard: click a folder there and press Ctrl+V. Files you
  copied on your own computer can be pasted into the desktop the same way, with Ctrl+V alone. They
  wait there until something else is copied on that desktop. Some Linux desktops can't paste folders:
  Salsa says so, and you send a ZIP file of the folder instead.

**Get files.**

- Where the panel shows the computer's folders, press a file to download it. Tick several files, or a folder, to
  download them as one ZIP.
- On a Windows desktop, select files there and press Ctrl+C. A note in the session's corner offers to
  **Download** them. Until such a download ends, what you paste or send to that clipboard waits, and a
  notice says so: paste again once it is over.

A Windows desktop also has a drive called **Salsa** under This PC, for a program's Open and Save
windows. Files you send are in it, and a file you save in it is offered to you to download.

Large files take a while through a Windows desktop, a few megabytes a second whatever your
connection, and the page must stay open while they go. Where the panel shows the computer's folders
too, files over 500 MB offer **Send to a folder instead (faster)**. Ask an administrator for that if
you often move large files. While files come from the desktop's clipboard, others can't go on it:
send those by the Salsa drive, or wait.

**When a desktop has no clipboard or folders for files,** as most VNC computers, the panel gives you a
short address to open there:

1. Choose files to send, or press **Get an address**.
2. Open the address in a browser on the remote computer within 15 minutes. To have it typed for you,
   click that browser's address bar, press **Type it there**, then press Enter.
3. Download your files from the page that opens. To get files from that computer, choose them on the
   page, and press **Download** here.

- **The remote computer has to reach Salsa** at the address you use yourself.
- **If its browser warns** that it doesn't know the server, compare the certificate's SHA-256 with the one
  beside the address before you go on. Ask your administrator for a certificate it trusts.
- **The address is a key:** whoever opens it first gets your files. The panel says where it was opened. If
  that isn't the computer you meant, press **Close the address**. It ends by itself with your session, or 30
  minutes after its last use.
- **With no browser there,** `curl https://SALSA/f/CODE` lists the files and the commands to use. `curl -T FILE
  https://SALSA/f/CODE/` sends one back, in one request: a large one may be more than a proxy before
  Salsa lets through, and one that breaks off starts again. On Windows, write `curl.exe`: in Windows
  PowerShell `curl` is another command.

Each transfer shows its progress, its speed and the time left. You can **Pause** an upload, or
**Cancel** either way. When the connection breaks, a transfer goes on by itself once it is back. If a
file of the same name is already there, you choose **Replace** or **Keep both**: nothing is replaced
without asking. If you reload the page during an upload, Salsa asks for the same file again and goes
on where it stopped. Downloads are your browser's own, in its list of downloads, and go on when you
close the tab.

Files move as the computer's account, and your administrator sees each transfer in the audit log.

[![Two session tabs, a VNC desktop (back-office) and an SSH terminal (web-01). In the terminal the text NL-48213-QX is selected with the mouse, which copies it. In the desktop tab a notes field is clicked, the Session menu is opened and Paste from this computer puts NL-48213-QX in the field. Back in the terminal, the Session menu's Download files… opens the Files panel, shipments-today.csv is clicked in the folder's list, and a notice says it is saved in the downloads.](https://github.com/merameclabs/salsa/raw/docs-media/clipboard-files.webp)](https://github.com/merameclabs/salsa/raw/docs-media/clipboard-files.webm)

The clipboard and a file, from the Session menu: text selected in a terminal is pasted into a
desktop with Paste from this computer, then Download files… shows the folders of the terminal's
machine, and a click fetches a file. Real time.

### The Salsa drive on an RDP desktop

A Windows desktop has a network drive named **Salsa** (`\\tsclient\Salsa`), where the connection's
settings allow files. An xrdp desktop has it as a folder, `thinclient_drives/Salsa` in the home
folder unless its administrator changed that.

- **Files you send from your computer** are in it, to open or copy. They can't be changed there:
  copy one to the desktop first.
- **A file saved or copied to it** is offered to you to download. Copy, don't move: what was moved
  there is nowhere else until your download is done.
- **The desktop waits for you.** A file over 4 MiB goes as fast as your download takes it, and a
  copy that waits 5 minutes for you fails there.
- **Save large files elsewhere first.** A program may go back to the start of a file it is writing
  (a large ZIP file or Office document, saved straight to the drive). Over 4 MiB that fails, and the
  page says so: save it on the desktop, then copy it to the drive. So may a file of more than
  64 MB that a program writes in one go, when your link is slower than the desktop's.

If your organisation's policy turns drive redirection off on that computer, the drive isn't there.

### When a terminal skips lines

When a program prints faster than your link can carry, the terminal leaves lines out and marks the
place: `--- N lines skipped ---`. Nothing is lost. Click the marker, or choose **Skipped lines…**
in the Session menu, to read them; once the session has ended they are in its recording.

On a slow link a terminal also shows what you type as you type it, before the server has echoed
it, underlined until the server confirms it. It never does so at a password prompt.

### Sharing a session

- **Copy join link** copies a link that opens this same session in another window or on another
  device, for you. There it watches.
- **Share a watch link** copies the same link and lets a colleague open it too: anyone who may use the
  session's target can watch it (they see it, and can't type into it: their bar says "View only"
  and who is in control) until the session ends.
  Everyone else is told there is no such session. The share and each watch are in the audit log.

The bar says who is watching ("Watching (2): …"), and a notice says when someone starts.

### When a session ends

A session that ends says so on its screen, with **Reopen**. A terminal says how its shell exited.
If the session can't be reopened (the target was removed, or your access to it), it offers **Back
to Targets** instead.

Windows gives an account one desktop at a time. When an agent of yours signs in to a computer with
the account your tab uses, your tab ends and offers **Watch the agent**, where you can take over.
**Reopen** takes the desktop from the agent, which then waits until you hand it back.

## Recordings

Your sessions are recorded, and so are your agents'. **Recordings** in the navigation lists them,
newest first: when each started, its target, who, its kind (Terminal, Desktop or Agent), its
length and its state (Live while it goes on, then Complete). Narrow the list by who or target
and by kind, then press **Find**. **More filters** has one target by its name and the dates.

Click a recording's time to open it. Its page has a line of its details, the player, and under
it that Salsa checked the recording (**Verified**):

![A recording of web-1, played to its end: its details over the terminal's lines, and under them one bar of Play, the position, the time, Speed and Download](images/user-recording.png)

- **Play** and **Pause**; the position, which you drag or move with the arrow keys, Home and End;
  **Speed**, from 1× to 16×; and **Full screen**.
- **Download** saves a terminal's recording as an asciicast file (`.cast`).
- A desktop's recording plays two ways, each in a tab: **Exact replay**, which replays the
  session's own records in the page, and **Video**, which the server makes from them the first
  time it is asked for (a long one takes a while).
- An agent's recording lists what the agent did under the player (**Actions and marks**), each in
  plain words with the call it was in small print: click one to go to its moment. Each has a tick
  on the position.
- An agent's work on a terminal plays as a transcript: each command, then what it printed. A
  command that waited for someone to confirm it says so under it, and how it was answered.
  **Download** gives the transcript as the server recorded it, every call the agent made included.
- A recording opens at its start (an agent's transcript shows its last screen until you play
  it). The time beside the position is of its whole length, the one
  the list shows.

[![The Recordings page lists one complete terminal recording of web-01. Its page shows its details and Verified, and a player: Play replays the typed commands and their coloured output, Speed is set to 4× and it runs to the end, then the position is dragged back and the terminal shows that earlier moment.](https://github.com/merameclabs/salsa/raw/docs-media/recording.webp)](https://github.com/merameclabs/salsa/raw/docs-media/recording.webm)

A finished terminal session, replayed from its recording: played, sped up to 4×, then dragged
back along the position. Real time.

## Directing an agent

When your administrator has set up a model provider for one of your roles, an agent can work on
your targets for you. You give it a task in your own words; it works in a session of its own,
which you can watch; it stops and asks before an action your administrator's policy holds; and
you can pause it, take over or stop it at any moment. A task, with the agent at work on it, is a
**run**.

Without a provider, the app says "No model provider is set up for you yet": ask your administrator.

### Giving a task

There are three places, and they start the same kind of run:

- **On home**, under **What should an agent do?**: choose the **Target**, type the task, press
  **Start**. A target's **Give a task** chooses it for you. **More options** has the rest: if the
  task spans several computers, add the others under **Also on**, and choose the provider if you
  have more than one. If you have [skills](#skills), you can start from one.
- **On the Runs page**: **New task**, over the lists, is the same form.
- **In a session**: press **Agent** in the session's bar, and type the task in the panel that
  opens beside it. The agent works on that target.

Say what it should do as you would to a colleague: "Find out why nginx doesn't start", "Type
salsa in the window". If you may use several providers, choose one. On a desktop the agent sees
the screen and uses the mouse and keyboard; on a terminal it runs commands and reads and writes
files. You can start with one sentence and let the agent ask for the rest.

Where your administrator has set up speech, a microphone button beside the task (**Say it
aloud**) writes what you say into it, for you to read and send.

What you typed and did not start stays in the box. If no answer came when you pressed **Start**
(the connection broke), press **Start** again: it is the same task, and it won't run twice.

### Following a run

The agent panel is a conversation. At its head, a word says the run's state, beside its provider
and its target, and **Stop** is always at the end of that row. Under it, your task is on your side
and the agent's words on its own, and each thing the agent does is a row ("click at (683, 384)",
"type “salsa”") with what came back under it. Click a row for its details.

| The panel says | It means |
| --- | --- |
| **Working** | The agent is at work |
| **Waiting for you** | It needs a confirmation, a reply, or you at the keyboard |
| **Paused**, **You're in control** | You paused it, or you have its session ([Taking over](#watching-taking-over-and-handing-back)) |
| **Sleeping** | It waits for something to change ([A task that waits](#a-task-that-waits)) |
| **Retrying** | The provider isn't answering; Salsa keeps trying |
| **Done** | The agent says it finished. Salsa doesn't check that it did |
| **Unfinished** | It ended, but its last change failed, or nobody confirmed it in time |
| **Failed**, **Stopped**, **Out of tokens**, **Killed** | It ended without finishing; the last step says why |

The controls at the panel's head:

- **Stop** ends the run at once.
- **Watch** opens the agent's own session in a tab, live.
- **Pause** stops the agent before its next action; **Resume** lets it go on.
- **Read aloud** has your browser say the agent's words, and tells you when another run needs you,
  so your eyes can stay elsewhere.
- **Talk**, where your administrator has set up speech, listens: what you say is sent to the agent
  as your message, and "pause" or "stop" said alone pauses it. Escape turns Talk off.
- When a run has used three quarters of its token budget, a line under the head says how many
  tokens it has used, and of how many.

While the agent is at work, the steps end in "Working…": a model can think for a while between
steps. On a terminal the agent works in a session of its own, so the terminal beside the panel
stays as it is; what the agent runs, and what came of it, shows in the panel.

When the run has ended, **New task** starts another.

### Talking to the agent

While the run goes, the box under its steps (**Tell the agent what to change**) sends it your
words: "use the staging server instead", "the file is in /srv/app". Press Enter to send
(Shift+Enter starts a new line). The agent reads it at its next step.

When the agent needs something from you, it asks in words and waits: the panel says **Waiting for
you**, and the box becomes **Your reply to the agent**. The run is also listed, with its question
and a field for your reply, on home, in **Runs** and in the **Inbox**, so you can answer from
there. In Runs, **That's all: mark done** ends the run with its answer instead.

### Answering a confirmation

Some actions wait for you. Your administrator's policy decides which: by default, an agent's
commands, typing, clicks and file writes on a target tagged `prod`. The panel then says **Waiting
for you**, and a card at the foot of the steps says what the agent wants to do and where, with
**Confirm** and **Decline**:

![An agent on desk-1: its task, and the action it wants to take, waiting for Confirm or Decline](images/user-agent.png)

[![A remote desktop in a browser tab, with the agent panel beside it. The person presses Start on the task Refund order 1042, then archive it. The agent opens the order and presses Refund; its click on Issue refund is held, with Confirm and Decline, until the person presses Confirm, and the page then says Refunded $129.00.](https://github.com/merameclabs/salsa/raw/docs-media/confirm.webp)](https://github.com/merameclabs/salsa/raw/docs-media/confirm.webm)

An agent's click on Issue refund waits until the person presses Confirm. Real time, a real model.

- **Confirm** lets that one action run.
- **Decline** refuses it. The agent is told, and goes on without it.
- **Details** shows the whole action: the full command or message, and on a desktop the screen it
  was held on, with a mark where it acts.

You can read all of an action before you confirm it. In the Inbox a long one shows its first lines
and says **Cut here**: **Show all … lines** under them shows the rest. A desktop action's screen
is a small picture there, and a press on it shows it large. Where the whole of a long one can't be shown
(in a chat message, say), there is no **Confirm** there: open it in Salsa. A double-click answers
one action only: its second press never lands on the next one in the list.

**If nobody answers.** A confirmation expires after 5 minutes, unless your administrator chose
another time. The action isn't done. The run waits where it is, for a day by default, and its
panel and its row in Runs offer **Ask again**, which holds the action anew for you to confirm, and
**Decline**. If nobody comes at all, the run ends and says what wasn't done.

**A countdown instead of a question.** For some actions the policy only gives you a moment to
object: "The agent will type on desk-1 in 4 s". **Stop** refuses it; **Run now** lets it run at
once; left alone, it runs when the count reaches zero.

**Approvers.** Some actions need a second person: an approver, whom your administrator names.
Yours says **An approver must confirm this, not you** and has no buttons; the agent goes on once an approver
confirms it. If you are an approver, other people's agents' actions wait in your Inbox, each
saying whose agent asks. You never approve your own agent's.

### Watching, taking over and handing back

You can watch an agent at work: **Watch** in the panel, on its row in Runs or in the Inbox opens
the agent's session in a tab of its own. On a desktop you see what it does as it does it: a ripple
where it clicks, a drag's path, and a chip for its keys ("Ctrl+S", or "typed 5 characters", never
the text itself).

The bar above a watched session says who is acting, and has the controls:

- **Pause** stops the agent before its next action. Nobody acts on the session until you take over
  or press **Resume**, which lets the agent go on.
- **Take over** gives you the keyboard and mouse. The bar says "You're in control.":

  ![The agent's desktop in its own tab: You're in control, with Hand back](images/user-take-over.png)

  An action the agent tries meanwhile doesn't run, and the agent is told that a person took
  control.
- **Hand back** gives the session back: the bar says "The agent is in control.", and the agent
  looks at the screen again and goes on. It sees how much you typed and clicked, not what. To say
  more, write it in **Tell the agent** beside Hand back ("I signed in as alice; use the second
  account").
- **Follow along**, on a desktop, slows the agent to a pace you can follow: before each click its
  pointer shows where it will land, and the click comes about half a second later.

The same bar shows the run's last step, with **Steps** (its agent panel) and **Stop**, and when
the run waits for your confirmation or reply, you can answer right there, over the screen it is
about. While another run needs you, **Next** at the top of the page opens it.

**Your hand wins.** In a tab that watches an agent's desktop, you don't need the buttons: a click
or a key on the desktop takes over at once (that first click or key does nothing on the desktop;
your next ones do), and Escape twice within a second pauses the agent. Moving the mouse over it
does nothing. Preferences can turn this off.

**When the agent asks for you.** An agent can ask for a person, for a CAPTCHA, a second factor, a
sign-in, or a `sudo` password on a server. The run says **Waiting for you** and what for. Take over, do
it, and hand back. The agent isn't shown what a terminal displayed while you signed in or typed a
code there, since that may hold what you typed: if it needs something from it, tell it in words.

[![A watched desktop session. The bar says The agent is in control while it approves a return; at a Manager sign-in page it changes to Paused, with the agent's request to sign in. The person clicks the desktop (You're in control), types a password, writes Signed in as manager in Tell the agent and presses Hand back; the agent opens the next return.](https://github.com/merameclabs/salsa/raw/docs-media/take-over.webp)](https://github.com/merameclabs/salsa/raw/docs-media/take-over.webm)

An agent approving returns reaches a manager sign-in and asks for its person, who clicks into the
desktop (which takes it over), types the password, tells the agent what they did and hands back.
Real time; the agent's steps are scripted for the recording.

When the run ends, its session ends with it, and a tab that watched it says how the run ended and
what the agent said it did. **See its steps** opens the run's steps beside its recording.

### A task that waits

Some tasks wait for something to come: a window to open, a request to be approved, a file to
appear. The agent can wait for it, for hours or days: the panel says "Sleeping until …",
and the run holds no session meanwhile. Salsa checks for it every so often (on a desktop it looks
at the screen; on a terminal it runs a command the agent gave), and wakes the agent once it has
come. The Inbox lists the run under **Sleeping**. While it waits:

- **Wake** makes it look now.
- A message to the agent wakes it too, with your words ("it was approved by email").
- **Stop** ends it.

A restart of the server doesn't end a waiting run, nor one at work: each goes on from where it
was, and its steps say that Salsa restarted.

### Many runs at once: Runs and the Inbox

[![The Runs page: under Need you, a run waiting for a reply and a run whose command rm -r exports/2026-11 on ledger-db is held; under At work, two more. The person presses Confirm, types a reply and sends it, then presses Watch on a run and sees the agent approving returns on a remote desktop.](https://github.com/merameclabs/salsa/raw/docs-media/agents-runs.webp)](https://github.com/merameclabs/salsa/raw/docs-media/agents-runs.webm)

Five runs on five targets: the person confirms the command one run holds, answers another's
question, and opens a third to watch it. Real time; the agents' steps are scripted for the
recording.

**Runs**, in the navigation, lists your runs on every target in three lists:

- **Waiting for you**: a run that waits for a confirmation or a reply, asks for a person, is paused, or
  whose session you hold. Each says what it needs and can be answered in place: **Confirm** or
  **Decline**, type **Your reply**, **Hand back**.
- **Working**. A run that has taken no step for two minutes, or keeps taking the same step with
  nothing changing, says so: its command may hang.
- **Ended**, newest first.

Each row's first line has the run's state, its task, its targets and how long it has run or
waited. Under it is its last step, with **Watch**, **Steps** and **Stop**. **Stop** asks first, in
place: press **Stop the run** to end it, or **Cancel**. An ended run is its
first line, with when it ended, and one line of what came of it; the arrow at its end opens the
rest: why it ended in full, its last step, how long it ran, its provider and its sessions. When
several runs failed because of one provider, a line over the lists says so once. **Steps** opens what came of it: what
you asked, what the agent says it did, each form it sent or command that may have changed
something, with the screen or output it got back, and under them every step beside the run's
recording. Look at those before you take the agent's word: **Done** is what the agent says, and
they may show what it leaves out.

The navigation's badges count what waits for you, and so does the browser tab's title, so it shows
from another tab. On a phone, a bar at the top of every page says it ("2 runs need you").

Home shows the same at a glance: **Waiting for you** first, then **Working**, runs that ended
**Unfinished** in the last day, and those that are **Done**, each with the first lines of what the
agent said.

The **Inbox** gathers everything that waits for a person, a card for each thing its badge
counts, the one that expires soonest first: each confirmation (what the agent wants to do, on
which target, for which task, since when, the screen it acts on, and its reason in its own
words), with **Confirm**, **Decline** and **Open the session**; and each request for you at the
keyboard (a sign-in, a code, a CAPTCHA), with **Watch**, which opens the session to take over.
Then come the runs that wait for your reply or for a change, and your agents' open sessions, each
with its run's state and **Watch**. An
agent you connected yourself ([Your agents](#your-agents-apps-tokens-and-the-kill-switch)) asks
there too.

### A message to someone

When your task says to tell someone something (a colleague who must approve a change, say), the
agent can send them a message in Microsoft Teams, Slack or Discord, on a server whose
administrator set up Salsa's bot there. It names them by their email: a Salsa user who linked
their chat in Preferences, or an address your administrator allowed. The message always waits for
your confirmation first: its card says **Send a message to someone in their chat** and shows the
recipient and the text. Decline it, and it isn't sent.

## Skills

A skill is a task you teach Salsa once, so that an agent can do it again with different values
each time: "file a change request", with the change's number as an input. **Skills** in the
navigation lists yours and those shared with you: each one's card says what it does, the inputs a
run of it asks for, and the targets it works on.

There are two ways to make one:

- **Write it.** **New skill**: a name, a one-line description, the instructions (as you would
  write them for a colleague who has never done it) and the inputs a run fills in. **More
  options** has the targets it may use (any of yours, unless you name some). Or describe the task in your own words and press **Write the skill**: the model drafts
  it and asks what it can't tell. Read the draft before you save it.
- **Show it.** Open a desktop, choose **Teach a skill** in its Session menu, do the task once, and
  press **Stop**. Salsa lists what you did. Leave out a slip, name what changes each time, and say
  what the screen can't show (how you choose, what to check). Everything you typed starts as
  **Secret** and isn't sent to the model: untick what the skill should know. **Draft the skill**
  then opens the draft in New skill, to read, edit and save.

To use one, press **Give a task** on the skill, or choose it under **Skill** in Runs' **New
task**, and fill in its inputs.

**Change** edits a skill; each save is a new version, and **Earlier versions** brings one back.
When you had to step in during a run that used a skill, the ended run offers **Improve the
skill**, which has the model rewrite it from what went wrong. An administrator can share a skill
with a role; a skill shared with you is one you can start but not change.

## Ask about this screen

On a desktop of your own, where your administrator's policy allows it, **Ask** in the session's
bar opens **Ask about this screen**. Type a question ("Where do I set the proxy?"), and an agent
answers in words in the agent panel and marks the place on your desktop. It sees only what you
send: your question, and a picture of your screen as it was when you asked, which you can leave
out. It doesn't act on the desktop.

## Preferences

Your menu, then **Preferences**. The server keeps them, so they follow you to another browser or
device. They are in four groups, **Keyboard**, **Sessions**, **Home** and **Runs**. Press **Save**
when you have changed one.

| Preference | What it sets |
| --- | --- |
| **Keys to leave a session** | The [escape chord](#the-keyboard-and-the-escape-chord), which takes the keyboard back from a session. **Change**, then press the new chord: two or more of Ctrl, Alt, Shift and Meta with one key. Ctrl+Alt with a letter is AltGr on many keyboards, so add Shift or Meta. **Reset** goes back to Ctrl+Alt+Shift+Enter |
| **Keyboard layout** | For RDP desktops: Automatic, one of eight layouts, or Translated (any layout) |
| **Cmd as Ctrl** | On a Mac, Cmd+C on the remote machine is its Ctrl+C. Automatic turns it on for a Mac |
| **Ctrl+K opens the search** | On or Off |
| **When you click or type on a desktop an agent is using** | You take over, and Escape twice pauses the agent (the default); or nothing happens, and only **Take over** and **Pause** do |
| **Sound in new desktops** | On or Muted |
| **Screen-reader mode in new terminals** | Off or On |
| **Recent targets on home** | Shown or Hidden |
| **Notify me when** | Which news of your runs notifies you: a confirmation waits for you, an agent waits for your reply, an agent asks for a person, a run ends unfinished, a run ends |
| **Passkeys** | [Above](#passkeys) |

The escape chord and Cmd as Ctrl apply to open sessions at once, the rest to the sessions you
open next.

### Notifications

Under **Notifications**, **Turn on in this browser** asks the browser to let Salsa notify you.
From then on your runs' news arrives as the browser's notifications, even with Salsa's tab
closed, as long as the browser runs. Clicking one opens what it is about.

- A notification says the run's task (its first line), its target and what it needs, or that it
  ended. It never carries the action held, the agent's words or a screenshot.
- Turn it on in each browser you want notified. **Turn off in this browser** stops it there, and
  so does signing out.
- On an iPhone or iPad, first choose **Add to Home Screen** in Safari's Share menu, open Salsa
  from there, and turn notifications on in its Preferences.
- If the browser blocks Salsa's notifications, the page says so: allow them in the browser's
  settings for this site, then turn them on again.

### Microsoft Teams, Slack and Discord

When your administrator has set up Salsa's bot in one of these, Preferences has a section for it,
and linking your account brings your runs' news to your direct messages with the bot.

1. Press **Link Microsoft Teams** (or **Link Slack**, **Link Discord**).
2. Send what it shows to Salsa's bot, in your direct messages with it, within ten minutes: `link`
   and a code in Teams and Slack, the command `/link` and the code in Discord.
3. Preferences says **Linked** once the bot has it.

From then on the news you chose under **Notify me when** reaches that chat, each message with
**Open in Salsa**:

- A confirmation says what the agent wants to do, with **Confirm** and **Decline**.
- An agent that waits for your reply says its question: answer with **Send reply** (in Discord,
  **Reply** opens a box for it).
- **Stop run** stops a run that is still going.

No picture of a screen goes to a chat: press **Open in Salsa** to see it. Your administrator may
also keep the agent's words out of the chat; the messages then say so. **Unlink** stops it all.

## Your agents: apps, tokens and the kill switch

Agents other than Salsa's own can act for you too: an MCP client such as Claude Code, or a
app that sends a fixed token. Your menu, then **Your agents**, lists them, and **Connect an
app** there has the command that connects Claude Code. [Directing agents](agents.md) has the rest.

- **Connected apps** are the apps (MCP clients such as Claude Code) you allowed. The first time one connects, Salsa shows you
  **Allow an app**: what the app is, and the targets it may use as you (untick the ones it
  shouldn't reach). **Allow** or **Deny**.
- **Connector tokens**: **New connector token** makes a token for a connector that can't sign in:
  its name, the tools and targets it may use, and how long it lasts (an hour, eight hours or a
  day). Copy it when it is shown: Salsa never shows it again.
- **Kill** stops one at once: its sessions close, the commands it left running stop, and its calls are refused until
  you press **Lift the kill**. A kill by an administrator only an administrator can lift.
- **Revoke** ends one for good. An app must ask for your consent again.

Each line says how many sessions the agent has open now, and how many commands it has running. What these agents do is recorded
like anything else ([Recordings](#recordings)), and what they need from you comes to your Inbox.

## When something goes wrong

A session that fails says why on its screen. The ones you are most likely to meet:

| The app says | What to do |
| --- | --- |
| "There is no such target, or you may not use it. Ask an admin if you expected it." | You no longer have the role, or the target was removed. Ask your administrator |
| "The target can't be reached: it may be off or still starting." | Try again shortly; if it goes on, ask your administrator to check the machine |
| "The target refused the sign-in" | A password, key or answer was wrong. **Reopen** to try again; if it goes on, ask your administrator |
| **Reconnecting…** | Your network dropped. The session comes back by itself |
| "You’re signed out, so this session is paused." | Sign in again and it continues where it was |
| "An admin ended this session." | An administrator ended it from the live sessions |
| "Input is paused: this session's recording is behind." | Wait: what you type is ignored until the recording catches up, then input resumes |
| "You have 8 sessions open. Close one to open …" | Close a tab you no longer need |
| "No model provider is set up for you yet" | Ask your administrator for one |

# Using Salsa

Salsa puts the computers you work on in your browser: a terminal on a Linux server, a desktop
on a Windows or Linux machine. It also lets an AI agent work on them for you, while you watch,
answer its questions and take over whenever you like. This guide is for a person using the app.
Someone else, your administrator, runs the server and decides what you may open
([the administrator's guide](admin.md)).

Everything here is in the web application, at `/app/` on your server: if your administrator
gave you `https://salsa.example.com`, open it, and its root takes you to
`https://salsa.example.com/app/`. Every page of it is
a link you can bookmark or share. A page you open while signed out comes back after you sign in.

Use a current Chrome, Edge or Firefox, or Safari 26. What has been tried in which browser, and
what happened, is in [the browser matrix](../reports/browser-matrix.md).

The pictures come from a walk through the app on a test server: its administrator made
`web-1`, a Linux server with a terminal, and `desk-1`, a Linux desktop, for the role `ops`, and
gave that role to `alice@example.test`.

## Signing in

![The sign-in page: Salsa's card, with Sign in with your identity provider, and Sign in with a passkey](images/user-sign-in.png)

- **Sign in with your identity provider** takes you to your organisation's sign-in (the same
  account as your other work tools) and back.
- **Sign in with a passkey** uses a passkey you added before (below): your device asks for your
  PIN, fingerprint or face, and you type no name or password. On a server with no identity
  provider, a passkey is the only way in.
- **Sign out** is in your menu, at the foot of the navigation, which shows your email. It closes
  the sessions open in that tab. Your sign-in is the browser's, so its other tabs are signed out
  too: their terminals and desktops pause within a second or two, each saying "You are signed out,
  so this session is paused", and so do they when your sign-in runs out (after 12 hours, unless
  your administrator set another time). Sign in again, with the session's **Sign in in a new tab**
  or in any other tab, and each paused session goes on where it was, if you are back within a
  minute. Sessions in another browser, signed in on its own, go on.
- **What you were typing** is there again after a sign-in that ran out: a task you hadn't started,
  and changes to a skill you hadn't saved. However late you come back to the page, sign in on it as
  the same person. Your identity provider's page takes the place of Salsa's in the tab, so from your
  press of the button until you are back the browser keeps your words for that tab, for at most 30
  minutes. On a computer you share, know that someone at that tab could dig them out until then.
  The values you typed for a skill's inputs are never kept that way, as any may be a secret: fill
  them in again. A password written into the task's own words is kept like any other word, so don't
  write one there. A sign-out, in any tab, ends all of it, and nobody else who signs in finds it. A
  reply to a run, the steps of **Teach a skill** and an administrator's forms aren't kept.
- **Third-party notices**, in the same menu, opens the copyright notices and licences of the
  open-source software Salsa is built from, as text, in a new tab.

If a sign-in fails, the page says why, with **Try again** when another try can help (a passkey
sign-in you cancelled, say). If it says "An admin has turned off your account", your administrator
has turned your account off: nothing you do here will work until they turn it on again.

### Passkeys

A passkey signs you in from this device without the identity provider. Add one in
**Preferences** (your menu, then Preferences), under **Passkeys**: press **Add a passkey**, and
your browser or your phone makes it. You must have signed in within the last 10 minutes; if not,
the page asks you to sign in again first.

![Preferences, Passkeys: the one just added, with Remove, and Add a passkey](images/user-passkeys.png)

The list says when each passkey was added and last used. **Remove** stops Salsa from accepting
it. A local account (one with no identity provider, such as the server's first administrator)
can't remove its last passkey: add another first.

## Opening a connection

Home (**Targets** in the navigation, or the Salsa logo) lists the targets your roles give you: their
name, whether each is a terminal (SSH) or a desktop (VNC or RDP), with its icon, and its host. Type in
**Search targets** to find one by name. Click one to open it.

**Search, from anywhere.** **Ctrl+K** (**Cmd+K** on a Mac), or **Search** at the head of the
navigation, opens one search for your targets, your runs (by their task), the navigation's pages
and a few actions (New task, Preferences, the other theme, Sign out; for an administrator, Add a
connection and Invite a person). Type a few letters, move with the arrow keys, and press Enter to
open the one marked; Escape closes it. In a session that has the keyboard, Ctrl+K is the
computer's: use **Search**, or the escape chord first.

![Home: What should an agent do?, a line that says nothing needs you now, and the targets web-1 (SSH) and desk-1 (VNC), each with its host, under the search field](images/user-home.png)

"You have no targets yet" means no role of yours has a target: an administrator gives you targets
through your roles. (An administrator's own home offers **Add a connection** there.)

Above the targets, home gives an agent a task and shows what it is doing (see [Directing an
agent](#directing-an-agent) for what a run is):

- **Needs you** comes first while something waits for you: the first few runs that do, each the row
  the Runs page has, answered right there: **Confirm** or **Decline** a held action, type a reply,
  **Watch** a desktop to take over (see [Many runs at once](#many-runs-at-once-runs)). While you
  write a task below, nothing new pushes the box down; the navigation counts it at once.
  On a phone, whose navigation is in its menu, the bar at the top of every page says what waits
  (**2 runs need you**): press it to get here.
- **What should an agent do?** starts a run as **New task** on the Runs page does: choose the
  target (your only one is chosen already) and the provider, if you may use several, type the task,
  and press **Start**. Each
  target's **Give a task** chooses it there and puts you in the task. Without an LLM provider it
  says who sets one up. What you typed and didn't start stays while the page is open, here and under
  **New task**, until a run starts from it. If the server can't start it once you have gone on to
  something else, a notice says so on the page you are on: **Back to the task** takes you to it.
  When no answer came at all (the connection broke), the task may have started or not: press
  **Start** again, and it is the same task, never a second one. If you change its words first, that
  is another task, and a notice says that the earlier one may be running too, with the way to Runs.
- **Running now** links to each run at work and to each session you have open.
- **Done** names the last day's runs that say they are done (the newest eight), with the first lines
  of what the agent says, more of them on a phone, where a line is short. Read them to the end: an
  agent often says last what went otherwise. Each links to what came of it. **See all runs** and
  **See the Inbox** go to the rest.

Once you have opened targets, **Recent**, below the search and above the list, shows the ones you
opened last, newest first (up to six). The server keeps them, so they are there in another browser
too. A target you may no longer use isn't among them. While Recent shows, the list of every target
below it is headed **All targets**. While the search has text, Recent is hidden and home shows what
matches. Preferences can hide Recent.

A terminal opens with the server's shell; a desktop opens with its screen. Click into it and type
as you would on that machine.

On a link where a key's echo would be a frame late or more (a round trip to Salsa of about
16 ms and up), a terminal shows the characters you type at the end of a line as you type them,
before the server has echoed them, and underlines them when the link is slow (over about 80 ms)
until the server confirms them. It starts only once the server has echoed something you typed
since your last Enter, so nothing shows at a password prompt; if the server echoes something
else, what the terminal showed is replaced by what the server sent.

## What a session offers

![A terminal on web-1, its Session menu open: Screen reader mode, Copy join link, Share to watch, Details and Close, and the escape chord](images/user-terminal.png)

One slim bar above the session has its name, a tab for each session you have open, and the
session's buttons; the session has the rest of the window. Each tab shows the session's kind
(terminal or desktop) and a dot for its state: hollow while it connects, green when open, amber
while it reconnects, grey once closed, red if it failed. The **×** on a tab closes it, as does
the Delete key on a focused tab. While a session connects, its screen shows its name; when it
ends, its screen says so, with **Reopen**. Windows gives an account one desktop at a time: when an
agent of yours signs in to a computer with the account your tab uses, your tab ends and offers
**Watch the agent** too, where you can take over. **Reopen** takes the desktop from the agent, which
then waits until you hand it back.

The buttons at the bar's end:

- **Agent** opens the agent panel beside it ([Directing an agent](#directing-an-agent)).
- **Full screen** gives the session the whole screen. On a desktop the keys your browser would
  take (Escape, Ctrl+W, Alt+Tab in some browsers) go to the remote machine.
- **Session menu** (the **⋯** button):
  - on a desktop: **Send Ctrl+Alt+Del**, **Send the Windows key** and **Send Alt+Tab** (keys your
    own computer would keep), **Paste from this computer**, **Full screen with the mouse
    locked** (for a program that takes the mouse, such as a game or a 3D view: a click on the
    desktop locks the mouse to it; Escape lets it go, and the next Escape goes to the remote
    machine; leaving full screen lets it go too), **Mute sound** for a desktop
    with sound, and **Zoom**: **Fit to window** (how a desktop opens: one larger than the
    session's space is shown smaller, whole) or **Actual size (100%)**, which scrolls;
  - on a terminal: **Screen reader mode**, which lets a screen reader read the terminal's lines,
    and **Upload a file…** and **Download a file…** ([Files](#files-in-a-terminal));
  - on both: **Copy join link**, a link that opens this same session in another window or on
    another device, for you. There it watches, and the session says who is watching;
  - on a session you opened: **Share to watch**, which copies the same link and lets a colleague
    open it too: anyone who may use the session's target watches it (they see it, and can't type
    into it), until the session ends. Everyone else is told there is no such session. The share
    and each watch are in the audit log;
  - **Details**: the session's id, whether you control it or watch, how it is connected
    (WebTransport or WSS), and on a desktop its picture's kind, size, keyboard and sound;
  - **Close**, which ends the session.

**The keyboard and its escape.** While a session has the keyboard, every key goes to it, Tab
included. The escape chord, **Ctrl+Alt+Shift+Enter**, takes the keyboard back (and leaves full
screen): the focus goes to the session's Full screen button, and Tab and Shift+Tab move through
the app again. The Session menu and Full screen's tooltip say the chord, and so does a notice the
first time you open a session. You can change it in Preferences.

**The clipboard.** Paste into a session with your usual paste keys (Ctrl+V, or Cmd+V on a Mac),
or with **Paste from this computer** on a desktop. What you copy on a desktop reaches your
clipboard; in a terminal, text you select with the mouse is copied. On a Windows desktop,
formatted text and pictures cross too, both ways. If your browser refuses to
let Salsa write to your clipboard, a notice offers **Copy it here**. Each target's settings decide
which ways text may go, and a notice says when it blocked something.

**Several sessions in tabs.** Open another target from home and it opens as a new tab beside the
first: the tabs are at the top of the page, each with its target's name and status. **Sessions (N)** in
the navigation goes back to them from anywhere in the app, and going home or to another page leaves
them open. With the keyboard: the escape chord, then Shift+Tab to the tabs, ArrowLeft and
ArrowRight to choose one, Enter to give it the keyboard, Delete to close it. Up to eight sessions
are open at once.

### Files in a terminal

**Upload a file…** in the Session menu
sends a file from your computer to the target: choose it, and type the folder it goes to (left
empty, your home folder there). A file of the same name there is replaced. **Download a file…**
takes the path of a file on the target (a path that doesn't start with `/` is in your home folder)
and saves it in your browser's downloads. A file you drag onto the terminal uploads too, to the
folder you last uploaded to in that tab. Each transfer shows its progress over the terminal's
corner, with **Cancel**, then what came of it, until you dismiss it; four go at a time, and the
rest wait their turn. Files move as the target's account, up to 1 GiB each. The Session menu offers
only what the target's settings allow (a file dragged over a target that takes no uploads says
so), and a transfer refused because they changed since says why. Your administrator sees each
transfer in the audit log, refused ones too; it is also in the session's recording.

## Recordings

Your sessions are recorded, and so are your agents'. **Recordings** in the navigation lists them,
newest first: when each started, its target beside its kind's icon, who, its kind (Terminal,
Desktop or Agent), its length and its state (Live while it goes on, then Complete). Find one by
who or target, kind, and dates, then **Find**.

Click a recording's time to open it. Its page shows its details in one strip (target, who, kind,
when, length, state, size), says that it checked the recording (Verified), and has the player,
with its controls in one bar under the screen:

![A recording of web-1, played to its end: its details over the terminal's lines, and under them one bar of Play, the position, the time, Speed and Download](images/user-recording.png)

**Play** and **Pause**; the position, which you drag or move with the arrow keys, Home and End,
with the time beside it; **Speed** (up to 16×); and **Download**, which saves a terminal's
recording as an asciicast file. A desktop's recording plays its screen. An agent's recording
lists the agent's calls beside it, and clicking one goes to its moment. An agent's commands on a
server open all at once, at the recording's end; **Play** starts from the first.

## Preferences

Your menu, then **Preferences**. The server keeps them for you, so they follow you to another
browser or device:

- **Escape chord**: **Change**, then press the new chord (two or more of Ctrl, Alt, Shift and Meta
  with one key). Ctrl+Alt with a letter is AltGr on many keyboards, so add Shift or Meta.
  **Reset** goes back to Ctrl+Alt+Shift+Enter.
- **Keyboard layout**, for RDP desktops: Automatic, one of eight layouts, or Translated (any
  layout).
- **Cmd as Ctrl**, on a Mac: Cmd+C on the remote machine is its Ctrl+C.
- **Sound in new desktops** and **Screen-reader mode in new terminals**.
- **Recent targets on home**: Shown (the default) or Hidden.
- **Your hand on an agent's desktop you watch**: whether a click or a key takes over from the
  agent, and Escape twice pauses it (the default), or only **Take over** and **Pause** do.
- **Notify me when**: which of your agent runs' news notifies you (all of them by default): a
  confirmation waits for you, an agent waits for your reply, an agent asks for a person, a run ends
  unfinished, a run ends. They reach each browser you turn notifications on in (below).
- **Passkeys** (above).

Press **Save**. The escape chord and Cmd as Ctrl apply to open sessions at once; the rest to the
sessions you open next. The theme (Light, Dark or System) is in your menu, and stays with this
browser.

### Notifications

Under **Notifications**, **Turn on in this browser** asks the browser to let Salsa notify you
(allow it), and from then on your runs' news shows as the browser's notifications, with Salsa's tab
closed too, as long as the browser runs. Clicking one opens what it is about: the confirmation, the
run beside its target, or, once the run ended, what came of it. A notification says the run's task
(its first line), its target and
what it needs, or that it ended (unfinished, when it failed or its last change did, or when nobody confirmed that
in time); never the action it holds, the agent's words or a screenshot. Turn it on in each
browser you want notified; **Turn off in this browser** stops them there, and so does signing out
in it (turn them on again after you sign in). An agent that asks again
for the same thing after nobody came doesn't notify you again: its last notification says that
nobody came, once its run ends. A browser that blocks
Salsa's notifications says so: allow them in its settings for this site, then turn them on again.
The server sends them through your browser's push service (Google's for Chrome, Mozilla's for
Firefox, Apple's for Safari), which only your browser can read.

### Microsoft Teams

When your administrator has set up Salsa's Teams bot, **Microsoft Teams** in Preferences links your
Teams account: press **Link Microsoft Teams**, and send what it shows (`link` and a code of eight
letters and digits) to Salsa's bot in your chat with it in Teams, within ten minutes. Preferences
says **Linked to Microsoft Teams** once the bot has it. From then on your runs' news (the kinds
under **Notify me when**) reaches that chat too, each with **Open in Salsa**:

- **A confirmation** says what the agent wants to do, and **Confirm** or **Decline** there decides
  it, as the Inbox's buttons do.
- **An agent that waits for your reply** says its question. Write the answer in the card and press
  **Send reply**. When only that one run waits, you can also just write it to the bot. A card
  answers the question it shows: once that is answered (in Salsa, say), a reply from it isn't sent,
  and the bot says so.
- **An agent that asks for a person** says why, and **a run that is done** says its result.
- **Stop run**, while the run goes on, stops it at once.

To see the target's screen, press **Open in Salsa**: no picture of it goes to a chat. Your
administrator may keep the agent's words out of the chat: the messages then say so, and you read
the question or the action in Salsa. A run's
message to someone (below) waits for your confirmation the same way. **Unlink Microsoft Teams**
stops all of it.

### Slack and Discord

When your administrator has set up Salsa's bot in Slack or Discord, Preferences has a **Slack** or
**Discord** section that links your account there the same way. In Slack, press **Link Slack** and
send what it shows (`link` and the code) to Salsa's app in its Messages tab. In Discord, press
**Link Discord** and run what it shows (`/link` and the code) in your direct messages with Salsa's
bot. From then on your runs' news reaches those direct messages too, and **Confirm** or
**Decline** there decides a confirmation. The messages say and do what the Teams cards do (above);
Discord's **Reply** button opens a box for your answer, as its bots hear no plain messages. Each chat you link gets the news; **Unlink** in its
section stops it there.

## Directing an agent

When your administrator has set up an LLM provider for one of your roles, an agent can work on a
target for you. Open the target, and press **Agent** in its bar. The panel opens beside the
session.

1. Type what it should do in **Task for an agent on …**, in your words: "Type salsa in the
   window", "Find out why nginx doesn't start". If you may use several providers, choose one.
2. Press **Start**. The agent works on this target alone. On a desktop it sees the screen and
   uses the mouse and keyboard; on a terminal it runs commands and reads and writes files.
3. The panel is now a conversation. At its head a word says the run's state (**Working**,
   **Waiting for you**, **Paused**, **Yours**, **Done**, **Failed**, **Stopped**), beside its
   provider and target and its controls. Under it, your task is on your side and the agent's words
   on its own, and each thing it does is a row ("click at (683, 384), type “salsa”, press
   Return") with what came back under it. Click a row for its details. From the keyboard, with
   the steps focused, Enter goes to the newest row, the arrow keys move between rows, and Enter
   opens one.

The thin line under the head fills as the agent uses its tokens: point at it for the numbers.

The run ends when the agent says it is done, when it fails (the last step says why), when it has
used its token budget, or when you press **Stop**, which ends it at once. **New task** starts
another. The eye beside **Stop** (**Watch its screen**) opens the agent's own session in a tab,
live.

### Talking to the agent

While the run goes, **Message to the agent**, under its steps, sends it your words: "use the
staging server instead", "the file is in /srv/app". Press Enter to send (Shift+Enter starts a new
line). It shows on your side of the conversation at once, and the agent reads it at its next step.

When the agent needs something from you, it asks in words and waits: the panel's head says
**Waiting for you**, the box becomes **Your reply to the agent**, and **Inbox** and **Runs** list the
run as waiting for you, with what it said and a field for your reply, so you can answer from there
too; **Steps** there opens this panel with the cursor in the reply box (not in the session beside
it). Type your answer and press Enter, and it goes on with it. So you can start a task with a sentence and let the agent ask for the rest.

### A task that waits

Some tasks wait for something to come: a window to open, a request to be approved, a file to
appear. The agent can wait for it, for hours or days: the panel says **It waits for … until …**,
and the run holds nothing meanwhile (no session, no thinking). Salsa checks for it every so often
(on a desktop it looks at the screen; on a terminal it runs a command the agent gave), and the
agent goes on once it has come. **Inbox** lists it under **Waiting for a change**, with **Steps**,
which opens this panel. While it waits:

- **Wake** makes it look now, whether or not what it waits for has come.
- **Message to the agent** wakes it too, with your words ("it was approved by email").
- **Stop** ends it at once.

A restart of the server, for an upgrade, say, doesn't end it, nor a run at work: each goes on
from where it was, and its steps say that Salsa restarted.

### A message to someone

When your task says to tell someone something (a colleague who must approve a change, someone who
waits for a result), the agent can send them a message in their chat, with a link to open, on a
server with Salsa's bot in Microsoft Teams, Slack or Discord. It names them by their email: a Salsa
user who linked one of those in Preferences (the message goes to the one they linked last), or
someone in your organisation's Teams who doesn't use Salsa (a manager who approves changes, say),
at an address your administrator allowed. Any other address is refused before you are asked
anything. The message waits for your confirmation first, as a held action does: its card says
**Send a message to someone in their chat** and shows `to EMAIL: TEXT` with its link. Once you
confirm it, it reaches their chat with Salsa's bot, from your agent, with **Open the link**; the
step says where it went (**sent to EMAIL on Slack**, say). Decline it, and it isn't sent.

### Answering a confirmation

Some actions wait for you. Your administrator's policy decides which: by default, everything an
agent does on a target tagged `prod`. The panel's head then says **Waiting for you**, and a card
at the foot of the steps says what the agent wants to do and where, with **Confirm** and
**Decline**. **Details** shows the action as your policy saw it. The card stays where it is while
you scroll back through the steps:

![An agent on desk-1: its task, and the action it wants to take, waiting for Confirm or Decline](images/user-agent.png)

**Confirm** lets that one action run. **Decline** refuses it, and the agent is told. A
confirmation that waits too long expires, after 5 minutes unless an admin chose another time: the
action isn't done, and can't be confirmed any more. The run waits where it is, and spends nothing.
Its row under **Need you** says what waits, since when, and how long the run still waits (a day,
unless an admin chose another time). **Ask again** has the action held anew, as things are now, and
you confirm it as any other; when the desktop's screen has changed or its session has closed, the
agent looks at it first and may propose something else. **Decline** refuses it, and the agent goes
on. If you write to the run instead, the agent hears your words, and that nobody confirmed the
action: neither a no nor a yes. When nobody comes at all the run ends, and says what wasn't done.

Wherever you can confirm an action, you can read all of it first: the whole command or message, what
it runs with, and what it types or writes into a file. A long one in **Runs** and on home shows its
first lines, says **Cut here.**, and shows the rest at a press. Where the whole isn't there (a long
message in a chat, or the panel when it can't read the rest), there is no **Confirm**: open it in
Salsa. What a file gets and an environment's values may be secrets: only who decides sees them, and
the run's steps leave them out. What would show as nothing is written out: `[U+202e]` for a character that turns or hides text, `[40 line breaks]` for a
gap that would push the last line out of sight, `[3 blank]` for spaces at a line's end.

Some actions wait for another person: an **approver**, whom your administrator names, confirms
them, so that a risky act has two people behind it. Yours says **Waits for an approver** and has no
buttons: your agent goes on once an approver confirms it, and a run's steps name who confirmed or
declined it. If you are an approver, other people's agents' actions wait in your Inbox too, each
saying whose agent asks, and you are told of them as of your own; never your own agents'.

The **Inbox**, in the navigation, counts what waits for you wherever you are in the app. It lists
each confirmation as a card: what the agent wants to do, in plain words and in detail, on which
target, for which run and task, since when, a desktop action's screen with a mark where it acts (a press on it opens it at its full size),
and the agent's reason, in its own words; with **Confirm** and **Decline** in place, and **Open
the session** to see it first. Deciding one puts the keyboard on the next. Then the runs whose
agent waits for your reply, and those that wait for a change, each the row **Runs** has (below), and
your agents' open sessions. With nothing to confirm, it points you to **Runs** and **Recordings** for what
ran, and with no session of your agents open, an admin to **Live sessions**, which has everyone's. An
agent you connected yourself (below) asks there, or sends you a link to its confirmation.

### Watching, taking over and handing back

While an agent works on a desktop, the panel's head has an icon for each of these beside **Stop**
(point at one for its name):

- **Pause** stops it before its next action. Nobody acts on the session until you take over or
  hand back.
- **Take over** opens its session in a tab of its own, with the keyboard and mouse yours. The bar
  says "You are in control.":

  ![The agent's desktop in its own tab: You are in control, with Hand back](images/user-take-over.png)

  Do what you need there: an action the agent tries meanwhile doesn't run, and the agent is told
  that a person took control.
- **Your hand wins** in a tab that watches an agent's desktop: a click or a key on the desktop
  takes over at once, as **Take over** does (that click or key does nothing on the desktop; your
  next ones do), and **Escape** twice within a second pauses the agent. Moving the mouse over it
  does nothing. The first time, the desktop says so. When another person has the desktop, only
  **Take over** takes it from them. Preferences can turn this off.
- **What it does shows as it does it** in a tab that watches its desktop: a ripple where it clicks
  (with its button, and "Double-click" for two), a drag's path, a scroll's direction, and at the
  foot a chip for its keys: a chord by its name ("Ctrl+S"), and what it typed as how many
  characters ("typed 5 characters"), never the text itself. Each fades in about a second.
- **Follow along** (in that tab's bar) slows the agent to a pace you can follow: before each click,
  drag or scroll its pointer glides to the spot, which is marked, and the action goes about half a
  second later. It holds while any tab that watches the session has it on, and ends when you turn
  it off or close the tab. The agent isn't refused anything; it only takes longer.
- **Hand back** (in that tab, in the panel, or on the run's row in **Runs**) gives it back: the bar
  says "The agent is in control.", and the agent looks at the screen again and goes on. It hears how
  many keys and clicks you used, not which. To say more, write it in **Tell the agent** beside
  **Hand back** ("I signed in as alice; use the second account"): it reads that as it goes on. When
  it asked for you and you hand back without taking over, it hears that you may have done it another
  way or decided not to, and looks for itself: say which there, since it can't see what you did
  elsewhere. Nor does it see what a terminal showed while you signed in or gave a code there: tell it
  what came of it. Each change is one of the run's steps. If you reload the page while you have the
  session, you still have it.

The bar also shows the run's last step, with **Steps** (its agent panel) and **Stop**. When the run
waits for your confirmation or your reply, the bar has it too, over the screen it is about: answer
there. While another run needs you, **Next** at the top of the page opens it, and the one after that
from there, so you can go through them without going back to the list.

When the run ends, its session ends with it, and a tab you watch it in says how the run ended
("The agent's run on dev-vnc has ended.", or that it ended unfinished, failed or was stopped), then what the
agent said it did, or why it ended. **See its steps** opens the run's steps beside its recording.
There is no **Reopen** there, since the agent's session is gone. A session of your own that ends
still offers **Reopen**.

An agent can also ask for you, for a CAPTCHA, a second factor or a sign-in: its tab says "needs
you", and the bar says what it asks. Take over, do it, and hand back.

On an SSH target, an agent that needs you (a `sudo` password, a second factor, a decision only you
can make) opens a terminal on the host for you, and the panel says what it asks; when a program it runs
in a terminal of its own is what asks (an `ssh` that wants a passphrase), you get that terminal. **Take over**
opens it in a tab of its own: type there, then **Hand back**, and the agent reads the terminal's
screen and goes on. After a sign-in or a second factor it isn't shown what the terminal said while you had it,
since that may hold what you typed: if it needs something from there, tell it in words. If you end its shell
(`exit`), its tab ends; hand back from the panel, and the agent's next request opens a new
terminal. If nobody comes before
its request runs out, the agent acts again without you.

### Many runs at once: Runs

**Runs**, in the navigation, lists your runs on every target, in three lists: **Need you** first (a
run waiting for you to confirm an action, one waiting for your reply, one whose agent asks for you, one that is paused, and
one whose desktop you hold: the agent waits for you to hand it back), then **At work**, then
**Ended** (a run that used its token budget is ended: it says so there). Its badge counts the runs
that need you, and the browser tab's title starts with how many things wait for you, so it shows
from another tab. Ended shows the last ten to end, the latest first, with a button under them (**Show 20 older runs**)
that shows the rest; its heading counts them all. Salsa keeps every run you started: past the last
50 to end, the heading says **50+**, and once those are shown **Show older runs** reads the next
page, and the next, back to your first. On a cluster, the page lists your runs whichever server
drives each, and follows each, stops it and sends it your reply from whichever server the page is on.

Each run is a row: its state in a word (**Needs you** and what for,
**Working**, **Done**, **Unfinished**…; Done is what its agent says, which Salsa doesn't check), its task on one
line (the whole of it when you point at it), its targets with their kinds, its provider, its last
step in a few words, and how long it has run, or waited for you, or since it ended. A run that
needs you says what it needs: for a confirmation, what is held, in plain words and in detail, and
how soon it expires, or that nobody answered in time, with **Ask again**; for a reply, what the agent said, with **Your reply** under it: type it and
press Enter, and the agent goes on while you stay on the list. A run whose agent says it is done though
its last change failed (a command that ended with an error, say) is **Unfinished**, here, on the home page and
in its panel, and names that change: a link to
that moment in its recording (a row you just answered says so at once, and has the link once you
leave the list). So is one whose last change nobody confirmed in time, and the row says that it wasn't done.
A step that failed on the way isn't named once a later change worked,
nor is a command that only looked. One at work that has taken no step for two minutes (since your
answer, when it waited for one) says for how long, here and on the home page: its command may hang. So does one that has taken the same step
five times or more and got the very same screen or output each time. When runs failed, used their budget
or were killed in the last day, a line above the lists counts them and links to the last. Each run
offers:

- **Confirm** or **Decline** a waiting confirmation in place, or **Details**: its own page, with
  the screen it was held on.
- **Watch** a desktop's run: its session opens in a tab of its own, watching, with **Pause**,
  **Take over** and **Hand back**.
- **Hand back** a session that is paused or that you hold.
- **Steps** opens its target with the agent panel beside it and the keyboard on its steps (in the
  reply box, when the agent waits for your reply). Once the run ended, it opens what came of it: what
  you asked, all the agent says it did (or why it ended, when it isn't done), and each form it sent, with what it typed and the screen it
  got back (on a host, each command that may have changed something, with its output). Look at those
  before you take the agent's word: they may show what it leaves out. Click a screen to see it whole.
  Salsa judges from the clicks and keys what was sent, so a change made by clicks alone may be
  missing there, all but the last. Under them are the steps (what was confirmed or declined and by
  whom, and how it ended) beside the run's recording, at its end. Each step has its time: click it, and the recording shows that moment.
- **Stop** ends it at once.

While your pointer is on the lists or your keyboard is in them, nothing moves under you: a run
that changes list says so where it is, and a new one waits; they take their places once you are
off the lists.

**New task**, at the top of the page, takes you to the form under the lists, which gives an agent
a task on any of your targets without opening it: choose the target (and the provider, if you may
use several), type the task, and press **Start**. The new run is in the lists at once. With no
run yet, the page says what a run is, with **New task**.

## Your agents: apps, tokens and the kill switch

Other agents can act for you too: an MCP client such as Claude Code, or a connector that sends a
fixed token. Your menu, then **Your agents**, lists them:

- **Connected apps**: the MCP clients you allowed. The first time one connects, Salsa shows you
  **Authorize an app**: what the app is, and the targets it may use as you (uncheck the ones it
  shouldn't reach). **Allow** or **Deny**. [Directing agents](agents.md) shows how to connect
  Claude Code.
- **Connector tokens**: **New connector token** makes a token for a connector that can't sign in:
  its name, the tools and targets it may use, and how long it lasts (an hour to a day). Copy it
  when it is shown: Salsa never shows it again.
- **Kill** stops one at once: its sessions close, its jobs stop, and its calls are refused until
  you press **Lift the kill**. An administrator's kill only an administrator can lift.
- **Revoke** ends one for good. An app must ask for your consent again.

Each line says how many sessions and jobs the agent has open now.

## When something goes wrong

- **"There is no such target, or you may not use it."** You no longer have the role, or the
  target was removed.
- **"The target can't be reached."** The machine is down, or Salsa can't reach it. Try again
  later, or tell your administrator.
- **Reconnecting…** Your network dropped. The session comes back by itself.
- **"An admin ended this session."** An administrator ended it from the live sessions.
- **No LLM provider is set up for you yet** in the agent panel: ask your administrator for one.

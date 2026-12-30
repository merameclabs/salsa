# Directing agents

How to point an AI agent, such as Claude Code, at the machines Salsa reaches: connect it, give it
a task, confirm what matters, watch it, take over and hand back. Agents are optional: Salsa is
first a remote desktop for people ([Running Salsa](operator.md)). The details are in
[Salsa in a homelab](../homelab.md).

## How agents reach Salsa

An agent acts on targets through Salsa, never with keys of its own: Salsa opens each session with
a short-lived certificate or the vault's password, records it, and checks every call against the
policy. It comes in one of four ways:

- **MCP with OAuth,** for hosted apps such as Claude Code and claude.ai: the app signs in to
  `https://NAME/mcp` as the person who allows it on Salsa's consent page, and acts for that
  person, with their targets ([Hosted MCP clients](../homelab.md#hosted-mcp-clients)).
- **`salsa mcp`,** MCP on stdin and stdout, for an MCP host on another machine: it takes a
  service principal's agent file (`--agent-file`), or, beside `salsa serve --dev`, its dev agent.
  Service principals act for no person, so nobody's **Inbox** lists their sessions. An admin has them in
  **Live sessions**: watches a desktop there, takes it over and hands it back, and ends any of
  them. A host that shows apps shows their live view, without Pause or Take over.
- **`salsa exec`,** for an agent's own shell tool: `salsa exec TARGET -- COMMAND` runs a command
  on a target and exits with its status. `salsa agent-guide` prints a snippet for the agent's
  CLAUDE.md or AGENTS.md that tells it how.
- **Connector tokens,** for API-side connectors (the Messages API's MCP connector, OpenAI's hosted
  MCP), which can't sign in as you: a token minted in the app's **Your agents**, for 24 hours at most, with the
  tools and targets you pick. They run commands and files, and can't use desktops
  ([Connector tokens](../homelab.md#connector-tokens)).

## Trying it on this machine: the local demo

To give an agent a task on a terminal and a desktop without a server, cloud machines, root or
Docker, run the local demo from the repository, in its dev shell
([README](../../README.md#development)):

```sh
just demo-local              # self-ssh, self-vnc and self-rdp; Ctrl-C stops everything
just demo-local --confirm    # the same, with each of an agent's actions held for your Confirm
```

It prints one link, `Open https://127.0.0.1:8447` (100 × `SALSA_SLOT` above when that is set):
the app, with no sign-in, you its admin. Its three targets are this machine. **self-ssh** is a
shell as you, through a throwaway sshd that trusts only the demo. **self-vnc** and **self-rdp**
are one desktop of the demo's own, reached by VNC and by RDP: an X display that isn't your screen,
with a window manager, a terminal at the top left and a browser, and a bar at the bottom to open
more. Open a target and press **Agent** (below), on the LLM provider the demo set up from your
key, or one you set up under **Agents, LLM providers**.

**Your key.** Put your Anthropic key as `ANTHROPIC_API_KEY` in the environment of `just
demo-local`, or as a line `ANTHROPIC_API_KEY=…` in `~/.config/salsa/providers.env`
(`$XDG_CONFIG_HOME/salsa/providers.env`), a file only you may read (`chmod 600`: the demo refuses
one others may read, and says so). `ANTHROPIC_BASE_URL` and `ANTHROPIC_MODEL` beside it give a
gateway and a model (else `https://api.anthropic.com` and `claude-opus-5-5`), and
`ANTHROPIC_CA_FILE` a PEM file of the CA that signed the gateway's certificate, when a private one
did (a bundle such as `$SSL_CERT_FILE` works: what the web PKI already trusts is left out); the
environment wins over the file. At each start the demo sets up the provider `anthropic` from them and prints a line
for it (its model, its base URL, where the key came from: never the key). With no key it says where
one goes. An `OPENAI_API_KEY` (with `OPENAI_BASE_URL`, else `https://api.openai.com/v1`, and
`OPENAI_MODEL`, else `gpt-6.2-sol`) becomes the provider `openai` alike, and a `GEMINI_API_KEY`
(with `GEMINI_BASE_URL`, else `https://generativelanguage.googleapis.com`, and `GEMINI_MODEL`, else
`gemini-3.8-flash`) the provider `gemini`, each with its own `_CA_FILE` alike; with several keys the agent panel offers each.

**What has run on real models.** Claude (claude-sonnet-5-5) and OpenAI (gpt-6.2-sol, the
Responses API) have each walked [the yardstick](../reports/yardstick.md#with-a-real-model) to the
end, and OpenAI's runs end done on a desktop (reading `uname -r` off a VNC screen, in 3 turns) and
on a terminal (2 turns). Both vendors' prompt caches are read: a nine-turn desktop run on OpenAI
read 44,497 of its 54,776 input tokens from the cache, its last turn 8,987 of 10,016. Gemini has
met only the fake vendor so far.

Before the link it says what an agent there can reach. The targets run as you, so your files and
your network are within its reach. They start in a home of their own (`home/` in the demo's
directory, `~/.local/state/salsa-demo-local`) with none of your environment's variables, so an API
key in your shell isn't in theirs, and they listen on 127.0.0.1 alone. With `--confirm`, each
target is tagged `prod`, and the built-in policy holds the agent's commands, file writes, clicks
and keys until you press **Confirm** ([Confirmations](#confirmations)). With your browser on
another computer, run the `ssh -N -L …` line it prints there, and open the link there. Ctrl-C
stops all of it: what it started, the windows opened from the desktop's bar, and any program an
agent left running on a target.

## Agents Salsa starts: the agent panel

With an LLM provider an admin set up ([Running Salsa](operator.md#agents)), you don't need an agent
of your own: open a target, press **Agent** in the session's toolbar, type the task, and press
**Start**. An agent on the provider works on that target alone, as your agent: on a desktop with
Claude's computer use, on an SSH target with shell and file tools.

- **The run is a conversation.** The panel's head says its state in a word (**Working**, **Waiting
  for you**, **Paused**, **Yours**, **Done**, **Failed**, **Stopped**), its provider and target, and
  has its controls; a thin meter under it says the tokens it used of its budget. The steps come as
  they happen: your task and messages on your side, what the model said on its own, and what it
  did as rows (`click at (683, 384), type “salsa”, press Return`, `run uname -a`), each opening
  to its details, with what came back under it. The model's words are shown as text, never as
  markup.
- **An action your policy holds** is a card at the foot of the steps: what the agent will do and
  where, with **Confirm** and **Decline**, and under **Details** the call as the policy saw it.
- **Watch its screen** (the eye in the head) opens the agent's desktop session in a tab of its own.
- **Pause, Take over and Hand back,** while a desktop run goes: **Pause** stops the agent before
  its next action, **Take over** opens its desktop in a tab of its own with the keyboard and
  pointer yours (`You are in control`), and **Hand back**, in the panel or in that tab, lets it go
  on. In the panel they are icons beside **Stop**, each with its name. Each change is a step, and
  the panel's head says while the agent doesn't act (**Paused**, **Yours**). An action the
  agent tried while you had control didn't run: the model is told that a person took control,
  with the screen as you left it, and it goes on from there. In that tab, **Tell the agent** beside
  **Hand back** sends it your words with the hand-back, and what the run waits for (a held action, a
  reply) is answered over the screen it is about.
- **Talk to it:** while a run goes (working, waiting for a confirmation, paused or handed back),
  the box under its steps sends it your words: a new direction, a detail it lacks. Enter sends;
  Shift+Enter starts a new line. The model reads them at its next turn, after that turn's results,
  and each shows on your side at once. When the model answers in words with no action (a question,
  or what it needs from you), the run waits for your reply: the panel's head says **Waiting for
  you**, the box is your reply's, and the Inbox and **Runs** list the run as waiting for you. So
  a task can start as a short chat: the agent asks what it needs, then works. For a step only you
  can do on the computer (a sign-in, a password, a code, a CAPTCHA), it asks you to take over
  instead: the panel's head says **Waiting for you**, its request stands out among the steps with
  its reason, and you take over, do it and hand back. The run ends when the model says the task is done (its `task_done` tool, alone): a
  message you sent before then keeps it going. A model sometimes answers a plain task in words and
  doesn't end it: its run's card in **Runs** and home's **Needs you** show the answer's first lines,
  with a field for your reply under them, and beside it **That's all: mark done**, which ends the run done, the answer its
  summary (`run_done`).
  The model's words are drawn as the Markdown it writes (bold, code, lists, links), never as HTML. Your messages are audited (`run.message`, with
  their length, never their words) and are in the run's recording, as its steps are.
- **It points at the screen:** on a desktop, the model's `show_on_screen` tool draws on your view
  of the desktop, never on the desktop itself: a circle or a box around something, a point, a
  short note, each marked as the agent's, as `annotate`'s are (below). It circles where you must
  act when it asks for you (the field to sign in to), so the request and the place are on your
  watching tab together, and stay there once you take over; it marks what you asked about ("where
  is Save?") as well as answering in words; and it may mark what it is about to do. Its marks go
  once it acts again, when it clears them, after ten minutes, or with the session. The run's end
  closes the session, so a run that ends while its marks are up waits for your reply first, the
  marks still there (reply, or mark it done). Each is a step in the panel, and a mark Salsa refused
  (off the screen, say) shows its error there, as a failed act does. A terminal has no screen: there the model isn't offered the tool. A policy that
  forbids `annotate` forbids it too.
- **Ask about this screen:** in a desktop of your own (not an agent's), **Ask** in the session's
  toolbar asks an agent about what is on your screen: "where do I change the font?". Its dialog
  shows the picture of your screen as it was when you opened it, which goes with your question
  unless you clear **Send this picture of my screen**. The agent sees nothing else of your screen:
  only your words and the pictures you send, one at a time. It answers in words in the agent panel
  beside the desktop, and marks where on your view of the screen (as `show_on_screen` does), in the
  picture's pixels. Ask again for a follow-up: the dialog takes a new picture each time. The agent
  can't act on the desktop or look at it, and may draw on this session and no other: that is
  Salsa's to enforce, whatever its model asks. **Stop** in the panel closes the Ask, and its marks
  go; so does leaving the session. The question and each picture (by its size and digest) are in
  the run's steps, the marks in the session's recording, and the pictures go to the provider as a
  run's screenshots do. An admin turns it off with a policy that forbids the action `guide.ask`:
  **Ask** isn't offered then.
- **Say it aloud:** when an admin chose a provider that transcribes speech, and it is one you may
  use, the task box and the message box (and New task, and home's task box) have a microphone.
  Press it, speak, press it again (or it stops after two minutes): the words go into the box,
  after what you typed, for you to read, edit and send. Nothing goes to the agent until you send
  it, and Salsa keeps no recording of what you said. The first press asks the browser for the
  microphone; if it may not have one, the box says so.
- **Hear it aloud:** **Read aloud**, the speaker in the panel's head, has your browser's own voice
  say the agent's new words as they come, so that your eyes can stay on the screen: its answers
  and questions (as plain text; a long answer to its first lines, then "There is more in the agent
  panel"), its request for you (Salsa's sentence, then "The agent says:" and its words), and an
  action it holds for you ("The agent wants to …, waiting for you"). Each waits for the one before
  it; turning it off silences it at once, as does **Stop**. While it is on, another of your runs
  that comes to need you (a confirmation, a request, a reply) is said in one line, by its task's
  first words, wherever you are in the app. Nothing leaves your browser, and the setting is kept
  in it. Chrome and Edge say nothing until you have clicked or typed in the page since it loaded.
- **Talk with it, hands free:** **Talk**, the microphone in the panel's head (there when you may
  say things aloud), keeps the microphone open: say something and pause, and your words are sent
  as a message to the run (or as the task when no run goes on), as if you had typed them, and they
  show as yours. Your browser finds where you start and stop speaking, and nothing is sent while
  you're quiet. **Read aloud** turns on with it, and Salsa doesn't listen while it speaks. "Stop"
  or "pause" said alone pauses the agent, as **Pause** does; anything else you say goes to the
  agent. The head and the tab's title say **Listening** while it is on. It turns off when you
  press it again or Escape, when the panel or the tab is hidden (the tab for a minute), and after
  3 minutes of silence, which the head says.
- **On an SSH target, the agent works in a shell and, where a program needs one, on a terminal:** plain
  commands run with no terminal (`shell`); a program that asks questions or draws on the whole screen (an
  installer, a menu, an editor) runs in the model's `terminal`, which types to it and reads its screen
  as text. Each start and each thing typed is a step, **Watch** and **Take over** are that terminal's while
  it runs, and the policy decides them as `shell.run` and `shell.write`. Where the program asks for a
  password or a code, Salsa types nothing the model came up with or came across, only what you gave
  it in the task or a message: otherwise it asks for you.
  Under what a search through many files found (`grep -r`, `rg`), Salsa adds what such a search can't
  find: the same thing split over two lines, encoded or written another way, or in a file it couldn't read.
- **On an SSH target, the agent asks for you in a terminal of your own:** when a step needs you
  there (a `sudo` password, a second factor), its `ask_person` gives you the terminal its program runs in, or,
  with none, opens a terminal on the host, the account's login shell, in which its own commands don't run. The panel
  shows its request, and **Watch**, **Take over** and **Hand back** are that terminal's: take over,
  do what it asks there, and hand back; the model is told how many keys you pressed, and reads
  the terminal's screen as text, where what you typed shows unless the program hid it (as
  `sudo`'s password prompt does). After a request for a sign-in or a second factor it isn't shown what the
  terminal said while you had it, and hears that something was kept from it. Its next request uses the same
  terminal while its shell runs. The Inbox and **Runs** list that terminal to watch too. Once
  its shell ends (you typed `exit`), its tab ends, the panel says so, and nothing offers it
  again: **Hand back** stays in the panel, and the agent's next request opens a new terminal.
- **A long task waits for a change:** when the task needs something that takes a while to come
  (a page or a window, an approval, a file, a process's end), the model calls its `wait_for`
  tool: the run **sleeps**. It holds no model call meanwhile, and no session for you to watch
  (its checks share one of their own while they come a minute apart or less); Salsa checks for it
  every so often (the model says how often, `check_every`, and for how long, `until`): on a
  desktop it looks at the screen, or at the part of it the model names (`region`, so that a
  clock or a notice elsewhere doesn't end the wait), and wakes the agent once that differs from
  what the model saw last, so a page that came while the model was still asking is shown to it at
  once, with no sleep. Most web pages show what they were when they loaded, so the model has Salsa press
  keys before each look (`press`, `F5`), which your policy decides as any of the agent's keys; a
  wait that presses none ends after an hour unless the model says otherwise, and the agent looks
  for itself; on an SSH target it runs a command the model gave (`test -e /path/file`, say), and wakes
  the agent once the command exits 0, with its output. Checks run unattended, so a command your
  policy holds for confirmation (or denies) can't be one: its first check ends the wait, and the
  agent hears why, with no confirmation left in your Inbox. A wait that sees nothing doesn't sleep
  on in silence. When a check fails (the target is down, or a look takes more than a minute),
  Salsa checks again within a minute, and the run's card in **Runs** says since when it can't
  look, and why; after three failures in a row over three minutes the wait ends, and the agent
  hears that Salsa couldn't look and doesn't know whether the change came. So it is with a VNC
  desktop that has stopped but keeps its connection open, which sends as little as a calm one:
  Salsa asks it for a pixel with each look, and one that doesn't answer for ten seconds has failed
  the check. An RDP desktop has nothing Salsa could ask so; there a stopped desktop looks like one
  where nothing changes. When a desktop shows no change for 15 minutes, the agent is shown the
  whole screen, to see whether it waits in the right place, and usually waits again: then for 30
  minutes, an hour, and so on to a day, until something changes. Each time costs the run a model
  turn or two, also in a wait the agent meant to be long: a week in which nothing changes costs
  some 12 of them, each with the whole conversation as its prompt, which the provider no longer
  has in its cache.
  The panel says **It waits for … until …**,
  with the wait as a step, and the Inbox lists the run under **Waiting for a change**. When many
  runs wait at once, Salsa checks only so many a second (`[limits] run_checks_per_s`, an admin's):
  a check waits its turn, and the run's card in **Runs** says how long its last one waited. **Wake**
  makes it check and look now, whether or not the change has come; a message wakes it too, with
  your words; **Stop** ends it at once. A wait lasts at most `[limits] run_wait_s` (a week by
  default; an admin sets it), the run's token budget holds across it, and each waking has its 50
  model turns. A restart of the server doesn't end it: see below.
- **A computer that goes away under a run** (it restarts, its network drops): the run waits up to a
  minute for it, says so once in its steps, and goes on when it is back. An act sent while it was
  away didn't run, and the agent hears so. When a desktop goes away under an act, some of the act may have
  reached it: Salsa doesn't send it again, and the agent hears that Salsa can't tell, with the
  screen as it is now. Away for longer, the agent is told, and decides.
- **A message to a person** (on a server with a chat bot: [Running Salsa](operator.md#agents),
  Microsoft Teams, Slack and Discord): the model's `message_person` tool {to, text, link} sends a
  Salsa user (named by their verified email, who linked a chat in Preferences and isn't turned off)
  a message in the chat they linked last (Teams, Slack or Discord), from the run's person's agent,
  with `link` as a button. The policy decides it as
  `person.message` on the run's target (its command `to EMAIL: TEXT`, and the link on a line of its
  own), and the built-in policy holds it for the run's person (`confirm-message`): they confirm it
  in the panel, the Inbox, or their own chat. It may also name someone who isn't a Salsa
  user, at an address the admin allowed (`[teams] other_recipients`, an address or a domain):
  Salsa finds them in the organisation's Teams directory first, and the bot opens a chat with
  them. Anyone else, or someone the directory doesn't have, is refused before anything is held. It is audited (`person.messaged`, to whom and its length) and a step of the
  run. MCP clients don't have the tool: it is a run's alone.
- **When the provider can't answer** (a rate limit, an overload, a connection that failed), the
  run doesn't end: Salsa asks the provider again after a pause (the provider's `retry-after`, else
  a few seconds, growing), and the pill says **Retrying**, the status that the provider can't
  answer just now, and a step **Waiting for the provider:** what it answered and when Salsa asks
  again. The Runs view says how long it has waited for its provider. **Stop** ends it at once.
  After `[limits] run_provider_wait_s` (10 minutes by default; an admin sets it) the run fails and
  says so; a wrong key (401) or another answer that asking again can't mend fails it at once.
  The model's answer is only acted on once it has come whole, so nothing runs twice.
- **A held action asks in place:** where the policy holds one (a target tagged `prod`, by the
  built-in policy), the panel shows what it is, with **Confirm** and **Decline**. Declined, it never
  runs, and the model hears that you declined it.
- **Stop** ends the run at once, wherever it is: its session closes, its process is killed, and
  a command it was running on an SSH target is stopped there (if Salsa can't reach the target to
  stop it, the run's last line says so). A run also ends when it is done, when it fails, when it
  reaches its token budget, or when its agent is killed. **New task** starts another. You can
  have 16 runs going at once, unless an admin set another number (`[limits] runs`).
- **When the server is full:** it opens so many desktops at once (`[budget] desktops`, an admin's).
  A run started past that waits for a desktop session to end, its row says so, and it goes on by
  itself; **Stop** ends the wait. An agent of your own is told `rate_limited` and when to try again.
- **The panel stays as tall as your session,** and its steps scroll inside it: the newest step
  and a waiting Confirm are in view, and your terminal or desktop is never resized by what the
  agent does.
- **With the keyboard:** the session keeps Tab, so leave it with the escape chord
  (Ctrl+Alt+Shift+Enter by default), Tab to **Agent** and press Enter: the panel opens with the
  focus on the task. While a run goes, the focus stays on its steps: Tab reaches **Confirm** and
  **Decline**, and Shift+Tab reaches **Stop**. With the panel open, Tab from **Agent** goes into
  it before the session.
- **A run fails, and says why,** when the provider answers with something that isn't the
  Messages API's (a gateway's sign-in page, a wrong base URL): ask an admin to check the
  provider's base URL. It also fails when the model's answer was cut off at its token limit, when
  the model declined the task, or when the task outgrew the model's context window: nothing of
  that last turn is run, since a call that was cut off may be half of one.
- **Many runs at once:** the app's **Runs**, in the navigation, lists your runs on every target, those
  that need you first (a confirmation waiting, a reply the agent waits for, the agent's request for
  a person, a paused run, one whose desktop you hold), then those at work, then the ended ones; its badge counts those that
  need you. Each is a row with its state, task, targets, provider, last step and how long it has
run or waited for you; a held action says how soon it expires, or that nobody answered in time. When the agent waits for your
reply, you write it there, under what it said. From each: **Confirm** or **Decline** its held action in place (**Details**
for its own page), **Ask again** for one that nobody confirmed in time, **Watch** its desktop (and take over there),
  **Steps** (its target's agent panel; once it ended, its steps beside its recording, each step's time
  a link to that moment), **That's all: mark done** when the agent waits for your reply, and
  **Stop**, and an ended run's card says what it did (its summary); and **New task** on any of your targets
  from the same page (`run_list`, `run_create` and `run_stop` in the API). **Target** and **Also
  on** search your targets as you type a name, the ones you opened last first: with thousands of
  them, type part of a name and choose it from the list (Down and Enter, or a click); Escape
  closes the list, then puts back what was chosen. A name left in **Target** that is no target of
  yours is said there as you leave it. **Also on** adds a name you type in full as you leave it
  (or press Enter), when it is one of your targets; else it says so there, and **Start** won't
  start the run until you choose one from the list or clear the field. A connector token's
  **Targets** work the same.
- **A task across several targets:** in **Runs**, **New task** on a target and add the others
  the same task needs under **Also on** (reading a value on an SSH host and typing it into a
  desktop's application, say). The run has your roles on each of them and a session on each,
  opened as it starts; the model is told each target and what it is, uses the computer on a
  desktop (one desktop at a time: its `use_desktop` moves to another) and the shell and file
  tools on an SSH host, each call naming its target, and each step says where (`run cat code.txt
  on dev-ssh`, `… press Return on dev-vnc`). Each target's own policy and confirmations apply to
  what the agent does there. The run's card lists its sessions, each with its **Recording**; a
  desktop's has its **Watch** while it is open, and an SSH host's once the agent asks you for a
  step there (its terminal for you). The agent panel of each target's tab follows the same run,
  with **Also on** linking the others: on a desktop's tab its **Watch**, **Take over** and **Hand
  back** are that desktop's session; on an SSH host's tab, its terminal's when the agent asks you
  there. When you take a desktop over and hand it back, the agent doesn't act on the screen it
  saw before: its next action there isn't run, and it is shown the screen as you left it. Such a
  run waits as a one-target run does, on the target it names (an approval on one system while the
  others wait): its step says where (`It waits for: the approval on dev-ssh`), every one of its
  sessions closes while it sleeps, and all open again when it wakes. In the API, `run_create` takes
  `targets` (up to 8) in place of `target`, and a run's `targets` and `sessions` list them.
- **Skills: teach a task once, in writing.** **Skills**, in the navigation, lists the tasks you taught
  Salsa. **New skill** asks for its name, a description (a line), its instructions in Markdown
  (the steps, as you would write them for a colleague), the names of its inputs (`change_id
  service`: what each run fills in) and the targets it may use (none: any of yours; a name that
  isn't a target you may use is refused, so a mistyped one isn't saved). In **Runs**,
  **New task** then offers **Skill**: choose one, fill in its inputs, choose a target (only the
  skill's, when it names some) and press **Start**; words of yours in the task box are optional,
  and the agent hears them after the skill's. A skill shared with you that works only on targets
  you may not use starts no run of yours: **Skill** says so when you choose it. The model is told the skill's instructions and the
  inputs as you filled them in, and the run's card says **From the skill NAME, version N**. A
  target's agent panel offers **Skill** too, above its task box: the skills that work on that
  target, and the chosen one's inputs; the run's steps then say **It uses your skill: NAME,
  version N**. Each
  **Change** is a new version; a run keeps the version it started from. A skill is yours: others
  don't see it until an admin shares it with roles (the admin's dialog has **Shared with roles**),
  and then whoever holds one sees it and starts runs from it, but only you and an admin change or
  remove it. In the API: `skill_list`, `skill_get`, `skill_put` (`PUT /api/v1/skills/NAME`, by tag)
  and `skill_delete`, and `run_create`'s `skill` and `inputs` (`{"skill": "restart", "inputs":
  {"service": "nginx"}, "target": "dev-ssh"}`); the audit log has `skill.set` and
  `skill.removed`, and a run's `run.started` names its skill and version.
- **Or tell it in your own words.** In **New skill**, **Describe the task in your own words** and
  choose **Write the skill**: your provider's model fills in the dialog (its name, description,
  steps and inputs), and may ask up to five questions: what your words leave open, such as where
  the page is, or which invoices are the ones that matter. It doesn't guess: a question you leave
  open is one the agent asks you when a run comes to it. Answer what matters and choose **Rewrite
  the skill**. What changes is listed, and **Undo** takes it back. Nothing
  is saved until you choose **Create**.
- **Or teach it by doing it.** Open a desktop target, choose **Teach a skill** from its
  **Session menu**, and do the task once, as you always do it: a strip over the screen counts
  your steps (each click, double-click, right-click and drag, what you type, and keys such as
  `Return`, `ctrl+l` or the Windows key alone; at most 90), with **Stop** and **Cancel**. The
  scroll wheel is no step, but the next step's screen shows where you scrolled to. **Stop** opens
  **Draft a skill from what you did**, which lists the steps, a click with the part of the screen
  it was on. There:
  - say **What is this task, in your own words?**: what the screen can't show, such as how you
    choose, what you check, and when the agent should ask you;
  - **Leave out** a step that was a slip;
  - name a typed value that changes each time (`Change number`): it becomes the skill's input
    (`change_number`), which each run fills in. This time's value stands in the skill's description
    as an example, since an agent fills the inputs in from that line. An address, a sentence or a
    file's name that holds a part of the value is pointed out to the model, so that it varies too:
    check in the draft that it does;
  - untick **Secret** on what the skill should know. Everything you typed starts as a secret, and
    isn't said in the list until you untick it: tab to the first, then Space unticks it and Down
    goes to the next. Leave a password or a code ticked. Salsa doesn't untick anything itself: it
    judges by the picture whether the screen showed what you typed, and on a slow desktop it can take
    a user name that is drawn late for the password. It lists the steps the screen seems to have
    shown, each with its first letter (dots alone for a short one) and, where you clicked into the
    field, that part of the screen, and **No secrets: untick these**
    unticks exactly those. **A password that was on the screen may be among them** (typed in the
    wrong field, or with Show password on). The list then has them in full: read it, and **Make
    these Secret again** takes it back. Nothing is sent before you draft. What you typed in a ticked field isn't sent, and the skill has the agent ask
    you to sign in instead. On the screens, Salsa covers it with grey: the field you typed it in,
    for as long as that part of the page stays, and the same letters in the same size anywhere else,
    a scrolled page, a terminal's earlier line or its output included. **It misses some**: the value
    in another size or font (a heading, code, the address bar), a code of one or two characters
    outside its field, and your clicks on a keypad on the screen. We typed made-up values in the
    open on web pages and in terminals and had a model read the covered screens: 8 of the 52 browser
    screens that had shown the value still did, and none of the 90 terminal screens. **See the
    screens as they are sent** shows each one: look before you draft, and teach with a made-up value
    what must stay private.

  **Draft the skill** first looks for what you ticked on every screen (seconds for each, after a
  long demonstration; a screen it couldn't look through is covered whole), then sends the steps
  with the screens you did them on to your provider's model
  (change which, when you have several), and **Skills** opens **New skill** with the draft, the
  model's questions and the desktop as its target. Read it, answer, change
  what you need and **Create** it; it is then a skill like any other. When the model writes none
  (the provider can't be reached, or it answered in words), the dialog says why, and **Draft the
  skill** asks again. Nothing is saved before you create the skill, and a reload loses the
  draft.
- **Try it, and improve it.** **Start a task** on a skill's card opens **Runs** with the skill
  chosen. When a run of it has ended and something should be different, **Improve the skill** on
  the run's card opens the skill: say what went wrong, or nothing, and **Rewrite the skill** has the
  model read that run's inputs and what happened in it, step by step, with your words. One sentence
  from you mends most. With none, the model mends what the run shows (a form that read the date
  another way) and asks about the rest: a rule nobody told it isn't in the run. Read what changed
  and **Save** the next version. **Change** on the skill's card rewrites it the same way, with no
  run. In the API, all of these are `skill_draft` (`POST /api/v1/skill-drafts`): `steps`, `about`,
  or `skill` with `about`, `run` or both.
- **When the application changes, the skill learns from the run you put right.** A button has a new
  name, a form a new field: you tell the agent, or take the computer over and hand it back with a
  note. Once that run has ended, the agent panel and the run's card in Runs say **You
  stepped in during this run. The skill NAME can learn from it**. The skill never changes by
  itself: **Improve the skill** and **Rewrite the skill** have the model read what you told that
  run, with no more words from you, and **What changes** lists each line that is new, gone or
  moved, and a changed description, inputs or targets, before you **Save**. What you did on the
  computer isn't kept as steps, so say it in the note. It is offered when you changed what the run
  was doing: you wrote or took over unasked, or took over where the agent was stuck. An answer to
  its question isn't that, nor is coming to sign in, or for a code, a captcha or an approval it
  asked for. So a new name you gave only as an answer isn't offered: **Improve the skill** on the
  run's card has the skill learn it. In the API, the run's `skill` has `corrected`.
- **Take a change back.** **Change** lists the skill's **Earlier versions**, the newest 20. The one
  you choose fills in the fields, with what bringing it back changes; **Save** makes it a new
  version. Whoever only uses a skill doesn't see them, and a removed skill's are gone with it. In
  the API: `skill_versions` (`GET /api/v1/skills/NAME/versions`).
- **Or just ask in words.** A task started with no skill (in Runs, or a target's agent panel) is
  told your skills that work on its targets: their names, descriptions and inputs. When what you
  ask is one of them (`Restart nginx on web-1`), the agent picks it, fills its inputs from your
  words, and asks you for one you didn't say (`Which host?`: answer in **Your reply to the agent**). Then it is
  told the skill's instructions, as they are then, and follows them: a step **It uses your
  skill: restart, version 2** says so, and the run's card says **From the skill restart, version
  2**. In the API, that step is a `skill` event, and the run's `skill` names it.
- **When the server refuses to start a task** (you already have the most runs going), the panel
  says the server's reason. When a run is gone from the server (a link to a run that isn't there), the
  panel says so and shows the task box again.
- **A restart of the server keeps your runs** (a deploy, an upgrade): each run, its steps and its
  conversation are in `salsa.db`. A sleeping run goes on sleeping and checking; a run that was at
  work goes on from the model's last answer, with a step that says Salsa restarted: the actions
  of the turn the restart cut may or may not have run, so the model is told to look before it
  goes on, with the screen as it is then. An action that waited for your confirmation didn't
  run, and its confirmation is gone, even one you had just given: the step says so, the model hears that it didn't run, and sends it
  again if it still needs it, which asks you again. Nothing runs on an old confirmation. A run that was waiting for its provider asks it again. The conversation is kept without its screenshots.
  While the server is down, a run's open panel says it can't be reached; once the server answers
  again, that goes and the panel shows the steps it missed.

The run goes on if you close its tab: the tab, opened again, shows the target's newest run. A
going run's Steps in the Inbox and the Runs view opens the panel on that run, even when another
run on the same target is newer (one started while it sleeps). The
same runs are in the API, for an application of your own (`api/openapi.json`): `run_create`
(`POST /api/v1/runs` with the task, the target and the provider; [Starting it once](#starting-it-once)
says what to do when no answer comes), `run_events` (the events after
the last one you read, waiting up to 25 s for a new one: a stream of long polls), `run_stop`,
`run_decide` (`run_confirmation` says first all that the held action does), `run_message` (`POST /api/v1/runs/ID/messages` with `{"text": "…"}`: your words, at
the model's next turn; a run that is `asking` goes on with them, one that is `sleeping` wakes),
`run_ask_again` (`POST /api/v1/runs/ID/ask-again`: a person's run whose held action nobody confirmed in
time stays `waiting`, its `lapsed` saying what, since when and until when; asked again, the action
is held anew under a new confirmation. `run_decide` declines it, and a message has the run go on
without it), `run_wake` (`POST /api/v1/runs/ID/wake`: a sleeping run checks and looks now; its `wait` says what
it waits for and until when), `run_done` (`POST /api/v1/runs/ID/done`: a run that is `asking` ends
done, its `answer` its summary) and `run_list`, with a browser's sign-in. Each run's session is recorded as any
agent's is, its calls in the recording's trajectory (`salsa recording export ID --format
trajectory`), a wait's checks among them, and the audit log has `run.started`, `run.message`,
`run.lapsed` (nobody confirmed a held action in time), `run.lapse_answered` (who then asked again or
declined, and for which expired confirmation) and
`run.ended`. A restart keeps every run.

## Connecting Claude Code

1. Add Salsa as an HTTP MCP server, where Claude Code runs. **Your agents**, in your account's
   menu, has the command with your Salsa's own address. For the quick start's it is:

   ```sh
   claude mcp add --transport http salsa http://localhost:8443/mcp
   ```

   With Claude Code on another computer than Salsa, `localhost` reaches it through the quick
   start's `ssh -L`; a Salsa with a name has `https://NAME/mcp`.

   If Salsa's certificate comes from a private CA (or is `just demo`'s self-signed one, at
   `DIR/state/tls/cert.pem`), start Claude Code with `NODE_EXTRA_CA_CERTS=CA.pem`, or it never
   connects. The self-signed one is renewed at a start within 30 days of its end (it is valid
   397 days), and the file then holds the new certificate: point `NODE_EXTRA_CA_CERTS` at the
   file again, or copy it again.
2. In Claude Code, type `/mcp`, choose salsa and **Authenticate**. Your browser opens Salsa's
   consent page (sign in first if you must).
3. The consent page shows **Claude Code**, where its identity comes from (claude.ai), your
   account, and the targets it will use, as you. Because Claude Code finishes on `localhost`, the
   page warns that any program on your computer could claim to be it: allow it only if you just
   started this sign-in. Uncheck targets to narrow what it may use, then **Allow**.
4. `/mcp` lists salsa as connected. **Connected apps**, in the app's **Your agents**
   (`/app/me/agents`), lists Claude Code, and the **Inbox** lists its sessions.

5. Ask it for something: `With Salsa, how full is the disk of this-machine?`. Say **Salsa** in the task,
   or it may try its own shell on its own computer. It needn't be given a target's name:
   `session_open` with no target answers with those it may open.

**What Salsa's tools cost your agent.** The definitions of all 11 are about 13,000 tokens, but Claude Code
and Codex don't send them with every request: they show their model the tools' names or a line about Salsa, and load a tool
once it is wanted (tool search, on by default in Claude Code; `ENABLE_TOOL_SEARCH=false` turns it off). In six tasks
Claude Code loaded 4 to 6 of the 11, nearly always in one go. What costs more is each further turn, which reads the whole conversation
again, and a desktop's pictures, about 1,250 tokens each. So a task on an SSH target is cheaper than the same task
on a desktop, and `act` takes several actions at once.

An agent loop of your own that lists the tools itself sends all of them each time. Have your model's provider cache
them (Salsa's list stays the same from one request to the next), give the model only the tools your task needs, or use the
provider's own tool search.

## Connecting another MCP client

**Any client's model gets an answer's text and picture.** An answer is one or two pieces of text (a
command's output or a file's content, then a line of `key=value` pairs, or `error code=…` with what to do next) and,
from a desktop, the screen as an image. **A program that reads the answers itself** can have the same members as JSON
too, in `structuredContent`, if it asks: with `"salsa/structuredContent": true` in a request's
`_meta`, with the header `Salsa-Structured-Content: true`, or with `salsa mcp --structured`. Salsa's SDKs ask
for it. Don't ask for a model: Claude Code, VS Code and Codex give theirs the JSON in place of
the text, at two to four times the tokens, and Codex (0.180.0, December 2026) gives it no picture then.

**When you upgrade, this matters to you only if you have a program that calls Salsa's `/mcp` itself, without Salsa's
SDK, and reads `structuredContent`.** Before, every answer had it. Now such a program has to ask, in one of the
three ways above, or it finds nothing there. If you use Claude Code, VS Code, Codex or another ready-made
client, or Salsa's SDK, there is nothing to do.

The same programs should look at one more thing: `fs_read` at `/mcp` gives 20,000 bytes of a file where it gave 262,144,
unless `limit` says how many (up to 1,048,576). `truncated` in the answer is `true` when the file goes on. Salsa's new
SDKs ask for 1,048,576 by themselves; one from before the change needs the `limit`. The REST API gives as much
as before, and says `truncated` too.

**VS Code signs in as you do in Claude Code.** In a workspace's `.vscode/mcp.json`, with your Salsa's
own address:

```json
{"servers": {"salsa": {"type": "http", "url": "http://localhost:8443/mcp"}}}
```

Then **MCP: List Servers**, salsa, **Start Server**, and **Allow** in the browser it opens. It speaks
an older MCP (2025-11-25), as many clients do, and `/mcp` serves those (2025-06-18 too) their tools,
with less than Claude Code gets:

- **No question in the client.** An action that waits for your confirmation answers the model
  `approval_required`, with the page to confirm it on. You confirm there, or in your **Inbox**; the
  model waits with `wait_event` and makes the call again.
- **No live view** of a desktop in the chat.
- **A bearer token only:** the client's own sign-in, or a [connector
  token](../homelab.md#connector-tokens). An agent file's key works through `salsa mcp` alone.

A client with no page of its own for its identity needs a client ID that an admin made (**Agents**,
**Hosted clients**, **Pre-register a client**, with the address it returns to). Cursor's
documentation has a place for one (`"auth": {"CLIENT_ID": "…"}`, returning to
`http://localhost:8787/callback`). VS Code 1.142.0 was run against Salsa this way; Cursor wasn't, so
what follows is the surer way for it.

**Any client that starts its servers as programs** can start `salsa mcp`, as a service principal: an
agent with a key of its own, that acts for no person.

1. An admin adds it: **Agents**, **Add a service principal**, with a role that the targets it is to
   use admit (a connection you added yourself admits `admin`), and saves its two files into one
   folder on the machine where the client runs. `chmod 600` the key.
2. The client starts `salsa mcp --agent-file /path/to/NAME-agent.json`. For Cursor, in
   `~/.cursor/mcp.json` ([the other clients](../homelab.md#agent-hosts)):

   ```json
   {"mcpServers": {"salsa": {"command": "/path/to/salsa",
     "args": ["mcp", "--agent-file", "/path/to/NAME-agent.json"]}}}
   ```

   The quick start's `salsa` is `~/.salsa/bin/salsa`. With Docker and no `salsa` on the machine, the
   image runs it. This is the command, with the folder of the two files in place of `$PWD`:

   ```sh
   docker run --rm -i --network host --user "$(id -u)" --read-only --cap-drop ALL \
     --security-opt no-new-privileges -v "$PWD:/agent:ro" \
     merameclabs/salsa mcp --agent-file /agent/NAME-agent.json
   ```

   `--network host` lets it reach a Salsa on this machine's `localhost`.
3. When it can't open a target, its row in **Agents** has **What it needs**, which says what is
   missing.

**Codex** takes that as one line, with the agent file of step 1:

```sh
codex mcp add salsa -- /path/to/salsa mcp --agent-file /path/to/NAME-agent.json
```

Codex has approvals of its own beside Salsa's. `codex exec`, which has nobody to ask, refuses by itself every tool that
changes something: its model can open a desktop and look at it, and can't click. To leave that decision to Salsa, whose
[policy](../homelab.md#agent-policy-and-confirmations) says what a person must confirm, add a line under
`[mcp_servers.salsa]` in `~/.codex/config.toml`:

```toml
default_tools_approval_mode = "approve"
```

An action that Salsa holds then waits to be confirmed in Salsa's page, and `codex exec`'s model waits for that.
`codex exec`, with nobody to ask, declines Salsa's link to that page at once. Salsa doesn't take that for your answer: a
link declined within half a second was read by nobody, so the action stays held until you decide. This was run with
`codex exec` 0.163.0. Not tried: Codex's own window, and signing in to `/mcp` from Codex as yourself.

**From then on,** for Codex as for any agent with an agent file, as an admin in Salsa's app:

1. **Give it something to do**: `How full is the disk of server?`. It needn't be given a target's name.
2. **Confirm what is held.** With the built-in policy that is what it does on targets tagged `prod`: the
   **Inbox** shows the action, with **Confirm** under the screen it would click on. Such an agent has
   no person of its own, so an [approver](admin.md#approvers) decides, and an admin is one.
3. **Watch it** in **Live sessions**: **Watch** opens its desktop, with **Pause the agent** and **Take
   over**. Ten minutes after you signed in, that asks for your passkey again.
4. **See what it did** in **Recordings**, under its name: each command with what it printed, or the
   desktop with the agent's calls beside it. (**Runs** has only the tasks you gave Salsa's own agents.)
5. **Take its access away** in **Agents**, **Service principals**: **Kill** closes its sessions and refuses
   its calls until you **Lift the kill**; **Remove**, in the row's **⋯** menu, ends it for good.

## Giving an agent a task

Salsa's MCP server has eleven tools for the model (a host that shows MCP Apps gets two more, for
its live view alone):

- `session_open`: opens a session on a target by name; on a VNC or RDP desktop it returns the
  screen as an image. Its `handle` names the session in every other call.
- `shell_run`: runs a command on an SSH target, and waits for it a while; a long one becomes a job.
- `shell_write`: writes input, an end of file or a signal to a running job, and reads its output.
- `fs_read`: reads a file, or part of one: 20,000 bytes (about 5,000 tokens) unless `limit` asks for more, up to
  1 MiB. Where the file goes on, the answer says so and from which `offset` to read on.
- `fs_write`: creates, replaces or edits a file (`edit` with `old_string` and `new_string`), with
  `if_match` naming the content it expects (`absent`, or the sha256 `fs_read` gave).
- `wait_event`: waits for a job's output or end, a confirmation, or the lease's return.
- `observe`: looks at a desktop's screen, all of it or a region.
- `act`: clicks, types, scrolls, drags and presses keys on a desktop, then looks again. To replace
  what a field holds, click it, press `ctrl+a` and type: in many Windows fields a triple click
  selects nothing, and the text joins what was there. Over RDP to Windows, Salsa refuses a triple
  click with typing or Backspace right after it, before any of it is sent, and says this.
- `request_human`: asks you to take the session over for what the agent must not or can't do (a
  sign-in, a second factor, a CAPTCHA, an approval); the session pauses until you hand it back,
  or until the request runs out with no one taking it (ten minutes, unless the agent says) while
  its own pause still holds. If you had paused the session before the agent asked, it stays
  paused until you hand it back.
- `annotate`: draws on your view of a desktop, never on the desktop itself: it points at, boxes
  or circles part of the screen, or leaves a note, to show you where to look or what to do, even
  while you hold the session. Each mark says it is the agent's, with its words as the agent's;
  its X dismisses it on your view (Tab reaches the X's before the desktop). Marks go after 30 seconds unless the agent says otherwise, when
  it clears them, or when the session closes. A policy can forbid them (the action `annotate`).
  The session's recording keeps them: its player draws each from its time to its end, and lists
  it beside the calls; the trajectory export has a line for each. Your dismissal isn't recorded.
- `session_close`: closes a session.

**The same call twice** within 2 seconds is taken for a retry, by a client that lost the answer: it runs once, and
the second answer has `replayed=true` (an `act`'s also says that nothing ran). An agent that means it twice (Tab, and Tab again) puts both in one `act`, or
passes the `step` of the last answer.

Ask in plain words, and name the targets and absolute paths:

> Use only the salsa MCP tools. On dev-ssh, run `uname -a`, then create /srv/notes/todo.txt
> holding the line `draft`, and change `draft` to `final` with an edit. On dev-vnc, click into
> the terminal at the top left and run `echo hello`, looking at the screen after each step.

Jobs and files need an SSH target; desktops are driven with `observe` and `act`
([Agents on desktops](../homelab.md#agents-on-desktops)).

## Tasks from your own program

A program gives tasks to the agents Salsa runs with the Python SDK or the TypeScript one, and gets
each one's result:

```python
from salsa_sdk import Salsa

with Salsa() as salsa:
    run = salsa.start_run("Which version of Firefox is installed here?", target="desk-1")
    print(run.result(on_question=input))
```

Each of Salsa's releases has both SDKs: [Python's](../../sdk/python/README.md#install) installs with
`pip`, and [TypeScript's](../../web/packages/sdk/README.md#install) with `npm`.

It signs in with an agent file (`$SALSA_AGENT_FILE`): an admin's **Agents**, **Add a service
principal** downloads one. From a shell on the server, `salsa principal keygen` and `salsa principal
add` make one ([step 7](../homelab.md)); after the quick start, run `export
SALSA_STATE_DIR=~/.salsa/state` first, so that they reach the server's own store.

Four things have to be there before the first line works: the principal, the target, a role that both
have, and an [LLM provider](admin.md#llm-providers) that one of its roles may use. On the server,

```sh
salsa principal check ci --target desk-1
```

says which are, and for each that is missing what to do about it, in the order to do it:

```text
principal  ok       ci, whose key is EqGWOTYF4z_FE_WDpgrlVHFvFMQfEiGuUWcbaq8pV0o
target     ok       desk-1
role       missing  ci has ops, and desk-1 admits desks. Give ci a role it admits, and with it all else that role may use: salsa principal grant ci desks
provider   missing  no LLM provider is set up, which only the tasks it gives Salsa's agents need. In the app: Agents, LLM providers. Here, with its API key on stdin: salsa provider set NAME --kind KIND --model MODEL --role ops
```

It exits 0 once nothing is missing. In the app, **What it needs** in the principal's row, under
**Agents**, says the same, with a button to each mend. The program itself hears less: a refusal says that it may not use
the target, its own roles, and that command for its admin, and never whether the target is there.

`result` waits for the end, through restarts and dropped connections;
its handlers answer the agent's questions and decide the actions the policy holds. The task shows
in the app as any other. Each SDK's README ([Python](../../sdk/python/README.md),
[TypeScript](../../web/packages/sdk/README.md)) has the rest, and `examples/task.py` and
`examples/task.ts` are whole programs.

**Its recording.** Each session a run opened is recorded. `run.info["sessions"]` lists them (in
TypeScript, `run.info.sessions`), each with its `recording`, an id: `salsa.api.recording_get(id)`
says how long it is, `salsa.api.recording_cast(id)` is a terminal's as an asciicast, which
`asciinema play` plays, and `salsa.api.recording_records(id)` is any session's in Salsa's own
format, which `<salsa-player>` draws in a page of yours
([Recordings](embedding.md#recordings)). In TypeScript the names are `recordingGet`,
`recordingCast` and `recordingRecords`. A person opens the same recording in the app, at
`/app/recordings/ID`.

### From another language, or curl

The same is six REST operations of `api/openapi.json`: `run_create`, `run_events` (which waits for
what is new), `run_message`, `run_decide`, `run_done` and `run_stop`. Each request is signed with the
principal's key. `salsa headers METHOD URL` prints the two headers of one request for curl's
`-H @-`; the `salsa` binary of a release runs on any Linux computer, with no server there. This is a
whole task with curl and jq (`sdk/curl/task.sh`):

```sh
SALSA=$(jq -r .url "$SALSA_AGENT_FILE")
# A certificate of the server's own, if the agent file names one, as a path beside the file.
ca=$(jq -r '.ca_file // empty' "$SALSA_AGENT_FILE")
[[ -z $ca || $ca == /* ]] || ca=$(dirname "$SALSA_AGENT_FILE")/$ca

call() { # METHOD PATH [JSON]: one request of the API; its answer, or its error and a failure: 2 if none came
  local answer
  if answer=$(salsa headers "$1" "$SALSA/api/v1$2" |
    curl -s --fail-with-body ${ca:+--cacert "$ca"} -X "$1" -H @- ${3:+--json "$3"} "$SALSA/api/v1$2"); then
    printf '%s\n' "$answer"
  else
    jq -r '"\(.code): \(.detail)"' <<<"${answer:-$NO_ANSWER}" >&2
    [[ -n $answer ]] && return 1 || return 2
  fi
}
NO_ANSWER="{\"code\": \"unreachable\", \"detail\": \"$SALSA doesn't answer\"}"

# With a key of its own, the start sent again after an answer that never came is the same run.
task=$(jq -n --arg target "$1" --arg task "$2" --arg start_key "task-$(date +%s)-$RANDOM$RANDOM" '{$target, $task, $start_key}')
run=$(call POST /runs "$task") || {
  (($? == 2)) || exit 1
  sleep 2
  run=$(call POST /runs "$task")
}
run=/runs/$(jq -r .id <<<"$run")
after=
while true; do
  # The answer comes as soon as something is new, or after 20 s with nothing.
  news=$(call GET "$run/events?${after:+after=$after&}wait_ms=20000")
  jq -r '.events[] | "  \(.kind): \(.text)"' <<<"$news"
  after=$(jq .after <<<"$news")
  case $(jq -r .run.state <<<"$news") in
    asking)
      jq -r '.run.answer' <<<"$news"
      read -rp '> ' reply
      call POST "$run/messages" "$(jq -n --arg text "$reply" '{$text}')" >/dev/null
      ;;
    waiting)
      read -rp 'Let it? [y/N] ' reply
      [[ $reply == y ]] && decision=confirm || decision=decline
      call POST "$run/confirmations/$(jq -r .run.waiting <<<"$news")" "{\"decision\": \"$decision\"}" >/dev/null
      ;;
    done | failed | stopped | budget | killed)
      # Its last event is `ended`, whose text is the result, or why there is none.
      jq -r '.events[-1].text' <<<"$news"
      jq -r '.run.sessions[] | "recording: \(.recording)"' <<<"$news" >&2
      break
      ;;
  esac
done
```

#### Starting it once

An answer can get lost on its way: the network breaks, a proxy gives up, the server restarts. Then
nobody knows whether the run started. Send a `start_key` with the start, any name of your own that is
new for each task (1 to 128 letters, digits, `.`, `_`, `:` and `-`), and send the same request again:

- **201** is a run started now; **200** is the run that an earlier request with this key started, as
  it is now, ended or not. Either way there is one run, on any node and after a restart.
- **409** `precondition_failed` is a key already used for something else (another task, target or
  provider); it names that run.
- **400** naming `/start_key` is a Salsa from before keys, as one node of a cluster may be while it is
  upgraded. It started nothing. If no earlier request with the key went unanswered, send it without the
  key; otherwise look in `run_list` first.

A key is yours alone and is kept as long as its run. The app sends one with every Start, so Start
pressed again after no answer never runs a task twice. The SDKs send one too and try again by themselves
for half a minute; give `start_run` a `start_key` of your own (`startKey` in TypeScript) when your
program may itself be stopped and run again.

A program of yours signs for itself: it gets an access token from `POST /oauth/token` with the
client's assertion (RFC 7523), and sends each request with `Authorization: DPoP TOKEN` and a `DPoP`
proof of its own (RFC 9449, ES256). `sdk/python/src/salsa_sdk/_http.py` does all of it in one file.

### Being told when a run needs a person, or ended

A program that waits in `result` needs nothing more. One that starts a run and goes on with other
work can be told, by a request to an address of its own. The server's operator names the address in
`salsa.toml`:

```toml
[[webhook]]
principal = "portal"                       # the service principal whose runs these are
url = "https://portal.example.com/salsa"   # https, or http to this machine's own loopback
secret_file = "portal-webhook"             # a file with a secret both of you hold
```

`(umask 077; echo "whsec_$(openssl rand -base64 32)" > portal-webhook)` makes the secret. Salsa reads
the file at its start, so restart it after a change. Nobody sets an address through the API or in
the app: Salsa calls only what its operator wrote.

Each message is a `POST` of JSON:

- **`run.needs_person`:** `data` has the `run`, its `target`, and `need`: `reply` (its agent asks you
  something: `run_message` answers it), `confirm` (an action waits for your decision: `approval` is
  what `run_decide` takes), `approver` (an action waits for an approver, not for you: `url` is its
  page) or `request` (its agent asks a person to take over the session `handle`, for a sign-in,
  say).
- **`run.state`:** the run ended, and `state` says how: `done`, `failed`, `stopped`, `budget` or
  `killed`. With `done`, `unfinished: true` says that the run's last change failed though its agent
  says it is done, as **Unfinished** does in the app: `failed_step` of the run (`run_list`) has the
  step, with `unanswered: true` when it was never done because nobody confirmed it in time. Otherwise it is `false`; so it is for a run that ended before your server was updated to a
  version that says it, where it means that Salsa didn't record it, not that nothing failed.
- **`events.missed`:** your program was away for more than a day, or for more than 256 events, and
  Salsa gave some up: read your runs again (`run_list`). It comes before the messages after the gap.
- **`server.disk`:** only with `server = true` in the table: the disk with a node's recordings is
  nearly full, or full within two days at its pace. `data` has the `node`, `free_bytes`,
  `total_bytes` and `full_in_hours`, and its `url` is an admin's Operations page
  ([when it comes](operator.md#before-the-disk-is-full)).

`url` is where to read the rest, as the principal. A message has ids and states alone: no task, no
word of the agent's, no command and no picture, so that nothing of the desktop passes through a
receiver's logs.

**Check each one before you believe it.** Salsa signs as [Standard
Webhooks](https://www.standardwebhooks.com) has it, so its libraries check the messages too. With
the SDK (`sdk/python/examples/webhook.py`; in TypeScript, `web/packages/sdk/examples/webhook.ts`):

```python
import sys
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path

from salsa_sdk import SalsaError, read_webhook

port, secret_file = sys.argv[1:]
secret = Path(secret_file).read_text()
seen = set()


class Receiver(BaseHTTPRequestHandler):
    def do_POST(self):
        body = self.rfile.read(int(self.headers["Content-Length"]))
        try:
            message = read_webhook(body, dict(self.headers), secret)
        except SalsaError as e:
            self.send_error(401, str(e))
            return
        # The receipt first, then the work: Salsa waits 10 seconds, then sends it again.
        self.send_response(204)
        self.end_headers()
        if self.headers["webhook-id"] in seen:
            return
        seen.add(self.headers["webhook-id"])
        data = message["data"]
        what = data.get("need") or data.get("state") or "read the runs again"
        # Done, its agent says, but its last change failed: look at it before you go by it.
        what += " unfinished" if data.get("unfinished") else ""
        print(message["type"], data.get("run"), what, flush=True)

    def log_message(self, *args):
        pass


HTTPServer(("127.0.0.1", int(port)), Receiver).serve_forever()
```

Answer with a 2xx status within 10 seconds. Anything else, and Salsa sends it again, after 1 second,
then 2, up to every 30, for a day, and the later ones wait behind it. So a message may come twice:
its `webhook-id` is then the same. The log says `webhook failing` with the reason, once, and `webhook
resumed`. After a restart of Salsa, it goes on from the last one you took.

**When the principal goes.** Killed (`salsa agent kill`, or Agents' access in the app), its runs end
`killed`, and you are told of each. Removed, its webhook sends nothing more from that moment, not even
what waited, and the log says once that no service principal has the name. The table names it, so a
principal added later under the same name is told of its own runs there: take the table out of the
config with the principal.

A program with no address Salsa can reach asks instead: `run_events` for one run, or, for a principal
that the server's `[embed]` names, [the events stream](embedding.md#following-what-happens-the-events-stream)
for all of them.

## Your own agent loop: the Python SDK

If you write your own computer-use loop with Anthropic's, OpenAI's or Google's API, the Python
SDK in `sdk/python` points it at a Salsa desktop
([its README](../../sdk/python/README.md); `pip install "./sdk/python[anthropic]"`, or
`[openai]`, `[gemini]`). Each adapter turns the model's computer calls into Salsa's own `act`,
the one MCP hosts use, so you watch and steer the session as any other:

- **Claude** (`ClaudeComputer`): the computer toolset, or the older `computer_20251124` tool; old
  screenshots are cleared by the API, never pruned from the history.
- **OpenAI** (`computer_tool`, `SalsaMCPServer`): an Agents SDK `Computer` for the desktop, and
  Salsa's shell and file tools as its MCP server. The Agents SDK names every screenshot
  `image/png`, a busy screen's JPEG too, and OpenAI reads it all the same (checked on gpt-6.2-sol,
  December 2026), so the adapter needs no loop of its own for it.
- **Gemini** (`GeminiComputer`): the Interactions API's computer use, desktop environment.

`sdk/python/examples/` has a loop for each (`claude_desktop.py --target dev-vnc 'TASK'`). The SDK
signs in with an agent file, as `salsa exec` does: beside `salsa serve --dev`, its dev agent
(`dev-agent.json` in the state directory), which acts for you; otherwise a service principal's.

With `--dev`'s agent, the app's **Inbox** lists the session: **Watch** shows the model
working, **Pause the agent** and **Take over** stop it before its next turn runs (the loop says it waits;
once you **Hand back**, Claude and Gemini are told their turn didn't run and see the screen again,
and OpenAI's model, whose tool takes only a screenshot back, sees the screen again), and an
action the model flags (an OpenAI safety check, a Gemini `require_confirmation`) waits in
**Confirmations** until you **Confirm** or **Decline** it. A flagged OpenAI action you confirm
while you have the session paused doesn't run, so its loop stops instead of telling OpenAI the
check was acknowledged. A service principal acts for no person,
so its flagged actions wait for an approver (a person with a role of `[admin] approver_roles`, or
an admin: [Approvers](admin.md#approvers)), who confirms them in their Inbox; the page doesn't show
its sessions.

**From TypeScript,** `@salsa/sdk` ([its README](../../web/packages/sdk/README.md)) is the same SDK on
Node, without the vendors' adapters: your loop calls the model, and `Salsa.connect()` signs in with
the same agent file, `salsa.api` and `salsa.mcp` reach Salsa, and a `Desktop`'s acts wait for your
confirmations and your hand-back as the Python SDK's do. Each release has its tarball, which a
project installs beside `@salsa/api`'s; `node web/packages/sdk/examples/desktop.ts`, beside
`just dev-ssh`, runs a job on dev-ssh and types into dev-vnc's terminal.

## Sandboxes

An agent that makes its own machine (an E2B desktop, say) opens it through Salsa, and you watch
and take it over as on any target. The server's `[sandboxes]` lists where sandboxes may be
([WebSocket targets and sandboxes](../homelab.md#websocket-targets-and-sandboxes)); without it,
agents can open none (`target_denied`).

- **For one session:** `session_open` with `ephemeral` in place of `target`: its `kind` and
  `url`, such as an E2B desktop's noVNC relay:

  ```json
  {"open_key": "e2b-1", "ephemeral": {"kind": "vnc", "url": "wss://6080-SANDBOXID.e2b.app/websockify"}}
  ```

  Salsa registers an `sbx-…` target for it, and removes it when the session ends (or at its
  `ttl_ms`, an hour by default). An `ephemeral` carries no secret, so it suits a sandbox with
  public traffic and no VNC password. It is a hosted app's only way (Claude Code or
  claude.ai over OAuth), and an app whose grant names targets has none.
- **A private sandbox** (E2B's `allowPublicTraffic: false`) wants its traffic access token in
  every request: register it over REST first, with the token as a header, then open it by name.
  Salsa's REST API takes `--dev`'s agent and service principals (an agent file), not hosted apps,
  so a hosted app can't open a private sandbox or one with a VNC password.

  ```
  POST /api/v1/targets
  {"name": "sbx-e2b-1", "kind": "vnc", "url": "wss://6080-SANDBOXID.e2b.app/websockify",
   "headers": {"e2b-traffic-access-token": "…"}, "password": "…", "ttl_ms": 3600000}
  ```

  The token and password stay in Salsa's memory only, and `DELETE /api/v1/targets/sbx-e2b-1`
  removes it. From a shell, `salsa sandbox add` does the same as the agent file's principal, and
  reads each value from stdin, so a coding agent pipes it from a variable and the token never
  enters its command line or its model's context:

  ```sh
  printf '%s\n' "$E2B_TOKEN" | salsa sandbox add sbx-e2b-1 --kind vnc \
    --url wss://6080-SANDBOXID.e2b.app/websockify --header e2b-traffic-access-token
  salsa sandbox remove sbx-e2b-1
  ```

  One line per `--header`, in their order, then one for `--password`. Only its principal, the
  one that registered it, sees it (under `--dev`, the agent and the page are both `dev`, so the
  page lists it too).
- **An SSH sandbox** (E2B's recipe: `websocat -b --exit-on-eof ws-l:0.0.0.0:8081
  tcp:127.0.0.1:22` in the sandbox, reached at `wss://8081-SANDBOXID.e2b.app/`) also needs its
  `user` and `host_key_sha256`, and a `name` known in advance: its sshd must trust Salsa's user
  CA for the principal `NAME/USER`. Registering it answers both (`principal`, `user_ca`); a
  login it refuses says so.
- **Suspend and resume:** any agent session with no call for its `idle_ttl_ms` (ten minutes by
  default), while the agent holds it and no one watches it (a host's live view counts),
  suspends: it drops its connection and keeps its handle, and its jobs keep running. The next
  call reconnects it, and its MCP result ends `resumed=true` (over REST, the first success
  carries the header `Salsa-Resumed: true`); the agent looks again before it acts on a desktop
  (an `act` on an older screen is `stale_observation`). Watch reconnects it too. One suspended
  for a day ends. A session whose connection is lost (its sandbox paused by its provider, its
  target restarted) suspends the same way, at once: a call that was waiting on it answers
  `target_unavailable`, and the next call reconnects it, or answers `target_unavailable` while
  the target is still away.
- **One desktop at a time on Windows:** Windows gives an account one desktop, so a second sign-in
  over RDP ends the first. When someone else signs in to the account of an agent's session, the
  session suspends and pauses, asking for a person (`request.kind` `other`): the agent's calls
  answer `paused` until the person hands it back, and the next one signs in again. Salsa's own runs
  take turns instead: one started while another run has the target's desktop opens it when that one
  ends, and its steps say what it waits for (runs on different nodes of a cluster don't see each
  other). For agents that work at the same time, add a target for each, with an account of its own.

## Confirmations

The built-in policy lets an agent do whatever its person may, and holds its commands, sudo, job
input and file writes, and on desktops its pointer and keyboard, on targets tagged `prod`, until
that person confirms ([Agent policy and confirmations](../homelab.md#agent-policy-and-confirmations)).

- A held call answers the tool error `approval_required`, with the approval's id and a URL. Claude
  Code shows the URL and waits; an agent can call `wait_event` with the approval's id.
- The URL opens that confirmation in the app (`/app/confirmations/ap-…`; signed out, through
  sign-in and back): what the agent wants to do and why, the screen for a desktop action, and when
  it expires, with **Confirm** and **Decline**. Opened again later, it says whether it was
  answered, used or expired.
- A client that asks with a form of its own (MCP's form elicitation) gets all of what is held in the
  form's message; over 8,000 characters it gets `approval_required` and the URL instead, as nobody
  should confirm what they can't read.
- The app's **Inbox**, in its navigation, counts the calls waiting for you wherever you are in the
  app, and lists each: the agent, the action, the target and the command (or a desktop action's
  screen, with a numbered mark where it acts), in the agent's own words why, and the model's
  safety checks. **Confirm** lets that one call run when the agent makes it again; **Decline**
  refuses it. The API has them as `approval_list`, `approval_get`, `approval_decide` and
  `approval_screen`.

## Watching and taking over

The app's **Inbox** lists each of your agents' live sessions, with what it is and who is in
control.

- **Watch** opens the session in a workspace tab of its own: a desktop live, with the agent's
  pointer, or a terminal job's output. A bar says `The agent is in control.`
- **What the agent does shows as it goes:** a ripple at each click, a drag's path, a scroll's
  direction, a chip for each key or chord (`Ctrl+S`) and for typing (`typed 5 characters`: never
  the text, nor a `type_secret`'s, which is `typed a secret`). **Follow along** in the bar slows
  the agent while any watcher has it on: each click, press, drag or scroll (and a `type_secret`'s
  click) shows its spot first and goes 600 ms later, so an `act` of several takes that much longer
  each. Nothing is refused, and the act's settle and screen are as without it.
- **Take over** gives that tab the keyboard and pointer (`You are in control.`). The agent's calls
  on the session then fail with `control_revoked`. On a desktop, a click or a key on it does the
  same (that click or key isn't sent), and Escape twice pauses the agent, unless the person turned
  that off in Preferences.
- **Pause the agent** stops the agent without taking control: its acting calls fail with `paused`, and its
  reads go on.
- **Hand back** returns control. An agent that got `control_revoked` or `paused` calls
  `wait_event` with only the session's handle, which answers `lease_returned` with what the person
  did (whether they took control, and how many keys and clicks, never which; nothing, when the
  agent's own request ran out with no one taking it), the state of its request if it made one,
  the screen, and a new step: the agent's old steps no longer work, so it looks again before it
  acts.
- **When the policy asks for a watcher** (a permit annotated `@require_observer`, in the
  operator's policy), the calls it names fail with `observer_required` until the session's Watch
  tab is open and in view, and again once you put it behind another tab or close it. You needn't
  take over: watching is enough. A shell session is watched through one of its terminal jobs.
- **Over REST** (a service principal's agent, or `--dev`'s), the same wait is `POST
  /api/v1/sessions/HANDLE/wait` (`wait_event`, with no step: REST's acts take none), and an
  agent asks for a person with `POST /api/v1/sessions/HANDLE/request-human` (`request_human`,
  `{"kind": "login", "reason": "…"}`). The Python SDK has both: `salsa.api.wait_event` and
  `salsa.api.request_human`.

The **Inbox** lists them under its confirmations, each with who is in control and the agent's
request for a person (`agent_session_list` in the API). A session you watch (its tab, from the Inbox's **Watch**,
**Watch its screen** or a link to
`/app/sessions/HANDLE?kind=desktop`) has the same bar: who is in control, with **Pause the agent**,
**Take over** and **Hand back**, and the agent's request for a person under it, in Salsa's words
and then the agent's own, shown as text; the tab says `needs you` while the request is open. The
API's `agent_session_lease` (`POST /api/v1/me/agent-sessions/{handle}/lease`) does the same for
your own code.

[Watching and taking over](../homelab.md#watching-and-taking-over) has the details.

## Stopping an agent

- **Kill** in the app's **Your agents** (`/app/me/agents`) stops an agent at once: its calls are
  refused (`agent_killed`), its sessions close and its jobs on targets stop. **Lift the kill**
  undoes it; nothing restarts.
- An agent with an agent file (`salsa mcp`, `salsa exec`) isn't there, as it acts for no person: an admin
  has its **Kill** in **Agents**, **Service principals**, with **Remove** in the row's **⋯** menu.
- On the Salsa host, an administrator stops any agent by its id with `salsa agent kill ID`
  (and `salsa agent lift ID`).
- **Revoke** in Connected apps ends an app's access: its tokens are refused at their next request
  and its sessions close. It must be allowed again to come back.

See [Stopping agents and limiting them](../homelab.md#stopping-agents-and-limiting-them).

## What is recorded

Every agent session is recorded, as every person's is: each call and the reply the agent got,
byte for byte (all but a live view's `live_view_ticket` calls, whose replies hold a ticket), its
jobs' output, and on a desktop the images it was sent. The app's **Recordings**
(`/app/recordings`) lists yours, with each one's kind (Terminal, Agent or Desktop) and who opened
it, and a recording's page plays a terminal session's as a transcript, each command and what it
printed, and a desktop session's in the desktop player, with the agent's calls beside the desktop.
The audit log (`salsa audit list` on the host) has who allowed which app (`consent.granted`),
each session opened and closed, each policy decision (`policy.decided`), each confirmation
(`approval.decided`), each change of a session's lease (`session.lease`: a pause, take-over or
hand-back, and an agent's own request for a person and its expiry), each such request with its
reason (`session.human_request`), and each kill
([Recordings](../homelab.md#recordings)).

When the server's operator has named an OpenTelemetry collector, each call is also a span there
(`execute_tool shell_run`), with the tool, the session and how it ended, and never its arguments
or its result. Send your trace context with a call and its span is a child of yours, in your
trace: the `traceparent` header on a REST call, `params._meta.traceparent` on an MCP one (where a
traced MCP client puts it). Without one, a run's calls are one trace
([Telemetry and flight records](operator.md#telemetry-and-flight-records)).

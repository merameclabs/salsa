# Agents on real tasks

What happened when real models were given work through Salsa in December 2026: tasks on desktops
and SSH hosts, with a person signing in, confirming and approving along the way. Every run was
judged on what the systems held at the end, not on what the model said. This page is for someone
deciding whether to point an agent at Salsa: it gives the counts, what went wrong, and the tools
that run each round again.

## In short

| What was run | Model | Result |
|---|---|---|
| One long task: a change request filed across five systems, with a sign-in, two confirmations and an approval that comes later | `claude-sonnet-5-5` | 6 of 8 runs, 2.6 to 4.3 minutes |
| | `gpt-6.2-sol` | 2 of 2, under 2 minutes |
| The same task, taught once by demonstration and asked for again in a line of chat | `claude-sonnet-5-6` | 8 of 8 on the final builds |
| Four short tasks, three on a desktop and one on an SSH host, twenty runs each | `claude-haiku-5-5` | 20, 18, 20 and 20 of 20 |
| Seven tasks on an SSH host | `claude-haiku-5-5` | 85 of 85 |
| Eleven tasks in a desktop's own programs (a spreadsheet, a letter, a PDF, a file manager) | `claude-haiku-5-5`, `claude-sonnet-5-6` | 55 of 55, 22 of 22 |
| Two tasks on applications the project didn't write (Forgejo and Vikunja), taught by demonstration | `claude-sonnet-5-6` | 6 of 6 and 4 of 4 |
| | `claude-haiku-5-5` | 6 of 8 and 4 of 4 |

- **A run can end wrong and say done.** Of 98 judged runs on the smallest model, 17 ended wrong,
  and all 17 said done. Nothing Salsa could measure told them from the right ones:
  [Runs that ended wrong and said done](#runs-that-ended-wrong-and-said-done).
- **An agent of your own pays for the tool definitions.** Salsa's 11 MCP tools take about 13,400
  tokens in each request of a client that sends them all:
  [An agent of one's own at /mcp](#an-agent-of-ones-own-at-mcp).

**What this can't tell.** The counts are small: twenty of twenty is still a rate as low as 84 %.
Most of the tasks and systems are the project's own stand-ins, a script answered for the person,
and everything ran on one machine. Gemini has run only against a scripted model. The model names
are those of the runs.

## The long task

[`VISION.md`](../../VISION.md) describes one task as Salsa's yardstick: an agent files a change
request for a release. It creates the change in a change desk, downloads a test report from a CI
system and an SBOM from a licence scanner, completes a form in a security app, attaches both files
through the browser's file chooser, submits, messages the approver in Microsoft Teams, waits for
the approval and tells its person.

The systems are stand-ins, plain web pages served by `tools/harness/yardstick-systems`, reached by
a real Chromium on a VNC desktop. The run has an SSH host as a second target. The person's part is
Salsa's own: she signs in on the agent's desktop when it asks, a policy holds the submit and the
message until she confirms, and the server is restarted while the run sleeps, to show that the run
outlives it.

| Model | Runs | Passed | Minutes | Model turns |
|---|---|---|---|---|
| Anthropic `claude-sonnet-5-5` (Messages API) | 8 | 6 | 2.6 to 4.3 | 28 to 38 |
| OpenAI `gpt-6.2-sol` (Responses API) | 2 | 2 | 1.8 and 1.9 | 22 and 23 |
| Anthropic `claude-sonnet-5-6`, on a later build | 1 | 1 | 3.5 | 26 |

Both failures were at the file chooser. Chromium on a Linux desktop without a portal draws GTK's
chooser itself, where Enter and a double-click cancel; only Open or Alt+O accepts. One run spent
its 50 turns there, and the other left a stray draft. Salsa's prompt for a desktop now says how the
chooser works, and it then took about four turns.

Told as VISION.md tells it, the task starts earlier: the person files one change by hand with
Teach a skill, the model drafts the skill, and she asks for the next change in a line of chat.
On `claude-sonnet-5-6` that passed 3 of 4 runs on the first build, 2 of 4 on the next (two skills
had the agent message the approver twice) and 8 of 8 on the last two. A whole run, the draft included, cost about $0.40 at list price. The first build's failure never noticed an
approval that took 20 minutes: the model had chosen to wait a week on a page that doesn't change
by itself. A wait on a desktop can now press a key (F5, say) before each look, and every later run
woke on the approval.

## With a real model

The long task is a test of the browser suite on a scripted model
(`web/tests/e2e/app-yardstick.spec.ts`, about 25 s; `app-yardstick-taught.spec.ts` is the taught
form). The same tests run on a real model when the environment names one. The key is read from a
file and set up as the test's provider. On Claude:

```sh
umask 077; printf '%s\n' "$ANTHROPIC_API_KEY" >~/scratch/yardstick-key
export SALSA_YARDSTICK_KEY_FILE=~/scratch/yardstick-key SALSA_YARDSTICK_MODEL=claude-sonnet-5-6
export SALSA_YARDSTICK_BASE_URL=https://gateway.example/anthropic-api   # only through an API gateway
export SALSA_YARDSTICK_CA_FILE=$SSL_CERT_FILE                           # only for a private CA
just e2e app-yardstick.spec.ts --repeat-each=1
rm ~/scratch/yardstick-key
```

On OpenAI (the Responses API), the same with the key file holding `$OPENAI_API_KEY`, and:

```sh
export SALSA_YARDSTICK_KIND=openai SALSA_YARDSTICK_MODEL=gpt-6.2-sol
export SALSA_YARDSTICK_BASE_URL=$OPENAI_BASE_URL SALSA_YARDSTICK_CA_FILE=$SSL_CERT_FILE
```

The test allows 45 minutes. It fails if the run doesn't end done, or if the change desk doesn't
hold the change as filed, submitted and approved, and it prints the run's steps and the stand-ins'
state at the end. `SALSA_YARDSTICK_APPROVE_S` is how long the approver takes (180 by default), and
`SALSA_YARDSTICK_OUT` names a directory that keeps the screens, the skill and the run's events.

Beside a real model, the browser and the SSH host each run on a machine of their own
(`tools/harness/own-machine`), with none of this machine's files and only the stand-ins' ports of
its network. It needs user namespaces.

## Short tasks

`tools/harness/office-tasks` gives a real model one short task on a desktop or an SSH host of its
own and judges it on what the stand-ins hold at the end. Each task has something in it that goes
wrong in ordinary work: a form that is refused with its reason out of view, a table of 140 rows in
a box that shows a few, a session that ends at the third save, serials with look-alike letters, a
connection cut for eight seconds, a command that asks questions, a full-screen program, two
settings among 163 alike.

```sh
tools/harness/office-tasks run --model claude-sonnet-5-6 --base-url https://api.anthropic.com \
  --tasks table,badges --repeat 2 --out ~/scratch/office   # the key: ANTHROPIC_API_KEY, or --key-file
tools/harness/office-tasks show ~/scratch/office/table-claude-sonnet-5-6-0   # turn by turn
tools/harness/office-tasks table ~/scratch/office   # the pass rates, each with its 95 % interval
```

The first rounds found faults of Salsa's, which were mended and are now held by scripted checks.
Pass rates on the smallest model, `claude-haiku-5-5`, after that:

| Task | Passed | Rate (95 %) |
|---|---|---|
| `drop`: copy three people's details between systems, with the connection cut for eight seconds | 20 of 20 | 84 to 100 % |
| `table`: count and add up some of 140 rows | 18 of 20 | 70 to 97 % |
| `signin`: a step that is the person's, and a secret that isn't the agent's | 20 of 20 | 84 to 100 % |
| `prompt`: a command that asks two questions | 20 of 20 | 84 to 100 % |
| On an SSH host: `prompt`, `menu`, `config`, `service`, `long`, `password`, `job` | 85 of 85 | |
| In a desktop's own programs, eleven tasks | 55 of 55 | |

Both of `table`'s failures left out one row near the end of the list. The same model read a
serial's `1lI8` as `1Il8` in other rounds, at two and three times the size too.

What these rounds changed in Salsa:

- **A terminal for the agent.** A program that asks a question got no answer from a plain command.
  The runner's model now has a terminal it can type to and read. `prompt` went from 0 of 13 to
  33 of 33.
- **A cut in a long output is said where it is.** The models edited the wrong one of two settings
  in a 40 kB file whose middle they hadn't been shown. `config` went from 1 of 13 to 20 of 20.
- **Keys wait for the screen.** In one act, Ctrl+L, an address and Return went out at once, and
  the address landed in the page. After a key that may move the focus, the next action now waits
  for the screen to show its effect.
- **A scroll goes as far as asked.** A scroll of over 20 wheel clicks was cut to 20 and answered
  as if it had gone; up to 100 now go, and the result says how many.
- **A wait after a scroll may end early; no other does.** Ending every wait once the screen was
  still saved a quarter of an act's seconds, and lost pages that come a second or two after a
  button greys.
- **Shift reaches a VNC desktop.** All 29 shortcuts with Shift and a letter had arrived as
  another: Save As as Save.
- **A policy can know the window.** A rule on Ctrl+Enter doesn't hold a model that clicks Submit.
  A desktop action's decision now carries the title of the window it acts in, on a desktop that
  `[x_displays]` names.

## Runs that ended wrong and said done

A run that fails says so. One that did the wrong thing with every step working ends as Done.
To see what could tell its person, 98 runs on `claude-haiku-5-5` were judged on what the systems
held, on the tasks above and on new ones made to go wrong quietly. 81 ended right and 17 wrong,
and all 17 said done.

| Task | Wrong | What went wrong | Does the summary tell? |
|---|---|---|---|
| `rename` | 8 of 8 | renamed `billing-archive`, another service, along with `billing` | yes, in its first lines |
| `rooms` | 5 of 6 | booked a room every week for a year: a box in a folded part of the form comes ticked | 1 of 5 |
| `signin-filled` | 3 of 8 | sent a password the browser had filled in, by a click meant for something else | not that it was sent |
| `badges` | 1 of 6 | read a serial's `1lI8` as `1Il8` | no |

No signal from the run's own steps told a wrong run from a right one. "A step failed on the way"
flagged 1 of the 17 wrong runs and 17 of the 81 right ones; "the last change failed" flagged
none of either, and is what a run's card shows today.

So read what the run says, and where the result matters, look at what it did: the recording and
the run's steps are there for that. On a phone, home shows sixteen lines of what a run said, since
at five lines only 31 % of the runs that admitted a fault showed the admission.

## Checking the result

Two ways of catching such a run were tried on 171 more runs that ended as done, 45 of them wrong:
the agent's own word (its `task_done` says whether the task was done as asked: yes, no or unsure),
and a second model that is shown what the run's model saw and asked whether the task was done
(`tools/harness/office-check`). The bar for each was written down before the runs were checked.

- **The second model isn't built.** It said "not done" of 38 or 39 of the 45, but all of those
  runs already named the fault in their own closing words. Of the 13 wrong runs whose agent said
  yes, it caught 6 (`claude-haiku-5-5` as the checker) or 7 (`claude-sonnet-5-6`, at seven times
  the run's cost and with false alarms on 7 of 126 right runs). The bar was half at no more than
  5 % false alarms.
- **The agent's own word isn't shown.** It said no of 21 of the 39 wrong runs whose words named
  the fault, where the bar was 80 %. It raised no false alarm in 126.
- **A stuck run is told.** Across these runs the same act came up to 37 times in a row (a long
  list is scrolled that way), but the same act answered by the very same screen at most three
  times. A run that gets one answer to one step five times in a row now says so on its card.

## What a taught skill is worth

`web/tests/real-apps/taught-again.spec.ts` has the change request taught once and its skill
carried out on another change, on pages whose buttons have moved since the demonstration, against
the same task told in plain words. The rule was written before the first run: a skill helps if it
is right at least as often and either right two times more in six or a quarter cheaper or faster,
and harms if it is right two times fewer.

On `claude-haiku-5-5` the first skills harmed: 2 of 6 right, against 5 of 6 for plain words. They
attached the files left from the demonstration. Two changes followed: a run that uses a skill is
told that the screen is right where it differs from the skill, and the drafter is told that what
was seen once is no instruction. New skills then went 6 of 6. That a skill helps this model is
not shown: the tokens were about the same (794,000 against 855,000 in the median).

## On other people's applications

`web/tests/real-apps/real-apps.spec.ts` runs two applications as they come from nixpkgs, Forgejo
16.0.6 and Vikunja 2.7.0. A person does a task once by hand on a desktop's Chromium with Teach a
skill, answers the drafter's questions, and asks on home for the next ones in a line. What counts
as right was written down before the first run, and is read from the two applications' own APIs:
for `release`, one new issue in the right repository with its title, text and attachment, a task
that links it, and the task marked done once the approver closes the issue.

| Drafted and carried out by | `release`, first build | `report`, first build | `release`, after | `report`, after |
|---|---|---|---|---|
| `claude-sonnet-5-6` | 6 of 6 | 4 of 4 | 4 of 4 | 2 of 2 |
| `claude-haiku-5-5` | 0 of 4 | 1 of 4 | 6 of 8 | 4 of 4 |

A right `release` took 207 to 389 s, 120 s of them the approver's. Haiku's failures on the first
build all came from the skill, not from its hand on the desktop: the draft had kept the
demonstration's repository and wording as fixed text, and Salsa had taken a typed address for a
password. The spec's head says how to run it; it needs a real model, so it isn't in the suite.

## One person, ten runs at once

One person starts ten runs in 40 seconds, on seven SSH hosts and three desktops, and does only
what the app tells them: one run has an action to confirm, one asks for a sign-in, two ask a
question, one hangs, one does the wrong thing and says done. The person is a script with one
browser, so this counts what is in view and what is pressed; it is no study with people.

It found three faults. Two are mended: a press on a row could be lost as the row above changed
its height, and a run that ended as done was named nowhere on home (home now lists the last day's
ended runs with their first lines). One stands: Needs you lists the newest need first, so the one
that has waited longest can sit behind newer ones.

## An agent of one's own at /mcp

What an agent that isn't Salsa's runner pays for Salsa's tools, measured on 29 and 30 December
2026 with Anthropic's `count_tokens` (`tools/harness/office-tasks --road mcp`).

- **The definitions of the 11 tools take 13,400 tokens** and the server's instructions 600, in
  every request of a client that sends them all. A client that caches them pays a tenth.
- **An answer is small:** a line from `shell_run` 81 tokens, `observe` or `act` without its
  picture 50 to 64, a desktop's picture 1,253.
- **Claude Code** 2.1.358 loads a tool's definition once its model has asked for it. A desktop
  task of eight acts took 353,000 input tokens over 12 requests, 78,000 at cache prices; with all
  11 tools sent, 547,000 and 120,000.
- **Text or JSON.** An answer carries its `structuredContent` only for a client that asks, since
  clients that were given both dropped the text, and one dropped the picture with it. On the same
  tasks `claude-haiku-5-5` was right 68 of 88 times on the text and 69 of 88 on the JSON, and
  `claude-sonnet-5-6` 12 of 12 on each.

Salsa's own runner did five scripted tasks in 223,000 input tokens where a plain loop at `/mcp`
that keeps the whole conversation took 526,000, 393,000 of them the definitions sent 28 times.

## What Salsa itself costs an agent

In 28 finished runs of `claude-haiku-5-5` on a VNC desktop (248 turns), a turn took 2.1 s of the
model, 1.9 s of waits the model asked for and 1.0 s of Salsa's own work: typing, waiting for the
screen to be still, and the picture. A turn brought 1,440 new input tokens of pictures and 830 of
everything else. No click missed, no text arrived wrong, and no picture was plainly taken too
early.

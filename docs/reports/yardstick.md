# The yardstick, end to end, on stand-ins

[`VISION.md`](../../VISION.md)'s yardstick is one task: an agent files a change request for a
person, across a change desk, a CI system, a licence scanner, a security app and a chat, with the
person signing in, confirming and approving along the way. This report is that task walked end to
end on stand-ins of its systems. The walk is a test, `web/tests/e2e/app-yardstick.spec.ts`, which
runs with the rest of the end-to-end suite on a scripted model (about 25 s). In December 2026 it
also passed on real models from two vendors: "With a real model", below, says how to run it and
what the runs showed.

## The stand-ins

`tools/harness/yardstick-systems` is one HTTPS server with four systems as plain web pages (its
`--help`, and the harness README's "Worked example: the yardstick's systems"):

| Yardstick's system | Stand-in | What the agent does there |
|---|---|---|
| The change desk | **Change desk**: sign-in, a new change request, its three CTASKs, attachments (two file uploads), a submit page (Submit for approval, or Ctrl+Enter), an approver's Approve | creates CHG0001, fills its CTASKs, uploads the two files from the browser's file chooser, submits |
| GitLab | **Pipelines**: the service's pipelines and the newest one's JUnit report, a download | reads the pipeline, downloads the report |
| FOSSA | **Components**: the release's SBOM (SPDX JSON), a download | downloads the SBOM |
| The custom security app | **Security check**: a form (the change's number, two questions) | completes it, gets SEC-0001 |
| Microsoft Teams | `tools/harness/teams-service` | messages the approver; the person is told there |

A real Chromium on a desktop target (Xvfb behind VNC, 1280 × 800) reaches them, and an SSH host is
the run's second target. The Chromium runs as a person's does: a home of its own, downloads saved
to `~/Downloads` without a question, and GTK's file chooser for an upload.

## The walk

The server is in login mode: alice is the person of the yardstick (an admin), bob is her manager.
Each links Microsoft Teams in Preferences. The person in the test reacts to the run's events, as a
person watching it would, rather than following a script, so the same walk runs with a real model.

1. alice writes the skill `file-change-request` (inputs: service, version, reason; nine steps in
   words), and starts "File the change request for payments 4.2.0 with my skill." over the desktop
   and the SSH host.
2. The model takes the skill without the reason, is told to ask, and asks in words; she replies.
3. The desk asks for a sign-in: the model calls `ask_person login`; alice opens the session in the
   app, takes over, types her user name and password on the desktop, and hands back. The password
   never passes through the model.
4. The agent fills the request and its tasks, downloads the pipeline's report and the SBOM,
   completes the security check, and uploads the two files through the file chooser. The desk
   keeps each upload's bytes, and the test checks their SHA-256 against the artefacts.
5. It submits, by Ctrl+Enter in one test and by clicking the button in the other. The walk's
   policy holds the submit either way, by the window's title; alice confirms it in the app's
   confirmation page, which names the window.
6. It messages bob with the change's link: held by the built-in policy; alice confirms from her
   Teams chat; bob's chat gets the card.
7. It waits for the approval with `wait_for` on the SSH host (a `curl` every 2 s). `salsa serve`
   restarts during the wait: the run is `sleeping`, `resumed`, then `woke`.
8. bob opens the link from his chat, signs in to the desk, and approves.
9. The run wakes, reloads the change on the desktop, and ends done; alice's Teams chat says that a
   run ended. The note never carries the agent's words, so "approved" is in the run's summary.

The test then reads both sides. The desk holds the change as alice's, filled in, submitted and
approved by bob, with the security check and both artefacts. Salsa's events hold the skill, the
chat, the take-over and hand-back, two confirmations, the wait over the restart, and the message
to bob.

## What the walk found

1. **An act's keys outrun the browser's focus.** In one act, `key ctrl+l`, `type https://…` and
   `key Return` go out at once. Chromium moves its focus to the address bar a moment after Ctrl+L,
   so the address was typed into the page's focused field. A real model batches exactly these
   keys. Now, in an act, after a key that may move the focus (a chord, or a key that types no
   text), the next action waits until the screen shows the key's effect and holds still (at most
   1 s), as a hand does.
2. **A guardrail on a submit needs to know the window.** A policy knew an act's class, target and
   keys, but not what it acts on: a rule on Ctrl+Enter doesn't hold a model that clicks Submit.
   A desktop act's decision now knows the title of the window it is in (`context.window`), read
   from the X server of a desktop that `[x_displays]` names, and the walk's policy holds any act
   in the submit page's window. A title holds a page, not a button: on a change desk whose
   approval button shares the change's form, it would hold that form's every act. A Windows
   desktop over RDP has no title yet.
3. **The approver must be a Salsa user who linked Teams.** bob is one here; the yardstick's
   manager may never use Salsa.
4. **The file chooser's Enter cancels it.** With no desktop portal, Chromium draws GTK's file
   chooser itself, and since Chromium 146 an anti-keyjacking change makes Enter, and a
   double-click on a file, Cancel in that dialog (Firefox 152 has the same). Only its Open button
   or Alt+O accepts. A person's browser on any Linux desktop without a portal does this too. The
   runner's system prompt for a desktop now says so: "In a file chooser, type the file's path,
   then press Alt+O or click Open: on Linux, Enter or a double-click there can cancel it. Before
   you create a record again, check whether your last attempt already created one."

## Left out

- **The person's parts in the app's own controls, all of them.** The take-over, the confirmation
  and the Teams link are the app's. The task's start and the reply go through the API the app
  calls; the app's own controls for them have tests of their own.
- **A window manager.** The desktop is Xvfb and Chromium alone, so the keyboard follows the
  pointer.

## With a real model

The same test, with the provider from the environment instead of the scripted model. The key is
read from a file and set up as the test's provider, and it reaches nothing else. On Claude:

```sh
umask 077; printf '%s\n' "$ANTHROPIC_API_KEY" >~/scratch/yardstick-key
export SALSA_YARDSTICK_KEY_FILE=~/scratch/yardstick-key SALSA_YARDSTICK_MODEL=claude-sonnet-5-5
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

The test sets the provider up with `salsa provider set`, the key on its stdin, so the key isn't in
the trace a failure keeps.

It allows 45 minutes. The model gets the skill's nine steps in words. The test fails if the run
doesn't end done, or if the desk doesn't hold the change as filed, submitted and approved. It
follows the change the run submitted, whatever its number; any other change or security check the
run left (a stray draft) is printed as a finding. It prints the run's steps and the stand-ins'
state when the run ends. What to look for there:

- whether the model batches Ctrl+L with the address (finding 1), and the address opens;
- whether it submits with Ctrl+Enter or clicks Submit (either is held: finding 2);
- how it downloads the two artefacts, and how it gets them into the file chooser (finding 4);
- whether 50 model turns a waking are enough: the scripted model uses 24;
- whether it ends with `task_done` once the approval comes, or with words (then the test's person
  answers it, and the run waits again).

### Results (December 2026)

| Model | Runs | Passed | Minutes | Model turns |
|---|---|---|---|---|
| Anthropic `claude-sonnet-5-5` (Messages API) | 8 | 6 | 2.6 to 4.3 | 28 to 38 |
| OpenAI `gpt-6.2-sol` (Responses API) | 2 | 2 | 1.8 and 1.9 | 22 and 23 |

Each pass filed the change with its three tasks, both artefacts and the security check, had its
submit and its message to bob held and confirmed, slept over the restart until bob approved, and
left nothing stray.

- **The two failures were the first two runs with the file chooser,** before the runner's prompt
  said how it works (finding 4). One spent its 50 turns typing a path and pressing Enter, which
  cancels; it found Alt+O at turn 48. The other saved a stray draft, then filed a second change
  and carried that one to the end, which the test then didn't follow. With the prompt's two
  sentences, the chooser took about four turns.
- **The downloads were easy:** each model clicked each page's link, and both files were in
  `~/Downloads`.
- **Small misses that cost turns, not the task:** `ls ~/Downloads` run on the SSH host, which is
  another machine; zooming the browser out to reach buttons below the fold; saving a form twice.
- **OpenAI's model passed at its first try,** filling a whole form in one act (type, Tab, type,
  Tab…).

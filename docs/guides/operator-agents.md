# Agents: providers, notifications and chat

For the operator who sets up what agents need from the server: the model providers that Salsa
starts agents on, and the ways a run reaches its person when it needs them (browser
notifications, e-mail, Microsoft Teams, Slack, Discord, or a program of yours). [Directing
agents](agents.md) is for whoever connects an agent or gives one a task, and [Running
Salsa](operator.md#agents) says where agents fit on a server.

An agent of a person's own (Claude Code, say, connected to `/mcp`) needs none of this page.

## Model providers

With a provider set up, a person types a task in the app, and Salsa starts an agent that carries
it out on a connection ([Agents Salsa starts](agents.md#agents-salsa-starts-the-agent-panel)).

**In the app,** an admin sets one up under Agents, **Providers**: [the admin's
guide](admin.md#model-providers) has each field. The key goes to the server's vault and is never
shown again, logged or audited. A gateway or a compatible endpoint is a provider at another base
URL; one on a private CA needs that CA's certificate, which is trusted for that provider alone.

**From the command line,** `salsa provider` sets up the same providers, with the key on stdin
(typed with echo off at a terminal, never an argument). A running server uses a change from its
next run:

```sh
salsa provider kinds                    # the kinds: anthropic, openai, gemini
salsa provider set claude --kind anthropic --model claude-opus-5-5 --role ops --state-dir /var/lib/salsa
salsa provider set claude --kind anthropic --model claude-opus-5-5 --role ops \
  --base-url https://llm-gw.internal.example/anthropic --ca-file /etc/ssl/certs/ca-certificates.crt \
  --replace --state-dir /var/lib/salsa
salsa provider list --state-dir /var/lib/salsa    # settings, and when the key was set; --json too
salsa provider remove claude --state-dir /var/lib/salsa
```

| Flag | Default | Notes |
|---|---|---|
| `--kind` | required | `anthropic` (the Messages API), `openai` (the Responses API) or `gemini` (the Interactions API). |
| `--model` | required | The model a run asks for. |
| `--base-url` | the vendor's own | `https://api.anthropic.com`, `https://api.openai.com/v1` or `https://generativelanguage.googleapis.com`. |
| `--role` | none | A role whose people may run tasks on it; repeat it for more. |
| `--run-tokens` | 2,000,000 | A run's budget, input and output together. |
| `--ca-file` | none | A PEM file of CA certificates trusted beside the web PKI's. Those the web PKI already holds are left out, so a system's bundle gives the private CA in it. |
| `--replace` | | Replaces the settings and the key together; without it, a name taken is refused. |

**What a run is.** Each run is a process of its own that reaches nothing but the server: the
server sends its requests to the provider, with the key, and runs its actions as the person's own
agent, so the policy, confirmations, kills and recordings apply to it. A person has at most 16
runs going at once (`[limits] runs`; [what agents' runs take](operator-upkeep.md#what-agents-runs-take)
says what one costs), and turning a user off stops theirs.

**When a provider answers with something that isn't its API's answer** (a gateway's sign-in page,
a wrong base URL), the run fails and says so, and the server logs `the provider's answer isn't a
Messages answer` (or `Responses`, or `Interactions`) with the provider's name: check its base URL.

## Speech to text

Under the same page, **Speech to text** chooses the provider that transcribes what people say
aloud: an OpenAI provider (its transcription endpoint, with `gpt-4o-transcribe` unless you name
another model) or a Gemini one. Anthropic's API takes no audio.

The people who may use that provider then see a microphone beside the boxes where they type a task
or a message to an agent ([Talking to the agent](user.md#talking-to-the-agent)). The browser
records a clip of at most two minutes, Salsa sends it to the provider, and the words land in the
box, to read, edit and send.

The clip and its words are never stored, recorded, audited or logged; only what is sent to the
agent is, as any message is. A person may send 10 clips a minute. Removing the provider turns
speech off.

## How a run reaches its person

A run tells its person when an action is held for their confirmation, when it asks a question or
for a person, and when it ends. Each person chooses the kinds in Preferences.

| Way | What the operator sets up | Carries |
|---|---|---|
| The app's **Inbox** | Nothing. | Everything, with the screen. |
| [Browser notifications](#notifications) | Nothing: Salsa's host must reach the browsers' push services. | The run's task, its target, what it needs and a link. |
| [E-mail](#e-mail) | A mail server. | The same as a browser notification. |
| [Microsoft Teams](#microsoft-teams) | An Azure Bot. | The held action in words, with **Confirm** and **Decline**; replies; **Stop run**. |
| [Slack and Discord](#slack-and-discord) | A Slack app, or a Discord application. | The same as Teams. |
| [A program of yours](#telling-a-program-of-your-own) | A `[[webhook]]`. | A signed request when a run needs a person, and when it ended. |

No screenshot goes to a notification or a chat.

## Notifications

A person turns notifications on in Preferences, in each browser of theirs, and their runs' news
reaches that browser through Web Push with Salsa's tab closed.

- **Where it goes.** Each message is encrypted for its browser and sent to the browser's push
  service (Google's for Chrome, Mozilla's for Firefox, Apple's for Safari), over HTTPS. Salsa's
  host must reach those services.
- **What it holds.** The run's task (its first line), its target, what it needs and a link: never
  the held action, the agent's words, a secret or a screenshot.
- **Once.** A person who is away for hours gets one notification of what a run needs, and one when
  the run ends. A restart of the server notifies nobody again: a run that waited goes on waiting
  for the same thing.

A push service of your own (or a test stand-in) on a private or loopback address is listed in the
config:

```toml
[notify]
push_services = ["https://push.internal.example"]   # at most 8 origins; http: allowed for these
```

The server logs `notification sent` (or why not) with the person and the push service's origin,
never the subscription's address.

## E-mail

A person with no browser that has notifications on gets the same news by e-mail instead, for the
kinds they chose in Preferences, once a mail server is set up. It goes to the email of their
account, as your identity provider gave it, and only once it said the email is verified. A mail
says what the browser notification says, with the link at the server's public URL. Admins and
sysadmins are also mailed [before the disk is full](operator-records.md#before-the-disk-is-full).

**In the app:** **Agents**, **Settings**, **Mail server** (its host, security, port, a user and
their password, and the address mail comes from). The password goes to the vault, as a model
provider's key does; a new host, port, security or user needs it again. **Send a test mail** mails
your own verified email at once and says what came of it. A change takes effect at the next mail,
with no restart, and is audited (`mail.set`, `mail.removed`).

**Or in the config,** which wins over the app's while it is there. Put the account's password in a
file only Salsa's user reads (`chmod 600`):

```toml
[smtp]
host = "smtp.example.com"
port = 587                                # 587 for starttls, 465 for tls, 25 for none, by default
security = "starttls"                     # starttls (the default), tls, or none
user = "salsa@example.com"                # optional, with password_file
password_file = "/etc/salsa/smtp-password" # the first line is its password
from = "salsa@example.com"                # the address notifications come from
```

A mail server on Salsa's own machine needs `[dialer] allow_loopback`. `starttls` refuses a server
that doesn't offer STARTTLS, and the certificate is checked against the web PKI's roots, so a
private relay with its own CA is reached with `none`, which takes no user (its password would
cross in the clear). Nothing is retried or queued: the server logs `notification mailed`, or
`notification not mailed` and why.

## Microsoft Teams

With a Teams bot, a person's runs' news reaches their Teams chat with it, a held confirmation's
card there has **Confirm** and **Decline**, and a run can message a person there
(`message_person`, which the built-in policy holds for its person's confirmation).

1. Register an Azure Bot (multi-tenant, or single-tenant with its tenant below), give it a client
   secret, turn on its Microsoft Teams channel, and set its messaging endpoint to
   `PUBLIC_URL/teams/messages`.
2. Put the secret in a file only Salsa's user reads (`chmod 600`), and name both in the config:

   ```toml
   [teams]
   app_id = "00000000-0000-0000-0000-000000000000"   # the bot's Microsoft App ID
   app_password_file = "/etc/salsa/teams-bot-secret"  # the first line is its client secret
   tenant = "contoso.onmicrosoft.com"                  # a single-tenant bot's; botframework.com by default
   ```

3. Install the bot's Teams app for your people (a Teams app package whose bot is this app id).
   Each person links their account from Preferences (**Link Microsoft Teams**, then `link CODE` to
   the bot).

Salsa's host must reach `login.microsoftonline.com`, `login.botframework.com` and the Bot
Framework's service URLs (`smba.trafficmanager.net`) over HTTPS. The bot's endpoint takes only
requests the Bot Framework signed for this app id.

**What goes to Teams.** A held confirmation's card says all of what is held (its action, its
command and what it runs with, what it writes), since a person confirms from it. When that is over
2,000 characters the card says it is cut and has no **Confirm**: **Open in Salsa** shows the whole
and confirms it there. So does what the agent says when it asks a question, asks for a person or
is done; a person answers from the card (**Send reply**) and can stop the run there (**Stop
run**). To keep those words out of Teams, see [below](#keeping-the-agents-words-out-of-a-chat).

**Someone who isn't a Salsa user.** A run's message may also go to people your organisation's
Teams has but Salsa doesn't (a manager who approves change requests): list their addresses, or
their domains, in `other_recipients`, and name your tenant, whose directory Salsa finds them in.
Every other address is refused before the run's person is asked to confirm.

```toml
[teams]
# app_id and app_password_file as above
tenant = "contoso.onmicrosoft.com"
other_recipients = ["cab-manager@contoso.example", "contoso.example"]   # an address, or a domain's
```

A domain allows its own addresses, not its subdomains'. Salsa looks the address up in Microsoft
Graph, so the bot's app registration needs Graph's **User.Read.All** application permission, with
an admin's consent, and Salsa's host must reach `graph.microsoft.com`. Teams lets the bot open a
chat only with people its Teams app is installed for.

A link and an unlink are audited (`chat.linked`, `chat.unlinked`), and so is each message a run
sends (`person.messaged`: to whom, and its length). The server logs `teams notification sent` and
`teams message sent` (or why not).

## Slack and Discord

The same bot, in Slack or Discord or both, beside Teams or instead of it: a person's runs' news
reaches their direct messages with the bot, a held confirmation's message there has **Confirm**
and **Decline**, a run's question takes its reply there, **Stop run** stops it, and a run's
`message_person` to a Salsa user goes to the chat they linked last. (Slack's and Discord's reach
Salsa's users alone; `other_recipients` is Teams'.) Each person links their account from
Preferences (**Link Slack**, **Link Discord**).

- **Slack:** create a Slack app. Under OAuth & Permissions give its bot the scopes `chat:write`,
  `im:history` and `users:read`, and install it to your workspace: its **Bot User OAuth Token**
  (`xoxb-…`) is the bot token. Under App Home turn on the Messages tab. Under Event Subscriptions
  set the request URL to `PUBLIC_URL/slack/events` and subscribe the bot to `message.im`; under
  Interactivity & Shortcuts set the same URL. Its **Signing Secret** (Basic Information) signs
  every request. A person sends `link CODE` to the app in its Messages tab.
- **Discord:** create an application in Discord's developer portal, add its bot to a server your
  people are in (the bot reaches people it shares a server with), and set its Interactions Endpoint
  URL to `PUBLIC_URL/discord/interactions` (Discord checks it when you save, so Salsa must be up
  with `[discord]` first). Its application id and public key are on General Information, its token
  under Bot. A person runs `/link CODE` in a direct message with the bot.

```toml
[slack]
bot_token_file = "/etc/salsa/slack-bot-token"            # the first line is the bot token
signing_secret_file = "/etc/salsa/slack-signing-secret"  # the first line is the signing secret

[discord]
application_id = "1234567890123456789"
public_key = "…"                                   # 64 hex digits, from General Information
bot_token_file = "/etc/salsa/discord-bot-token"    # the first line is the bot's token
```

Each file is read only by Salsa's user (`chmod 600`). Salsa's host must reach `slack.com` and
`discord.com` over HTTPS. A message says what is held as text that never renders as markup, and
mentions no one. A link, an unlink and each message are audited as Teams' are.

## Keeping the agent's words out of a chat

Where your organisation doesn't want what an agent reads or writes to reach the chat's service, set
`agent_words = false` in that chat's table (`[teams]`, `[slack]` or `[discord]`; each has its own,
`true` by default) and restart Salsa:

```toml
[slack]
# bot_token_file and signing_secret_file as above
agent_words = false
```

Its messages then leave out what the agent said (its question, why it asks for a person, its
result) and what is held (the action and its command), and say that they do. The run's task (its
first line, the person's own words), its target and what it needs stay, as in a browser
notification; so do **Decline** and **Stop run**, and a reply. **Confirm** doesn't: no one is
asked to approve words the chat keeps from them, so **Open in Salsa** shows what is held and
confirms it there. A message a run sends someone (`message_person`) is not a notification and still
carries its words, once its person confirms it: to stop those too, deny them in the
[policy](../agent-reference.md#agent-policy-and-confirmations).

## Telling a program of your own

A program that starts runs as a service principal can be told, by a signed request to its own
address, when one needs a person and when one ended. You name the address in the config, as nobody
else can: [A program of a principal's, called
back](../server-reference.md#a-program-of-a-principals-called-back).

## Window titles for the policy

A policy can hold one page of one application on a desktop, by the title of the window an act is
in, rather than every act on a desktop tagged `prod`. Salsa reads that title from a desktop whose
display the config names, by the target's name: an X display on its own machine, or on another
reached over an SSH target there, or a Windows desktop whose account runs Salsa's window reader
(`salsa window-reader` prints it, and says how to install it):

```toml
[x_displays]
desk = ":3"                    # at most 256 targets; Salsa connects to /tmp/.X11-unix/X3 with no cookie
lab-desk = "lab-ssh:1"         # display :1 of the machine the ssh target lab-ssh reaches
win-desk = "win-ssh:windows"   # the Windows desktop of win-ssh's account
```

[Agents on desktops](../agent-reference.md#agents-on-desktops) says what the policy then sees.

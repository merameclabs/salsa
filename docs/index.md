---
layout: home
title: Salsa
titleTemplate: Remote desktops and terminals in the browser, for people and AI agents
description: Salsa is a gateway for RDP, SSH and VNC in one binary, with its web client inside. People open sessions in a browser tab; AI agents work the same computers, and a person can watch, confirm an action or take over.

hero:
  name: Salsa
  text: AI agents that use computers the way people do, with a person in charge
  tagline: Salsa reaches desktops and terminals over RDP, VNC and SSH and puts them in a browser tab. An agent clicks, types and runs commands there. You watch it live, confirm what matters, take over, and hand back. With no agent at all, it is a modern Apache Guacamole that feels local.
  actions:
    - theme: brand
      text: Quick start
      link: https://github.com/merameclabs/salsa#quick-start
    - theme: alt
      text: Read the guides
      link: /guides/README
    - theme: alt
      text: Source on GitHub
      link: https://github.com/merameclabs/salsa
---

<!-- This page is the documentation site's home (site/, VitePress). <Clip> and <HomeBench> are the
     site's components: site/.vitepress/theme/Clip.vue says how to place a clip (tools/clips makes them). -->

<div class="home-lead">

<Clip name="hero" alt="A remote desktop in a browser tab, with Salsa's agent panel beside it. The person types the task Refund order 1042, then archive it, and presses Start. The agent opens the order and presses Refund; its click on Issue refund is held, with Confirm and Decline, until the person presses Confirm. The page says Refunded $129.00, the agent presses Archive, and the panel says Done with the agent's summary of what it did.">
A person types a task for an agent on a remote desktop. The agent works; its click on Issue refund is held by policy until the person presses Confirm; then it finishes the task and says what it did. Real time, a real model.
</Clip>

</div>

<div class="home-show">
<div class="home-show-text">

## Agents that use computers

Give an agent a task in your own words. It works the desktop or the terminal as a person would:
it looks at the screen, clicks, types and runs commands.

- Start a run from the app, or connect an agent of your own over MCP, the REST API or the Python
  and TypeScript SDKs.
- A policy decides what an agent may do unasked. What it holds waits for your Confirm.
- Take over at any moment, do a step yourself, and hand back.

[Directing agents](guides/agents.md)

</div>
<div class="home-show-media">

<Clip name="take-over" :width="1920" :height="1372" alt="A watched desktop session. The bar says The agent is in control while it approves a return; at a Manager sign-in page it changes to Paused, with the agent's request to sign in. The person clicks the desktop (You are in control), types a password, writes Signed in as manager in Tell the agent and presses Hand back; the agent opens the next return.">
An agent reaches a manager sign-in and asks for its person, who takes over the desktop, types the password, says what they did and hands back. Real time; the agent's steps are scripted for the recording.
</Clip>

</div>
</div>

<div class="home-show flip">
<div class="home-show-text">

## One person, many agents

Every run is on one page, with the ones that wait for you first. Answer a question, confirm or
decline an action, open any session to see what the agent sees, or stop it.

[Directing an agent, in the user's guide](guides/user.md#directing-an-agent)

</div>
<div class="home-show-media">

<Clip name="agents-runs" :width="1920" :height="1302" alt="The Runs page: under Need you, a run waiting for a reply and a run whose command rm -r exports/2026-11 on ledger-db is held; under At work, two more. The person presses Confirm, types a reply and sends it, then presses Watch on a run and sees the agent approving returns on a remote desktop.">
Five agent runs on five targets. The person confirms a held command, answers a question, and opens a third run to watch it. Real time; the agents' steps are scripted for the recording.
</Clip>

</div>
</div>

<div class="home-show">
<div class="home-show-text">

## Desktops and terminals in a tab

RDP and VNC desktops and SSH terminals in the browser, with nothing to install on the computer you
sit at. Desktops travel as AV1 video over WebTransport, so a slow link lowers the quality and not
the speed. A terminal shows a key as you type it, before its echo has made the round trip.

[Using Salsa](guides/user.md)

</div>
<div class="home-show-media">

<Clip name="desktop" alt="The Targets page; a click on back-office-rdp opens its desktop in a tab. A notes window is dragged off a dispatch board, a note is typed into it, and the board's shipment list is scrolled down and back while its chart keeps moving.">
An RDP desktop (a Linux host's) in a browser tab: a window dragged, a line typed, a list scrolled. Real time.
</Clip>

<Clip name="terminal" alt="The Targets page; a click on web-01 opens its terminal. ls and git log print in colour, vim opens app.py with syntax colours and a search highlights its matches; the navigation is opened and closed, and vim redraws its lines to fit each width.">
An SSH terminal in a tab: two commands, then vim, which redraws to fit when the navigation opens beside it. Real time.
</Clip>

</div>
</div>

<div class="home-section">

## How it fits together

People in a browser and agents on one side, the computers on the other, and Salsa, one binary,
between them.

<div class="home-diagram">

![How Salsa fits together. People in a browser get AV1 video (an RDP host's own codecs can pass through instead) and terminal state over WebTransport or WSS; AI agents make tool calls over HTTPS through MCP, the REST API, the SDKs or salsa exec. Salsa, one binary, holds the web app, OIDC or passkey sign-in, policy and confirmations, the credentials and every session's recording, with each session in a sandbox. It reaches desktops over RDP and VNC and servers over SSH, and computers with no inbound port open run the Salsa client, which dials out over HTTPS.](images/how-it-fits.svg)

</div>
</div>

<div class="home-section">

## Measured against Guacamole

Salsa beside Apache Guacamole 1.6 on the same targets, in the same browser, behind a network link
shaped with real packets.

<HomeBench :rows="7">
<a href="./reports/bench">The full report</a> has every row on every link, and
<a href="./guacamole-parity">the parity table</a> compares the two feature by feature, including
where Guacamole is ahead.
</HomeBench>

</div>

<div class="home-section home-cards">

## What is in the binary

- **Recordings.** Every session is recorded, encrypted and hash-chained, and plays back in the
  app.
- **Sign-in without passwords.** People sign in with OIDC single sign-on or a passkey. Salsa keeps
  no passwords of its own.
- **Credentials that stay in the gateway.** A vault holds the targets' secrets, and each SSH session
  can have a certificate of its own. Neither reaches the browser.
- **Roles and an audit log.** Who may open what, who may direct agents, and a record of what
  everyone did.
- **Built to be embedded.** Web components, a React example, an iframe, a REST API and SDKs put
  sessions and agents inside another application.
- **A way over from Guacamole.** `salsa import guacamole` brings an installation's connections,
  users and groups.

</div>

<div class="home-section home-cards four">

## Where to start

- **[Try it](https://github.com/merameclabs/salsa#quick-start)** The quick start runs Salsa and
  opens a first connection, then gives an agent its first task.
  <!-- unpublished-note -->
  The image and the release are not published yet: until they are,
  [run it from a checkout](https://github.com/merameclabs/salsa#try-it-from-a-checkout).
- **[Use it](guides/user.md)** Signing in, opening desktops and terminals, files, recordings, and
  directing an agent.
- **[Administer it](guides/admin.md)** Connections, people and roles, live sessions, the audit log
  and agents' access, all in the app.
- **[Run it](guides/operator.md)** Installing the server from its container image, the release
  binary or source, and keeping it running.
- **[Point an agent at it](guides/agents.md)** Connecting Claude Code and other agents, and
  [the page an agent itself reads](agent-guide.md).
- **[Embed it](guides/embedding.md)** Salsa's sessions and agents as parts of your own
  application.
- **[Compare it](guacamole-parity.md)** Guacamole 1.6 feature by feature, and what Salsa doesn't
  do.
- **[See how it is made](PLAN.md)** The architecture and the designs beside it, and
  [how to work on Salsa](development.md).

</div>

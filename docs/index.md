---
layout: home
title: Salsa
titleTemplate: Remote desktops and terminals in the browser, for people and AI agents

hero:
  name: Salsa
  text: Remote computers in the browser, for people and AI agents
  tagline: A gateway for RDP, SSH and VNC. One binary, with its web client inside. People open sessions in a browser tab; agents work the same computers, and a person can watch, confirm an action, or take over at any step.
  actions:
    - theme: brand
      text: Quick start
      link: https://github.com/merameclabs/salsa#quick-start
    - theme: alt
      text: The guides
      link: /guides/README
    - theme: alt
      text: Source on GitHub
      link: https://github.com/merameclabs/salsa

features:
  - title: Desktops and terminals in a tab
    details: RDP and VNC desktops and SSH terminals in the browser, with nothing to install on the computer you sit at. Clipboard, files, sound, resizing and HiDPI.
    link: /guides/user
    linkText: Using Salsa
  - title: Agents that use computers
    details: Give an agent a task as a prompt. It works the desktop or the terminal as a person would, asks before an action that needs a yes, and hands back when you take over.
    link: /guides/agents
    linkText: Directing agents
  - title: One person, many agents
    details: Watch every run from one page, answer the ones that wait for you, and open any session at any point to redirect it.
    link: /guides/user#directing-an-agent
    linkText: Directing an agent
  - title: One binary to run
    details: A container image or a release binary, a first-run link, and a passkey. Single sign-on, roles, vaulted secrets, recordings and an audit log are in it.
    link: /guides/operator
    linkText: Running Salsa
  - title: Built to be embedded
    details: Web components, a React example, an iframe, a REST API and SDKs put Salsa's sessions and agents inside another application.
    link: /guides/embedding
    linkText: Embedding Salsa
  - title: Measured against Guacamole
    details: A feature-by-feature parity table, each row backed by a test, and the two products side by side in numbers.
    link: /guacamole-parity
    linkText: The parity table
---

## What it looks like

An agent at work on a desktop, with the person who directs it beside it:

![An agent's run on a desktop, with its conversation beside the screen](guides/images/user-agent.png)

A terminal on a server, in a browser tab:

![An SSH terminal in the app](guides/images/user-terminal.png)

Every picture in the guides is taken by a test that drives the app, and retaken when the app
changes, so the guides show the app as it is.

## Where to start

- **Try it:** the [quick start](https://github.com/merameclabs/salsa#quick-start) runs Salsa in a
  container and opens a first connection in a few minutes. [Running
  Salsa](guides/operator.md#salsa-in-a-container) has the rest for a server others use, and
  [Salsa in a homelab](homelab.md) is the reference, topic by topic.
- **Use it:** [Using Salsa](guides/user.md) for a person, [Administering
  Salsa](guides/admin.md) for whoever sets up connections, people and roles.
- **Point an agent at it:** [Directing agents](guides/agents.md), and
  [the page an agent itself reads](agent-guide.md).
- **Build on it:** [Embedding Salsa](guides/embedding.md).
- **See how it is made:** the [architecture](PLAN.md), the designs beside it, and
  [Developing Salsa](development.md).

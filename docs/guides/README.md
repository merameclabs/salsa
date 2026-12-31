# The guides

Salsa is a gateway that puts remote computers in a browser tab: SSH terminals, and VNC and RDP
desktops, for people and for the AI agents they direct. There is one guide for each thing you
might be doing with it.

| You are | You want to | Read |
|---|---|---|
| Someone using Salsa | Sign in, open a terminal or a desktop, play a recording, give an agent a task and stay in charge of it | [Using Salsa](user.md) |
| The administrator of a server | Add connections, let people in and give them roles, watch live sessions, read the audit log, decide what agents may do | [Administering Salsa](admin.md) |
| Whoever installs and runs the server | Install it from its container image or its release binary, give it a name and a certificate, back it up, update it | [Running Salsa](operator.md) |
| Someone with an agent | Connect Claude Code or another MCP client, give an agent a task from a program, confirm its actions, stop it | [Directing agents](agents.md) |
| A developer of another application | Show Salsa's sessions, recordings and agents inside your own pages | [Embedding Salsa](embedding.md) |

## Where to start

- **To try it on one machine**, the README's [Quick start](../../README.md#quick-start) comes
  first.
  <!-- unpublished-note -->
  The image and the release are not published yet: until they are,
  [run it from a checkout](../../README.md#try-it-from-a-checkout).
- **To set it up for a team**, go through [Running Salsa](operator.md) until the server prints
  its first-run link, then [Administering Salsa](admin.md) from
  [First run](admin.md#first-run): a connection, people and roles, and a model provider. Send
  your users [Using Salsa](user.md).
- **On a home or lab network**, [Salsa in a homelab](../homelab.md) runs it on one host name.
- **To move from Apache Guacamole**,
  [Moving from Guacamole](admin.md#moving-from-guacamole) imports its connections, users and
  groups with one command.
- **To point an agent at Salsa**, start at [Directing agents](agents.md).
  [The page an agent reads](../agent-guide.md) is for the agent itself: how to use the `salsa`
  CLI on remote machines.

In one deployment the administrator and the operator are often the same person. The guides are
split by where the work is done: the administrator's is in the web app, the operator's at the
server's shell and its config file.

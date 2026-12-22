# Salsa's vision

This document says what Salsa is for, so that every plan for it serves that purpose.

## What Salsa is, and why

Salsa is an LLM computer use platform, licensed under the Business Source License 1.1 with
production use granted for everything except an offering that competes with Salsa's paid ones.
A Salsa instance reaches computers through a downloadable Salsa client, RDP, VNC or SSH; people
connect to it from a browser and give agents tasks as prompts.

It exists because most company processes were designed for people clicking through GUIs, and will
be redesigned for agents only slowly. Salsa puts LLMs to work on those processes now, with no
change to the systems behind them.

Its user is an employee who used to do that clicking, and now oversees a swarm of agents doing it,
many tasks in parallel across several computers. They can open any session at any point to
redirect the agent, fix a blocker or give guidance, and then hand the work back.

## The yardstick

Alice must file a change request in her company's change desk to deploy to production. She has taught Salsa how.
After a brief chat about the change, Salsa creates the request and fills in its change tasks, collects
test evidence from GitLab and the SBOM from FOSSA, attaches them, completes a code security check
in a custom web application, and submits for approval. It keeps watching, sees the request is
waiting on Alice's manager, and messages the manager on Microsoft Teams with a link. When the
request is approved, it tells Alice.

That is a taught skill, a task given in conversation, work across unrelated systems through their
ordinary GUIs, a wait of hours or days, and a message to a person outside the session, with a
human free throughout and able to step in at any step.

## The major functionality

In priority order.

**First: agents that use computers as people do.**
1. **Computer use** on any computer the instance reaches, with the LLM providers an operator
   connects (OpenAI, Anthropic and others).
2. **Tasks, including long ones:** carried across several systems. The agent can wait, watch for
   a change and resume, over hours or days.
3. **Skills:** a person teaches Salsa a repeatable task once, by describing it in writing or by
   demonstrating it.

**Second: one human in charge of many agents.**
4. **Oversight of a swarm:** the person sees every session and which one needs them. Salsa
   notifies them when an agent is blocked.
5. **Watch and take over:** live, at any moment, then hand back. A human dropping in is also how
   an agent gets past a step only a person can do, such as signing in. The remote desktop is a
   modern Apache Guacamole that feels local (WebTransport, WebCodecs, codec passthrough), and is
   usable that way with no agent at all.
6. **Guardrails:** sensitive actions wait for a human's approval, and every session is recorded.

**Third: a product.**
7. **A default web application** exposing everything beneath it: viewer, targets, administration,
   recordings, skills, LLM providers, and directing and overseeing agents. It is Apache-quality
   and built to last.
8. **An embedding SDK and a task API, from the ground up.** The default application is built on
   both.
9. **Where the person already is:** chat platforms (Slack, Microsoft Teams, Discord) and mobile.

Identity, policy, recording and sandboxing exist so that people and agents can be pointed at real
systems. More of them is depth.

## Priorities

- **Agents are the purpose; the remote desktop is the ground they stand on.** When the two
  compete for the next item, agent work wins, unless the remote desktop has fallen below what
  watching and taking over need.
- **The person stays in charge.** Nothing is built that leaves a person unable to see what an agent
  is doing, stop it, or take it over.
- **The yardstick orders the work.** Work that brings the yardstick's story closer to working end
  to end comes before work that does not.
- **Breadth before depth.** Every item above works end to end, in a thin but real form, before any
  one of them gets deep. Depth includes more protocol edge cases, further integrations of a kind
  that already has one, scale-out, hardening beyond what exists, interop matrices, chaos testing
  and importers.

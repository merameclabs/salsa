# Salsa: notes for AI coding agents

Salsa is a browser-native remote-access gateway for RDP, SSH and VNC, built for both people and
AI agents: a Rust server (`crates/`) and a TypeScript web client (`web/`).

- **What Salsa is for:** `VISION.md`, the project's vision. Agents that use computers first, one person in
  charge of many agents second, the product third, breadth before depth. Never edit it.
- **Architecture and design:** `docs/PLAN.md` and `docs/design/`. The guides for users,
  administrators, operators, agents and embedders are in `docs/guides/`.
- **How to work here:** `docs/development.md`: the dev shell (`nix develop`, or direnv), the
  `just` recipes, the layout and the rules. `tools/harness/README.md` has the tools for running
  Salsa and seeing its UI without a screen.
- **Checks:** `just check` (formatting, clippy, the typecheck), `just test` (the Rust and web unit
  tests), `just e2e FILE` (browser tests) and `just gate` (every check your change affects).
  The checks live in `checks/`, each directory with a `gate.sh`; `checks/README.md` says what
  they are and how to add one. Run them inside the dev shell.
- **Never weaken the bar.** Don't delete, skip, rename or loosen tests, checks or limits, and
  don't add retries to hide flakiness. `unsafe` is forbidden across the workspace.
- **Keep the contract and the docs in step.** A change to the REST API changes `api/openapi.json`
  and the generated clients (`just sdk-gen`); a change to what a person or an agent sees updates
  the guide that describes it.

# Contributing to Salsa

Thanks for your interest in Salsa. This page says how to propose a change and what contributing
means under Salsa's licence. [`docs/development.md`](docs/development.md) is the guide to
building, running and checking one.

- **A security problem?** Don't open an issue: [`SECURITY.md`](SECURITY.md) says how to report it
  privately.
- **A bug, a question or an idea?** Open an
  [issue](https://github.com/merameclabs/salsa/issues/new/choose). For anything larger than a
  small fix, open the issue before you write the code, so that the approach is agreed first.
  [`VISION.md`](VISION.md) says what Salsa is for and what comes first: a proposal that serves it
  is the easiest to say yes to.
- Everyone taking part is expected to follow the [code of conduct](CODE_OF_CONDUCT.md).

## The licence, and what contributing under it means

Salsa is source-available under the Business Source License 1.1, with Meramec Labs as the
licensor. It is not an open-source licence. [`LICENSE`](LICENSE) is the text that counts; in
short, you may copy, modify, redistribute and use Salsa, in production too, as long as you don't
offer it to third parties, hosted or embedded, in a paid product that competes with Meramec Labs'
paid versions of it. Each version becomes available under the Apache License 2.0 four years after
it is published.

For a contribution, that means:

- **You contribute under that licence.** There is no contributor licence agreement in this
  repository, and nothing here asks you to assign your copyright.
- **Your work becomes part of a product with a commercial licensor.** Others' use of it is limited
  as the licence says until its change date, and `LICENSE` invites people to ask Meramec Labs for
  other licensing arrangements. Meramec Labs may ask you for a separate agreement before it merges
  a substantial contribution, so that it can offer that contribution under those arrangements
  too. If these terms don't suit you, please don't send the change.
- **Each commit is signed off.** A `Signed-off-by` line (`git commit -s` adds it) certifies the
  [Developer Certificate of Origin](https://developercertificate.org/): that the work is yours to
  contribute, or that you have the right to submit it, under the project's licence.

  ```
  Signed-off-by: Your Name <you@example.com>
  ```

## Making a change

Salsa builds on Linux, in a Nix dev shell that pins the whole toolchain:

```sh
nix develop      # or `direnv allow`, once
just dev-ssh     # run Salsa on https://127.0.0.1:8443 with test SSH, VNC and RDP targets
just check       # cargo fmt --check, clippy with -D warnings, the TypeScript typecheck
just test        # the Rust tests and the web unit tests
just gate        # the gate: every check your change affects
```

[`docs/development.md`](docs/development.md) has the rest: what a first build takes, the recipes
that run Salsa, the browser suite (`just e2e`), the Python SDK's checks (`just sdk-test`), the
layout, and the rules the repository holds.

## Pull requests

- Keep a pull request to one change, with tests for what it changes. A bug's fix comes with a
  test that failed before it.
- `just check` and `just test` pass before you open it. CI runs them again, with `cargo deny`,
  the licence checks and the Python SDK's checks; its **ci ok** job is green when all of them are.
  GitHub may hold CI on a pull request from a fork until a maintainer approves the run.
- A change to what a person or an agent sees updates the guide that describes it
  (`docs/guides/`), and a change to the REST API changes `api/openapi.json` and the generated
  clients (`just sdk-gen`).
- Don't weaken a check to make it pass: no deleted, skipped or loosened tests, and no retries
  around a flaky one. If a check is wrong, say so in the pull request.
- New dependencies need a reason, and a licence that `deny.toml` allows.
- Prose (the documents, comments and messages) is in British English: "licence", "colour",
  "behaviour". Names in code and in other projects' terms keep their own spelling.

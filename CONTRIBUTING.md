# Contributing to Salsa

Thanks for your interest in Salsa. This page says how to propose a change;
[`docs/development.md`](docs/development.md) is the guide to building, running and checking one.

- **A security problem?** Don't open an issue: [`SECURITY.md`](SECURITY.md) says how to report it
  privately.
- **A bug or an idea?** Open an [issue](https://github.com/merameclabs/salsa/issues/new/choose).
  For anything larger than a small fix, open the issue before you write the code, so that the
  approach is agreed first.
- Everyone taking part is expected to follow the [code of conduct](CODE_OF_CONDUCT.md).

## Licence, and signing off your work

Salsa is source-available, under the licence in [`LICENSE`](LICENSE). It is not an open-source
licence: read it before you use or change Salsa.

Contributions are made under the project's licence, and you keep the copyright in yours. Each
commit carries a `Signed-off-by` line (`git commit -s` adds it), by which you certify the
[Developer Certificate of Origin](https://developercertificate.org/): that the work is yours to
contribute, or that you have the right to submit it, under the project's licence.

```
Signed-off-by: Your Name <you@example.com>
```

Meramec Labs may ask you for a separate agreement before it merges a substantial contribution, so
that it can offer that contribution under other licences too.

## Making a change

Everything runs in the Nix dev shell, which pins the whole toolchain:

```sh
nix develop      # or `direnv allow`, once
just check       # cargo fmt --check, clippy with -D warnings, the TypeScript typecheck
just test        # the Rust tests and the web unit tests
just gate        # the gate: every check your change affects
```

[`docs/development.md`](docs/development.md) has the rest: the recipes that run Salsa, the
browser suite (`just e2e`), the Python SDK's checks (`just sdk-test`), the layout, and the rules
the repository holds.

## Pull requests

- Keep a pull request to one change, with tests for what it changes. A bug's fix comes with a
  test that failed before it.
- `just check` and `just test` pass before you open it. CI runs them again, with `cargo deny` and
  the Python SDK's checks: a pull request merges when **ci ok** is green and the maintainer has
  reviewed it.
- Don't weaken a check to make it pass: no deleted, skipped or loosened tests, and no retries
  around a flaky one. If a check is wrong, say so in the pull request.
- New dependencies need a reason, and a licence that `deny.toml` allows.
- Prose (the documents, comments and messages) is in British English: "licence", "colour",
  "behaviour". Names in code and in other projects' terms keep their own spelling.
- A pull request from a fork runs CI only after the maintainer approves the run.

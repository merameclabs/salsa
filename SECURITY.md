# Security policy

Salsa is a remote-access gateway: it holds credentials and opens sessions to other machines. Reports
of security problems are welcome, and are handled before anything else.

## Reporting a vulnerability

**Report it privately. Please don't open a public issue, discussion or pull request for it.**

Use GitHub's private vulnerability reporting: on the repository's **Security** tab, choose
**Report a vulnerability**, or go straight to
<https://github.com/merameclabs/salsa/security/advisories/new>. Only the maintainers can read
the report.

If GitHub doesn't offer you that form, open an
[issue](https://github.com/merameclabs/salsa/issues/new/choose) that says only that you have a
security report and asks for a private channel. Put no details in it: a maintainer will answer
with one.

It helps to include:

- what an attacker can do, and what they need to begin with (network position, an account, a role,
  a target they control);
- the version (`salsa version` prints it; for a build from source, the commit) and how Salsa was
  installed (the container image, the release binary, or a build from source);
- the steps or a proof of concept, and the configuration that matters, with secrets removed.

## What to expect

- An acknowledgement within 7 days.
- An assessment, and the plan for a fix, once the report is reproduced. Questions and progress
  stay in the advisory's thread.
- A fix on `main` and in the next release, and a published advisory that credits you, unless you
  would rather not be named. Please keep the details private until the fix is out.

## Supported versions

Salsa is pre-1.0. Fixes go into `main` and the next release, and only the latest release is
supported: there are no backports to earlier ones.

## Scope

In scope: the `salsa` server and its processes, the browser client, the Salsa client
(`salsa-client`), the SDKs and embed packages, the published container image and release binary,
and this repository's workflows.

Out of scope: `salsa serve --dev` and the `just dev*` recipes, which run without sign-in for
development; the test hosts and stand-ins of `salsa-dev` and `tools/harness/`; and findings that
need an administrator of the Salsa server, or root on its host, to begin with.

[`docs/design/security.md`](docs/design/security.md) describes the security model: what Salsa
defends, and against whom.

## Checking a release

<!-- unpublished-note -->
> [!NOTE]
> Salsa's container image, release and packages are not published yet, so the commands here that
> pull `merameclabs/salsa`, download a release or install a published package don't work today.
> What works today is a build from source, in a clone of the repository:
> `nix develop -c just demo-local` runs Salsa on this machine with three targets, and
> `nix develop -c just release` builds the binary.

A release's files and its container image carry build provenance, signed through Sigstore by the
workflow that builds them (`.github/workflows/image.yml`). With the
[GitHub CLI](https://cli.github.com/):

```sh
gh attestation verify salsa-linux-x86_64.tar.gz --repo merameclabs/salsa
```

The release's `SHA256SUMS` lists the tarballs' hashes.

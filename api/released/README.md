# The last release

What a host depends on, as it was at the last release of each: the two packages' API reports
(`client.api.d.ts`, `elements.api.d.ts`) and the API's contract (`openapi.json`), gzipped, and
`release.json`, which has each one's version and its files' digests. The stability check
(`checks/embed/stability.py`, the gate's `embed.stability.released`) holds the tree to them: a
version has to fit what changed since
([the embedder's guide](../../docs/guides/embedding.md#versions-and-what-stays-stable)).

**Nobody edits these files.** They are gzipped so that a search of the tree finds each name once,
in the file that is edited; a file that isn't what `release.json` records fails the check.
`python3 -I checks/embed/stability.py record` writes them, and that is all that does.

## When the check fails

It prints every difference, and what the version has to be. Then one of:

- **Keep what the release has.** Something was removed or changed that needn't be: put it back
  (from 1.0.0 on, mark it deprecated instead, and it goes with the next major version).
- **Raise the version** to what the check names:
  - the packages': `version` in `web/packages/client/package.json` and
    `web/packages/elements/package.json`, the same in both; `@salsa/elements`' dependency on
    `@salsa/client`; `web/package.json`'s two dependencies, then `npm --prefix web install
    --package-lock-only --ignore-scripts --offline`; `VERSION` in
    `checks/52-embeddable-viewer-the-client-library/packages.py`;
    and the reports' first lines, `npm --prefix web run api`;
  - the API's: `info.version` in `api/openapi.json`, then `just sdk-gen`, which writes it as
    `@salsa/api`'s too (its `package.json`, `web/package.json`'s dependency and the lock's two
    entries): that package has the API's version, and the check fails when it doesn't.

Never run `record` to make the check pass: it says that a release was made.

## Making a release

Releasing is Salsa's owner's: the packages are published by hand, and a server's release carries
the API.

1. The check passes (`python3 -I checks/embed/stability.py`): each version is above the last
   release's by what changed. Its output is the list of what changed, for the release's notes.
2. `just packages` builds `target/packages/salsa-client-VERSION.tgz`,
   `salsa-elements-VERSION.tgz` and `salsa-api-VERSION.tgz` (the API's version). Each has
   `LICENSE.md` from `web/packages/LICENSE.md`: read it before you publish.
3. Publish them (`npm publish target/packages/salsa-client-VERSION.tgz`, then the other two).
4. `python3 -I checks/embed/stability.py record`, and commit `api/released/`: the tree as it is
   becomes the last release, for both the packages and the API.

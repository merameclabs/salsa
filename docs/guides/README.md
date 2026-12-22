# The guides

- [Using Salsa](user.md): the user's guide. Signing in, opening a connection, sessions,
  recordings, preferences, and directing an agent, confirming its actions and taking over.
- [Administering Salsa](admin.md): the administrator's guide, in the app. First run, connections,
  people and roles, live sessions and the audit log, agents' access, LLM providers.
- [Running Salsa](operator.md): installing and running the server, from its container image
  (`merameclabs/salsa`, the recommended way), the release binary or a build from source, and its
  CLI.
- [Directing agents](agents.md): connecting Claude Code and other agents.
- [Embedding Salsa](embedding.md): the embedder's guide, Salsa's parts in another application.

## Pictures

Every picture in a guide is taken by a test that drives the app, so a guide never shows an app
that has changed since.

- **A guide names a picture** as `![what it shows](images/NAME.png)`, NAME in lowercase letters,
  digits and dashes. The file is `docs/guides/images/NAME.png`, committed.
- **A test takes it** at the moment the guide describes, with
  `guideShot(pageOrLocator, 'NAME.png', { volatile: [locators…] })` from
  `web/tests/e2e/embed-shots.ts`. `volatile` names the parts that change from one run to the
  next (a clock, an id, a port), as elements, bands down from an element's top, an element's row
  across the whole picture, the rest of a row from an element's left edge (`after`: a random
  name, and what its width moves), or boxes: the picture shows them, but they aren't compared.
  `moving` names what a random name moves along its row (a button after a run's name): it is
  compared with the committed picture wherever along that row it matches best, so a renamed
  button is stale though its row is volatile. The user's and
  the administrator's pictures are taken by `web/tests/e2e/app-guides.spec.ts`, on a server of
  its own (so they show only what the walk made), and the embedder's by `embed-react.spec.ts` and
  `embed-iframe.spec.ts`.
- **A stale picture fails its test.** Each run compares what it takes with the committed picture.
  The test fails, naming the picture and where it changed, when the sizes differ, or when any
  16×16 square outside the volatile parts has more than 16 changed pixels (a renamed button, a
  reworded sentence, one letter), or when more than 0.5% of all of them have changed, however
  spread out. Two runs of an unchanged app differ by nothing at all outside the volatile parts,
  so name every part that changes (a clock, a random name and whatever its width pushes along, a
  cursor that blinks, a desktop's video), and wait for the screen a picture shows to be whole
  before taking it. A run's own picture is in the test's output directory (`web/test-results/…`).
- **A missing picture fails a check.** `embed.guide.shots` (`checks/embed/shots.py`) fails when a
  guide names a picture that isn't in `images/` or that no test takes.
- **Taking them again**, after a change to what the app shows:

  ```sh
  nix develop -c just guide-shots
  ```

  It runs every spec file that calls `guideShot`, once. Each picture it takes is compared with
  the one in `docs/guides/images/` as a test run compares it: one that is missing or stale there
  is written over it, and one that differs by no more than a run's noise is left byte for byte,
  so a change retakes only the pictures of what it changed. Each picture's line says which
  (`guideShot: NAME.png kept (…)`, `guideShot: NAME.png written: WHY`), and the run ends with the
  list of what it wrote. Look at those pictures, check that the guide's text still says what they
  show, and commit them with the change.

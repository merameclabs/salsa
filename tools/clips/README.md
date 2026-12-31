# Product clips

`just clips [NAME…]` records short clips of the real app, driven as a person drives it, for the
README and the guides. Each clip is one file, `scenes/NAME.mjs`, and comes out as:

| File | What it is |
|---|---|
| `target/clips/NAME.webm` | The full clip: VP9, up to 1920 pixels wide, 30 frames a second |
| `target/clips/NAME.webp` | The animation a page shows inline: 880 pixels wide, loops, under 3 MB |
| `target/clips/review/NAME-sheet.png` | Nine of its pictures on one sheet, to look at |

Nothing is committed: the clips are published on the `docs-media` branch, as the benchmark's are
on `bench-media`, and a page shows one with

```md
[![What it shows](https://github.com/merameclabs/salsa/raw/docs-media/NAME.webp)](https://github.com/merameclabs/salsa/raw/docs-media/NAME.webm)
```

## How it works

`record.mjs` starts the stage, opens the app in a headless Chromium (Playwright's), runs the
scene, and has ffmpeg make the files from the page's own pictures (DevTools' screencast), each
shown for as long as the page showed it. A screencast has no pointer, so the recorder draws one
where the mouse is, with a ring where it presses.

`stage` is a Salsa of its own (`salsa serve --dev` on the release binary: no sign-in, the browser
is an admin), with three targets whose names could be anyone's:

| Target | What it is |
|---|---|
| `web-01` | A shell on this machine, in the stage's own home (`clip.stage.home`) |
| `back-office` | A desktop of the stage's own over VNC: a window manager, and a page in a browser window |
| `back-office-rdp` | The same desktop over RDP |

Its state is empty at each start. With `SALSA_SLOT=N` its port is 8475 + 100 × N and its
directories end `-slotN`, so several can run at once. The head of `stage` lists its flags.

## Writing a scene

```js
// scenes/desktop-typing.mjs
export const stage = { size: '1040x560', page: 'welcome.html' };

export default async function (clip) {
  const { page } = clip;
  await page.goto(`${clip.url}/app/targets/${clip.targets.vnc}`);
  await page.getByTestId('app-session-status').filter({ hasText: 'Open' }).first().waitFor();
  await clip.start();                      // the recording starts here
  await clip.click({ x: 400, y: 300 });    // a point, a selector or a locator
  await clip.type('Hello from a person');
  await clip.pause(1200);                  // rest on the result before the loop starts again
}
```

- `stage` (optional): the desktop's `size` (960x600 unless given), the `page` its browser shows
  (a file of `desk/`), `prod`, the targets to tag prod (`['back-office']`), where the built-in
  policy holds an agent's acts for the person's Confirm, and `toml`, a string of TOML added to
  Salsa's config as it is, for a table the stage doesn't write (`'[embed]\norigins = […]\n'`;
  `stage --toml FILE` when you start the stage yourself).
- `viewport` (optional): the app's window, 1120 × 630 unless given. `theme`: `'light'` (the
  default) or `'dark'`.
- `clip.page` is Playwright's page, for waiting and for finding things. What the viewer should
  see a hand do goes through `clip.move`, `clip.click`, `clip.type` and `clip.press`, which move
  and type at a person's pace.
- `clip.start()` begins the recording and `clip.stop()` ends it (else the scene's return does).
  Set up before the start, and end on a second of the result.
- `clip.fast(4, fn)` plays what `fn` does four times faster, and `clip.cut(fn)` leaves it out.
  A clip with either says so in its caption ("waits shortened").
- `clip.api(method, path, body)` is one call of Salsa's API as the page's person,
  `clip.salsa([...args])` the `salsa` CLI on the stage's state, and `clip.sh(cmd, args)` a
  program with the desktop's `DISPLAY` (`xdotool`, to arrange its windows).
- An agent's model: `clip.anthropic()` sets up a provider from `ANTHROPIC_API_KEY` in the
  environment (with `ANTHROPIC_BASE_URL`, `ANTHROPIC_MODEL` and `ANTHROPIC_CA_FILE`, as `just
  demo-local` reads them) and returns its name, or null without a key. `clip.scripted([...steps])`
  sets up one that answers with the steps given (`tools/harness/README.md`, "An agent's LLM: the
  fake provider"): the agent loop, the target and the app are real, the model's answers are
  written beforehand, and the caption must not say otherwise.

## Trying a scene again and again

Start the stage yourself and leave it running: `record.mjs` then uses it, and leaves it running.

```sh
tools/clips/stage --size 1040x560 &         # prints one JSON line once Salsa listens
node tools/clips/record.mjs desktop-typing  # as often as it takes
kill %1                                     # stops Salsa and the hosts
just clips desktop-typing                   # the real run, on a fresh stage
```

A stage left running keeps the state the last run left, and takes its own flags, not the
scene's `stage`. A scene that fails leaves the page's picture in
`target/clips-work/NAME/failed.png`. `tools/harness/browser` opens the stage's URL to find a
selector.

## What a clip must be

- **Real.** The app, the session and the target are Salsa's own. Nothing is drawn over the page
  but the pointer.
- **Short.** 8 to 25 seconds, with no dead time at either end. The recorder warns outside that.
- **Legible at 880 pixels.** The default window is small on purpose. Keep the desktop near the
  size it is shown at (1040x560 fills the window; with the agent panel open, about 690x560), and
  use large type on a page of `desk/`.
- **Clean.** Names a reader believes, and nothing of the machine it was recorded on: no host
  name, user name, path, key or address. Never open a provider's settings in a clip.
- **Named for what it shows**: lower case with dashes (`hero`, `take-over`).

Look at the sheet, and play the clip, before it is published.

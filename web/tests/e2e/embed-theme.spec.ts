// Theming: a host's theme, the custom properties the embedder's guide lists
// (docs/guides/embedding.md, "Theming"), set on the plain example's page (web/examples/plain), is
// what each element draws with in its shadow root: the box around the picture of the terminal,
// the desktop and the player, and the terminal's colours in the live terminal (which the gateway
// draws its screen with too) and in the player of its recording; and a theme changed while a
// terminal is open and a recording plays redraws both, and reaches the gateway.

import { randomBytes } from 'node:crypto';
import { existsSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { type Locator, type Page, expect, test } from '@playwright/test';

import { sessionLines } from './app-helpers.ts';
import { type Desktop, desktopFor, env } from './desktop-helpers.ts';

let desktops: Desktop[] = [];
const files: string[] = [];
test.afterEach(async () => {
  await Promise.all(desktops.map((d) => d.done()));
  desktops = [];
  for (const f of files.splice(0)) rmSync(f, { force: true });
});

test.use({ viewport: { width: 1400, height: 1700 } });

/** The test's host theme, unlike the example's own and Salsa's defaults. */
const THEME = {
  box: [42, 10, 58],
  background: [10, 42, 26],
  foreground: [240, 224, 192],
  red: [255, 32, 80],
  green: [0, 64, 32],
} as const;

const hex = (rgb: readonly number[]) => `#${rgb.map((c) => c.toString(16).padStart(2, '0')).join('')}`;
const css = (rgb: readonly number[]) => `rgb(${rgb.join(', ')})`;

/**
 * Sets the theme as a host's style sheet does: the terminal's colours on the page's body, which
 * every element inherits, and the box's on each element. A constructed sheet, as the page's CSP
 * takes no inline style. The terminal's colours are given as a design system on modern CSS gives
 * them: the background a `light-dark()` of a `var()` of an `oklch()`, the red
 * `currentcolor` (the elements' text colour, an `oklab()`), the green a `color-mix()`, each the
 * sRGB colour of `THEME`; and the blue not a colour at all, which is Salsa's, with a warning.
 */
async function setTheme(page: Page): Promise<void> {
  const rules = `
body {
  color-scheme: dark;
  --host-bg: oklch(0.256093 0.048391 158.2135);
  --salsa-terminal-background: light-dark(#ffffff, var(--host-bg));
  --salsa-terminal-foreground: ${hex(THEME.foreground)};
  --salsa-terminal-green: color-mix(in srgb, rgb(0 128 64) 50%, black);
  --salsa-terminal-blue: 12px;
}
salsa-terminal, salsa-player { color: oklab(0.642479 0.23294 0.076512); --salsa-terminal-red: currentcolor; }
salsa-terminal, salsa-desktop, salsa-player { --salsa-background: ${hex(THEME.box)}; }`;
  await page.evaluate((text) => {
    const sheet = new CSSStyleSheet();
    sheet.replaceSync(text);
    document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet];
  }, rules);
}

/** The box's background in `element`'s shadow root. */
async function boxBackground(element: Locator): Promise<string> {
  return element.evaluate((e) => getComputedStyle(e.shadowRoot!.querySelector('.box')!).backgroundColor);
}

/** The colours the element's visible drawing surface shows, each `R,G,B`, with their pixel counts,
 * most first. */
async function screenColours(element: Locator): Promise<[string, number][]> {
  return element.evaluate((e) => {
    const canvas = [...e.shadowRoot!.querySelectorAll<HTMLCanvasElement>('canvas[part="screen"]')].find((c) => !c.hidden && c.width > 0);
    if (canvas === undefined) return [];
    const data = canvas.getContext('2d')!.getImageData(0, 0, canvas.width, canvas.height).data;
    const counts = new Map<string, number>();
    for (let i = 0; i < data.length; i += 4) {
      const key = `${data[i]},${data[i + 1]},${data[i + 2]}`;
      counts.set(key, (counts.get(key) ?? 0) + 1);
    }
    return [...counts].sort((a, b) => b[1] - a[1]);
  });
}

/** Waits until `element`'s screen is mostly the theme's background and shows a run of its red and
 * one of its green. */
async function expectThemedScreen(element: Locator): Promise<void> {
  await expect
    .poll(
      async () => {
        const colours = await screenColours(element);
        const count = (rgb: readonly number[]) => colours.find(([c]) => c === rgb.join(','))?.[1] ?? 0;
        return { most: colours[0]?.[0] ?? null, red: count(THEME.red) >= 100, green: count(THEME.green) >= 100 };
      },
      { timeout: 15_000 },
    )
    .toEqual({ most: THEME.background.join(','), red: true, green: true });
}

test("a host's theme colours every element: the terminal, the desktop and the player @embed", async ({ page }) => {
  test.setTimeout(90_000);
  const desk = await desktopFor(env('SALSA_E2E_STATE'));
  desktops.push(desk);
  const warnings: string[] = [];
  page.on('console', (m) => {
    if (m.type() === 'warning' && m.text().includes('terminal theme')) warnings.push(m.text());
  });
  await page.goto(env('SALSA_EMBED_HOST_URL'));
  await setTheme(page);
  const terminal = page.getByTestId('host-terminal');
  const desktop = page.getByTestId('host-desktop');
  const player = page.getByTestId('host-player');

  // The terminal: its box, and its session's colours, which the gateway's screen comes in.
  await page.getByTestId('host-open-dev-ssh').click();
  await expect.poll(() => terminal.evaluate((e) => (e as any).status.status), { timeout: 15_000 }).toBe('open');
  const session = (await terminal.evaluate((e) => (e as any).status.session)) as string;
  const word = `theme-${randomBytes(4).toString('hex')}`;
  const file = path.join(tmpdir(), `salsa-${word}`);
  files.push(file);
  await terminal.click();
  // A run of cells in red and one in green (palette 1 and 2, as their background), then a
  // sentinel, last.
  await page.keyboard.type(`printf '\\033[41m%40s\\033[0m\\n\\033[42m%40s\\033[0m\\n' '' ''; printf '%s-%s\\n' ${word} done | tee ${file}`);
  await page.keyboard.press('Enter');
  await expect.poll(() => (existsSync(file) ? readFileSync(file, 'utf8').trim() : null), { timeout: 10_000 }).toBe(`${word}-done`);
  await expect.poll(() => sessionLines(page, session), { timeout: 10_000 }).toContain(`${word}-done`);
  expect(await boxBackground(terminal)).toBe(css(THEME.box));
  // The session's own box takes the default background the gateway's screen says it has.
  await expect
    .poll(() => terminal.evaluate((e) => getComputedStyle(e.shadowRoot!.querySelector('.session')!).backgroundColor), { timeout: 10_000 })
    .toBe(css(THEME.background));
  await expectThemedScreen(terminal);
  // The one that isn't a colour, and only it, is named.
  expect(warnings).toEqual([expect.stringMatching(/blue \("12px"\)/)]);
  await page.getByTestId('host-terminal-close').click();

  // The player: its box, and the recording drawn in the theme's colours.
  const play = page.getByTestId(`host-play-${session}`);
  await expect(async () => {
    await page.getByTestId('host-recordings-refresh').click();
    await expect(play).toBeVisible({ timeout: 1_000 });
  }).toPass({ timeout: 15_000 });
  await play.click();
  await expect
    .poll(() => player.evaluate((e) => ((e as any).screenText() ?? []).join('\n')), { timeout: 30_000 })
    .toContain(`${word}-done`);
  expect(await boxBackground(player)).toBe(css(THEME.box));
  await expectThemedScreen(player);
  expect(warnings).toEqual([expect.stringMatching(/blue \("12px"\)/), expect.stringMatching(/blue \("12px"\)/)]);

  // The desktop: its box.
  await page.getByTestId(`host-open-${desk.target}`).click();
  await expect.poll(() => desktop.evaluate((e) => (e as any).status.status), { timeout: 15_000 }).toBe('open');
  expect(await boxBackground(desktop)).toBe(css(THEME.box));
});

/** Three themes a host switches between: its dark and
 * light schemes, and one a class on its body gives. */
const SCHEMES = {
  dark: { background: [12, 20, 48], red: [230, 40, 90] },
  light: { background: [235, 245, 255], red: [200, 60, 0] },
  sunny: { background: [250, 240, 200], red: [150, 20, 20] },
} as const;
type Scheme = (typeof SCHEMES)[keyof typeof SCHEMES];

/** Waits until `element`'s screen is mostly `scheme`'s background with a run of its red. */
async function expectScheme(element: Locator, scheme: Scheme): Promise<void> {
  await expect
    .poll(
      async () => {
        const colours = await screenColours(element);
        const red = colours.find(([c]) => c === scheme.red.join(','))?.[1] ?? 0;
        return { most: colours[0]?.[0] ?? null, red: red >= 100 };
      },
      { timeout: 15_000 },
    )
    .toEqual({ most: scheme.background.join(','), red: true });
}

/** OSC 11's answer as a program reads it, `rgb:RRRR/GGGG/BBBB`, for `rgb`. */
const osc11 = (rgb: readonly number[]) => `rgb:${rgb.map((c) => c.toString(16).padStart(2, '0').repeat(2)).join('/')}`;

test("a host's theme change restyles a terminal already open, its gateway and a player's recording @embed", async ({ page }) => {
  test.setTimeout(90_000);
  await page.emulateMedia({ colorScheme: 'dark' });
  await page.goto(env('SALSA_EMBED_HOST_URL'));
  // The host's theme follows the person's scheme (`light-dark()`), unless its own class says
  // otherwise, as a host's switch would.
  const bg = (k: 'dark' | 'light') => hex(SCHEMES[k].background);
  const red = (k: 'dark' | 'light') => hex(SCHEMES[k].red);
  await page.evaluate((text) => {
    const sheet = new CSSStyleSheet();
    sheet.replaceSync(text);
    document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet];
  }, `
body {
  color-scheme: light dark;
  --salsa-terminal-background: light-dark(${bg('light')}, ${bg('dark')});
  --salsa-terminal-red: light-dark(${red('light')}, ${red('dark')});
}
body.sunny { --salsa-terminal-background: ${hex(SCHEMES.sunny.background)}; --salsa-terminal-red: ${hex(SCHEMES.sunny.red)}; }`);
  const terminal = page.getByTestId('host-terminal');
  const player = page.getByTestId('host-player');

  await page.getByTestId('host-open-dev-ssh').click();
  await expect.poll(() => terminal.evaluate((e) => (e as any).status.status), { timeout: 15_000 }).toBe('open');
  const session = (await terminal.evaluate((e) => (e as any).status.session)) as string;
  const word = `scheme-${randomBytes(4).toString('hex')}`;
  // A program's question for the background colour (OSC 11), its answer written to a file.
  const ask = path.join(tmpdir(), `salsa-${word}.sh`);
  writeFileSync(
    ask,
    `s=$(stty -g); stty raw -echo; printf '\\033]11;?\\007'; IFS= read -r -d $'\\a' -t 5 a; stty "$s"; printf '%s\\n' "\${a#*;}" > "$1.part"; mv "$1.part" "$1"\n`,
  );
  files.push(ask);
  let asked = 0;
  const background = async (): Promise<string> => {
    asked += 1;
    const answer = `${ask}.${asked}`;
    files.push(answer);
    await page.keyboard.type(`bash ${ask} ${answer}`);
    await page.keyboard.press('Enter');
    await expect.poll(() => existsSync(answer), { timeout: 10_000 }).toBe(true);
    return readFileSync(answer, 'utf8').trim();
  };
  await terminal.click();
  // A run of cells in red (palette 1, as their background), then a sentinel, last.
  await page.keyboard.type(`printf '\\033[41m%40s\\033[0m\\n' ''; printf '%s-%s\\n' ${word} done`);
  await page.keyboard.press('Enter');
  await expect.poll(() => sessionLines(page, session), { timeout: 10_000 }).toContain(`${word}-done`);
  await expectScheme(terminal, SCHEMES.dark);
  expect(await background()).toBe(osc11(SCHEMES.dark.background));

  // The host's own switch: a class, then `refreshTheme()`. The cells already drawn take it, the
  // session's box, and the gateway's answer.
  await terminal.evaluate((e) => {
    document.body.classList.add('sunny');
    (e as any).refreshTheme();
  });
  await expectScheme(terminal, SCHEMES.sunny);
  expect(await terminal.evaluate((e) => getComputedStyle(e.shadowRoot!.querySelector('.session')!).backgroundColor)).toBe(css(SCHEMES.sunny.background));
  expect(await background()).toBe(osc11(SCHEMES.sunny.background));

  // The person's scheme: the elements follow it by themselves.
  await terminal.evaluate(() => document.body.classList.remove('sunny'));
  await page.emulateMedia({ colorScheme: 'light' });
  await expectScheme(terminal, SCHEMES.light);
  expect(await background()).toBe(osc11(SCHEMES.light.background));

  // A view back in the scrollback keeps its place through a switch: the gateway's diff of the new
  // colours writes no cell, and only output brings the view to the bottom.
  await page.keyboard.type(`seq 1 60; printf '%s-%s\\n' ${word} scrolled`);
  await page.keyboard.press('Enter');
  // The shell's prompt after it, at the gateway, and every diff of it drawn (the client's screen
  // is the gateway's): no output comes after.
  await expect
    .poll(async () => (await sessionLines(page, session)).split(`${word}-scrolled\n`)[1]?.trim() ?? '', { timeout: 10_000 })
    .not.toBe('');
  const shown = () =>
    terminal.evaluate((e) => {
      const t = (e as any).session.term;
      const b = t.buffer.active;
      const rows: string[] = [];
      for (let y = b.length - t.rows; y < b.length; y++) rows.push(b.getLine(y)?.translateToString(true) ?? '');
      return rows.join('\n');
    });
  await expect
    .poll(async () => (await shown()) === (await sessionLines(page, session)).split('\n').map((l) => l.trimEnd()).join('\n'), { timeout: 10_000 })
    .toBe(true);
  const place = await terminal.evaluate((e) => {
    const t = (e as any).session.term;
    t.scrollToTop();
    return t.getViewportY() as number;
  });
  expect(place).toBeGreaterThan(0);
  const before = (await terminal.evaluate((e) => (e as any).session.diffStats.lastSeq)) as number;
  await terminal.evaluate((e) => {
    document.body.classList.add('sunny');
    (e as any).refreshTheme();
  });
  await expect.poll(() => terminal.evaluate((e) => (e as any).session.diffStats.lastSeq), { timeout: 10_000 }).toBeGreaterThan(before);
  expect(await terminal.evaluate((e) => (e as any).session.term.getViewportY())).toBe(place);
  await expect.poll(async () => (await screenColours(terminal))[0]?.[0], { timeout: 10_000 }).toBe(SCHEMES.sunny.background.join(','));
  await terminal.evaluate((e) => {
    document.body.classList.remove('sunny');
    (e as any).refreshTheme();
  });
  await page.getByTestId('host-terminal-close').click();

  // A player's recording of it, drawn in the scheme it loaded in, then in the next.
  const play = page.getByTestId(`host-play-${session}`);
  await expect(async () => {
    await page.getByTestId('host-recordings-refresh').click();
    await expect(play).toBeVisible({ timeout: 1_000 });
  }).toPass({ timeout: 15_000 });
  await play.click();
  await expect
    .poll(() => player.evaluate((e) => ((e as any).screenText() ?? []).join('\n')), { timeout: 30_000 })
    .toContain(`${word}-done`);
  await expectScheme(player, SCHEMES.light);
  await page.emulateMedia({ colorScheme: 'dark' });
  await expectScheme(player, SCHEMES.dark);
});

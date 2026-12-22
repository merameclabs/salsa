// An agent draws on the person's view, on the --dev server, whose browser
// is the dev user and whose agent is dev: an MCP agent's `annotate` circles part of its desktop and
// leaves a note beside it, and the person's watching tab shows both where they are on the desktop,
// fitted and at 100%; the note's markup shows as text, under "In the agent's words", in the agent's
// style, and axe finds nothing; a `clear` removes them, and a `ttl_ms` of 2 s ends them on its own.
// While the person holds the session, `annotate` still draws and `act` is refused; a person's X
// dismisses a mark on their view alone. Cards at the desktop's edges stay whole inside it; Tab reaches
// the X, which keeps the focus through a redraw and gives it back to the desktop; the page's own
// focusing of the desktop goes to its input, past the X's; the marks end with the session.

import { randomBytes } from 'node:crypto';

import { type Locator, type Page, expect, test } from '@playwright/test';

import { appUrl, axeViolations, focused, panel, panelDrawn, panelOpen } from './app-helpers.ts';
import { devMcp } from './app-runs-helpers.ts';
import { type Desktop, desktopFor, env } from './desktop-helpers.ts';

// bypassCSP: axe's script, as the a11y specs run it (app-helpers.ts's axeViolations).
test.use({ viewport: { width: 1280, height: 800 }, bypassCSP: true });

/** The desktop's size: larger than the panel, so that fitted and 100% differ. */
const WIDTH = 1600;
const HEIGHT = 1000;

let desktop: Desktop | undefined;
let handle: string | undefined;
test.afterEach(async ({ page }) => {
  if (handle !== undefined) await devMcp(page, 'session_close', { handle }).catch(() => {});
  await desktop?.done();
  desktop = undefined;
  handle = undefined;
});

/** The circle around a "button" and the note beside it, in the desktop's pixels. */
const CIRCLE = { x: 600, y: 400, width: 200, height: 80 };
const NOTE = { x: 820, y: 420 };
const WORDS = 'Click <b>Sign in</b> & type the code <img src=x onerror=alert(1)>';

async function annotate(page: Page, args: Record<string, unknown>): Promise<Record<string, unknown>> {
  const r = await devMcp(page, 'annotate', { handle, space: 'screen', ...args });
  expect(r.isError, JSON.stringify(r.sc)).toBe(false);
  return r.sc;
}

const circleAndNote = {
  marks: [
    { type: 'circle', rect: CIRCLE, label: 'Sign in' },
    { type: 'note', at: NOTE, text: WORDS },
  ],
};

/** The shown canvas's box on the page. */
async function canvasBox(p: Locator): Promise<{ left: number; top: number; width: number; height: number }> {
  return p.getByTestId('app-session-desktop').evaluate((e) => {
    const canvas = [...e.shadowRoot!.querySelectorAll<HTMLElement>('canvas[part="screen"]')].find((c) => !c.hidden)!;
    const r = canvas.getBoundingClientRect();
    return { left: r.left, top: r.top, width: r.width, height: r.height };
  });
}

/** Expects the circle and the note's point where they are on the desktop as the canvas shows it. */
async function placed(p: Locator): Promise<void> {
  const c = await canvasBox(p);
  const k = c.width / WIDTH;
  expect(c.height / HEIGHT).toBeCloseTo(k, 2);
  const at = (x: number, y: number) => ({ x: c.left + x * k, y: c.top + y * k });
  await expect
    .poll(async () => {
      const circle = await p.locator('[data-testid="agent-mark"][data-kind="circle"]').boundingBox();
      const note = await p.locator('[data-testid="agent-mark"][data-kind="note"]').boundingBox();
      if (circle === null || note === null) return 'not shown';
      const near = (a: number, b: number) => Math.abs(a - b) <= 2;
      const want = at(CIRCLE.x, CIRCLE.y);
      const ok =
        near(circle.x, want.x) &&
        near(circle.y, want.y) &&
        near(circle.width, CIRCLE.width * k) &&
        near(circle.height, CIRCLE.height * k) &&
        near(note.x, at(NOTE.x, NOTE.y).x) &&
        near(note.y, at(NOTE.x, NOTE.y).y);
      return ok ? 'placed' : JSON.stringify({ circle, note, canvas: c, want });
    })
    .toBe('placed');
}

/** Chooses a Session menu item; the keyboard goes back to the desktop's input, past any mark's X. */
async function choose(page: Page, p: Locator, item: string): Promise<void> {
  await p.getByTestId('app-session-menu').click();
  await p.getByTestId(`app-session-menu-${item}`).click();
  await expect.poll(() => focused(page)).toBe('app-session-desktop');
  await expect.poll(() => inDesktop(p)).toBe('desktop-input');
}

test("an agent's circle and note show on the person's watching tab where they are on the desktop, as the agent's words, until cleared or their time ends @app", async ({ page }) => {
  test.setTimeout(120_000);
  desktop = await desktopFor(env('SALSA_E2E_STATE'), ['--size', `${WIDTH}x${HEIGHT}`]);
  const opened = await devMcp(page, 'session_open', { target: desktop.target, open_key: `marks-${randomBytes(4).toString('hex')}` });
  expect(opened.isError, JSON.stringify(opened.sc)).toBe(false);
  handle = opened.sc['handle'] as string;
  await page.goto(appUrl(`sessions/${handle}?kind=desktop`));
  const w = panel(page, `join.${handle}`);
  await panelOpen(w, 30_000);
  await panelDrawn(w);
  const marks = w.getByTestId('agent-mark');
  await expect(marks).toHaveCount(0);

  // The agent circles a button and leaves a note beside it.
  const drawn = await annotate(page, circleAndNote);
  expect(drawn['ids']).toEqual([1, 2]);
  expect(drawn['count']).toBe(2);
  await expect(marks).toHaveCount(2);
  const circle = w.locator('[data-testid="agent-mark"][data-kind="circle"]');
  const note = w.locator('[data-testid="agent-mark"][data-kind="note"]');
  // Fitted (the desktop is larger than the panel), then at 100%: where the rects are.
  expect((await canvasBox(w)).width).toBeLessThan(WIDTH);
  await placed(w);
  await choose(page, w, 'zoom-100');
  await expect.poll(async () => (await canvasBox(w)).width).toBe(WIDTH);
  await placed(w);
  await choose(page, w, 'zoom-fit');
  await expect.poll(async () => (await canvasBox(w)).width).toBeLessThan(WIDTH);
  await placed(w);

  // The agent's, in its words: the badge, the label, and the note's text as text, none of it markup.
  await expect(circle.locator('.mark-badge')).toHaveText('Agent');
  await expect(circle.locator('.mark-label')).toHaveText('Sign in');
  await expect(note.locator('.mark-words-label')).toHaveText("In the agent's words");
  await expect(note.locator('.mark-text')).toHaveText(WORDS);
  await expect(note.locator('.mark-text b, .mark-text img')).toHaveCount(0);
  await expect(w.getByTestId('agent-marks')).toHaveAttribute('aria-label', "The agent's marks");
  // Never over the page's controls: the layer is the canvas's box, and clips to it.
  const layer = await w.getByTestId('agent-marks').boundingBox();
  const c = await canvasBox(w);
  expect(Math.abs(layer!.x - c.left) <= 1 && Math.abs(layer!.width - c.width) <= 1).toBe(true);
  expect(await axeViolations(page)).toEqual([]);

  // A clear removes them; a ttl_ms of 2 s ends them on its own.
  await annotate(page, { clear: true });
  await expect(marks).toHaveCount(0);
  await annotate(page, { ...circleAndNote, ttl_ms: 2000 });
  await expect(marks).toHaveCount(2);
  await expect(marks).toHaveCount(0, { timeout: 10_000 });

  // The person takes over: act is refused as before, and annotate still draws.
  await w.getByTestId('app-lease-take-over').click();
  await expect(w.getByTestId('app-lease-state')).toContainText('You are in control');
  const act = await devMcp(page, 'act', { handle, actions: [{ type: 'click', x: 1, y: 1 }] });
  expect(act.isError).toBe(true);
  expect(act.sc['code']).toBe('control_revoked');
  await annotate(page, circleAndNote);
  await expect(marks).toHaveCount(2);
  await placed(w);
  // Its X dismisses a mark on this view; the other stays.
  await note.getByRole('button', { name: "Dismiss the agent's mark" }).click();
  await expect(note).toHaveCount(0);
  await expect(circle).toHaveCount(1);
});

/** The test id, else the class, of what has the focus inside the desktop's shadow root, with the
 * mark's id when it is a mark's X; `body` when the page's body has it. */
function inDesktop(p: Locator): Promise<string> {
  return p.getByTestId('app-session-desktop').evaluate((e) => {
    if (document.activeElement === document.body) return 'body';
    const a = e.shadowRoot?.activeElement as HTMLElement | null | undefined;
    if (a?.className === 'mark-close') return `mark-close ${a.closest<HTMLElement>('.mark')!.dataset['id']}`;
    return a?.dataset['testid'] ?? a?.className ?? '';
  });
}

/** Expects every mark's whole card (its badge, words and X) inside the shown desktop. */
async function cardsInside(p: Locator): Promise<void> {
  await expect
    .poll(async () => {
      const c = await canvasBox(p);
      const out = [];
      for (const card of await p.locator('.mark-card').all()) {
        const b = (await card.boundingBox())!;
        const right = b.x + b.width <= c.left + c.width + 1;
        const bottom = b.y + b.height <= c.top + c.height + 1;
        if (!(b.x >= c.left - 1 && b.y >= c.top - 1 && right && bottom)) out.push({ card: b, canvas: c });
      }
      return out.length === 0 ? 'inside' : JSON.stringify(out);
    })
    .toBe('inside');
}

test("an agent's marks at the desktop's edges keep their cards inside it, their X is reached by Tab and gives the focus back, and they end with the session @app", async ({ page }) => {
  test.setTimeout(120_000);
  desktop = await desktopFor(env('SALSA_E2E_STATE'), ['--size', `${WIDTH}x${HEIGHT}`]);
  const opened = await devMcp(page, 'session_open', { target: desktop.target, open_key: `marks-${randomBytes(4).toString('hex')}` });
  expect(opened.isError, JSON.stringify(opened.sc)).toBe(false);
  handle = opened.sc['handle'] as string;
  await page.goto(appUrl(`sessions/${handle}?kind=desktop`));
  const w = panel(page, `join.${handle}`);
  await panelOpen(w, 30_000);
  await panelDrawn(w);
  const marks = w.getByTestId('agent-mark');
  // The page's first-visit tip, and its first tip on an agent's session (that the person's hand
  // wins), lie over the desktop's top-right corner, above the marks as the page's own controls
  // are: the person dismisses them, and the circle's X there is theirs to reach.
  await w.getByTestId('app-session-tip-dismiss').click();
  await w.getByTestId('app-session-hand-tip-dismiss').click();

  // At the right and bottom edges and in the corners: a note as long as one can be, a box and a
  // circle with labels, a point, and a note at the top left.
  const long = 'Open the account settings, then choose Security. '.repeat(6).slice(0, 280);
  await annotate(page, {
    marks: [
      { type: 'note', at: { x: WIDTH - 20, y: HEIGHT - 20 }, text: long },
      { type: 'box', rect: { x: WIDTH - 150, y: 500, width: 140, height: 50 }, label: 'The account settings button' },
      { type: 'circle', rect: { x: WIDTH - 60, y: 5, width: 50, height: 30 }, label: 'Close' },
      { type: 'point', at: { x: 5, y: HEIGHT - 5 }, label: 'Here' },
      { type: 'note', at: { x: 10, y: 10 }, text: 'Start here.' },
    ],
  });
  await expect(marks).toHaveCount(5);
  // Fitted, at 100%, and in a narrower window: every card whole, inside the desktop.
  await cardsInside(w);
  await choose(page, w, 'zoom-100');
  await expect.poll(async () => (await canvasBox(w)).width).toBe(WIDTH);
  await cardsInside(w);
  await choose(page, w, 'zoom-fit');
  await expect.poll(async () => (await canvasBox(w)).width).toBeLessThan(WIDTH);
  const fitted = (await canvasBox(w)).width;
  await page.setViewportSize({ width: 900, height: 700 });
  await expect.poll(async () => (await canvasBox(w)).width).toBeLessThan(fitted);
  await cardsInside(w);
  expect(await axeViolations(page)).toEqual([]);

  // Each X is named for its mark.
  await expect(w.getByRole('button', { name: "Dismiss the agent's mark: The account settings button" })).toHaveCount(1);
  await expect(w.getByRole('button', { name: "Dismiss the agent's mark: Start here." })).toHaveCount(1);

  // From the keyboard: Tab from the control before the desktop (Follow along)
  // reaches a mark's X, and keeps it while the agent draws again; Enter dismisses the mark, and the
  // focus goes to the desktop's keyboard input.
  await w.getByTestId('app-lease-follow').focus();
  await page.keyboard.press('Tab');
  await expect.poll(() => inDesktop(w)).toBe('mark-close 1');
  await annotate(page, { marks: [{ type: 'point', at: { x: 300, y: 300 }, label: 'And here' }] });
  await expect(marks).toHaveCount(6);
  await expect.poll(() => inDesktop(w)).toBe('mark-close 1');
  await page.keyboard.press('Enter');
  await expect(marks).toHaveCount(5);
  await expect.poll(() => inDesktop(w)).toBe('desktop-input');
  // An X whose mark the agent clears gives the focus to the desktop too.
  await w.getByTestId('app-lease-follow').focus();
  await page.keyboard.press('Tab');
  await expect.poll(() => inDesktop(w)).toBe('mark-close 2');
  await annotate(page, { clear: true, marks: [{ type: 'note', at: { x: 400, y: 400 }, text: 'One left.' }] });
  await expect(marks).toHaveCount(1);
  await expect.poll(() => inDesktop(w)).toBe('desktop-input');
  await annotate(page, {
    marks: [
      { type: 'box', rect: { x: 200, y: 200, width: 100, height: 40 }, label: 'Two' },
      { type: 'circle', rect: { x: 600, y: 200, width: 100, height: 40 }, label: 'Three' },
    ],
  });
  await expect(marks).toHaveCount(3);
  // With marks up, every way the page gives the desktop the keyboard reaches its input, never an
  // X: Take over (the person's keys go to the desktop, and their Enter dismisses nothing), a click
  // beside the picture, and the page opened again.
  await w.getByTestId('app-lease-take-over').click();
  await expect(w.getByTestId('app-lease-state')).toContainText('You are in control');
  await expect.poll(() => inDesktop(w)).toBe('desktop-input');
  await page.keyboard.press('Enter');
  await expect(marks).toHaveCount(3);
  const host = (await w.getByTestId('app-session-desktop').boundingBox())!;
  const shown = await canvasBox(w);
  const beside = { x: host.x + host.width - 3, y: host.y + host.height - 3 };
  expect(beside.x > shown.left + shown.width || beside.y > shown.top + shown.height).toBe(true);
  await page.mouse.click(beside.x, beside.y);
  await expect.poll(() => inDesktop(w)).toBe('desktop-input');
  // By the pointer, as the person in control: the focus stays with the desktop, for their typing.
  await marks.first().getByRole('button', { name: "Dismiss the agent's mark" }).click();
  await expect(marks).toHaveCount(2);
  await expect.poll(() => inDesktop(w)).toBe('desktop-input');
  await w.getByTestId('app-lease-hand-back').click();
  await expect(w.getByTestId('app-lease-state')).toHaveText('The agent is in control.');
  await page.reload();
  await panelOpen(w, 30_000);
  // A dismissal was that page's alone: the page opened again shows the mark again.
  await expect(marks).toHaveCount(3);
  await expect.poll(() => inDesktop(w)).toBe('desktop-input');

  // The agent closes the session: its marks go with it, their ttl_ms not yet passed.
  await annotate(page, { marks: [{ type: 'note', at: { x: 100, y: 100 }, text: 'Still here?' }], ttl_ms: 60_000 });
  await expect(marks).toHaveCount(4);
  const closed = await devMcp(page, 'session_close', { handle });
  expect(closed.isError, JSON.stringify(closed.sc)).toBe(false);
  handle = undefined;
  await expect(marks).toHaveCount(0);
});

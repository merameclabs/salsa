// Live sessions' thumbnails, on the `--dev` server (whose browser is an admin): each card of the
// live list shows its session's screen. A terminal's shows its screen's text; a desktop's its
// newest still, which for a desktop that keeps changing is at most about a second old, and says
// how old it is.

import { type Locator, type Page, expect, test } from '@playwright/test';

import { appUrl, elementStatus, noSidewaysScroll, sessionOpen } from './app-helpers.ts';
import { type Desktop, desktopFor, env, x11 } from './desktop-helpers.ts';

let desktop: Desktop | null = null;
test.afterEach(async () => {
  await desktop?.done();
  desktop = null;
});

/** The live list's card for session `id`. */
function row(page: Page, id: string) {
  return page.getByTestId('app-live-card').filter({ has: page.getByTestId(`app-live-${id}`) });
}

/**
 * What `read` gives of `thumb`, its card scrolled back on screen first: a thumbnail is read only
 * while it is on screen, and the sessions other tests open on the same server meanwhile, newest
 * first in the list, push its card down and out of the window.
 */
function onScreen<T>(thumb: Locator, read: () => Promise<T>): () => Promise<T> {
  return async () => {
    await thumb.scrollIntoViewIfNeeded();
    return read();
  };
}

test('each live session shows a thumbnail: a terminal its text, a changing desktop a still at most about a second old @app', async ({ page }) => {
  test.setTimeout(120_000);
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;

  // A terminal with a line of its own on its screen.
  await page.goto(appUrl('targets/dev-ssh'));
  await sessionOpen(page);
  const term = (await elementStatus(page)).session!;
  await page.getByTestId('app-session-terminal').click();
  await page.keyboard.type(`printf 'thumb-%s\\n' $((6*7))`);
  await page.keyboard.press('Enter');

  // A desktop that keeps changing: its xterm prints the time ten times a second.
  const deskPage = await page.context().newPage();
  await deskPage.goto(appUrl(`targets/${desktop.target}`));
  await sessionOpen(deskPage);
  const desk = (await elementStatus(deskPage, 'app-session-desktop')).session!;
  x11(v, 'xdotool', ['mousemove', '200', '100']);
  x11(v, 'xdotool', ['type', '--delay', '20', 'while :; do date +%s.%N; sleep 0.1; done']);
  x11(v, 'xdotool', ['key', 'Return']);

  const live = await page.context().newPage();
  await live.goto(appUrl('live'));
  // The terminal's thumbnail is its screen's text, labelled for whose it is.
  const termThumb = row(live, term).getByTestId('app-live-thumb');
  const termText = termThumb.getByTestId('app-live-thumb-text');
  await expect.poll(onScreen(termThumb, () => termText.textContent()), { timeout: 10_000 }).toContain('thumb-42');
  await expect(termThumb.getByRole('img')).toHaveAccessibleName(/^The screen of .+’s terminal on dev-ssh$/);
  // Fresh, it says nothing of its age.
  await expect(termThumb.getByTestId('app-live-thumb-age')).toHaveCount(0);

  // A terminal whose output has filled its screen, with a line nearly as wide as it: the whole
  // screen shows in the frame, its newest rows and the wide line's end too, not just its top left.
  await page.getByTestId('app-session-terminal').click();
  await page.keyboard.type(`seq 1 200 | sed 's/^/line-/'; printf 'x%.0s' $(seq 1 $(($(stty size | cut -d' ' -f2) - 12))); printf ' RIGHT-%s\\n' END; printf 'BOTTOM-%s\\n' MARK`);
  await page.keyboard.press('Enter');
  const text = termThumb.getByTestId('app-live-thumb-text');
  await expect.poll(onScreen(termThumb, () => text.textContent()), { timeout: 10_000 }).toContain('BOTTOM-MARK');
  await expect(text).toContainText('RIGHT-END');
  await expect
    .poll(async () => {
      const frame = (await termThumb.getByRole('img').boundingBox())!;
      const drawn = (await text.boundingBox())!;
      return (
        drawn.x >= frame.x - 0.5 &&
        drawn.y >= frame.y - 0.5 &&
        drawn.x + drawn.width <= frame.x + frame.width + 0.5 &&
        drawn.y + drawn.height <= frame.y + frame.height + 0.5 &&
        // Scaled to fit, not merely small: it reaches across or down most of the frame.
        (drawn.width >= frame.width * 0.9 || drawn.height >= frame.height * 0.9)
      );
    }, { message: "the terminal's whole screen is drawn inside its frame", timeout: 5_000 })
    .toBe(true);
  // And laid out inside it: the frame holds nothing hidden past its edge, as app-overflow.spec.ts
  // measures (a transform drew the line small but laid it out at its whole width).
  const frame = termThumb.getByRole('img');
  expect(await frame.evaluate((f) => f.scrollWidth - f.clientWidth), 'the frame overflows sideways by').toBeLessThanOrEqual(1);
  expect(await frame.evaluate((f) => f.scrollHeight - f.clientHeight), 'the frame overflows downwards by').toBeLessThanOrEqual(1);

  // The desktop's is a JPEG still, labelled, whose age it says. Read again every second, each
  // still it shows is at most about a second old (the server answers one at most 800 ms old, or
  // waits for the next).
  const deskThumb = row(live, desk).getByTestId('app-live-thumb');
  const image = deskThumb.getByTestId('app-live-thumb-image');
  await expect(image).toBeVisible({ timeout: 10_000 });
  await expect(image).toHaveAccessibleName(new RegExp(`^The screen of .+’s desktop on ${desktop.target}$`));
  await expect.poll(onScreen(deskThumb, () => image.evaluate((e) => (e as HTMLImageElement).naturalWidth)), { timeout: 10_000 }).toBeGreaterThan(0);
  const age = deskThumb.getByTestId('app-live-thumb-age');
  let src = await image.getAttribute('src');
  for (let i = 0; i < 5; i++) {
    // The next read's still.
    await expect.poll(onScreen(deskThumb, () => image.getAttribute('src')), { timeout: 10_000 }).not.toBe(src);
    src = await image.getAttribute('src');
    const ms = Number(await deskThumb.getAttribute('data-age-ms'));
    expect(ms, `still ${i}'s age`).toBeLessThanOrEqual(1000);
    await expect(age).toHaveCount(0);
  }

  // The server's own answer: a JPEG, with its age in Salsa-Age-Ms.
  const answer = await live.request.get(`${appUrl('').replace(/\/app\/$/, '')}/api/v1/live-sessions/${desk}/thumbnail`, {
    headers: { 'Sec-Fetch-Site': 'same-origin' },
  });
  expect(answer.status()).toBe(200);
  expect(answer.headers()['content-type']).toBe('image/jpeg');
  expect(Number(answer.headers()['salsa-age-ms'])).toBeLessThanOrEqual(800);
  await deskPage.close();
  await live.close();
});

test("a session whose owner and target are long names with no space doesn't widen the live list at 1280 @app", async ({ page }) => {
  // An agent run's session (its who is `ru-…/for:USER`), as the whole suite leaves some open: the
  // list's row widened its table 205 px past its region.
  const session = {
    id: 're-0123456789abcdef01234567',
    kind: 'terminal',
    target: 'skill-target-with-a-long-name-0123456789abcdef0123456789abcd',
    principal: 'ru-a87cdaed7a1e49c5a0eea40a/for:u-42260e34ba1de6f33ea06658',
    who: 'ru-a87cdaed7a1e49c5a0eea40a/for:u-42260e34ba1de6f33ea06658',
    handle: 'sh-ed8b2c2f5c7faf783fa9caef',
    watch: null,
    started_at: '2026-11-30T10:00:00Z',
    participants: [],
  };
  await page.route('**/api/v1/live-sessions?**', (route) =>
    route.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify({ items: [session], next_cursor: null, total: 1 }) }),
  );
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto(appUrl('live'));
  await expect(page.getByTestId(`app-live-${session.id}`)).toBeVisible();
  await expect(page.getByTestId('app-live-who')).toHaveText(session.who);
  // As a card, which wraps them inside it…
  const card = page.getByTestId('app-live-card');
  expect(await card.evaluate((c) => c.scrollWidth - c.clientWidth), 'the card overflows sideways by').toBeLessThanOrEqual(1);
  expect(await page.getByTestId('app-live-grid').evaluate((g) => g.scrollWidth - g.clientWidth), 'the grid overflows sideways by').toBeLessThanOrEqual(1);
  await noSidewaysScroll(page);
  // …and as a row of the table.
  await page.getByTestId('app-live-view-table').check();
  const region = page.getByTestId('app-live-table-region');
  await expect(region).toBeVisible();
  expect(await region.evaluate((r) => r.scrollWidth - r.clientWidth), 'the list scrolls sideways by').toBeLessThanOrEqual(1);
  await noSidewaysScroll(page);
});

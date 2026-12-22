// The skipped lines in the app, on the `--dev` server. A flood
// makes the gateway skip lines for the page's congested terminal: a click on a marker, or the
// session menu's Skipped lines…, opens a dialog with the lines it stands for, which line L of
// `seq` holds as the number L; a page the recording doesn't reach yet says so and keeps More; an
// ended session's marker points to its recording. A watcher of an agent's terminal job on a slow
// link reads the lines it was spared from the watch session's recording, which the join names.

import { randomBytes } from 'node:crypto';

import { type Locator, type Page, expect, test } from '@playwright/test';

import { appUrl, focused, panel, panelElement, panelOpen } from './app-helpers.ts';
import { openInbox } from './app-inbox-helpers.ts';
import { type Gap, durableThrough, flood } from './app-recordings-helpers.ts';
import { rest } from './desktop-helpers.ts';
import { salsaUrl } from './helpers.ts';
import { SlowLink } from './link-helpers.ts';

/** Brings gap `index`'s marker of `terminal` into view (`revealGap`) and clicks it. */
async function clickMarker(page: Page, index: number, terminal: Locator = page.getByTestId('app-session-terminal')): Promise<void> {
  const point = await terminal.evaluate((e, k) => (e as unknown as { revealGap(k: number): { x: number; y: number } | null }).revealGap(k), index);
  expect(point).not.toBeNull();
  await page.mouse.click(point!.x, point!.y);
}

/** The dialog's lines, as numbers. */
async function shownNumbers(page: Page): Promise<number[]> {
  return (await page.getByTestId('app-skipped-lines').locator('li').allTextContents()).map(Number);
}

/** The list's gutter (its padding, which its scroll box doesn't clip) and the width its widest
 * marker needs: the last line's number and ". ", set in the list items' font. A marker wider than
 * the gutter shows only its last digits. */
async function markerRoom(page: Page): Promise<{ gutter: number; widest: number }> {
  return page.getByTestId('app-skipped-lines').evaluate((ol) => {
    const items = ol.querySelectorAll('li');
    const last = items[items.length - 1]!;
    const number = (ol as HTMLOListElement).start + items.length - 1;
    const probe = document.createElement('span');
    probe.style.font = getComputedStyle(last).font;
    probe.style.whiteSpace = 'pre';
    probe.textContent = `${number}. `;
    document.body.append(probe);
    const widest = probe.getBoundingClientRect().width;
    probe.remove();
    return { gutter: parseFloat(getComputedStyle(ol).paddingInlineStart), widest };
  });
}

/** Each number one more than the one before. */
function consecutive(numbers: number[]): boolean {
  return numbers.every((n, i) => i === 0 || n === numbers[i - 1]! + 1);
}

test("a skipped-lines marker in a live terminal shows its lines, from a click and from the session's menu @app", async ({ page }) => {
  test.setTimeout(180_000);
  const { id, gaps } = await flood(page);
  const newest = gaps.at(-1)!;
  await durableThrough(page, id, newest.first + newest.count - 1);

  // A click on the newest gap's marker: the dialog, its first page consecutive numbers.
  await clickMarker(page, gaps.length - 1);
  const dialog = page.getByTestId('app-skipped');
  await expect(dialog).toBeVisible();
  const n = newest.count;
  await expect(page.getByTestId('app-skipped-title')).toHaveText(n === 1 ? '1 line skipped' : `${n} lines skipped`);
  await expect(page.getByTestId('app-skipped-state')).toHaveText(`Showing ${Math.min(n, 1000)} of ${n} lines`, { timeout: 30_000 });
  const first = await shownNumbers(page);
  expect(first).toHaveLength(Math.min(n, 1000));
  expect(consecutive(first)).toBe(true);
  // Every line's number shows whole: the gutter holds the widest (the flood's lines are past 1,000).
  expect(newest.first + 1).toBeGreaterThan(1000);
  const room = await markerRoom(page);
  expect(room.widest).toBeGreaterThan(0);
  expect(room.gutter).toBeGreaterThanOrEqual(room.widest);
  // More, pressed from the keyboard: the next page goes on from there, and the focus stays on More.
  const more = page.getByTestId('app-skipped-more');
  if (n > 1000) {
    await expect(more).toHaveText('Show the next 1,000 lines');
    await more.focus();
    await page.keyboard.press('Enter');
    await expect.poll(async () => (await shownNumbers(page)).length, { timeout: 30_000 }).toBe(Math.min(n, 2000));
    expect(consecutive(await shownNumbers(page))).toBe(true);
    await expect.poll(() => focused(page)).toBe(n > 2000 ? 'app-skipped-more' : 'app-skipped-lines');
    const after = await markerRoom(page);
    expect(after.gutter).toBeGreaterThanOrEqual(after.widest);
  } else {
    await expect(more).toHaveCount(0);
  }
  // Close: the focus goes back to the terminal.
  await page.getByTestId('app-skipped-close').click();
  await expect(dialog).toBeHidden();
  await expect.poll(() => focused(page)).toBe('app-session-terminal');

  // The session menu's Skipped lines… opens the newest, and the gap select another.
  await page.getByTestId('app-session-menu').click();
  await page.getByTestId('app-session-menu-skipped').click();
  await expect(dialog).toBeVisible();
  await expect(page.getByTestId('app-skipped-title')).toHaveText(n === 1 ? '1 line skipped' : `${n} lines skipped`);
  await expect(page.getByTestId('app-skipped-state')).toHaveText(/^Showing \d+ of \d+ lines$/, { timeout: 30_000 });
  if (gaps.length > 1) {
    const other = gaps[0]!;
    const select = page.getByTestId('app-skipped-gap');
    await expect(select).toHaveAccessibleName('Skipped');
    await select.selectOption(`${other.first}+${other.count}`);
    await expect(page.getByTestId('app-skipped-title')).toHaveText(other.count === 1 ? '1 line skipped' : `${other.count} lines skipped`);
    await expect(page.getByTestId('app-skipped-state')).toHaveText(/^Showing \d+ of \d+ lines$/, { timeout: 30_000 });
    expect(consecutive(await shownNumbers(page))).toBe(true);
  }
  await page.getByTestId('app-skipped-close').click();
  await expect(dialog).toBeHidden();
});

test("a page the recording doesn't reach yet says so and keeps More @app", async ({ page }) => {
  test.setTimeout(180_000);
  const { id, gaps } = await flood(page);
  const newest = gaps.at(-1)!;
  await durableThrough(page, id, newest.first + newest.count - 1);
  // The first page answers as a live recording whose tail isn't durable yet: no lines, incomplete.
  // The next request reaches the server.
  const path = `/api/v1/recordings/${id}/lines`;
  await page.route(
    (url) => url.pathname === path,
    (route) => {
      const q = new URL(route.request().url()).searchParams;
      return route.fulfill({
        status: 200,
        contentType: 'application/json',
        body: JSON.stringify({ recording: id, first: Number(q.get('first')), count: Number(q.get('count')), lines: [], complete: false }),
      });
    },
    { times: 1 },
  );

  await page.getByTestId('app-session-menu').click();
  await page.getByTestId('app-session-menu-skipped').click();
  const n = newest.count;
  await expect(page.getByTestId('app-skipped-state')).toHaveText(`Showing 0 of ${n} lines`, { timeout: 30_000 });
  await expect(page.getByTestId('app-skipped-incomplete')).toHaveText('The recording doesn’t hold the rest of these lines yet.');
  await expect(page.getByTestId('app-skipped-lines')).toHaveCount(0);
  // More, pressed from the keyboard, asks again, and the lines come. The focus stays in the dialog
  // (it had shown no lines, so nothing else held it): on More while the gap has more, else on the
  // lines, as More goes.
  await page.getByTestId('app-skipped-more').focus();
  await page.keyboard.press('Enter');
  await expect(page.getByTestId('app-skipped-state')).toHaveText(`Showing ${Math.min(n, 1000)} of ${n} lines`, { timeout: 30_000 });
  await expect.poll(() => focused(page)).toBe(n > 1000 ? 'app-skipped-more' : 'app-skipped-lines');
  await expect(page.getByTestId('app-skipped-incomplete')).toHaveCount(0);
  const shown = await shownNumbers(page);
  expect(shown).toHaveLength(Math.min(n, 1000));
  expect(consecutive(shown)).toBe(true);
  await page.getByTestId('app-skipped-close').click();
  await expect(page.getByTestId('app-skipped')).toBeHidden();
});

test("an ended session's marker points to its recording @app", async ({ page }) => {
  test.setTimeout(180_000);
  const { id, gaps } = await flood(page);
  await page.keyboard.type('exit');
  await page.keyboard.press('Enter');
  await expect(page.getByTestId('app-session-status')).not.toHaveText('Open', { timeout: 15_000 });

  await clickMarker(page, gaps.length - 1);
  await expect(page.getByTestId('app-skipped')).toBeVisible();
  await expect(page.getByTestId('app-skipped-ended')).toHaveText(/This session’s skipped lines are in its recording\./);
  const play = page.getByTestId('app-skipped-play');
  await expect(play).toHaveAttribute('href', `/app/recordings/${id}`);
  await play.click();
  await expect(page).toHaveURL(appUrl(`recordings/${id}`));
  await expect(page.getByTestId('app-recording')).toBeVisible();
});

// A watched terminal job's skipped lines: a person
// watches the dev agent's tty job over a 300 kbit/s link, and the job's flood outruns it, so the
// watcher's terminal skips lines. The tab's session is the job's `HANDLE/JOB`, which is no
// recording's id: its `Joined` names the watch session's, and a click on a marker reads the lines
// from there.
test("a watcher of an agent's terminal job on a slow link reads the lines it skipped @app", async ({ page }) => {
  test.setTimeout(180_000);
  const link = SlowLink.start('watcher', salsaUrl(), '--delay', '20');
  const opened = await rest(page, 'POST', '/sessions', { target: 'dev-ssh', open_key: `skipped-${randomBytes(4).toString('hex')}` });
  expect(opened.status).toBe(201);
  const handle = opened.body['handle'] as string;
  try {
    const run = await rest(page, 'POST', `/sessions/${handle}/jobs`, { cmd: 'PS1="job$ " bash --norc --noprofile -i', tty: true, cols: 80, rows: 24, yield_ms: 1000 });
    expect(run.status).toBe(201);
    const job = run.body['job'] as string;

    // The app loads at no limit, its sessions on WSS, which the link carries; the watch opens.
    await page.goto(appUrl('?transport=wss', link.base));
    await openInbox(page);
    const row = page.locator('tr', { has: page.getByTestId(`app-inbox-session-${handle}`) });
    await row.getByTestId('app-inbox-session-watch').click();
    const w = panel(page, `join.${handle}/${job}`);
    await panelOpen(w);
    const terminal = panelElement(w);
    const status = await terminal.evaluate((e) => (e as unknown as { status: { session: string; recording: string } }).status);
    expect(status.session).toBe(`${handle}/${job}`);
    expect(status.recording).toMatch(/^s-[0-9a-f]{24}$/);

    // The link slows, and the job floods: the watcher's terminal skips lines.
    link.set('--down', '300');
    const typed = await rest(page, 'POST', `/sessions/${handle}/jobs/${job}`, { chars: 'seq 1 100000\n' });
    expect(typed.status).toBe(200);
    const gaps = () => terminal.evaluate((e) => [...(e as unknown as { gaps: Gap[] }).gaps]);
    await expect.poll(async () => (await gaps()).length, { timeout: 90_000 }).toBeGreaterThan(0);
    const all = await gaps();
    const newest = all.at(-1)!;
    await durableThrough(page, status.recording, newest.first + newest.count - 1);

    // A click on its marker: the lines, from the watch session's recording.
    await clickMarker(page, all.length - 1, terminal);
    await expect(page.getByTestId('app-skipped')).toBeVisible();
    const n = newest.count;
    await expect(page.getByTestId('app-skipped-title')).toHaveText(n === 1 ? '1 line skipped' : `${n} lines skipped`);
    await expect(page.getByTestId('app-skipped-state')).toHaveText(`Showing ${Math.min(n, 1000)} of ${n} lines`, { timeout: 30_000 });
    await expect(page.getByTestId('app-skipped-error')).toHaveCount(0);
    const shown = await shownNumbers(page);
    expect(shown).toHaveLength(Math.min(n, 1000));
    expect(consecutive(shown)).toBe(true);
    await page.getByTestId('app-skipped-close').click();
    await expect(page.getByTestId('app-skipped')).toBeHidden();
  } finally {
    try {
      await rest(page, 'DELETE', `/sessions/${handle}`);
    } finally {
      link.stop();
    }
  }
});

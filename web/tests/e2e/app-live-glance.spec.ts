// Live sessions and the audit log at a glance, on the `--dev` server (whose browser
// is an admin), with the lists' answers the test's own, so that each kind of session and entry is
// there at once:
// - Live sessions show as a grid of cards, each with its screen large enough to tell what is on
//   it, who, the target and its kind, who is in control and who watches, since when (its exact time
//   on hover), and Watch and End: three columns beside the navigation at 1280 × 800, two at
//   768 × 1024, nothing past a card's edge. A table shows them too, the person's choice, kept
//   across a reload.
// - The audit log says when as how long ago (its exact time on hover), what as a short phrase with
//   its family's icon (its name on hover; one new to the app by its name), and who by email.

import { type Page, type Route, expect, test } from '@playwright/test';

import { appUrl, noSidewaysScroll } from './app-helpers.ts';

const MINUTE = 60_000;

/** The page's clock, fixed (`page.clock.setFixedTime`), so that how long ago each time is doesn't
 * hang on how long the machine takes to get there, or a pause of its VM. */
const NOW = Math.floor(Date.now() / 1000) * 1000;

/** A time `ms` before NOW, as the server writes one. */
function before(ms: number): string {
  return new Date(NOW - ms).toISOString().replace(/\.\d+Z$/, 'Z');
}

const SESSIONS = [
  {
    id: 's-0123456789abcdef01234567',
    kind: 'terminal',
    target: 'dev-ssh',
    principal: 'u-0123456789abcdef01234567',
    who: 'alice@example.test',
    handle: null,
    watch: 's-0123456789abcdef01234567',
    started_at: before(5 * MINUTE),
    participants: [
      { name: 'alice@example.test', role: 'controller' },
      { name: 'frank@example.test', role: 'viewer' },
      { name: 'quinn@example.test', role: 'viewer' },
    ],
  },
  {
    id: 's-1123456789abcdef01234567',
    kind: 'desktop',
    target: 'dev-vnc',
    principal: 'ru-0123456789abcdef01234567/for:u-0123456789abcdef01234567',
    who: 'Agent run for alice@example.test',
    handle: 'sh-0123456789abcdef01234567',
    watch: 'sh-0123456789abcdef01234567',
    started_at: before(3 * 60 * MINUTE),
    participants: [],
  },
  {
    // The longest names: a 63-character target, and a who with no space.
    id: 's-2123456789abcdef01234567',
    kind: 'terminal',
    target: `wide-${'w'.repeat(58)}`,
    principal: 'u-2123456789abcdef01234567',
    who: `${'x'.repeat(64)}@example.test`,
    handle: null,
    watch: 's-2123456789abcdef01234567',
    started_at: before(20 * 1000),
    participants: [{ name: `${'x'.repeat(64)}@example.test`, role: 'controller' }],
  },
] as const;

/** A terminal's whole screen, `cols` × `rows`: wider than the cards' 16:10 frame, as an ordinary
 * 80 × 24 one is (a screen as wide as that was never zoomed to fit, and
 * spilled past its card). */
function screen(cols: number, rows: number): string {
  const lines = ['salsa-test$ uptime', ' 10:00 up 1 day', `salsa-test$ ls -la /etc ${'-'.repeat(cols)}`.slice(0, cols)];
  while (lines.length < rows - 1) lines.push(`drwxr-xr-x  2 root root 4096 Dec  1 10:00 entry-${lines.length}`.padEnd(cols, '.').slice(0, cols));
  lines.push('salsa-test$');
  return lines.join('\n');
}

/** Each terminal's screen: an 80 × 24 one, and a wide window's 130 × 42. */
const SCREENS: Readonly<Record<string, string>> = { [SESSIONS[0].id]: screen(80, 24), [SESSIONS[2].id]: screen(130, 42) };

/** The list's answer is SESSIONS, and each terminal's screen its SCREENS. */
async function answered(page: Page): Promise<void> {
  await page.route('**/api/v1/live-sessions?**', (route) =>
    route.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify({ items: SESSIONS, next_cursor: null, total: SESSIONS.length }) }),
  );
  await page.route('**/api/v1/live-sessions/*/thumbnail', (route) => {
    const id = new URL(route.request().url()).pathname.split('/').at(-2)!;
    return route.fulfill({ status: 200, contentType: 'text/plain; charset=utf-8', headers: { 'Salsa-Age-Ms': '0' }, body: SCREENS[id] ?? 'salsa-test$' });
  });
}

/** How far each terminal's text reaches past its frame, and how much of the frame's width or
 * height (whichever it reaches first) it fills: zoomed to fit, it fills one of them. */
function screens(page: Page) {
  return page.getByTestId('app-live-thumb-text').evaluateAll((all) =>
    all.map((pre) => {
      const p = pre.getBoundingClientRect();
      const f = pre.parentElement!.getBoundingClientRect();
      return {
        over: Math.max(p.right - f.right, p.bottom - f.bottom),
        fills: Math.max(p.width / f.width, p.height / f.height),
        ratio: f.width / f.height,
      };
    }),
  );
}

/** Each card's box, in page pixels, and how far its content reaches past its edge. */
function cards(page: Page) {
  return page.getByTestId('app-live-card').evaluateAll((all) =>
    all.map((c) => {
      const r = c.getBoundingClientRect();
      const frame = c.querySelector('.live-thumb-text, .live-thumb img, .live-thumb-none')!.getBoundingClientRect();
      return { top: Math.round(r.top), left: Math.round(r.left), over: c.scrollWidth - c.clientWidth, screen: Math.round(frame.width) };
    }),
  );
}

test('live sessions show as cards with their screen, who, where and who is in control, or as the table the person chose @app', async ({ page }) => {
  await answered(page);
  await page.clock.setFixedTime(NOW);
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto(appUrl('live'));
  // Cards, by default.
  await expect(page.getByTestId('app-live-card')).toHaveCount(3);
  await expect(page.getByTestId('app-live-table')).toHaveCount(0);
  await expect(page.getByTestId('app-live-view-grid')).toBeChecked();

  const person = page.getByTestId('app-live-card').filter({ has: page.getByTestId(`app-live-${SESSIONS[0].id}`) });
  await expect(person.getByTestId('app-live-who')).toHaveText('alice@example.test');
  await expect(person.getByRole('heading', { level: 2 })).toHaveText('alice@example.test');
  await expect(person.getByTestId('app-live-target')).toHaveText('dev-ssh');
  await expect(person).toContainText('Terminal');
  await expect(person.getByTestId('app-live-control')).toHaveText('In control: alice@example.test');
  await expect(person.getByTestId('app-live-watching')).toHaveText('Watching: frank@example.test, quinn@example.test');
  await expect(person.getByTestId('app-live-thumb-text')).toContainText('up 1 day');
  // Since when: how long ago, with its exact time on hover.
  const since = person.getByTestId(`app-live-${SESSIONS[0].id}`);
  await expect(since).toHaveText('Started 5 minutes ago');
  await expect(since.locator('time')).toHaveAttribute('title', /\d:\d\d/);
  await expect(person.getByTestId('app-live-watch')).toHaveAccessibleName('Watch alice@example.test’s session on dev-ssh');
  await expect(person.getByTestId('app-live-end')).toHaveAccessibleName('End alice@example.test’s session on dev-ssh');

  // An agent's desktop: its kind says so, no one is attached, and it is watched (by its handle) and
  // ended here (watching in depth).
  const agent = page.getByTestId('app-live-card').filter({ has: page.getByTestId(`app-live-${SESSIONS[1].id}`) });
  await expect(agent.getByTestId('app-live-who')).toHaveText('Agent run for alice@example.test');
  await expect(agent).toContainText('Desktop, an agent’s');
  await expect(agent.getByTestId('app-live-people')).toHaveText('No one');
  await expect(agent.getByTestId(`app-live-${SESSIONS[1].id}`)).toHaveText('Started 3 hours ago');
  await expect(agent.getByTestId('app-live-watch')).toHaveAttribute('href', `/app/sessions/${SESSIONS[1].handle}?kind=desktop`);
  await expect(agent.getByTestId('app-live-end')).toBeVisible();

  // Three columns beside the navigation at 1280, two on a tablet; each screen far larger than the
  // table's 160 px, and nothing reaches past a card's edge, the longest names' either.
  for (const [width, height, columns] of [
    [1280, 800, 3],
    [768, 1024, 2],
  ] as const) {
    await page.setViewportSize({ width, height });
    await expect
      .poll(async () => new Set((await cards(page)).filter((c, _, all) => c.top === all[0]!.top).map((c) => c.left)).size, { message: `columns at ${width}` })
      .toBe(columns);
    for (const card of await cards(page)) {
      expect(card.over, `a card at ${width} overflows by`).toBeLessThanOrEqual(1);
      expect(card.screen, `a card's screen at ${width}`).toBeGreaterThanOrEqual(240);
      expect(card.screen, `a card's screen at ${width}`).toBeLessThanOrEqual(width / columns);
    }
    // Each screen of text (the desktop's stub is one too), the terminals' wider than 16:10, zoomed
    // into its card's 16:10 frame.
    await expect.poll(async () => (await screens(page)).length, { message: `text screens at ${width}` }).toBe(3);
    await expect
      .poll(async () => (await screens(page)).every((s) => s.over <= 1 && s.fills >= 0.97 && s.fills <= 1.01 && Math.abs(s.ratio - 1.6) < 0.02), {
        message: `each terminal's screen at ${width} fits its 16:10 frame`,
      })
      .toBe(true);
    await noSidewaysScroll(page);
  }

  // The table, chosen: the same sessions, kept across a reload, and the cards again.
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.getByTestId('app-live-view-table').check();
  await expect(page.getByTestId('app-live-table').locator('tbody tr')).toHaveCount(3);
  await expect(page.getByTestId('app-live-grid')).toHaveCount(0);
  await expect(page.getByTestId('app-live-table')).toContainText('In control: alice@example.test');
  await page.reload();
  await expect(page.getByTestId('app-live-table').locator('tbody tr')).toHaveCount(3);
  await expect(page.getByTestId('app-live-view-table')).toBeChecked();
  for (const [width, height] of [
    [1280, 800],
    [768, 1024],
  ] as const) {
    await page.setViewportSize({ width, height });
    const region = page.getByTestId('app-live-table-region');
    await expect.poll(() => region.evaluate((r) => r.scrollWidth - r.clientWidth), { message: `the table at ${width} scrolls sideways by` }).toBeLessThanOrEqual(1);
    await noSidewaysScroll(page);
  }
  await page.getByTestId('app-live-view-grid').check();
  await page.reload();
  await expect(page.getByTestId('app-live-card')).toHaveCount(3);
});

test('a session whose node didn’t say who is attached says so, not that no one is @app', async ({ page }) => {
  // On a cluster, another node holds it and didn't answer in time: its
  // participants are null, which is no one known, not no one.
  const unknown = { ...SESSIONS[0], participants: null };
  await page.route('**/api/v1/live-sessions?**', (route) =>
    route.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify({ items: [unknown], next_cursor: null, total: 1 }) }),
  );
  await page.route('**/api/v1/live-sessions/*/thumbnail', (route) => route.fulfill({ status: 404, contentType: 'application/problem+json', body: '{}' }));
  await page.clock.setFixedTime(NOW);
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto(appUrl('live'));
  const people = page.getByTestId('app-live-card').getByTestId('app-live-people');
  await expect(people).toHaveText('Unknown: the server that holds it didn’t answer');
  await expect(page.getByTestId('app-live-unknown')).toBeVisible();
  await page.getByTestId('app-live-view-table').check();
  await expect(page.getByTestId('app-live-table').getByTestId('app-live-people')).toHaveText('Unknown: the server that holds it didn’t answer');
  await noSidewaysScroll(page);
});

/** An entry of the audit log, as `audit_list` answers it. */
function entry(seq: number, at: string, action: string, who: string, detail: Record<string, unknown> = {}) {
  return { seq, at, actor: `u-${String(seq).padStart(24, '0')}`, action, subject: `s-${String(seq).padStart(24, '0')}`, detail, who, names: {} };
}

test('the audit log says when as how long ago, what as a phrase with its icon, and who by email @app', async ({ page }) => {
  const entries = [
    entry(3, before(5 * MINUTE), 'session.ended', 'frank@example.test', { owner: 'u-1', target: 'dev-ssh' }),
    entry(2, before(2 * 24 * 60 * MINUTE), 'skill.set', 'alice@example.test'),
    entry(1, before(3 * 1000), 'brand.new', 'alice@example.test'),
  ];
  await page.route(
    (url) => url.pathname === '/api/v1/audit',
    (route: Route) => route.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify({ items: entries, next_cursor: null }) }),
  );
  await page.clock.setFixedTime(NOW);
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto(appUrl('audit'));
  const row = (seq: number) => page.getByTestId('app-audit-table').locator('tr', { has: page.getByTestId(`app-audit-${seq}`) });
  await expect(row(3)).toBeVisible();

  // When: how long ago, its exact time on hover.
  await expect(row(3).getByTestId('app-audit-3')).toHaveText('5 minutes ago');
  await expect(row(3).locator('time')).toHaveAttribute('title', /\d:\d\d/);
  await expect(row(2).getByTestId('app-audit-2')).toHaveText('2 days ago');
  await expect(row(1).getByTestId('app-audit-1')).toHaveText('now');
  // What: a phrase, its family's icon before it, its name on hover; a new action by its name.
  const what = row(3).getByTestId('app-audit-action-cell');
  await expect(what).toHaveText('Ended someone’s session');
  await expect(what).toHaveAttribute('title', 'session.ended');
  await expect(what.locator('svg.ds-icon')).toHaveCount(1);
  await expect(row(2).getByTestId('app-audit-action-cell')).toHaveText('Saved a skill');
  await expect(row(1).getByTestId('app-audit-action-cell')).toHaveText('brand.new');
  await expect(row(1).getByTestId('app-audit-action-cell').locator('svg.ds-icon')).toHaveCount(1);
  // The icons are the families': a session's is not a skill's.
  const icon = (seq: number) => row(seq).getByTestId('app-audit-action-cell').locator('svg').innerHTML();
  expect(await icon(3)).not.toBe(await icon(2));
  // Who: their email, their id on hover.
  await expect(row(3).getByTestId('app-audit-who')).toHaveText('frank@example.test');
  await expect(row(3).getByTestId('app-audit-who')).toHaveAttribute('title', entries[0]!.actor);

  // At a tablet's width too, the table fits: nothing scrolls sideways.
  for (const [width, height] of [
    [1280, 800],
    [768, 1024],
  ] as const) {
    await page.setViewportSize({ width, height });
    const region = page.getByTestId('app-audit-table-region');
    await expect.poll(() => region.evaluate((r) => r.scrollWidth - r.clientWidth), { message: `the table at ${width} scrolls sideways by` }).toBeLessThanOrEqual(1);
    await noSidewaysScroll(page);
  }
});

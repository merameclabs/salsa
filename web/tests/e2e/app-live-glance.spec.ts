// Live sessions and the audit log at a glance, on the `--dev` server (whose browser
// is an admin), with the lists' answers the test's own, so that each kind of session and entry is
// there at once:
// - Live sessions show as a grid of cards, each with its screen large enough to tell what is on
//   it, who, its state in a word (a dot before it), the target and its kind, who is in control and
//   who watches, since when (its exact time on hover), and Watch and End: three columns beside the navigation at 1280 × 800, two at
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

/** A screen with one line written on it: its prompt, the blanks to its 80th column, and 23 blank
 * rows under it. */
const FRESH = `${'salsa-test$'.padEnd(80)}\n${Array.from({ length: 23 }, () => ' '.repeat(80)).join('\n')}`;

/** The list's answer is SESSIONS, and each terminal's screen its SCREENS. */
async function answered(page: Page): Promise<void> {
  await page.route('**/api/v1/live-sessions?**', (route) =>
    route.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify({ items: SESSIONS, next_cursor: null, total: SESSIONS.length }) }),
  );
  await page.route('**/api/v1/live-sessions/*/thumbnail', (route) => {
    const id = new URL(route.request().url()).pathname.split('/').at(-2)!;
    // The desktop's stub is five seconds old; the terminals' screens are fresh.
    return route.fulfill({ status: 200, contentType: 'text/plain; charset=utf-8', headers: { 'Salsa-Age-Ms': id in SCREENS ? '0' : '5200' }, body: SCREENS[id] ?? FRESH });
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
        text: pre.textContent,
        zoom: (pre as HTMLElement).style.zoom,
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
  // In control of her own session, as the card's name says: no line repeats it.
  await expect(person.getByTestId('app-live-control')).toHaveCount(0);
  await expect(person.getByTestId('app-live-watching')).toHaveText('Watching: frank@example.test, quinn@example.test');
  // Its state, a dot and a word beside who: someone watches it.
  await expect(person.getByTestId('app-live-state')).toHaveText('Watched');
  await expect(person.getByTestId('app-live-state')).toHaveAttribute('data-tone', 'info');
  await expect(person.getByTestId('app-live-thumb-text')).toContainText('up 1 day');
  // A fresh screen says nothing of its age; one that is behind says how old it is.
  await expect(person.getByTestId('app-live-thumb-age')).toHaveCount(0);
  await expect(page.getByTestId('app-live-thumb-age')).toHaveText(['5 s ago']);
  // Since when: how long ago, with its exact time on hover.
  const since = person.getByTestId(`app-live-${SESSIONS[0].id}`);
  await expect(since).toHaveText('5 minutes ago');
  await expect(since.locator('time')).toHaveAttribute('title', /\d:\d\d/);
  await expect(person.getByTestId('app-live-watch')).toHaveAccessibleName('Watch alice@example.test’s session on dev-ssh');
  await expect(person.getByTestId('app-live-end')).toHaveAccessibleName('End alice@example.test’s session on dev-ssh');

  // An agent's desktop: its kind says so, no one is attached, and it is watched (by its handle) and
  // ended here (watching in depth).
  const agent = page.getByTestId('app-live-card').filter({ has: page.getByTestId(`app-live-${SESSIONS[1].id}`) });
  await expect(agent.getByTestId('app-live-who')).toHaveText('Agent run for alice@example.test');
  await expect(agent).toContainText('Desktop · agent');
  // No one is attached, which its state says: no line repeats it.
  await expect(agent.getByTestId('app-live-people')).toHaveCount(0);
  await expect(agent.getByTestId('app-live-state')).toHaveText('Unattended');
  // A person alone in their own session is connected.
  await expect(page.getByTestId('app-live-card').filter({ has: page.getByTestId(`app-live-${SESSIONS[2].id}`) }).getByTestId('app-live-state')).toHaveText('Connected');
  // One Watch, the card's one boxed button, at its start; End, quiet, at its end.
  await expect(person.getByTestId('app-live-watch')).toHaveClass(/secondary/);
  await expect(person.getByTestId('app-live-end')).toHaveClass(/quiet/);
  const [watchBox, endBox, cardBox] = await Promise.all([person.getByTestId('app-live-watch').boundingBox(), person.getByTestId('app-live-end').boundingBox(), person.boundingBox()]);
  expect(watchBox!.x - cardBox!.x).toBeLessThan(24);
  expect(cardBox!.x + cardBox!.width - (endBox!.x + endBox!.width)).toBeLessThan(24);
  await expect(agent.getByTestId(`app-live-${SESSIONS[1].id}`)).toHaveText('3 hours ago');
  await expect(agent.getByTestId('app-live-watch')).toHaveAttribute('href', `/app/sessions/${SESSIONS[1].handle}?kind=desktop`);
  await expect(agent.getByTestId('app-live-end')).toBeVisible();

  // Three columns beside the navigation at 1280, two on a tablet; each screen far larger than the
  // table's 112 px, and nothing reaches past a card's edge, the longest names' either.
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
      .poll(
        async () =>
          (await screens(page))
            .filter((s) => s.text !== 'salsa-test$')
            .map((s) => s.over <= 1 && s.fills >= 0.97 && s.fills <= 1.01 && Math.abs(s.ratio - 1.6) < 0.02),
        { message: `each terminal's screen at ${width} fits its 16:10 frame` },
      )
      .toEqual([true, true]);
    // A screen with one line on it shows what is written, not its blanks, at a size to read: its
    // text grown by 1.3 and no more, inside its frame.
    await expect
      .poll(async () => (await screens(page)).filter((s) => s.text === 'salsa-test$').map((s) => [s.zoom, s.over <= 1, s.fills < 0.9]), { message: `a fresh screen at ${width}` })
      .toEqual([['1.3', true, true]]);
    await noSidewaysScroll(page);
  }

  // The table, chosen: the same sessions, kept across a reload, and the cards again.
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.getByTestId('app-live-view-table').check();
  await expect(page.getByTestId('app-live-table').locator('tbody tr')).toHaveCount(3);
  await expect(page.getByTestId('app-live-grid')).toHaveCount(0);
  await expect(page.getByTestId('app-live-table')).toContainText('Watching: frank@example.test, quinn@example.test');
  await expect(page.getByTestId('app-live-table').getByTestId('app-live-control')).toHaveCount(0);
  // Its columns: the target with its kind under it, and the state's word over who is attached.
  await expect(page.getByTestId('app-live-table').locator('thead th')).toHaveText(['Since', 'Screen', 'Who', 'Target', 'State', 'Actions']);
  await expect(page.getByTestId('app-live-table').getByTestId('app-live-state')).toHaveText(['Watched', 'Unattended', 'Connected']);
  await expect(page.getByTestId('app-live-table').locator('tbody tr').nth(1)).toContainText('Desktop · agent');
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
  await expect(page.getByTestId('app-live-card').getByTestId('app-live-state')).toHaveText('Unknown');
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

/** The roles of the audit table's parts as the browser's accessibility tree has them (what a
 * screen reader is given), counted. */
async function tableRoles(page: Page): Promise<Record<string, number>> {
  const client = await page.context().newCDPSession(page);
  const { nodes } = (await client.send('Accessibility.getFullAXTree')) as { nodes: { ignored?: boolean; role?: { value?: string } }[] };
  await client.detach();
  const counts: Record<string, number> = {};
  for (const node of nodes) {
    const role = node.ignored ? undefined : node.role?.value;
    if (role !== undefined && ['table', 'row', 'columnheader', 'rowheader', 'cell', 'gridcell'].includes(role)) counts[role] = (counts[role] ?? 0) + 1;
  }
  return counts;
}

test('on a phone the audit log folds its filters and shows each entry as a block, still a table to a screen reader @app', async ({ page }) => {
  const entries = [
    entry(3, before(5 * MINUTE), 'session.ended', 'frank@example.test', { owner: 'u-1', target: `wide-${'w'.repeat(58)}` }),
    entry(2, before(2 * 24 * 60 * MINUTE), 'skill.set', `${'x'.repeat(64)}@example.test`),
  ];
  await page.route(
    (url) => url.pathname === '/api/v1/audit',
    (route: Route) => route.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify({ items: entries, next_cursor: null }) }),
  );
  await page.clock.setFixedTime(NOW);
  await page.setViewportSize({ width: 390, height: 800 });
  await page.goto(appUrl('audit'));
  const table = page.getByTestId('app-audit-table');
  await expect(table.locator('tbody tr')).toHaveCount(2);

  // The filters are folded under Filters, which opens them; the entries have the screen.
  const fold = page.getByTestId('app-audit-fold');
  await expect(fold).toBeVisible();
  await expect(fold).toHaveText('Filters');
  await expect(page.getByTestId('app-audit-action')).toBeHidden();
  await expect(page.getByTestId('app-audit-find')).toBeHidden();
  const first = (await table.locator('tbody tr').first().boundingBox())!;
  expect(first.y, 'the first entry is on the first screen').toBeLessThan(400);

  // Each entry is a block: what and when on its first line, then who, the subject and the detail,
  // each on a line of its own under it, inside the page.
  const row = table.locator('tr', { has: page.getByTestId('app-audit-3') });
  const box = async (testId: string) => (await row.getByTestId(testId).boundingBox())!;
  const [what, when, who, subject, detail] = await Promise.all(['app-audit-action-cell', 'app-audit-3', 'app-audit-who', 'app-audit-subject-cell', 'app-audit-detail'].map(box));
  expect(Math.abs(what!.y + what!.height / 2 - (when!.y + when!.height / 2)), 'what and when share a line').toBeLessThanOrEqual(4);
  expect(when!.x, 'when is after what').toBeGreaterThan(what!.x + what!.width - 1);
  expect(who!.y).toBeGreaterThanOrEqual(what!.y + what!.height - 1);
  expect(subject!.y).toBeGreaterThanOrEqual(who!.y + who!.height - 1);
  expect(detail!.y).toBeGreaterThanOrEqual(subject!.y + subject!.height - 1);
  for (const b of [what!, when!, who!, subject!, detail!]) {
    expect(b.x, 'inside the page').toBeGreaterThanOrEqual(0);
    expect(b.x + b.width, 'inside the page').toBeLessThanOrEqual(390);
  }
  const region = page.getByTestId('app-audit-table-region');
  expect(await region.evaluate((r) => r.scrollWidth - r.clientWidth), 'the table scrolls sideways by').toBeLessThanOrEqual(1);
  await noSidewaysScroll(page);

  // To a screen reader it is the table it was: its rows, each one's header (when) and four cells,
  // under the five columns' headings, which are there for it alone.
  const roles = await tableRoles(page);
  expect(roles['table']).toBe(1);
  expect(roles['row']).toBe(3);
  expect(roles['columnheader']).toBe(5);
  expect(roles['rowheader']).toBe(2);
  expect((roles['cell'] ?? 0) + (roles['gridcell'] ?? 0)).toBe(8);
  await expect(table.getByRole('columnheader')).toHaveText(['When', 'Who', 'What', 'Subject', 'Detail']);

  // Filters opens them, Find beside the last; a filter in use shows them from the start.
  await fold.click();
  await expect(page.getByTestId('app-audit-action')).toBeVisible();
  await expect(page.getByTestId('app-audit-find')).toBeVisible();
  await noSidewaysScroll(page);
  await page.goto(appUrl('audit?action=session.'));
  await expect(page.getByTestId('app-audit-action')).toBeVisible();
  await expect(page.getByTestId('app-audit-action')).toHaveValue('session.');

  // Wider than a phone there is no Filters: the fields are there, and the entries are rows.
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto(appUrl('audit'));
  await expect(page.getByTestId('app-audit-action')).toBeVisible();
  await expect(page.getByTestId('app-audit-fold')).toBeHidden();
  const wide = await Promise.all(['app-audit-action-cell', 'app-audit-who'].map(box));
  expect(Math.abs(wide[0]!.y + wide[0]!.height / 2 - (wide[1]!.y + wide[1]!.height / 2)), 'who and what share a row').toBeLessThanOrEqual(4);
});

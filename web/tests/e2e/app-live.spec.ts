// The live sessions and the audit log in the app, on the login server (alice ops, frank
// admin, quinn auditor). Other tests' sessions run on the same server, so each assertion names its
// own session's row.
// - The list follows sessions as they start and end, with who, where and who is attached; an
//   admin's home counts them. An admin watches a person's session from the list (the workspace's
//   join, named in its participant list) and ends another, which its person sees; both are
//   audited (session.watched, session.ended). An auditor reads the list, with no Watch or End.
//   No one is offered Watch unlisted: this server doesn't allow it (invisible monitoring).
//   (The list shows as cards, the default: app-live-glance.spec.ts has the table.)
//   What the admin watches is named by its target and whose it is; a person who joins their own
//   by its link, and reads no list of live sessions, sees its id.
// - The audit log is found by what, who and when, and exported as JSON Lines; an auditor reads it.
//   Its Detail names a session's owner as its Who names the actor. Its filters stand in one row at
//   one height, Find beside them, with their hints and To's error under the row;
//   Recordings' line up with an error under a field or none, Find beside them.
// - Someone who is neither sees the forbidden state, and the banner has neither.

import { readFileSync } from 'node:fs';

import { type Page, expect, test } from '@playwright/test';

import { appSignedIn, appUrl, elementStatus, expectTitle, headingFocused, joinUrl, meOf, noSidewaysScroll, panel, panelOpen, sessionOpen } from './app-helpers.ts';
import { pageApi } from './app-inbox-helpers.ts';
import { localDay } from './app-recordings-helpers.ts';
import { env, sshTargetFor } from './desktop-helpers.ts';
import { loginUrl } from './helpers.ts';

/** On the login server, as the page's user: opens `target` in the app, and its session's id. */
async function openAs(page: Page, target: string): Promise<string> {
  await page.goto(appUrl(`targets/${target}`, loginUrl()));
  await sessionOpen(page);
  return (await elementStatus(page)).session!;
}

/** The live list's card for session `id`. */
function row(page: Page, id: string) {
  return page.getByTestId('app-live-card').filter({ has: page.getByTestId(`app-live-${id}`) });
}

/** The audit list's actions, by name (each cell shows its phrase). */
function actionsOf(page: Page): Promise<(string | undefined)[]> {
  return page.getByTestId('app-audit-action-cell').evaluateAll((cells) => cells.map((c) => (c as HTMLElement).dataset.action));
}

test('an admin sees, watches and ends live sessions as they start and end, and an auditor reads them @app', async ({ browser }) => {
  test.setTimeout(150_000);
  const alice = await appSignedIn(browser, 'alice@example.test');
  const frank = await appSignedIn(browser, 'frank@example.test', 'live');
  const quinn = await appSignedIn(browser, 'quinn@example.test', 'live');
  const frankId = (await meOf(frank)).id;
  const aliceId = (await meOf(alice)).id;

  // The list follows a session as it starts: frank's page shows it without a reload.
  await expect(frank.getByTestId('app-live')).toContainText('Every session running on this server now.');
  const first = await openAs(alice, 'dev-ssh');
  const own = row(frank, first);
  await expect(own).toBeVisible({ timeout: 10_000 });
  await expect(own.getByTestId('app-live-who')).toHaveText('alice@example.test');
  await expect(own).toContainText('dev-ssh');
  // She is in control of her own session. The card names her by her email and the session by her
  // name: they differ, so the line stays (it goes only where it would repeat the card's name).
  await expect(own.getByTestId('app-live-state')).toHaveText('Connected');
  await expect(own.getByTestId('app-live-control')).toHaveText(/^In control: \S/);
  await expect(own.getByTestId('app-live-watching')).toHaveCount(0);
  // Invisible monitoring is off on this server (no `[admin] unlisted_watch`): frank is offered no
  // Watch unlisted, and a launch that asks for one is refused.
  await expect(own.getByTestId('app-live-watch')).toBeVisible();
  await expect(frank.getByTestId('app-live-watch-unlisted')).toHaveCount(0);
  const asked = await pageApi(frank, 'POST', '/launches', { join: first, unlisted: true });
  expect(asked.status, JSON.stringify(asked.body)).toBe(403);
  // quinn, an auditor, reads it, and can neither watch nor end it.
  await expect(row(quinn, first)).toBeVisible({ timeout: 10_000 });
  // One read of the list that fails (the server away for a moment) keeps what is shown, and the
  // list is read again.
  let failed = 0;
  let after = 0;
  const reads = (u: URL) => u.pathname === '/api/v1/live-sessions';
  await quinn.route(reads, (route) => {
    if (failed++ === 0) return route.fulfill({ status: 503, contentType: 'application/problem+json', body: JSON.stringify({ type: 'about:blank', title: 'Away', status: 503, code: 'store_away', detail: 'away' }) });
    after += 1;
    return route.continue();
  });
  await expect.poll(() => after, { timeout: 15_000 }).toBeGreaterThan(0);
  await expect(row(quinn, first)).toBeVisible();
  await quinn.unroute(reads);
  // Reads that go on failing don't leave the list up as if it were live: the second in a row
  // shows why, with Retry, and Retry reads it again.
  const problem = (status: number, code: string) => ({ status, contentType: 'application/problem+json', body: JSON.stringify({ type: 'about:blank', title: code, status, code, detail: code }) });
  await quinn.route(reads, (route) => route.fulfill(problem(503, 'store_away')));
  await expect(quinn.getByTestId('app-error')).toHaveText(/The server can’t reach its database right now/, { timeout: 15_000 });
  await expect(row(quinn, first)).toHaveCount(0);
  await quinn.unroute(reads);
  await quinn.getByTestId('app-error-retry').click();
  await expect(row(quinn, first)).toBeVisible();
  // A read refused because of who asks (the role taken away) shows so at once, and isn't asked again.
  let refused = 0;
  await quinn.route(reads, (route) => {
    refused += 1;
    return route.fulfill(problem(403, 'forbidden'));
  });
  await expect.poll(() => refused, { timeout: 15_000 }).toBe(1);
  await expect(quinn.getByTestId('app-error')).toHaveText(/The server refused the request\./);
  await expect(row(quinn, first)).toHaveCount(0);
  await quinn.waitForTimeout(2 * 2500);
  expect(refused).toBe(1);
  await quinn.unroute(reads);
  await quinn.getByTestId('app-error-retry').click();
  await expect(row(quinn, first)).toBeVisible();
  await expect(quinn.getByTestId('app-live-watch')).toHaveCount(0);
  await expect(quinn.getByTestId('app-live-end')).toHaveCount(0);
  await expect(quinn.getByTestId('app-nav-live')).toBeVisible();
  await expect(quinn.getByTestId('app-nav-admin')).toHaveCount(0);

  // frank's home counts the live sessions, with a link to them.
  const home = await browser.newPage({ ignoreHTTPSErrors: true, storageState: await frank.context().storageState() });
  await home.goto(appUrl('', loginUrl()));
  await expect(home.getByTestId('app-live-now-count')).toHaveText(/sessions? (is|are) live now\.$/);
  await home.getByTestId('app-live-now-link').click();
  await expect(home).toHaveURL(appUrl('live', loginUrl()));
  await home.context().close();

  // frank watches it from the list: he joins as a viewer, and alice's bar names him.
  await own.getByTestId('app-live-watch').click();
  await expect(frank).toHaveURL(appUrl(`sessions/${first}?kind=terminal`, loginUrl()));
  await sessionOpen(frank);
  await expect(alice.getByTestId('app-session-watchers')).toHaveText(/^Watching \(2\): /);
  // What he watches is named by its target and whose it is, not by its id: the heading, the tab
  // and the page's title, and again after a reload.
  const watched = 'dev-ssh (alice@example.test)';
  for (const again of [false, true]) {
    if (again) {
      await frank.reload();
      await sessionOpen(frank);
    }
    await expect(frank.getByTestId('app-session-target')).toHaveText(watched);
    await expect(frank.getByTestId(`app-tab-join.${first}`).locator('.ds-tab-label')).toHaveText(watched);
    // He only watches, his bar says, with the way back to the list he came from.
    await expect(frank.getByTestId('app-session-view-only')).toHaveText('View only');
    await expect(frank.getByTestId('app-session-view-only')).toHaveAttribute('title', /^View only: alice.* is in control\.$/);
    await expect(frank.getByTestId('app-session-live')).toHaveAttribute('href', new URL(appUrl('live', loginUrl())).pathname);
    await expectTitle(frank, `${watched} · Salsa`);
  }
  await frank.getByTestId('app-nav-live').click();
  await expect(row(frank, first).getByTestId('app-live-watching')).toHaveText(/^Watching: \S/);

  // A second session of alice's, from another browser, ended by frank: the list follows it out,
  // and alice is told.
  const alice2 = await appSignedIn(browser, 'alice@example.test');
  const second = await openAs(alice2, 'dev-ssh');
  const other = row(frank, second);
  await expect(other).toBeVisible({ timeout: 10_000 });
  // By the keyboard: End, Enter, Cancel has the focus, Shift+Tab to End session, Enter. The row
  // goes, and the focus goes to the view's heading, not to the page.
  await other.getByTestId('app-live-end').focus();
  await frank.keyboard.press('Enter');
  await expect(frank.getByTestId('app-live-end-dialog')).toBeVisible();
  await expect(frank.getByTestId('app-live-end-cancel')).toBeFocused();
  await frank.keyboard.press('Shift+Tab');
  await expect(frank.getByTestId('app-live-end-confirm')).toBeFocused();
  await frank.keyboard.press('Enter');
  await expect(frank.getByTestId('app-live-said')).toHaveText('Ended alice@example.test’s session on dev-ssh.');
  await expect(other).toHaveCount(0, { timeout: 10_000 });
  await headingFocused(frank);
  await expect(row(quinn, second)).toHaveCount(0, { timeout: 10_000 });
  await expect(alice2.getByTestId('app-session-error')).toHaveText('An admin ended this session.');
  // The first goes on, watched.
  await expect(row(frank, first)).toBeVisible();
  // alice joins it herself from her other browser, by its link. She reads no list of live
  // sessions, so hers is named by its id.
  await alice2.goto(joinUrl(first, '', loginUrl()));
  await panelOpen(panel(alice2, `join.${first}`));
  await expect(alice2.getByTestId('app-session-target')).toHaveText(`Session ${first}`);
  await expect(alice2.getByTestId(`app-tab-join.${first}`).locator('.ds-tab-label')).toHaveText(`Session ${first}`);

  // Both are in the audit log, by frank, found by what.
  await frank.goto(appUrl(`audit?subject=${second}`, loginUrl()));
  await expect(frank.getByTestId('app-audit-table')).toContainText('Ended someone’s session');
  await expect(frank.getByTestId('app-audit-table')).toContainText('ended_by_admin');
  // The end's Detail says whose session it was as the Who column says who ended it: by email,
  // with the id as its title.
  const ended = frank.getByTestId('app-audit-table').locator('tr', { has: frank.locator('[data-action="session.ended"]') });
  await expect(ended.getByTestId('app-audit-who')).toHaveText('frank@example.test');
  await expect(ended.getByTestId('app-audit-who')).toHaveAttribute('title', frankId);
  await expect(ended.getByTestId('app-audit-detail')).toHaveText('owner: alice@example.test, target: dev-ssh');
  await expect(ended.getByTestId('app-audit-detail').getByText('alice@example.test')).toHaveAttribute('title', aliceId);
  await frank.goto(appUrl(`audit?action=session.watched&subject=${first}`, loginUrl()));
  await expect(frank.getByTestId('app-audit-who').first()).toHaveText('frank@example.test');
  // Twice: he joined it from the list, and again when his page was reloaded.
  expect(await actionsOf(frank)).toEqual(['session.watched', 'session.watched']);
  for (const detail of await frank.getByTestId('app-audit-detail').allTextContents()) expect(detail).toBe('owner: alice@example.test, target: dev-ssh');
  expect(frankId).toMatch(/^u-/);
  expect(aliceId).toMatch(/^u-/);
  for (const page of [alice, alice2, frank, quinn]) await page.context().close();
});

test("a watched session's longest name keeps to one line in the admin's heading and tab, the whole in their titles @app", async ({ browser }) => {
  // 63 characters with no space in it, each a wide one: the longest name a target has, with whose
  // session it is after it.
  const host = sshTargetFor(env('SALSA_E2E_LOGIN_STATE'), ['--role', 'ops'], 'w'.repeat(52));
  expect(host.target).toHaveLength(63);
  try {
    const alice = await appSignedIn(browser, 'alice@example.test');
    const id = await openAs(alice, host.target);
    const frank = await appSignedIn(browser, 'frank@example.test', `sessions/${id}?kind=terminal`, { viewport: { width: 1280, height: 800 } });
    await panelOpen(panel(frank, `join.${id}`));
    const watched = `${host.target} (alice@example.test)`;
    await expect(frank.getByTestId('app-session-target')).toHaveText(watched);
    await expect(frank.getByTestId(`app-tab-join.${id}`).locator('.ds-tab-label')).toHaveText(watched);
    // The tab and the heading cut it short in the bar,
    // with the whole of it in their tooltips.
    await expect(frank.getByTestId(`app-tab-join.${id}`)).toHaveAttribute('title', watched);
    await expect(frank.getByTestId('app-session-target')).toHaveAttribute('title', watched);
    await noSidewaysScroll(frank);
    // In a window narrower than the name, the heading and the tab keep it inside them, on one
    // line. (Each is measured by itself: an admin's banner is wider than this window.)
    await frank.setViewportSize({ width: 900, height: 800 });
    const fits = (testId: string) =>
      frank.getByTestId(testId).evaluate((el) => {
        const within = el.parentElement!.getBoundingClientRect();
        // The name's lines: the tops of its text's boxes (a line cut short is two boxes, the part
        // shown and the part cut off, on one line).
        const text = document.createRange();
        text.selectNodeContents(el.querySelector('.ds-tab-label') ?? el);
        const lines = new Set([...text.getClientRects()].map((r) => Math.round(r.top))).size;
        return { lines, right: Math.round(el.getBoundingClientRect().right), edge: Math.round(within.right) };
      });
    for (const testId of ['app-session-target', `app-tab-join.${id}`]) {
      const box = await fits(testId);
      expect(box.lines, `${testId}: ${JSON.stringify(box)}`).toBe(1);
      expect(box.right, `${testId}: ${JSON.stringify(box)}`).toBeLessThanOrEqual(box.edge);
    }
    for (const page of [alice, frank]) await page.context().close();
  } finally {
    host.done();
  }
});

test('an admin searches the audit log by who, what and when and exports it, and an auditor reads it @app', async ({ browser }) => {
  test.setTimeout(120_000);
  const alice = await appSignedIn(browser, 'alice@example.test');
  const id = await openAs(alice, 'dev-ssh');
  await alice.getByTestId('app-session-menu').click();
  await alice.getByTestId('app-session-close').click();
  await expect(alice.getByTestId('app-home')).toBeVisible();
  // Someone who is neither an admin nor an auditor: no link, and the forbidden state.
  await expect(alice.getByTestId('app-nav-audit')).toHaveCount(0);
  await expect(alice.getByTestId('app-nav-live')).toHaveCount(0);
  for (const path of ['audit', 'live']) {
    await alice.goto(appUrl(path, loginUrl()));
    await expect(alice.getByTestId('app-forbidden')).toHaveText(/Only an admin or an auditor can see live sessions/);
  }

  const frank = await appSignedIn(browser, 'frank@example.test', 'audit');
  await expect(frank.getByTestId('app-audit-table')).toBeVisible();
  // What, who and when: alice's session's entries today, found by her email.
  const today = await localDay(frank);
  await frank.getByTestId('app-audit-action').fill('session.');
  await frank.getByTestId('app-audit-actor').fill('alice@example.test');
  await frank.getByTestId('app-audit-subject').fill(id);
  await frank.getByTestId('app-audit-from').fill(today);
  await frank.getByTestId('app-audit-to').fill(today);
  await frank.getByTestId('app-audit-find').click();
  await expect(frank).toHaveURL(appUrl(`audit?action=session.&actor=alice%40example.test&subject=${id}&from=${today}&to=${today}`, loginUrl()));
  await expect.poll(() => actionsOf(frank)).toEqual(['session.closed', 'session.opened']);
  for (const who of await frank.getByTestId('app-audit-who').allTextContents()) expect(who).toBe('alice@example.test');
  // A day with none of them: the empty state. To before From: the To field says so.
  await frank.goto(appUrl(`audit?subject=${id}&from=2020-01-01&to=2020-01-01`, loginUrl()));
  await expect(frank.getByTestId('app-audit-empty')).toHaveText('No entries match.');
  await frank.goto(appUrl(`audit?from=${today}&to=2020-01-01`, loginUrl()));
  await expect(frank.getByTestId('app-audit-to-error')).toHaveText('To can’t be before From.');

  // The export: what the filter finds, as audit.jsonl, oldest first.
  await frank.goto(appUrl(`audit?action=session.&subject=${id}`, loginUrl()));
  await expect(frank.getByTestId('app-audit-table')).toBeVisible();
  const [download] = await Promise.all([frank.waitForEvent('download'), frank.getByTestId('app-audit-export').click()]);
  expect(download.suggestedFilename()).toBe('audit.jsonl');
  const lines = readFileSync((await download.path())!, 'utf8').trimEnd().split('\n').map((l) => JSON.parse(l) as { action: string; subject: string; seq: number });
  expect(lines.map((l) => l.action)).toEqual(['session.opened', 'session.closed']);
  expect(lines.every((l) => l.subject === id)).toBe(true);
  expect(lines[0]!.seq).toBeLessThan(lines[1]!.seq);
  await expect(frank.getByTestId('app-audit-said')).toHaveText('Saved audit.jsonl.');
  // The export itself is audited.
  await frank.goto(appUrl(`audit?action=audit.exported`, loginUrl()));
  await expect(frank.getByTestId('app-audit-table')).toContainText(`subject: ${id}`);
  // A long Detail (an export's filters, each as long as the server takes) wraps: the table
  // doesn't scroll sideways.
  const long = (prefix: string) => `${prefix}${'x'.repeat(128 - prefix.length)}`;
  const wide = long('wide-s-');
  await frank.goto(appUrl(`audit?action=${long('wide-a-')}&actor=${long('u-wide-')}&subject=${wide}`, loginUrl()));
  await expect(frank.getByTestId('app-audit-empty')).toBeVisible();
  const [wideDownload] = await Promise.all([frank.waitForEvent('download'), frank.getByTestId('app-audit-export').click()]);
  await wideDownload.path();
  await frank.goto(appUrl('audit?action=audit.exported', loginUrl()));
  await expect(frank.getByTestId('app-audit-table')).toContainText(wide);
  const region = frank.locator('.ds-table', { has: frank.getByTestId('app-audit-table') });
  expect(await region.evaluate((el) => el.scrollWidth - el.clientWidth)).toBeLessThanOrEqual(0);

  // quinn, an auditor, reads the same.
  const quinn = await appSignedIn(browser, 'quinn@example.test', `audit?subject=${id}&action=session.`);
  await expect.poll(() => actionsOf(quinn)).toEqual(['session.closed', 'session.opened']);
  for (const page of [alice, frank, quinn]) await page.context().close();
});

/** The tops and bottoms of a form's labels, its inputs (and selects), its Find, and the lines under
 * its fields (the audit log's hints and To's error), in page pixels. */
async function filterBoxes(page: Page, form: string, find: string) {
  return page.getByTestId(form).evaluate((el, findId) => {
    const box = (e: Element) => {
      const r = e.getBoundingClientRect();
      return { top: Math.round(r.top), bottom: Math.round(r.bottom) };
    };
    return {
      labels: [...el.querySelectorAll('.ds-field > label')].map(box),
      inputs: [...el.querySelectorAll('.ds-field > input, .ds-field > select')].map(box),
      notes: el.querySelectorAll('.ds-field > .ds-description, .ds-field > .ds-error').length,
      lines: [...el.querySelectorAll(':scope > p, :scope > details > p')].map(box),
      find: box(el.querySelector(`[data-testid="${findId}"]`)!),
    };
  }, find);
}

/** Expects one row of fields: every label at one height, every input at one height under them. */
function expectFieldsInARow(boxes: Awaited<ReturnType<typeof filterBoxes>>, fields: number): void {
  expect(boxes.labels).toHaveLength(fields);
  expect(boxes.inputs).toHaveLength(fields);
  expect(new Set(boxes.labels.map((b) => b.top)).size, JSON.stringify(boxes)).toBe(1);
  expect(new Set(boxes.inputs.map((b) => b.top)).size, JSON.stringify(boxes)).toBe(1);
  expect(boxes.inputs[0]!.top).toBeGreaterThanOrEqual(boxes.labels[0]!.bottom);
}

/** Recordings': one row of fields, and Find in the row beside the inputs, at their height (its
 * middle at theirs, within 2 px), whether or not a field has an error under it. */
function expectLinedUp(boxes: Awaited<ReturnType<typeof filterBoxes>>, fields: number): void {
  expectFieldsInARow(boxes, fields);
  const middle = (b: { top: number; bottom: number }) => (b.top + b.bottom) / 2;
  expect(Math.abs(middle(boxes.find) - middle(boxes.inputs[0]!)), JSON.stringify(boxes)).toBeLessThanOrEqual(2);
  expect(boxes.find.top, JSON.stringify(boxes)).toBeGreaterThanOrEqual(boxes.labels[0]!.bottom);
}

/** The audit log's: one row of fields at one height, nothing under a field, Find in the row beside
 * the inputs (its bottom at theirs), and the lines under the row. */
function expectOneRow(boxes: Awaited<ReturnType<typeof filterBoxes>>, fields: number, lines: number): void {
  expectFieldsInARow(boxes, fields);
  expect(boxes.notes, JSON.stringify(boxes)).toBe(0);
  expect(new Set(boxes.inputs.map((b) => b.bottom)).size, JSON.stringify(boxes)).toBe(1);
  expect(Math.abs(boxes.find.bottom - boxes.inputs[0]!.bottom), JSON.stringify(boxes)).toBeLessThanOrEqual(1);
  expect(boxes.find.top, JSON.stringify(boxes)).toBeGreaterThanOrEqual(boxes.labels[0]!.bottom);
  expect(boxes.lines, JSON.stringify(boxes)).toHaveLength(lines);
  for (const line of boxes.lines) expect(line.top, JSON.stringify(boxes)).toBeGreaterThanOrEqual(boxes.find.bottom);
}

test("the audit log's filters stand in one row at one height, and Recordings' line up, with a hint or an error or none @app", async ({ browser }) => {
  // Wide enough for each form's fields in one row with Find beside them; then at 1280, the width a
  // laptop gives them.
  const frank = await appSignedIn(browser, 'frank@example.test', 'audit', { viewport: { width: 1920, height: 1000 } });
  await expect(frank.getByTestId('app-audit-find')).toBeVisible();
  for (const width of [1920, 1280]) {
    await frank.setViewportSize({ width, height: 1000 });
    await frank.goto(appUrl('audit', loginUrl()));
    await expect(frank.getByTestId('app-audit-find')).toBeVisible();
    // What and Who's hints are a line under the row, which describes each.
    await expect(frank.getByTestId('app-audit-hints')).toContainText('What: an action such as session.ended');
    await expect(frank.getByTestId('app-audit-action')).toHaveAccessibleDescription(/^What: an action such as session\.ended/);
    await expect(frank.getByTestId('app-audit-actor')).toHaveAccessibleDescription(/^Who: an email/);
    expectOneRow(await filterBoxes(frank, 'app-audit-filters', 'app-audit-find'), 5, 1);
    // To before From: To is invalid, and its error is a line under the hints, which describes it.
    await frank.goto(appUrl('audit?from=2026-01-02&to=2026-01-01', loginUrl()));
    await expect(frank.getByTestId('app-audit-to-error')).toBeVisible();
    await expect(frank.getByTestId('app-audit-to')).toHaveAttribute('aria-invalid', 'true');
    await expect(frank.getByTestId('app-audit-to')).toHaveAccessibleDescription('To can’t be before From.');
    expectOneRow(await filterBoxes(frank, 'app-audit-filters', 'app-audit-find'), 5, 2);
  }
  // Recordings' filters: who or target, the kind and Find in one row, at 1920 and at a laptop's
  // 1280; the rest are under More filters, a row of their own once open. None has a hint, until
  // To's error, which opens them and moves nothing in its row.
  for (const width of [1920, 1280]) {
    await frank.setViewportSize({ width, height: 1000 });
    await frank.goto(appUrl('recordings', loginUrl()));
    await expect(frank.getByTestId('app-recordings-find')).toBeVisible();
    let boxes = await filterBoxes(frank, 'app-recordings-filters-main', 'app-recordings-find');
    expect(boxes.notes).toBe(0);
    expectLinedUp(boxes, 2);
    await expect(frank.getByTestId('app-recordings-filters-more')).toBeHidden();
    await frank.goto(appUrl('recordings?from=2026-01-02&to=2026-01-01', loginUrl()));
    await expect(frank.getByTestId('app-recordings-to-error')).toBeVisible();
    boxes = await filterBoxes(frank, 'app-recordings-filters-main', 'app-recordings-find');
    expect(boxes.notes).toBe(0);
    expectLinedUp(boxes, 2);
    const more = await frank.getByTestId('app-recordings-filters-more').evaluate((el) => {
      const box = (e: Element) => {
        const r = e.getBoundingClientRect();
        return { top: Math.round(r.top), bottom: Math.round(r.bottom) };
      };
      return {
        labels: [...el.querySelectorAll('.ds-field > label')].map(box),
        inputs: [...el.querySelectorAll('.ds-field > input')].map(box),
        notes: el.querySelectorAll('.ds-field > .ds-error').length,
      };
    });
    expect(more.notes).toBe(1);
    expect(more.labels).toHaveLength(3);
    expect(new Set(more.labels.map((b) => b.top)).size, JSON.stringify(more)).toBe(1);
    expect(new Set(more.inputs.map((b) => b.top)).size, JSON.stringify(more)).toBe(1);
    expect(more.labels[0]!.top, JSON.stringify(more)).toBeGreaterThanOrEqual(boxes.find.bottom);
  }
  await frank.context().close();
});

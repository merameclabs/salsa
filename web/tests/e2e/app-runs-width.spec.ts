// On a phone, 390 and 360 px wide, no run's row is wider than its card, on home and on Runs, in
// every state a row has, with names and words of the usual length and with long ones that have no
// place to break. The runs are the test's own answer to the page's read of what waits, so that each
// state is there at once. And home shows there what an agent says last of a run that is done.

import { type Page, expect, test } from '@playwright/test';

import { appUrl } from './app-helpers.ts';

const at = (minutes: number) => new Date(Date.now() - minutes * 60_000).toISOString();

/** Runs in each state a row has: `name` makes a target's or a provider's name, `say` a sentence. */
function answer(name: (of: string) => string, say: (of: string) => string) {
  const run = (n: number, state: string, more: Record<string, unknown> = {}) => ({
    id: `ru-${String(n).padStart(24, '0')}`,
    task: say(`Deploy the shop ${n}`),
    target: name(`shop-${n}`),
    kind: 'terminal',
    provider: name('claude'),
    model: 'claude-opus-5-5',
    targets: [name(`shop-${n}`)],
    state,
    session: null,
    sessions: [],
    waiting: null,
    lapsed: null,
    wait: null,
    tokens: 100,
    budget: 1000,
    skill: null,
    created_at: at(40 + n),
    ended_at: null,
    since: at(12),
    step: { n: 3, at: at(11), still_from: at(11), text: say('run systemctl restart shop.service') },
    answer: null,
    summary: null,
    ended_reason: null,
    failed_step: null,
    ...more,
  });
  const approval = `ap-${'0'.repeat(24)}`;
  const failed = { text: say('run echo "no space left" >&2; exit 28'), target: name('shop-6'), at: at(9), unanswered: false };
  return {
    version: 'width-0001',
    approvals: [
      {
        id: approval, status: 'pending', agent: { id: `ru-${'1'.padStart(24, '0')}`, kind: 'run', name: 'run' }, target: name('shop-1'), tags: ['prod'],
        action: 'shell.run', command: say('systemctl restart shop.service'), window: null, path: null, signal: null, secret_ref: null, shell: null,
        workdir: null, env: null, justification: say('The new version needs it'), policies: ['prod'], grace_until: null, created_at: at(12),
        expires_at: new Date(Date.now() + 300_000).toISOString(), decided_at: null, screen: null, safety_checks: null, writes: null, hold: 'user', user: null, may_decide: true,
      },
    ],
    sessions: [],
    runs: [
      run(1, 'waiting', { waiting: approval }),
      run(2, 'asking', { answer: say('Which branch should I build?') }),
      run(3, 'asking', { skill: { name: name('deploy'), version: 3, inputs: {} } }),
      run(4, 'running'),
      run(5, 'running', { targets: [name('shop-5'), name('desk-5')] }),
      run(6, 'done', { ended_at: at(5), summary: say('Deployed the shop to the test host'), failed_step: failed }),
      run(7, 'failed', { ended_at: at(6), ended_reason: say('the provider refused the key'), failed_step: failed }),
      run(8, 'stopped', { ended_at: at(7) }),
    ],
    ended_cursor: null,
  };
}

const NAMES = {
  usual: answer((of) => of, (of) => `${of} on the test host, then say what you did and what is left to do.`),
  long: answer((of) => `${of}-${'long'.repeat(14)}`, (of) => `${of.replaceAll(' ', '_')}_${'unbroken'.repeat(16)}`),
};

/** What of each row reaches past its card's edge, by its test id or class and how far, but for what
 * a box between cuts off or scrolls. */
function past(): { readonly rows: number; readonly found: readonly string[] } {
  const found: string[] = [];
  let rows = 0;
  for (const card of document.querySelectorAll<HTMLElement>('.run-list')) {
    const end = card.getBoundingClientRect().right - parseFloat(getComputedStyle(card).borderRightWidth);
    for (const row of card.querySelectorAll('[data-testid="app-runs-run"]')) {
      rows++;
      for (const e of [row, ...row.querySelectorAll<HTMLElement>('*')]) {
        const by = e.getBoundingClientRect().right - end;
        if (by <= 0.5 || e.closest('.visually-hidden') !== null) continue;
        let cut = e.parentElement;
        while (cut !== null && cut !== card && getComputedStyle(cut).overflowX === 'visible') cut = cut.parentElement;
        if (cut !== null && cut !== card && cut.getBoundingClientRect().right - end <= 0.5) continue;
        found.push(`${e.getAttribute('data-testid') ?? e.className}: ${Math.round(by)} px`);
      }
    }
  }
  const page = document.documentElement;
  if (page.scrollWidth > page.clientWidth) {
    const by = [...document.querySelectorAll<HTMLElement>('main *')].filter((e) => e.getBoundingClientRect().right > page.clientWidth + 0.5);
    const names = by.map((e) => e.dataset['testid'] ?? (e.className || e.tagName));
    found.push(`the page scrolls sideways by ${page.scrollWidth - page.clientWidth} px: ${[...new Set(names)].slice(0, 6).join(', ')}`);
  }
  return { rows, found };
}

async function wide(page: Page, view: string, shown: string): Promise<string[]> {
  const found: string[] = [];
  for (const width of [390, 360]) {
    await page.setViewportSize({ width, height: 844 });
    await page.goto(appUrl(view));
    await expect(page.getByTestId(shown).getByTestId('app-runs-run')).toHaveCount(3, { timeout: 15_000 });
    const { rows, found: here } = await page.evaluate(past);
    expect(rows).toBeGreaterThanOrEqual(3);
    found.push(...here.map((f) => `${view || 'home'} at ${width}: ${f}`));
  }
  return found;
}

for (const [names, waiting] of Object.entries(NAMES)) {
  test(`on a phone no run's row is wider than its card, on home and on Runs, with ${names} names @app`, async ({ page }) => {
    await page.route((u) => u.pathname === '/api/v1/me/waiting', async (route) => {
      if (new URL(route.request().url()).searchParams.has('after')) await new Promise((r) => setTimeout(r, 500));
      return route.fulfill({ json: waiting }).catch(() => {});
    });
    expect(await wide(page, 'runs', 'app-runs-needs')).toEqual([]);
    await expect(page.getByTestId('app-runs-ended').getByTestId('app-runs-run')).toHaveCount(3);
    expect(await wide(page, '', 'app-home-needs')).toEqual([]);
  });
}

test('on a phone home shows what an agent says last of a run that is done, though it says it after much else @app', async ({ page }) => {
  const last = 'so please ask bob to reject the first request.';
  const summary =
    'Your leave request is submitted with bob: away from 21.12.2026, back at work on 28.12.2026. The confirmation shows 5 working days away. ' +
    'My first attempt had the wrong return date. I entered 27.12.2026 as the last day, and the site reads that field as the day you are back. ' +
    `It has no way to edit or cancel a request, ${last}`;
  const { runs, ...rest } = NAMES.usual;
  const done = { ...runs[5], summary, failed_step: null };
  await page.route((u) => u.pathname === '/api/v1/me/waiting', async (route) => {
    if (new URL(route.request().url()).searchParams.has('after')) await new Promise((r) => setTimeout(r, 500));
    return route.fulfill({ json: { ...rest, approvals: [], runs: [done] } }).catch(() => {});
  });
  for (const width of [390, 360]) {
    await page.setViewportSize({ width, height: 844 });
    await page.goto(appUrl());
    const says = page.getByTestId('app-home-done-says');
    await expect(says).toContainText(last, { timeout: 15_000 });
    // In the page's text a cut line is there too: only its size tells.
    expect(await says.evaluate((e) => e.scrollHeight - e.clientHeight), `cut off at ${width}`).toBeLessThanOrEqual(1);
  }
});

test('an action nobody confirmed in time says so in its run\'s row, on a phone too, which asks again or declines it @app', async ({ page }) => {
  const { runs, ...rest } = NAMES.long;
  const lapsed = { approval: `ap-${'9'.repeat(24)}`, text: `shell.run: ${'unbroken'.repeat(16)} on shop-1`, at: at(120), until: new Date(Date.now() + 22 * 3_600_000 + 30_000).toISOString() };
  const waits = { ...runs[0], waiting: null, lapsed, since: at(125) };
  await page.route((u) => u.pathname === '/api/v1/me/waiting', async (route) => {
    if (new URL(route.request().url()).searchParams.has('after')) await new Promise((r) => setTimeout(r, 500));
    return route.fulfill({ json: { ...rest, approvals: [], runs: [waits] } }).catch(() => {});
  });
  const sent: unknown[] = [];
  await page.route((u) => u.pathname.startsWith(`/api/v1/runs/${waits.id}/`), (route) => {
    const request = route.request();
    sent.push([request.method(), new URL(request.url()).pathname.split(`${waits.id}/`)[1], request.postDataJSON()]);
    return route.fulfill({ json: request.url().endsWith('/ask-again') ? { ...waits, state: 'running', lapsed: null } : { approval: lapsed.approval, decision: 'declined' } });
  });
  await page.setViewportSize({ width: 360, height: 844 });
  await page.goto(appUrl('runs'));
  const row = page.getByTestId('app-runs-needs').getByTestId('app-runs-run');
  await expect(row).toHaveCount(1);
  expect((await page.evaluate(past)).found).toEqual([]);
  // What waits, since when, and until when the run does.
  await expect(row.getByTestId('app-runs-run-lapsed')).toContainText(lapsed.text);
  await expect(row.getByTestId('app-runs-run-lapsed')).toContainText('Nobody answered: it hasn’t run. It waits 22 h more.');
  await expect(row.getByTestId('app-runs-run-time')).toHaveText('Waiting 2 h 5 min for you');
  // It can't be confirmed as it was.
  await expect(row.getByTestId('app-runs-run-confirm')).toHaveCount(0);
  await row.getByTestId('app-runs-run-ask-again').click();
  await expect.poll(() => sent).toEqual([['POST', 'ask-again', null]]);
  await row.getByTestId('app-runs-run-decline').click();
  await expect.poll(() => sent.slice(1)).toEqual([['POST', `confirmations/${lapsed.approval}`, { decision: 'decline' }]]);
});

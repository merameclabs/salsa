// A task the server couldn't start isn't lost, and the person hears of it wherever they are: the
// server's 503 `store_away` comes seconds after Start (its store was locked that long), when they
// may have gone on. While Start is on its way the form says so on whatever page draws it, so that
// the task isn't sent twice; a refusal that comes with the form gone, or out of the window, is a
// notice over the page, which leads back to the form, the words still in it. What is typed and not
// started stays while the page is open, until a run starts from it. With no answer (the connection
// broke, a proxy gave up) the run may have started: the words say that, and lead to Runs to look, not
// to a second Start. Over a session on a phone the notice covers no control of what waits there. On
// the --dev server; the refusal is the page's own route, held until the test has gone elsewhere.

import { type Page, type Route, expect, test } from '@playwright/test';

import { appUrl } from './app-helpers.ts';
import { type Desktop, desktopFor, env, sshTargetFor } from './desktop-helpers.ts';
import { type Vendor, onlyRunsOn, providerName, removeProvider, setUpProvider, startVendor, stopRunsOn } from './app-runs-helpers.ts';

const TASK = 'Count the lines of the nightly export.';
const AWAY = 'The server can’t reach its database right now. Try again in a moment.';

/** Holds each Start until `answer` lets it go: refused as the server refuses with its store away. */
async function refuseStarts(page: Page) {
  let letGo = () => {};
  let asked = 0;
  const gate = new Promise<void>((done) => (letGo = done));
  const refuse = async (route: Route) => {
    if (route.request().method() !== 'POST') return route.fallback();
    asked++;
    await gate;
    return route.fulfill({
      status: 503,
      contentType: 'application/problem+json',
      body: JSON.stringify({ type: 'about:blank', title: 'Service Unavailable', status: 503, detail: 'the store is away', code: 'store_away', retryable: true, errors: null }),
    });
  };
  await page.route('**/api/v1/runs', refuse);
  return { answer: () => letGo(), asked: () => asked, stop: () => page.unroute('**/api/v1/runs', refuse) };
}

/** The app on home with a target and a provider of its own, for `work`. */
async function withTask(page: Page, work: (target: string) => Promise<void>): Promise<void> {
  const ssh = sshTargetFor(env('SALSA_E2E_STATE'), [], 'refused');
  const vendor: Vendor = await startVendor(['say', 'Done.', 'done']);
  const provider = providerName();
  try {
    await setUpProvider(page, provider, vendor);
    await onlyRunsOn(page, new Set([ssh.target]), new Set([provider]));
    await page.goto(appUrl());
    await work(ssh.target);
  } finally {
    await page.unrouteAll({ behavior: 'ignoreErrors' });
    await stopRunsOn(page, new Set([ssh.target]));
    await removeProvider(page, provider);
    vendor.stop();
    ssh.done();
  }
}

test('a task refused after the person left its page is said where they are, and is still there to start @app', async ({ page }) => {
  test.setTimeout(90_000);
  await withTask(page, async (target) => {
    const box = page.getByTestId('app-runs-new');
    const notice = page.getByTestId('app-refused');
    const starts = await refuseStarts(page);
    // The page's one target is chosen already.
    await expect(box.getByTestId('app-runs-new-target')).toHaveValue(target);
    await box.getByTestId('app-runs-new-task').fill(TASK);
    await box.getByTestId('app-runs-new-start').click();
    await expect.poll(starts.asked).toBe(1);

    // On Runs meanwhile: the same task, still on its way, and not to be sent again.
    await page.getByTestId('app-nav-runs').click();
    await expect(box.getByTestId('app-runs-new-task')).toHaveValue(TASK);
    await expect(box.getByTestId('app-runs-new-start')).toHaveAttribute('aria-busy', 'true');

    // On a page with no form as the refusal comes: a notice says it, and stays.
    await page.getByTestId('app-nav-inbox').click();
    await expect(page.getByTestId('app-inbox')).toBeVisible();
    await expect(notice).toHaveCount(0);
    starts.answer();
    await expect(notice).toContainText(AWAY);
    await expect(notice).toContainText('Your task wasn’t started');

    // It leads back to the form, as it was, which says why too.
    await page.getByTestId('app-refused-back').click();
    await expect(page.getByTestId('app-runs')).toBeVisible();
    await expect(notice).toHaveCount(0);
    await expect(box.getByTestId('app-runs-new-target')).toHaveValue(target);
    await expect(box.getByTestId('app-runs-new-task')).toHaveValue(TASK);
    await expect(box.getByTestId('app-runs-new-status')).toHaveText(AWAY);

    // Started now, it is one run, and its words are done with on every page.
    await starts.stop();
    await box.getByTestId('app-runs-new-start').click();
    await expect(box.getByTestId('app-runs-new-started')).toBeVisible();
    expect(starts.asked()).toBe(1);
    await page.getByTestId('app-nav-home').click();
    await expect(page.getByTestId('app-home')).toBeVisible();
    await expect(box.getByTestId('app-runs-new-task')).toHaveValue('');
  });
});

test('a refusal beside a form that is out of the window is said in it, on a phone too @app', async ({ page }) => {
  test.setTimeout(90_000);
  await page.setViewportSize({ width: 390, height: 500 });
  await withTask(page, async (target) => {
    const box = page.getByTestId('app-runs-new');
    const notice = page.getByTestId('app-refused');
    const starts = await refuseStarts(page);
    // The page's one target is chosen already.
    await expect(box.getByTestId('app-runs-new-target')).toHaveValue(target);
    await box.getByTestId('app-runs-new-task').fill(TASK);
    await box.getByTestId('app-runs-new-start').click();
    await expect.poll(starts.asked).toBe(1);
    await box.getByTestId('app-runs-new-status').evaluate((el) => {
      document.body.style.paddingBottom = '2000px';
      window.scrollTo(0, el.getBoundingClientRect().bottom + window.scrollY + 200);
    });
    await expect(box.getByTestId('app-runs-new-status')).not.toBeInViewport();
    starts.answer();
    await expect(notice).toContainText(AWAY);
    await expect(notice).toBeInViewport({ ratio: 1 });
    await page.getByTestId('app-refused-back').click();
    await expect(notice).toHaveCount(0);
    await expect(box.getByTestId('app-runs-new-task')).toBeInViewport();
    await expect(box.getByTestId('app-runs-new-task')).toHaveValue(TASK);
  });
});

for (const [name, cut] of [
  ['the connection breaks', (route: Route) => route.abort('connectionreset')],
  ['a proxy gives up', (route: Route) => route.fulfill({ status: 504, contentType: 'text/html', body: '<h1>504 Gateway Time-out</h1>' })],
] as const) {
  test(`${name} after the server made the run: the person is sent to look, and it is there once @app`, async ({ page }) => {
    test.setTimeout(90_000);
    await withTask(page, async (target) => {
      const box = page.getByTestId('app-runs-new');
      const notice = page.getByTestId('app-refused');
      const unsure = 'No answer came, so your task may have started or not. Start it again: it won’t run twice. What you typed is kept.';
      let letGo = () => {};
      const gate = new Promise<void>((done) => (letGo = done));
      const made: number[] = [];
      const keys: unknown[] = [];
      await page.route('**/api/v1/runs', async (route) => {
        if (route.request().method() !== 'POST') return route.fallback();
        keys.push(route.request().postDataJSON().start_key);
        const answer = await route.fetch();
        made.push(answer.status());
        if (made.length > 1) return route.fulfill({ response: answer });
        await gate;
        return cut(route);
      });
      await expect(box.getByTestId('app-runs-new-target')).toHaveValue(target);
      await box.getByTestId('app-runs-new-task').fill(TASK);
      await box.getByTestId('app-runs-new-start').click();
      await expect.poll(() => made).toEqual([201]);
      await page.getByTestId('app-nav-inbox').click();
      await expect(page.getByTestId('app-inbox')).toBeVisible();
      letGo();
      await expect(notice).toContainText(unsure);
      await expect(notice).not.toContainText('wasn’t started');
      await page.getByTestId('app-refused-back').click();
      await expect(page.getByTestId('app-runs-run').filter({ hasText: TASK })).toHaveCount(1, { timeout: 15_000 });
      await expect(box.getByTestId('app-runs-new-status')).toHaveText(unsure);
      await expect(box.getByTestId('app-runs-new-task')).toHaveValue(TASK);
      expect(made).toEqual([201]);
      // Started again, it is the run that is there.
      await box.getByTestId('app-runs-new-start').click();
      await expect(box.getByTestId('app-runs-new-started')).toBeVisible();
      expect(made).toEqual([201, 200]);
      expect(keys[0]).toMatch(/^app-[0-9a-f]{32}$/);
      expect(keys[1]).toBe(keys[0]);
      await expect(page.getByTestId('app-runs-run').filter({ hasText: TASK })).toHaveCount(1);
      await expect(box.getByTestId('app-runs-new-task')).toHaveValue('');
      // The same words once more are another task, with a key of its own.
      await box.getByTestId('app-runs-new-task').fill(TASK);
      await box.getByTestId('app-runs-new-start').click();
      await expect.poll(() => made).toEqual([201, 200, 201]);
      expect(keys[2]).not.toBe(keys[0]);
      await expect(notice).toHaveCount(0);
    });
  });
}

test('another task started after one with no answer: the earlier one is still said, with the way to Runs @app', async ({ page }) => {
  test.setTimeout(90_000);
  await withTask(page, async (target) => {
    const box = page.getByTestId('app-runs-new');
    const notice = page.getByTestId('app-refused');
    const made: number[] = [];
    await page.route('**/api/v1/runs', async (route) => {
      if (route.request().method() !== 'POST') return route.fallback();
      const answer = await route.fetch();
      made.push(answer.status());
      return made.length === 1 ? route.abort('connectionreset') : route.fulfill({ response: answer });
    });
    await expect(box.getByTestId('app-runs-new-target')).toHaveValue(target);
    await box.getByTestId('app-runs-new-task').fill(TASK);
    await box.getByTestId('app-runs-new-start').click();
    await expect(box.getByTestId('app-runs-new-status')).toContainText('No answer came');
    await box.getByTestId('app-runs-new-task').fill(`${TASK} And the words.`);
    await box.getByTestId('app-runs-new-start').click();
    await expect(box.getByTestId('app-runs-new-started')).toBeVisible();
    expect(made).toEqual([201, 201]);
    await expect(notice).toContainText('The task you started before this one got no answer, so it may be running too.');
    await page.getByTestId('app-refused-back').click();
    await expect(page.getByTestId('app-runs')).toBeVisible();
    await expect(notice).toHaveCount(0);
    await expect(page.getByTestId('app-runs-run').filter({ hasText: TASK })).toHaveCount(2, { timeout: 15_000 });
  });
});

// The page reads the first run's id out of the server's own words (runs/once.ts's `startedInstead`):
// so the answer is the server's, to a key it knows. A page sends a known key for another request only
// after a sign-in (app-sign-in-keeps.spec.ts), so the first key is put into the second Start here.
test('the server refuses a key that began another run, and the page links to that run @app', async ({ page }) => {
  test.setTimeout(90_000);
  await withTask(page, async (target) => {
    const box = page.getByTestId('app-runs-new');
    const status = box.getByTestId('app-runs-new-status');
    const made: number[] = [];
    let key: unknown;
    let first = '';
    await page.route('**/api/v1/runs', async (route) => {
      if (route.request().method() !== 'POST') return route.fallback();
      const asked = route.request().postDataJSON();
      key ??= asked.start_key;
      const answer = await route.fetch(made.length === 1 ? { postData: { ...asked, start_key: key } } : {});
      made.push(answer.status());
      if (made.length === 1) first = (await answer.json()).id;
      return route.fulfill({ response: answer });
    });
    await expect(box.getByTestId('app-runs-new-target')).toHaveValue(target);
    await box.getByTestId('app-runs-new-task').fill(TASK);
    await box.getByTestId('app-runs-new-start').click();
    await expect(box.getByTestId('app-runs-new-started')).toBeVisible();
    await box.getByTestId('app-runs-new-task').fill(`${TASK} And the words.`);
    await box.getByTestId('app-runs-new-start').click();
    await expect(status).toContainText('The task you started before may be running');
    expect(first).not.toBe('');
    expect(new URL((await box.getByTestId('app-runs-new-earlier').getAttribute('href')) ?? '', page.url()).searchParams.get('run')).toBe(first);
    // Pressed again, it is a run of its own.
    await box.getByTestId('app-runs-new-start').click();
    await expect(box.getByTestId('app-runs-new-started')).toBeVisible();
    expect(made).toEqual([201, 409, 201]);
  });
});

test('over a session on a phone, the notice covers neither the call that waits there nor the lease @app', async ({ page }) => {
  test.setTimeout(180_000);
  await page.setViewportSize({ width: 390, height: 844 });
  const vendor = await startVendor();
  const provider = providerName();
  let desk: Desktop | null = null;
  try {
    await setUpProvider(page, provider, vendor);
    desk = await desktopFor(env('SALSA_E2E_STATE'), [], ['--tag', 'prod']);
    await onlyRunsOn(page, new Set([desk.target]), new Set([provider]));
    await page.goto(appUrl());
    const box = page.getByTestId('app-runs-new');
    await expect(box.getByTestId('app-runs-new-target')).toHaveValue(desk.target);
    await box.getByTestId('app-runs-new-task').fill('Type salsa in the window');
    await box.getByTestId('app-runs-new-start').click();
    await expect(box.getByTestId('app-runs-new-started')).toBeVisible();
    const starts = await refuseStarts(page);
    await box.getByTestId('app-runs-new-task').fill(TASK);
    await box.getByTestId('app-runs-new-start').click();
    await expect.poll(starts.asked).toBe(1);
    await page.locator('[data-testid="app-home-needs"] [data-testid="app-runs-run-open"]').click({ timeout: 30_000 });
    await expect(page.getByTestId('salsa-agent-confirm')).toBeVisible({ timeout: 30_000 });
    starts.answer();
    const notice = page.getByTestId('app-refused');
    await expect(notice).toContainText(AWAY);
    // Neither the agent panel, with Confirm in it, nor the bar and the lease's controls over the screen.
    const clear = async (parts: readonly string[]) => {
      const n = (await notice.boundingBox())!;
      for (const part of parts) {
        const r = (await page.locator(part).filter({ visible: true }).boundingBox())!;
        const apart = r.x >= n.x + n.width || r.x + r.width <= n.x || r.y >= n.y + n.height || r.y + r.height <= n.y;
        expect(apart, `${part} at ${JSON.stringify(r)}, the notice at ${JSON.stringify(n)}`).toBe(true);
      }
    };
    await clear(['.agent-panel', '.workspace-bar']);
    // Taken over, in the agent's own session: its hand-back too. The notice stays meanwhile.
    await page.getByTestId('salsa-agent-take-over').click();
    await expect(page.getByTestId('app-lease-hand-back')).toBeVisible({ timeout: 30_000 });
    await expect(notice).toBeVisible();
    await clear(['.workspace-bar', '[data-testid="app-session-strip"]']);
  } finally {
    await page.unrouteAll({ behavior: 'ignoreErrors' });
    if (desk !== null) await stopRunsOn(page, new Set([desk.target]));
    await removeProvider(page, provider);
    vendor.stop();
    await desk?.done();
  }
});

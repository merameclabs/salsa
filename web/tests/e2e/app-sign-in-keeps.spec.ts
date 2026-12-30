// What a person typed survives a sign-in that ran out (#416), on the login server: a task not yet
// started and the changes to a skill not yet saved are back once the same person is signed in, through
// the identity provider (which leaves the page) or in another tab (which doesn't), however long the
// page showed its sign-in meanwhile. Nobody else finds them, nor does anyone after a sign-out. Every
// write to either storage of the browser is watched, in every document: nothing is there while the
// page only waits, nor after it is given back, and a skill's input, which may be a secret, never is.
// The sign-in ends as its expiry ends it, in the server's store. The provider is the page's own answer.

import { randomBytes } from 'node:crypto';

import { type Browser, type Page, type Route, expect, test } from '@playwright/test';

import { appSignIn, appSignOut, appSignedIn, appUrl, chooseTarget, expire, idpSignIn } from './app-helpers.ts';
import { env } from './desktop-helpers.ts';
import { loginUrl } from './helpers.ts';

const TASK = 'Count the lines of the nightly export.';
const SECRET = 'hunter2-of-the-input';
const HOURS = 10 * 60 * 60_000;

/** A page that tells `stores` of what either storage has as each document starts and at each write. */
async function watched(browser: Browser, clock = false): Promise<{ readonly page: Page; readonly stores: string[] }> {
  const context = await browser.newContext({ ignoreHTTPSErrors: true });
  const stores: string[] = [];
  await context.exposeFunction('stored', (text: string) => void stores.push(text));
  await context.addInitScript((origin) => {
    if (location.origin !== origin) return;
    const tell = (text: string) => void (window as unknown as { stored: (text: string) => void }).stored(text);
    for (const [name, shelf] of [['session', sessionStorage], ['local', localStorage]] as const) tell(`${name} at start ${JSON.stringify({ ...shelf })}`);
    const set = Storage.prototype.setItem;
    Storage.prototype.setItem = function (key, value) {
      tell(`write ${key} ${value}`);
      set.call(this, key, value);
    };
  }, new URL(loginUrl()).origin);
  const page = await context.newPage();
  if (clock) await page.clock.install();
  await page.route('**/api/v1/providers', (route) =>
    route.fulfill({ json: { items: [{ name: 'house', kind: 'anthropic', model: 'claude-opus-5-5', own: false }], speech: false } }),
  );
  return { page, stores };
}

const inStorage = (page: Page) => page.evaluate(() => JSON.stringify([{ ...sessionStorage }, { ...localStorage }]));

/** The page finds its sign-in ended by itself, as its read of what waits is answered. */
async function runsOut(page: Page): Promise<void> {
  await expire(page, env('SALSA_E2E_LOGIN_STATE'));
  await expect(page.getByTestId('app-sign-in')).toBeVisible({ timeout: 60_000 });
}

async function signInAgain(page: Page, email: string): Promise<void> {
  await page.getByTestId('app-sign-in-oidc').click();
  await idpSignIn(page, email);
  await expect(page.getByTestId('app-user-menu')).toHaveText(email);
}

/** A skill of alice's, for `work`. */
async function withSkill(browser: Browser, inputs: readonly string[], work: (name: string, put: (description: string) => Promise<void>) => Promise<void>): Promise<void> {
  const name = `e2e-kept-${randomBytes(4).toString('hex')}`;
  const other = await appSignedIn(browser, 'alice@example.test');
  const at = `${loginUrl()}/api/v1/skills/${name}`;
  const put = async (description: string, now: Record<string, string> = { 'if-match': '*' }) => {
    const made = await other.request.put(at, { headers: { ...now, 'sec-fetch-site': 'same-origin' }, data: { description, instructions: 'Restart it.\nLook at its log.', inputs, targets: [] } });
    expect(made.ok(), await made.text()).toBe(true);
  };
  await put('Restart a service', { 'if-none-match': '*' });
  try {
    await work(name, put);
  } finally {
    await other.request.delete(at, { headers: { 'if-match': '*', 'sec-fetch-site': 'same-origin' } });
    await other.context().close();
  }
}

test('a task typed before the sign-in ran out is back after it, hours later, its unanswered Start still the same one, and no input was ever stored @app', async ({ browser }) => {
  test.setTimeout(150_000);
  await withSkill(browser, ['password'], async (skill) => {
    const { page, stores } = await watched(browser, true);
    await appSignIn(page, 'alice@example.test', 'runs');
    const box = page.getByTestId('app-runs-new');
    const status = box.getByTestId('app-runs-new-status');
    await box.getByTestId('app-runs-new-skill').selectOption(skill);
    await chooseTarget(box, 'app-runs-new-target', 'dev-ssh');
    await box.getByTestId('app-runs-new-input-password').fill(SECRET);
    await box.getByTestId('app-runs-new-task').fill(TASK);
    // The connection breaks: the run may have started.
    const keys: unknown[] = [];
    let answer = (route: Route): Promise<void> => route.abort('connectionreset');
    await page.route('**/api/v1/runs', (route) => {
      if (route.request().method() !== 'POST') return route.fallback();
      keys.push(route.request().postDataJSON().start_key);
      return answer(route);
    });
    await box.getByTestId('app-runs-new-start').click();
    await expect(status).toContainText('No answer came');

    // It runs out with the page in view, and nobody comes for ten hours: nothing is stored.
    await runsOut(page);
    await page.clock.fastForward(HOURS);
    await expect(page.locator('body')).not.toContainText(TASK);
    expect(await inStorage(page)).not.toContain('salsa.kept');

    // Signed in again: as it was, but for the input, and the storage is empty.
    stores.length = 0;
    await signInAgain(page, 'alice@example.test');
    expect(stores.filter((s) => s.startsWith('session at start') && s.includes(TASK))).toHaveLength(1);
    expect(await inStorage(page)).not.toContain('salsa.kept');
    await expect(box.getByTestId('app-runs-new-task')).toHaveValue(TASK);
    await expect(box.getByTestId('app-runs-new-target')).toHaveValue('dev-ssh');
    await expect(box.getByTestId('app-runs-new-input-password')).toHaveValue('');
    await expect(status).toContainText('your task may have started or not');
    await expect(status).toContainText('Fill in again: password.');

    // Another value: the server knows the key as the first run's, and the page leads there.
    answer = (route) =>
      route.fulfill({
        status: 409,
        contentType: 'application/problem+json',
        body: JSON.stringify({ type: 'about:blank', title: 'Conflict', status: 409, detail: `start_key "${String(keys[0])}" belongs to run r-first, which was asked for something else: send a new key to start another run`, code: 'precondition_failed', retryable: false, errors: null }),
      });
    await box.getByTestId('app-runs-new-input-password').fill(`${SECRET}-2`);
    await box.getByTestId('app-runs-new-start').click();
    await expect(status).toContainText('The task you started before may be running');
    await expect(box.getByTestId('app-runs-new-earlier')).toHaveAttribute('href', /\/targets\/dev-ssh\?.*run=r-first/);
    await box.getByTestId('app-runs-new-start').click();
    await expect.poll(() => keys.length).toBe(3);
    expect(keys[1]).toBe(keys[0]);
    expect(keys[2]).not.toBe(keys[0]);
    expect(stores.join('\n')).not.toContain(SECRET);
    await page.context().close();
  });
});

test('signed in again in another tab, the task is back from memory, its input with it, and nothing was stored @app', async ({ browser }) => {
  test.setTimeout(150_000);
  await withSkill(browser, ['password'], async (skill) => {
    const { page, stores } = await watched(browser);
    await appSignIn(page, 'alice@example.test', 'runs');
    const box = page.getByTestId('app-runs-new');
    await box.getByTestId('app-runs-new-skill').selectOption(skill);
    await box.getByTestId('app-runs-new-input-password').fill(SECRET);
    await box.getByTestId('app-runs-new-task').fill(TASK);
    await runsOut(page);
    const tab = await page.context().newPage();
    await appSignIn(tab, 'alice@example.test');
    await expect(box.getByTestId('app-runs-new-task')).toHaveValue(TASK);
    await expect(box.getByTestId('app-runs-new-input-password')).toHaveValue(SECRET);
    await expect(box.getByTestId('app-runs-new-status')).toHaveText('Your task is back as you left it. It hasn’t been started.');
    expect(stores.join('\n')).not.toMatch(new RegExp(`salsa\\.kept|${SECRET}|${TASK}`));
    await page.context().close();
  });
});

for (const [name, email, signOut] of [
  ['another person signs in', 'bob@example.test', false],
  ['a sign-out in another tab came first', 'alice@example.test', true],
] as const) {
  test(`${name}: neither the task nor the skill's changes are there, on the page or in storage @app`, async ({ browser }) => {
    test.setTimeout(150_000);
    const { page, stores } = await watched(browser);
    await appSignIn(page, 'alice@example.test', 'runs');
    await page.getByTestId('app-runs-new-task').fill(TASK);
    await page.getByTestId('app-nav-skills').click();
    await page.getByTestId('app-skills-add').click();
    await page.getByTestId('app-skills-edit-instructions').fill(TASK);
    if (signOut) {
      const tab = await page.context().newPage();
      await tab.goto(appUrl('', loginUrl()));
      await appSignOut(tab);
      await tab.close();
      await expect(page.getByTestId('app-sign-in')).toBeVisible({ timeout: 60_000 });
    } else await runsOut(page);
    await signInAgain(page, email);
    await expect(page.getByTestId('app-skills-list').or(page.getByTestId('app-skills-empty'))).toBeVisible();
    await expect(page.getByTestId('app-skills-edit-dialog')).toBeHidden();
    await page.getByTestId('app-nav-runs').click();
    await expect(page.getByTestId('app-runs-new-task')).toHaveValue('');
    expect(await inStorage(page)).not.toContain(TASK);
    // Written for the way to the identity provider alone, and never after a sign-out.
    expect(stores.filter((s) => s.startsWith('session at start') && s.includes(TASK))).toHaveLength(signOut ? 0 : 1);
    await page.context().close();
  });
}

test("a skill's changes are back in their dialog, and one changed by someone else meanwhile keeps what they changed @app", async ({ browser }) => {
  test.setTimeout(150_000);
  await withSkill(browser, [], async (skill, put) => {
    const { page } = await watched(browser);
    await appSignIn(page, 'alice@example.test', 'skills');
    const dialog = page.getByTestId('app-skills-edit-dialog');
    const said = dialog.getByTestId('app-skills-edit-said');
    await page.getByTestId(`app-skills-change-${skill}`).click();
    await dialog.getByTestId('app-skills-edit-instructions').fill('Restart it.\nWait a minute.\nLook at its log.');
    await runsOut(page);
    await signInAgain(page, 'alice@example.test');
    await expect(said).toHaveText('Your changes are back as you left them. They aren’t saved yet.');
    await expect(dialog.getByTestId('app-skills-edit-instructions')).toHaveValue('Restart it.\nWait a minute.\nLook at its log.');
    expect(await inStorage(page)).not.toContain('Wait a minute');

    // Again, and the skill is changed while she is away.
    await runsOut(page);
    await put('Restart a service, by its name');
    await signInAgain(page, 'alice@example.test');
    await expect(said).toContainText(`${skill} changed meanwhile and is version 2 now`);
    await expect(dialog.getByTestId('app-skills-edit-description')).toHaveValue('Restart a service, by its name');
    await expect(dialog.getByTestId('app-skills-edit-changes').locator('li')).toHaveCount(1);
    await expect(dialog.getByTestId('app-skills-edit-changes')).toContainText('Wait a minute.');
    await dialog.getByTestId('app-skills-save').click();
    await expect(page.getByTestId('app-skills-status')).toHaveText(`Saved ${skill}.`);
    await expect(page.locator(`[data-skill="${skill}"]`).getByTestId('app-skills-skill-description')).toHaveText('Restart a service, by its name');
    await expect(page.locator(`[data-skill="${skill}"]`).getByTestId('app-skills-skill-version')).toContainText('Version 3');
    expect(await inStorage(page)).not.toContain('Wait a minute');
    await page.context().close();
  });
});

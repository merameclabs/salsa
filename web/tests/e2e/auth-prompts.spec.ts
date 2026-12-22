import { spawnSync } from 'node:child_process';
import { randomBytes } from 'node:crypto';
import path from 'node:path';

import { type Locator, type Page, expect, test } from '@playwright/test';

import { PROMPT, appUrl, hookOf, panel, panelOpen, screenText, typeLine } from './app-helpers.ts';
import { openInbox } from './app-inbox-helpers.ts';
import { MARKUP_INSTRUCTION, MARKUP_PROMPT, OTP_CODE, OTP_PIN, TWO_FIRST, TWO_SECOND, WATCH_CODE } from './auth-accounts.ts';
import { authUrl } from './helpers.ts';

// Keyboard-interactive prompts and vaulted passwords, on the second `--dev` server that
// global-setup.ts starts (SALSA_AUTH_URL), whose targets are on a russh test server with scripted
// accounts. Its `[ssh] prompt_timeout_s` is 10: answers go in promptly, and the timeout test waits
// longer. In the app: the prompts are the session view's dialog
// (`app-prompt-dialog`), and the old status bar's state is the panel's status and the hook's.

/** The auth server's app, on WSS (`?transport=wss`): a test here reads every frame
 * the page sends, and Playwright records a WebSocket's and has no such hook for WebTransport. */
const WSS = '?transport=wss';

/** Opens `target` from home's list on the auth server's app. */
async function launch(page: Page, target: string): Promise<void> {
  await page.goto(appUrl(WSS, authUrl()));
  await page.getByTestId('salsa-targets-search').fill(target);
  await page.getByTestId(`salsa-target-${target}`).click();
  await expect(page.getByTestId('app-session-target')).toHaveText(target);
}

/** The status the panel of `target` shows. */
function status(page: Page, target: string) {
  return panel(page, target).getByTestId('app-session-status');
}

const dialogOf = (page: Page) => page.getByTestId('app-prompt-dialog');
const inputsOf = (page: Page) => dialogOf(page).locator('[data-testid^="app-prompt-input-"]');
const labelsOf = (page: Page) => dialogOf(page).locator('label');

test('keyboard-interactive prompts show in a dialog with their echo flags, and the answers open the session', async ({
  page,
}) => {
  await launch(page, 'kbd-otp');
  const dialog = dialogOf(page);
  await expect(dialog).toBeVisible();
  await expect(status(page, 'kbd-otp')).toHaveText('Waiting for your answer');
  expect((await hookOf(page).state())?.status).toBe('prompt');
  expect(await dialog.evaluate((d) => d.localName)).toBe('dialog');
  // Labelled by its title.
  const title = page.getByTestId('app-prompt-title');
  await expect(title).toHaveText('kbd-otp asks:');
  await expect(dialog).toHaveAttribute('aria-labelledby', (await title.getAttribute('id')) ?? '');
  await expect(dialog).toHaveAccessibleName('kbd-otp asks:');
  await expect(page.getByTestId('app-prompt-instruction')).toHaveText("Salsa's test server asks for a code and a PIN.");
  await expect(page.getByTestId('app-prompt-name')).toHaveCount(0);
  const labels = labelsOf(page);
  await expect(labels).toHaveText(['Verification code:', 'PIN:']);
  const inputs = inputsOf(page);
  await expect(inputs).toHaveCount(2);
  await expect(inputs.nth(0)).toHaveAttribute('type', 'text');
  await expect(inputs.nth(1)).toHaveAttribute('type', 'password');
  for (const i of [0, 1]) {
    await expect(inputs.nth(i)).toHaveAttribute('autocomplete', 'off');
    await expect(inputs.nth(i)).toHaveAttribute('spellcheck', 'false');
    await expect(inputs.nth(i)).toHaveAttribute('autocapitalize', 'off');
  }
  // Each label is its input's.
  await expect(inputs.nth(0)).toHaveAccessibleName('Verification code:');
  await expect(inputs.nth(1)).toHaveAccessibleName('PIN:');
  await expect(inputs.nth(0)).toBeFocused();

  // Typed, then submitted with Enter: Enter in the first input moves to the next.
  await page.keyboard.type(OTP_CODE);
  await page.keyboard.press('Enter');
  await expect(inputs.nth(1)).toBeFocused();
  await page.keyboard.type(OTP_PIN);
  await page.keyboard.press('Enter');
  await expect(dialog).toBeHidden();
  await expect(inputs).toHaveCount(0);
  await panelOpen(panel(page, 'kbd-otp'));
  await expect.poll(() => screenText(page)).toContain(PROMPT);
  await typeLine(page, 'echo prompted-$((2*21))');
  await expect.poll(() => screenText(page)).toMatch(/^prompted-42$/m);
  // Nothing the user typed is left in the page.
  const html = await page.content();
  expect(html).not.toContain(OTP_CODE);
  expect(html).not.toContain(OTP_PIN);
});

test('each round of prompts gets its own answers', async ({ page }) => {
  await launch(page, 'kbd-two');
  const inputs = inputsOf(page);
  await expect(labelsOf(page)).toHaveText(['First:']);
  await expect(inputs).toHaveAttribute('type', 'password');
  await inputs.fill(TWO_FIRST);
  await page.getByTestId('app-prompt-submit').click();
  // The second round, in a dialog of its own.
  await expect(labelsOf(page)).toHaveText(['Second:']);
  await expect(status(page, 'kbd-two')).toHaveText('Waiting for your answer');
  await expect(inputs).toHaveAttribute('type', 'text');
  await expect(inputs).toHaveValue('');
  await expect(inputs).toBeFocused();
  await page.keyboard.type(TWO_SECOND);
  await page.keyboard.press('Enter');
  await panelOpen(panel(page, 'kbd-two'));
  await expect(dialogOf(page)).toBeHidden();
});

test('a wrong answer fails the session with auth_failed', async ({ page }) => {
  await launch(page, 'kbd-otp');
  const inputs = inputsOf(page);
  await inputs.nth(0).fill('000000');
  await inputs.nth(1).fill(OTP_PIN);
  await page.getByTestId('app-prompt-submit').click();
  await expect(page.getByTestId('app-session-error')).toHaveAttribute('data-code', 'auth_failed');
  await expect(status(page, 'kbd-otp')).toHaveText('Failed');
  expect((await hookOf(page).state())?.error).toBe('auth_failed');
  await expect(dialogOf(page)).toBeHidden();
});

test('an unanswered prompt times out with auth_timeout', async ({ page }) => {
  test.setTimeout(60_000);
  await launch(page, 'kbd-otp');
  await expect(dialogOf(page)).toBeVisible();
  // The server's prompt timeout is 10 s.
  await expect(page.getByTestId('app-session-error')).toHaveAttribute('data-code', 'auth_timeout', { timeout: 20_000 });
  expect((await hookOf(page).state())?.error).toBe('auth_timeout');
  await expect(dialogOf(page)).toBeHidden();
  await expect(inputsOf(page)).toHaveCount(0);
});

test('cancelling a prompt closes the session', async ({ page }) => {
  await launch(page, 'kbd-otp');
  await expect(dialogOf(page)).toBeVisible();
  await inputsOf(page).nth(0).fill('half-typed');
  await page.getByTestId('app-prompt-cancel').click();
  // Closed: in the app, as Close does, its tab goes and the app is home.
  await expect(page.getByTestId('app-tab-kbd-otp')).toHaveCount(0);
  await expect(page.getByTestId('app-home')).toBeVisible();
  await expect(page.locator('salsa-terminal, salsa-desktop')).toHaveCount(0);
  await expect(dialogOf(page)).toBeHidden();
  await expect(inputsOf(page)).toHaveCount(0);
});

/** A REST call as the auth server's dev agent: its status and body. */
async function agentRest(page: Page, method: string, apiPath: string, body?: unknown): Promise<{ status: number; body: Record<string, unknown> }> {
  const devBin = process.env['SALSA_E2E_DEV_BIN'];
  const state = process.env['SALSA_E2E_AUTH_STATE'];
  if (!devBin || !state) throw new Error('SALSA_E2E_DEV_BIN or SALSA_E2E_AUTH_STATE is unset: global-setup.ts sets them');
  const url = `${authUrl()}/api/v1${apiPath}`;
  const out = spawnSync(devBin, ['agent', 'headers', '--agent-file', path.join(state, 'dev-agent.json'), '--method', method, '--url', url], {
    encoding: 'utf8',
    timeout: 30_000,
  });
  if (out.status !== 0) throw new Error(`salsa-dev agent headers failed: ${out.stderr}`);
  const headers: Record<string, string> = { 'content-type': 'application/json' };
  for (const line of out.stdout.split('\n')) {
    const at = line.indexOf(': ');
    if (at > 0) headers[line.slice(0, at)] = line.slice(at + 2);
  }
  const response = await page.request.fetch(url, { method, headers, ...(body === undefined ? {} : { data: body }) });
  const text = await response.text();
  return { status: response.status(), body: text === '' ? {} : (JSON.parse(text) as Record<string, unknown>) };
}

// Watching a tty job on a target whose login asks keyboard-interactive questions:
// kbd-watch lets the agent in on its certificate
// alone, and asks the person who watches, whose watch session logs in as them, for a code.
/** An agent's session on kbd-watch with a tty job, which has printed `agent-42`: its handle. */
async function jobToWatch(page: Page): Promise<string> {
  const opened = await agentRest(page, 'POST', '/sessions', { target: 'kbd-watch', open_key: `kbd-watch-${randomBytes(4).toString('hex')}` });
  expect(opened.status, JSON.stringify(opened.body)).toBe(201);
  const handle = opened.body['handle'] as string;
  const run = await agentRest(page, 'POST', `/sessions/${handle}/jobs`, {
    cmd: 'PS1="job$ " bash --norc --noprofile -i',
    tty: true,
    cols: 80,
    rows: 24,
    yield_ms: 1000,
  });
  expect(run.status, JSON.stringify(run.body)).toBe(201);
  await agentRest(page, 'POST', `/sessions/${handle}/jobs/${run.body['job'] as string}`, { chars: 'echo agent-$((40+2))\n' });
  return handle;
}

/** Clicks the job's Watch link in the auth server's Inbox: its workspace tab's panel, and the
 * hook's name for it. */
async function watchJob(page: Page, handle: string): Promise<{ w: Locator; which: string }> {
  await page.goto(appUrl(WSS, authUrl()));
  await openInbox(page);
  const link = page.locator('tr', { has: page.getByTestId(`app-inbox-session-${handle}`) }).getByTestId('app-inbox-session-watch');
  await expect(link).toBeVisible({ timeout: 8000 });
  const href = (await link.getAttribute('href')) ?? '';
  const id = decodeURIComponent(/\/app\/sessions\/([^?]+)\?/.exec(href)?.[1] ?? '');
  await link.click();
  return { w: panel(page, `join.${id}`), which: `app-panel-join.${id}` };
}

test("watching an agent's terminal job on a target whose login asks shows the person its prompt, and answered, the job", async ({ page }) => {
  test.setTimeout(90_000);
  const handle = await jobToWatch(page);
  try {
    const { w, which } = await watchJob(page, handle);

    // The target's question, in the dialog a person's own terminal shows.
    const dialog = dialogOf(page);
    await expect(dialog).toBeVisible();
    await expect(w.getByTestId('app-session-status')).toHaveText('Waiting for your answer');
    await expect(page.getByTestId('app-prompt-instruction')).toHaveText('A person signs in with a code.');
    await expect(labelsOf(page)).toHaveText(['Watch code:']);
    const input = inputsOf(page);
    await expect(input).toHaveAttribute('type', 'password');
    await expect(input).toBeFocused();
    // A wrong answer fails the watch with auth_failed, and its Reopen asks again.
    await page.keyboard.type('not-the-code');
    await page.keyboard.press('Enter');
    await expect(w.getByTestId('app-session-error')).toHaveAttribute('data-code', 'auth_failed');
    await expect(dialog).toBeHidden();
    await w.getByTestId('app-session-reconnect').click();
    await expect(dialog).toBeVisible();
    await expect(input).toBeFocused();
    await page.keyboard.type(WATCH_CODE);
    await page.keyboard.press('Enter');

    // Answered: the job, from its start, with the agent in control.
    await expect(dialog).toBeHidden();
    await panelOpen(w);
    await expect(w.getByTestId('app-lease-state')).toHaveText('The agent is in control.');
    await expect.poll(() => screenText(page, which), { timeout: 10_000 }).toMatch(/^agent-42\s*$/m);
    expect(await page.content()).not.toContain(WATCH_CODE);
  } finally {
    await agentRest(page, 'DELETE', `/sessions/${handle}`);
  }
});

test("a second watcher of a job whose login asks waits for the first one's answer, then sees the job too", async ({ page, context }) => {
  test.setTimeout(90_000);
  const handle = await jobToWatch(page);
  try {
    const first = await watchJob(page, handle);
    await expect(dialogOf(page)).toBeVisible();
    // The second joins the same watch session while the first is asked: it waits, unasked.
    const other = await context.newPage();
    const second = await watchJob(other, handle);
    await expect(second.w.getByTestId('app-session-status')).toHaveText('Connecting…');
    await expect(dialogOf(other)).toBeHidden();
    await expect(inputsOf(page)).toBeFocused();
    await page.keyboard.type(WATCH_CODE);
    await page.keyboard.press('Enter');
    // Answered: both see the job.
    for (const [p, { w, which }] of [[page, first], [other, second]] as const) {
      await panelOpen(w);
      await expect.poll(() => screenText(p, which), { timeout: 10_000 }).toMatch(/^agent-42\s*$/m);
    }
    await expect(dialogOf(other)).toBeHidden();
  } finally {
    await agentRest(page, 'DELETE', `/sessions/${handle}`);
  }
});

test('prompt text is shown as plain text', async ({ page }) => {
  await launch(page, 'kbd-markup');
  const dialog = dialogOf(page);
  await expect(dialog).toBeVisible();
  // The text, exactly, as text: no element is made from it, and no script runs.
  const instruction = page.getByTestId('app-prompt-instruction');
  expect(await instruction.evaluate((e) => e.textContent)).toBe(MARKUP_INSTRUCTION);
  await expect(instruction).toHaveCSS('white-space', 'pre-wrap');
  expect(await labelsOf(page).evaluate((e) => e.firstChild?.textContent)).toBe(MARKUP_PROMPT);
  await expect(dialog.locator('img, b, i, script')).toHaveCount(0);
  expect(await page.evaluate(() => (window as { __pwned?: number }).__pwned)).toBeUndefined();
  await inputsOf(page).fill(OTP_CODE);
  await page.keyboard.press('Enter');
  await panelOpen(panel(page, 'kbd-markup'));
  expect(await page.evaluate(() => (window as { __pwned?: number }).__pwned)).toBeUndefined();
});

test('a vaulted password logs in with no prompt and never reaches the page', async ({ page }) => {
  const password = process.env['SALSA_E2E_PASSWORD'];
  if (!password) throw new Error('SALSA_E2E_PASSWORD is unset: global-setup.ts sets it');
  // Every WebSocket frame the page sends or receives, as bytes.
  const frames: Buffer[] = [];
  page.on('websocket', (ws) => {
    ws.on('framesent', (f) => frames.push(Buffer.from(f.payload)));
    ws.on('framereceived', (f) => frames.push(Buffer.from(f.payload)));
  });
  // Any prompt dialog opened in the page, from its first document on.
  let prompted = false;
  await page.exposeFunction('__salsaPrompted', () => {
    prompted = true;
  });
  await page.addInitScript(() => {
    new MutationObserver(() => {
      if (document.querySelector('[data-testid="app-prompt-dialog"][open]') !== null) {
        void (window as unknown as { __salsaPrompted(): void }).__salsaPrompted();
      }
    }).observe(document, { attributes: true, childList: true, subtree: true });
  });
  await launch(page, 'pw-vault');
  await panelOpen(panel(page, 'pw-vault'));
  await expect.poll(() => screenText(page)).toContain(PROMPT);
  await typeLine(page, 'echo vaulted-ok');
  await expect.poll(() => screenText(page)).toMatch(/^vaulted-ok$/m);
  expect(prompted).toBe(false);
  await expect(dialogOf(page)).toBeHidden();
  expect(frames.length).toBeGreaterThan(0);
  const needle = Buffer.from(password);
  for (const frame of frames) expect(frame.includes(needle)).toBe(false);
  expect(await page.content()).not.toContain(password);
});

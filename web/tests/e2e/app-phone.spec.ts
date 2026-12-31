// Oversight on a phone: a person away from their desk, on a phone's screen
// (360 × 740 CSS px, touch, a mobile browser), does what a run needs of them from its notifications
// alone. A run on a prod desktop holds its first act: its notification's link opens the
// confirmation, which they confirm by touch. The run then asks them a question: its notification's
// link opens the run beside its target, and they reply in its agent panel. The run goes on: they
// open Runs from the navigation's menu button and stop it there. Every page fits the screen's width,
// and axe finds nothing on it.
//
// The notifications are real: the spec has a --dev server of its own whose push
// service is tools/harness/push-service, and a Firefox subscribed through it shows them
// (app-push-helpers.ts). The phone is Chromium's mobile emulation, beside it, as the same person
// (the server's dev principal): what a person does with a notification on their phone is open its
// link there, and that is what the phone does with the link Firefox's notification carries.

import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';

import { type APIRequestContext, type BrowserContext, type Page, expect, request, test } from '@playwright/test';

import { axeViolations, noSidewaysScroll, sessionOpen } from './app-helpers.ts';
import { type PushServer, type Shown, pushFirefox, pushLog, shownNotifications, startPushServer } from './app-push-helpers.ts';
import { type Vendor, startVendor, transcriptFile, vendorRequests } from './app-runs-helpers.ts';
import { type Desktop, desktopFor } from './desktop-helpers.ts';

/** A phone: its screen in CSS px, its pixel ratio, touch, and a mobile browser's user agent (so the
 * page's `<meta name="viewport">` is honoured, and `pointer: coarse` holds). */
const PHONE = {
  viewport: { width: 360, height: 740 },
  screen: { width: 360, height: 740 },
  deviceScaleFactor: 2,
  isMobile: true,
  hasTouch: true,
  userAgent: 'Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Mobile Safari/537.36',
} as const;

const TASK = 'Type salsa in the window';
const QUESTION = 'Salsa is typed. Should I save the file too?';
const REPLY = 'Yes, save it as salsa.txt';

let server: PushServer | null = null;
let profile = '';
let firefoxContext: BrowserContext | null = null;
let phoneContext: BrowserContext | null = null;
let api: APIRequestContext | null = null;
let vendor: Vendor | null = null;
let desk: Desktop | null = null;
let scratch: string[] = [];

test.beforeAll(async () => {
  server = await startPushServer();
});

test.afterEach(async () => {
  await firefoxContext?.close();
  firefoxContext = null;
  await phoneContext?.close();
  phoneContext = null;
  await api?.dispose();
  api = null;
  vendor?.stop();
  vendor = null;
  await desk?.done();
  desk = null;
  for (const d of [profile, ...scratch]) if (d) rmSync(d, { recursive: true, force: true });
  profile = '';
  scratch = [];
});

test.afterAll(async () => {
  await server?.stop();
});

/** Axe on the phone's page as it is now, and no sideways scroll. */
async function fits(phone: Page, what: string, found: string[]): Promise<void> {
  await noSidewaysScroll(phone);
  for (const v of await axeViolations(phone)) found.push(`${what}: ${v}`);
}

/** Waits until Firefox shows the run's notification titled `title`, and returns it. */
async function notified(look: Page, run: string, title: string): Promise<Shown> {
  let latest: Shown[] = [];
  await expect
    .poll(
      async () => {
        latest = await shownNotifications(look);
        return latest.find((n) => n.tag === run)?.title ?? null;
      },
      { timeout: 60_000, message: `no notification "${title}"` },
    )
    .toBe(title)
    .catch(async (e: unknown) => {
      throw new Error(`${String(e)}\nshown: ${JSON.stringify(latest)}\nthe push service's messages: ${JSON.stringify(await server!.messages())}\nits log:\n${pushLog(server!)}`);
    });
  return latest.find((n) => n.tag === run)!;
}

test('on a phone, by touch: a run’s notifications open its confirmation and its chat, and Runs stops it @app', async ({ browser }) => {
  test.setTimeout(180_000);
  const { base, state } = server!;
  api = await request.newContext({ baseURL: base, ignoreHTTPSErrors: true, extraHTTPHeaders: { 'sec-fetch-site': 'same-origin' } });

  // Firefox at the desk, with this person's notifications on (Preferences).
  profile = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-firefox-'));
  firefoxContext = await pushFirefox(server!, profile);
  const look = firefoxContext.pages()[0] ?? (await firefoxContext.newPage());
  await look.goto(`${base}/app/preferences`);
  await look.getByTestId('app-prefs-notify').getByTestId('app-notify-toggle').click();
  await expect(look.getByTestId('app-notify-status')).toHaveText('Notifications on', { timeout: 30_000 });

  // A run on a prod desktop: its first act is held; then it asks a question; then, after the
  // reply, it works on until it is stopped (its next answer held until a file that never comes).
  const tx = transcriptFile(['click', 683, 384, '+', 'type', 'salsa', 'chat', QUESTION, 'say', 'Saving it.', 'screenshot', 'say', 'Done.', 'done']);
  scratch.push(tx.dir);
  vendor = await startVendor(tx.path, [`2:${path.join(tx.dir, 'never')}`]);
  desk = await desktopFor(state, [], ['--tag', 'prod']);
  const provider = await api.put('/api/v1/admin/providers/e2e-phone', {
    headers: { 'if-none-match': '*' },
    data: { kind: 'anthropic', model: 'claude-opus-5-5', base_url: `http://127.0.0.1:${vendor.port}`, roles: [], run_tokens: 2_000_000, key: vendor.key },
  });
  expect(provider.status(), await provider.text()).toBe(201);
  const created = await api.post('/api/v1/runs', { data: { task: TASK, target: desk.target, provider: 'e2e-phone' } });
  expect(created.status(), await created.text()).toBe(201);
  const run = ((await created.json()) as { id: string }).id;
  const runState = async () => ((await (await api!.get('/api/v1/runs')).json()) as { items: { id: string; state: string }[] }).items.find((r) => r.id === run)?.state;

  // The phone.
  phoneContext = await browser.newContext({ ...PHONE, ignoreHTTPSErrors: true, bypassCSP: true });
  const phone = await phoneContext.newPage();
  const found: string[] = [];

  // 1. The confirmation's notification: its link, on the phone, is the confirmation, confirmed by touch.
  const confirm = await notified(look, run, 'A confirmation waits for you');
  expect(confirm.url).toMatch(/^\/app\/confirmations\/ap-[0-9a-f]+$/);
  await phone.goto(new URL(confirm.url, base).href);
  const yes = phone.getByTestId('app-confirm-yes');
  await expect(yes).toBeVisible({ timeout: 30_000 });
  await expect(phone.getByTestId('app-shell')).toHaveAttribute('data-layout', 'phone');
  await fits(phone, 'the confirmation', found);
  await yes.tap();

  // 2. The question's notification replaces it (the run's tag): its link opens the run beside its
  // target, with the reply box; the reply is typed and sent by touch.
  const reply = await notified(look, run, 'An agent waits for your reply');
  expect(reply.url).toBe(`/app/targets/${desk.target}?focus=agent&run=${run}`);
  await phone.goto(new URL(reply.url, base).href);
  const agent = phone.getByTestId('app-agent-panel');
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('Waiting for your reply.', { timeout: 30_000 });
  await expect(agent.getByTestId('salsa-agent-step-model')).toHaveText(`It said: ${QUESTION}`);
  await sessionOpen(phone, 30_000);
  // The panel is under the session, and the page is the screen's height: the question, the reply
  // box, Send and Stop are all on it, with no scrolling.
  await expect.poll(() => phone.evaluate(() => document.documentElement.scrollHeight - innerHeight), { message: 'the page scrolls' }).toBeLessThanOrEqual(0);
  const box = agent.getByTestId('salsa-agent-message');
  for (const control of [box, agent.getByTestId('salsa-agent-message-send'), agent.getByTestId('salsa-agent-stop'), agent.getByTestId('salsa-agent-step-model')]) {
    await expect(control).toBeInViewport({ ratio: 1 });
  }
  // A phone has no keyboard to hold the escape chord on: the first session isn't told it.
  await expect(phone.getByTestId('app-session-tip')).toHaveCount(0);
  await box.tap();
  await expect(box).toBeFocused();
  await phone.keyboard.type(REPLY);
  await fits(phone, 'the run beside its target, with its reply box', found);
  await agent.getByTestId('salsa-agent-message-send').tap();
  await expect(agent.getByTestId('salsa-agent-step-message')).toHaveText(`You said: ${REPLY}`, { timeout: 15_000 });
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('Working…');
  // The model's next turn has the reply as the person's words.
  await expect.poll(() => vendorRequests(vendor!).length, { timeout: 15_000 }).toBe(3);
  expect(vendorRequests(vendor)[2]?.body.messages.at(-1)).toEqual({ role: 'user', content: [{ type: 'text', text: REPLY }] });

  // 3. Runs, from the navigation's menu button: the run is at work, and Stop ends it.
  const menu = phone.getByTestId('app-nav-toggle');
  await menu.tap();
  await expect(menu).toHaveAttribute('aria-expanded', 'true');
  await phone.getByTestId('app-nav-runs').tap();
  await expect(menu).toHaveAttribute('aria-expanded', 'false');
  const row = phone.getByTestId('app-runs-running').locator(`[data-run="${run}"]`);
  await expect(row.getByTestId('app-runs-run-task')).toHaveText(TASK, { timeout: 15_000 });
  // Its task is whole, on a line of its own: a phone has no hover to read a cut one's title.
  expect(await row.getByTestId('app-runs-run-task').evaluate((h) => h.scrollWidth <= h.clientWidth)).toBe(true);
  await fits(phone, 'Runs', found);
  // Stop is two taps in place: the first asks, the second stops.
  await row.getByTestId('app-runs-run-stop').tap();
  await expect(row.getByTestId('app-runs-run-stop')).toHaveText('Stop the run');
  await row.getByTestId('app-runs-run-stop').tap();
  await expect(phone.getByTestId('app-runs-status')).toHaveText(`Stopped the run “${TASK}” on ${desk.target}.`, { timeout: 15_000 });
  await expect.poll(runState, { timeout: 15_000 }).toBe('stopped');
  // Nothing moves under the person while the focus is in the lists (the row's task has it, its Stop
  // gone): the row says Stopped in place. A tap off the lists lets it go to Ended.
  await expect(row.getByTestId('app-runs-run-pill')).toHaveText('Stopped', { timeout: 15_000 });
  await expect(row.getByTestId('app-runs-run-task')).toBeFocused();
  await phone.getByTestId('app-runs-status').tap();
  await expect(phone.getByTestId('app-runs-ended').locator(`[data-run="${run}"]`)).toBeVisible({ timeout: 15_000 });
  await fits(phone, 'Runs, the run stopped', found);

  // 4. The Inbox, from the menu: nothing waits now.
  await menu.tap();
  await phone.getByTestId('app-nav-inbox').tap();
  await expect(phone.getByTestId('app-inbox')).toBeVisible();
  await fits(phone, 'the Inbox', found);

  expect(found).toEqual([]);
  await api.delete('/api/v1/admin/providers/e2e-phone', { headers: { 'if-match': '*' } });
});

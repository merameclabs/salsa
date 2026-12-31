// The embed kit's iframe host: the iframe example's site
// (web/examples/iframe), server-rendered on another origin than Salsa's with none of Salsa's code in
// its page, does what the embedder's guide (docs/guides/embedding.md, "A site that frames Salsa")
// says: it lists the targets its backend offers, opens one in Salsa's iframe page, plays the
// recording of what was typed in it there, and directs an agent from its own forms (a held act
// confirmed, its end, and a stop), watching the desktop of the run it directs in the frame.
// And the iframe page is shown only in a page of an
// origin that `[embed] origins` lists. Global setup serves the site with the main server's dev principal.
//
// The suite runs three times over on several workers against one server: each test's provider and
// desktop are its own, and it picks them by name.

import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import type { AddressInfo } from 'node:net';
import { randomBytes } from 'node:crypto';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { type Page, expect, test } from '@playwright/test';

import { appUrl, axeViolations, sessionLines } from './app-helpers.ts';
import { type Desktop, desktopFor, env } from './desktop-helpers.ts';
import { type Vendor, leaseAs, providerName, removeProvider, setUpProvider, startVendor, vendorRequests } from './app-runs-helpers.ts';
import { guideShot } from './embed-shots.ts';

const site = () => env('SALSA_EMBED_IFRAME_URL');

let desktops: Desktop[] = [];
let vendors: Vendor[] = [];
let providers: string[] = [];
const files: string[] = [];
test.afterEach(async ({ page }) => {
  await Promise.all(desktops.map((d) => d.done()));
  for (const v of vendors) v.stop();
  for (const p of providers) await removeProvider(page, p);
  for (const f of files.splice(0)) rmSync(f, { force: true, recursive: true });
  desktops = [];
  vendors = [];
  providers = [];
});

test.use({ viewport: { width: 1400, height: 1100 } });

const frame = (page: Page) => page.frameLocator('[data-testid="site-frame"]');

/** Starts `task` on `target` with provider `name` from the site's form: the page it lands on shows
 * the run; its id. */
async function startRun(page: Page, target: string, name: string, task: string): Promise<string> {
  await page.getByTestId('site-agent-target').selectOption(target);
  await page.getByTestId('site-agent-provider').selectOption(name);
  await page.getByTestId('site-agent-task').fill(task);
  await page.getByTestId('site-agent-start').click();
  await page.waitForURL(/\?run=ru-[0-9a-f]{24}$/);
  const id = new URL(page.url()).searchParams.get('run')!;
  await expect(page.getByTestId('site-run-state')).toHaveText(new RegExp(`^${id} `));
  return id;
}

test("a site with Salsa's iframe page lists its targets, opens one in the frame, and plays its recording there @embed", async ({ page }) => {
  test.setTimeout(90_000);
  const desk = await desktopFor(env('SALSA_E2E_STATE'));
  desktops.push(desk);
  await page.goto(site());
  // The site's page holds none of Salsa's code: its scripts are its own.
  const scripts = await page.evaluate(() => [...document.scripts].map((s) => s.src));
  expect(scripts).toEqual([new URL('/site.js', site()).href]);
  const targets = page.getByTestId('site-targets');
  await expect(targets.getByRole('listitem').filter({ hasText: 'dev-ssh' })).toContainText('ssh');
  await expect(targets.getByRole('listitem').filter({ hasText: desk.target })).toContainText('vnc');
  await expect(targets.getByRole('listitem').filter({ hasText: 'lab-ssh' })).toHaveCount(0);

  // Open opens an ssh target in the frame's terminal; the frame says how it goes.
  const status = page.getByTestId('site-frame-status');
  await page.getByTestId('site-open-dev-ssh').click();
  await expect(status).toHaveText('terminal open', { timeout: 15_000 });
  const session = (await status.getAttribute('data-session'))!;
  expect(session).toMatch(/^s-/);
  const word = `frame-${randomBytes(4).toString('hex')}`;
  // In /tmp, not the run's own temporary directory: the command is in the guide's picture, and a
  // longer directory (a check run's) wraps it onto more lines.
  const file = `/tmp/salsa-${word}`;
  files.push(file);
  await frame(page).locator('salsa-terminal').click();
  await page.keyboard.type(`printf '%s-%s\\n' ${word} played | tee ${file}`);
  await page.keyboard.press('Enter');
  await expect.poll(() => (existsSync(file) ? readFileSync(file, 'utf8').trim() : null), { timeout: 10_000 }).toBe(`${word}-played`);
  // The output is on the server's screen, so the recording holds it before the session ends.
  await expect.poll(() => sessionLines(page, session), { timeout: 10_000 }).toContain(`${word}-played`);
  // The site's own colours, which it sent the frame (`salsa:theme`): the box's, and the terminal's
  // background, which its session's box takes from the gateway's screen.
  const shadowBackground = (selector: string) =>
    frame(page)
      .locator('salsa-terminal')
      .evaluate((e, s) => getComputedStyle(e.shadowRoot!.querySelector(s)!).backgroundColor, selector);
  expect(await shadowBackground('.box')).toBe('rgb(243, 235, 221)');
  await expect.poll(() => shadowBackground('.session'), { timeout: 10_000 }).toBe('rgb(255, 250, 240)');
  // The word in the terminal's first two lines is random, and the cursor on its third blinks
  // (a band down to its fourth). And the site's lists (targets and recordings) are the suite's
  // shared server's, other tests' desktops and recordings among them, with what they push down:
  // the column left of the frame, from the targets down.
  const listed = (await targets.boundingBox())!;
  const framed = (await page.getByTestId('site-frame').boundingBox())!;
  await guideShot(page, 'embedding-iframe.png', {
    volatile: [{ top: page.getByTestId('site-frame'), height: 64 }, { x: 0, y: listed.y, width: framed.x, height: 2_000 }],
  });
  // A theme the site sends with the terminal open redraws it at once:
  // its session's box, and its cells (the last row's, empty).
  await page.evaluate(() => {
    const f = document.querySelector<HTMLIFrameElement>('[data-testid="site-frame"]')!;
    f.contentWindow!.postMessage({ type: 'salsa:theme', properties: { '--salsa-terminal-background': '#203040' } }, new URL(f.src).origin);
  });
  await expect.poll(() => shadowBackground('.session'), { timeout: 10_000 }).toBe('rgb(32, 48, 64)');
  await expect
    .poll(
      () =>
        frame(page)
          .locator('salsa-terminal')
          .evaluate((e) => {
            const canvas = e.shadowRoot!.querySelector<HTMLCanvasElement>('canvas[part="screen"]')!;
            const [r, g, b] = canvas.getContext('2d')!.getImageData(1, canvas.height - 2, 1, 1).data;
            return [r, g, b];
          }),
      { timeout: 10_000 },
    )
    .toEqual([32, 48, 64]);
  // Close closes the frame's terminal, and the frame tells the site so.
  await page.getByTestId('site-close').click();
  await expect(status).toHaveText('terminal closed', { timeout: 10_000 });
  expect(await status.getAttribute('data-session')).toBe(session);
  await expect(frame(page).locator('salsa-terminal')).toHaveCount(0);

  // The page is made on the server: a reload lists the recording, and Play plays it in the frame.
  const play = page.getByTestId(`site-play-${session}`);
  await expect(async () => {
    await page.reload();
    await expect(play).toBeVisible({ timeout: 1_000 });
  }).toPass({ timeout: 15_000 });
  // Every status the frame posts, in order, as the site hears them.
  await page.evaluate(() => {
    const heard: unknown[] = [];
    (window as any).heardStatuses = heard;
    window.addEventListener('message', (e) => {
      if (e.data?.type === 'salsa:status') heard.push({ element: e.data.element, status: e.data.status });
    });
  });
  await play.click();
  await expect(status).toHaveText(/^player (playing|ended)$/, { timeout: 15_000 });
  await expect
    .poll(() => frame(page).locator('salsa-player').evaluate((e) => ((e as any).screenText() ?? []).join('\n')), { timeout: 30_000 })
    .toContain(`${word}-played`);

  // Open opens a vnc target in the frame's desktop, in place of the player.
  await page.getByTestId(`site-open-${desk.target}`).click();
  await expect(status).toHaveText('desktop open', { timeout: 15_000 });
  await expect(frame(page).locator('salsa-player')).toHaveCount(0);
  await expect(frame(page).locator('salsa-desktop')).toHaveCount(1);
  // The player was reported closed when the desktop took its place, and nothing of it after.
  const heard = (await page.evaluate(() => (window as any).heardStatuses)) as { element: string; status: string }[];
  const closed = heard.findIndex((h) => h.element === 'player' && h.status === 'closed');
  expect(closed, JSON.stringify(heard)).toBeGreaterThan(0);
  expect(heard.slice(closed + 1).filter((h) => h.element === 'player'), JSON.stringify(heard)).toEqual([]);
  expect(heard.findIndex((h) => h.element === 'desktop'), JSON.stringify(heard)).toBeGreaterThan(closed);

  // A theme with an entry that isn't a listed property (a camelCase slip) takes the rest, and the
  // frame's console names the one it ignored.
  const warnings: string[] = [];
  page.on('console', (m) => {
    if (m.type() === 'warning' && m.text().includes('salsa:theme')) warnings.push(m.text());
  });
  await page.evaluate(() => {
    const f = document.querySelector<HTMLIFrameElement>('[data-testid="site-frame"]')!;
    const properties = { '--salsa-background': '#00ff00', '--salsa-terminal-brightRed': '#ff0000' };
    f.contentWindow!.postMessage({ type: 'salsa:theme', properties }, new URL(f.src).origin);
  });
  await expect
    .poll(() => frame(page).locator('salsa-desktop').evaluate((e) => getComputedStyle(e.shadowRoot!.querySelector('.box')!).backgroundColor), { timeout: 10_000 })
    .toBe('rgb(0, 255, 0)');
  await expect.poll(() => warnings, { timeout: 10_000 }).toEqual([expect.stringContaining('"--salsa-terminal-brightRed"')]);

  // Close closes the desktop, and the frame says so.
  await page.getByTestId('site-close').click();
  await expect(status).toHaveText('desktop closed', { timeout: 10_000 });
  await expect(frame(page).locator('salsa-desktop')).toHaveCount(0);
});

test('a site directs an agent from its own forms: a held act confirmed, its end, and a stop @embed', async ({ page }) => {
  test.setTimeout(150_000);
  const vendor = await startVendor();
  // The other's first answer never comes.
  const thinking = await startVendor(undefined, ['0:/nonexistent/never']);
  vendors.push(vendor, thinking);
  const name = providerName();
  const slow = providerName();
  providers.push(name, slow);
  await setUpProvider(page, name, vendor);
  await setUpProvider(page, slow, thinking);
  const desk = await desktopFor(env('SALSA_E2E_STATE'), [], ['--tag', 'prod']);
  desktops.push(desk);
  const state = page.getByTestId('site-run-state');
  const steps = page.getByTestId('site-run-steps');

  await page.goto(site());
  const first = await startRun(page, desk.target, name, 'Type salsa in the window');
  await expect(page.getByTestId('site-agent-start')).toBeDisabled();
  await expect(steps.getByRole('listitem').filter({ hasText: 'started' })).toContainText('Type salsa in the window');
  // The prod desktop holds the act: the page offers Confirm, a form of its own.
  await expect(state).toHaveText(`${first} waiting`, { timeout: 30_000 });
  await expect(page.getByTestId('site-run-held')).toBeVisible();
  await page.getByTestId('site-run-confirm').click();
  await page.waitForURL(new RegExp(`\\?run=${first}$`));
  await expect(steps.getByRole('listitem').filter({ hasText: /^decided/ })).toHaveCount(1, { timeout: 30_000 });
  await expect(state).toHaveText(`${first} done`, { timeout: 30_000 });
  await expect(page.getByTestId('site-run-held')).toBeHidden();
  await expect(page.getByTestId('site-agent-start')).toBeEnabled();

  // On the provider whose model never answers, Stop stops the run while the model thinks.
  const second = await startRun(page, desk.target, slow, 'Type salsa again');
  expect(second).not.toBe(first);
  await expect.poll(() => vendorRequests(thinking).length, { timeout: 30_000 }).toBe(1);
  await page.getByTestId('site-run-stop').click();
  await page.waitForURL(new RegExp(`\\?run=${second}$`));
  await expect(state).toHaveText(`${second} stopped`, { timeout: 15_000 });
  await expect(steps.getByRole('listitem').last()).toContainText('Stopped by you');
  expect(vendorRequests(vendor).every((r) => r.key_ok)).toBe(true);
});

test('a site replies to a run that asks and wakes one that sleeps, from its own forms @embed', async ({ page }) => {
  // The run's message box (POST /runs/ID/message, the
  // backend's run_message) and its Wake (POST /runs/ID/wake, run_wake).
  test.setTimeout(150_000);
  const question = 'Which word should I type in the window?';
  const what = 'the build window';
  const vendor = await startVendor(['chat', question, 'say', 'I wait for it.', 'wait_for', what, 'with', 'check_every', '2', 'with', 'until', '600', 'say', 'It came.', 'done']);
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);
  await setUpProvider(page, name, vendor);
  const desk = await desktopFor(env('SALSA_E2E_STATE'));
  desktops.push(desk);
  const state = page.getByTestId('site-run-state');
  const steps = page.getByTestId('site-run-steps');
  const box = page.getByTestId('site-run-message');
  const wake = page.getByTestId('site-run-wake');

  await page.goto(site());
  const id = await startRun(page, desk.target, name, 'Type a word in the window');
  // It asks: the box is the reply's, and there is nothing to wake.
  await expect(state).toHaveText(`${id} asking`, { timeout: 30_000 });
  await expect(steps.getByRole('listitem').filter({ hasText: question })).toHaveCount(1);
  await expect(page.getByTestId('site-run-message-label')).toHaveText('Your reply to the agent');
  await expect(wake).toBeHidden();
  // Words of only spaces: Salsa refuses them, and the run's page says so.
  await box.fill('   ');
  await page.getByTestId('site-run-message-send').click();
  await expect(page.getByTestId('site-refused')).toHaveText(/^refused invalid_request: /);
  await expect(page).toHaveURL(new RegExp(`\\?run=${id}&refused=`));
  await expect(state).toHaveText(`${id} asking`);
  // The reply: the page made after it has the box empty, and the run's step for it.
  await box.fill('chat');
  await page.getByTestId('site-run-message-send').click();
  await expect(page).toHaveURL(new RegExp(`\\?run=${id}$`));
  await expect(page.getByTestId('site-refused')).toHaveCount(0);
  await expect(box).toHaveValue('');
  await expect(steps.getByRole('listitem').filter({ hasText: /^message/ })).toHaveText('messagechat', { timeout: 15_000 });
  await expect.poll(() => vendorRequests(vendor).length, { timeout: 30_000 }).toBe(2);
  expect(vendorRequests(vendor)[1]?.body.messages.at(-1)).toEqual({ role: 'user', content: [{ type: 'text', text: 'chat' }] });

  // It sleeps: Wake, and it looks now; then it ends, and the forms go.
  await expect(state).toHaveText(`${id} sleeping`, { timeout: 30_000 });
  await expect(page.getByTestId('site-run-message-label')).toHaveText('Message to the agent');
  expect(vendorRequests(vendor)).toHaveLength(2);
  await wake.click();
  await expect(steps.getByRole('listitem').filter({ hasText: /^woke/ })).toHaveCount(1, { timeout: 30_000 });
  await expect(state).toHaveText(`${id} done`, { timeout: 30_000 });
  expect(vendorRequests(vendor)).toHaveLength(3);
  await expect(wake).toBeHidden();
  await expect(page.getByTestId('site-run-message-form')).toBeHidden();
  await expect(page.getByTestId('site-agent-start')).toBeEnabled();
});

test('a site watches the desktop of the run it directs in the frame, and hears who acts on it @embed', async ({ page }) => {
  test.setTimeout(120_000);
  // The model thinks until the test has watched: the run's desktop is open all the while.
  const held = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-iframe-watch-'));
  files.push(held);
  const hold = path.join(held, 'go');
  const vendor = await startVendor(undefined, [`0:${hold}`]);
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);
  await setUpProvider(page, name, vendor);
  const desk = await desktopFor(env('SALSA_E2E_STATE'));
  desktops.push(desk);
  const status = page.getByTestId('site-frame-status');
  const lease = page.getByTestId('site-run-lease');
  const watch = frame(page).locator('salsa-desktop');

  await page.goto(site());
  const id = await startRun(page, desk.target, name, 'Type salsa in the window');
  // Its session's step comes, and the site has the frame join the run's desktop: a viewer, whose
  // ticket the site's backend asked for as a view ticket.
  await expect(page.getByTestId('site-run-steps').getByRole('listitem').filter({ hasText: /^session/ })).toHaveCount(1, { timeout: 30_000 });
  await expect(status).toHaveText('desktop open', { timeout: 15_000 });
  const session = (await status.getAttribute('data-session'))!;
  expect(session).toMatch(/^sh-[0-9a-f]{24}$/);
  expect(await watch.evaluate((e) => (e as any).status.role)).toBe('viewer');
  // The frame passes the lease on: the agent acts.
  await expect(lease).toHaveText('The agent acts.', { timeout: 15_000 });

  // A person pauses the agent in Salsa's own page, then hands it back: the site hears each.
  const salsa = await page.context().newPage();
  await salsa.goto(appUrl());
  expect(await leaseAs(salsa, session, 'pause')).toBe(200);
  await expect(lease).toHaveText('Paused: no one acts.', { timeout: 10_000 });
  expect(await leaseAs(salsa, session, 'hand_back')).toBe(200);
  await expect(lease).toHaveText('The agent acts.', { timeout: 10_000 });
  await salsa.close();

  // The frame's connection drops: its resume joins the
  // desktop again, a viewer still on a slot of its own, and the site hears who acts again.
  const viewer = (await watch.evaluate((e) => (e as any).status.viewer)) as string;
  expect(viewer).toMatch(/^v-/);
  await watch.evaluate((e) => (e as any).session.link.post({ type: 'drop', fresh: false }));
  await expect.poll(() => watch.evaluate((e) => (e as any).status.viewer), { timeout: 15_000 }).not.toBe(viewer);
  await expect(status).toHaveText('desktop open', { timeout: 15_000 });
  expect(await status.getAttribute('data-session')).toBe(session);
  expect(await watch.evaluate((e) => [(e as any).status.status, (e as any).status.role])).toEqual(['open', 'viewer']);
  await expect(lease).toHaveText('The agent acts.', { timeout: 10_000 });

  // The page is made on the server: after a reload it names the run's desktop, and the frame
  // watches it again. Even when the site's script runs only after the frame's page said it listens,
  // as it can when the frame's page comes from the
  // cache: site.js is held back until the page has heard the frame's own `salsa:ready`, and the
  // site's `salsa:hello` is answered.
  await page.addInitScript(() => {
    addEventListener('message', (e) => {
      if (e.data?.type === 'salsa:ready') (window as any).frameReady = true;
    });
  });
  let heldBack = false;
  await page.route('**/site.js', async (route) => {
    heldBack = await page
      .waitForFunction(() => (window as any).frameReady === true, undefined, { polling: 100, timeout: 15_000 })
      .then(() => true)
      .catch(() => false);
    await route.continue();
  });
  await page.reload();
  await expect.poll(() => heldBack, { timeout: 20_000 }).toBe(true);
  await expect(page.getByTestId('site-run')).toHaveAttribute('data-watch', session);
  await expect(status).toHaveText('desktop open', { timeout: 15_000 });
  expect(await status.getAttribute('data-session')).toBe(session);
  await expect(lease).toHaveText('The agent acts.', { timeout: 15_000 });

  // The model answers, and the run ends: its session closes, and the frame's watch with it.
  writeFileSync(hold, '');
  await expect(page.getByTestId('site-run-state')).toHaveText(new RegExp(`^${id} (done|failed)$`), { timeout: 60_000 });
  await expect(status).toHaveText('desktop closed', { timeout: 15_000 });
  // A closed watch says nothing of who acts.
  await expect(lease).toHaveText('');
});

/** A page on 127.0.0.1 (an origin `[embed] origins` doesn't list: the hosts are on localhost),
 * served by the test, that frames Salsa's iframe page and keeps what the frame posts to it in
 * `window.heard`. A local server, not a fulfilled route: Chromium's local network access checks
 * refuse a fulfilled page's frame of 127.0.0.1. Its URL, and a function that stops it. */
async function unlistedPage(): Promise<{ url: string; stop: () => void }> {
  const body = `<!doctype html><title>framing</title><script>window.heard = []; addEventListener('message', (e) => heard.push(e.data));</script><iframe src="${env('SALSA_URL')}/embed/frame"></iframe>`;
  const server = createServer((_, res) => res.writeHead(200, { 'Content-Type': 'text/html' }).end(body));
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  const { port } = server.address() as AddressInfo;
  return { url: `http://127.0.0.1:${port}/`, stop: () => server.close() };
}

// The frame's one line (app/src/frame/notice.ts): a person who looks at the frame alone reads
// where the session is, and has one thing to do about it.
test('the frame says where its session is in one line: nothing while it is open, its end with Reopen, and why one never opened with Try again @embed', async ({
  page,
}) => {
  test.setTimeout(90_000);
  await page.goto(site());
  const status = page.getByTestId('site-frame-status');
  const line = frame(page).getByTestId('frame-notice-text');
  const action = frame(page).getByTestId('frame-notice-action');
  // Nothing shown: no line. An open session: none over it.
  await expect(frame(page).locator('script[type="module"]')).toHaveCount(1);
  await expect(line).toHaveCount(0);
  await page.getByTestId('site-open-dev-ssh').click();
  await expect(status).toHaveText('terminal open', { timeout: 15_000 });
  await expect(line).toHaveCount(0);
  const first = (await status.getAttribute('data-session'))!;
  // The shell exits: the session has ended, and Reopen opens the target again, a new session.
  await frame(page).locator('salsa-terminal').click();
  await page.keyboard.type('exit');
  await page.keyboard.press('Enter');
  await expect(line).toHaveText('This session ended.', { timeout: 15_000 });
  await expect(line).toHaveRole('status');
  await expect(status).toHaveText('terminal closed');
  await expect(action).toHaveText('Reopen');
  await action.click();
  await expect(status).toHaveText('terminal open', { timeout: 15_000 });
  await expect(line).toHaveCount(0);
  expect(await status.getAttribute('data-session')).not.toBe(first);
  // A target the site's backend may not open never opens: why, and Try again, which asks again.
  await page.evaluate(() => {
    const f = document.querySelector<HTMLIFrameElement>('[data-testid="site-frame"]')!;
    f.contentWindow!.postMessage({ type: 'salsa:open', target: 'no-such-target', kind: 'ssh' }, new URL(f.src).origin);
  });
  await expect(line).toHaveText('Couldn’t connect: it isn’t available to this page.', { timeout: 15_000 });
  await expect(status).toHaveText(/^terminal error /);
  await expect(action).toHaveText('Try again');
  const asked = page.waitForRequest((r) => r.url().endsWith('/tickets') && r.method() === 'POST');
  await action.click();
  await asked;
  await expect(line).toHaveText('Couldn’t connect: it isn’t available to this page.', { timeout: 15_000 });
  // The line and its button are within the frame at a phone's width, where the site's columns stack.
  await page.setViewportSize({ width: 390, height: 800 });
  await page.getByTestId('site-frame').scrollIntoViewIfNeeded();
  await expect(action).toBeVisible();
  const box = (await frame(page).getByTestId('frame-notice').locator('.frame-notice-card').boundingBox())!;
  const framed = (await page.getByTestId('site-frame').boundingBox())!;
  expect(box.x).toBeGreaterThanOrEqual(framed.x);
  expect(box.x + box.width).toBeLessThanOrEqual(framed.x + framed.width);
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth), 'the site has no sideways scroll').toBe(true);
  // Close takes the line away.
  await page.getByTestId('site-close').click();
  await expect(line).toHaveCount(0);
});

test("Salsa's iframe page is shown in a listed origin's page, and refused in any other @embed", async ({ page }) => {
  const consoled: string[] = [];
  page.on('console', (m) => consoled.push(m.text()));
  // A listed origin (the site's): the frame's page loads, and runs.
  await page.goto(site());
  await expect(frame(page).locator('script[type="module"]')).toHaveCount(1);
  expect(consoled.filter((m) => /frame-ancestors/.test(m))).toEqual([]);
  // Another origin: the browser refuses to show it, by its frame-ancestors, and it never runs.
  const unlisted = await unlistedPage();
  try {
    await page.goto(unlisted.url);
    await expect.poll(() => consoled.find((m) => /frame-ancestors/.test(m)) ?? null, { timeout: 15_000 }).toContain(new URL(site()).origin);
    expect(page.frames().map((f) => f.url())).toContain('chrome-error://chromewebdata/');
    expect(await page.evaluate(() => (window as any).heard)).toEqual([]);
  } finally {
    unlisted.stop();
  }
});

test.describe('axe', () => {
  // axe's script is added to the site's page and to Salsa's, which their CSPs refuse.
  test.use({ bypassCSP: true });

  test("the iframe example's site, and Salsa's page in its frame, pass axe with a target open @embed", async ({ page }) => {
    test.setTimeout(60_000);
    const desk = await desktopFor(env('SALSA_E2E_STATE'));
    desktops.push(desk);
    await page.goto(site());
    await page.getByTestId('site-open-dev-ssh').click();
    await expect(page.getByTestId('site-frame-status')).toHaveText('terminal open', { timeout: 15_000 });
    // The page with Salsa's page in its frame (axeViolations checks the frames as part of the page).
    expect(await axeViolations(page)).toEqual([]);
    // And a desktop in the frame.
    await page.getByTestId(`site-open-${desk.target}`).click();
    await expect(page.getByTestId('site-frame-status')).toHaveText('desktop open', { timeout: 15_000 });
    expect(await axeViolations(page)).toEqual([]);
  });

  // The frame's one line is on a card of its own colours, light or dark as the browser is, over
  // whatever colour the site gave the box: both pass, with the line's button.
  for (const scheme of ['light', 'dark'] as const) {
    test(`the frame's line over a session that never opened passes axe in the ${scheme} scheme @embed`, async ({ page }) => {
      test.setTimeout(60_000);
      await page.emulateMedia({ colorScheme: scheme });
      await page.goto(site());
      await expect(frame(page).locator('script[type="module"]')).toHaveCount(1);
      await page.evaluate(() => {
        const f = document.querySelector<HTMLIFrameElement>('[data-testid="site-frame"]')!;
        f.contentWindow!.postMessage({ type: 'salsa:open', target: 'no-such-target', kind: 'ssh' }, new URL(f.src).origin);
      });
      await expect(frame(page).getByTestId('frame-notice-action')).toHaveText('Try again', { timeout: 15_000 });
      const card = frame(page).locator('.frame-notice-card');
      const background = await card.evaluate((e) => getComputedStyle(e).backgroundColor);
      expect(background).toBe(scheme === 'dark' ? 'rgb(27, 27, 31)' : 'rgb(255, 255, 255)');
      expect(await axeViolations(page)).toEqual([]);
    });
  }
});

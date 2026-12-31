// The embed kit's React host: the React example (web/examples/react),
// served by the plain example's backend with `--page`, on another origin than Salsa's, does what the
// embedder's guide (docs/guides/embedding.md, "A React application") says: it lists the targets its
// backend offers, opens one, plays the recording of what was typed in it, and directs an agent (a
// held act confirmed in place, its end, and a stop), and watches the desktop of the run it directs.
// Global setup builds the example and serves it
// with the main server's dev principal.
//
// The suite runs three times over on several workers against one server: each test's provider and
// desktop are its own, and it picks them by name.

import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { randomBytes } from 'node:crypto';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { type Page, expect, test } from '@playwright/test';

import { appUrl, axeViolations, sessionLines } from './app-helpers.ts';
import { type Desktop, desktopFor, env } from './desktop-helpers.ts';
import { type Vendor, leaseAs, providerName, removeProvider, setUpProvider, startVendor, vendorRequests } from './app-runs-helpers.ts';
import { guideShot, renameIsStale } from './embed-shots.ts';

const host = () => env('SALSA_EMBED_REACT_URL');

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

test.use({ viewport: { width: 1400, height: 1700 } });

async function terminalStatus(page: Page): Promise<{ status: string; session: string | null }> {
  return page.getByTestId('host-terminal').evaluate((e) => (e as any).status);
}

async function startRun(page: Page, target: string, name: string, task: string): Promise<string> {
  await page.getByTestId('host-agent-target').selectOption(target);
  await page.getByTestId('host-agent-provider').selectOption(name);
  await page.getByTestId('host-agent-task').fill(task);
  await page.getByTestId('host-agent-start').click();
  const state = page.getByTestId('host-agent-state');
  await expect(state).toHaveText(/^ru-[0-9a-f]{24} (starting|running)/, { timeout: 15_000 });
  return ((await state.textContent()) ?? '').split(' ')[0]!;
}

test('a React host lists its targets, opens one, and plays the recording of what was typed in it @embed', async ({ page }) => {
  test.setTimeout(90_000);
  const desk = await desktopFor(env('SALSA_E2E_STATE'));
  desktops.push(desk);
  await page.goto(host());
  await expect(page.getByRole('heading', { level: 1 })).toHaveText('Salsa, embedded: the React example');
  const targets = page.getByTestId('host-targets');
  await expect(targets.getByRole('listitem').filter({ hasText: 'dev-ssh' })).toContainText('ssh');
  await expect(targets.getByRole('listitem').filter({ hasText: desk.target })).toContainText('vnc');
  await expect(targets.getByRole('listitem').filter({ hasText: 'lab-ssh' })).toHaveCount(0);

  await page.getByTestId('host-open-dev-ssh').click();
  await expect.poll(() => terminalStatus(page).then((s) => s.status), { timeout: 15_000 }).toBe('open');
  await expect(page.getByTestId('host-terminal-status')).toHaveText('open');
  await expect(page.getByTestId('host-terminal-target')).toHaveText('dev-ssh');
  const session = (await terminalStatus(page)).session!;
  const word = `react-${randomBytes(4).toString('hex')}`;
  // In /tmp, not the run's own temporary directory: the command is in the guide's picture, and a
  // longer directory (a check run's) wraps it onto more lines.
  const file = `/tmp/salsa-${word}`;
  files.push(file);
  await page.getByTestId('host-terminal').click();
  await page.keyboard.type(`printf '%s-%s\\n' ${word} played | tee ${file}`);
  await page.keyboard.press('Enter');
  await expect.poll(() => (existsSync(file) ? readFileSync(file, 'utf8').trim() : null), { timeout: 10_000 }).toBe(`${word}-played`);
  // The output is on the server's screen, so the recording holds it before the session ends.
  await expect.poll(() => sessionLines(page, session), { timeout: 10_000 }).toContain(`${word}-played`);
  // Its first two lines hold the random word, and its third the cursor, which blinks.
  await guideShot(page.getByTestId('host-terminal'), 'embedding-react-terminal.png', {
    volatile: [{ top: page.getByTestId('host-terminal'), height: 48 }],
  });
  await page.getByTestId('host-terminal-close').click();

  const play = page.getByTestId(`host-play-${session}`);
  await expect(async () => {
    await page.getByTestId('host-recordings-refresh').click();
    await expect(play).toBeVisible({ timeout: 1_000 });
  }).toPass({ timeout: 15_000 });
  await play.click();
  await expect(page.getByTestId('host-player-status')).toHaveText(/^(playing|ended) /, { timeout: 15_000 });
  await expect
    .poll(() => page.getByTestId('host-player').evaluate((e) => ((e as any).screenText() ?? []).join('\n')), { timeout: 30_000 })
    .toContain(`${word}-played`);

  await page.getByTestId(`host-open-${desk.target}`).click();
  await expect.poll(() => page.getByTestId('host-desktop').evaluate((e) => (e as any).status.status), { timeout: 15_000 }).toBe('open');
  await expect(page.getByTestId('host-desktop-target')).toHaveText(desk.target);
});

test('a React host directs an agent: a held act confirmed in place, its end, then a stop @embed', async ({ page }) => {
  test.setTimeout(150_000);
  const vendor = await startVendor();
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);
  await setUpProvider(page, name, vendor);
  const desk = await desktopFor(env('SALSA_E2E_STATE'), [], ['--tag', 'prod']);
  desktops.push(desk);
  const start = page.getByTestId('host-agent-start');
  const steps = page.getByTestId('host-agent-steps');

  await page.goto(host());
  await expect(page.getByTestId('host-agent-held')).toHaveCount(0);
  await startRun(page, desk.target, name, 'Type salsa in the window');
  await expect(start).toBeDisabled();
  await expect(steps.getByRole('listitem').filter({ hasText: 'started' })).toContainText('Type salsa in the window');
  await expect(page.getByTestId('host-agent-state')).toHaveText(/ waiting$/, { timeout: 30_000 });
  await expect(page.getByTestId('host-agent-held-text')).toContainText(desk.target);
  // The random names, from where each begins to the end of its row: the target's and the
  // provider's (their labels before them are compared), the run's (Start and Stop before it are),
  // the held act's (Confirm and Decline after it move with its width, and are compared where they
  // moved), and the steps' that name the target.
  const agentShot = {
    volatile: [
      ...['host-agent-target', 'host-agent-provider', 'host-agent-state', 'host-agent-held-text'].map((id) => ({ after: page.getByTestId(id) })),
      { after: steps.getByRole('listitem').filter({ hasText: desk.target }).locator('span:nth-child(2)') },
    ],
    moving: [page.getByTestId('host-agent-confirm'), page.getByTestId('host-agent-decline')],
  };
  // The held act's random name is as wide as its letters, a fraction of a pixel included, and
  // the buttons after it would be drawn that fraction along: their edges' shades would differ
  // from run to run, and match nowhere in the committed picture. Its box is made a whole number
  // of pixels wide, so the buttons stand on whole pixels wherever the name puts them. And it is
  // made as tall as its row, its words still in the row's middle: the buttons are taller than a
  // line of words, and the part not compared after the name is as tall as the name's box, so
  // their top and bottom edges would be compared where the committed picture's name put them.
  await page.getByTestId('host-agent-held-text').evaluate((e) => {
    const el = e as HTMLElement;
    const width = Math.ceil(el.getBoundingClientRect().width);
    el.style.display = 'inline-flex';
    el.style.alignItems = 'center';
    el.style.alignSelf = 'stretch';
    el.style.width = `${width}px`;
  });
  const agent = page.getByTestId('host-agent-held').locator('..');
  await guideShot(agent, 'embedding-react-agent.png', agentShot);
  // A renamed button is stale, where it stands and where a random name moves it (whole
  // rows masked let it pass).
  await renameIsStale(agent, page.getByTestId('host-agent-confirm'), 'Approve', agentShot);
  await renameIsStale(agent, page.getByTestId('host-agent-decline'), 'Refuse', agentShot);
  await renameIsStale(agent, page.getByTestId('host-agent-stop'), 'Halt', agentShot);
  await renameIsStale(agent, page.getByTestId('host-agent-start'), 'Go', agentShot);
  await page.getByTestId('host-agent-confirm').click();
  await expect(page.getByTestId('host-agent-held')).toHaveCount(0);
  await expect(steps.getByRole('listitem').filter({ hasText: /^decided/ })).toHaveCount(1, { timeout: 30_000 });
  await expect(page.getByTestId('host-agent-state')).toHaveText(/ done$/, { timeout: 30_000 });
  await expect(steps.getByRole('listitem').last()).toContainText('ended');
  await expect(start).toBeEnabled();
  expect(vendorRequests(vendor).every((r) => r.key_ok)).toBe(true);
});

test('a React host stops the agent it directs while the model thinks @embed', async ({ page }) => {
  test.setTimeout(90_000);
  const vendor = await startVendor(undefined, ['0:/nonexistent/never']);
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);
  await setUpProvider(page, name, vendor);
  const desk = await desktopFor(env('SALSA_E2E_STATE'));
  desktops.push(desk);

  await page.goto(host());
  const id = await startRun(page, desk.target, name, 'Type salsa in the window');
  await expect.poll(() => vendorRequests(vendor).length, { timeout: 30_000 }).toBe(1);
  // One run at a time: a second submit starts nothing.
  await page.getByTestId('host-agent-form').evaluate((f) => (f as HTMLFormElement).requestSubmit());
  await expect.poll(() => vendorRequests(vendor).length, { timeout: 3_000 }).toBe(1);
  await page.getByTestId('host-agent-stop').click();
  await expect(page.getByTestId('host-agent-state')).toHaveText(`${id} stopped`, { timeout: 10_000 });
  await expect(page.getByTestId('host-agent-steps').getByRole('listitem').last()).toContainText('Stopped by you');
  await expect(page.getByTestId('host-agent-start')).toBeEnabled();
  await expect(page.getByTestId('host-events')).not.toContainText('refused');
});

test('a React host watches the desktop of the run it directs beside its steps, and hears who acts on it @embed', async ({ page }) => {
  test.setTimeout(120_000);
  // The model thinks until the test has watched: the run's desktop is open all the while.
  const held = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-react-watch-'));
  files.push(held);
  const hold = path.join(held, 'go');
  const vendor = await startVendor(undefined, [`0:${hold}`]);
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);
  await setUpProvider(page, name, vendor);
  const desk = await desktopFor(env('SALSA_E2E_STATE'));
  desktops.push(desk);
  const lease = page.getByTestId('host-agent-lease');
  const watch = page.getByTestId('host-agent-watch');

  await page.goto(host());
  await expect(page.getByTestId('host-agent-watching')).toBeHidden();
  await startRun(page, desk.target, name, 'Type salsa in the window');
  // Its session's step comes, and the page joins the run's desktop with a view ticket: a viewer.
  await expect(page.getByTestId('host-agent-steps').getByRole('listitem').filter({ hasText: /^session/ })).toHaveCount(1, { timeout: 30_000 });
  await expect(page.getByTestId('host-agent-watching')).toBeVisible();
  await expect.poll(() => watch.evaluate((e) => (e as any).status.status), { timeout: 15_000 }).toBe('open');
  const status = await watch.evaluate((e) => (e as any).status);
  expect(status.role).toBe('viewer');
  expect(status.session).toMatch(/^sh-[0-9a-f]{24}$/);
  await expect(page.getByTestId('host-agent-watch-status')).toHaveText('open viewer');
  // The lease event reaches the page: the agent acts.
  await expect(lease).toHaveText('The agent acts.', { timeout: 15_000 });

  // A person pauses the agent in Salsa's own page, then hands it back: the page hears each.
  const salsa = await page.context().newPage();
  await salsa.goto(appUrl());
  expect(await leaseAs(salsa, status.session as string, 'pause')).toBe(200);
  await expect(lease).toHaveText('Paused: no one acts.', { timeout: 10_000 });
  expect(await leaseAs(salsa, status.session as string, 'hand_back')).toBe(200);
  await expect(lease).toHaveText('The agent acts.', { timeout: 10_000 });
  await salsa.close();

  // The model answers, and the run ends: its session closes, and the watch with it.
  writeFileSync(hold, '');
  await expect(page.getByTestId('host-agent-state')).toHaveText(/ (done|failed)$/, { timeout: 60_000 });
  await expect.poll(() => watch.evaluate((e) => (e as any).status.status), { timeout: 15_000 }).toBe('closed');
  // A closed watch says nothing of who acts.
  await expect(lease).toHaveText('');
});

test.describe('axe', () => {
  // axe's script is added to the page (the backend's CSP refuses it).
  test.use({ bypassCSP: true });

  test('the React example passes axe with a target open @embed', async ({ page }) => {
    test.setTimeout(60_000);
    const desk = await desktopFor(env('SALSA_E2E_STATE'));
    desktops.push(desk);
    await page.goto(host());
    await page.getByTestId('host-open-dev-ssh').click();
    await expect.poll(() => terminalStatus(page).then((s) => s.status), { timeout: 15_000 }).toBe('open');
    expect(await axeViolations(page)).toEqual([]);
    // And a desktop beside it.
    await page.getByTestId(`host-open-${desk.target}`).click();
    await expect.poll(() => page.getByTestId('host-desktop').evaluate((e) => (e as any).status.status), { timeout: 15_000 }).toBe('open');
    expect(await axeViolations(page)).toEqual([]);
  });
});

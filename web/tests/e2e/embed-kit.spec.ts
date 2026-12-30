// The embed kit: the plain example (web/examples/plain),
// on another origin than Salsa's, does what the embedder's guide (docs/guides/embedding.md) says a
// host does, through its backend and the API alone: it lists the targets its backend offers, opens
// one, plays the recording of what was typed in it, and directs an agent (its steps, a
// confirmation decided in place, and a stop). Global setup serves the example with the main
// server's dev principal, whose DPoP calls are an embedder's backend's.
//
// The suite runs three times over on several workers against one server: each test's provider and
// desktop are its own, and it picks them by name.

import { type ChildProcess, spawn } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { randomBytes } from 'node:crypto';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { createInterface } from 'node:readline';
import { fileURLToPath } from 'node:url';
import { type Page, expect, test } from '@playwright/test';

import { appUrl, axeViolations, sessionLines } from './app-helpers.ts';
import { type Desktop, type SshTarget, desktopFor, env, keyEvents, sshTargetFor, startXev } from './desktop-helpers.ts';
import { salsaUrl } from './helpers.ts';
import { type Vendor, leaseAs, providerName, removeProvider, setUpProvider, startVendor, vendorRequests } from './app-runs-helpers.ts';

const host = () => env('SALSA_EMBED_HOST_URL');

let desktops: Desktop[] = [];
let vendors: Vendor[] = [];
let providers: string[] = [];
const files: string[] = [];
let backends: ChildProcess[] = [];
let sshTargets: SshTarget[] = [];
let children: ChildProcess[] = [];
test.afterEach(async ({ page }) => {
  for (const t of sshTargets) t.done();
  sshTargets = [];
  for (const b of backends) b.kill('SIGKILL');
  backends = [];
  for (const c of children) c.kill();
  children = [];
  await Promise.all(desktops.map((d) => d.done()));
  for (const v of vendors) v.stop();
  for (const p of providers) await removeProvider(page, p);
  for (const f of files.splice(0)) rmSync(f, { force: true, recursive: true });
  desktops = [];
  vendors = [];
  providers = [];
});

// A window that holds the example's sections one above the other.
test.use({ viewport: { width: 1400, height: 1700 } });

async function terminalStatus(page: Page): Promise<{ status: string; session: string | null }> {
  return page.getByTestId('host-terminal').evaluate((e) => (e as any).status);
}

/** The run's state as the page shows it: `ID STATE`. */
async function runState(page: Page): Promise<string> {
  return (await page.getByTestId('host-agent-state').textContent()) ?? '';
}

/** Starts `task` on `target` with provider `name` from the page's agent form. */
async function startRun(page: Page, target: string, name: string, task: string): Promise<void> {
  await page.getByTestId('host-agent-target').selectOption(target);
  await page.getByTestId('host-agent-provider').selectOption(name);
  await page.getByTestId('host-agent-task').fill(task);
  await page.getByTestId('host-agent-start').click();
  await expect(page.getByTestId('host-agent-state')).toHaveText(/^ru-[0-9a-f]{24} (starting|running)/, { timeout: 15_000 });
}

test("the guide's smallest page shows a terminal, and offers no other target @embed", async ({ page }) => {
  await page.goto(env('SALSA_EMBED_MINIMAL_URL'));
  const terminal = page.locator('salsa-terminal');
  await expect.poll(() => terminal.evaluate((e) => (e as any).status.status)).toBe('open');
  await terminal.evaluate((e) => {
    (e as any).close();
    (e as any).target = 'lab-ssh';
    (e as any).connect();
  });
  await expect(page.getByRole('status')).toHaveText('The ticket source refused this target');
});

test('a host lists its targets, opens one, and plays the recording of what was typed in it @embed', async ({ page }) => {
  test.setTimeout(90_000);
  const desk = await desktopFor(env('SALSA_E2E_STATE'));
  desktops.push(desk);
  await page.goto(host());
  // The targets the backend offers: dev-ssh and this test's desktop, each with its kind.
  const targets = page.getByTestId('host-targets');
  await expect(targets.getByRole('listitem').filter({ hasText: 'dev-ssh' })).toContainText('ssh');
  await expect(targets.getByRole('listitem').filter({ hasText: desk.target })).toContainText('vnc');
  // One the backend doesn't offer isn't listed (the server's other test targets).
  await expect(targets.getByRole('listitem').filter({ hasText: 'lab-ssh' })).toHaveCount(0);

  // Open opens an ssh target in the terminal.
  await page.getByTestId('host-open-dev-ssh').click();
  await expect.poll(() => terminalStatus(page).then((s) => s.status), { timeout: 15_000 }).toBe('open');
  await expect(page.getByTestId('host-terminal-target')).toHaveText('dev-ssh');
  // The guide's `connect(); focus()` gives the terminal the keyboard, though focus() comes before
  // the terminal is made: the element, and in its shadow root the terminal, have it.
  await expect
    .poll(() => page.getByTestId('host-terminal').evaluate((e) => document.activeElement === e && e.shadowRoot?.activeElement?.closest('.session') != null), { timeout: 10_000 })
    .toBe(true);
  const session = (await terminalStatus(page)).session!;
  const word = `kit-${randomBytes(4).toString('hex')}`;
  const file = path.join(tmpdir(), `salsa-${word}`);
  files.push(file);
  // Typed into the element; the command's output reaches a file the test reads.
  await page.getByTestId('host-terminal').click();
  await page.keyboard.type(`printf '%s-%s\\n' ${word} played | tee ${file}`);
  await page.keyboard.press('Enter');
  await expect.poll(() => (existsSync(file) ? readFileSync(file, 'utf8').trim() : null), { timeout: 10_000 }).toBe(`${word}-played`);
  // The output is on the server's screen, so the recording holds it before the session ends.
  await expect.poll(() => sessionLines(page, session), { timeout: 10_000 }).toContain(`${word}-played`);
  await page.getByTestId('host-terminal-close').click();

  // Its recording is listed (once the session's end is written), and plays in <salsa-player>,
  // read from Salsa itself with a playback grant the backend asked for: none of its bytes come
  // through the backend.
  const requests: string[] = [];
  page.on('request', (r) => requests.push(`${r.method()} ${r.url()}`));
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
  const hostOrigin = new URL(host()).origin;
  expect(requests).toContain(`POST ${hostOrigin}/api/playback`);
  const fromSalsa = requests.filter((r) => new RegExp(`^GET https://[^/]+/api/v1/recordings/${session}/(cast|records)`).test(r));
  expect(fromSalsa.length, requests.join('\n')).toBeGreaterThan(0);
  expect(requests.filter((r) => r.includes(`${hostOrigin}/api/recordings/${session}`)), requests.join('\n')).toEqual([]);

  // Open opens a vnc target in the desktop.
  await page.getByTestId(`host-open-${desk.target}`).click();
  await expect.poll(() => page.getByTestId('host-desktop').evaluate((e) => (e as any).status.status), { timeout: 15_000 }).toBe('open');
  await expect(page.getByTestId('host-desktop-target')).toHaveText(desk.target);
});

test('a host directs an agent: its steps as they come, a held act confirmed in place, and its end @embed', async ({ page }) => {
  test.setTimeout(120_000);
  const vendor = await startVendor();
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);
  await setUpProvider(page, name, vendor);
  const desk = await desktopFor(env('SALSA_E2E_STATE'), [], ['--tag', 'prod']);
  desktops.push(desk);

  await page.goto(host());
  await expect(page.getByTestId('host-agent-held')).toBeHidden();
  await startRun(page, desk.target, name, 'Type salsa in the window');
  const steps = page.getByTestId('host-agent-steps');
  await expect(steps.getByRole('listitem').filter({ hasText: 'started' })).toContainText('Type salsa in the window');
  // The prod desktop holds the act: the run waits, and the page decides it.
  await expect(page.getByTestId('host-agent-state')).toHaveText(/ waiting$/, { timeout: 30_000 });
  await expect(page.getByTestId('host-agent-held')).toBeVisible();
  await expect(page.getByTestId('host-agent-held-text')).toContainText(desk.target);
  await page.getByTestId('host-agent-confirm').click();
  await expect(steps.getByRole('listitem').filter({ hasText: /^decided/ })).toHaveCount(1, { timeout: 30_000 });
  await expect(page.getByTestId('host-agent-state')).toHaveText(/ done$/, { timeout: 30_000 });
  await expect(steps.getByRole('listitem').last()).toContainText('ended');
  await expect(page.getByTestId('host-agent-held')).toBeHidden();
  expect(vendorRequests(vendor).every((r) => r.key_ok)).toBe(true);
});

test('a host stops the agent it directs while the model thinks @embed', async ({ page }) => {
  test.setTimeout(90_000);
  // The vendor's first answer never comes.
  const vendor = await startVendor(undefined, ['0:/nonexistent/never']);
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);
  await setUpProvider(page, name, vendor);
  const desk = await desktopFor(env('SALSA_E2E_STATE'));
  desktops.push(desk);

  await page.goto(host());
  await startRun(page, desk.target, name, 'Type salsa in the window');
  await expect.poll(() => vendorRequests(vendor).length, { timeout: 30_000 }).toBe(1);
  await page.getByTestId('host-agent-stop').click();
  await expect(page.getByTestId('host-agent-state')).toHaveText(/ stopped$/, { timeout: 10_000 });
  await expect(page.getByTestId('host-agent-steps').getByRole('listitem').last()).toContainText('Stopped by you');
  expect(await runState(page)).toMatch(/^ru-/);
});

test("a host watches the desktop of the run it directs beside its steps, and hears who acts on it @embed", async ({ page }) => {
  test.setTimeout(120_000);
  // The model thinks until the test has watched: the run's desktop is open all the while.
  const held = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-watch-'));
  files.push(held);
  const hold = path.join(held, 'go');
  const vendor = await startVendor(undefined, [`0:${hold}`]);
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);
  await setUpProvider(page, name, vendor);
  const desk = await desktopFor(env('SALSA_E2E_STATE'));
  desktops.push(desk);

  await page.goto(host());
  await expect(page.getByTestId('host-agent-watching')).toBeHidden();
  await startRun(page, desk.target, name, 'Type salsa in the window');
  // Its session's step comes, and the page joins the run's desktop with a view ticket: a viewer,
  // drawing the desktop.
  await expect(page.getByTestId('host-agent-steps').getByRole('listitem').filter({ hasText: /^session/ })).toHaveCount(1, { timeout: 30_000 });
  await expect(page.getByTestId('host-agent-watching')).toBeVisible();
  const watch = page.getByTestId('host-agent-watch');
  await expect.poll(() => watch.evaluate((e) => (e as any).status.status), { timeout: 15_000 }).toBe('open');
  const status = await watch.evaluate((e) => (e as any).status);
  expect(status.role).toBe('viewer');
  expect(status.session).toMatch(/^sh-[0-9a-f]{24}$/);
  await expect(page.getByTestId('host-agent-watch-status')).toHaveText('open viewer');
  await expect(page.getByTestId('host-events').getByRole('listitem').filter({ hasText: /^salsa-desktop salsa-ready / })).toHaveCount(1, {
    timeout: 15_000,
  });
  // The lease event reaches the page: the agent acts.
  await expect(page.getByTestId('host-agent-lease')).toHaveText('The agent acts.', { timeout: 15_000 });
  await expect.poll(() => watch.evaluate((e) => (e as any).lease?.state)).toBe('agent');

  // A person pauses the agent in Salsa's own page, then hands it back: the page hears each.
  const salsa = await page.context().newPage();
  await salsa.goto(appUrl());
  expect(await leaseAs(salsa, status.session as string, 'pause')).toBe(200);
  await expect(page.getByTestId('host-agent-lease')).toHaveText('Paused: no one acts.', { timeout: 10_000 });
  expect(await leaseAs(salsa, status.session as string, 'hand_back')).toBe(200);
  await expect(page.getByTestId('host-agent-lease')).toHaveText('The agent acts.', { timeout: 10_000 });
  await salsa.close();
  const leases = page.getByTestId('host-events').getByRole('listitem').filter({ hasText: /^salsa-desktop salsa-lease / });
  await expect(leases).toHaveText([/"state":"agent"/, /"state":"paused"/, /"state":"agent"/]);

  // The model answers, and the run ends: its session closes, and the watch with it.
  writeFileSync(hold, '');
  await expect(page.getByTestId('host-agent-state')).toHaveText(/ (done|failed)$/, { timeout: 60_000 });
  await expect.poll(() => watch.evaluate((e) => (e as any).status.status), { timeout: 15_000 }).toBe('closed');
  // A closed watch says nothing of who acts.
  await expect(page.getByTestId('host-agent-lease')).toHaveText('');
});

test('a host directs one run at a time, and follows it again after a reload @embed', async ({ page }) => {
  test.setTimeout(120_000);
  // Neither run's first answer comes: each goes on until it is stopped.
  const vendor = await startVendor(undefined, ['0:/nonexistent/never', '1:/nonexistent/never']);
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);
  await setUpProvider(page, name, vendor);
  const desk = await desktopFor(env('SALSA_E2E_STATE'));
  desktops.push(desk);
  const start = page.getByTestId('host-agent-start');
  const steps = page.getByTestId('host-agent-steps');

  await page.goto(host());
  await startRun(page, desk.target, name, 'The first task');
  const first = (await runState(page)).split(' ')[0];
  await expect.poll(() => vendorRequests(vendor).length, { timeout: 30_000 }).toBe(1);
  // While it goes, Start is off: a second run can't mix its events with the first's.
  await expect(start).toBeDisabled();
  await page.getByTestId('host-agent-form').evaluate((f) => (f as HTMLFormElement).requestSubmit());
  await expect.poll(() => vendorRequests(vendor).length, { timeout: 3_000 }).toBe(1);

  // A reload follows the same run again, from its first event, and Stop still stops it.
  await page.reload();
  await expect(page.getByTestId('host-agent-state')).toHaveText(new RegExp(`^${first} (starting|running)$`), { timeout: 15_000 });
  await expect(steps.getByRole('listitem').filter({ hasText: 'started' })).toContainText('The first task');
  await expect(start).toBeDisabled();
  await page.getByTestId('host-agent-stop').click();
  await expect(page.getByTestId('host-agent-state')).toHaveText(`${first} stopped`, { timeout: 10_000 });
  await expect(steps.getByRole('listitem').last()).toContainText('Stopped by you');
  await expect(start).toBeEnabled();

  // The next run is the page's alone: its own steps, and Stop stops it.
  await startRun(page, desk.target, name, 'The second task');
  const second = (await runState(page)).split(' ')[0];
  expect(second).not.toBe(first);
  await expect.poll(() => vendorRequests(vendor).length, { timeout: 30_000 }).toBe(2);
  await expect(steps).not.toContainText('The first task');
  await expect(steps).not.toContainText('Stopped by you');
  await page.getByTestId('host-agent-stop').click();
  await expect(page.getByTestId('host-agent-state')).toHaveText(`${second} stopped`, { timeout: 10_000 });
  await expect(steps.getByRole('listitem').filter({ hasText: 'Stopped by you' })).toHaveCount(1);
});

/** Whether 127.0.0.1:`port` is free to bind. */
function free(port: number): Promise<boolean> {
  return new Promise((resolve) => {
    const server = createServer();
    server.once('error', () => resolve(false));
    server.listen(port, '127.0.0.1', () => server.close(() => resolve(true)));
  });
}

/** A free port below the kernel's ephemeral range, so that no connection's source port takes it
 * while the backend is down between its two runs (as global-setup.ts picks the shared one's). */
async function backendPort(): Promise<number> {
  let low = 0;
  try {
    low = Number(readFileSync('/proc/sys/net/ipv4/ip_local_port_range', 'utf8').trim().split(/\s+/)[0]);
  } catch {
    // Not Linux: no range to read, and any free port.
  }
  if (!(low > 21_000)) low = 60_000;
  for (let i = 0; i < 100; i++) {
    const port = 20_000 + Math.floor(Math.random() * (low - 20_000));
    if (await free(port)) return port;
  }
  throw new Error('no free port below the ephemeral range');
}

/** The plain example's backend of this test's own on `port`, as the shared one is
 * (global-setup.ts), once it prints its first line. */
async function startBackend(port: number, targets = ['vnc-*']): Promise<ChildProcess> {
  const serve = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../../examples/plain/serve.py');
  const child = spawn(
    'python3',
    ['-I', serve, '--agent-file', path.join(env('SALSA_E2E_STATE'), 'dev-agent.json'), '--port', String(port), ...targets.flatMap((t) => ['--target', t])],
    { stdio: ['ignore', 'pipe', 'inherit'] },
  );
  backends.push(child);
  const line = await new Promise<string>((resolve, reject) => {
    child.once('exit', (code) => reject(new Error(`the plain example exited (${code})`)));
    createInterface({ input: child.stdout! }).once('line', resolve);
  });
  child.removeAllListeners('exit');
  expect(line).toBe(`plain: http://localhost:${port}/`);
  return child;
}

test('a host goes on following its run while its backend restarts, and says why it is not @embed', async ({ page }) => {
  test.setTimeout(120_000);
  const vendor = await startVendor(undefined, ['0:/nonexistent/never']);
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);
  await setUpProvider(page, name, vendor);
  const desk = await desktopFor(env('SALSA_E2E_STATE'));
  desktops.push(desk);
  const port = await backendPort();
  let backend = await startBackend(port);
  const start = page.getByTestId('host-agent-start');
  const trouble = page.getByTestId('host-agent-trouble');
  const steps = page.getByTestId('host-agent-steps');

  await page.goto(`http://localhost:${port}/`);
  await startRun(page, desk.target, name, 'A task that outlives its backend');
  const first = (await runState(page)).split(' ')[0];
  await expect.poll(() => vendorRequests(vendor).length, { timeout: 30_000 }).toBe(1);
  await expect(trouble).toBeHidden();

  // A poll answered 429 (the principal's rate limit) is tried again, and the page says why.
  await page.route('**/api/runs/*/events*', (route) =>
    route.fulfill({ status: 429, contentType: 'application/json', body: JSON.stringify({ error: { code: 'rate_limited', message: 'too many calls', retryable: true } }) }),
    { times: 1 },
  );
  await expect(trouble).toHaveText(`Not following ${first}: too many calls (rate_limited). Trying again in 1 s.`, { timeout: 20_000 });
  await expect(start).toBeDisabled();
  await expect(trouble).toBeHidden({ timeout: 20_000 });

  // The backend goes away in the middle of a poll: the page says so, keeps Start off and the run.
  backend.kill('SIGTERM');
  await new Promise((resolve) => backend.once('exit', resolve));
  await expect(trouble).toContainText(`Not following ${first}: the page's backend doesn't answer (unreachable).`, { timeout: 20_000 });
  await expect(start).toBeDisabled();
  await expect(page.getByTestId('host-agent-state')).toHaveText(new RegExp(`^${first} (starting|running)$`));

  // Restarted, it knows nothing of the run, and still reaches it: the follow goes on, and Stop stops it.
  backend = await startBackend(port);
  await expect(trouble).toBeHidden({ timeout: 20_000 });
  await expect(start).toBeDisabled();
  await page.getByTestId('host-agent-stop').click();
  await expect(page.getByTestId('host-agent-state')).toHaveText(`${first} stopped`, { timeout: 10_000 });
  await expect(steps.getByRole('listitem').last()).toContainText('Stopped by you');
  await expect(steps.getByRole('listitem').filter({ hasText: /^started/ })).toHaveCount(1);
  await expect(start).toBeEnabled();
  await expect(page.getByTestId('host-events')).not.toContainText('stop-refused');
});

test('a host whose follow ends by a refusal takes down its trouble line and its held act @embed', async ({ page }) => {
  test.setTimeout(120_000);
  const vendor = await startVendor();
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);
  await setUpProvider(page, name, vendor);
  const desk = await desktopFor(env('SALSA_E2E_STATE'), [], ['--tag', 'prod']);
  desktops.push(desk);
  const port = await backendPort();
  let backend = await startBackend(port);
  const trouble = page.getByTestId('host-agent-trouble');
  const held = page.getByTestId('host-agent-held');

  await page.goto(`http://localhost:${port}/`);
  await startRun(page, desk.target, name, 'Type salsa in the window');
  const id = (await runState(page)).split(' ')[0];
  // The prod desktop holds the act: the page offers Confirm and Decline.
  await expect(page.getByTestId('host-agent-state')).toHaveText(`${id} waiting`, { timeout: 30_000 });
  await expect(held).toBeVisible();

  // The backend goes away: the page is trying again, and the act still waits on a decision.
  backend.kill('SIGTERM');
  await new Promise((resolve) => backend.once('exit', resolve));
  await expect(trouble).toContainText(`Not following ${id}:`, { timeout: 20_000 });
  await expect(held).toBeVisible();

  // Back without the run's target, it refuses the run: the follow ends for good, and the page
  // shows neither a retry that won't come nor a decision it can't make.
  backend = await startBackend(port, ['dev-ssh']);
  await expect(page.getByTestId('host-agent-state')).toHaveText(/^refused not_found: /, { timeout: 30_000 });
  await expect(page.getByTestId('host-agent-start')).toBeEnabled();
  await expect(trouble).toBeHidden();
  await expect(held).toBeHidden();

  // The run still waits in Salsa: a backend that offers its target stops it.
  backend.kill('SIGTERM');
  await new Promise((resolve) => backend.once('exit', resolve));
  backend = await startBackend(port);
  const origin = `http://localhost:${port}`;
  const stopped = await page.request.post(`${origin}/api/runs/${id}/stop`, { headers: { origin }, data: {} });
  expect(stopped.status()).toBe(200);
});

test('a host shows what refused its run, in words @embed', async ({ page }) => {
  await page.goto(host());
  // A provider the principal has none of: Salsa's refusal, its code and its message.
  await page.getByTestId('host-agent-provider').evaluate((s) => {
    (s as HTMLSelectElement).replaceChildren(Object.assign(document.createElement('option'), { value: 'no-such-provider', textContent: 'none' }));
  });
  await page.getByTestId('host-agent-task').fill('Type salsa');
  await page.getByTestId('host-agent-start').click();
  await expect(page.getByTestId('host-agent-state')).toHaveText(/^refused [a-z_]+: \S.*/, { timeout: 15_000 });
  await expect(page.getByTestId('host-agent-start')).toBeEnabled();
});

test("a host's backend refuses a target it doesn't offer, and requests from another page @embed", async ({ page }) => {
  await page.goto(host());
  // The page's own request for a target its backend doesn't offer.
  const refused = await page.evaluate(async () => {
    const r = await fetch('/api/runs', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ task: 't', target: 'lab-ssh' }) });
    return { status: r.status, body: await r.json() };
  });
  expect(refused.status).toBe(403);
  expect(refused.body.error.code).toBe('forbidden');
  // Another origin's request.
  const foreign = await page.request.get(`${host()}api/targets`, { headers: { origin: 'https://evil.example' } });
  expect(foreign.status()).toBe(403);
  const run = await page.request.get(`${host()}api/runs/ru-000000000000000000000000/events`, { headers: { 'sec-fetch-site': 'same-origin' } });
  expect(run.status()).toBe(404);
  // A body over 64 KiB, named for what it is.
  const origin = new URL(host()).origin;
  const long = await page.request.post(`${host()}api/runs`, { headers: { origin }, data: { task: 'x'.repeat(70_000), target: 'dev-ssh' } });
  expect(long.status()).toBe(413);
  expect((await long.json()).error.code).toBe('too_large');
});

/** The page's transfers' rows, as their text says them: `DIRECTION PATH STATE[ DONE/TOTAL][ CODE: WHY]`. */
function transferRows(page: Page) {
  return page.getByTestId('host-transfers').getByTestId('host-transfer-text');
}

test("a host uploads and downloads a file in its terminal through the element, and a target with transfers off refuses both @embed", async ({ page }) => {
  test.setTimeout(90_000);
  const state = env('SALSA_E2E_STATE');
  // Named `embed-…`, which the shared example's backend offers.
  const on = sshTargetFor(state, [], 'embed-files');
  const off = sshTargetFor(state, ['--files', 'off'], 'embed-files-off');
  sshTargets.push(on, off);
  // A folder of the test's own, which the sshd's account (this machine's user) reaches.
  const dir = realpathSync(mkdtempSync(path.join(tmpdir(), 'salsa-kit-files-')));
  files.push(dir);
  const requests: string[] = [];
  page.on('request', (r) => requests.push(`${r.method()} ${r.url()}`));
  await page.goto(host());
  await page.getByTestId(`host-open-${on.target}`).click();
  await expect.poll(() => terminalStatus(page).then((s) => s.status), { timeout: 15_000 }).toBe('open');
  const session = (await terminalStatus(page)).session!;

  // Upload: the chosen file, into the folder, through the element's upload().
  const hello = `hello from the host's page ${randomBytes(4).toString('hex')}\n`;
  await page.getByTestId('host-files-file').setInputFiles({ name: 'hello.txt', mimeType: 'text/plain', buffer: Buffer.from(hello) });
  await page.getByTestId('host-files-path').fill(`${dir}/`);
  await page.getByTestId('host-files-upload').click();
  const size = Buffer.byteLength(hello);
  await expect(transferRows(page).nth(0)).toHaveText(`upload ${dir}/hello.txt done ${size}/${size}`, { timeout: 15_000 });
  expect(readFileSync(path.join(dir, 'hello.txt'), 'utf8')).toBe(hello);

  // Download: the path's bytes, saved by the page.
  const report = randomBytes(700 * 1024);
  writeFileSync(path.join(dir, 'report.bin'), report);
  await page.getByTestId('host-files-path').fill(path.join(dir, 'report.bin'));
  const saving = page.waitForEvent('download');
  await page.getByTestId('host-files-download').click();
  const saved = await saving;
  expect(saved.suggestedFilename()).toBe('report.bin');
  expect(readFileSync(await saved.path())).toEqual(report);
  await expect(transferRows(page).nth(1)).toHaveText(`download ${path.join(dir, 'report.bin')} done ${report.length}/${report.length}`);

  // The bytes went to Salsa itself, with a grant the page's backend asked for: none through it.
  expect(requests).toContain(`POST ${new URL(host()).origin}/api/files`);
  const fileRoute = new RegExp(`^(POST|GET) https://[^/]+/api/v1/live-sessions/${session}/file\\?path=`);
  expect(requests.filter((r) => fileRoute.test(r)).map((r) => r.split(' ')[0]), requests.join('\n')).toEqual(['POST', 'GET']);

  // Audited as the backend's principal's, with the page's user.
  const audit = async () => {
    const got = await page.request.get(`${salsaUrl()}/api/v1/audit?action=file.transferred&subject=${session}&limit=50`, { headers: { 'Sec-Fetch-Site': 'same-origin' } });
    expect(got.ok()).toBe(true);
    const items = ((await got.json()) as { items: { detail: Record<string, unknown> }[] }).items;
    return items.map((i) => [i.detail['direction'], i.detail['outcome'], i.detail['user']]).reverse();
  };
  await expect
    .poll(audit, { timeout: 15_000 })
    .toEqual([
      ['upload', 'done', 'demo@plain.example'],
      ['download', 'done', 'demo@plain.example'],
    ]);

  // A target with file transfers off refuses both, and the page shows Salsa's reason.
  await page.getByTestId(`host-open-${off.target}`).click();
  await expect.poll(() => terminalStatus(page).then((s) => s.status === 'open' && s.session !== session), { timeout: 15_000 }).toBe(true);
  await page.getByTestId('host-files-path').fill(`${dir}/`);
  await page.getByTestId('host-files-upload').click();
  await expect(transferRows(page).nth(2)).toHaveText(`upload ${dir}/hello.txt failed forbidden: file transfers on ${off.target} are off`, { timeout: 15_000 });
  await page.getByTestId('host-files-path').fill(path.join(dir, 'report.bin'));
  await page.getByTestId('host-files-download').click();
  await expect(transferRows(page).nth(3)).toHaveText(`download ${path.join(dir, 'report.bin')} failed forbidden: file transfers on ${off.target} are off`, { timeout: 15_000 });
});

test.describe('axe', () => {
  // axe's script is added to the page, which the example's CSP refuses.
  test.use({ bypassCSP: true });

  test('the plain example passes axe with a target open @embed', async ({ page }) => {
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
    // And a page open for a while, whose events are more than the events list's height: it scrolls
    // (each Open of the terminal again adds its events, up to its `salsa-ready`).
    const events = page.getByTestId('host-events');
    const scrolls = () => events.evaluate((e) => e.scrollHeight > e.clientHeight);
    for (let i = 0; i < 10 && !(await scrolls()); i += 1) {
      const before = await events.getByRole('listitem').count();
      await page.getByTestId('host-open-dev-ssh').click();
      await expect.poll(() => events.getByRole('listitem').count()).toBeGreaterThan(before);
      await expect(events.getByRole('listitem').last()).toContainText('salsa-terminal salsa-ready', { timeout: 15_000 });
    }
    expect(await scrolls()).toBe(true);
    expect(await axeViolations(page)).toEqual([]);
  });
});

// Each of the example's pages, with how it shows a run's session and who acts on it.
const TAKE_OVERS = [
  { page: 'the plain page', path: '/', desktop: 'host-agent-watch', takeOver: 'host-agent-take-over', handBack: 'host-agent-hand-back', start: startRun },
  { page: "the page of Salsa's elements", path: '/elements', desktop: 'els-desktop', takeOver: 'salsa-agent-take-over', handBack: 'salsa-agent-hand-back', start: startElementsRun },
];

/** As `startRun`, from the elements page's <salsa-agent>. */
async function startElementsRun(page: Page, target: string, name: string, task: string): Promise<void> {
  await page.getByTestId('els-agent-target').selectOption(target);
  await page.getByTestId('salsa-agent-provider').selectOption(name);
  await page.getByTestId('salsa-agent-task').fill(task);
  await page.getByTestId('salsa-agent-start').click();
}

for (const how of TAKE_OVERS) {
  test(`a host's user takes the desktop over from ${how.page}, types on it and hands it back @embed`, async ({ page }) => {
    test.setTimeout(120_000);
    const held = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-take-'));
    files.push(held);
    const hold = path.join(held, 'go');
    const vendor = await startVendor(undefined, [`0:${hold}`]);
    vendors.push(vendor);
    const name = providerName();
    providers.push(name);
    await setUpProvider(page, name, vendor);
    const desk = await desktopFor(env('SALSA_E2E_STATE'));
    desktops.push(desk);
    const v = desk.vnc;
    const xev = startXev(v, ['-geometry', `400x300+${Math.round(v.width / 2) - 200}+${Math.round(v.height / 2) - 150}`, '-event', 'keyboard']);
    children.push(xev.child);

    await page.goto(new URL(how.path, env('SALSA_EMBED_TAKE_OVER_URL')).href);
    await how.start(page, desk.target, name, 'Type salsa in the window');
    const desktop = page.getByTestId(how.desktop);
    await page.getByTestId(how.takeOver).click({ timeout: 30_000 });
    await expect.poll(() => desktop.evaluate((e) => (e as any).status.role), { timeout: 15_000 }).toBe('controller');
    await expect.poll(() => desktop.evaluate((e) => (e as any).lease?.state)).toBe('person');
    // What the person types reaches the desktop.
    await page.keyboard.press('q');
    await expect.poll(() => keyEvents(xev.out()), { timeout: 10_000 }).toContain('press q');

    // A drop doesn't cost them the desktop: the view asks for a ticket again, and types on.
    const resumed = page.waitForResponse((r) => r.url().endsWith('/tickets') && r.request().postDataJSON().kind === 'resume');
    await desktop.evaluate((e) => (e as any).session.link.post({ type: 'drop', fresh: false }));
    expect((await resumed).status()).toBe(200);
    await expect.poll(() => desktop.evaluate((e) => [(e as any).status.status, (e as any).status.role, (e as any).lease?.state]), { timeout: 15_000 }).toEqual(['open', 'controller', 'person']);
    await desktop.evaluate((e) => (e as HTMLElement).focus());
    await page.keyboard.press('w');
    await expect.poll(() => keyEvents(xev.out()), { timeout: 10_000 }).toContain('press w');

    // Handed back, the agent acts, and its run goes on to its end.
    await page.getByTestId(how.handBack).click();
    await expect.poll(() => desktop.evaluate((e) => (e as any).lease?.state), { timeout: 10_000 }).toBe('agent');
    await expect.poll(() => desktop.evaluate((e) => (e as any).status.role)).toBe('viewer');
    writeFileSync(hold, '');
    await expect.poll(() => desktop.evaluate((e) => (e as any).status.status), { timeout: 60_000 }).toBe('closed');
  });
}

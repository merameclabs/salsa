// A computer with no inbound port becomes a target through the Salsa client,
// all from the app: an admin adds a vnc target whose address is the Salsa client, lands on its
// editor, makes an enrolment code there, and gets the client's download and the command with the
// server's URL, the code and its certificate's pin. The client downloaded from that link, run as
// the command says, enrols and connects: the editor says so without a reload, and the list's pill
// says the client is connected; it says offline when the client stops, and connected again when it
// starts, with no reload; a client target deleted or
// changed elsewhere meanwhile is shown as it is now, in its place, also past a list's first page. The target opens as any desktop. Deleting it warns that its
// sessions end, ends the open one, and the client, told it was removed, exits 3. Saving it with an
// address in place of its client (another kind, or another Connect over) does the same: the editor
// says so while the form is that way, and Save asks first, also in an editor opened before the
// computer enrolled (it reads the enrolment again at Save).
//
// The same client carries the computer's terminal: an ssh target whose
// Connect over is the Salsa client names the client target as its computer, opens as a terminal
// through that client's link, and ends when the client target is deleted.
//
// The spec has its own --dev server, whose `[client] downloads` holds the build's salsa-client
// (`target/debug/salsa-client`, which `just e2e` builds), and a vnc testenv as the computer's own
// VNC server. A stand-in for the Windows build sits beside it, so the
// editor shows the Windows command too.

import { type ChildProcess, spawn } from 'node:child_process';
import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { createInterface } from 'node:readline';

import { type Page, expect, test } from '@playwright/test';

import { appUrl, axeViolations, screenText, themed, typeLine } from './app-helpers.ts';
import { choose, field, fill, openFromHome } from './app-admin-helpers.ts';
import { type Vnc, env, startVnc, stopVnc } from './desktop-helpers.ts';
import { webRoot } from './web-root.ts';

const ARCH = process.arch === 'arm64' ? 'aarch64' : process.arch === 'x64' ? 'x86_64' : process.arch;
const DOWNLOAD = `salsa-client-linux-${ARCH}`;
const WINDOWS = 'salsa-client-windows-x86_64.exe';

let server: ChildProcess | null = null;
let client: ChildProcess | null = null;
let vnc: Vnc | null = null;
let sshd: ChildProcess | null = null;
let state = '';
let base = '';

/** SIGTERM, then SIGKILL after 5 s. */
async function stop(child: ChildProcess | null): Promise<void> {
  if (child === null || child.exitCode !== null) return;
  const exited = new Promise((r) => child.once('exit', r));
  child.kill('SIGTERM');
  await Promise.race([exited, new Promise((r) => setTimeout(r, 5_000))]);
  if (child.exitCode === null) child.kill('SIGKILL');
}

test.beforeAll(async () => {
  const bin = env('SALSA_E2E_BIN');
  const built = path.join(path.dirname(bin), 'salsa-client');
  if (!existsSync(built)) throw new Error(`${built} is missing: build it with cargo build -p salsa-client (just e2e does)`);
  state = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-client-'));
  const downloads = path.join(state, 'downloads');
  mkdirSync(downloads);
  copyFileSync(built, path.join(downloads, DOWNLOAD));
  writeFileSync(path.join(downloads, WINDOWS), 'MZ: a stand-in for the Windows build');
  const config = path.join(state, 'salsa.toml');
  writeFileSync(config, `[client]\ndownloads = ${JSON.stringify(downloads)}\n`);
  server = spawn(bin, ['serve', '--dev', '--listen', '127.0.0.1:0', '--state-dir', state, '--web-root', webRoot(), '--config', config], {
    stdio: ['ignore', 'pipe', 'inherit'],
    env: { ...process.env, RUST_LOG: process.env['RUST_LOG'] ?? 'warn' },
  });
  const lines = createInterface({ input: server.stdout! });
  const first = await new Promise<string>((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error('salsa serve wrote no line within 30 s')), 30_000);
    lines.once('line', (l) => {
      clearTimeout(timer);
      resolve(l);
    });
    server!.once('exit', (code) => reject(new Error(`salsa serve exited (${code}) before its first line`)));
  });
  lines.on('line', () => {});
  base = (JSON.parse(first) as { url: string }).url;
  vnc = await startVnc();
});

test.afterAll(async () => {
  await stop(client);
  await stop(sshd);
  await stop(server);
  if (vnc !== null) await stopVnc(vnc);
  if (state !== '') rmSync(state, { recursive: true, force: true });
});

/** Runs `file args…` and resolves with its exit code, its output kept in `out`. */
function run(file: string, args: string[], out: string[]): { child: ChildProcess; exited: Promise<number | null> } {
  const child = spawn(file, args, { stdio: ['ignore', 'pipe', 'pipe'] });
  for (const stream of [child.stdout!, child.stderr!]) createInterface({ input: stream }).on('line', (l) => out.push(l));
  return { child, exited: new Promise((resolve) => child.once('exit', (code) => resolve(code))) };
}

test('an admin enrols a computer from the editor, its client connects, and deleting the target stops it @app', async ({ browser }) => {
  test.setTimeout(150_000);
  // bypassCSP: axe's script, as the a11y specs run it (app-helpers.ts's axeViolations).
  const page = await themed(browser, 'light');
  const name = 'desk-client';
  await page.goto(appUrl('admin/targets/new', base));
  await fill(page, 'name', name);
  await choose(page, 'kind', 'vnc');
  await choose(page, 'address.type', 'client');
  await page.getByTestId('app-admin-save').click();

  // A new client target opens as saved, where its computer is enrolled.
  await expect(page).toHaveURL(appUrl(`admin/targets/${name}`, base));
  await expect(page.getByTestId('app-admin-status')).toHaveText(`Saved ${name}. Enrol its computer here.`);
  await expect(page.getByTestId('app-admin-client')).toBeVisible();
  await expect(page.getByTestId('app-admin-client-status')).toHaveText('No computer has enrolled yet.');
  await expect(field(page, 'name')).toHaveValue(name);

  // A code, with the download and the command.
  await page.getByTestId('app-admin-client-code').click();
  const made = page.getByTestId('app-admin-client-made');
  await expect(made).toBeVisible();
  const code = (await page.getByTestId('app-admin-client-code-value').textContent()) ?? '';
  expect(code).toMatch(/^[0-9A-Z]{4}(-[0-9A-Z]{4}){4}$/);
  const pin = await certPin(state);
  await expect(page.getByTestId('app-admin-client-command')).toHaveText(`./salsa-client enrol ${base} ${code} --pin ${pin}`);
  const link = page.getByTestId(`app-admin-client-download-${DOWNLOAD}`);
  await expect(link).toHaveAttribute('href', `/download/${DOWNLOAD}`);
  // Windows' command beside it, with the Windows build's name.
  await expect(page.getByTestId('app-admin-client-command-windows')).toHaveText(`.\\${WINDOWS} enrol ${base} ${code} --pin ${pin}`);
  await expect(page.getByTestId(`app-admin-client-download-${WINDOWS}`)).toHaveAttribute('href', `/download/${WINDOWS}`);
  // Beside the downloads: the licence and the notices that go with every copy of the client, which
  // the server serves to anyone, signed in or not.
  for (const file of ['LICENSE', 'NOTICE', 'THIRD-PARTY-NOTICES']) {
    await expect(page.getByTestId(`app-admin-client-licence-${file}`)).toHaveAttribute('href', `/licences/${file}`);
    const served = await page.request.get(new URL(`/licences/${file}`, base).href);
    expect(served.status(), `/licences/${file}`).toBe(200);
    expect(served.headers()['content-type']).toBe('text/plain; charset=utf-8');
    expect((await served.text()).length, `/licences/${file}`).toBeGreaterThan(4000);
  }
  await expect(page.getByTestId('app-admin-client-windows-note')).toContainText('starts again at each logon');
  // What to do about a lock: the client as a service unlocks it,
  // and without it, it is undone at the computer.
  await expect(page.getByTestId('app-admin-client-windows-note')).toContainText('add --service and run the command as an admin');
  await expect(page.getByTestId('app-admin-client-windows-note')).toContainText('Send Ctrl+Alt+Del');
  await expect(page.getByTestId('app-admin-client-windows-note')).toContainText('Unlock a locked one at the computer');
  expect(await axeViolations(page)).toEqual([]);

  // The download is the client: saved and run as the command says, it enrols and connects.
  const [download] = await Promise.all([page.waitForEvent('download'), link.click()]);
  expect(download.suggestedFilename()).toBe(DOWNLOAD);
  const saved = path.join(state, 'salsa-client');
  await download.saveAs(saved);
  chmodSync(saved, 0o755);
  const out: string[] = [];
  const enrol = run(saved, ['enrol', base, code, '--pin', pin, '--vnc', `127.0.0.1:${vnc!.port}`, '--config', path.join(state, 'client.json')], out);
  client = enrol.child;
  const host = readFileSync('/proc/sys/kernel/hostname', 'utf8').trim();
  // The editor says so with no reload: the code is used, and the client connected.
  await expect(page.getByTestId('app-admin-client-status')).toHaveText(new RegExp(`^${host} enrolled .+\\. Its client is connected\\.$`), { timeout: 20_000 });
  await expect(made).toHaveCount(0);
  await expect(page.getByTestId('app-admin-client-code')).toHaveText('Enrol a computer again');

  // The list's pill.
  await page.goto(appUrl(`admin/targets?q=${name}`, base));
  const pill = page.getByTestId(`app-admin-trust-${name}`);
  await expect(pill).toHaveText('Client connected');

  // The pill follows the client while the page is open, with no reload: the computer's client
  // stops, and the list says so; it starts again (`run`, from its saved enrolment), and the list
  // says so too.
  await stop(client);
  client = null;
  await expect(pill).toHaveText('Client offline', { timeout: 60_000 });
  const again = run(saved, ['run', '--config', path.join(state, 'client.json')], out);
  client = again.child;
  await expect(pill).toHaveText('Client connected', { timeout: 60_000 });

  // It opens as any desktop, through the client.
  await openFromHome(page, base, name);

  // Deleting it says its sessions end; they do, and the client stops.
  await page.goto(appUrl(`admin/targets/${name}`, base));
  await page.getByTestId('app-admin-delete').click();
  await expect(page.getByTestId('app-admin-delete-dialog')).toContainText('Its open sessions end now, with those of SSH connections reached through its computer’s Salsa client, and that client stops.');
  await page.getByTestId('app-admin-delete-confirm').click();
  await expect(page.getByTestId('app-admin-status')).toHaveText(`Deleted ${name}`);
  expect(await Promise.race([again.exited, new Promise((r) => setTimeout(() => r('still running'), 15_000))])).toBe(3);
  expect(out.join('\n')).toContain('was removed');
  client = null;
  await page.context().close();
});

/** The SHA-256 of the server's certificate (its DER), as the client pins it. */
async function certPin(stateDir: string): Promise<string> {
  const { X509Certificate, createHash } = await import('node:crypto');
  const cert = new X509Certificate(readFileSync(path.join(stateDir, 'tls', 'cert.pem')));
  return createHash('sha256').update(cert.raw).digest('hex');
}

/** An admin API request's headers, as the app sends them. */
const sameOrigin = () => ({ Origin: base, 'Sec-Fetch-Site': 'same-origin' });

/** Adds `name` in the app, a vnc target whose address is the Salsa client: its editor stays open. */
async function addClientTarget(page: Page, name: string): Promise<void> {
  await page.goto(appUrl('admin/targets/new', base));
  await fill(page, 'name', name);
  await choose(page, 'kind', 'vnc');
  await choose(page, 'address.type', 'client');
  await page.getByTestId('app-admin-save').click();
  await expect(page.getByTestId('app-admin-client-status')).toHaveText('No computer has enrolled yet.');
}

/** Enrols a client for `name` with a code the admin API makes (as the editor's button does, or
 * `salsa target code`), its enrolment in `file` under the state directory. */
async function enrolByApi(page: Page, name: string, file: string, extra: string[] = []): Promise<{ enrol: ReturnType<typeof run>; out: string[] }> {
  const made = await page.request.post(`${base}/api/v1/admin/targets/${name}/client/code`, { headers: sameOrigin() });
  expect(made.status()).toBe(201);
  const { code } = (await made.json()) as { code: string };
  const out: string[] = [];
  const enrol = run(path.join(path.dirname(env('SALSA_E2E_BIN')), 'salsa-client'), ['enrol', base, code, '--pin', await certPin(state), '--vnc', `127.0.0.1:${vnc!.port}`, '--config', path.join(state, file), ...extra], out);
  client = enrol.child;
  return { enrol, out };
}

/** Whether the server says `name`'s client is connected. */
async function clientConnected(page: Page, name: string): Promise<boolean | undefined> {
  const answer = await page.request.get(`${base}/api/v1/admin/targets/${name}`, { headers: sameOrigin() });
  return ((await answer.json()) as { client: { connected: boolean } | null }).client?.connected;
}

test('a client target with no computer says so, and a code whose target is deleted meanwhile says it enrols nothing @app', async ({ page }) => {
  const name = 'desk-gone';
  await addClientTarget(page, name);
  await page.goto(appUrl(`admin/targets?q=${name}`, base));
  await expect(page.getByTestId(`app-admin-trust-${name}`)).toHaveText('Not enrolled');

  await page.goto(appUrl(`admin/targets/${name}`, base));
  await page.getByTestId('app-admin-client-code').click();
  await expect(page.getByTestId('app-admin-client-made')).toBeVisible();
  // Deleted by another admin, or in another tab, while the code waits for its computer.
  const gone = await page.request.delete(`${base}/api/v1/admin/targets/${name}`, {
    headers: { 'If-Match': '*', ...sameOrigin() },
  });
  expect(gone.status()).toBe(204);
  await expect(page.getByTestId('app-admin-client-error')).toHaveText(`${name} was deleted or changed meanwhile. Reload the page.`);
  await expect(page.getByTestId('app-admin-client-made')).toHaveCount(0);
});

test('saving an enrolled client target with an address says its client stops, and asks first @app', async ({ page }) => {
  test.setTimeout(60_000);
  const name = 'desk-leave';
  await addClientTarget(page, name);

  // Its computer enrols with a code the admin API makes, as the editor's button does.
  const { enrol, out } = await enrolByApi(page, name, 'leave.json');
  // The page reads the client once, as it loads: it is connected by then.
  await expect.poll(() => clientConnected(page, name), { timeout: 20_000 }).toBe(true);
  await page.reload();
  await expect(page.getByTestId('app-admin-client-status')).toHaveText(/Its client is connected\.$/, { timeout: 20_000 });
  const host = readFileSync('/proc/sys/kernel/hostname', 'utf8').trim();
  const leaving = `Saving gives ${name} an address in place of its Salsa client: its open sessions end, and ${host}’s client stops.`;

  // Another kind, or another Connect over: the panel says what saving does, in place of its status.
  await choose(page, 'kind', 'ssh');
  await expect(page.getByTestId('app-admin-client-status')).toContainText(leaving);
  await expect(page.getByTestId('app-admin-client-code')).toHaveCount(0);
  // An ssh target connects over the Salsa client too, through another
  // target's: still not this one's own. Back to vnc, the form keeps Connect over: Salsa client.
  await expect(page.getByTestId('admin-field-address.type-client')).toBeChecked();
  await choose(page, 'kind', 'vnc');
  await expect(page.getByTestId('app-admin-client-status')).toHaveText(/Its client is connected\.$/);
  await choose(page, 'address.type', 'tcp');
  await expect(page.getByTestId('app-admin-client-status')).toContainText(leaving);
  await fill(page, 'address.host', '127.0.0.1');
  await fill(page, 'address.port', String(vnc!.port));

  // Save asks first; Cancel saves nothing, and the focus is back on Save.
  await page.getByTestId('app-admin-save').click();
  const dialog = page.getByTestId('app-admin-client-leave-dialog');
  await expect(dialog).toContainText(`${name} gets an address in place of its Salsa client. Its open sessions end now`);
  await expect(page.getByTestId('app-admin-client-leave-cancel')).toBeFocused();
  await page.getByTestId('app-admin-client-leave-cancel').click();
  await expect(dialog).toBeHidden();
  await expect(page.getByTestId('app-admin-save')).toBeFocused();
  expect(await clientConnected(page, name)).toBe(true);
  expect(enrol.child.exitCode).toBeNull();

  // Confirmed: saved, and the client is told it was removed and stops.
  await page.getByTestId('app-admin-save').click();
  await page.getByTestId('app-admin-client-leave-confirm').click();
  await expect(page.getByTestId('app-admin-status')).toHaveText(`Saved ${name}`);
  expect(await Promise.race([enrol.exited, new Promise((r) => setTimeout(() => r('still running'), 15_000))])).toBe(3);
  expect(out.join('\n')).toContain('was removed');
  client = null;
});

test('an editor opened before its computer enrolled still asks before a save that stops its client @app', async ({ page }) => {
  test.setTimeout(60_000);
  const name = 'desk-late';
  await addClientTarget(page, name);

  // Its computer enrols with a code made elsewhere (the CLI, another tab, another admin), while
  // this page stays open and still says no computer has enrolled.
  const { enrol } = await enrolByApi(page, name, 'late.json');
  await expect.poll(() => clientConnected(page, name), { timeout: 20_000 }).toBe(true);
  await expect(page.getByTestId('app-admin-client-status')).toHaveText('No computer has enrolled yet.');

  await choose(page, 'address.type', 'tcp');
  await fill(page, 'address.host', '127.0.0.1');
  await fill(page, 'address.port', String(vnc!.port));

  // Save reads the enrolment again, and asks as it does when the page knew; the panel says why.
  await page.getByTestId('app-admin-save').click();
  const dialog = page.getByTestId('app-admin-client-leave-dialog');
  await expect(dialog).toContainText(`${name} gets an address in place of its Salsa client. Its open sessions end now`);
  const host = readFileSync('/proc/sys/kernel/hostname', 'utf8').trim();
  await expect(page.getByTestId('app-admin-client-status')).toContainText(`${host}’s client stops.`);
  await expect(page.getByTestId('app-admin-client-leave-cancel')).toBeFocused();
  await page.getByTestId('app-admin-client-leave-cancel').click();
  await expect(dialog).toBeHidden();
  await expect(page.getByTestId('app-admin-save')).toBeFocused();
  expect(enrol.child.exitCode).toBeNull();
  expect(await clientConnected(page, name)).toBe(true);

  // Confirmed: saved, and the client stops.
  await page.getByTestId('app-admin-save').click();
  await page.getByTestId('app-admin-client-leave-confirm').click();
  await expect(page.getByTestId('app-admin-status')).toHaveText(`Saved ${name}`);
  expect(await Promise.race([enrol.exited, new Promise((r) => setTimeout(() => r('still running'), 15_000))])).toBe(3);
  client = null;
});

test('the open list shows a client target deleted or changed elsewhere as it is now, with no reload @app', async ({ page }) => {
  test.setTimeout(90_000);
  const gone = 'desk-list-a';
  const moved = 'desk-list-b';
  await addClientTarget(page, gone);
  await addClientTarget(page, moved);
  const { enrol, out } = await enrolByApi(page, gone, 'list.json');
  await expect.poll(() => clientConnected(page, gone), { timeout: 20_000 }).toBe(true);
  await page.goto(appUrl('admin/targets?q=desk-list', base));
  await expect(page.getByTestId(`app-admin-trust-${gone}`)).toHaveText('Client connected');
  await expect(page.getByTestId(`app-admin-trust-${moved}`)).toHaveText('Not enrolled');

  // Deleted by another admin, or in another tab: its client stops, and the open row says Deleted,
  // in its place, never that its client is connected.
  const deleted = await page.request.delete(`${base}/api/v1/admin/targets/${gone}`, { headers: { 'If-Match': '*', ...sameOrigin() } });
  expect(deleted.status()).toBe(204);
  expect(await Promise.race([enrol.exited, new Promise((r) => setTimeout(() => r('still running'), 15_000))])).toBe(3);
  expect(out.join('\n')).toContain('was removed');
  client = null;
  await expect(page.getByTestId(`app-admin-trust-${gone}`)).toHaveText('Deleted', { timeout: 60_000 });
  await expect(page.getByTestId(`app-admin-target-${gone}`)).toBeVisible();

  // Saved elsewhere with an address in place of its client: the open row shows it as it is now,
  // its address, trust and roles, not its old settings with a client of none ("Not enrolled").
  const read = await page.request.get(`${base}/api/v1/admin/targets/${moved}`, { headers: sameOrigin() });
  const { settings } = (await read.json()) as { settings: Record<string, unknown> };
  const saved = await page.request.put(`${base}/api/v1/admin/targets/${moved}`, {
    headers: { 'If-Match': '*', ...sameOrigin() },
    data: { ...settings, address: { type: 'tcp', host: '10.0.0.9', port: 5900 }, roles: ['lab'] },
  });
  expect(saved.status()).toBe(200);
  await expect(page.getByTestId(`app-admin-address-${moved}`)).toHaveText('10.0.0.9:5900', { timeout: 60_000 });
  await expect(page.getByTestId(`app-admin-trust-${moved}`)).toHaveText('Not verified');
  await expect(page.getByTestId('app-admin-table').locator('tr', { has: page.getByTestId(`app-admin-target-${moved}`) })).toContainText('lab');
});

test('on a list longer than a page, the last row shown deleted elsewhere says so, and rows pushed onward still follow their client @app', async ({ page }) => {
  test.setTimeout(120_000);
  // Page 1 (50 rows) of the pg- list: 48 others, then two enrolled client targets, pg-c1 and pg-c2,
  // the last row shown; pg-z1 and pg-z2 are on page 2, so that page 1 is never the whole list.
  await addClientTarget(page, 'pg-c1');
  await addClientTarget(page, 'pg-c2');
  // The others: pg-c1's settings at a tcp address, under their own names.
  const read = await page.request.get(`${base}/api/v1/admin/targets/pg-c1`, { headers: sameOrigin() });
  const { settings } = (await read.json()) as { settings: Record<string, unknown> };
  const add = async (name: string) => {
    const made = await page.request.put(`${base}/api/v1/admin/targets/${name}`, {
      headers: { 'If-None-Match': '*', ...sameOrigin() },
      data: { ...settings, name, address: { type: 'tcp', host: '10.0.0.9', port: 5900 } },
    });
    expect(made.status(), name).toBe(201);
  };
  for (let n = 0; n < 48; n++) await add(`pg-a${String(n).padStart(2, '0')}`);
  await add('pg-z1');
  await add('pg-z2');
  const c1 = await enrolByApi(page, 'pg-c1', 'pg-c1.json');
  const c2 = await enrolByApi(page, 'pg-c2', 'pg-c2.json');
  client = null;
  try {
    await expect.poll(() => clientConnected(page, 'pg-c1'), { timeout: 20_000 }).toBe(true);
    await expect.poll(() => clientConnected(page, 'pg-c2'), { timeout: 20_000 }).toBe(true);
    await page.goto(appUrl('admin/targets?q=pg-', base));
    await expect(page.getByTestId('app-admin-count')).toHaveText('50 connections shown');
    await expect(page.getByTestId('app-admin-trust-pg-c1')).toHaveText('Client connected');
    await expect(page.getByTestId('app-admin-trust-pg-c2')).toHaveText('Client connected');

    // The last row shown is deleted elsewhere: page 1 read again ends with pg-z1, never shown, and
    // isn't the list's end; the row says Deleted, in its place.
    const deleted = await page.request.delete(`${base}/api/v1/admin/targets/pg-c2`, { headers: { 'If-Match': '*', ...sameOrigin() } });
    expect(deleted.status()).toBe(204);
    expect(await Promise.race([c2.enrol.exited, new Promise((r) => setTimeout(() => r('still running'), 15_000))])).toBe(3);
    await expect(page.getByTestId('app-admin-trust-pg-c2')).toHaveText('Deleted', { timeout: 60_000 });

    // Targets added before pg-c1 push it onto page 2; its client stops, and its row still says so.
    await add('pg-b1');
    await add('pg-b2');
    await stop(c1.enrol.child);
    await expect(page.getByTestId('app-admin-trust-pg-c1')).toHaveText('Client offline', { timeout: 60_000 });
    await expect(page.getByTestId('app-admin-count')).toHaveText('50 connections shown');
  } finally {
    await stop(c1.enrol.child);
    await stop(c2.enrol.child);
  }
});

/** A test sshd of this spec's own (`salsa-dev testenv sshd`), trusting this server's user CA and
 * letting the target `target` log in: its port, user and host key pin. */
async function startSshd(target: string): Promise<{ port: number; user: string; host_key_sha256: string }> {
  const child = spawn(env('SALSA_E2E_DEV_BIN'), ['testenv', 'sshd', '--json', '--user-ca', path.join(state, 'keys', 'ssh-user-ca.pub'), '--target', target], {
    stdio: ['ignore', 'pipe', 'inherit'],
  });
  sshd = child;
  const lines = createInterface({ input: child.stdout! });
  const first = await new Promise<string>((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error('testenv sshd wrote no line within 30 s')), 30_000);
    lines.once('line', (l) => {
      clearTimeout(timer);
      resolve(l);
    });
    child.once('exit', (code) => reject(new Error(`testenv sshd exited (${code}) before its first line`)));
  });
  lines.on('line', () => {});
  return JSON.parse(first) as { port: number; user: string; host_key_sha256: string };
}

test('the computer of a client target opens as a terminal through its client, which deleting the client target ends @app', async ({ browser }) => {
  test.setTimeout(90_000);
  const page = await themed(browser, 'light');
  const computer = 'desk-term';
  const name = 'desk-term-sh';
  const s = await startSshd(name);
  await addClientTarget(page, computer);
  // One enrolment: the client offers the computer's sshd too (the test sshd stands for it).
  const { enrol, out } = await enrolByApi(page, computer, 'term.json', ['--ssh', `127.0.0.1:${s.port}`]);
  await expect.poll(() => clientConnected(page, computer), { timeout: 20_000 }).toBe(true);
  expect(out.join('\n')).toContain(`and the sshd at 127.0.0.1:${s.port}`);

  // An ssh target whose Connect over is the Salsa client names that computer; its host key is
  // pinned as the computer prints it (no Fetch: there is no host and port to fetch it from).
  await page.goto(appUrl('admin/targets/new', base));
  await fill(page, 'name', name);
  await choose(page, 'kind', 'ssh');
  await choose(page, 'address.type', 'client');
  await expect(field(page, 'address.host')).toHaveCount(0);
  await fill(page, 'address.computer', computer);
  await fill(page, 'user', s.user);
  await choose(page, 'host_trust.type', 'pin');
  await fill(page, 'host_trust.sha256', s.host_key_sha256);
  await expect(page.getByTestId('admin-fetch-ssh')).toHaveCount(0);
  expect(await axeViolations(page)).toEqual([]);
  await page.getByTestId('app-admin-save').click();
  await expect(page.getByTestId('app-admin-status')).toHaveText(`Saved ${name}`);
  await page.goto(appUrl(`admin/targets?q=${name}`, base));
  await expect(page.getByTestId(`app-admin-address-${name}`)).toHaveText(`Salsa client of ${computer}`);

  // It opens as a terminal, through the client's link.
  await openFromHome(page, base, name);
  await typeLine(page, `printf 'X-%s\\n' DONE`);
  await expect.poll(() => screenText(page), { timeout: 15_000 }).toContain('X-DONE');
  expect(out.join('\n')).toContain('a session opened');

  // Deleting the client target says the terminals through it end too; this one does, and the
  // client stops.
  const admin = await page.context().newPage();
  await admin.goto(appUrl(`admin/targets/${computer}`, base));
  await admin.getByTestId('app-admin-delete').click();
  await expect(admin.getByTestId('app-admin-delete-dialog')).toContainText('with those of SSH connections reached through its computer’s Salsa client');
  await admin.getByTestId('app-admin-delete-confirm').click();
  await expect(admin.getByTestId('app-admin-status')).toHaveText(`Deleted ${computer}`);
  await expect(page.getByTestId('app-session-status')).not.toHaveText('Open', { timeout: 15_000 });
  expect(await Promise.race([enrol.exited, new Promise((r) => setTimeout(() => r('still running'), 15_000))])).toBe(3);
  client = null;
  await page.context().close();
});

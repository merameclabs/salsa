// Enrolment keys in Connections: an admin makes a key for a folder from
// Connections' Enrolment keys page and sees it once, with the command for each computer; the real
// Salsa client, run as that command says on two computers, enrols each, and each waits for an admin
// (the key asks for admission): its pill in Connections says so. Admit puts one in the key's folder
// and it connects; Refuse removes the other, whose client is told so and exits 3. The key lists who
// made it, its folder and how many it enrolled; revoked, it enrols no more computers (the client
// exits 11), and the two it enrolled stay. The keyboard focus after each act, and axe, hold.
//
// The spec has its own --dev server, whose `[client] downloads` holds the build's salsa-client
// (`target/debug/salsa-client`, which `just e2e` builds) and a stand-in for the Windows build, so
// the key's dialog shows both commands. No computer's VNC server is dialed: the one session opened,
// on a computer that waits, fails before it dials, saying that it waits and naming Admit.

import { type ChildProcess, spawn } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { createInterface } from 'node:readline';

import { expect, test } from '@playwright/test';

import { appUrl, auditEntries, axeViolations, headingFocused, themed } from './app-helpers.ts';
import { env } from './desktop-helpers.ts';
import { webRoot } from './web-root.ts';

const ARCH = process.arch === 'arm64' ? 'aarch64' : process.arch === 'x64' ? 'x86_64' : process.arch;
const DOWNLOAD = `salsa-client-linux-${ARCH}`;
const WINDOWS = 'salsa-client-windows-x86_64.exe';

let server: ChildProcess | null = null;
const clients: ChildProcess[] = [];
let state = '';
let base = '';
let clientBin = '';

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
  clientBin = path.join(path.dirname(bin), 'salsa-client');
  if (!existsSync(clientBin)) throw new Error(`${clientBin} is missing: build it with cargo build -p salsa-client (just e2e does)`);
  state = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-keys-'));
  const downloads = path.join(state, 'downloads');
  mkdirSync(downloads);
  copyFileSync(clientBin, path.join(downloads, DOWNLOAD));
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
});

test.afterAll(async () => {
  for (const child of clients) await stop(child);
  await stop(server);
  if (state !== '') rmSync(state, { recursive: true, force: true });
});

/** The SHA-256 of the server's certificate (its DER), as the client pins it. */
async function certPin(): Promise<string> {
  const { X509Certificate, createHash } = await import('node:crypto');
  const cert = new X509Certificate(readFileSync(path.join(state, 'tls', 'cert.pem')));
  return createHash('sha256').update(cert.raw).digest('hex');
}

/** Runs the client as a computer named `name` (its own enrolment file): its exit code, and its
 * output kept in `out`. */
function computer(name: string, args: string[], out: string[]): Promise<number | null> {
  const child = spawn(clientBin, [...args, '--name', name, '--config', path.join(state, `${name}.json`)], { stdio: ['ignore', 'pipe', 'pipe'] });
  clients.push(child);
  for (const stream of [child.stdout!, child.stderr!]) createInterface({ input: stream }).on('line', (l) => out.push(l));
  return new Promise((resolve) => child.once('exit', (code) => resolve(code)));
}

test('an admin makes an enrolment key in Connections, admits one waiting computer and refuses another, and revokes the key @app', async ({ browser }) => {
  test.setTimeout(150_000);
  const page = await themed(browser, 'light');

  // Connections' Enrolment keys: none yet.
  await page.goto(appUrl('admin/targets', base));
  await page.getByTestId('app-admin-keys').click();
  await expect(page).toHaveURL(appUrl('admin/enrolment-keys', base));
  await expect(page.locator('main h1')).toHaveText('Enrolment keys');
  await expect(page.getByTestId('app-keys-empty')).toBeVisible();
  expect(await axeViolations(page)).toEqual([]);

  // Make a key: the folder first; a key with a shell needs its user, said at its field.
  await page.getByTestId('app-keys-make').click();
  const dialog = page.getByTestId('app-keys-dialog');
  await expect(page.getByTestId('app-keys-folder')).toBeFocused();
  await page.getByTestId('app-keys-folder').fill('floor-3');
  await page.getByTestId('app-keys-offers').selectOption('both');
  await page.getByTestId('app-keys-admit').selectOption('yes');
  await expect(page.getByTestId('app-keys-cap')).toBeHidden();
  await page.getByTestId('app-keys-more-summary').click();
  await page.getByTestId('app-keys-cap').fill('3');
  await page.getByTestId('app-keys-submit').click();
  await expect(page.getByTestId('app-keys-errors')).toContainText('Shell user');
  await expect(dialog.getByText('a key that offers the desktop and the shell needs the shell')).toHaveCount(2);
  await page.getByTestId('app-keys-shell-user').fill('ops');
  await page.getByTestId('app-keys-submit').click();

  // Shown once, selected, with the command for each computer.
  const keyField = page.getByTestId('app-keys-key');
  await expect(keyField).toBeFocused();
  const key = await keyField.inputValue();
  expect(key).toMatch(/^sek_[A-Za-z0-9_-]{43}$/);
  expect(await keyField.evaluate((e: HTMLInputElement) => [e.selectionStart, e.selectionEnd])).toEqual([0, key.length]);
  const pin = await certPin();
  await expect(page.getByTestId('app-keys-command')).toHaveText(`./salsa-client enrol ${base} --key ${key} --pin ${pin} --principals /etc/ssh/salsa_principals/ops`);
  await expect(page.getByTestId('app-keys-command-windows')).toHaveText(`.\\${WINDOWS} enrol ${base} --key ${key} --pin ${pin} --ssh off --no-run`);
  await expect(page.getByTestId(`app-keys-download-${DOWNLOAD}`)).toHaveAttribute('href', `/download/${DOWNLOAD}`);
  expect(await axeViolations(page)).toEqual([]);
  await page.getByTestId('app-keys-done').click();
  await expect(dialog).toBeHidden();
  await expect(page.getByTestId('app-keys-make')).toBeFocused();
  const id = /Made (ek-[0-9a-f]{12}) for floor-3\./.exec((await page.getByTestId('app-keys-status').textContent()) ?? '')?.[1] ?? '';
  expect(id).not.toBe('');
  await expect(page.getByTestId(`app-keys-folder-${id}`)).toHaveText('floor-3');
  await expect(page.getByTestId(`app-keys-enrolled-${id}`)).toHaveText('0 of 3');
  await expect(page.getByTestId(`app-keys-by-${id}`)).toContainText('dev');
  await expect(page.getByTestId(`app-keys-state-${id}`)).toContainText('Until');
  // Never in the page once the dialog is gone.
  expect(await page.content()).not.toContain(key);

  // Two computers run the command (with no sshd, their desktops alone): each waits.
  const outA: string[] = [];
  const outB: string[] = [];
  const enrol = ['enrol', base, '--key', key, '--pin', pin, '--ssh', 'off', '--vnc', '127.0.0.1:9'];
  void computer('keys-a', enrol, outA);
  const b = computer('keys-b', enrol, outB);
  await expect.poll(() => [outA, outB].map((o) => o.join('\n').includes('connected to')), { timeout: 30_000 }).toEqual([true, true]);
  expect(outA.join('\n')).toContain('waits for an admin');

  // Opened before it is admitted, its session says that it waits for an admin, and names Admit,
  // not a dial's causes.
  await page.goto(appUrl('targets/keys-b', base));
  const failed = page.getByTestId('app-session-error');
  await expect(failed).toHaveAttribute('data-code', 'target_unreachable', { timeout: 20_000 });
  await expect(failed).toHaveText('This computer waits for an admin to admit it, and nobody can open it until then. Admit it under Connections (its row’s Admit), then reopen it.');

  await page.goto(appUrl('admin/targets?q=keys-', base));
  await expect(page.getByTestId('app-admin-trust-keys-a')).toHaveText('Waiting for an admin');
  await expect(page.getByTestId('app-admin-trust-keys-b')).toHaveText('Waiting for an admin');
  await page.getByTestId('app-admin-actions-keys-b').click();
  await expect(page.getByTestId('app-admin-refuse-keys-b')).toBeVisible();
  expect(await axeViolations(page)).toEqual([]);
  await page.keyboard.press('Escape');

  // Admit: into floor-3, connected; the focus on the row's menu, beside where Admit was.
  await page.getByTestId('app-admin-admit-keys-a').click();
  await expect(page.getByTestId('app-admin-status')).toHaveText('Admitted keys-a into floor-3. It opens for that folder’s roles now.');
  await expect(page.getByTestId('app-admin-actions-keys-a')).toBeFocused();
  await expect(page.getByTestId('app-admin-trust-keys-a')).toHaveText('Client connected');
  await expect(page.getByTestId('app-admin-admit-keys-a')).toHaveCount(0);

  // Refuse: asked first, Cancel focused; then the row goes, the focus to the heading, and the
  // computer's client is told it was removed and exits 3.
  await page.getByTestId('app-admin-actions-keys-b').click();
  await page.getByTestId('app-admin-refuse-keys-b').click();
  await expect(page.getByTestId('app-admin-refuse-dialog')).toContainText('Refuse keys-b?');
  await expect(page.getByTestId('app-admin-refuse-cancel')).toBeFocused();
  await page.getByTestId('app-admin-refuse-confirm').click();
  await expect(page.getByTestId('app-admin-status')).toHaveText('Refused keys-b: its connections are removed and its client stops.');
  await headingFocused(page);
  await expect(page.getByTestId('app-admin-target-keys-b')).toHaveCount(0);
  expect(await Promise.race([b, new Promise((r) => setTimeout(() => r('still running'), 15_000))])).toBe(3);

  // The key counts both; revoked, Cancel focused first, it says so, and the focus goes to the
  // heading (no other key has a Revoke).
  await page.goto(appUrl('admin/enrolment-keys', base));
  await expect(page.getByTestId(`app-keys-enrolled-${id}`)).toHaveText('2 of 3');
  await page.getByTestId(`app-keys-revoke-${id}`).click();
  await expect(page.getByTestId('app-keys-revoke-cancel')).toBeFocused();
  await expect(page.getByTestId('app-keys-revoke-dialog')).toContainText('No computer can enrol with it from now on. The 2 computers it enrolled stay connected.');
  await page.getByTestId('app-keys-revoke-confirm').click();
  await expect(page.getByTestId('app-keys-status')).toHaveText(`Revoked ${id}. The 2 computers it enrolled stay.`);
  await expect(page.getByTestId(`app-keys-state-${id}`)).toHaveText('Revoked');
  await expect(page.getByTestId(`app-keys-revoke-${id}`)).toHaveCount(0);
  await headingFocused(page);
  expect(await axeViolations(page)).toEqual([]);

  // A third computer is refused with the revoked key's code; the admitted one stays.
  const outC: string[] = [];
  expect(await computer('keys-c', enrol, outC)).toBe(11);
  await page.goto(appUrl('admin/targets?q=keys-', base));
  await expect(page.getByTestId('app-admin-trust-keys-a')).toHaveText('Client connected');

  // Each act in the audit log, as dev.
  const entries = auditEntries(state).map((e) => `${e.actor} ${e.action} ${e.subject}`);
  for (const line of [`dev client_key.made ${id}`, 'dev client.admitted keys-a', 'dev client.refused keys-b', `dev client_key.revoked ${id}`]) {
    expect(entries).toContain(line);
  }
  await page.context().close();
});

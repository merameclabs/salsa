// A person's files on a desktop whose folders they can browse, on the `--dev` server: a VNC desktop
// whose files go over the SSH connection its settings name, picked in the connection's form, and a
// computer's own Salsa client, which serves the files of who is signed in there with nothing set up.

import { type ChildProcess, spawn } from 'node:child_process';
import { X509Certificate, createHash, randomBytes } from 'node:crypto';
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';

import { type Locator, type Page, expect, test } from '@playwright/test';

import { appUrl, axeViolations, panel } from './app-helpers.ts';
import { type Desktop, type SshTarget, desktopFor, env, removeTarget, salsaCli, sshTargetFor, uniqueName } from './desktop-helpers.ts';
import { stopped } from './first-run-helpers.ts';
import { salsaUrl } from './helpers.ts';

// bypassCSP: axe's script, as the a11y specs run it (app-helpers.ts's axeViolations).
test.use({ bypassCSP: true });

const undo: (() => unknown)[] = [];
test.afterEach(async () => {
  for (const each of undo.splice(0).reverse()) await each();
});

/** A folder of the test's own. */
function folder(): string {
  const dir = realpathSync(mkdtempSync(path.join(tmpdir(), 'salsa-files-')));
  undo.push(() => rmSync(dir, { recursive: true, force: true }));
  return dir;
}

/** Opens `target`'s desktop with its Files panel, which shows a folder. */
async function openFiles(page: Page, target: string): Promise<Locator> {
  await page.goto(appUrl(`targets/${target}`));
  const p = panel(page, target);
  await p.getByTestId('app-session-files').click({ timeout: 30_000 });
  await expect(p.getByTestId('app-files-path')).toBeVisible({ timeout: 30_000 });
  return p;
}

/** Uploads a file to the folder the panel shows, and downloads it again. */
async function bothWays(page: Page, p: Locator, name: string): Promise<Buffer> {
  const bytes = randomBytes(3_000_000);
  const chooser = page.waitForEvent('filechooser');
  await p.getByTestId('app-files-upload').click();
  await (await chooser).setFiles({ name, mimeType: 'application/pdf', buffer: bytes });
  await expect(p.getByTestId('app-transfer').filter({ visible: true })).toHaveAttribute('data-state', 'done', { timeout: 30_000 });
  const coming = page.waitForEvent('download');
  await p.getByRole('button', { name: `Download ${name}` }).click();
  expect(readFileSync(await (await coming).path()).equals(bytes)).toBe(true);
  return bytes;
}

test('a vnc desktop moves files over the ssh connection picked in its form @app', async ({ page }) => {
  test.setTimeout(120_000);
  const state = env('SALSA_E2E_STATE');
  const ssh: SshTarget = sshTargetFor(state, [], 'files-box');
  undo.push(() => ssh.done());
  const upOnly = sshTargetFor(state, ['--files', 'upload'], 'files-up');
  undo.push(() => upOnly.done());
  const desktop: Desktop = await desktopFor(state);
  undo.push(() => desktop.done());

  // In the form: folded under More options, among the ssh connections alone.
  await page.goto(appUrl(`admin/targets/${desktop.target}`));
  await page.getByTestId('app-admin-section-more-toggle').click();
  const via = page.getByTestId('admin-field-files_via');
  await expect(via).toHaveAccessibleName('Move files over SSH');
  await expect(via.locator('option', { hasText: desktop.target })).toHaveCount(0);
  const narrow = page.getByTestId('app-admin-files-via-narrow');
  await via.focus();
  await via.selectOption(upOnly.target);
  await expect(narrow).toHaveText(`File transfers of ${upOnly.target}: Upload only. Files go only the ways both connections allow.`);
  await expect(via).toBeFocused();
  await via.selectOption(ssh.target);
  await expect(narrow).toBeHidden();
  expect(await axeViolations(page)).toEqual([]);
  await page.getByTestId('app-admin-save').click();
  await expect(page).toHaveURL(/\/admin\/targets$/);
  await page.goto(appUrl(`admin/targets/${desktop.target}`));
  await page.getByTestId('app-admin-section-more-toggle').click();
  await expect(via).toHaveValue(ssh.target);

  const dir = folder();
  const p = await openFiles(page, desktop.target);
  await p.getByTestId('app-files-more').click();
  await p.getByTestId('app-files-go-to').click();
  await p.getByTestId('app-files-field').fill(dir);
  await p.getByTestId('app-files-field-submit').click();
  await expect(p.getByTestId('app-files-path')).toHaveAttribute('data-path', dir);
  const bytes = await bothWays(page, p, 'march.pdf');
  expect(readFileSync(path.join(dir, 'march.pdf')).equals(bytes)).toBe(true);
});

test('a computer’s own Salsa client moves its files with nothing set up @app', async ({ page }) => {
  test.setTimeout(120_000);
  const state = env('SALSA_E2E_STATE');
  const name = uniqueName('files-client');
  const added = salsaCli(['target', 'add', name, '--kind', 'vnc', '--client'], state);
  expect(added.status, added.stderr).toBe(0);
  undo.push(() => removeTarget(state, name));
  const code = salsaCli(['target', 'code', name], state);
  expect(code.status, code.stderr).toBe(0);

  const home = folder();
  const downloads = path.join(home, 'Downloads');
  mkdirSync(downloads);
  writeFileSync(path.join(downloads, 'notes.txt'), 'hello');
  const pin = createHash('sha256').update(new X509Certificate(readFileSync(path.join(state, 'tls', 'cert.pem'))).raw).digest('hex');
  const client: ChildProcess = spawn(
    path.join(path.dirname(env('SALSA_E2E_BIN')), 'salsa-client'),
    ['enrol', salsaUrl(), code.stdout.split('\n')[0]!, '--pin', pin, '--vnc', 'test-pattern', '--config', path.join(home, 'client.json')],
    { stdio: ['ignore', 'ignore', 'inherit'], env: { ...process.env, HOME: home } },
  );
  undo.push(() => stopped(client));
  await expect.poll(async () => ((await (await page.request.get(`${salsaUrl()}/api/v1/admin/targets/${name}`, { headers: { 'Sec-Fetch-Site': 'same-origin' } })).json()) as { client?: { connected?: boolean } }).client?.connected, { timeout: 30_000 }).toBe(true);

  const p = await openFiles(page, name);
  await expect(p.getByTestId('app-files-path')).toHaveAttribute('data-path', downloads);
  await expect(p.getByRole('button', { name: 'Download notes.txt' })).toBeVisible();
  const bytes = await bothWays(page, p, 'scan.pdf');
  expect(readFileSync(path.join(downloads, 'scan.pdf')).equals(bytes)).toBe(true);
});

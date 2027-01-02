// A person's files in an RDP session, by the desktop's clipboard, against a real xrdp with an X
// desktop behind it (`salsa-dev testenv xrdp`), on the `--dev` server: files dropped on the desktop
// wait for its Ctrl+V and then say they arrived, and files copied there are offered to download.
// What is pasted is read where the host sees it, its `.clipboard` folder; a file is copied there as
// a file manager does it.

import { spawn } from 'node:child_process';
import { randomBytes } from 'node:crypto';
import { mkdirSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import path from 'node:path';

import { type Locator, expect, test } from '@playwright/test';

import { appUrl, axeViolations, panel } from './app-helpers.ts';
import { desktopClipboard, grantClipboard } from './desktop-app-helpers.ts';
import { type Xrdp, env, x11, xEnv, xrdpDesktopFor } from './desktop-helpers.ts';

// bypassCSP: axe's script, as the a11y specs run it (app-helpers.ts's axeViolations).
test.use({ bypassCSP: true });

let desktop: Awaited<ReturnType<typeof xrdpDesktopFor>> | undefined;
test.afterEach(async () => {
  await desktop?.done();
  desktop = undefined;
});

/** Copies `files` on the desktop, as its file manager does. */
function copyThere(host: Xrdp, files: readonly string[]): Promise<void> {
  const xclip = spawn('xclip', ['-selection', 'clipboard', '-t', 'x-special/gnome-copied-files'], { env: xEnv(host.display), stdio: ['pipe', 'ignore', 'ignore'] });
  xclip.stdin.end(`copy\n${files.map((file) => `file://${encodeURI(file)}`).join('\n')}`);
  // It goes on in the background, for as long as it has the clipboard.
  return new Promise((resolve, reject) => {
    xclip.once('error', reject);
    xclip.once('exit', (code) => (code === 0 ? resolve() : reject(new Error(`xclip: ${code}`))));
  });
}

/** What the host pastes: the names in its clipboard's folder, or [] while it has none. */
function pasted(host: Xrdp): string[] {
  try {
    return readdirSync(path.join(host.mount, '.clipboard')).sort();
  } catch {
    return [];
  }
}

/** Drops `files` on the session; `said` is what it says while they are over it. */
async function drop(stage: Locator, files: readonly (readonly [string, string])[], said?: string): Promise<void> {
  const transfer = await stage.page().evaluateHandle((files) => {
    const data = new DataTransfer();
    for (const [name, text] of files) data.items.add(new File([text], name));
    return data;
  }, files);
  await stage.dispatchEvent('dragover', { dataTransfer: transfer });
  if (said !== undefined) await expect(stage.getByTestId('app-session-drop')).toHaveText(said);
  await stage.dispatchEvent('drop', { dataTransfer: transfer });
}

test('files dropped on an rdp desktop are pasted there, and files copied there are offered to download @app', async ({ page }) => {
  test.setTimeout(120_000);
  desktop = await xrdpDesktopFor(env('SALSA_E2E_STATE'));
  const { host, target } = desktop;
  await page.goto(appUrl(`targets/${target}`));
  const p = panel(page, target);
  // The way is there once the host has said its clipboard takes files.
  await expect(p.getByTestId('app-session-files')).toBeVisible({ timeout: 30_000 });

  // To the desktop: the card says what to do there, until the host has read the files.
  const report = 'a,b\n'.repeat(800_000);
  await drop(p.locator('.session-stage'), [['report.csv', report], ['naïve name.txt', 'hello']]);
  const card = p.getByTestId('app-transfer').filter({ visible: true });
  await expect(card).toHaveAttribute('data-state', 'waiting');
  await expect(card.getByTestId('app-transfer-text')).toContainText('Ctrl+V');
  expect(await axeViolations(page)).toEqual([]);
  await expect.poll(() => pasted(host), { timeout: 20_000 }).toEqual(['naïve name.txt', 'report.csv']);
  expect(readFileSync(path.join(host.mount, '.clipboard', 'report.csv'), 'utf8')).toBe(report);
  expect(readFileSync(path.join(host.mount, '.clipboard', 'naïve name.txt'), 'utf8')).toBe('hello');
  await expect(card).toHaveAttribute('data-state', 'done', { timeout: 20_000 });
  // Pasted a second time, it comes whole again.
  expect(readFileSync(path.join(host.mount, '.clipboard', 'report.csv'), 'utf8')).toBe(report);

  // From the desktop: nothing is offered until something is copied there, then it waits quietly.
  await expect(p.getByTestId('app-copied')).toHaveCount(0);
  const there = path.join(host.home, 'work');
  mkdirSync(there);
  const photo = randomBytes(3_000_000);
  writeFileSync(path.join(there, 'photo.raw'), photo);
  await copyThere(host, [path.join(there, 'photo.raw')]);
  const offer = p.getByTestId('app-copied').filter({ visible: true });
  await expect(offer.getByTestId('app-copied-text')).toContainText('1 file copied on', { timeout: 20_000 });
  await expect(offer).toContainText('photo.raw');
  const coming = page.waitForEvent('download');
  await offer.getByTestId('app-copied-download').click();
  const download = await coming;
  expect(download.suggestedFilename()).toBe('photo.raw');
  expect(readFileSync(await download.path()).equals(photo)).toBe(true);
  await expect(offer).toHaveCount(0);

  // The panel has the same, in words for this desktop, and no folders: it has none to show.
  await p.getByTestId('app-session-files').click();
  await expect(p.getByTestId('app-files-send')).toBeVisible();
  await expect(p.getByTestId('app-files-list')).toHaveCount(0);
  expect(await axeViolations(page)).toEqual([]);
});

test('files copied on an rdp desktop are pasted there, whatever older text this computer has, until it copies something new @app', async ({ page, context }) => {
  test.setTimeout(90_000);
  await grantClipboard(context);
  desktop = await xrdpDesktopFor(env('SALSA_E2E_STATE'));
  const { host, target } = desktop;
  await page.goto(appUrl(`targets/${target}`));
  const p = panel(page, target);
  await expect(p.getByTestId('app-session-files')).toBeVisible({ timeout: 30_000 });
  await page.evaluate(() => navigator.clipboard.writeText('old text of here'));
  const file = path.join(host.home, 'piece.txt');
  writeFileSync(file, 'x');
  await copyThere(host, [file]);
  await expect(p.getByTestId('app-copied').filter({ visible: true })).toBeVisible({ timeout: 20_000 });

  const has = () => x11(host, 'xclip', ['-selection', 'clipboard', '-o', '-t', 'TARGETS']).toString();
  await p.locator('.session-stage').click();
  for (let i = 0; i < 2; i++) await page.keyboard.press('Control+v');
  expect((await desktopClipboard(page)).sent).toBe(0);
  expect(has()).toContain('gnome-copied-files');

  // Text copied here since is the newest.
  await p.getByTestId('app-session-files').click();
  await page.evaluate(() => navigator.clipboard.writeText('new text of here'));
  await p.locator('.session-stage').click();
  await page.keyboard.press('Control+v');
  await expect.poll(async () => (await desktopClipboard(page)).sent).toBe(1);
  await expect.poll(() => has().includes('gnome-copied-files'), { timeout: 10_000 }).toBe(false);
});

test('files whose place a text copied there took are pasted after Try again @app', async ({ page, context }) => {
  test.setTimeout(150_000);
  await grantClipboard(context);
  desktop = await xrdpDesktopFor(env('SALSA_E2E_STATE'));
  const { host, target } = desktop;
  await page.goto(appUrl(`targets/${target}`));
  const p = panel(page, target);
  await expect(p.getByTestId('app-session-files')).toBeVisible({ timeout: 30_000 });
  await drop(p.locator('.session-stage'), [['report.csv', 'a,b\n']]);
  const card = p.getByTestId('app-transfer').filter({ visible: true });
  await expect(card).toHaveAttribute('data-state', 'waiting');
  const has = () => x11(host, 'xclip', ['-selection', 'clipboard', '-o', '-t', 'TARGETS']).toString();
  await expect.poll(has, { timeout: 10_000 }).toContain('gnome-copied-files');

  // A text copied there: this computer's clipboard has it too, and the files' row ends in a while.
  const xclip = spawn('xclip', ['-selection', 'clipboard'], { env: xEnv(host.display), stdio: ['pipe', 'ignore', 'ignore'] });
  xclip.stdin.end('copied there');
  await expect.poll(() => page.evaluate(() => navigator.clipboard.readText()), { timeout: 20_000 }).toBe('copied there');
  await expect(card).toHaveAttribute('data-state', 'failed', { timeout: 80_000 });
  await card.getByTestId('app-transfer-retry').click();
  await expect(card).toHaveAttribute('data-state', 'waiting');
  await expect.poll(has, { timeout: 10_000 }).toContain('gnome-copied-files');

  const { sent } = await desktopClipboard(page);
  await p.locator('.session-stage').click();
  for (let i = 0; i < 2; i++) await page.keyboard.press('Control+v');
  expect((await desktopClipboard(page)).sent).toBe(sent);
  expect(has()).toContain('gnome-copied-files');
  await expect.poll(() => pasted(host), { timeout: 20_000 }).toEqual(['report.csv']);
  expect(readFileSync(path.join(host.mount, '.clipboard', 'report.csv'), 'utf8')).toBe('a,b\n');
  await expect(card).toHaveAttribute('data-state', 'done', { timeout: 20_000 });
});

test('an rdp target with file transfers off takes no files and offers none @app', async ({ page }) => {
  test.setTimeout(90_000);
  desktop = await xrdpDesktopFor(env('SALSA_E2E_STATE'), ['--files', 'off']);
  const { host, target } = desktop;
  await page.goto(appUrl(`targets/${target}`));
  const p = panel(page, target);
  await expect(p.getByTestId('app-session-status').filter({ hasText: 'Open' })).toBeVisible({ timeout: 30_000 });
  await expect(p.getByTestId('app-session-files')).toHaveCount(0);
  await drop(p.locator('.session-stage'), [['report.csv', 'a,b']], `Uploads to ${target} are off`);
  await expect(p.getByTestId('app-transfer')).toHaveCount(0);
  const file = path.join(host.home, 'secret.txt');
  writeFileSync(file, 'x');
  await copyThere(host, [file]);
  await p.getByTestId('app-session-menu').click();
  await expect(p.getByTestId('app-session-menu-copy-link')).toBeVisible();
  await expect(p.getByTestId('app-session-menu-upload')).toHaveCount(0);
  await expect(p.getByTestId('app-copied')).toHaveCount(0);
  expect(pasted(host)).toEqual([]);
});

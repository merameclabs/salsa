// Files by a short address, for a VNC desktop that has no other way (`salsa-dev testenv vnc`), on the
// `--dev` server. The remote computer's browser is a real one on the testenv's display, and the
// address is typed there by the app, through the session; its files go both ways, in parts, and
// after a connection that broke. Then the same with curl, and with a browser that runs no script.

import { execFile } from 'node:child_process';
import { createHash, randomBytes } from 'node:crypto';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { promisify } from 'node:util';

import { type Browser, type Download, type Locator, type Page, chromium, expect, test } from '@playwright/test';

import { appUrl, axeViolations, panel } from './app-helpers.ts';
import { type Desktop, REAL_DEVICE_SCALE, desktopFor, env, x11, xEnv } from './desktop-helpers.ts';

// bypassCSP: axe's script, as the a11y specs run it (app-helpers.ts's axeViolations).
test.use({ bypassCSP: true });

let desktop: Desktop | undefined;
let there: Browser | undefined;
let dir = '';
test.beforeEach(() => {
  dir = mkdtempSync(path.join(tmpdir(), 'salsa-link-'));
});
test.afterEach(async () => {
  await there?.close();
  await desktop?.done();
  there = desktop = undefined;
  rmSync(dir, { recursive: true, force: true });
});

const sha256 = (data: Buffer): string => createHash('sha256').update(data).digest('hex');

/** Files of this computer: none of their bytes, one over a piece (256 KiB), and some of several parts. */
function made(): { file: string; name: string; data: Buffer }[] {
  return ([['empty.txt', 0], ['ünï 名 "1".txt', 256 * 1024 + 1], ['big.bin', 20_000_000]] as const).map(([name, size]) => {
    const file = path.join(dir, name);
    const data = randomBytes(size);
    writeFileSync(file, data);
    return { file, name, data };
  });
}

/** Opens `target`'s tab with its Files panel. */
async function open(page: Page, target: string): Promise<Locator> {
  await page.goto(appUrl(`targets/${target}`));
  const p = panel(page, target);
  await p.getByTestId('app-session-files').click({ timeout: 30_000 });
  await expect(p.getByTestId('app-files-send')).toBeVisible({ timeout: 30_000 });
  return p;
}

async function choose(page: Page, button: Locator, files: string[]): Promise<void> {
  const chooser = page.waitForEvent('filechooser');
  await button.click();
  await (await chooser).setFiles(files);
}

const contents = async (download: Download): Promise<string> => sha256(readFileSync(await download.path()));

/** What the remote sent, downloaded by the person. */
async function take(page: Page, p: Locator, name: string): Promise<Download> {
  const offer = p.getByTestId('app-copied').filter({ hasText: name, visible: true }).first();
  const coming = page.waitForEvent('download');
  await offer.getByTestId('app-copied-download').click();
  return coming;
}

test('a vnc desktop with no other way gets files, and sends them, by a short address typed into its own browser @app', async ({ page }) => {
  test.setTimeout(150_000);
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  const { vnc } = desktop;
  there = await chromium.launch({ headless: false, env: xEnv(vnc.display) as Record<string, string>, args: ['--ozone-platform=x11', '--disable-gpu', '--window-position=0,0', `--window-size=${vnc.width},${vnc.height}`] });
  const context = await there.newContext({ ...REAL_DEVICE_SCALE, ignoreHTTPSErrors: true, viewport: null });
  const remote = await context.newPage();

  const p = await open(page, desktop.target);
  const files = made();
  await choose(page, p.getByTestId('app-files-upload'), files.map((f) => f.file));
  const url = (await p.getByTestId('app-files-link-url').filter({ visible: true }).first().textContent())!;
  expect(url).toMatch(/^https?:\/\/[^/]+\/f\/[0-9a-z]{5}-[0-9a-z]{5}$/);
  expect(await axeViolations(page)).toEqual([]);

  // The remote's address bar has the focus, as after a click on it.
  let window = '';
  await expect.poll(() => (window = x11(vnc, 'xdotool', ['search', '--onlyvisible', '--name', 'Chrom'], true).toString().trim().split('\n').at(-1)!)).not.toBe('');
  x11(vnc, 'xdotool', ['windowfocus', '--sync', window, 'key', 'ctrl+l']);
  await p.getByTestId('app-files-link-type').filter({ visible: true }).first().click();
  await page.keyboard.press('Enter');
  await remote.waitForURL(url, { timeout: 30_000 });
  await expect(p.getByTestId('app-files-link').filter({ visible: true }).first()).toHaveAttribute('data-opened', 'true');

  // To it: each file, with its name and its bytes.
  await expect(remote.locator('#files li')).toHaveCount(files.length);
  for (const { name, data } of files) {
    const coming = remote.waitForEvent('download');
    await remote.getByRole('link', { name, exact: true }).click();
    const download = await coming;
    expect(download.suggestedFilename()).toBe(name.replaceAll('"', '_'));
    expect(await contents(download)).toBe(sha256(data));
  }

  // From it: in parts, one of which breaks off.
  let parts = 0;
  await remote.route(/\/send\/\d+\?/, (route) => (++parts === 2 ? route.abort() : route.continue()));
  const back = randomBytes(20_000_000);
  await remote.locator('#picker').setInputFiles({ name: 'scan 1.pdf', mimeType: 'application/pdf', buffer: back });
  await expect(remote.locator('#sent')).toContainText('waiting for the person');
  const download = await take(page, p, 'scan 1.pdf');
  expect(download.suggestedFilename()).toBe('scan 1.pdf');
  expect(await contents(download)).toBe(sha256(back));
  await expect(remote.locator('#sent')).toContainText('sent, 20.0 MB');
  expect(parts).toBeGreaterThan(3);

  // It is this browser's alone, and over when the person closes it.
  const other = await (await there.newContext({ ignoreHTTPSErrors: true })).newPage();
  await other.goto(url);
  await expect(other.locator('h1')).toHaveText('This address is open elsewhere already');
  await p.getByTestId('app-files-link-close').filter({ visible: true }).first().click();
  await expect(remote.locator('#over')).toBeVisible();
});

test('with curl, and in a browser that runs no script, files go by the address too @app', async ({ page, browser }) => {
  test.setTimeout(120_000);
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  const p = await open(page, desktop.target);
  const files = made();
  await choose(page, p.getByTestId('app-files-upload'), files.map((f) => f.file));
  const shown = p.getByTestId('app-files-link-url').filter({ visible: true }).first();
  const url = (await shown.textContent())!;
  const cwd = path.join(dir, 'there');
  mkdirSync(cwd);
  const curl = async (...args: string[]): Promise<string> => (await promisify(execFile)('curl', ['-sSfk', ...args], { cwd, encoding: 'utf8' })).stdout;

  const list = await curl(url);
  for (const { name } of files) expect(list).toContain(name);
  const big = files.at(-1)!;
  const gets = [...list.matchAll(/https?:\S+\/get\/\S+/g)].map((m) => m[0]);
  expect(gets).toHaveLength(files.length);
  // One that broke off goes on.
  await curl('-o', 'big.bin', '-r', '0-4999999', gets.at(-1)!);
  await curl('-o', 'big.bin', '-C', '-', gets.at(-1)!);
  expect(sha256(readFileSync(path.join(cwd, 'big.bin')))).toBe(sha256(big.data));
  const put = curl('-T', 'big.bin', `${url}/`);
  expect(await contents(await take(page, p, 'big.bin'))).toBe(sha256(big.data));
  expect(await put).toContain('Taken: 20000000 bytes.');

  // A new address, for the browser without script.
  await p.getByTestId('app-files-link-close').filter({ visible: true }).first().click();
  await p.getByTestId('app-files-get-link').filter({ visible: true }).first().click();
  await expect(shown).not.toHaveText(url);
  const plain = await (await browser.newContext({ ignoreHTTPSErrors: true, javaScriptEnabled: false })).newPage();
  await plain.goto((await shown.textContent())!);
  await plain.locator('#picker').setInputFiles(files[1]!.file);
  const sent = plain.locator('#go').click();
  const got = await take(page, p, '名');
  expect(await contents(got)).toBe(sha256(files[1]!.data));
  await sent;
  await expect(plain.locator('p')).toContainText('The file was taken');
});

test('an address is over once the page it came from is loaded again, which offers a new one @app', async ({ page, browser }) => {
  test.setTimeout(90_000);
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  const p = await open(page, desktop.target);
  await p.getByTestId('app-files-get-link').click();
  const url = (await p.getByTestId('app-files-link-url').textContent())!;
  const remote = await (await browser.newContext({ ignoreHTTPSErrors: true })).newPage();
  await remote.goto(url);
  await expect(p.getByTestId('app-files-link')).toHaveAttribute('data-opened', 'true');
  await page.reload();
  const after = await open(page, desktop.target);
  await expect(remote.locator('#over')).toBeVisible({ timeout: 15_000 });
  await expect(after.getByTestId('app-files-get-link')).toBeVisible();
  await remote.context().close();
});

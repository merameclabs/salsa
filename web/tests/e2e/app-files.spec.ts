// A person's files in their own terminal session, against the run's test sshd, on the `--dev` server:
// the Files panel (the target's folders, Upload files, a file pressed to download it, several as a ZIP),
// the Session menu's Upload files…, files and folders dropped on the terminal, with axe on the panel;
// a name that is there already; a file over the old 1 GiB limit both ways, in bounded memory; an
// upload through a broken connection, through a reload, and cancelled; a target whose file transfers
// are off, or are turned off mid-session. Each transfer is an audit entry and a mark in the session's
// recording (its cast). The files are in a folder of the test's own, which the sshd's account (this
// machine's user) reaches.

import { execFileSync } from 'node:child_process';
import { createHash, randomBytes } from 'node:crypto';
import { closeSync, createReadStream, ftruncateSync, mkdirSync, mkdtempSync, openSync, readFileSync, readdirSync, realpathSync, rmSync, writeFileSync, writeSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';

import { type Locator, type Page, chromium, expect, test } from '@playwright/test';

import { appUrl, axeViolations, focused, panel, panelOpen, panelStatus } from './app-helpers.ts';
import { type SshTarget, env, salsaCli, sshTargetFor } from './desktop-helpers.ts';
import { salsaUrl } from './helpers.ts';

const SAME_ORIGIN = { 'Sec-Fetch-Site': 'same-origin' };

let target: SshTarget | undefined;
let dir: string | undefined;
test.afterEach(() => {
  target?.done();
  target = undefined;
  if (dir !== undefined) rmSync(dir, { recursive: true, force: true });
  dir = undefined;
});

/** Opens `name`'s tab and waits for its terminal; the session's id. */
async function openTab(page: Page, name: string): Promise<{ p: Locator; session: string }> {
  await page.goto(appUrl(`targets/${name}`));
  const p = panel(page, name);
  await panelOpen(p, 30_000);
  const session = (await panelStatus(p)).session;
  expect(session).not.toBeNull();
  return { p, session: session! };
}

/** Shows the Files panel, at `folder` of the target. */
async function openFiles(p: Locator, folder: string): Promise<void> {
  await p.getByTestId('app-session-files').click();
  await expect(p.getByTestId('app-files-path')).toBeVisible({ timeout: 30_000 });
  await p.getByTestId('app-files-more').click();
  await p.getByTestId('app-files-go-to').click();
  await p.getByTestId('app-files-field').fill(folder);
  await p.getByTestId('app-files-field-submit').click();
  await expect(p.getByTestId('app-files-path')).toHaveAttribute('data-path', folder);
}

/** Chooses `files` (paths on this machine, or a folder's) with the panel's `button`. */
async function choose(page: Page, button: Locator, files: string | string[]): Promise<void> {
  const chooser = page.waitForEvent('filechooser');
  await button.click();
  await (await chooser).setFiles(files);
}

/** The transfer of `name`. */
const row = (p: Locator, name: string): Locator => p.getByTestId('app-transfer').filter({ has: p.page().getByText(name, { exact: true }) }).filter({ visible: true });

/** Drops files made in the page on the terminal: each a name and its text. */
async function dropOn(p: Locator, files: readonly (readonly [string, string])[]): Promise<void> {
  const transfer = await p.page().evaluateHandle((files) => {
    const data = new DataTransfer();
    for (const [name, text] of files) data.items.add(new File([text], name));
    return data;
  }, files);
  const stage = p.locator('.session-stage');
  await stage.dispatchEvent('dragover', { dataTransfer: transfer });
  await expect(p.getByTestId('app-session-drop')).toBeVisible();
  await stage.dispatchEvent('drop', { dataTransfer: transfer });
  await expect(p.getByTestId('app-session-drop')).toHaveCount(0);
}

async function sha256(file: string): Promise<string> {
  const hash = createHash('sha256');
  for await (const piece of createReadStream(file, { highWaterMark: 1024 * 1024 })) hash.update(piece as Buffer);
  return hash.digest('hex');
}

/** A file of `size` bytes, sparse but for some random ones at its start, its middle and its end. */
function sparse(file: string, size: number): void {
  const fd = openSync(file, 'w');
  ftruncateSync(fd, size);
  for (const at of [0, Math.floor(size / 2), size - 4096]) writeSync(fd, randomBytes(4096), 0, 4096, at);
  closeSync(fd);
}

/** The `file.transferred` entries of `session`, oldest first: their details. */
async function transfers(page: Page, session: string): Promise<Record<string, unknown>[]> {
  const got = await page.request.get(`${salsaUrl()}/api/v1/audit?action=file.transferred&subject=${session}&limit=200`, { headers: SAME_ORIGIN });
  expect(got.ok()).toBe(true);
  const items = ((await got.json()) as { items: { detail: Record<string, unknown> }[] }).items;
  return items.map((i) => i.detail).reverse();
}

/** The marks (`m` lines) of recording `id`'s cast. */
async function marks(page: Page, id: string): Promise<string[]> {
  const cast = await page.request.get(`${salsaUrl()}/api/v1/recordings/${id}/cast`, { headers: SAME_ORIGIN });
  if (!cast.ok()) return [];
  return (await cast.text())
    .split('\n')
    .slice(1)
    .filter((line) => line !== '')
    .map((line) => JSON.parse(line) as [number, string, string])
    .filter(([, code]) => code === 'm')
    .map(([, , text]) => text);
}

/** A target on the run's sshd, with a folder of the test's own there and one of what it sends. */
function setUp(name: string, args: string[] = []): { there: string; here: string } {
  target = sshTargetFor(env('SALSA_E2E_STATE'), args, name);
  dir = realpathSync(mkdtempSync(path.join(tmpdir(), 'salsa-files-')));
  const [there, here] = [path.join(dir, 'there'), path.join(dir, 'here')];
  mkdirSync(there);
  mkdirSync(here);
  return { there, here };
}

/** Holds each part of an upload for `ms`, until `off`. */
async function slowly(page: Page, ms: number): Promise<{ off: () => Promise<void>; offsets: number[] }> {
  const offsets: number[] = [];
  await page.route(/\/transfers\/[^/]+\/files\/\d+\?/, async (route) => {
    offsets.push(Number(new URL(route.request().url()).searchParams.get('offset')));
    await new Promise((resolve) => setTimeout(resolve, ms));
    await route.continue().catch(() => {});
  });
  return { offsets, off: () => page.unrouteAll({ behavior: 'ignoreErrors' }) };
}

test('a person uploads and downloads files in an ssh session, from the session menu and by dropping one, each audited and in the recording @app', async ({ browser }) => {
  test.setTimeout(120_000);
  // axe's script needs a context that bypasses the app's CSP.
  const context = await browser.newContext({ ignoreHTTPSErrors: true, bypassCSP: true });
  const page = await context.newPage();
  const { there, here } = setUp('files');
  const { p, session } = await openTab(page, target!.target);

  // The panel opens at the account's home folder, with the focus in it, and goes to another.
  await p.getByTestId('app-session-files').click();
  await expect.poll(() => focused(page)).toBe('app-files-title');
  await p.getByTestId('app-files-close').click();
  await expect.poll(() => focused(page)).toBe('app-session-terminal');
  await openFiles(p, there);
  expect(await axeViolations(page)).toEqual([]);

  // A file chosen goes to the folder shown, and is then in its list. So is one of no bytes, with an odd name.
  const hello = `hello from the browser ${randomBytes(4).toString('hex')}\n`;
  writeFileSync(path.join(here, 'hello.txt'), hello);
  await choose(page, p.getByTestId('app-files-upload'), path.join(here, 'hello.txt'));
  await expect(row(p, 'hello.txt').getByTestId('app-transfer-text')).toHaveText(`Sent to ${there}/hello.txt`, { timeout: 30_000 });
  expect(readFileSync(path.join(there, 'hello.txt'), 'utf8')).toBe(hello);
  const odd = 'ünï 名 \'quoted\' "twice".txt';
  writeFileSync(path.join(here, odd), '');
  await choose(page, p.getByTestId('app-files-upload'), path.join(here, odd));
  await expect(row(p, odd)).toHaveAttribute('data-state', 'done', { timeout: 30_000 });
  await expect(p.getByTestId('app-files-entry')).toHaveCount(2);
  expect(readdirSync(there).sort()).toEqual(['hello.txt', odd].sort());

  // A file pressed is the browser's download, under its name, byte for byte.
  const report = randomBytes(1536 * 1024 + 7);
  writeFileSync(path.join(there, 'report.bin'), report);
  await p.getByTestId('app-files-refresh').click();
  const saved = page.waitForEvent('download');
  await p.getByRole('button', { name: 'Download report.bin' }).click();
  const download = await saved;
  expect(download.suggestedFilename()).toBe('report.bin');
  expect(readFileSync((await download.path())!).equals(report)).toBe(true);
  await expect(row(p, 'report.bin').getByTestId('app-transfer-text')).toHaveText('Saved in your downloads', { timeout: 30_000 });

  // A folder that isn't there: the field says so, and the folder shown stays.
  await p.getByTestId('app-files-more').click();
  await p.getByTestId('app-files-go-to').click();
  await p.getByTestId('app-files-field').fill(path.join(there, 'nothing'));
  await p.getByTestId('app-files-field-submit').click();
  await expect(p.getByTestId('app-files-field-error')).toHaveText('There is no such folder.');
  await page.keyboard.press('Escape');
  await expect(p.getByTestId('app-files-entry')).toHaveCount(3);

  // With the panel hidden, a drop still goes to its folder, and its card shows over the terminal.
  await p.getByTestId('app-files-clear').click();
  await expect(p.getByTestId('app-transfer').filter({ visible: true })).toHaveCount(0);
  await p.getByTestId('app-files-close').click();
  const dropped = `dropped ${randomBytes(4).toString('hex')}\n`;
  await dropOn(p, [['dropped.txt', dropped]]);
  await expect(row(p, 'dropped.txt').getByTestId('app-transfer-text')).toHaveText(`Sent to ${there}/dropped.txt`, { timeout: 30_000 });
  expect(readFileSync(path.join(there, 'dropped.txt'), 'utf8')).toBe(dropped);
  await expect(p.getByTestId('app-files-said')).toHaveText(`dropped.txt: Sent to ${there}/dropped.txt`);
  // Dismiss takes the card away, and gives the focus to the terminal.
  await row(p, 'dropped.txt').getByTestId('app-transfer-dismiss').click();
  await expect(p.getByTestId('app-transfers')).toBeHidden();
  await expect.poll(() => focused(page)).toBe('app-session-terminal');

  // The Session menu's Upload files…, of a name that is there already: nothing is replaced unasked.
  const again = 'hello again\n';
  writeFileSync(path.join(here, 'hello.txt'), again);
  const fromMenu = async () => {
    await p.getByTestId('app-session-menu').click();
    await choose(page, p.getByTestId('app-session-menu-upload'), path.join(here, 'hello.txt'));
  };
  await fromMenu();
  await expect(row(p, 'hello.txt').getByTestId('app-transfer-text')).toHaveText('A file with this name is already there.', { timeout: 30_000 });
  expect(await axeViolations(page)).toEqual([]);
  expect(readFileSync(path.join(there, 'hello.txt'), 'utf8')).toBe(hello);
  await row(p, 'hello.txt').getByTestId('app-transfer-keep-both').click();
  await expect(row(p, 'hello.txt')).toHaveAttribute('data-state', 'done', { timeout: 30_000 });
  const both = readdirSync(there).filter((n) => n.startsWith('hello'));
  expect(both).toHaveLength(2);
  expect(readFileSync(path.join(there, both.find((n) => n !== 'hello.txt')!), 'utf8')).toBe(again);
  await row(p, 'hello.txt').getByTestId('app-transfer-dismiss').click();
  await fromMenu();
  await row(p, 'hello.txt').getByTestId('app-transfer-replace').click({ timeout: 30_000 });
  await expect(row(p, 'hello.txt')).toHaveAttribute('data-state', 'done', { timeout: 30_000 });
  expect(readFileSync(path.join(there, 'hello.txt'), 'utf8')).toBe(again);

  // Audited, each at its end.
  const second = path.join(there, both.find((n) => n !== 'hello.txt')!);
  await expect
    .poll(async () => (await transfers(page, session)).filter((d) => d['outcome'] === 'done').map((d) => [d['direction'], d['path'], d['bytes']]), { timeout: 15_000 })
    .toEqual([
      ['upload', `${there}/hello.txt`, Buffer.byteLength(hello)],
      ['upload', `${there}/${odd}`, 0],
      ['download', `${there}/report.bin`, report.length],
      ['upload', `${there}/dropped.txt`, Buffer.byteLength(dropped)],
      ['upload', second, again.length],
      ['upload', `${there}/hello.txt`, again.length],
    ]);

  // In the recording: a mark for each transfer, once the session has ended.
  await p.getByTestId('app-session-menu').click();
  await p.getByTestId('app-session-close').click();
  await expect
    .poll(async () => (await marks(page, session)).filter((m) => / \(\d+ bytes\)$/.test(m)), { timeout: 30_000 })
    .toEqual([
      `uploaded ${there}/hello.txt (${Buffer.byteLength(hello)} bytes)`,
      `uploaded ${there}/${odd} (0 bytes)`,
      `downloaded ${there}/report.bin (${report.length} bytes)`,
      `uploaded ${there}/dropped.txt (${Buffer.byteLength(dropped)} bytes)`,
      `uploaded ${second} (${again.length} bytes)`,
      `uploaded ${there}/hello.txt (${again.length} bytes)`,
    ]);
  await context.close();
});

test('a folder goes up whole and comes down as one ZIP, and a new folder is made there @app', async ({ page }) => {
  test.setTimeout(120_000);
  const { there, here } = setUp('files-folder');
  const { p } = await openTab(page, target!.target);
  const tree: Record<string, Buffer> = { 'a.txt': Buffer.from('a\n'), 'empty.txt': Buffer.alloc(0), 'deep/er/big.bin': randomBytes(3 * 1024 * 1024 + 1) };
  for (let i = 0; i < 40; i++) tree[`many/${i}.txt`] = Buffer.from(`${i}\n`);
  for (const [name, bytes] of Object.entries(tree)) {
    mkdirSync(path.dirname(path.join(here, 'photos', name)), { recursive: true });
    writeFileSync(path.join(here, 'photos', name), bytes);
  }

  await openFiles(p, there);
  await p.getByTestId('app-files-more').click();
  await p.getByTestId('app-files-new-folder').click();
  await p.getByTestId('app-files-field').fill('inbox');
  await p.getByTestId('app-files-field-submit').click();
  await expect(p.getByTestId('app-files-path')).toHaveAttribute('data-path', path.join(there, 'inbox'));

  await p.getByTestId('app-files-more').click();
  await choose(page, p.getByTestId('app-files-upload-folder'), path.join(here, 'photos'));
  await expect(row(p, 'photos (43 files)')).toHaveAttribute('data-state', 'done', { timeout: 60_000 });
  for (const [name, bytes] of Object.entries(tree)) expect(readFileSync(path.join(there, 'inbox', 'photos', name)).equals(bytes), name).toBe(true);

  // The folder opens, and back by the path; ticked, it comes down as a ZIP that holds it all.
  await p.getByRole('button', { name: 'Open photos' }).click();
  await expect(p.getByTestId('app-files-entry')).toHaveCount(4);
  await p.getByTestId('app-files-path').getByRole('button', { name: 'inbox' }).click();
  await p.getByRole('checkbox', { name: 'Select photos' }).check();
  const saved = page.waitForEvent('download');
  await p.getByTestId('app-files-download').click();
  const download = await saved;
  expect(download.suggestedFilename()).toMatch(/\.zip$/);
  const out = path.join(here, 'out');
  mkdirSync(out);
  execFileSync('python3', ['-I', '-m', 'zipfile', '-e', (await download.path())!, out]);
  for (const [name, bytes] of Object.entries(tree)) expect(readFileSync(path.join(out, 'photos', name)).equals(bytes), name).toBe(true);
});

test('one name that is there already stops that file alone, and the answer is for it alone @app', async ({ page }) => {
  test.setTimeout(90_000);
  const { there, here } = setUp('files-clash');
  writeFileSync(path.join(there, 'c2.txt'), 'theirs');
  const movie = randomBytes(20_000_000);
  const files = [['movie.bin', movie], ['c2.txt', 'mine'], ['movie2.bin', movie], ['new.txt', 'new']] as const;
  for (const [name, data] of files) writeFileSync(path.join(here, name), data);
  const { p } = await openTab(page, target!.target);
  await openFiles(p, there);
  await choose(page, p.getByTestId('app-files-upload'), files.map(([name]) => path.join(here, name)));
  const sent = p.getByTestId('app-transfer').filter({ visible: true });
  await expect(sent.getByTestId('app-transfer-text')).toHaveText('c2.txt is already there. The others were sent.', { timeout: 30_000 });
  for (const name of ['movie.bin', 'movie2.bin']) expect(readFileSync(path.join(there, name)).equals(movie)).toBe(true);
  expect(readFileSync(path.join(there, 'c2.txt'), 'utf8')).toBe('theirs');

  await sent.getByTestId('app-transfer-keep-both').click();
  await expect(sent).toHaveAttribute('data-state', 'done');
  await expect(sent.getByTestId('app-transfer-text')).toContainText('Sent to', { timeout: 30_000 });
  expect(readdirSync(there).sort()).toEqual(['c2 (1).txt', 'c2.txt', 'movie.bin', 'movie2.bin', 'new.txt']);
  expect(readFileSync(path.join(there, 'c2 (1).txt'), 'utf8')).toBe('mine');
});

test('a target with file transfers off refuses an upload and a download, saying so, and audits each @app', async ({ page }) => {
  test.setTimeout(90_000);
  setUp('files-off', ['--files', 'off']);
  writeFileSync(path.join(dir!, 'secret.txt'), 'kept\n');
  const { p, session } = await openTab(page, target!.target);

  // There is no Files panel, and the Session menu offers neither; a file dragged over the terminal is told uploads are off, and
  // its drop uploads nothing.
  await expect(p.getByTestId('app-session-files')).toHaveCount(0);
  await p.getByTestId('app-session-menu').click();
  await expect(p.getByTestId('app-session-menu-copy-link')).toBeVisible();
  await expect(p.getByTestId('app-session-menu-upload')).toHaveCount(0);
  await expect(p.getByTestId('app-session-menu-download')).toHaveCount(0);
  await page.keyboard.press('Escape');
  const transfer = await page.evaluateHandle(() => {
    const data = new DataTransfer();
    data.items.add(new File(['no\n'], 'in.txt', { type: 'text/plain' }));
    return data;
  });
  const stage = p.locator('.session-stage');
  await stage.dispatchEvent('dragover', { dataTransfer: transfer });
  await expect(p.getByTestId('app-session-drop')).toHaveText(`Uploads to ${target!.target} are off`);
  await stage.dispatchEvent('drop', { dataTransfer: transfer });
  await expect(p.getByTestId('app-session-drop')).toHaveCount(0);
  await expect(p.getByTestId('app-transfer')).toHaveCount(0);

  // The server refuses both all the same, saying why, and audits each.
  const url = (file: string) => `${salsaUrl()}/api/v1/live-sessions/${session}/file?path=${encodeURIComponent(path.join(dir!, file))}`;
  const up = await page.request.post(url('in.txt'), { headers: SAME_ORIGIN, data: Buffer.from('no\n') });
  expect([up.status(), ((await up.json()) as { detail: string }).detail]).toEqual([403, `file transfers on ${target!.target} are off`]);
  const down = await page.request.get(url('secret.txt'), { headers: SAME_ORIGIN });
  expect([down.status(), ((await down.json()) as { detail: string }).detail]).toEqual([403, `file transfers on ${target!.target} are off`]);
  expect(() => readFileSync(path.join(dir!, 'in.txt'))).toThrow();
  await expect
    .poll(async () => (await transfers(page, session)).map((d) => [d['direction'], d['outcome'], d['reason']]), { timeout: 15_000 })
    .toEqual([
      ['upload', 'refused', 'forbidden'],
      ['download', 'refused', 'forbidden'],
    ]);
});

test('an upload the target refuses mid-session says so, and is audited once @app', async ({ page }) => {
  // The setting is read at each transfer: the panel offers what the target allowed when it was asked.
  test.setTimeout(90_000);
  const { there, here } = setUp('files-change');
  const { p, session } = await openTab(page, target!.target);
  await openFiles(p, there);
  const s = target!.sshd;
  const replaced = salsaCli(
    ['target', 'add', target!.target, '--kind', 'ssh', '--host', '127.0.0.1', '--port', String(s.port), '--user', s.user, '--host-key', s.host_key_sha256, '--files', 'download', '--replace'],
    target!.state,
  );
  expect(replaced.status, replaced.stderr).toBe(0);
  writeFileSync(path.join(here, 'big.bin'), randomBytes(16 * 1024 * 1024));
  await choose(page, p.getByTestId('app-files-upload'), path.join(here, 'big.bin'));
  await expect(row(p, 'big.bin').getByTestId('app-transfer-text')).toHaveText(new RegExp(`uploads to ${target!.target} are off`, 'i'), { timeout: 30_000 });
  expect(readdirSync(there)).toEqual([]);
  await expect.poll(async () => (await transfers(page, session)).map((d) => [d['direction'], d['outcome'], d['reason']]), { timeout: 15_000 }).toEqual([['upload', 'refused', 'forbidden']]);
});

test('files dropped together all arrive, more than go at a time @app', async ({ page }) => {
  test.setTimeout(90_000);
  const { there } = setUp('files-many');
  const { p } = await openTab(page, target!.target);
  await openFiles(p, there);
  const files = Array.from({ length: 12 }, (_, i) => [`part${i}.txt`, String(i).repeat(300_000)] as const);
  await dropOn(p, files);
  await expect(row(p, 'part0.txt and 11 more')).toHaveAttribute('data-state', 'done', { timeout: 60_000 });
  for (const [name, text] of files) expect(readFileSync(path.join(there, name), 'utf8') === text, name).toBe(true);
  await expect(p.getByTestId('app-files-entry')).toHaveCount(12);
});

/** The memory of this browser's every process, in MiB (Linux). */
function browserMiB(pid: number): number {
  const parents = new Map<number, number>();
  for (const name of readdirSync('/proc')) {
    if (!/^\d+$/.test(name)) continue;
    try {
      parents.set(Number(name), Number(/\) \S (\d+)/.exec(readFileSync(`/proc/${name}/stat`, 'utf8'))![1]));
    } catch {
      // Ended meanwhile.
    }
  }
  const mine = (at: number): boolean => at === pid || (parents.has(at) && at > 1 && mine(parents.get(at)!));
  let kib = 0;
  for (const at of parents.keys()) {
    if (!mine(at)) continue;
    try {
      // (Anonymous memory: what a process holds, not the files it maps.)
      kib += Number(/RssAnon:\s+(\d+)/.exec(readFileSync(`/proc/${at}/status`, 'utf8'))?.[1] ?? 0);
    } catch {
      // Ended meanwhile.
    }
  }
  return kib / 1024;
}

test('a file larger than one request or the page’s memory goes both ways whole, in bounded memory @app', async () => {
  const GIB = Number(process.env['SALSA_E2E_FILE_GIB'] ?? 1.1);
  test.setTimeout(300_000 * Math.max(1, GIB));
  const { there, here } = setUp('files-big');
  // A browser of its own, whose memory is this page's.
  const browser = await chromium.launch();
  try {
    const cdp = await browser.newBrowserCDPSession();
    const { processInfo } = (await cdp.send('SystemInfo.getProcessInfo')) as { processInfo: { id: number; type: string }[] };
    const pid = processInfo.find((i) => i.type === 'browser')!.id;
    const page = await (await browser.newContext({ ignoreHTTPSErrors: true })).newPage();
    const { p } = await openTab(page, target!.target);
    await openFiles(p, there);
    const file = path.join(here, 'disk.img');
    sparse(file, Math.round(GIB * 1024 ** 3));
    const wanted = await sha256(file);

    const before = browserMiB(pid);
    let most = before;
    const watch = setInterval(() => {
      most = Math.max(most, browserMiB(pid));
    }, 500);
    const took: number[] = [performance.now()];
    const lap = () => took.push(performance.now());
    try {
      await choose(page, p.getByTestId('app-files-upload'), file);
      await expect(row(p, 'disk.img')).toHaveAttribute('data-state', 'done', { timeout: 240_000 * Math.max(1, GIB) });
      lap();
      expect(await sha256(path.join(there, 'disk.img'))).toBe(wanted);
      lap();
      await p.getByTestId('app-files-clear').click();
      const saved = page.waitForEvent('download');
      await p.getByRole('button', { name: 'Download disk.img' }).click();
      const at = (await (await saved).path())!;
      lap();
      expect(await sha256(at)).toBe(wanted);
    } finally {
      clearInterval(watch);
    }
    const seconds = (from: number) => Math.round((took[from + 1]! - took[from]!) / 1000);
    console.log(`files-big: ${GIB} GiB, ${seconds(0)} s up, ${seconds(2)} s down, the browser's memory ${Math.round(before)} MiB before, ${Math.round(most)} MiB at most`);
    expect(most - before).toBeLessThan(400);
  } finally {
    await browser.close();
  }
});

test('an upload goes on after the connection breaks, and a cancelled one leaves nothing there @app', async ({ page }) => {
  test.setTimeout(120_000);
  const { there, here } = setUp('files-broken');
  const { p } = await openTab(page, target!.target);
  await openFiles(p, there);
  const bytes = randomBytes(40 * 1024 * 1024);
  writeFileSync(path.join(here, 'video.bin'), bytes);
  const slow = await slowly(page, 300);
  await choose(page, p.getByTestId('app-files-upload'), path.join(here, 'video.bin'));
  await expect.poll(() => slow.offsets.length, { timeout: 30_000 }).toBeGreaterThan(3);
  await slow.off();
  await page.route(/\/transfers\//, (route) => route.abort('connectionreset'));
  await expect(row(p, 'video.bin')).toHaveAttribute('data-state', 'retrying', { timeout: 30_000 });
  await page.unrouteAll({ behavior: 'ignoreErrors' });
  await expect(row(p, 'video.bin')).toHaveAttribute('data-state', 'done', { timeout: 60_000 });
  expect(readFileSync(path.join(there, 'video.bin')).equals(bytes)).toBe(true);
  await p.getByTestId('app-files-clear').click();

  // Paused, it stays where it is; cancelled, nothing of it is left.
  const held = await slowly(page, 300);
  writeFileSync(path.join(here, 'other.bin'), bytes);
  await choose(page, p.getByTestId('app-files-upload'), path.join(here, 'other.bin'));
  await expect.poll(() => held.offsets.length, { timeout: 30_000 }).toBeGreaterThan(3);
  await row(p, 'other.bin').getByTestId('app-transfer-pause').click();
  await expect(row(p, 'other.bin').getByTestId('app-transfer-text')).toHaveText(/^Paused\. .* of 42 MB$/);
  await row(p, 'other.bin').getByTestId('app-transfer-resume').click();
  await expect(row(p, 'other.bin')).toHaveAttribute('data-state', 'going');
  await row(p, 'other.bin').getByTestId('app-transfer-cancel').click();
  await expect(row(p, 'other.bin').getByTestId('app-transfer-text')).toHaveText('Cancelled');
  await held.off();
  await expect.poll(() => readdirSync(there), { timeout: 30_000 }).toEqual(['video.bin']);
});

test('an upload goes on after the page is loaded again, with the same file chosen @app', async ({ page }) => {
  test.setTimeout(120_000);
  const { there, here } = setUp('files-reload');
  const { p } = await openTab(page, target!.target);
  await openFiles(p, there);
  const bytes = randomBytes(40 * 1024 * 1024);
  writeFileSync(path.join(here, 'video.bin'), bytes);
  writeFileSync(path.join(here, 'not-it.bin'), 'x');
  const slow = await slowly(page, 300);
  await choose(page, p.getByTestId('app-files-upload'), path.join(here, 'video.bin'));
  await expect.poll(() => slow.offsets.length, { timeout: 30_000 }).toBeGreaterThan(5);
  // The browser asks first.
  const asked = page.waitForEvent('dialog');
  const reload = page.reload();
  const dialog = await asked;
  expect(dialog.type()).toBe('beforeunload');
  await dialog.accept();
  await reload;
  await slow.off();

  const after = panel(page, target!.target);
  await panelOpen(after, 30_000);
  const stranded = row(after, 'video.bin');
  await expect(stranded).toHaveAttribute('data-state', 'stranded', { timeout: 30_000 });
  await choose(page, stranded.getByTestId('app-transfer-give'), path.join(here, 'not-it.bin'));
  await expect(stranded.getByTestId('app-transfer-text')).toHaveText('That isn’t the same file. Choose video.bin as it was.');
  const offsets: number[] = [];
  page.on('request', (r) => {
    if (r.url().includes('?offset=')) offsets.push(Number(new URL(r.url()).searchParams.get('offset')));
  });
  await choose(page, stranded.getByTestId('app-transfer-give'), path.join(here, 'video.bin'));
  await expect(stranded).toHaveAttribute('data-state', 'done', { timeout: 60_000 });
  expect(Math.min(...offsets)).toBeGreaterThan(0);
  expect(readFileSync(path.join(there, 'video.bin')).equals(bytes)).toBe(true);
});

test('a session that ends says so of its upload, and the Files panel has the folder of the one reopened @app', async ({ page }) => {
  test.setTimeout(90_000);
  const { there, here } = setUp('files-reopen');
  const { p } = await openTab(page, target!.target);
  await openFiles(p, there);
  writeFileSync(path.join(here, 'video.bin'), randomBytes(8 * 1024 * 1024));
  const slow = await slowly(page, 1000);
  await choose(page, p.getByTestId('app-files-upload'), path.join(here, 'video.bin'));
  await expect.poll(() => slow.offsets.length, { timeout: 30_000 }).toBeGreaterThan(0);
  await p.getByTestId('app-session-terminal').click();
  await page.keyboard.type('exit\n');
  const reopen = p.getByRole('button', { name: 'Reopen' });
  await expect(reopen).toBeVisible({ timeout: 15_000 });
  await slow.off();
  await expect(row(p, 'video.bin').getByTestId('app-transfer-text')).toHaveText('The session ended before it was done.');
  await expect(p.getByTestId('app-files')).toHaveCount(0);

  await reopen.click();
  await expect(p.getByTestId('app-files-path')).toBeVisible({ timeout: 30_000 });
  await expect(p.getByTestId('app-files-error')).toBeHidden();
  await expect(p.getByTestId('app-files-upload')).toBeEnabled();
});

// A person's files in their own terminal session, against the run's test sshd,
// on the `--dev` server: the Session menu's Upload a file… and Download a file…, a file dropped on
// the terminal (into the folder the tab's last upload named), each transfer's row, with axe on the
// dialog; a target whose file transfers are off offers neither and refuses both, saying so, and
// one whose setting changes mid-session refuses an upload of many megabytes with its reason; six
// files dropped at once go four at a time; and each transfer is an audit entry and a mark in the
// session's recording (its cast). The files are in a folder of the
// test's own, which the sshd's account (this machine's user) reaches.

import { randomBytes } from 'node:crypto';
import { mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';

import { type Locator, type Page, expect, test } from '@playwright/test';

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

/** Opens the Session menu's `item` dialog. */
async function choose(page: Page, p: Locator, item: 'upload' | 'download'): Promise<void> {
  await p.getByTestId('app-session-menu').click();
  await p.getByTestId(`app-session-menu-${item}`).click();
  await expect(page.getByTestId('app-files')).toBeVisible();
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

test('a person uploads and downloads files in an ssh session, from the session menu and by dropping one, each audited and in the recording @app', async ({ browser }) => {
  test.setTimeout(120_000);
  // axe's script needs a context that bypasses the app's CSP.
  const context = await browser.newContext({ ignoreHTTPSErrors: true, bypassCSP: true });
  const page = await context.newPage();
  target = sshTargetFor(env('SALSA_E2E_STATE'), [], 'files');
  dir = realpathSync(mkdtempSync(path.join(tmpdir(), 'salsa-files-')));
  const { p, session } = await openTab(page, target.target);
  const rows = p.getByTestId('app-transfer-text');

  // Upload a file…: the dialog, with no axe violation; a file into the test's folder.
  await choose(page, p, 'upload');
  await expect(page.getByTestId('app-files-title')).toHaveText(`Upload a file to ${target.target}`);
  expect(await axeViolations(page)).toEqual([]);
  // Upload with no file chosen says so, in the dialog.
  await page.getByTestId('app-files-submit').click();
  await expect(page.getByTestId('app-files-error')).toHaveText('Choose a file to upload.');
  await expect.poll(() => focused(page)).toBe('app-files-file');
  const hello = `hello from the browser ${randomBytes(4).toString('hex')}\n`;
  await page.getByTestId('app-files-file').setInputFiles({ name: 'hello.txt', mimeType: 'text/plain', buffer: Buffer.from(hello) });
  await page.getByTestId('app-files-folder').fill(dir);
  await page.getByTestId('app-files-submit').click();
  await expect(page.getByTestId('app-files')).toBeHidden();
  await expect(rows.first()).toHaveText(`Uploaded hello.txt to ${dir}/hello.txt`, { timeout: 30_000 });
  expect(readFileSync(path.join(dir, 'hello.txt'), 'utf8')).toBe(hello);
  // The focus is back on the terminal.
  await expect.poll(() => focused(page)).toBe('app-session-terminal');

  // Download a file…: 1.5 MiB, several pieces; saved under its name, byte for byte.
  const report = randomBytes(1536 * 1024 + 7);
  writeFileSync(path.join(dir, 'report.bin'), report);
  await choose(page, p, 'download');
  await expect(page.getByTestId('app-files-title')).toHaveText(`Download a file from ${target.target}`);
  expect(await axeViolations(page)).toEqual([]);
  await page.getByTestId('app-files-path').fill(path.join(dir, 'report.bin'));
  const saved = page.waitForEvent('download');
  await page.getByTestId('app-files-submit').click();
  const download = await saved;
  expect(download.suggestedFilename()).toBe('report.bin');
  expect(readFileSync((await download.path())!).equals(report)).toBe(true);
  await expect(rows.nth(1)).toHaveText('Downloaded report.bin', { timeout: 30_000 });

  // A missing file: its row says why.
  await choose(page, p, 'download');
  await page.getByTestId('app-files-path').fill(path.join(dir, 'nothing.txt'));
  await page.getByTestId('app-files-submit').click();
  await expect(rows.nth(2)).toHaveText(`Download of nothing.txt failed: ${dir}/nothing.txt doesn't exist`, { timeout: 30_000 });

  // A file dropped on the terminal goes to the folder the dialog named.
  const dropped = `dropped ${randomBytes(4).toString('hex')}\n`;
  const transfer = await page.evaluateHandle((text) => {
    const data = new DataTransfer();
    data.items.add(new File([text], 'dropped.txt', { type: 'text/plain' }));
    return data;
  }, dropped);
  const stage = p.locator('.session-stage');
  await stage.dispatchEvent('dragover', { dataTransfer: transfer });
  await expect(p.getByTestId('app-session-drop')).toHaveText(`Drop files to upload them to ${dir} on ${target.target}`);
  await stage.dispatchEvent('drop', { dataTransfer: transfer });
  await expect(rows.nth(3)).toHaveText(`Uploaded dropped.txt to ${dir}/dropped.txt`, { timeout: 30_000 });
  expect(readFileSync(path.join(dir, 'dropped.txt'), 'utf8')).toBe(dropped);
  await expect(p.getByTestId('app-session-drop')).toHaveCount(0);

  // Dismiss takes a row away, and gives the focus back to the terminal.
  await p.getByTestId('app-transfer-dismiss').first().click();
  await expect(p.getByTestId('app-transfer')).toHaveCount(3);
  await expect.poll(() => focused(page)).toBe('app-session-terminal');

  // Audited, each at its end.
  await expect
    .poll(async () => (await transfers(page, session)).map((d) => [d['direction'], d['path'], d['outcome'], d['bytes']]), { timeout: 15_000 })
    .toEqual([
      ['upload', `${dir}/hello.txt`, 'done', Buffer.byteLength(hello)],
      ['download', `${dir}/report.bin`, 'done', report.length],
      ['download', path.join(dir, 'nothing.txt'), 'failed', 0],
      ['upload', `${dir}/dropped.txt`, 'done', Buffer.byteLength(dropped)],
    ]);

  // In the recording: a mark for each transfer the target opened, once the session has ended.
  await p.getByTestId('app-session-menu').click();
  await p.getByTestId('app-session-close').click();
  await expect
    .poll(() => marks(page, session), { timeout: 30_000 })
    .toEqual([
      `uploaded ${dir}/hello.txt (${Buffer.byteLength(hello)} bytes)`,
      `downloaded ${dir}/report.bin (${report.length} bytes)`,
      `uploaded ${dir}/dropped.txt (${Buffer.byteLength(dropped)} bytes)`,
    ]);
  await context.close();
});

test('a target with file transfers off refuses an upload and a download, saying so, and audits each @app', async ({ page }) => {
  test.setTimeout(90_000);
  target = sshTargetFor(env('SALSA_E2E_STATE'), ['--files', 'off'], 'files-off');
  dir = realpathSync(mkdtempSync(path.join(tmpdir(), 'salsa-files-')));
  writeFileSync(path.join(dir, 'secret.txt'), 'kept\n');
  const { p, session } = await openTab(page, target.target);

  // The Session menu offers neither; a file dragged over the terminal is told uploads are off, and
  // its drop uploads nothing.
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
  await expect(p.getByTestId('app-session-drop')).toHaveText(`Uploads to ${target.target} are off`);
  await stage.dispatchEvent('drop', { dataTransfer: transfer });
  await expect(p.getByTestId('app-session-drop')).toHaveCount(0);
  await expect(p.getByTestId('app-transfer')).toHaveCount(0);

  // The server refuses both all the same, saying why, and audits each.
  const url = (file: string) => `${salsaUrl()}/api/v1/live-sessions/${session}/file?path=${encodeURIComponent(path.join(dir!, file))}`;
  const up = await page.request.post(url('in.txt'), { headers: SAME_ORIGIN, data: Buffer.from('no\n') });
  expect([up.status(), ((await up.json()) as { detail: string }).detail]).toEqual([403, `file transfers on ${target.target} are off`]);
  const down = await page.request.get(url('secret.txt'), { headers: SAME_ORIGIN });
  expect([down.status(), ((await down.json()) as { detail: string }).detail]).toEqual([403, `file transfers on ${target.target} are off`]);
  expect(() => readFileSync(path.join(dir!, 'in.txt'))).toThrow();
  await expect
    .poll(async () => (await transfers(page, session)).map((d) => [d['direction'], d['outcome'], d['reason']]), { timeout: 15_000 })
    .toEqual([
      ['upload', 'refused', 'forbidden'],
      ['download', 'refused', 'forbidden'],
    ]);
});

test('an upload of many megabytes that the target refuses mid-session says why, and is audited once @app', async ({ page }) => {
  // The setting is read at each transfer: the menu offers what the target allowed when the tab
  // opened. The server answers once it has read the whole body, so that the browser, still
  // sending it, doesn't lose the answer (nor send it again).
  test.setTimeout(90_000);
  target = sshTargetFor(env('SALSA_E2E_STATE'), [], 'files-change');
  dir = realpathSync(mkdtempSync(path.join(tmpdir(), 'salsa-files-')));
  const { p, session } = await openTab(page, target.target);
  const s = target.sshd;
  const replaced = salsaCli(
    ['target', 'add', target.target, '--kind', 'ssh', '--host', '127.0.0.1', '--port', String(s.port), '--user', s.user, '--host-key', s.host_key_sha256, '--files', 'download', '--replace'],
    target.state,
  );
  expect(replaced.status, replaced.stderr).toBe(0);

  await choose(page, p, 'upload');
  await page.getByTestId('app-files-file').setInputFiles({ name: 'big.bin', mimeType: 'application/octet-stream', buffer: randomBytes(16 * 1024 * 1024) });
  await page.getByTestId('app-files-folder').fill(dir);
  await page.getByTestId('app-files-submit').click();
  await expect(p.getByTestId('app-transfer-text')).toHaveText([`Upload of big.bin failed: uploads to ${target.target} are off: it allows downloads alone`], { timeout: 30_000 });
  expect(() => readFileSync(path.join(dir!, 'big.bin'))).toThrow();
  await expect
    .poll(async () => (await transfers(page, session)).map((d) => [d['direction'], d['path'], d['outcome'], d['reason']]), { timeout: 15_000 })
    .toEqual([['upload', path.join(dir, 'big.bin'), 'refused', 'forbidden']]);
});

test('six files dropped at once all arrive: four go at a time, the rest wait their turn; one over 1 GiB fails unsent @app', async ({ page }) => {
  test.setTimeout(90_000);
  target = sshTargetFor(env('SALSA_E2E_STATE'), [], 'files-queue');
  dir = realpathSync(mkdtempSync(path.join(tmpdir(), 'salsa-files-')));
  const { p, session } = await openTab(page, target.target);
  // The dialog names the folder a drop goes to.
  await choose(page, p, 'upload');
  await page.getByTestId('app-files-folder').fill(dir);
  await page.getByTestId('app-files-cancel').click();
  const names = [1, 2, 3, 4, 5, 6].map((n) => `part${n}.bin`);
  const transfer = await page.evaluateHandle((names) => {
    const data = new DataTransfer();
    for (const name of names) data.items.add(new File([new Uint8Array(4 * 1024 * 1024).fill(name.charCodeAt(4))], name));
    // A file that says it is over the limit: the app refuses it without sending it.
    const huge = new File(['x'], 'huge.bin');
    Object.defineProperty(huge, 'size', { value: 1024 * 1024 * 1024 + 1 });
    data.items.add(huge);
    return data;
  }, names);
  const stage = p.locator('.session-stage');
  await stage.dispatchEvent('dragover', { dataTransfer: transfer });
  await stage.dispatchEvent('drop', { dataTransfer: transfer });
  await expect(p.getByTestId('app-transfer-text')).toHaveText(
    [...names.map((n) => `Uploaded ${n} to ${dir}/${n}`), 'Upload of huge.bin failed: it is over 1 GiB, the most one transfer moves'],
    { timeout: 60_000 },
  );
  expect(() => readFileSync(path.join(dir!, 'huge.bin'))).toThrow();
  for (const n of names) expect(readFileSync(path.join(dir, n)).length).toBe(4 * 1024 * 1024);
  // None refused as busy: each audited as done; the huge one never reached the server.
  await expect
    .poll(async () => (await transfers(page, session)).map((d) => [d['outcome'], d['reason']]), { timeout: 15_000 })
    .toEqual(names.map(() => ['done', null]));
});

// The clipboard's DLP webhook in the app: with `[dlp]`, each paste the target's
// policy lets through goes to the desktop only when the operator's webhook allows it. A paste the
// webhook denies, and one while the webhook is down (it fails closed), is refused: the person sees
// the toast that says so, the desktop's clipboard keeps what it had, and the audit log has a
// `clipboard.blocked` entry with the reason `dlp` and the HMAC of the text, never the text.
//
// `[dlp]` is the whole server's, so the spec has a `--dev` server of its own, with a vnc testenv
// for its target and a stand-in webhook over HTTPS (a test CA's certificate, `salsa-dev testenv
// cert`) that denies a paste holding `dlpdeny`. Each test opens a session of its own: the edge's
// notices and its audit of a refusal are limited per session.

import { type ChildProcess, execFileSync, spawn, spawnSync } from 'node:child_process';
import { randomBytes } from 'node:crypto';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import https from 'node:https';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { createInterface } from 'node:readline';

import { type BrowserContext, type Page, expect, test } from '@playwright/test';

import { clickXterm, openDesktop } from './desktop-app-helpers.ts';
import { type Vnc, env, grantClipboard, setLocalClipboard, startVnc, stopVnc, xGet } from './desktop-helpers.ts';
import { webRoot } from './web-root.ts';

test.use({ viewport: { width: 1400, height: 1300 } });

/** The stand-in webhook: its URL, the CA its certificate chains to, what it was sent, and its end. */
interface Webhook {
  readonly url: string;
  readonly caFile: string;
  readonly bodies: { formats: { format: string; content?: string }[] }[];
  close(): Promise<void>;
}

/** An HTTPS webhook on loopback that allows each transfer, unless its content holds `dlpdeny`. */
async function webhook(dir: string): Promise<Webhook> {
  const cert = JSON.parse(
    execFileSync(env('SALSA_E2E_DEV_BIN'), ['testenv', 'cert', '--dir', path.join(dir, 'dlp'), '--name', 'localhost', '--ip', '127.0.0.1']).toString(),
  ) as { cert_file: string; key_file: string; ca_file: string };
  const bodies: Webhook['bodies'] = [];
  const server = https.createServer({ cert: readFileSync(cert.cert_file), key: readFileSync(cert.key_file) }, (req, res) => {
    const chunks: Buffer[] = [];
    req.on('data', (c: Buffer) => chunks.push(c));
    req.on('end', () => {
      const body = Buffer.concat(chunks).toString();
      bodies.push(JSON.parse(body) as Webhook['bodies'][number]);
      res.writeHead(200, { 'content-type': 'application/json' });
      res.end(JSON.stringify({ allow: !body.includes('dlpdeny') }));
    });
  });
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  const address = server.address();
  if (address === null || typeof address === 'string') throw new Error('the webhook has no port');
  return {
    url: `https://127.0.0.1:${address.port}/dlp`,
    caFile: cert.ca_file,
    bodies,
    close: () =>
      new Promise<void>((resolve) => {
        server.closeAllConnections();
        server.close(() => resolve());
      }),
  };
}

/** `salsa serve --dev` with `config` on `state`, once it listens: the process and its URL. */
async function serve(state: string, config: string): Promise<{ child: ChildProcess; url: string }> {
  const child = spawn(
    env('SALSA_E2E_BIN'),
    ['serve', '--dev', '--listen', '127.0.0.1:0', '--state-dir', state, '--web-root', webRoot(), '--config', config],
    { stdio: ['ignore', 'pipe', 'inherit'], env: { ...process.env, RUST_LOG: process.env['RUST_LOG'] ?? 'error' } },
  );
  const lines = createInterface({ input: child.stdout! });
  const first = await new Promise<string>((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error('salsa serve wrote no line within 30 s')), 30_000);
    lines.once('line', (l) => {
      clearTimeout(timer);
      resolve(l);
    });
    child.once('exit', (code) => reject(new Error(`salsa serve exited (${code}) before it listened`)));
  });
  child.removeAllListeners('exit');
  // Keep reading, so that a full pipe never blocks it.
  lines.on('line', () => {});
  const line = JSON.parse(first) as { event?: string; url?: string };
  if (line.event !== 'listening' || typeof line.url !== 'string') throw new Error(`unexpected startup line: ${first}`);
  return { child, url: line.url };
}

let server: ChildProcess | null = null;
let hook: Webhook | null = null;
let vnc: Vnc | null = null;
let dir = '';

test.afterEach(async () => {
  if (server !== null && server.exitCode === null && server.signalCode === null) {
    const gone = new Promise<void>((resolve) => server!.once('exit', () => resolve()));
    server.kill('SIGTERM');
    await gone;
  }
  server = null;
  await hook?.close();
  hook = null;
  if (vnc !== null) await stopVnc(vnc);
  vnc = null;
  if (dir) rmSync(dir, { recursive: true, force: true });
  dir = '';
});

/** A server whose `[dlp]` is the stand-in's, with the vnc target `desk`; the desktop opened. */
async function start(page: Page, context: BrowserContext): Promise<{ url: string; state: string }> {
  dir = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-dlp-'));
  hook = await webhook(dir);
  vnc = await startVnc();
  const state = path.join(dir, 'state');
  const config = path.join(dir, 'salsa.toml');
  writeFileSync(
    config,
    ['[dlp]', `url = ${JSON.stringify(hook.url)}`, `ca_file = ${JSON.stringify(hook.caFile)}`, 'timeout_ms = 2000', '',
      '[[target]]', 'name = "desk"', 'kind = "vnc"', 'host = "127.0.0.1"', `port = ${vnc.port}`, ''].join('\n'),
  );
  const started = await serve(state, config);
  server = started.child;
  await grantClipboard(context, started.url);
  await openDesktop(page, 'desk', undefined, '', started.url);
  await clickXterm(page);
  return { url: started.url, state };
}

/** A text no other paste uses: letters and digits. */
function token(label: string): string {
  return `${label}${randomBytes(5).toString('hex')}`;
}

/** The session's clipboard toast. */
const notice = (page: Page) => page.locator('[data-testid="app-toast"][data-kind="clipboard_to_remote"]:visible');

/** The server's clipboard entries, from `salsa audit list`. */
function clipboardEntries(state: string): { action: string; detail: Record<string, unknown> }[] {
  const out = spawnSync(env('SALSA_E2E_BIN'), ['audit', 'list', '--limit', '0', '--json', '--state-dir', state]);
  if (out.status !== 0) return [];
  const all = (JSON.parse(out.stdout.toString()) as { entries: { action: string; detail: Record<string, unknown> }[] }).entries;
  return all.filter((e) => e.action.startsWith('clipboard.'));
}

const REFUSED = 'Blocked: the data-loss check didn’t allow this paste';

test('a paste the DLP webhook denies is refused and named, and one it allows crosses', async ({ page, context }) => {
  test.setTimeout(90_000);
  const { state } = await start(page, context);

  const allowed = token('dlpok');
  await setLocalClipboard(page, allowed);
  await page.keyboard.press('Control+V');
  await expect.poll(() => xGet(vnc!), { timeout: 10_000 }).toBe(allowed);
  expect(hook!.bodies.at(-1)?.formats[0]).toMatchObject({ format: 'text', content: allowed });
  // (The pty takes Ctrl+V as "the next key is literal": an `x`, and Ctrl+U then erases the line.)
  await page.keyboard.press('x');
  await page.keyboard.press('Control+U');

  const denied = token('dlpdeny');
  await setLocalClipboard(page, denied);
  await page.keyboard.press('Control+V');
  await expect(notice(page).locator('.ds-toast-text')).toHaveText(REFUSED, { timeout: 10_000 });
  expect(hook!.bodies.at(-1)?.formats[0]?.content).toBe(denied);
  expect(xGet(vnc!)).toBe(allowed);
  await expect.poll(() => clipboardEntries(state).map((e) => [e.action, e.detail['reason'] ?? null])).toEqual([
    ['clipboard.transferred', null],
    ['clipboard.blocked', 'dlp'],
  ]);
  const entries = clipboardEntries(state);
  for (const e of entries) expect((e.detail['hmac'] as Record<string, string>)['text']).toMatch(/^[0-9a-f]{64}$/);
  expect(JSON.stringify(entries)).not.toContain(denied);
});

test('a paste while the DLP webhook is down is refused, failing closed', async ({ page, context }) => {
  test.setTimeout(90_000);
  const { state } = await start(page, context);
  await hook!.close();

  const pasted = token('dlpdown');
  await setLocalClipboard(page, pasted);
  await page.keyboard.press('Control+V');
  await expect(notice(page).locator('.ds-toast-text')).toHaveText(REFUSED, { timeout: 10_000 });
  expect(xGet(vnc!)).not.toBe(pasted);
  await expect.poll(() => clipboardEntries(state).map((e) => [e.action, e.detail['reason'] ?? null])).toEqual([['clipboard.blocked', 'dlp']]);
});

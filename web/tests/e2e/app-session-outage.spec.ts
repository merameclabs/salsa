// The outage model in the app (docs/design/reliability-and-scale.md §2): a server whose view of
// its revocations (the store's kill log) has gone stale, with `[outage] locking = "fail_closed"`.
// At T a person's input is paused and the session says so, and the server opens nothing; when the
// view is fresh again, input resumes; at 2T the session ends, and says why, with Reopen.
//
// The outage is the server's dev fault (`POST /api/dev/outage`), which ages the server's view of
// the kill log and stops its readings from refreshing it: T is the default 5 min, and nothing
// waits for it. That fences the whole server, so the spec has a `--dev` server of its own: the
// suite's shared one is every worker's. `a_node_that_loses_the_kill_log_is_fenced_freezes_and_ends`
// (crates/salsa/tests/outage.rs) loses the real log.

import { type ChildProcess, spawn } from 'node:child_process';
import { appendFileSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { createInterface } from 'node:readline';

import { type APIRequestContext, expect, request, test } from '@playwright/test';

import { PROMPT, appUrl, panel, panelElement, panelOpen, panelStatus } from './app-helpers.ts';
import { env, sshTargetName, sshd } from './desktop-helpers.ts';
import { webRoot } from './web-root.ts';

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
let dir = '';
let api: APIRequestContext | null = null;

test.afterEach(async () => {
  await api?.dispose();
  api = null;
  if (server !== null && server.exitCode === null && server.signalCode === null) {
    const gone = new Promise<void>((resolve) => server!.once('exit', () => resolve()));
    server.kill('SIGTERM');
    await gone;
  }
  server = null;
  if (dir) rmSync(dir, { recursive: true, force: true });
  dir = '';
});

test('a server whose view of its revocations is stale pauses input and opens nothing, then ends the session, and says each @app', async ({ page, context }) => {
  test.setTimeout(90_000);
  // A target of this test's own on the run's sshd, which trusts this server's user CA too.
  const s = sshd();
  const name = sshTargetName('outage');
  dir = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-outage-'));
  const state = path.join(dir, 'state');
  const config = path.join(dir, 'salsa.toml');
  writeFileSync(
    config,
    '[outage]\nlocking = "fail_closed"\n\n' +
      ['[[target]]', `name = ${JSON.stringify(name)}`, 'kind = "ssh"', 'host = "127.0.0.1"', `port = ${s.port}`,
        `user = ${JSON.stringify(s.user)}`, `host_key_sha256 = ${JSON.stringify(s.host_key_sha256)}`, ''].join('\n'),
  );
  const started = await serve(state, config);
  server = started.child;
  const url = started.url;
  appendFileSync(s.user_ca_keys, readFileSync(path.join(state, 'keys', 'ssh-user-ca.pub'), 'utf8'));
  api = await request.newContext({ baseURL: url, ignoreHTTPSErrors: true });
  /** The dev fault: the server's view of the kill log is `stale_s` old and nothing refreshes it,
   * or with null it is refreshed again. Resolves once the server's fence is as that asks. */
  const outage = async (stale_s: number | null): Promise<void> => {
    const response = await api!.post('/api/dev/outage', { data: { stale_s } });
    expect(response.status()).toBe(200);
    await expect
      .poll(async () => ((await (await api!.get('/api/dev/outage')).json()) as { fenced: boolean }).fenced)
      .toBe(stale_s !== null);
  };
  expect(await (await api.get('/api/dev/outage')).json()).toMatchObject({ locking: 'fail_closed', stale_after_s: 300, fenced: false });

  await page.goto(appUrl(`targets/${name}`, url));
  const p = panel(page, name);
  await panelOpen(p, 30_000);
  const id = (await panelStatus(p)).session!;
  const lines = async () => {
    const response = await api!.get(`/api/dev/sessions/${id}/snapshot`);
    return response.ok() ? ((await response.json()) as { lines: string[] }).lines.join('\n') : '';
  };
  await expect.poll(lines).toContain(PROMPT);
  await panelElement(p).click();
  await page.keyboard.type('echo BEFORE-$((6*7))');
  await page.keyboard.press('Enter');
  await expect.poll(lines).toMatch(/^BEFORE-42$/m);
  const paused = p.getByTestId('app-session-locking');
  await expect(paused).toBeHidden();
  await expect(paused).toHaveAttribute('role', 'status');

  // At T: input is paused, and the session's strip says so (its whole in the tooltip).
  await outage(300);
  const words = 'Input is paused: the server can’t check that this session is still allowed. Typing is ignored until it can, and the session ends if that takes too long.';
  await expect(paused).toBeVisible();
  await expect(paused).toHaveText(words);
  await expect(paused).toHaveAttribute('title', words);
  await page.keyboard.type('echo NEVER-$((1+1))');
  await page.keyboard.press('Enter');

  // And the server opens nothing: another tab's session is refused, with the reason.
  const other = await context.newPage();
  await other.goto(appUrl(`targets/${name}`, url));
  const refused = panel(other, name).getByTestId('app-session-error');
  await expect(refused).toHaveAttribute('data-code', 'gateway_fenced', { timeout: 15_000 });
  await expect(refused).toHaveText(
    'The server can’t check access right now, so it opens and rejoins nothing. Try again in a moment.',
  );
  await other.close();

  // The view is fresh again: the line goes, a toast says input resumed, and typing works. What
  // was typed meanwhile never reached the shell.
  await outage(null);
  await expect(paused).toBeHidden();
  await expect(p.locator('[data-testid="app-toast"][data-kind="locking"]')).toHaveText(/Input resumed: the server can check access again/);
  await panelElement(p).click();
  await page.keyboard.type('echo AFTER-$((2+3))');
  await page.keyboard.press('Enter');
  await expect.poll(lines).toMatch(/^AFTER-5$/m);
  expect(await lines()).not.toContain('NEVER');

  // At 2T the session ends, and says why; Reopen has the keyboard.
  await outage(600);
  const ended = p.getByTestId('app-session-error');
  await expect(ended).toHaveAttribute('data-code', 'store_lost', { timeout: 15_000 });
  await expect(ended).toHaveText(
    'The server couldn’t read its store’s kill log for too long, so it ended this session. See its log, and [outage].',
  );
  await expect(paused).toBeHidden();
  const reopen = p.getByRole('button', { name: 'Reopen' });
  await expect(reopen).toBeFocused();

  // Back to normal: Reopen opens a session again, which types, and doesn't say it is paused as
  // the one that ended frozen did.
  await outage(null);
  await reopen.click();
  await panelOpen(p, 30_000);
  await expect(p.getByTestId('app-session-error')).toBeHidden();
  await expect(paused).toBeHidden();
  const reopened = (await panelStatus(p)).session!;
  expect(reopened).not.toBe(id);
  const again = async () => {
    const response = await api!.get(`/api/dev/sessions/${reopened}/snapshot`);
    return response.ok() ? ((await response.json()) as { lines: string[] }).lines.join('\n') : '';
  };
  await expect.poll(again).toContain(PROMPT);
  await panelElement(p).click();
  await page.keyboard.type('echo REOPENED-$((4+4))');
  await page.keyboard.press('Enter');
  await expect.poll(again).toMatch(/^REOPENED-8$/m);
  await expect(paused).toBeHidden();
});

// A run's wait for its person counts from when it began, across a restart of the server:
// a run asks its person something, `salsa serve` is killed under
// it (SIGKILL, `just dev-restart --kill`'s path) and started again on the same state, and the run,
// resumed, asks again. Its Runs card still counts from the first question, and home's Needs you and
// the Inbox say the same time.
//
// The spec has its own --dev server, since it kills it: the suite's shared one is every worker's.

import { type ChildProcess, spawn } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { connect } from 'node:net';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { createInterface } from 'node:readline';

import { type APIRequestContext, expect, request, test } from '@playwright/test';

import { heldPort, onHeldPort } from './app-held-port.ts';
import { type Vendor, startVendor } from './app-runs-helpers.ts';
import { type Desktop, desktopFor, env } from './desktop-helpers.ts';
import { webRoot } from './web-root.ts';

const QUESTION = 'Which word should I type?';

/** `salsa serve --dev` on `port` and `state`, once it listens: the process and its URL. Its first
 * start takes the port's held sockets; a restart binds the port itself. */
async function serve(port: number, state: string, held = false): Promise<{ child: ChildProcess; url: string }> {
  const args = ['serve', '--dev', '--listen', `127.0.0.1:${port}`, '--state-dir', state, '--web-root', webRoot()];
  const [cmd, argv] = held ? onHeldPort(port, env('SALSA_E2E_BIN'), args) : [env('SALSA_E2E_BIN'), args];
  const child = spawn(cmd, argv, {
    stdio: ['ignore', 'pipe', 'inherit'],
    env: { ...process.env, RUST_LOG: process.env['RUST_LOG'] ?? 'warn' },
  });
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

/** Kills `child` with `signal` and resolves once it has exited. */
function killed(child: ChildProcess | null, signal: NodeJS.Signals): Promise<void> {
  if (child === null || child.exitCode !== null || child.signalCode !== null) return Promise.resolve();
  return new Promise((resolve) => {
    child.once('exit', () => resolve());
    child.kill(signal);
  });
}

/** Whether something still listens on `port`. */
function listens(port: number): Promise<boolean> {
  return new Promise((resolve) => {
    const socket = connect(port, '127.0.0.1');
    socket.once('connect', () => {
      socket.destroy();
      resolve(true);
    });
    socket.once('error', () => resolve(false));
  });
}

let server: ChildProcess | null = null;
let state = '';
let vendor: Vendor | null = null;
let desk: Desktop | null = null;
let api: APIRequestContext | null = null;

test.afterEach(async () => {
  await api?.dispose();
  api = null;
  await killed(server, 'SIGTERM');
  server = null;
  vendor?.stop();
  vendor = null;
  await desk?.done();
  desk = null;
  if (state) rmSync(state, { recursive: true, force: true });
  state = '';
});

interface RunEvent {
  readonly kind: string;
  readonly at: string;
}

test("a run's wait for its reply counts from its question across a server restart, on Runs, home and the Inbox alike @app", async ({ page }) => {
  test.setTimeout(120_000);
  state = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-wait-restart-'));
  // Held until the server takes it, and below the ephemeral range, where no connection's source
  // port takes it before the restart's own bind.
  const port = heldPort();
  let base: string;
  ({ child: server, url: base } = await serve(port, state, true));
  api = await request.newContext({ baseURL: base, ignoreHTTPSErrors: true, extraHTTPHeaders: { 'sec-fetch-site': 'same-origin' } });
  const client = api;

  // A run on a desktop of its own whose model asks its person something, in words.
  vendor = await startVendor(['chat', QUESTION, 'say', 'I typed it.', 'done']);
  desk = await desktopFor(state);
  const provider = await client.put('/api/v1/admin/providers/e2e-wait-restart', {
    headers: { 'if-none-match': '*' },
    data: { kind: 'anthropic', model: 'claude-opus-5-5', base_url: `http://127.0.0.1:${vendor.port}`, roles: [], run_tokens: 2_000_000, key: vendor.key },
  });
  expect(provider.status(), await provider.text()).toBe(201);
  const created = await client.post('/api/v1/runs', { data: { task: 'Type a word of mine', target: desk.target, provider: 'e2e-wait-restart' } });
  expect(created.status(), await created.text()).toBe(201);
  const id = ((await created.json()) as { id: string }).id;
  const runOf = async () => ((await (await client.get('/api/v1/runs')).json()) as { items: { id: string; state: string; since: string | null }[] }).items.find((r) => r.id === id);
  const events = async () => ((await (await client.get(`/api/v1/runs/${id}/events`)).json()) as { events: RunEvent[] }).events;

  await expect.poll(async () => (await runOf())?.state, { timeout: 60_000, message: 'the run asks' }).toBe('asking');
  const asked = (await events()).filter((e) => e.kind === 'asking');
  expect(asked).toHaveLength(1);
  const since = asked[0]!.at;
  expect((await runOf())?.since).toBe(since);

  // Runs counts from the question.
  const card = page.locator(`[data-testid="app-runs-run"][data-run="${id}"]`);
  await page.goto(`${base}/app/runs`);
  await expect(card.getByTestId('app-runs-run-time')).toHaveAttribute('datetime', since);
  await expect(card.getByTestId('app-runs-run-time')).toHaveText(/^Waiting \d+ s for you$/);

  // The server is killed under the run, and started again on the same state and port.
  await killed(server, 'SIGKILL');
  // SIGKILL takes the supervisor alone: its edge has the port until it sees the supervisor gone.
  await expect.poll(() => listens(port), { message: 'the killed server let go of its port' }).toBe(false);
  server = null;
  ({ child: server } = await serve(port, state));

  // The run resumed and asked again, later than it first did.
  await expect
    .poll(async () => (await events()).map((e) => e.kind).filter((k) => k === 'asking' || k === 'resumed'), { timeout: 60_000, message: 'the resumed run asks again' })
    .toEqual(['asking', 'resumed', 'asking']);
  const again = (await events()).filter((e) => e.kind === 'asking')[1]!.at;
  expect(Date.parse(again)).toBeGreaterThan(Date.parse(since));
  await expect.poll(async () => (await runOf())?.state, { timeout: 30_000 }).toBe('asking');
  expect((await runOf())?.since).toBe(since);

  // Read again from the restarted server: Runs still counts from the first question, and home's
  // Needs you and the Inbox say the same time.
  await page.reload();
  await expect(card.getByTestId('app-runs-run-time')).toHaveAttribute('datetime', since);
  await page.goto(`${base}/app/`);
  await expect(page.getByTestId('app-home-needs').locator(card).getByTestId('app-runs-run-time')).toHaveAttribute('datetime', since);
  await page.goto(`${base}/app/inbox`);
  const reply = page.getByTestId('app-inbox-replies').locator(card);
  await expect(reply.getByTestId('app-runs-run-time')).toHaveAttribute('datetime', since);
  await expect(reply.getByTestId('app-runs-run-time')).toHaveText(/^Waiting .+ for you$/);

  // The reply, and the run goes on to its end.
  const said = await client.post(`/api/v1/runs/${id}/messages`, { data: { text: 'salsa' } });
  expect(said.status(), await said.text()).toBe(200);
  await expect.poll(async () => (await runOf())?.state, { timeout: 60_000 }).toBe('done');
  await client.delete('/api/v1/admin/providers/e2e-wait-restart', { headers: { 'if-match': '*' } });
});

// From one machine to a cluster without starting over (store-copy), the operator's guide's "From
// one machine to several" walked whole. One `salsa serve` in login mode on SQLite is used as a
// person uses it: the first admin with a passkey, a terminal (a recording), a Salsa client enrolled,
// a skill, a provider and an agent run asleep on a timed wait. Then it is stopped, `salsa store copy`
// takes its store into an empty Postgres, and it starts again on the same state directory with
// `[store] url`: the admin signs in with the same passkey, `salsa audit verify` passes across the
// copy, the recording is listed and plays, the client links again with no new code, and the run
// wakes at the time it was given. Then `salsa node token` and `salsa serve --join` make a second
// node on a second state directory, and `salsa node list` shows both, up.
//
// The Postgres is tools/pg-scratch's, over TCP with TLS, a password file and its CA, as the guide
// has an operator's: `start DIR --tls`. A copy while the server runs is refused first, naming the
// node; the copy's other refusals and an interrupted copy are salsa-control's tests (store/copy.rs).

import { type ChildProcess, execFileSync, spawn, spawnSync } from 'node:child_process';
import { appendFileSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { createInterface } from 'node:readline';
import { fileURLToPath } from 'node:url';

import { type Page, expect, test } from '@playwright/test';

import { heldPort, onHeldPort } from './app-held-port.ts';
import { appUrl, elementStatus, screenText as terminalText, sessionOpen } from './app-helpers.ts';
import { recordingState, screenText } from './app-recordings-helpers.ts';
import { type Vendor, startVendor } from './app-runs-helpers.ts';
import { type SshTarget, env, salsaCli, sshTargetFor } from './desktop-helpers.ts';
import { FIRST_RUN_LINE, stopped } from './first-run-helpers.ts';
import { addVirtualAuthenticator } from './helpers.ts';
import { webRoot } from './web-root.ts';

const REPO = fileURLToPath(new URL('../../..', import.meta.url));
const PG_SCRATCH = path.join(REPO, 'tools', 'pg-scratch');
const EMAIL = 'root@example.test';
const UNTIL_S = 45;

let base = '';
let pg = '';
const children: ChildProcess[] = [];
let vendor: Vendor | null = null;
let ssh: SshTarget | null = null;

test.afterEach(async () => {
  for (const child of children.splice(0).reverse()) await stopped(child);
  vendor?.stop();
  vendor = null;
  ssh?.done();
  ssh = null;
  if (pg !== '' && existsSync(pg)) spawnSync(PG_SCRATCH, ['stop', pg, '--rm'], { stdio: 'inherit' });
  pg = '';
  if (base !== '') rmSync(base, { recursive: true, force: true });
  base = '';
});

/** Starts `bin args…` (on the sockets held for `held`, when given), kept for the end, and resolves
 * with its first stdout line and its stderr's lines so far (and from then on). */
function started(bin: string, args: string[], held?: number): Promise<{ child: ChildProcess; line: string; stderr: string[] }> {
  const [cmd, argv] = held === undefined ? [bin, args] : onHeldPort(held, bin, args);
  const child = spawn(cmd, argv, { stdio: ['ignore', 'pipe', 'pipe'], env: { ...process.env, RUST_LOG: process.env['RUST_LOG'] ?? 'warn' } });
  children.push(child);
  const stderr: string[] = [];
  createInterface({ input: child.stderr! }).on('line', (l) => stderr.push(l));
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error(`${path.basename(bin)} ${args[0]} printed nothing within 60 s: ${stderr.join('\n')}`)), 60_000);
    child.once('error', (e) => reject(e));
    child.once('exit', (code) => reject(new Error(`${path.basename(bin)} ${args.join(' ')} exited (${code}): ${stderr.join('\n')}`)));
    const lines = createInterface({ input: child.stdout! });
    lines.once('line', (line) => {
      clearTimeout(timer);
      child.removeAllListeners('exit');
      lines.on('line', () => {});
      resolve({ child, line, stderr });
    });
  });
}

/** An API call from `page`, as the app makes it. */
async function call(page: Page, method: string, apiPath: string, body?: unknown, headers: Record<string, string> = {}): Promise<{ status: number; body: any }> {
  return page.evaluate(
    async ([m, p, b, h]) => {
      const response = await fetch(`/api/v1${p}`, {
        method: m,
        headers: { ...h, ...(b === undefined ? {} : { 'content-type': 'application/json' }) },
        ...(b === undefined ? {} : { body: JSON.stringify(b) }),
      });
      const text = await response.text();
      return { status: response.status, body: text === '' ? null : JSON.parse(text) };
    },
    [method, apiPath, body, headers] as const,
  );
}

/** `salsa ARGS…` with no state directory added: its status and output. */
function salsa(args: string[]): { status: number | null; stdout: string; stderr: string } {
  const r = spawnSync(env('SALSA_E2E_BIN'), args, { encoding: 'utf8' });
  if (r.error) throw r.error;
  return { status: r.status, stdout: r.stdout, stderr: r.stderr };
}

/** The SHA-256 of the server's certificate (its DER), as a Salsa client pins it. */
async function certPin(state: string): Promise<string> {
  const { X509Certificate, createHash } = await import('node:crypto');
  const cert = new X509Certificate(readFileSync(path.join(state, 'tls', 'cert.pem')));
  return createHash('sha256').update(cert.raw).digest('hex');
}

interface RunEvent {
  readonly seq: number;
  readonly kind: string;
  readonly at: string;
  readonly detail: Record<string, any> | null;
}

test('one machine on SQLite becomes two nodes on Postgres with salsa store copy, and nothing starts over @app', async ({ browser }) => {
  test.setTimeout(300_000);
  base = test.info().outputPath('store-copy');
  rmSync(base, { recursive: true, force: true });
  mkdirSync(base, { recursive: true });

  // The database, as the guide's operator has one: over TCP with TLS, a password and its CA.
  pg = path.join(base, 'pg');
  const pgUrl = execFileSync(PG_SCRATCH, ['start', pg, '--tls'], { encoding: 'utf8' }).trim().split('\n').pop()!;
  expect(pgUrl).toMatch(/^postgres:\/\/salsa@localhost:\d+\/salsa\?sslmode=verify-full$/);
  const passwordFile = path.join(pg, 'password');
  const caFile = path.join(pg, 'tls', 'ca.pem');

  // One machine: salsa serve on SQLite, its first run done by the admin with a passkey.
  const state = path.join(base, 'state');
  // Held until its first start takes it; its restart after the copy binds it itself.
  const port = heldPort();
  const url = `https://localhost:${port}`;
  const config = path.join(base, 'salsa.toml');
  // The targets and the fake model are on this machine.
  const dialer = '[dialer]\nallow_loopback = true\n';
  writeFileSync(config, dialer);
  const serveArgs = ['serve', '--listen', `127.0.0.1:${port}`, '--public-url', url, '--state-dir', state, '--web-root', webRoot(), '--config', config];
  let server = await started(env('SALSA_E2E_BIN'), serveArgs, port);
  const link = server.stderr.map((l) => FIRST_RUN_LINE.exec(l)).find((m) => m !== null)?.[1];
  expect(link, server.stderr.join('\n')).toBeDefined();

  const context = await browser.newContext({ ignoreHTTPSErrors: true });
  const page = await context.newPage();
  await addVirtualAuthenticator(page);
  await page.goto(link!);
  await page.getByTestId('app-first-run-email').fill(EMAIL);
  await page.getByTestId('app-first-run-name').fill('Root');
  await page.getByTestId('app-first-run-submit').click();
  await expect(page).toHaveURL(`${url}/app/`);
  await expect(page.getByTestId('app-user-menu')).toHaveText(EMAIL);

  // A terminal on the suite's sshd, which trusts this server's user CA: its recording.
  ssh = sshTargetFor(state, ['--role', 'admin'], 'copy');
  appendFileSync(ssh.sshd.user_ca_keys, readFileSync(path.join(state, 'keys', 'ssh-user-ca.pub'), 'utf8'));
  const target = ssh.target;
  const marker = `${target}-was-here`;
  await page.goto(appUrl(`targets/${target}`, url));
  await sessionOpen(page);
  const recording = (await elementStatus(page)).session!;
  // Printed by the shell, the marker is whole only in the output (the command line splits it).
  await page.keyboard.type(`printf '%s-was-here\\n' ${target}`);
  await page.keyboard.press('Enter');
  await expect.poll(() => terminalText(page)).toContain(`\n${marker}`);
  await page.getByTestId('app-session-menu').click();
  await page.getByTestId('app-session-close').click();
  await expect(page.getByTestId('app-home')).toBeVisible();
  await recordingState(page, recording, 'complete', url);

  // A computer's Salsa client, enrolled with a code and linked.
  const box = 'copy-box';
  const added = salsaCli(['target', 'add', box, '--kind', 'vnc', '--client', '--role', 'admin'], state);
  expect(added.status, added.stderr).toBe(0);
  const made = await call(page, 'POST', `/admin/targets/${box}/client/code`);
  expect(made.status, JSON.stringify(made.body)).toBe(201);
  const clientOut: string[] = [];
  const client = spawn(path.join(path.dirname(env('SALSA_E2E_BIN')), 'salsa-client'), [
    'enrol', url, made.body.code, '--pin', await certPin(state), '--vnc', 'test-pattern', '--config', path.join(base, 'client.json'),
  ], { stdio: ['ignore', 'pipe', 'pipe'] });
  children.push(client);
  for (const stream of [client.stdout!, client.stderr!]) createInterface({ input: stream }).on('line', (l) => clientOut.push(l));
  const connected = async () => (await call(page, 'GET', `/admin/targets/${box}`)).body?.client?.connected;
  await expect.poll(connected, { timeout: 30_000, message: 'the client links' }).toBe(true);

  // A skill, and a provider (the fake model) whose run waits for what never comes.
  const skill = await call(page, 'PUT', '/skills/copy-check', { description: 'Check the box', instructions: 'Look, then say.', inputs: [], targets: [target] }, { 'if-none-match': '*' });
  expect(skill.status, JSON.stringify(skill.body)).toBe(201);
  vendor = await startVendor([
    'say', 'I wait for the build.', 'wait_for', 'the build',
    'with', 'command', JSON.stringify('test -e /nonexistent/salsa-store-copy'), 'with', 'check_every', 2, 'with', 'until', UNTIL_S,
    'say', 'The wait ran out: I stop here.', 'done',
  ]);
  const provider = salsaCli(['provider', 'set', 'copy-model', '--kind', 'anthropic', '--model', 'claude-opus-5-5', '--base-url', `http://127.0.0.1:${vendor.port}`,
    '--role', 'admin', '--run-tokens', '2000000'], state, vendor.key);
  expect(provider.status, provider.stderr).toBe(0);
  const created = await call(page, 'POST', '/runs', { task: 'Wait for the build', target, provider: 'copy-model' });
  expect(created.status, JSON.stringify(created.body)).toBe(201);
  const run: string = created.body.id;
  const events = async (): Promise<RunEvent[]> => (await call(page, 'GET', `/runs/${run}/events`)).body?.events ?? [];
  await expect.poll(async () => (await events()).some((e) => e.kind === 'sleeping'), { timeout: 60_000, message: 'the run sleeps' }).toBe(true);
  const until = Date.parse((await events()).find((e) => e.kind === 'sleeping')!.detail!['until']);

  // The copy is refused while the server runs, naming its node.
  const to = ['store', 'copy', '--from', state, '--to', pgUrl, '--password-file', passwordFile, '--ca-file', caFile];
  const early = salsa(to);
  expect(early.status).toBe(1);
  expect(early.stderr).toMatch(/^salsa store: node \S+ \(127\.0\.0\.1:\d+\) is up: .*Stop salsa serve first/);

  // Stopped (its stop writes to the audit log too), copied, and started again on the same state
  // directory with [store] url.
  await stopped(server.child);
  const before = JSON.parse(salsaCli(['audit', 'verify', '--json'], state).stdout) as { ok: boolean; last_seq: number };
  expect(before.ok).toBe(true);
  const copied = salsa(to);
  expect(copied.status, copied.stderr).toBe(0);
  expect(copied.stdout).toMatch(new RegExp(`^copied ${state}/salsa\\.db to postgres://salsa@localhost:\\d+/salsa\\S*: \\d+ tables, \\d+ rows, schema version \\d+\\n`));
  expect(copied.stdout).toContain(`the audit log: ${before.last_seq} entries, the same chain`);
  expect(copied.stdout).toContain('nothing copies Postgres back to SQLite');
  writeFileSync(config, `${dialer}\n[store]\nurl = ${JSON.stringify(pgUrl)}\npassword_file = ${JSON.stringify(passwordFile)}\nca_file = ${JSON.stringify(caFile)}\n`);
  server = await started(env('SALSA_E2E_BIN'), serveArgs);
  expect(readFileSync(path.join(state, 'store-path'), 'utf8').split('\n')[0]).toBe(pgUrl);
  // A second copy finds it done.
  const again = salsa(to);
  expect(again.status).toBe(1);
  expect(again.stderr).toContain('so the copy was made already');

  // The admin signs in with the same passkey.
  await page.goto(appUrl('', url));
  await page.getByTestId('app-user-menu').click();
  await page.getByTestId('app-menu-sign-out').click();
  await expect(page.getByTestId('app-sign-in-passkey')).toBeVisible();
  await page.getByTestId('app-sign-in-passkey').click();
  await expect(page).toHaveURL(`${url}/app/`);
  await expect(page.getByTestId('app-user-menu')).toHaveText(EMAIL);

  // The audit log verifies, its chain unbroken across the copy and longer since.
  const after = JSON.parse(salsaCli(['audit', 'verify', '--json'], state).stdout) as { ok: boolean; last_seq: number };
  expect(after.ok, JSON.stringify(after)).toBe(true);
  expect(after.last_seq).toBeGreaterThan(before.last_seq);

  // The recording is listed, and plays.
  await page.getByTestId('app-nav-recordings').click();
  await page.getByTestId(`salsa-recording-${recording}`).click();
  await expect(page.getByTestId('app-recording-verification')).toHaveAttribute('data-ok', 'true');
  await expect(page.getByTestId('app-player-state')).toHaveText('Ready', { timeout: 15_000 });
  await page.getByTestId('app-player-speed').selectOption('16');
  await page.getByTestId('app-player-toggle').click();
  await expect(page.getByTestId('app-player-state')).toHaveText('Ended', { timeout: 30_000 });
  await expect.poll(() => screenText(page)).toContain(marker);

  // The client links again by itself, with no new code; the skill and the provider are there.
  await expect.poll(connected, { timeout: 60_000, message: 'the client links again' }).toBe(true);
  expect(client.exitCode, clientOut.join('\n')).toBeNull();
  expect((await call(page, 'GET', '/skills')).body.items.map((s: { name: string }) => s.name)).toContain('copy-check');
  expect(salsaCli(['provider', 'list'], state).stdout).toContain('copy-model');

  // The run, resumed, wakes at the time it was given, and ends.
  await expect
    .poll(async () => (await events()).map((e) => e.kind).filter((k) => k === 'resumed' || k === 'woke'), { timeout: (UNTIL_S + 30) * 1000, message: 'the run wakes' })
    .toEqual(['resumed', 'woke']);
  const woke = (await events()).find((e) => e.kind === 'woke')!;
  expect(woke.detail!['why']).toBe('over');
  expect(Date.parse(woke.at)).toBeGreaterThanOrEqual(until);
  expect(Date.parse(woke.at)).toBeLessThan(until + 15_000);
  await expect.poll(async () => (await call(page, 'GET', `/runs/${run}/events`)).body?.run?.state, { timeout: 30_000 }).toBe('done');

  // A second node joins with a token, on a state directory of its own, and both are up.
  const token = JSON.parse(salsaCli(['node', 'token', '--json'], state).stdout) as { token: string };
  const port2 = heldPort();
  await started(
    env('SALSA_E2E_BIN'),
    ['serve', '--join', token.token, '--config', config, '--state-dir', path.join(base, 'state-2'), '--listen', `127.0.0.1:${port2}`, '--public-url', url, '--web-root', webRoot()],
    port2,
  );
  const nodes = async () => (JSON.parse(salsaCli(['node', 'list', '--json'], state).stdout) as { nodes: { state: string }[] }).nodes.map((n) => n.state);
  await expect.poll(nodes, { timeout: 30_000 }).toEqual(['serving', 'serving']);
  await context.close();
});

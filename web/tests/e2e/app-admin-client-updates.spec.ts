// The Salsa clients' updates in Connections: each client target's row says
// its client's version and build under its pill, and above the list the fleet's builds by count and
// whether updates are on; a build no computer is offered, because one couldn't take it, is said as
// an alert, with the computer and why; and the fleet moved on to a signed build is counted on it,
// with no reload.
//
// The spec has its own --dev server, whose `[client] downloads` it fills, and three simulated
// computers (`salsa-dev fleet --build`), which say a build as they link and take the server's
// signed builds as the real client checks them. The admin's choices and the signing are the CLI's
// (`salsa target updates`), as the operator's guide says.

import { type ChildProcess, execFileSync, spawn } from 'node:child_process';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { createHash } from 'node:crypto';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { createInterface } from 'node:readline';

import { expect, test } from '@playwright/test';

import { appUrl, axeViolations, themed } from './app-helpers.ts';
import { env } from './desktop-helpers.ts';
import { webRoot } from './web-root.ts';

const ARCH = process.arch === 'arm64' ? 'aarch64' : process.arch === 'x64' ? 'x86_64' : process.arch;
const PLATFORM = `linux-${ARCH}`;
const DOWNLOAD = `salsa-client-${PLATFORM}`;
const OLD = 'a'.repeat(64);

let server: ChildProcess | null = null;
let fleet: ChildProcess | null = null;
let state = '';
let downloads = '';
let base = '';

/** SIGTERM, then SIGKILL after 5 s. */
async function stop(child: ChildProcess | null): Promise<void> {
  if (child === null || child.exitCode !== null) return;
  const exited = new Promise((r) => child.once('exit', r));
  child.kill('SIGTERM');
  await Promise.race([exited, new Promise((r) => setTimeout(r, 5_000))]);
  if (child.exitCode === null) child.kill('SIGKILL');
}

/** `salsa ARGS… --state-dir STATE`'s output. */
function salsa(...args: string[]): string {
  return execFileSync(env('SALSA_E2E_BIN'), [...args, '--state-dir', state], { encoding: 'utf8' });
}

test.beforeAll(async () => {
  const bin = env('SALSA_E2E_BIN');
  state = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-updates-'));
  downloads = path.join(state, 'downloads');
  mkdirSync(downloads);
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
  await stop(fleet);
  await stop(server);
  if (state !== '') rmSync(state, { recursive: true, force: true });
});

test('Connections counts the fleet by build, says a halted build, and follows the fleet onto a signed one @app', async ({ browser }) => {
  test.setTimeout(150_000);
  const key = salsa('target', 'key', 'add', 'fleet', '--cap', '10').split('\n')[0]!;
  fleet = spawn(env('SALSA_E2E_DEV_BIN'), ['fleet', '--url', base, '--key', key, '--clients', '3', '--prefix', 'upd', '--build', OLD, '--every', '5'], {
    stdio: ['ignore', 'ignore', 'inherit'],
  });
  const page = await themed(browser, 'light');
  await page.goto(appUrl('admin/targets', base));

  // Each computer's build under its pill, and the fleet's by count; updates are off.
  const counted = page.getByTestId('app-admin-fleet');
  await expect(counted).toHaveText(`Salsa clients: 3 on fleet · ${OLD.slice(0, 12)} (${PLATFORM}). Updates are off.`, { timeout: 30_000 });
  for (const name of ['upd-1', 'upd-2', 'upd-3']) {
    await expect(page.getByTestId(`app-admin-build-${name}`)).toHaveText(`Client fleet · ${OLD.slice(0, 12)}`);
    await expect(page.getByTestId(`app-admin-trust-${name}`)).toHaveText('Client connected');
  }

  // A build that isn't signed, with updates on: the computers offered it refuse it, and it is halted.
  const build = Buffer.from('a new build of the client, for the spec\n');
  const sha = createHash('sha256').update(build).digest('hex');
  writeFileSync(path.join(downloads, DOWNLOAD), build);
  salsa('target', 'updates', 'set', 'on');
  const halted = page.getByTestId('app-admin-fleet-halted');
  await expect(halted).toContainText(`No computer is offered the client build ${sha.slice(0, 12)}: upd-`, { timeout: 60_000 });
  await expect(halted).toContainText(`${DOWNLOAD} isn't signed`);
  await expect(counted).toHaveText(`Salsa clients: 3 on fleet · ${OLD.slice(0, 12)} (${PLATFORM}). Updates are on.`);
  expect(await axeViolations(page)).toEqual([]);

  // Signed, and chosen again: the halt is lifted, and the whole fleet takes it.
  salsa('target', 'updates', 'sign', path.join(downloads, DOWNLOAD));
  salsa('target', 'updates', 'set', 'on');
  await expect(counted).toHaveText(`Salsa clients: 3 on fleet · ${sha.slice(0, 12)} (${PLATFORM}). Updates are on.`, { timeout: 90_000 });
  await expect(halted).toHaveCount(0);
  await expect(page.getByTestId('app-admin-build-upd-2')).toHaveText(`Client fleet · ${sha.slice(0, 12)}`);
});

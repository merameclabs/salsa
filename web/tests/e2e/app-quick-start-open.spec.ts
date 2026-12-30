// From the quick start to a second computer (docs/guides/operator.md, "From the quick start to your
// other computers"): the owner of a Salsa on http://localhost runs the quick start again with
// SALSA_PUBLIC_URL=https://NAME:PORT, trusts the authority it made, signs in to the account they
// had with the link it printed, enrols a computer with the app's own command, and opens its desktop.
//
// - On localhost the app offers no enrolment code, which no other computer could use: it says what
//   to do first.
// - The other computers' browser is Chromium with a HOME of its own whose NSS store trusts the run's
//   ca.pem alone, refusing certificate errors, and finds NAME at this machine's own address on its
//   network (127.0.0.1 where it has none). WebAuthn works on no page with a certificate error, so
//   the passkey there shows that the authority is enough.
// - The enrolled computer is the salsa-client the quick start carries, downloaded from NAME, with
//   the app's command as it is; a hosts file of its own (a mount namespace's) knows NAME there.
// - A later run with nothing said keeps to NAME; one with http://localhost takes it back: plain HTTP
//   on 127.0.0.1 alone, the certificate gone, and the passkey made there first signs in again.

import { type ChildProcess, execFileSync, spawn } from 'node:child_process';
import { chmodSync, copyFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import type { Server } from 'node:http';
import { connect } from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { createInterface } from 'node:readline';

import { type Browser, type Page, chromium, expect, test } from '@playwright/test';

import { choose, fill, openFromHome } from './app-admin-helpers.ts';
import { type Vnc, env, startVnc, stopVnc } from './desktop-helpers.ts';
import { addVirtualAuthenticator } from './helpers.ts';
import { PICKS, bundle, freePort, portTaken, serveFiles, stopGroup } from './quick-start-helpers.ts';

const NAME = 'salsa.home.example';
const ARCH = process.arch === 'arm64' ? 'aarch64' : 'x86_64';
const CLIENT = `salsa-client-linux-${ARCH}`;

let files: Server | null = null;
let quickStart: ChildProcess | null = null;
let client: ChildProcess | null = null;
let vnc: Vnc | null = null;
const browsers: Browser[] = [];

test.afterEach(async () => {
  for (const b of browsers.splice(0)) await b.close();
  await stopGroup(client);
  client = null;
  await stopGroup(quickStart);
  quickStart = null;
  if (vnc !== null) await stopVnc(vnc);
  vnc = null;
  await new Promise<void>((resolve) => (files === null ? resolve() : files.close(() => resolve())));
  files = null;
});

/** This machine's address on its network, as another computer finds it. */
function address(): string {
  const all = Object.values(os.networkInterfaces()).flatMap((a) => a ?? []);
  return all.find((a) => a.family === 'IPv4' && !a.internal)?.address ?? '127.0.0.1';
}

/** A browser of `home`'s, which finds NAME at `at`, and a page of it with a passkey to use. */
async function browse(home: string, at: string): Promise<Page> {
  const executablePath = process.env['SALSA_CHROMIUM'];
  const browser = await chromium.launch({
    ...(executablePath ? { executablePath } : {}),
    args: ['--disable-audio-output', `--host-resolver-rules=MAP ${NAME} ${at}`],
    env: { ...process.env, HOME: home },
  });
  browsers.push(browser);
  const page = await (await browser.newContext({ ignoreHTTPSErrors: false, acceptDownloads: true })).newPage();
  await addVirtualAuthenticator(page);
  return page;
}

/** Whether a TCP connection to `host`:`port` opens. */
function opens(host: string, port: number): Promise<boolean> {
  return new Promise((resolve) => {
    const socket = connect({ host, port });
    socket.once('connect', () => resolve(socket.destroy() !== null));
    socket.once('error', () => resolve(false));
  });
}

test('a quick start opened to other computers keeps its admin, enrols a computer, shows its desktop, and goes back @app @quick-start', async () => {
  test.setTimeout(240_000);
  const at = address();
  const builds = test.info().outputPath('clients');
  mkdirSync(builds, { recursive: true });
  copyFileSync(path.join(path.dirname(env('SALSA_E2E_BIN')), 'salsa-client'), path.join(builds, CLIENT));
  const dl = test.info().outputPath('download');
  const served = await serveFiles(dl);
  files = served.server;
  bundle(dl, served.url, builds);

  const home = test.info().outputPath('a home');
  mkdirSync(home, { recursive: true });
  const salsa = path.join(home, '.salsa');
  const config = () => readFileSync(path.join(salsa, 'salsa.toml'), 'utf8');
  /** The quick start with `more` in its environment, up to its last line; null when it ended. */
  let ended: Promise<void> = Promise.resolve();
  const stop = async () => {
    await stopGroup(quickStart);
    quickStart = null;
    // The group's leader ends at once; the script says so once Salsa has stopped, and closes its output.
    await ended;
  };
  const run = async (more: Record<string, string>): Promise<{ ok: boolean; text: string }> => {
    await stop();
    const child = spawn('sh', ['-c', `curl -fsSL ${served.url}/quick-start.sh | sh`], {
      detached: true,
      stdio: ['ignore', 'pipe', 'pipe'],
      env: { PATH: process.env['PATH'], HOME: home, LANG: 'C.UTF-8', ...(process.env['TMPDIR'] ? { TMPDIR: process.env['TMPDIR'] } : {}), ...more },
    });
    quickStart = child;
    ended = new Promise((resolve) => child.once('close', () => resolve()));
    const said: string[] = [];
    const ok = await new Promise<boolean>((resolve) => {
      child.once('close', () => resolve(false));
      createInterface({ input: child.stderr! }).on('line', (l) => said.push(l));
      createInterface({ input: child.stdout! }).on('line', (l) => {
        said.push(l);
        if (l.startsWith('5. Give an agent a task') || l.startsWith('SALSA_PUBLIC_URL=http://localhost')) resolve(true);
      });
    });
    return { ok, text: said.join('\n') };
  };

  // As anyone starts: localhost, the first admin.
  let port = 0;
  let first = { ok: false, text: '' };
  for (let pick = 0; !first.ok && pick < PICKS; pick++) {
    port = await freePort();
    first = await run({ SALSA_PORT: String(port) });
    if (!first.ok && !portTaken(first.text, port)) break;
  }
  expect(first.ok, first.text).toBe(true);
  const owner = await browse(test.info().outputPath('owner'), at);
  await owner.goto(/^ {5}(http:\S+\/app\/setup#code=\S+)$/m.exec(first.text)![1]!);
  await owner.getByTestId('app-first-run-email').fill('alice@example.com');
  await owner.getByTestId('app-first-run-name').fill('Alice');
  await owner.getByTestId('app-first-run-submit').click();
  await expect(owner.getByTestId('app-user-menu')).toHaveText('alice@example.com');
  if (at !== '127.0.0.1') expect(await opens(at, port), 'localhost alone').toBe(false);

  // A computer to enrol: the app says what comes first, and offers no code.
  await owner.goto(`http://localhost:${port}/app/admin/targets/new`);
  await fill(owner, 'name', 'desk');
  await choose(owner, 'kind', 'vnc');
  await choose(owner, 'address.type', 'client');
  await owner.getByTestId('app-admin-save').click();
  await expect(owner.getByTestId('app-admin-client-local')).toContainText('From the quick start to your other computers');
  await expect(owner.getByTestId('app-admin-client-code')).toHaveCount(0);

  // An address, plain HTTP on a name, and localhost over HTTPS are refused with Salsa untouched.
  await stop();
  for (const bad of [`https://192.0.2.7:${port}`, `http://${NAME}:${port}`, `https://localhost:${port}`]) {
    const refused = await run({ SALSA_PUBLIC_URL: bad });
    expect(refused.ok, refused.text).toBe(false);
    expect(refused.text).toContain(`quick start: SALSA_PUBLIC_URL=${bad}`);
    expect(refused.text).not.toContain('Downloading');
  }

  // Opened: one command more.
  const url = `https://${NAME}:${port}`;
  const open = await run({ SALSA_PUBLIC_URL: url });
  expect(open.ok, open.text).toBe(true);
  expect(open.text).toContain(`Salsa is running on ${url}, until Ctrl-C, for every computer`);
  const link = /^ {5}(https:\S+\/app\/invite#code=\S+)$/m.exec(open.text)?.[1];
  expect(link, open.text).toBeDefined();
  const ca = path.join(salsa, 'tls/ca.pem');
  expect(open.text).toContain(`     ${ca}\n`);

  // The other computer's browser: it refuses the server until its owner trusts that file.
  const there = test.info().outputPath('another computer');
  const db = path.join(there, '.pki/nssdb');
  mkdirSync(db, { recursive: true });
  const untrusting = await browse(test.info().outputPath('a stranger'), at);
  await expect(untrusting.goto(url)).rejects.toThrow(/ERR_CERT_AUTHORITY_INVALID/);
  execFileSync('certutil', ['-d', `sql:${db}`, '-N', '--empty-password']);
  execFileSync('certutil', ['-d', `sql:${db}`, '-A', '-n', 'salsa', '-t', 'C,,', '-i', ca]);
  const page = await browse(there, at);
  await page.goto(link!);
  await expect(page.getByTestId('app-invite-who')).toContainText(`this link signs you in to Salsa at ${NAME}:${port} as alice@example.com`);
  await page.getByTestId('app-invite-accept').click();
  await expect(page.getByTestId('app-user-menu')).toHaveText('alice@example.com');

  // The connection made before is there, and now makes a code. Its computer enrols, and opens.
  await page.goto(`${url}/app/admin/targets/desk`);
  await page.getByTestId('app-admin-client-code').click();
  const command = (await page.getByTestId('app-admin-client-command').textContent()) ?? '';
  const words = command.split(' ');
  expect(words.slice(0, 3)).toEqual(['./salsa-client', 'enrol', url]);
  expect(words[4]).toBe('--pin');
  const [download] = await Promise.all([page.waitForEvent('download'), page.getByTestId(`app-admin-client-download-${CLIENT}`).click()]);
  const saved = path.join(there, 'salsa-client');
  await download.saveAs(saved);
  chmodSync(saved, 0o755);
  vnc = await startVnc();
  const hosts = path.join(there, 'hosts');
  writeFileSync(hosts, `127.0.0.1 localhost\n${at} ${NAME}\n`);
  const inThere = ['-rm', 'sh', '-c', 'mount --bind "$1" /etc/hosts && shift && exec "$@"', 'sh', hosts];
  const enrol = [saved, ...words.slice(1), '--vnc', `127.0.0.1:${vnc.port}`, '--config', path.join(there, 'client.json')];
  client = spawn('unshare', [...inThere, ...enrol], { detached: true, stdio: ['ignore', 'inherit', 'inherit'] });
  await expect(page.getByTestId('app-admin-client-status')).toContainText('Its client is connected', { timeout: 20_000 });
  await openFromHome(page, url, 'desk');

  // Run again with nothing said (an update): still NAME, the same certificate, no new link.
  const pem = readFileSync(ca, 'utf8');
  const again = await run({});
  expect(again.text).toContain(`Salsa is running on ${url}, until Ctrl-C`);
  expect(again.text).toContain(`3. Sign in with your passkey: ${url}/app/`);
  expect(readFileSync(ca, 'utf8')).toBe(pem);

  // Back to this machine alone, where the first passkey signs in.
  const back = await run({ SALSA_PUBLIC_URL: `http://localhost:${port}` });
  expect(back.ok, back.text).toBe(true);
  expect(existsSync(path.join(salsa, 'tls')), 'the certificate gone').toBe(false);
  expect(config()).not.toContain('[tls]');
  if (at !== '127.0.0.1') expect(await opens(at, port), 'localhost alone again').toBe(false);
  await owner.context().clearCookies();
  await owner.goto(`http://localhost:${port}/app/`);
  await owner.getByTestId('app-sign-in-passkey').click();
  await expect(owner.getByTestId('app-user-menu')).toHaveText('alice@example.com');
});

// The mail server, set in the app: on the settings page
// an admin types the mail server (the harness's smtp-service, plain SMTP on loopback), saves it and
// presses Send a test mail: it reaches the stand-in, at their own verified email, and the page says
// so. A server that refuses (STARTTLS asked of a server that offers none) is said where they
// pressed it, with why. A user's password is sent and never shown again; Remove forgets the server,
// with the focus on the form.
//
// The spec has its own login-mode server, test IdP and stand-in (beforeAll, once per worker), with
// no [smtp]: the mail server is the app's alone, and its repeats on other workers set their own.
// alice is its admin.

import { type ChildProcess, spawn, spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { createInterface } from 'node:readline';
import { fileURLToPath } from 'node:url';

import { type Browser, type Page, expect, test } from '@playwright/test';

import { axeViolations, idpSignIn } from './app-helpers.ts';
import { heldPort, onHeldPort } from './app-held-port.ts';
import { webRoot } from './web-root.ts';

const REPO = fileURLToPath(new URL('../../../', import.meta.url));
const PASSWORD = 'mail-password-never-shown';

interface Line {
  readonly [key: string]: unknown;
}

/** Spawns `cmd` and reads its first stdout line as JSON. */
async function started(cmd: string, args: string[]): Promise<{ child: ChildProcess; line: Line }> {
  const child = spawn(cmd, args, { stdio: ['ignore', 'pipe', 'inherit'], env: { ...process.env, RUST_LOG: process.env['RUST_LOG'] ?? 'warn,salsa_edge::mail=info' } });
  const lines = createInterface({ input: child.stdout! });
  const first = await new Promise<string>((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error(`${cmd} wrote no line within 30 s`)), 30_000);
    lines.once('line', (l) => {
      clearTimeout(timer);
      resolve(l);
    });
    child.once('exit', (code) => reject(new Error(`${cmd} exited (${code}) before its first line`)));
  });
  lines.on('line', () => {});
  return { child, line: JSON.parse(first) as Line };
}

async function stop(child: ChildProcess | null): Promise<void> {
  if (child === null || child.exitCode !== null) return;
  const exited = new Promise((r) => child.once('exit', r));
  child.kill('SIGTERM');
  await Promise.race([exited, new Promise((r) => setTimeout(r, 5_000))]);
  if (child.exitCode === null) child.kill('SIGKILL');
}

let idp: ChildProcess | null = null;
let smtp: ChildProcess | null = null;
let server: ChildProcess | null = null;
let state = '';
let base = '';
let mailUrl = '';
let smtpPort = 0;
let log = '';

test.beforeAll(async () => {
  test.setTimeout(120_000);
  const bin = process.env['SALSA_E2E_BIN'] ?? path.join(REPO, 'target/debug/salsa');
  const devBin = process.env['SALSA_E2E_DEV_BIN'] ?? path.join(REPO, 'target/debug/salsa-dev');
  state = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-mail-'));
  // The IdP is told the server's URL before the server starts: its port held until then.
  const port = heldPort();
  base = `https://localhost:${port}`;
  const dex = await started(devBin, ['testenv', 'idp', '--json', '--redirect-uri', `${base}/auth/oidc/callback`]);
  idp = dex.child;
  const standIn = await started('python3', ['-I', path.join(REPO, 'tools/harness/smtp-service'), '--json', '--log', path.join(state, 'smtp.log'), '--parent', String(process.pid)]);
  smtp = standIn.child;
  mailUrl = standIn.line['url'] as string;
  smtpPort = standIn.line['port'] as number;
  const granted = spawnSync(bin, ['user', 'grant', 'alice@example.test', 'admin', '--state-dir', state], { encoding: 'utf8' });
  if (granted.status !== 0) throw new Error(`salsa user grant: ${granted.stderr}`);
  const config = path.join(state, 'salsa.toml');
  writeFileSync(
    config,
    [
      '[oidc]',
      `issuer = ${JSON.stringify(dex.line['issuer'])}`,
      `client_id = ${JSON.stringify(dex.line['client_id'])}`,
      `client_secret_file = ${JSON.stringify(dex.line['client_secret_file'])}`,
      `ca_file = ${JSON.stringify(dex.line['ca_file'])}`,
      '',
      '[dialer]',
      'allow_loopback = true',
      '',
    ].join('\n'),
  );
  log = path.join(state, 'serve.log');
  const [held, heldArgs] = onHeldPort(port, bin, ['serve', '--listen', `127.0.0.1:${port}`, '--public-url', base, '--state-dir', state, '--web-root', webRoot(), '--config', config]);
  const salsa = await started('bash', ['-c', `exec "$0" "$@" 2>>${JSON.stringify(log)}`, held, ...heldArgs]);
  server = salsa.child;
  if (salsa.line['event'] !== 'listening') throw new Error(`unexpected startup line: ${JSON.stringify(salsa.line)}`);
});

test.afterAll(async () => {
  await stop(server);
  await stop(smtp);
  await stop(idp);
  if (state) rmSync(state, { recursive: true, force: true });
});

/** A new context's page on the settings page, signed in to this spec's server as `email`. */
async function signedIn(browser: Browser, email: string): Promise<Page> {
  // bypassCSP: axe's script, as the a11y specs run it (app-helpers.ts's axeViolations).
  const context = await browser.newContext({ ignoreHTTPSErrors: true, bypassCSP: true });
  const page = await context.newPage();
  await page.goto(`${base}/app/admin/settings`);
  await page.getByTestId('app-sign-in-oidc').click();
  await idpSignIn(page, email);
  await expect(page.getByTestId('app-user-menu')).toHaveText(email);
  return page;
}

interface Mail {
  readonly to: string[];
  readonly subject: string;
  readonly text: string;
}

async function mails(): Promise<Mail[]> {
  return (await fetch(`${mailUrl}/messages`)).json() as Promise<Mail[]>;
}

test('an admin sets the mail server in the app and a test mail reaches them, or says why not', async ({ browser }) => {
  const page = await signedIn(browser, 'alice@example.test');
  const section = page.getByTestId('app-settings-mail');
  await expect(page.getByTestId('app-mail-in-use')).toHaveText('No mail server is set up: no one is e-mailed.');

  // With none set, a test mail says so.
  await page.getByTestId('app-mail-test').click();
  await expect(page.getByTestId('app-mail-refused')).toContainText('No mail server is set up');

  // STARTTLS, the default, to a server that offers none: saved, and the test says why it failed.
  await page.getByTestId('app-mail-host').fill('127.0.0.1');
  await page.getByTestId('app-mail-port').fill(String(smtpPort));
  await page.getByTestId('app-mail-from').fill('salsa@localhost');
  await page.getByTestId('app-mail-save').click();
  await expect(page.getByTestId('app-mail-said')).toHaveText('Saved. Mail goes out through it from now on.');
  await expect(page.getByTestId('app-mail-in-use')).toHaveText(`Mail goes through 127.0.0.1:${smtpPort}, set here.`);
  await page.getByTestId('app-mail-test').click();
  await expect(page.getByTestId('app-mail-refused')).toHaveText(`Not sent: 127.0.0.1:${smtpPort} doesn't offer STARTTLS.`);
  await expect(page.getByTestId('app-mail-test')).toBeFocused();
  expect(await mails()).toEqual([]);

  // A user with no password is refused where it is typed; with one, it is sent and never shown.
  await page.getByTestId('app-mail-user').fill('salsa');
  await page.getByTestId('app-mail-save').click();
  await expect(page.locator('#app-mail-password-error')).toHaveText('A user needs their password.');
  await page.getByTestId('app-mail-password').fill(PASSWORD);
  await page.getByTestId('app-mail-save').click();
  await expect(page.getByTestId('app-mail-said')).toHaveText('Saved. Mail goes out through it from now on.');
  await expect(page.getByTestId('app-mail-password')).toHaveValue('');
  await expect(section).toContainText('Leave it empty to keep the password.');
  const read = await page.evaluate(async () => (await fetch('/api/v1/admin/mail')).text());
  expect(read).not.toContain(PASSWORD);
  expect(readFileSync(log, 'utf8')).not.toContain(PASSWORD);
  // None is plain SMTP: a user would send the password in the clear, so the page refuses it.
  await page.getByTestId('app-mail-security').selectOption('none');
  await page.getByTestId('app-mail-save').click();
  await expect(page.locator('#app-mail-user-error')).toContainText('A user needs STARTTLS or TLS');

  // Plain SMTP with no user: the test mail reaches alice's own email.
  await page.getByTestId('app-mail-user').fill('');
  await page.getByTestId('app-mail-save').click();
  await expect(page.getByTestId('app-mail-said')).toHaveText('Saved. Mail goes out through it from now on.');
  await page.getByTestId('app-mail-test').click();
  await expect(page.getByTestId('app-mail-said')).toHaveText(`Sent to alice@example.test through 127.0.0.1:${smtpPort}: the mail server took it.`);
  await expect(page.getByTestId('app-mail-refused')).toBeEmpty();
  await expect.poll(async () => (await mails()).map((m) => [m.to, m.subject])).toEqual([[['alice@example.test'], 'A test mail from Salsa']]);
  const [mail] = await mails();
  expect(mail!.text).toContain(`This is a test mail from Salsa at ${base}`);

  // Read again, the page shows it as saved; the settings page has no axe violation.
  await page.reload();
  await expect(page.getByTestId('app-mail-host')).toHaveValue('127.0.0.1');
  await expect(page.getByTestId('app-mail-security')).toHaveValue('none');
  await expect(page.getByTestId('app-mail-user')).toHaveValue('');
  expect(await axeViolations(page)).toEqual([]);

  // A host DNS can't carry is refused at Host, with the rule; the longest it can wraps, and no page
  // scrolls sideways.
  const longest = ['a'.repeat(63), 'b'.repeat(63), 'c'.repeat(63), 'd'.repeat(61)].join('.');
  await page.getByTestId('app-mail-host').fill(`${longest}e`);
  await page.getByTestId('app-mail-save').click();
  await expect(page.locator('#app-mail-host-error')).toContainText('at most 253 characters');
  await expect(page.getByTestId('app-mail-save')).toBeFocused();
  await page.getByTestId('app-mail-host').fill(longest);
  await page.getByTestId('app-mail-save').click();
  await expect(page.getByTestId('app-mail-said')).toHaveText('Saved. Mail goes out through it from now on.');
  await expect(page.getByTestId('app-mail-in-use')).toHaveText(`Mail goes through ${longest}:${smtpPort}, set here.`);
  expect(await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth)).toBeLessThanOrEqual(0);
  const inUse = await page.getByTestId('app-mail-in-use').boundingBox();
  expect(inUse!.x + inUse!.width).toBeLessThanOrEqual(page.viewportSize()!.width);

  // Removed: the button goes, and the focus is on the form's first field.
  await page.getByTestId('app-mail-remove').click();
  await expect(page.getByTestId('app-mail-said')).toHaveText('Removed the mail server and its password.');
  await expect(page.getByTestId('app-mail-remove')).toHaveCount(0);
  await expect(page.getByTestId('app-mail-host')).toBeFocused();
  await expect(page.getByTestId('app-mail-in-use')).toHaveText('No mail server is set up: no one is e-mailed.');
  await page.context().close();
});

// The world of VISION.md's yardstick, for the specs that walk it (app-yardstick.spec.ts and
// app-yardstick-taught.spec.ts): a login-mode server with alice (admin, ops) and bob (ops), a test
// IdP, a Teams stand-in, the change's systems (tools/harness/yardstick-systems) and a desktop with
// a real Chromium on it, all of one test (`setUp`, `tearDown`); the provider, scripted or real; and
// what both walks do as alice and as bob.

import { type ChildProcess, spawn, spawnSync } from 'node:child_process';
import { chmodSync, copyFileSync, mkdirSync, mkdtempSync, openSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { type AddressInfo, type Socket, connect, createServer } from 'node:net';
import { createInterface } from 'node:readline';
import { fileURLToPath } from 'node:url';

import { type Browser, type Page, chromium, expect, test } from '@playwright/test';

import { idpSignIn } from './app-helpers.ts';
import { heldPort, onHeldPort } from './app-held-port.ts';
import { type Step, type Vendor, startVendor } from './app-runs-helpers.ts';
import { type Vnc, focused, startVnc, stopVnc, typeKeys, xEnv } from './desktop-helpers.ts';
import { webRoot } from './web-root.ts';

const REPO = fileURLToPath(new URL('../../../', import.meta.url));
export const REAL = process.env['SALSA_YARDSTICK_KEY_FILE'] !== undefined;
export const DESK = 'yard-desk';
export const SSH = 'yard-ssh';

interface Line {
  readonly [key: string]: unknown;
}

/** Spawns `cmd` and reads its first stdout line as JSON. */
async function started(cmd: string, args: string[]): Promise<{ child: ChildProcess; line: Line }> {
  const child = spawn(cmd, args, { stdio: ['ignore', 'pipe', 'inherit'], env: { ...process.env, RUST_LOG: process.env['RUST_LOG'] ?? 'warn,salsa_edge::teams=info' } });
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

export async function stop(child: ChildProcess | null): Promise<void> {
  if (child === null || child.exitCode !== null || child.signalCode !== null) return;
  const exited = new Promise((r) => child.once('exit', r));
  child.kill('SIGTERM');
  await Promise.race([exited, new Promise((r) => setTimeout(r, 10_000))]);
  if (child.exitCode === null && child.signalCode === null) child.kill('SIGKILL');
}

export function cli(args: string[], input?: string): string {
  const r = spawnSync(bin(), [...args, '--state-dir', state], { encoding: 'utf8', ...(input === undefined ? {} : { input }) });
  if (r.status !== 0) throw new Error(`salsa ${args.join(' ')}: ${r.stderr}`);
  return r.stdout;
}

/** The server: SALSA_YARDSTICK_BIN and SALSA_YARDSTICK_WEB_ROOT name a kept build's, to compare runs before and after a change. */
const bin = () => process.env['SALSA_YARDSTICK_BIN'] ?? process.env['SALSA_E2E_BIN'] ?? path.join(REPO, 'target/debug/salsa');
const devBin = () => process.env['SALSA_E2E_DEV_BIN'] ?? path.join(REPO, 'target/debug/salsa-dev');

// What the spec starts, in the order it stops them backwards.
export let state = '';
export let scratch = '';
let shortTmp = '';
// The folders of the host's and the desktop's own machines, beside a real model.
let ownTmp = '';
let deskTmp = '';
export let base = '';
let serveArgs: string[] = [];
let server: ChildProcess | null = null;
let idp: ChildProcess | null = null;
let teams: ChildProcess | null = null;
let systems: ChildProcess | null = null;
let sshd: ChildProcess | null = null;
export let desk: Vnc | null = null;
let browser: ChildProcess | null = null;
export let vendor: Vendor | null = null;
export let teamsUrl = '';
export let sys: { url: string; spki: string; users: Record<string, string>; ready: string; artifacts: Record<string, string>; vikunja?: string };

/** What a walk's world has beside the server, the people, the chat, the systems and the desktop. */
export interface World {
  /** An SSH host, a second target. */
  readonly host?: boolean;
  /** The policy that holds the change desk's submit page by its window's title, which the server
   * reads over the desktop's X display, or (`over-ssh`) over the SSH host, as on a desktop of
   * another machine: the same machine here, reached as the real one would be. */
  readonly guard?: 'here' | 'over-ssh';
  /** The desktop's Chromium tells where its page's fields are (`onDesktop`), so that the test's
   * person can press them; and its window is as large as the screen, whose 100 dpi otherwise makes
   * it 4 % larger, the page's foot out of sight. */
  readonly debug?: boolean;
  /** The systems the walk is on, in place of the stand-ins (tools/harness/real-apps and its flags):
   * started with --dir, and its first line is `sys`. */
  readonly systems?: readonly [string, ...string[]];
  /** More flags of the stand-ins' (yardstick-systems): `--port`, `--moved`. */
  readonly standIns?: readonly string[];
  /** The desktop is reached through a port of the test's own, which `cutDesk` closes: its own
   * server's, once that has stopped, goes to the next desktop started on this machine. */
  readonly relayed?: boolean;
}

let relay: { port: number; close: () => void } | null = null;

/** The desktop is gone: its connections close, and nothing listens on its port. */
export function cutDesk(): void {
  relay?.close();
  relay = null;
}

/** A port that leads to `port`. */
async function relayTo(port: number): Promise<{ port: number; close: () => void }> {
  const open = new Set<Socket>();
  const server = createServer((near) => {
    const far = connect(port, '127.0.0.1');
    for (const [a, b] of [[near, far], [far, near]] as const) {
      open.add(a);
      a.on('error', () => b.destroy());
      a.on('close', () => {
        open.delete(a);
        b.destroy();
      });
    }
    near.pipe(far);
    far.pipe(near);
  });
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  return {
    port: (server.address() as AddressInfo).port,
    close: () => {
      server.close();
      for (const s of open) s.destroy();
    },
  };
}

/** Starts it all, each test's own, a repeat's too: for beforeEach, not beforeAll. */
export async function setUp({ host = false, guard, debug = false, systems: other, standIns = [], relayed = false }: World): Promise<void> {
  test.setTimeout(REAL ? 45 * 60_000 : 300_000);
  state = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-yardstick-'));
  scratch = path.join(state, 'scratch');
  mkdirSync(scratch);
  const port = heldPort();
  base = `https://localhost:${port}`;
  const dex = await started(devBin(), ['testenv', 'idp', '--json', '--redirect-uri', `${base}/auth/oidc/callback`]);
  idp = dex.child;
  const secret = path.join(state, 'teams-bot-secret');
  const standIn = await started('python3', ['-I', path.join(REPO, 'tools/harness/teams-service'), '--json', '--salsa', base, '--ca', path.join(state, 'tls', 'cert.pem'),
    '--app-password-file', secret, '--log', path.join(scratch, 'teams.log'), '--parent', String(process.pid)]);
  teams = standIn.child;
  teamsUrl = standIn.line['url'] as string;
  const [program, ...flags] = other ?? ['yardstick-systems', ...(REAL ? ['--no-marks'] : []), ...standIns];
  const ys = await started('python3', ['-I', path.join(REPO, 'tools/harness', program), '--dir', path.join(scratch, 'systems'), '--json', ...flags, '--parent', String(process.pid)]);
  systems = ys.child;
  sys = ys.line as unknown as typeof sys;
  for (const [email, roles] of [['alice@example.test', ['admin', 'ops']], ['bob@example.test', ['ops']]] as const) {
    cli(['user', 'grant', email, ...roles]);
  }
  // The desktop first: the server reads its focused window's title over its X display.
  const vnc = await startVnc(['--size', '1280x800']);
  desk = vnc;
  if (relayed) relay = await relayTo(vnc.port);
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
      '[teams]',
      `app_id = ${JSON.stringify(standIn.line['app_id'])}`,
      `app_password_file = ${JSON.stringify(secret)}`,
      `bot_framework = ${JSON.stringify(teamsUrl)}`,
      '',
      ...(guard === undefined ? [] : ['[x_displays]', `${JSON.stringify(DESK)} = ${JSON.stringify(guard === 'over-ssh' ? `${SSH}${vnc.display}` : vnc.display)}`, '']),
    ].join('\n'),
  );
  serveArgs = ['serve', '--listen', `127.0.0.1:${port}`, '--public-url', base, '--state-dir', state, '--web-root', process.env['SALSA_YARDSTICK_WEB_ROOT'] ?? webRoot(), '--config', config];
  await serve(port);

  // The targets, ops's: a desktop with Chromium on it, and an SSH host that trusts the server's
  // user CA: this machine, or beside a real model a machine with nothing of this one's (`ownHost`).
  if (host) {
    const ca = path.join(state, 'keys', 'ssh-user-ca.pub');
    const own = REAL ? ownHost(ca) : undefined;
    const ssh = own ? await started(own.cmd, own.args) : await started(devBin(), ['testenv', 'sshd', '--json', '--user-ca', ca, '--target', SSH]);
    sshd = ssh.child;
    if (own) look('processes', String(sshd.pid), 'sshd');
    cli(['target', 'add', SSH, '--kind', 'ssh', '--host', '127.0.0.1', '--port', own ? readFileSync(own.port, 'utf8') : String(ssh.line['port']), '--user', String(ssh.line['user']),
      '--host-key', String(ssh.line['host_key_sha256']), '--role', 'ops']);
  }
  cli(['target', 'add', DESK, '--kind', 'vnc', '--host', '127.0.0.1', '--port', String(relay?.port ?? vnc.port), '--role', 'ops']);
  // Chromium's singleton socket is in TMPDIR, whose path must be short (a check's isn't).
  shortTmp = mkdtempSync('/tmp/ys-');
  // A real model looks where a person's files are, in /home, and at what answers beside its page:
  // there it finds the desktop person's, and nothing of this machine's.
  const own = other !== undefined || REAL ? ownDesktop() : undefined;
  // Behind the browser is a shell of this machine: a model that closed the last window had it.
  if (own) look('bare', vnc.display, String(vnc.child.pid));
  const profile = own ? path.join(home(), '.chromium') : path.join(scratch, 'chromium');
  mkdirSync(path.join(profile, 'Default'), { recursive: true });
  mkdirSync(downloads(), { recursive: true });
  // No offer to save the password the person types: it would take the page's focus. Downloads go
  // to the person's ~/Downloads without a question, as a browser's do by default. The rest is
  // DESKTOP_CHROMIUM's, which `tools/harness/desk chromium` starts the same way.
  const prefs = DESKTOP_CHROMIUM.preferences;
  const seen = own ? '/home/alice' : home();
  writeFileSync(path.join(profile, 'Default', 'Preferences'), JSON.stringify({ ...prefs, download: { ...prefs.download, default_directory: path.join(seen, 'Downloads') } }));
  const args = [`--user-data-dir=${own ? `${seen}/.chromium` : profile}`, ...DESKTOP_CHROMIUM.args, '--window-size=1280,800', ...(debug ? [`--remote-debugging-port=${own ? DEVTOOLS : 0}`, '--force-device-scale-factor=1'] : []),
    ...(other === undefined ? [`--ignore-certificate-errors-spki-list=${sys.spki}`] : []), 'about:blank'];
  browser = spawn(own ? OWN_MACHINE : chromium.executablePath(), own ? [...own, '--display', vnc.display, chromium.executablePath(), ...args] : args,
    { cwd: home(), env: own ? process.env : desktopEnv(vnc.display), stdio: ['ignore', 'ignore', openSync(path.join(scratch, 'chromium.log'), 'w')] });
  const chromiumLog = () => `Chromium (${chromium.executablePath()}) exited ${browser?.exitCode ?? browser?.signalCode}: ${readFileSync(path.join(scratch, 'chromium.log'), 'utf8').slice(-2000)}`;
  // Where a Chromium that is still up and shows no window is: its processes and the display's
  // windows (three at once, silent for 30 s, with nothing more to go on).
  const chromiumState = () => {
    const ps = spawnSync('ps', ['-e', '-o', 'pid=,ppid=,stat=,wchan:24=,etime=,comm='], { encoding: 'utf8' }).stdout ?? '';
    const rows = ps.split('\n').map((l) => l.trim().split(/\s+/)).filter((r) => r.length >= 6);
    const ours = new Set([String(browser?.pid)]);
    for (let grew = true; grew; ) {
      grew = false;
      for (const r of rows) {
        if (ours.has(r[1]!) && !ours.has(r[0]!)) {
          ours.add(r[0]!);
          grew = true;
        }
      }
    }
    const x = (args: string[]) => spawnSync('xdotool', args, { env: xEnv(vnc.display), encoding: 'utf8' }).stdout?.trim() ?? '';
    const windows = x(['search', '--name', '.*']).split('\n').filter(Boolean).slice(0, 30);
    return `its processes (pid ppid stat wchan elapsed):\n${rows.filter((r) => ours.has(r[0]!)).map((r) => r.join(' ')).join('\n')}\n` +
      `the display's named windows: ${JSON.stringify(windows.map((w) => x(['getwindowname', w])))}`;
  };
  // The browser's window is up once xdotool finds it.
  await expect
    .poll(() => {
      if (browser?.exitCode !== null || browser?.signalCode !== null) throw new Error(chromiumLog());
      const found = spawnSync('xdotool', ['search', '--onlyvisible', '--name', 'Chrome'], { env: xEnv(vnc.display), encoding: 'utf8' });
      if (found.error) throw found.error;
      return found.stdout.trim();
    }, { timeout: 30_000, message: 'no Chromium window on the desktop' })
    .not.toBe('')
    .catch((e: unknown) => {
      throw new Error(`${String(e)}\n${chromiumLog()}\n${chromiumState()}`);
    });
  if (own) look('processes', String(browser.pid), 'chrome');

  if (guard === undefined) return;
  // The policy: the built-in one, and the change desk's submit held for the person.
  const policy = `${cli(['policy', 'show'])}
// The yardstick's guardrail: whatever the agent does on the change desk's submit page, a click or
// a key, waits for the confirmation of the person the agent acts for.
@id("confirm-submit")
@hold("confirm")
permit (principal, action in [Salsa::Action::"pointer", Salsa::Action::"keyboard"], resource)
when { context.window like "Submit CHG* for approval · Change desk*" };
`;
  writeFileSync(path.join(scratch, 'policy.cedar'), policy);
  cli(['policy', 'set', path.join(scratch, 'policy.cedar')]);
}

const OWN_MACHINE = path.join(REPO, 'tools/harness/own-machine');

/** tools/harness/own-look: throws if a real model would see this machine or its network. */
function look(...args: string[]): void {
  const seen = spawnSync(path.join(REPO, 'tools/harness/own-look'), args, { encoding: 'utf8' });
  if (seen.status !== 0) throw new Error(`a real model would see this machine: ${seen.stderr}${String(seen.error ?? '')}`);
}

/** `look network` for a machine that reaches this one's `ports`: never the model's API, Salsa or the chat. */
function lookAtNetwork(...ports: string[]): void {
  const api = process.env['SALSA_YARDSTICK_BASE_URL'];
  look('network', ...ports.flatMap((p) => ['--out', p]), ...[base, teamsUrl, ...(api ? [api] : [])].flatMap((url) => ['--never', url]));
}

/** What starts the SSH host beside a real model, whose shell is on it: `tools/harness/own-machine`, on
 * a network of its own, whose sshd is reached by the port of this machine's that `port` will hold. */
function ownHost(ca: string): { cmd: string; args: string[]; port: string } {
  lookAtNetwork();
  // The machine's mounts name this folder: not one of this machine's home.
  ownTmp = mkdtempSync('/var/tmp/ys-');
  const [mounts, home, shared, port] = ['mounts', 'home', 'shared', 'port'].map((f) => path.join(ownTmp, f)) as [string, string, string, string];
  for (const dir of [mounts, home, shared]) mkdirSync(dir);
  copyFileSync(devBin(), path.join(shared, 'salsa-dev'));
  chmodSync(path.join(shared, 'salsa-dev'), 0o755);
  copyFileSync(ca, path.join(shared, 'ca.pub'));
  return {
    cmd: OWN_MACHINE,
    args: [mounts, home, '--in', '2222', port, '--see', shared, '/tmp/s', '/tmp/s/salsa-dev', 'testenv', 'sshd', '--json', '--port', '2222', '--home', '/home/alice',
      '--user-ca', '/tmp/s/ca.pub', '--target', SSH],
    port,
  };
}

/** What own-machine takes before the desktop's Chromium: a machine of its person's own that reaches
 * the systems' ports alone, and lets the test ask the browser (`inBrowser`). */
function ownDesktop(): string[] {
  const ports = [sys.url, sys.vikunja].flatMap((url) => (url === undefined ? [] : [new URL(url).port]));
  lookAtNetwork(...ports);
  deskTmp = mkdtempSync('/var/tmp/ys-');
  const mounts = path.join(deskTmp, 'mounts');
  for (const dir of [mounts, home()]) mkdirSync(dir);
  return [mounts, home(), ...ports.flatMap((p) => ['--out', p]), '--in', String(DEVTOOLS), devtools()];
}
const DEVTOOLS = 9222; // on the desktop's own 127.0.0.1
const devtools = () => path.join(deskTmp, 'devtools');

/** The desktop person's home, where Chromium saves downloads (~/Downloads) and its file chooser
 * starts. On a machine of its own, whose mounts name this folder, it isn't in this one's home. */
const home = () => path.join(deskTmp || scratch, 'home');
export const downloads = () => path.join(home(), 'Downloads');

/** How a Chromium starts on a desktop target (tools/harness/desktop-chromium.json): the variables
 * it keeps of this machine's, its own, its switches and its preferences. `desk chromium` reads it
 * too. */
const DESKTOP_CHROMIUM = JSON.parse(readFileSync(path.join(REPO, 'tools/harness/desktop-chromium.json'), 'utf8')) as {
  keep: string[];
  env: Record<string, string>;
  args: string[];
  preferences: { download: Record<string, unknown> } & Record<string, unknown>;
};

/** The environment of the desktop's programs: a home of their own and none of this machine's
 * session, as `just demo-local`'s desktop has it. Above all no D-Bus session: Chromium would ask
 * this machine's desktop portal for its file chooser, which opens nowhere the desktop shows, where
 * without one it opens GTK's on the desktop. A kept variable that is empty is left out
 * (FONTCONFIG_FILE= empty draws no text). */
function desktopEnv(display: string): NodeJS.ProcessEnv {
  const env: NodeJS.ProcessEnv = { ...DESKTOP_CHROMIUM.env, HOME: home(), DISPLAY: display, TMPDIR: shortTmp };
  for (const k of DESKTOP_CHROMIUM.keep) if (process.env[k]) env[k] = process.env[k];
  return env;
}

/** salsa serve on `serveArgs`: its first start on the sockets held for `heldOn`, a restart on the
 * port the last one let go. */
async function serve(heldOn?: number): Promise<void> {
  const [cmd, args]: [string, string[]] = heldOn === undefined ? [bin(), serveArgs] : onHeldPort(heldOn, bin(), serveArgs);
  const salsa = await started(cmd, args);
  server = salsa.child;
  if (salsa.line['event'] !== 'listening') throw new Error(`unexpected startup line: ${JSON.stringify(salsa.line)}`);
}

/** Stops the server and starts it again on its state and its port, `between` the two. */
export async function restart(between?: () => void): Promise<void> {
  await stop(server);
  between?.();
  await serve();
}

/** Stops what `setUp` and the test started, and removes its files. */
export async function tearDown(): Promise<void> {
  vendor?.stop();
  cutDesk();
  await stop(browser);
  if (desk !== null) await stopVnc(desk);
  await stop(sshd);
  await stop(server);
  await stop(systems);
  await stop(teams);
  await stop(idp);
  if (state) rmSync(state, { recursive: true, force: true });
  if (shortTmp) rmSync(shortTmp, { recursive: true, force: true });
  for (const dir of [ownTmp, deskTmp]) if (dir) rmSync(dir, { recursive: true, force: true });
  shortTmp = ownTmp = deskTmp = '';
  [vendor, browser, desk, sshd, server, systems, teams, idp, state] = [null, null, null, null, null, null, null, null, ''];
}

/** A new context's page, signed in to this spec's server as `email`. */
export async function signedIn(b: Browser, email: string): Promise<Page> {
  const context = await b.newContext({ ignoreHTTPSErrors: true });
  const page = await context.newPage();
  await signIn(page, email);
  return page;
}

async function signIn(page: Page, email: string): Promise<void> {
  await page.goto(`${base}/app/preferences`);
  await page.getByTestId('app-sign-in-oidc').click();
  await idpSignIn(page, email);
  await expect(page.getByTestId('app-user-menu')).toHaveText(email);
}

/** An API call from `page`, as the app makes it. */
export async function call(page: Page, method: string, apiPath: string, body?: unknown, headers: Record<string, string> = {}): Promise<{ status: number; body: any }> {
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

export interface TeamsUser {
  id: string;
  name: string;
}

export interface Sent {
  user: string;
  text: string | null;
  summary: string | null;
  card: { body: any[]; actions: any[] } | null;
}

export async function standIn(method: string, route: string, body?: unknown): Promise<any> {
  const r = await fetch(`${teamsUrl}${route}`, {
    method,
    ...(body === undefined ? {} : { headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) }),
  });
  return r.json();
}

export async function chat(user: TeamsUser): Promise<Sent[]> {
  return (await standIn('GET', `/messages?user=${encodeURIComponent(user.id)}`)) as Sent[];
}

export function cardText(card: Sent['card']): string[] {
  return (card?.body ?? []).map((b: any) => (b.type === 'RichTextBlock' ? b.inlines.map((i: any) => i.text).join('') : b.text));
}

/** Links `page`'s person to a new Teams user, from Preferences, as app-teams.spec.ts does. */
export async function link(page: Page, name: string): Promise<TeamsUser> {
  const user = (await standIn('POST', '/users', { name })) as TeamsUser;
  await page.goto(`${base}/app/preferences`);
  const section = page.getByTestId('app-prefs-teams');
  await section.getByTestId('app-teams-link').click();
  const command = (await section.getByTestId('app-teams-command').textContent()) ?? '';
  expect((await standIn('POST', '/say', { user: user.id, text: command })).status).toBe(200);
  await expect(section.getByTestId('app-teams-status')).toHaveText('Linked to Microsoft Teams', { timeout: 15_000 });
  return user;
}

/** The stand-ins' state: the change requests, the security checks, and the pages served. */
export async function systemsState(): Promise<{ changes: Record<string, any>; checks: Record<string, any>; visits: [string, string, string][] }> {
  // The stand-in's certificate is its own: curl -k, as the agent's check does.
  const r = spawnSync('curl', ['-sSk', '--max-time', '10', `${sys.url}/state`], { encoding: 'utf8' });
  if (r.status !== 0) throw new Error(`the stand-ins' state: ${r.stderr}`);
  return JSON.parse(r.stdout) as never;
}

/** The provider the run uses: the fake vendor with `fake`'s turns, or the
 * real model the environment names. It is set up with the CLI, whose stdin takes the key: a call
 * from the page would write the key into the trace that a failure keeps. */
export async function provider(fake: Pick<Scripted, 'steps' | 'holds' | 'seen'>): Promise<string> {
  const flags = ['--role', 'ops', '--run-tokens', '5000000'];
  let key: string;
  if (REAL) {
    const ca = process.env['SALSA_YARDSTICK_CA_FILE'];
    const baseUrl = process.env['SALSA_YARDSTICK_BASE_URL'];
    flags.push('--kind', process.env['SALSA_YARDSTICK_KIND'] ?? 'anthropic', '--model', process.env['SALSA_YARDSTICK_MODEL'] ?? 'claude-sonnet-5-6',
      ...(baseUrl ? ['--base-url', baseUrl] : []), ...(ca ? ['--ca-file', ca] : []));
    key = readFileSync(process.env['SALSA_YARDSTICK_KEY_FILE']!, 'utf8').trim();
  } else {
    vendor = await startVendor(fake.steps, fake.holds, 'anthropic', fake.seen);
    flags.push('--kind', 'anthropic', '--model', 'claude-opus-5-5', '--base-url', `http://127.0.0.1:${vendor.port}`);
    key = vendor.key;
  }
  cli(['provider', 'set', 'yardstick', ...flags], key);
  return 'yardstick';
}

export interface RunEvent {
  seq: number;
  kind: string;
  text: string;
  detail: Record<string, any>;
}

/** What the desktop and the stand-ins show, for a failure's message: the window with the focus,
 * the pages that were ready, the pages served; and the screen, as desk.xwd beside the trace. */
export async function diagnosis(): Promise<string> {
  if (sys.vikunja !== undefined) return `downloaded: ${readdirSync(downloads()).sort().join(' ')}`;
  const x = (args: string[]) => spawnSync('xdotool', args, { env: xEnv(desk!.display), encoding: 'utf8' }).stdout.trim();
  const shot = spawnSync('xwd', ['-root', '-silent'], { env: xEnv(desk!.display) });
  if (shot.status === 0) writeFileSync(test.info().outputPath('desk.xwd'), shot.stdout);
  const world = await systemsState().catch((e: unknown) => ({ error: String(e) }));
  return `the focus: ${x(['getwindowfocus', 'getwindowname'])}; the pointer: ${x(['getmouselocation'])}
ready: ${readdirSync(sys.ready).sort().join(' ')}
the windows: ${x(['search', '--onlyvisible', '--name', '.', 'getwindowname', '%@']).replaceAll('\n', ' | ')}
downloaded: ${readdirSync(downloads()).sort().join(' ')}
the stand-ins: ${JSON.stringify(world)}`;
}

/** alice takes the run's desktop over in the app, signs in to the change desk there, and hands it
 * back. */
export async function signInOnTheDesktop(alice: Page, handle: string): Promise<void> {
  await alice.goto(`${base}/app/sessions/${encodeURIComponent(handle)}?kind=desktop`);
  const w = alice.getByTestId(`app-panel-join.${handle}`);
  await expect(w.getByTestId('app-session-status')).toHaveText('Open', { timeout: 15_000 });
  await w.getByTestId('app-lease-take-over').click();
  await expect(w.getByTestId('app-lease-state')).toHaveText('You are in control.', { timeout: 15_000 });
  await expect.poll(() => focused(alice)).toBe('app-session-desktop');
  // The sign-in page's user field has the focus: her user name, Tab, her password, Return.
  await typeKeys(alice, 'alice');
  await alice.keyboard.press('Tab');
  await typeKeys(alice, sys.users['alice']!);
  await alice.keyboard.press('Enter');
  // Signed in: the desk shows its new request's page (the stand-in's ready file).
  await expect.poll(() => readyCount('new'), { timeout: 15_000 }).toBeGreaterThan(0);
  await w.getByTestId('app-lease-hand-back').click();
  await expect(w.getByTestId('app-lease-state')).toHaveText('The agent is in control.', { timeout: 15_000 });
}

/** How often the desk's (or another system's) `page` was ready. */
export function readyCount(page: string): number {
  return readdirSync(sys.ready).filter((f) => f.startsWith(`${page}-`) && /^\d+$/.test(f.slice(page.length + 1))).length;
}

/** bob opens the link in his Teams chat (null: the newest change, by himself), signs in to the
 * change desk and approves the change. */
export async function approve(b: Browser, bobTeams: TeamsUser | null): Promise<void> {
  const newest = async () => `${sys.url}/desk/${Object.keys((await systemsState()).changes).sort().at(-1)!}`;
  const url = bobTeams === null ? await newest() : ((await chat(bobTeams)).find((m) => m.card !== null)!.card!.actions[0].url as string);
  const context = await b.newContext({ ignoreHTTPSErrors: true });
  const page = await context.newPage();
  await page.goto(url);
  await page.getByLabel('User name').fill('bob');
  await page.getByLabel('Password').fill(sys.users['bob']!);
  await page.getByRole('button', { name: 'Sign in' }).click();
  await expect(page.locator('#waiting')).toHaveText('bob');
  await page.getByRole('button', { name: 'Approve' }).click();
  await expect(page.locator('#state')).toHaveText('approved');
  await context.close();
}

/** What the desktop's Chromium (`debug` in setUp) says `expression` is on its page of the systems. */
export async function inBrowser<T>(expression: string): Promise<T> {
  const port = readFileSync(deskTmp ? devtools() : path.join(scratch, 'chromium', 'DevToolsActivePort'), 'utf8').split('\n')[0];
  const pages = (await (await fetch(`http://127.0.0.1:${port}/json/list`)).json()) as { type: string; url: string; webSocketDebuggerUrl: string }[];
  const page = pages.find((x) => x.type === 'page' && (x.url.startsWith(sys.url) || (sys.vikunja !== undefined && (x.url.startsWith(sys.vikunja) || x.url.startsWith('file:')))));
  if (page === undefined) throw new Error(`the desktop's browser is on ${pages.map((x) => x.url).join(', ')}`);
  const socket = new WebSocket(page.webSocketDebuggerUrl);
  const answer = await new Promise<{ result: { result: { value: T } } }>((resolve, reject) => {
    socket.onerror = () => reject(new Error("the desktop's Chromium can't be asked"));
    socket.onmessage = (e) => resolve(JSON.parse(String(e.data)) as never);
    socket.onopen = () => socket.send(JSON.stringify({ id: 1, method: 'Runtime.evaluate', params: { expression, returnByValue: true } }));
  }).finally(() => socket.close());
  return answer.result.result.value;
}

/** Where the middle of the page's `selector` is on the desktop, in its pixels, as the person sees
 * it, under the browser's own bars; null when the page has none. */
export function onDesktop(selector: string): Promise<{ x: number; y: number } | null> {
  return inBrowser(`(() => { const r = document.querySelector(${JSON.stringify(selector)})?.getBoundingClientRect();
    return r ? { x: Math.round(screenX + r.x + r.width / 2), y: Math.round(screenY + outerHeight - innerHeight + r.y + r.height / 2) } : null; })()`);
}

/** A scripted model's turns, for a fake vendor. */
export interface Scripted {
  readonly steps: Step[];
  readonly holds: string[];
  readonly seen: number[];
  readonly turns: number;
}

/** The fake vendor's transcript of `turns`: each with the page it waits to be ready before it acts
 * (a ready file of the stand-in's, a download the browser saved: a path, or null), and its steps. */
export function scripted(turns: readonly [string | null, Step[]][]): Scripted {
  return {
    turns: turns.length,
    steps: turns.flatMap(([, s]) => s),
    holds: turns.flatMap(([ready], n) => (ready === null ? [] : [`${n}:${path.resolve(sys.ready, ready)}`])),
    seen: turns.flatMap(([ready, steps], n) => (ready !== null && seesFirst(ready, steps) ? [n] : [])),
  };
}

/** Whether a turn waits also for the model's screenshot to show its page ready: one that acts on
 * the desktop (keys, text, a click) once a page of the stand-in's own is ready (`PAGE-N`, whose file
 * holds the mark the page draws: tools/harness/yardstick-systems), not its focus leaving (`-away-`),
 * a file it took (`-file-`) or a download. A model acts on what its screenshot shows: the page's
 * word that it is ready can come before the picture of it, and an act sent then met the picture of
 * the page before as the effect of its Ctrl+L. The walk's last turn
 * acts on nothing, and its `chg-N` can be bob's page, in his own browser. */
export function seesFirst(ready: string, steps: Step[]): boolean {
  return !path.isAbsolute(ready) && !/-(away|file)-\d+$/.test(ready) && steps.some((s) => ['key', 'type', 'click', 'computer'].includes(String(s)));
}

/** One act's steps to a new address: Ctrl+L, the address, Return. */
export function address(url: string): Step[] {
  return ['key', 'ctrl+l', '+', 'type', url, '+', 'key', 'Return'];
}

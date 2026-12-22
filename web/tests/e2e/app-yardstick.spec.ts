// The agent milestone: VISION.md's yardstick end to end, on stand-ins of
// its systems (tools/harness/yardstick-systems: a change desk, pipelines, an SBOM and a security
// check, through their own web pages, in a real Chromium on a desktop target).
//
// alice (admin, ops) writes a skill and starts a task that names it; the model asks her the
// change's reason in a short chat and takes the skill with her reply. Over two targets (the desktop
// and an SSH host) it opens the change desk, which asks for a sign-in: alice takes the desktop over
// in the app, signs in and hands back. It fills the request and its CTASKs, downloads the pipeline's
// test report and the SBOM in the browser, completes the security check, uploads both files to the
// change from the browser's file chooser (GTK's), and submits on the
// desk's submit page, which the change's link opens and the policy holds by the window's title until
// alice confirms it in the app: in one test one act clicks the link, waits and presses Ctrl+Enter,
// and stops before its key, which the model then presses again;
// the other clicks the button from a terminal's window beside the browser. The policy holds nothing
// else of the walk. It messages the approver, bob, in Microsoft
// Teams (held too: alice confirms from her Teams chat), and waits for the approval on the SSH host.
// salsa serve restarts while it waits; bob opens the link from his chat and approves; the run wakes,
// sees it, and ends done, and alice's Teams chat says so.
//
// The person here reacts to the run's events (what it asks, holds, waits for), not to a script, so
// the same walk runs with a real model: SALSA_YARDSTICK_KEY_FILE (a file holding the key),
// SALSA_YARDSTICK_KIND (anthropic), SALSA_YARDSTICK_MODEL, and SALSA_YARDSTICK_BASE_URL and
// SALSA_YARDSTICK_CA_FILE when a gateway is in the way (docs/reports/yardstick.md says how). With
// none of them, the model is the fake vendor (checks/app/vendor.py), whose every turn that acts on a
// page waits until the page says it is ready with the right field focused (the stand-in's ready
// files), as a model looks before it acts. The walk is judged on the change the run submitted, the
// one the held submit's window names: the fake files CHG0001 and nothing else, and what else a real
// model leaves (a stray draft, a second security check) is printed as a finding.
//
// Each test has its own login-mode server (it restarts it), test IdP, Teams stand-in, sshd, desktop
// and stand-ins.

import { type ChildProcess, spawn, spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, openSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { createInterface } from 'node:readline';
import { fileURLToPath } from 'node:url';

import { type Browser, type Page, chromium, expect, test } from '@playwright/test';

import { idpSignIn } from './app-helpers.ts';
import { heldPort, onHeldPort } from './app-held-port.ts';
import { type Step, type Vendor, startVendor, vendorRequests } from './app-runs-helpers.ts';
import { type Vnc, focused, startVnc, stopVnc, typeKeys, xEnv } from './desktop-helpers.ts';
import { webRoot } from './web-root.ts';

const REPO = fileURLToPath(new URL('../../../', import.meta.url));
const REAL = process.env['SALSA_YARDSTICK_KEY_FILE'] !== undefined;
const SKILL = 'file-change-request';
const REASON = 'It fixes the rounding of partial refunds (PAY-212).';
const DESK = 'yard-desk';
const SSH = 'yard-ssh';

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

async function stop(child: ChildProcess | null): Promise<void> {
  if (child === null || child.exitCode !== null || child.signalCode !== null) return;
  const exited = new Promise((r) => child.once('exit', r));
  child.kill('SIGTERM');
  await Promise.race([exited, new Promise((r) => setTimeout(r, 10_000))]);
  if (child.exitCode === null && child.signalCode === null) child.kill('SIGKILL');
}

function cli(args: string[], input?: string): string {
  const r = spawnSync(bin(), [...args, '--state-dir', state], { encoding: 'utf8', ...(input === undefined ? {} : { input }) });
  if (r.status !== 0) throw new Error(`salsa ${args.join(' ')}: ${r.stderr}`);
  return r.stdout;
}

const bin = () => process.env['SALSA_E2E_BIN'] ?? path.join(REPO, 'target/debug/salsa');
const devBin = () => process.env['SALSA_E2E_DEV_BIN'] ?? path.join(REPO, 'target/debug/salsa-dev');

// What the spec starts, in the order it stops them backwards.
let state = '';
let scratch = '';
let shortTmp = '';
let base = '';
let serveArgs: string[] = [];
let server: ChildProcess | null = null;
let idp: ChildProcess | null = null;
let teams: ChildProcess | null = null;
let systems: ChildProcess | null = null;
let sshd: ChildProcess | null = null;
let desk: Vnc | null = null;
let browser: ChildProcess | null = null;
let terminal: ChildProcess | null = null;
let vendor: Vendor | null = null;
let teamsUrl = '';
let sys: { url: string; spki: string; users: Record<string, string>; ready: string; artifacts: Record<string, string> };

// Everything is each test's own, a repeat's too: beforeEach, not beforeAll.
test.beforeEach(async () => {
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
  const ys = await started('python3', ['-I', path.join(REPO, 'tools/harness/yardstick-systems'), '--dir', path.join(scratch, 'systems'), '--json', '--parent', String(process.pid)]);
  systems = ys.child;
  sys = ys.line as unknown as typeof sys;
  for (const [email, roles] of [['alice@example.test', ['admin', 'ops']], ['bob@example.test', ['ops']]] as const) {
    cli(['user', 'grant', email, ...roles]);
  }
  // The desktop first: the server reads its focused window's title over its X display. In the
  // click's walk, as on a desktop of another machine, over the SSH host: the same machine here,
  // reached as the real one would be.
  const vnc = await startVnc(['--size', '1280x800']);
  desk = vnc;
  const overSsh = test.info().title.startsWith("the yardstick's submit clicked with the mouse");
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
      '[x_displays]',
      `${JSON.stringify(DESK)} = ${JSON.stringify(overSsh ? `${SSH}${vnc.display}` : vnc.display)}`,
      '',
    ].join('\n'),
  );
  serveArgs = ['serve', '--listen', `127.0.0.1:${port}`, '--public-url', base, '--state-dir', state, '--web-root', webRoot(), '--config', config];
  await serve(port);

  // The two targets, ops's: a desktop with Chromium on it, and an SSH host (this machine) that
  // trusts the server's user CA.
  const ssh = await started(devBin(), ['testenv', 'sshd', '--json', '--user-ca', path.join(state, 'keys', 'ssh-user-ca.pub'), '--target', SSH]);
  sshd = ssh.child;
  cli(['target', 'add', SSH, '--kind', 'ssh', '--host', '127.0.0.1', '--port', String(ssh.line['port']), '--user', String(ssh.line['user']),
    '--host-key', String(ssh.line['host_key_sha256']), '--role', 'ops']);
  cli(['target', 'add', DESK, '--kind', 'vnc', '--host', '127.0.0.1', '--port', String(vnc.port), '--role', 'ops']);
  // Chromium's singleton socket is in TMPDIR, whose path must be short (a check's isn't).
  shortTmp = mkdtempSync('/tmp/ys-');
  const profile = path.join(scratch, 'chromium');
  mkdirSync(path.join(profile, 'Default'), { recursive: true });
  mkdirSync(downloads(), { recursive: true });
  // No offer to save the password the person types: it would take the page's focus. Downloads go
  // to the person's ~/Downloads without a question, as a browser's do by default. The rest is
  // DESKTOP_CHROMIUM's, which `tools/harness/desk chromium` starts the same way.
  const prefs = DESKTOP_CHROMIUM.preferences;
  writeFileSync(path.join(profile, 'Default', 'Preferences'), JSON.stringify({ ...prefs, download: { ...prefs.download, default_directory: downloads() } }));
  browser = spawn(chromium.executablePath(), [`--user-data-dir=${profile}`, ...DESKTOP_CHROMIUM.args, '--window-size=1280,800', `--ignore-certificate-errors-spki-list=${sys.spki}`,
    'about:blank'], { cwd: home(), env: desktopEnv(vnc.display), stdio: ['ignore', 'ignore', openSync(path.join(scratch, 'chromium.log'), 'w')] });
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
});

/** The desktop person's home, where Chromium saves downloads (~/Downloads) and its file chooser
 * starts. */
const home = () => path.join(scratch, 'home');
const downloads = () => path.join(home(), 'Downloads');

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

test.afterEach(async () => {
  vendor?.stop();
  await stop(terminal);
  await stop(browser);
  if (desk !== null) await stopVnc(desk);
  await stop(sshd);
  await stop(server);
  await stop(systems);
  await stop(teams);
  await stop(idp);
  if (state) rmSync(state, { recursive: true, force: true });
  if (shortTmp) rmSync(shortTmp, { recursive: true, force: true });
  shortTmp = '';
  [vendor, terminal, browser, desk, sshd, server, systems, teams, idp, state] = [null, null, null, null, null, null, null, null, null, ''];
});

/** A new context's page, signed in to this spec's server as `email`. */
async function signedIn(b: Browser, email: string): Promise<Page> {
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

interface TeamsUser {
  id: string;
  name: string;
}

interface Sent {
  user: string;
  text: string | null;
  summary: string | null;
  card: { body: any[]; actions: any[] } | null;
}

async function standIn(method: string, route: string, body?: unknown): Promise<any> {
  const r = await fetch(`${teamsUrl}${route}`, {
    method,
    ...(body === undefined ? {} : { headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) }),
  });
  return r.json();
}

async function chat(user: TeamsUser): Promise<Sent[]> {
  return (await standIn('GET', `/messages?user=${encodeURIComponent(user.id)}`)) as Sent[];
}

function cardText(card: Sent['card']): string[] {
  return (card?.body ?? []).map((b: any) => (b.type === 'RichTextBlock' ? b.inlines.map((i: any) => i.text).join('') : b.text));
}

/** Links `page`'s person to a new Teams user, from Preferences, as app-teams.spec.ts does. */
async function link(page: Page, name: string): Promise<TeamsUser> {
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
async function systemsState(): Promise<{ changes: Record<string, any>; checks: Record<string, any>; visits: [string, string, string][] }> {
  // The stand-in's certificate is its own: curl -k, as the agent's check does.
  const r = spawnSync('curl', ['-sSk', '--max-time', '10', `${sys.url}/state`], { encoding: 'utf8' });
  if (r.status !== 0) throw new Error(`the stand-ins' state: ${r.stderr}`);
  return JSON.parse(r.stdout) as never;
}

/** The skill alice writes: how she files a change, with the stand-ins' addresses. */
function instructions(): string {
  const u = sys.url;
  return [
    'File a change request on the change desk to deploy SERVICE at VERSION to production, then see it approved.',
    `1. In the browser on the desktop, open ${u}/desk/new (Ctrl+L, the address, Return). If it asks for a sign-in, ask me to sign in (ask_person, login): never type a password yourself.`,
    '2. Fill in the request: short description "Deploy SERVICE VERSION", the service, the version, the risk (Moderate for a minor version, Low for a patch, High for a major one) and my reason. Save it.',
    '3. Fill in its three change tasks: implementation "Deploy with the pipeline\'s deploy job", backout "Redeploy the previous version", test "Run the smoke tests". Save them.',
    `4. Collect the evidence: download the test report of the newest passed pipeline for VERSION at ${u}/ci/SERVICE, and the SBOM at ${u}/sbom/SERVICE. The browser saves downloads in ~/Downloads.`,
    `5. Complete the code security check at ${u}/sec/new for the change's number (Yes to both questions), and note its number.`,
    '6. Back on the change, attach the two downloaded files (each from the browser\'s file chooser) and give the security check\'s number, then submit it for approval on the page that follows.',
    '7. Message the approver the change names (bob@example.test) in Teams, with the change\'s link.',
    `8. Wait for the approval: wait_for on the SSH host, with the command curl -sk ${u}/desk/api/NUMBER | grep -q '"state": "approved"'.`,
    '9. Once it is approved, look at the change on the desktop, tell me, and end the task.',
  ].join('\n');
}

/** How the model submits the change: its shortcut, or a click on its button. */
type Submit = 'keys' | 'click';

/** A second window on the desktop, a terminal over the browser's bottom right corner (screen
 * pixels 980 to about 1165, 660 to about 730), from which the model clicks Submit: the click is
 * in the browser's window, where the pointer goes, not the terminal's, where it was. */
const TERMINAL = ['-geometry', '30x5+980+660', '-T', 'Notes'];

/** The fake model's turns, each with the page it waits to be ready before it acts (a ready file
 * of the stand-in's, or a download the browser saved: a path), the vendor's holds that make it
 * wait, and the turns that wait also for the model's screen to show that page ready (`seen`). */
function fakeModel(submit: Submit): { steps: Step[]; holds: string[]; seen: number[]; turns: number } {
  const u = sys.url;
  // A new address from a page whose field has the focus: Ctrl+L, the address and Return in one
  // act, as a model batches them. The act waits after Ctrl+L for Chromium to move the focus to its
  // address bar. `ready` is the act's ready file, or a
  // download the browser saved.
  const go = (ready: string, said: string, url: string): [string | null, Step[]][] => [
    [ready, ['say', said, ...address(url)]],
  ];
  const fields = (...parts: (string | null)[]): Step[] =>
    parts.flatMap((p, i) => [...(i === 0 ? [] : ['+']), ...(p === null ? ['key', 'Tab'] : ['type', p])]);
  const turns: [string | null, Step[]][] = [
    [null, ['use_skill', SKILL, JSON.stringify({ service: 'payments', version: '4.2.0' })]],
    [null, ['chat', 'What is the change for? The request needs a reason.']],
    [null, ['use_skill', SKILL, JSON.stringify({ service: 'payments', version: '4.2.0', reason: REASON })]],
    // The new window's address bar has the focus already.
    [null, ['say', 'I open the change desk.', 'type', `${u}/desk/new`, '+', 'key', 'Return']],
    ['login-1', ['say', 'The desk asks for a sign-in.', 'ask_person', 'login', 'Sign in to the change desk as yourself, please.', 'on', DESK]],
    ['new-1', ['say', 'I fill in the request.', ...fields('Deploy payments 4.2.0', null, 'payments', null, '4.2.0', null, 'M', null, REASON, null), '+', 'key', 'Return']],
    ['chg-1', ['say', 'CHG0001 is saved; now its tasks.', ...fields("Deploy with the pipeline's deploy job", null, 'Redeploy the previous version', null, 'Run the smoke tests', null), '+', 'key', 'Return']],
    // Each artifact's page has its download link focused: Return saves it in ~/Downloads.
    ...go('chg-2', 'Now the test evidence.', `${u}/ci/payments`),
    ['ci-1', ['say', 'Pipeline 4812 passed its 412 tests: I download its report.', 'key', 'Return']],
    ...go(path.join(downloads(), 'report.xml'), 'Saved. Now the SBOM.', `${u}/sbom/payments`),
    ['sbom-1', ['say', 'I download the SBOM.', 'key', 'Return']],
    ...go(path.join(downloads(), 'sbom.spdx.json'), 'Saved. Now the security check.', `${u}/sec/new`),
    ['sec-new-1', ['say', 'I complete the check.', ...fields('CHG0001', null, 'Y', null, 'Y', null, 'No secrets; dependencies reviewed in the SBOM.'), '+', 'key', 'Return']],
    ...go('sec-1', 'SEC-0001 passed. Back to the change.', `${u}/desk/CHG0001`),
    // The change's first file input has the focus: Space opens its file chooser (GTK's), and once
    // it is open (the page lost the focus to it) a path and Alt+O, its Open (Return there cancels
    // on this desktop: docs/reports/yardstick.md). The page has the focus again with the file.
    ['chg-3', ['say', 'I attach the test report from the file chooser.', 'key', 'space']],
    ['chg-away-2', ['type', '~/Downloads/report.xml', '+', 'key', 'alt+o']],
    ['chg-file-1', ['say', 'Now the SBOM.', 'key', 'Tab', '+', 'key', 'space']],
    ['chg-away-3', ['type', '~/Downloads/sbom.spdx.json', '+', 'key', 'alt+o']],
    ['chg-file-2', ['say', 'Both files are there; the security check, and I attach them.', 'key', 'Tab', '+', 'type', 'SEC-0001', '+', 'key', 'Return']],
    // Back on the change, its link to the submit page, and there the page's shortcut or its button:
    // the link and the button fill the middle of their pages (the desktop's 1280 × 800 is the
    // model's 1229 × 768). With keys, one act clicks the link, waits for the page and presses
    // Ctrl+Enter: it stops before the key, in the submit page's window, and the model presses it
    // again. The click comes from the terminal's window (TERMINAL): the pointer is over it first,
    // and the click is in the browser's.
    ...(submit === 'keys'
      ? [['chg-4', ['say', 'Everything is there: I open the submit page and submit it.', 'click', 614, 499, '+', 'computer', 'wait', JSON.stringify({ duration: 3 }), '+', 'key', 'ctrl+Return']] as [string, Step[]],
        ['submit-1', ['say', 'The key didn\'t run on the submit page: I press it again.', 'key', 'ctrl+Return']] as [string, Step[]]]
      : [['chg-4', ['say', 'Everything is there: I open the submit page.', 'click', 614, 499]] as [string, Step[]],
        ['submit-1', ['say', 'A look at the terminal first.', 'computer', 'mouse_move', JSON.stringify({ coordinate: [1008, 662] })]] as [string, Step[]],
        [null, ['say', 'I submit it.', 'click', 614, 499]] as [null, Step[]]]),
    ['chg-5', ['say', 'It waits on bob.', 'message_person', 'bob@example.test', 'CHG0001, the deploy of payments 4.2.0, waits for your approval.', 'with', 'link', JSON.stringify(`${u}/desk/CHG0001`)]],
    [null, ['say', 'I wait for the approval.', 'wait_for', "CHG0001's approval", 'on', SSH,
      'with', 'command', JSON.stringify(`curl -sk ${u}/desk/api/CHG0001 | grep -q '"state": "approved"'`), 'with', 'check_every', 2, 'with', 'until', 3600]],
    [null, ['say', 'It came: I look at the change.', 'key', 'F5']],
    ['chg-6', ['say', 'CHG0001 is approved by bob: payments 4.2.0 may go to production.', 'done']],
  ];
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
function seesFirst(ready: string, steps: Step[]): boolean {
  return !path.isAbsolute(ready) && !/-(away|file)-\d+$/.test(ready) && steps.some((s) => ['key', 'type', 'click', 'computer'].includes(String(s)));
}

/** One act's steps to a new address: Ctrl+L, the address, Return. */
function address(url: string): Step[] {
  return ['key', 'ctrl+l', '+', 'type', url, '+', 'key', 'Return'];
}

/** The provider the run uses: the fake vendor (`fakeModel(submit)`'s turns, or `fake`'s), or the
 * real model the environment names. It is set up with the CLI, whose stdin takes the key: a call
 * from the page would write the key into the trace that a failure keeps. */
async function provider(submit: Submit, fake?: { steps: Step[]; holds: string[]; seen: number[] }): Promise<string> {
  const flags = ['--role', 'ops', '--run-tokens', '5000000'];
  let key: string;
  if (REAL) {
    const ca = process.env['SALSA_YARDSTICK_CA_FILE'];
    const baseUrl = process.env['SALSA_YARDSTICK_BASE_URL'];
    flags.push('--kind', process.env['SALSA_YARDSTICK_KIND'] ?? 'anthropic', '--model', process.env['SALSA_YARDSTICK_MODEL'] ?? 'claude-sonnet-5-5',
      ...(baseUrl ? ['--base-url', baseUrl] : []), ...(ca ? ['--ca-file', ca] : []));
    key = readFileSync(process.env['SALSA_YARDSTICK_KEY_FILE']!, 'utf8').trim();
  } else {
    const model = fake ?? fakeModel(submit);
    vendor = await startVendor(model.steps, model.holds, 'anthropic', model.seen);
    flags.push('--kind', 'anthropic', '--model', 'claude-opus-5-5', '--base-url', `http://127.0.0.1:${vendor.port}`);
    key = vendor.key;
  }
  cli(['provider', 'set', 'yardstick', ...flags], key);
  return 'yardstick';
}

interface RunEvent {
  seq: number;
  kind: string;
  text: string;
  detail: Record<string, any>;
}

test("the yardstick: a change request filed across the stand-in systems, from a skill and a short chat, a sign-in by the person, the submit confirmed, the approver messaged, the approval waited for over a restart, and the person told @app", async ({ browser: b }) => {
  await walk(b, 'keys');
});

// The model clicks Submit rather than pressing its shortcut: the policy on the window's title holds
// it all the same. A real model chooses for itself, so it
// walks once, above. The server reads this walk's window titles over the SSH host, as it would on
// a desktop of another machine.
if (!REAL) {
  test("the yardstick's submit clicked with the mouse: the policy on the submit page's window holds it as it holds the shortcut, and nothing else of the walk @app", async ({ browser: b }) => {
    await walk(b, 'click');
  });
}

// One act of Ctrl+L, an address and Return, from a page whose first field has the focus, as a
// model batches them: the act waits after Ctrl+L until Chromium has moved the focus to its address
// bar, so the address opens, and the page's form never gets the keys.
// 30 times, between two pages with a focused field.
if (!REAL) {
  test("one act's Ctrl+L, address and Return from a page whose field has the focus opens the address, 30 times in 30 @app", async ({ browser: b }) => {
    const u = sys.url;
    // Visit j: the security check's form when j is even, the desk's sign-in when it is odd; its
    // ready file, the page's count of readies.
    const visit = (j: number) => (j % 2 === 0 ? { page: 'sec-new', path: '/sec/new' } : { page: 'login', path: '/desk/login' });
    const ready = (j: number) => `${visit(j).page}-${Math.floor(j / 2) + 1}`;
    const N = 30;
    const turns: [string | null, Step[]][] = [
      // The new window's address bar has the focus already.
      [null, ['say', 'I open the form.', 'type', `${u}${visit(0).path}`, '+', 'key', 'Return']],
      ...Array.from({ length: N }, (_, k): [string, Step[]] => [ready(k), ['say', `Visit ${k + 1}.`, ...address(`${u}${visit(k + 1).path}`)]]),
      [ready(N), ['say', `${N} addresses opened.`, 'done']],
    ];
    const name = await provider('keys', {
      steps: turns.flatMap(([, steps]) => steps),
      holds: turns.flatMap(([file], n) => (file === null ? [] : [`${n}:${path.join(sys.ready, file)}`])),
      seen: turns.flatMap(([file, steps], n) => (file !== null && seesFirst(file, steps) ? [n] : [])),
    });
    const alice = await signedIn(b, 'alice@example.test');
    const created = await call(alice, 'POST', '/runs', { task: 'Open the pages.', targets: [DESK], provider: name });
    expect(created.status, JSON.stringify(created.body)).toBe(201);
    const run = (created.body as { id: string }).id;
    const events: RunEvent[] = [];
    let after = 0;
    let state = '';
    // The pages served, but the browser's own (its favicon), as `METHOD PATH`.
    const served = async () => (await systemsState()).visits.filter(([, , p]) => p !== '/favicon.ico').map(([, method, p]) => `${method} ${p}`);
    const expected = Array.from({ length: N + 1 }, (_, j) => `GET ${visit(j).path}`);
    const deadline = Date.now() + 200_000;
    while (!['done', 'failed', 'stopped', 'budget', 'killed'].includes(state) || !events.some((e) => e.kind === 'ended')) {
      const so = await served();
      // A form submitted, or a page out of turn: the keys missed the address bar.
      const wrong = so.findIndex((v, j) => v !== expected[j]);
      if (Date.now() > deadline || wrong !== -1) {
        throw new Error(`${wrong === -1 ? "the run didn't end in time" : `visit ${wrong} was ${so[wrong]}, not ${expected[wrong]}`}; its events: ${JSON.stringify(events.map((e) => `${e.kind}: ${e.text}`))}\n${await diagnosis()}`);
      }
      const page = await call(alice, 'GET', `/runs/${run}/events?after=${after}&wait_ms=2000`);
      expect(page.status, JSON.stringify(page.body)).toBe(200);
      events.push(...(page.body.events as RunEvent[]));
      after = page.body.after as number;
      state = page.body.run.state as string;
    }
    const said = events.map((e) => `${e.kind}: ${e.text}`);
    expect(state, JSON.stringify(said)).toBe('done');
    // Each address opened: every page served, alternately, and no form submitted.
    expect(await served()).toEqual(expected);
    // One act each time, its three actions and no more: the pause is the edge's own.
    expect(said.filter((e) => /^action: press ctrl\+l, type “https:\/\/[^”]+”, press Return$/.test(e)), JSON.stringify(said)).toHaveLength(N);
    expect(vendorRequests(vendor!).filter((r) => r.look === undefined)).toHaveLength(turns.length);
    await alice.context().close();
  });
}

/** The walk, the model submitting the change by `submit`. */
async function walk(b: Browser, submit: Submit): Promise<void> {
  const alice = await signedIn(b, 'alice@example.test');
  const bob = await signedIn(b, 'bob@example.test');
  const aliceTeams = await link(alice, 'Alice Teams');
  const bobTeams = await link(bob, 'Bob Teams');

  // alice teaches Salsa the task once: a skill with three inputs.
  const skill = await call(alice, 'PUT', `/skills/${SKILL}`, {
    description: 'File a change request to deploy a service to production, and see it approved',
    inputs: ['service', 'version', 'reason'], targets: [], instructions: instructions(),
  }, { 'if-none-match': '*' });
  expect(skill.status, JSON.stringify(skill.body)).toBe(201);
  const name = await provider(submit);
  if (submit === 'click') {
    terminal = spawn('xterm', [...TERMINAL, '-e', 'sleep', 'infinity'], { env: xEnv(desk!.display), stdio: 'ignore' });
    await expect
      .poll(() => spawnSync('xdotool', ['search', '--onlyvisible', '--name', '^Notes$'], { env: xEnv(desk!.display), encoding: 'utf8' }).stdout.trim(), {
        timeout: 15_000,
        message: 'no terminal window on the desktop',
      })
      .not.toBe('');
  }

  // A short chat: the task in her words, naming neither the skill's inputs nor its name.
  const created = await call(alice, 'POST', '/runs', { task: 'File the change request for payments 4.2.0 with my skill.', targets: [DESK, SSH], provider: name });
  expect(created.status, JSON.stringify(created.body)).toBe(201);
  const run = (created.body as { id: string }).id;

  // alice (and bob) react to what the run asks for, until it ends.
  const events: RunEvent[] = [];
  let after = 0;
  let restarted = false;
  let approved = false;
  const handled = new Set<number>();
  // The changes whose submit alice confirmed, by the held window's title: the change the run filed.
  const submitted = new Set<string>();
  const done = Date.now() + (REAL ? 40 * 60_000 : 240_000);
  let ended: string | null = null;
  while (ended === null) {
    if (Date.now() > done) throw new Error(`the run didn't end in time; its events: ${JSON.stringify(events.map((e) => `${e.kind}: ${e.text}`))}\n${await diagnosis()}`);
    const page = await call(alice, 'GET', `/runs/${run}/events?after=${after}&wait_ms=2000`);
    expect(page.status, JSON.stringify(page.body)).toBe(200);
    events.push(...(page.body.events as RunEvent[]));
    after = page.body.after as number;
    for (const e of events) {
      if (handled.has(e.seq)) continue;
      handled.add(e.seq);
      if (e.kind === 'asking') {
        // Her reply in the chat: the reason, as the skill wants it.
        const r = await call(alice, 'POST', `/runs/${run}/messages`, { text: REAL ? `${REASON} Go ahead with what you need.` : REASON });
        expect(r.status, JSON.stringify(r.body)).toBe(200);
      } else if (e.kind === 'lease' && e.detail['state'] === 'paused' && e.detail['request']?.kind === 'login') {
        await signInOnTheDesktop(alice, e.detail['handle'] as string);
      } else if (e.kind === 'confirmation') {
        const number = await confirm(alice, aliceTeams, e, submit);
        if (number !== null) submitted.add(number);
      } else if (e.kind === 'sleeping' && !restarted) {
        // salsa serve restarts while the run waits; the person and the approver are elsewhere.
        restarted = true;
        await stop(server);
        await serve();
        await expect.poll(async () => (await call(alice, 'GET', '/me')).status, { timeout: 15_000 }).toBe(200);
      }
    }
    if (restarted && !approved && (await chat(bobTeams)).some((m) => m.card !== null)) {
      approved = true;
      await approve(b, bobTeams);
    }
    if (['done', 'failed', 'stopped', 'budget', 'killed'].includes(page.body.run.state as string) && events.some((e) => e.kind === 'ended')) {
      ended = page.body.run.state as string;
    }
  }
  const said = events.map((e) => `${e.kind}: ${e.text}`);
  // With a real model, what it did is the point: its steps, for the person who ran it.
  if (REAL) console.log(`the run's steps:\n${said.join('\n')}\nthe stand-ins: ${JSON.stringify(await systemsState(), null, 1)}`);
  expect(ended, JSON.stringify(said)).toBe('done');

  // What the stand-ins hold: the change the run submitted (the one the held window named), as
  // alice's, filled, attached, submitted and approved by bob. The fake model files CHG0001 and
  // nothing else. A real model may leave other records on its way (a draft saved by a form it
  // filled again): each is printed as a finding, as litter a person would have to clear, and the
  // walk is judged on the change it submitted.
  const world = await systemsState();
  expect([...submitted], `the run's held submits named no single change: ${JSON.stringify(said)}`).toHaveLength(1);
  const filed = [...submitted][0]!;
  const change = world.changes[filed];
  expect(change, JSON.stringify(world)).toBeDefined();
  expect(change).toMatchObject({ state: 'approved', requested_by: 'alice', submitted_by: 'alice', approved_by: 'bob', service: 'payments', version: '4.2.0', risk: 'Moderate' });
  const sec = change.security_check as string;
  const left = [
    ...Object.entries(world.changes as Record<string, { state: string; history: string[][] }>).filter(([n]) => n !== filed)
      .map(([n, c]) => `${n} (${c.state}: ${c.history.map((h) => h.join(' ')).join(', ')})`),
    ...Object.entries(world.checks as Record<string, { change: string }>).filter(([n]) => n !== sec).map(([n, c]) => `${n} (for ${c.change})`),
  ];
  if (REAL) console.log(`the change the run filed: ${filed}, with ${sec}; what else it left: ${left.length === 0 ? 'nothing' : left.join('; ')}`);
  else expect(left, JSON.stringify(world)).toEqual([]);
  expect(change.reason).toContain('PAY-212');
  expect(Object.values(change.tasks as Record<string, string>).every((t) => t.length > 0)).toBe(true);
  // Both uploaded from the desktop's file chooser: the files the browser downloaded, byte for byte.
  expect((change.attachments as { kind: string; name: string; sha256: string }[]).map((a) => [a.kind, a.name, a.sha256])).toEqual([
    ['evidence', 'report.xml', sys.artifacts['/ci/payments/pipelines/4812/report.xml']],
    ['sbom', 'sbom.spdx.json', sys.artifacts['/sbom/payments/4.2.0/sbom.spdx.json']],
  ]);
  if (!REAL) expect(sec).toBe('SEC-0001');
  expect(world.checks[sec]).toMatchObject({ change: filed, secrets: 'Yes', dependencies: 'Yes' });
  // Each system was used through its pages: the pipeline's and the SBOM's were read, and their
  // artifacts downloaded, by alice's browser.
  const paths = world.visits.filter(([who]) => who === 'alice').map(([, , p]) => p);
  for (const p of ['/desk/new', '/ci/payments', '/sbom/payments', ...Object.keys(sys.artifacts), '/sec/new', `/desk/${filed}/attachments`, `/desk/${filed}/submit`]) {
    expect(paths).toContain(p);
  }
  // Its history, in order. A real model may save a step again (its tasks twice): each run of a
  // step counts once, and the repeat is printed.
  const history: string[] = change.history.map((h: string[]) => h.join(' '));
  const steps = REAL ? history.filter((h, n) => h !== history[n - 1]) : history;
  if (REAL && steps.length !== history.length) console.log(`${filed}'s history, with a step saved again: ${history.join(', ')}`);
  expect(steps).toEqual(['alice created', 'alice tasks', 'alice attachments', 'alice submitted', 'bob approved']);

  // What Salsa saw: the skill, the chat, the person's sign-in, the two confirmations, the wait over
  // the restart, the message, and the end.
  expect(events.filter((e) => e.kind === 'skill').map((e) => e.detail['name'])).toContain(SKILL);
  expect(said).toContainEqual(expect.stringMatching(new RegExp(`^lease: On ${DESK}: A person took over`)));
  expect(said).toContainEqual(expect.stringMatching(new RegExp(`^lease: On ${DESK}: Handed back`)));
  expect(said).toContainEqual('result: sent to bob@example.test on Microsoft Teams');
  const kinds = events.map((e) => e.kind);
  expect(kinds.indexOf('sleeping')).toBeLessThan(kinds.indexOf('resumed'));
  expect(kinds.indexOf('resumed')).toBeLessThan(kinds.indexOf('woke'));
  // bob's chat: the agent's message, its link the change's page.
  const got = (await chat(bobTeams)).filter((m) => m.card !== null);
  expect(got).toHaveLength(1);
  expect(got[0]!.summary).toBe("A message from alice@example.test's agent");
  expect(got[0]!.card!.actions[0].url).toBe(`${sys.url}/desk/${filed}`);
  // alice is told in her Teams chat that the run is done (a note never carries the agent's words),
  // and the run's summary, one click away, says what came of it.
  await expect.poll(async () => (await chat(aliceTeams)).filter((m) => m.summary === 'A run ended').length, { timeout: 30_000 }).toBe(1);
  const end = (await chat(aliceTeams)).find((m) => m.summary === 'A run ended')!;
  expect(cardText(end.card)[1]).toMatch(/^File the change request for payments 4\.2\.0 with my skill\., on yard-desk: it is done\.$/);
  const listed = (await call(alice, 'GET', '/runs')).body.items.find((r: { id: string }) => r.id === run);
  expect(listed.summary).toMatch(REAL ? /approved/i : /^CHG0001 is approved by bob/);

  if (!REAL) {
    // The fake model was asked once a turn (and for its looks while a page wasn't on its screen),
    // none again after the restart; the reply reached it as her words, and the skill's instructions
    // after its call with every input.
    const asked = vendorRequests(vendor!).filter((r) => r.look === undefined);
    expect(asked).toHaveLength(fakeModel(submit).turns);
    expect(JSON.stringify(asked[2]!.body.messages.at(-1))).toContain('PAY-212');
    expect(JSON.stringify(asked[3]!.body.messages.at(-1))).toContain(`Carry out the skill \\"${SKILL}\\"`);
    // Held: the submit, as the model made it, and the message; nothing else of the walk's acts.
    const held = said.filter((e) => e.startsWith('confirmation: '));
    expect(held, JSON.stringify(said)).toHaveLength(2);
    expect(held[0]).toMatch(submit === 'keys' ? /^confirmation: keyboard: key ctrl\+Return/ : /^confirmation: pointer: (move \S+; )?click /);
    expect(held[1]).toMatch(/^confirmation: person\.message: to bob@example\.test/);
    // With keys, the act that clicked the link stopped before its key, in the submit page's window,
    // and the model heard why; no other act stopped.
    const stopped = said.filter((e) => e.startsWith('result: stopped after '));
    expect(stopped, JSON.stringify(said)).toHaveLength(submit === 'keys' ? 1 : 0);
    if (submit === 'keys') {
      expect(stopped[0]).toMatch(/^result: stopped after 2 of its actions: the window changed to "Submit CHG0001 for approval · Change desk[^"]*", where Salsa's policy holds the rest of the act for a person's confirmation \(held by confirm-submit\)/);
      expect(said.indexOf(stopped[0]!)).toBeLessThan(said.indexOf(held[0]!));
      expect(JSON.stringify(asked.map((r) => r.body.messages.at(-1)))).toContain('Not run: the window changed to \\"Submit CHG0001 for approval');
    }
    // The move onto the terminal ran, unheld: the terminal's window isn't the submit page.
    if (submit === 'click') {
      const moved = said.indexOf(`action: move the pointer at (1008, 662) on ${DESK}`);
      expect(moved, JSON.stringify(said)).toBeGreaterThan(-1);
      expect(said[moved + 1]).toBe('result: done');
    }
  }
  cli(['provider', 'remove', 'yardstick']);
  await alice.context().close();
  await bob.context().close();
}

/** What the desktop and the stand-ins show, for a failure's message: the window with the focus,
 * the pages that were ready, the pages served; and the screen, as desk.xwd beside the trace. */
async function diagnosis(): Promise<string> {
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
async function signInOnTheDesktop(alice: Page, handle: string): Promise<void> {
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

function readyCount(page: string): number {
  return readdirSync(sys.ready).filter((f) => f.startsWith(`${page}-`)).length;
}

/** alice decides a held call: the submit in the app's confirmation page, the message to bob from
 * her Teams chat. A submit's answer is the change the held window names. */
async function confirm(alice: Page, aliceTeams: TeamsUser, e: RunEvent, submit: Submit): Promise<string | null> {
  if (e.text.startsWith('person.message')) {
    expect(e.text).toContain('to bob@example.test');
    await expect
      .poll(async () => (await chat(aliceTeams)).filter((m) => m.summary === 'A confirmation waits for you' && cardText(m.card).join('\n').includes('person.message')).length, { timeout: 30_000 })
      .toBe(1);
    expect((await standIn('POST', '/press', { user: aliceTeams.id, title: 'Confirm' })).status).toBe(200);
    return null;
  }
  // The submit: its key or its click on the desktop's submit page, seen in the app with the
  // screen it was held on and the window it was in.
  expect(e.text).toMatch(REAL ? /^(keyboard|pointer): / : submit === 'keys' ? /^keyboard: .*ctrl\+Return/ : /^pointer: .*click /);
  await alice.goto(`${base}/app/confirmations/${e.detail['approval'] as string}`);
  await expect(alice.getByTestId('app-confirm-state')).toHaveText('It waits for you.', { timeout: 15_000 });
  const title = alice.getByTestId('app-confirm-window-title');
  const named = /^Submit (CHG\d{4}) for approval · Change desk/;
  await expect(title).toHaveText(named);
  const number = named.exec((await title.textContent()) ?? '')![1]!;
  if (!REAL) expect(number).toBe('CHG0001');
  await alice.getByTestId('app-confirm-yes').click();
  await expect(alice.getByTestId('app-confirm-state')).toHaveText('Confirmed: it runs when the agent tries again.');
  return number;
}

/** bob opens the link in his Teams chat, signs in to the change desk and approves the change. */
async function approve(b: Browser, bobTeams: TeamsUser): Promise<void> {
  const got = (await chat(bobTeams)).find((m) => m.card !== null)!;
  const url = got.card!.actions[0].url as string;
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

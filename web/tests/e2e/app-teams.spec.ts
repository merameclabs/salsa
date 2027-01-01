// Microsoft Teams, end to end through a stand-in of the Bot Framework and Entra
// (tools/harness/teams-service): two people link their Teams accounts from Preferences with a code
// they send to Salsa's bot; a run of alice's on a prod desktop has its act held, and the card in her
// Teams chat confirms it; the run's message_person to bob is held for her, confirmed from Teams
// too, and reaches bob's chat with its link; she unlinks. A run's message to someone who isn't a
// Salsa user reaches their chat when [teams] other_recipients allows their address (the stand-in's
// Graph finds them, and the bot opens a chat with them), and is refused before anything is held
// when nothing allows it.
//
// The spec has its own login-mode server, test IdP and stand-in (beforeAll, once per worker), so
// that its people's links, chats and runs are its own beside its repeats on other workers: alice
// (admin, ops) runs, bob (ops) is messaged.

import { type ChildProcess, spawn, spawnSync } from 'node:child_process';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { createInterface } from 'node:readline';
import { fileURLToPath } from 'node:url';

import { type Browser, type Page, expect, test } from '@playwright/test';

import { axeViolations, idpSignIn } from './app-helpers.ts';
import { heldPort, onHeldPort } from './app-held-port.ts';
import { type Vendor, startVendor } from './app-runs-helpers.ts';
import { type Desktop, desktopFor } from './desktop-helpers.ts';
import { webRoot } from './web-root.ts';

const REPO = fileURLToPath(new URL('../../../', import.meta.url));
const LINK = 'https://changedesk.example.test/change/CHG0001';
/** The domain whose people a run may message besides Salsa's users. */
const OTHERS = 'corp.example.test';

interface Line {
  readonly [key: string]: unknown;
}

/** Spawns `cmd` and reads its first stdout line as JSON. */
async function started(cmd: string, args: string[]): Promise<{ child: ChildProcess; line: Line }> {
  const child = spawn(cmd, args, { stdio: ['ignore', 'pipe', 'inherit'], env: { ...process.env, RUST_LOG: process.env['RUST_LOG'] ?? 'warn,salsa_edge::teams=info,salsa_edge::notify=info' } });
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
let teams: ChildProcess | null = null;
let server: ChildProcess | null = null;
let state = '';
let base = '';
let teamsUrl = '';
let vendor: Vendor | null = null;
let desk: Desktop | null = null;

test.beforeAll(async () => {
  test.setTimeout(120_000);
  const bin = process.env['SALSA_E2E_BIN'] ?? path.join(REPO, 'target/debug/salsa');
  const devBin = process.env['SALSA_E2E_DEV_BIN'] ?? path.join(REPO, 'target/debug/salsa-dev');
  state = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-teams-'));
  const port = heldPort();
  base = `https://localhost:${port}`;
  const dex = await started(devBin, ['testenv', 'idp', '--json', '--redirect-uri', `${base}/auth/oidc/callback`]);
  idp = dex.child;
  const secret = path.join(state, 'teams-bot-secret');
  const standIn = await started('python3', ['-I', path.join(REPO, 'tools/harness/teams-service'), '--json', '--salsa', base, '--ca', path.join(state, 'tls', 'cert.pem'),
    '--app-password-file', secret, '--log', path.join(state, 'teams.log'), '--parent', String(process.pid)]);
  teams = standIn.child;
  teamsUrl = standIn.line['url'] as string;
  for (const [email, roles] of [['alice@example.test', ['admin', 'ops']], ['bob@example.test', ['ops']]] as const) {
    const granted = spawnSync(bin, ['user', 'grant', email, ...roles, '--state-dir', state], { encoding: 'utf8' });
    if (granted.status !== 0) throw new Error(`salsa user grant ${email}: ${granted.stderr}`);
  }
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
      'tenant = "stand-in-tenant"',
      `other_recipients = ["${OTHERS}"]`,
      '',
    ].join('\n'),
  );
  const salsa = await started(...onHeldPort(port, bin, ['serve', '--listen', `127.0.0.1:${port}`, '--public-url', base, '--state-dir', state, '--web-root', webRoot(), '--config', config]));
  server = salsa.child;
  if (salsa.line['event'] !== 'listening') throw new Error(`unexpected startup line: ${JSON.stringify(salsa.line)}`);
});

test.afterEach(async () => {
  vendor?.stop();
  vendor = null;
  await desk?.done();
  desk = null;
});

test.afterAll(async () => {
  await stop(server);
  await stop(teams);
  await stop(idp);
  if (state) rmSync(state, { recursive: true, force: true });
});

/** A new context's page, signed in to this spec's server as `email`. */
async function signedIn(browser: Browser, email: string): Promise<Page> {
  // bypassCSP: axe's script, as the a11y specs run it (app-helpers.ts's axeViolations).
  const context = await browser.newContext({ ignoreHTTPSErrors: true, bypassCSP: true });
  const page = await context.newPage();
  await page.goto(`${base}/app/preferences`);
  await page.getByTestId('app-sign-in-oidc').click();
  await idpSignIn(page, email);
  await expect(page.getByTestId('app-user-menu')).toHaveText(email);
  return page;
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

/** What Salsa sent to `user`'s chat. */
async function chat(user: TeamsUser): Promise<Sent[]> {
  return (await standIn('GET', `/messages?user=${encodeURIComponent(user.id)}`)) as Sent[];
}

/** The texts a card shows, in order. */
function cardText(card: Sent['card']): string[] {
  return (card?.body ?? []).map((b: any) => (b.type === 'RichTextBlock' ? b.inlines.map((i: any) => i.text).join('') : b.text));
}

/** Links `page`'s person to a new Teams user of the stand-in's, from Preferences, as a person
 * does: the code it shows, sent to the bot from Teams. */
async function link(page: Page, name: string): Promise<TeamsUser> {
  const user = (await standIn('POST', '/users', { name })) as TeamsUser;
  await page.goto(`${base}/app/preferences`);
  const section = page.getByTestId('app-prefs-teams');
  await expect(section.getByTestId('app-teams-standing')).toHaveText(/^Link your Microsoft Teams account/);
  await section.getByTestId('app-teams-link').click();
  const command = (await section.getByTestId('app-teams-command').textContent()) ?? '';
  expect(command).toMatch(/^link [A-HJKMNP-Z2-9]{8}$/);
  expect(await axeViolations(page)).toEqual([]);
  // The Get a new code button keeps the focus.
  await expect(section.getByTestId('app-teams-link')).toBeFocused();
  expect((await standIn('POST', '/say', { user: user.id, text: command })).status).toBe(200);
  await expect(section.getByTestId('app-teams-standing')).toHaveText(new RegExp(`^Linked to ${name} in Microsoft Teams since `), { timeout: 15_000 });
  await expect(section.getByTestId('app-teams-status')).toHaveText('Linked to Microsoft Teams');
  await expect(section.getByTestId('app-teams-unlink')).toBeFocused();
  expect(await axeViolations(page)).toEqual([]);
  // The bot said so in their chat.
  await expect.poll(async () => (await chat(user)).map((m) => m.text), { timeout: 15_000 }).toContainEqual(expect.stringMatching(/^Linked: /));
  return user;
}

test("a run's held confirmation is confirmed from its person's Teams chat, and its message reaches another person's chat once she confirms it @app", async ({ browser }) => {
  test.setTimeout(180_000);
  const alice = await signedIn(browser, 'alice@example.test');
  const bob = await signedIn(browser, 'bob@example.test');
  const aliceTeams = await link(alice, 'Alice Teams');
  const bobTeams = await link(bob, 'Bob Teams');

  // A run of alice's on a prod desktop: its act is held, then its message to bob is.
  vendor = await startVendor([
    'say', 'I type it.', 'click', 683, 384, '+', 'type', 'salsa',
    'say', 'I tell bob.', 'message_person', 'bob@example.test', 'Please approve the change request.', 'with', 'link', JSON.stringify(LINK),
    'say', 'Done.', 'done',
  ]);
  desk = await desktopFor(state, [], ['--tag', 'prod', '--role', 'ops']);
  const provider = await call(alice, 'PUT', '/admin/providers/e2e-teams', {
    kind: 'anthropic', model: 'claude-opus-5-5', base_url: `http://127.0.0.1:${vendor.port}`, roles: ['ops'], run_tokens: 2_000_000, key: vendor.key,
  }, { 'if-none-match': '*' });
  expect(provider.status, JSON.stringify(provider.body)).toBe(201);
  const created = await call(alice, 'POST', '/runs', { task: 'Type salsa, then ask bob to approve', target: desk.target, provider: 'e2e-teams' });
  expect(created.status, JSON.stringify(created.body)).toBe(201);
  const run = created.body as { id: string };
  const events = async () => ((await call(alice, 'GET', `/runs/${run.id}/events`)).body as { events: { kind: string; text: string }[] }).events.map((e) => `${e.kind}: ${e.text}`);

  /** The newest card in alice's chat that asks her to confirm, once there are `n`. */
  const held = async (n: number) => {
    await expect
      .poll(async () => (await chat(aliceTeams)).filter((m) => m.summary === 'A confirmation waits for you').length, { timeout: 60_000 })
      .toBe(n)
      .catch(async (e: unknown) => {
        throw new Error(`${String(e)}\nthe run's events: ${JSON.stringify(await events())}\nalice's chat: ${JSON.stringify(await chat(aliceTeams))}`);
      });
    return (await chat(aliceTeams)).filter((m) => m.summary === 'A confirmation waits for you').at(-1)!;
  };

  // The act's card: what is held, Confirm, Decline, and the confirmation in Salsa.
  const act = await held(1);
  const actText = cardText(act.card);
  expect(actText[0]).toBe('A confirmation waits for you');
  expect(actText[2]).toMatch(new RegExp(`^(pointer|keyboard): .* on ${desk.target}$`));
  expect(act.card!.actions.map((a: any) => a.title)).toEqual(['Confirm', 'Decline', 'Open in Salsa', 'Stop run']);
  expect(act.card!.actions[2].url).toMatch(new RegExp(`^${base}/app/confirmations/ap-[0-9a-f]{24}$`));
  // Confirmed from Teams: the bot says so, and the run goes on to its message.
  expect((await standIn('POST', '/press', { user: aliceTeams.id, title: 'Confirm' })).status).toBe(200);
  await expect.poll(async () => (await chat(aliceTeams)).map((m) => m.text), { timeout: 15_000 }).toContainEqual('Confirmed: the agent goes on.');

  // The message, held for alice: its card says what goes to whom.
  const message = await held(2);
  expect(cardText(message.card)[2]).toBe(`person.message: to bob@example.test: Please approve the change request.\nlink: ${LINK} on ${desk.target}`);
  // Nothing reached bob before she confirms.
  expect((await chat(bobTeams)).filter((m) => m.card !== null)).toEqual([]);
  expect((await standIn('POST', '/press', { user: aliceTeams.id, title: 'Confirm' })).status).toBe(200);

  // Bob's chat has it: the agent's words, and its link as a button.
  await expect.poll(async () => (await chat(bobTeams)).filter((m) => m.card !== null).length, { timeout: 30_000 }).toBe(1);
  const got = (await chat(bobTeams)).find((m) => m.card !== null)!;
  expect(got.summary).toBe("A message from alice@example.test's agent");
  expect(cardText(got.card).slice(0, 2)).toEqual(["A message from alice@example.test's agent", 'Please approve the change request.']);
  expect(got.card!.actions).toEqual([{ type: 'Action.OpenUrl', title: 'Open the link', url: LINK }]);
  await expect
    .poll(async () => ((await call(alice, 'GET', '/runs')).body as { items: { id: string; state: string }[] }).items.find((r) => r.id === run.id)?.state, { timeout: 60_000 })
    .toBe('done');
  expect(await events()).toContainEqual('result: sent to bob@example.test on Microsoft Teams');
  // Her chat has the run's end too; bob's has none of her runs' news.
  await expect.poll(async () => (await chat(aliceTeams)).map((m) => m.summary), { timeout: 30_000 }).toContainEqual('A run ended');
  expect((await chat(bobTeams)).filter((m) => m.card !== null)).toHaveLength(1);

  // Alice unlinks: the focus goes to Link, and nothing of hers goes to that chat any more.
  await alice.goto(`${base}/app/preferences`);
  const section = alice.getByTestId('app-prefs-teams');
  await section.getByTestId('app-teams-unlink').click();
  await expect(section.getByTestId('app-teams-status')).toHaveText('Unlinked from Microsoft Teams');
  await expect(section.getByTestId('app-teams-link')).toBeFocused();
  expect((await call(alice, 'GET', '/me/chats/teams')).body).toMatchObject({ bot: true, linked: null });
  // A card's button from her old chat decides nothing now.
  const after = (await standIn('POST', '/say', { user: aliceTeams.id, text: 'hi' })).status;
  expect(after).toBe(200);
  await expect.poll(async () => (await chat(aliceTeams)).map((m) => m.text).at(-1), { timeout: 15_000 }).toMatch(/^Hello: I'm Salsa's bot/);
  await call(alice, 'DELETE', '/admin/providers/e2e-teams', undefined, { 'if-match': '*' });
  await alice.context().close();
  await bob.context().close();
});

test("a run's message to someone who isn't a Salsa user reaches their chat at an allowed address, and an address no one allowed is refused before it is held @app", async ({ browser }) => {
  test.setTimeout(180_000);
  const alice = await signedIn(browser, 'alice@example.test');
  const aliceTeams = await link(alice, 'Alice Teams');
  // The manager is in the organisation's Teams, not in Salsa; nor is the outsider in its domain.
  const manager = (await standIn('POST', '/users', { name: 'The Manager', email: `manager@${OTHERS}` })) as TeamsUser;
  const outsider = (await standIn('POST', '/users', { name: 'Outsider', email: 'someone@elsewhere.example.test' })) as TeamsUser;
  const managerAddress = `Manager@${OTHERS.toUpperCase()}`;

  vendor = await startVendor([
    'say', 'I tell the outsider.', 'message_person', 'someone@elsewhere.example.test', 'Hello from the agent.',
    'say', 'I tell the manager.', 'message_person', managerAddress, 'Please approve CHG0002.', 'with', 'link', JSON.stringify(LINK),
    'say', 'Done.', 'done',
  ]);
  desk = await desktopFor(state, [], ['--tag', 'prod', '--role', 'ops']);
  const provider = await call(alice, 'PUT', '/admin/providers/e2e-teams-others', {
    kind: 'anthropic', model: 'claude-opus-5-5', base_url: `http://127.0.0.1:${vendor.port}`, roles: ['ops'], run_tokens: 2_000_000, key: vendor.key,
  }, { 'if-none-match': '*' });
  expect(provider.status, JSON.stringify(provider.body)).toBe(201);
  const created = await call(alice, 'POST', '/runs', { task: 'Ask the manager to approve CHG0002', target: desk.target, provider: 'e2e-teams-others' });
  expect(created.status, JSON.stringify(created.body)).toBe(201);
  const run = created.body as { id: string };
  const events = async () => ((await call(alice, 'GET', `/runs/${run.id}/events`)).body as { events: { kind: string; text: string }[] }).events.map((e) => `${e.kind}: ${e.text}`);
  const asked = async () => (await chat(aliceTeams)).filter((m) => m.summary === 'A confirmation waits for you');

  // One confirmation waits for alice: the manager's message. The outsider's was refused first,
  // with the reason, and nothing of it was held or sent.
  await expect
    .poll(async () => (await asked()).length, { timeout: 60_000 })
    .toBe(1)
    .catch(async (e: unknown) => {
      throw new Error(`${String(e)}\nthe run's events: ${JSON.stringify(await events())}\nalice's chat: ${JSON.stringify(await chat(aliceTeams))}`);
    });
  expect((await events()).join('\n')).toContain("someone@elsewhere.example.test isn't a Salsa user's email, and Salsa's admin hasn't allowed runs to message it");
  expect(cardText((await asked())[0]!.card)[2]).toBe(`person.message: to ${managerAddress}: Please approve CHG0002.\nlink: ${LINK} on ${desk.target}`);
  expect(await chat(outsider)).toEqual([]);
  // Nothing reached the manager before she confirms.
  expect(await chat(manager)).toEqual([]);
  expect((await standIn('POST', '/press', { user: aliceTeams.id, title: 'Confirm' })).status).toBe(200);

  // The manager's chat has the same card a Salsa user's has: who sent it, its words, its link.
  await expect.poll(async () => (await chat(manager)).length, { timeout: 30_000 }).toBe(1);
  const got = (await chat(manager))[0]!;
  expect(got.summary).toBe("A message from alice@example.test's agent");
  expect(cardText(got.card).slice(0, 2)).toEqual(["A message from alice@example.test's agent", 'Please approve CHG0002.']);
  expect(got.card!.actions).toEqual([{ type: 'Action.OpenUrl', title: 'Open the link', url: LINK }]);
  await expect
    .poll(async () => ((await call(alice, 'GET', '/runs')).body as { items: { id: string; state: string }[] }).items.find((r) => r.id === run.id)?.state, { timeout: 60_000 })
    .toBe('done');
  expect(await events()).toContainEqual(`result: sent to ${managerAddress} on Microsoft Teams`);
  expect(await chat(outsider)).toEqual([]);
  // The settings page lists who may be messaged.
  const settings = (await call(alice, 'GET', '/admin/settings')).body as { sections: { table: string; keys: { key: string; value: unknown }[] }[] };
  expect(settings.sections.find((x) => x.table === 'teams')?.keys.find((k) => k.key === 'other_recipients')?.value).toEqual([`@${OTHERS}`]);
  await call(alice, 'DELETE', '/admin/providers/e2e-teams-others', undefined, { 'if-match': '*' });
  await alice.context().close();
});

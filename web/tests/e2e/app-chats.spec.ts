// Slack and Discord, end to end through a stand-in of each platform's API
// (tools/harness/slack-service, discord-service): in each chat, two people link their accounts from
// Preferences with a code they send to Salsa's bot (Slack's `link CODE`, Discord's `/link` command);
// a run of alice's on a prod desktop has its act held, and the message in her chat confirms it; the
// run's message_person to bob is held for her, confirmed from her chat too, and reaches bob's chat
// with its link; it asks alice a question, and she replies from her chat; they unlink.
//
// The spec has its own login-mode server, test IdP and stand-ins (beforeAll, once per worker), so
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
const QUESTION = 'Bob has it. Shall I close the window?';
const LINK = 'https://changedesk.example.test/change/CHG0001';

interface Line {
  readonly [key: string]: unknown;
}

/** Spawns `cmd` and reads its first stdout line as JSON. */
async function started(cmd: string, args: string[]): Promise<{ child: ChildProcess; line: Line }> {
  const child = spawn(cmd, args, { stdio: ['ignore', 'pipe', 'inherit'], env: { ...process.env, RUST_LOG: process.env['RUST_LOG'] ?? 'warn,salsa_edge::chat=info,salsa_edge::notify=info' } });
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

type Chat = 'slack' | 'discord';
const NAMES: Record<Chat, string> = { slack: 'Slack', discord: 'Discord' };

let idp: ChildProcess | null = null;
let server: ChildProcess | null = null;
const standIns: ChildProcess[] = [];
const urls: Record<Chat, string> = { slack: '', discord: '' };
let state = '';
let base = '';
let vendor: Vendor | null = null;
let desk: Desktop | null = null;

test.beforeAll(async () => {
  test.setTimeout(120_000);
  const bin = process.env['SALSA_E2E_BIN'] ?? path.join(REPO, 'target/debug/salsa');
  const devBin = process.env['SALSA_E2E_DEV_BIN'] ?? path.join(REPO, 'target/debug/salsa-dev');
  state = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-chats-'));
  const port = heldPort();
  base = `https://localhost:${port}`;
  const dex = await started(devBin, ['testenv', 'idp', '--json', '--redirect-uri', `${base}/auth/oidc/callback`]);
  idp = dex.child;
  const ca = path.join(state, 'tls', 'cert.pem');
  const common = ['--json', '--salsa', base, '--ca', ca, '--parent', String(process.pid)];
  const slack = await started('python3', ['-I', path.join(REPO, 'tools/harness/slack-service'), ...common,
    '--bot-token-file', path.join(state, 'slack-bot-token'), '--signing-secret-file', path.join(state, 'slack-signing-secret'), '--log', path.join(state, 'slack.log')]);
  const discord = await started('python3', ['-I', path.join(REPO, 'tools/harness/discord-service'), ...common,
    '--bot-token-file', path.join(state, 'discord-bot-token'), '--log', path.join(state, 'discord.log')]);
  standIns.push(slack.child, discord.child);
  urls.slack = slack.line['url'] as string;
  urls.discord = discord.line['url'] as string;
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
      '[slack]',
      `bot_token_file = ${JSON.stringify(slack.line['bot_token_file'])}`,
      `signing_secret_file = ${JSON.stringify(slack.line['signing_secret_file'])}`,
      `api = ${JSON.stringify(urls.slack)}`,
      '',
      '[discord]',
      `application_id = ${JSON.stringify(discord.line['application_id'])}`,
      `public_key = ${JSON.stringify(discord.line['public_key'])}`,
      `bot_token_file = ${JSON.stringify(discord.line['bot_token_file'])}`,
      `api = ${JSON.stringify(urls.discord)}`,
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
  for (const s of standIns) await stop(s);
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

interface ChatUser {
  id: string;
  name: string;
}

/** A message the bot sent, as the stand-ins show it. */
interface Sent {
  user: string;
  text: string | null;
  title: string | null;
  words: string[];
  buttons: { title: string; url: string | null }[];
}

async function standIn(chat: Chat, method: string, route: string, body?: unknown): Promise<any> {
  const r = await fetch(`${urls[chat]}${route}`, {
    method,
    ...(body === undefined ? {} : { headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) }),
  });
  return r.json();
}

/** What Salsa sent to `user`'s direct messages with the bot. */
async function messages(chat: Chat, user: ChatUser): Promise<Sent[]> {
  return (await standIn(chat, 'GET', `/messages?user=${encodeURIComponent(user.id)}`)) as Sent[];
}

/** Links `page`'s person to a new user of `chat`'s stand-in, from Preferences, as a person does:
 * the code it shows, sent to the bot from the chat. */
async function link(chat: Chat, page: Page, name: string): Promise<ChatUser> {
  const user = (await standIn(chat, 'POST', '/users', { name })) as ChatUser;
  await page.goto(`${base}/app/preferences`);
  const section = page.getByTestId(`app-prefs-${chat}`);
  await expect(section.getByTestId(`app-${chat}-standing`)).toHaveText(new RegExp(`^Link your ${NAMES[chat]} account`));
  await section.getByTestId(`app-${chat}-link`).click();
  const command = (await section.getByTestId(`app-${chat}-command`).textContent()) ?? '';
  expect(command).toMatch(chat === 'discord' ? /^\/link [A-HJKMNP-Z2-9]{8}$/ : /^link [A-HJKMNP-Z2-9]{8}$/);
  expect(await axeViolations(page)).toEqual([]);
  // The Get a new code button keeps the focus.
  await expect(section.getByTestId(`app-${chat}-link`)).toBeFocused();
  if (chat === 'discord') {
    // Asking for a code registered the application's /link command.
    await expect.poll(async () => ((await standIn(chat, 'GET', '/commands')) as { name: string }[]).map((c) => c.name), { timeout: 15_000 }).toEqual(['link']);
  }
  const said = await standIn(chat, 'POST', '/say', { user: user.id, text: command });
  expect(said.status, JSON.stringify(said)).toBe(200);
  await expect(section.getByTestId(`app-${chat}-standing`)).toHaveText(new RegExp(`^Linked to ${name} in ${NAMES[chat]} since `), { timeout: 15_000 });
  await expect(section.getByTestId(`app-${chat}-status`)).toHaveText(`Linked to ${NAMES[chat]}`);
  await expect(section.getByTestId(`app-${chat}-unlink`)).toBeFocused();
  expect(await axeViolations(page)).toEqual([]);
  // The bot said so in their chat.
  await expect.poll(async () => (await messages(chat, user)).map((m) => m.text), { timeout: 15_000 }).toContainEqual(expect.stringMatching(/^Linked: /));
  return user;
}

for (const chat of ['slack', 'discord'] as const) {
  test(`a run's held confirmation is confirmed from its person's ${NAMES[chat]}, and its message reaches another person's ${NAMES[chat]} once she confirms it @app`, async ({ browser }) => {
    test.setTimeout(180_000);
    const alice = await signedIn(browser, 'alice@example.test');
    const bob = await signedIn(browser, 'bob@example.test');
    const aliceChat = await link(chat, alice, `Alice ${NAMES[chat]}`);
    const bobChat = await link(chat, bob, `Bob ${NAMES[chat]}`);

    // A run of alice's on a prod desktop: its act is held, then its message to bob is.
    vendor = await startVendor([
      'say', 'I type it.', 'click', 683, 384, '+', 'type', 'salsa',
      'say', 'I tell bob.', 'message_person', 'bob@example.test', 'Please approve the *change* request.', 'with', 'link', JSON.stringify(LINK),
      'chat', QUESTION, 'say', 'Done.', 'done',
    ]);
    desk = await desktopFor(state, [], ['--tag', 'prod', '--role', 'ops']);
    const providerName = `e2e-${chat}`;
    const provider = await call(alice, 'PUT', `/admin/providers/${providerName}`, {
      kind: 'anthropic', model: 'claude-opus-5-5', base_url: `http://127.0.0.1:${vendor.port}`, roles: ['ops'], run_tokens: 2_000_000, key: vendor.key,
    }, { 'if-none-match': '*' });
    expect(provider.status, JSON.stringify(provider.body)).toBe(201);
    const created = await call(alice, 'POST', '/runs', { task: 'Type salsa, then ask bob to approve', target: desk.target, provider: providerName });
    expect(created.status, JSON.stringify(created.body)).toBe(201);
    const run = created.body as { id: string };
    const events = async () => ((await call(alice, 'GET', `/runs/${run.id}/events`)).body as { events: { kind: string; text: string }[] }).events.map((e) => `${e.kind}: ${e.text}`);

    /** The newest message in alice's chat that asks her to confirm, once there are `n`. */
    const held = async (n: number) => {
      const asking = async () => (await messages(chat, aliceChat)).filter((m) => m.title === 'A confirmation waits for you');
      await expect
        .poll(async () => (await asking()).length, { timeout: 60_000 })
        .toBe(n)
        .catch(async (e: unknown) => {
          throw new Error(`${String(e)}\nthe run's events: ${JSON.stringify(await events())}\nalice's chat: ${JSON.stringify(await messages(chat, aliceChat))}`);
        });
      return (await asking()).at(-1)!;
    };
    /** The words of a message, held text among them, with Discord's code fences and escapes off. */
    const words = (m: Sent) => m.words.map((w) => w.replace(/```\n?/g, '').replace(/\\(.)/g, '$1').trim());

    // The act's message: what is held, Confirm, Decline, and the confirmation in Salsa.
    const act = await held(1);
    expect(words(act).join('\n')).toMatch(new RegExp(`(pointer|keyboard): .* on ${desk.target}`));
    expect(act.buttons.map((b) => b.title)).toEqual(['Confirm', 'Decline', 'Open in Salsa', 'Stop run']);
    expect(act.buttons[2]!.url).toMatch(new RegExp(`^${base}/app/confirmations/ap-[0-9a-f]{24}$`));
    // Confirmed from the chat: the bot says so, and the run goes on to its message.
    expect((await standIn(chat, 'POST', '/press', { user: aliceChat.id, title: 'Confirm' })).status).toBe(200);
    await expect.poll(async () => (await messages(chat, aliceChat)).map((m) => m.text), { timeout: 15_000 }).toContainEqual('Confirmed: the agent goes on.');

    // The message, held for alice: its words say what goes to whom.
    const message = await held(2);
    expect(words(message).join('\n')).toContain(`person.message: to bob@example.test: Please approve the *change* request.\nlink: ${LINK} on ${desk.target}`);
    // Nothing reached bob before she confirms.
    expect((await messages(chat, bobChat)).filter((m) => m.title !== null)).toEqual([]);
    expect((await standIn(chat, 'POST', '/press', { user: aliceChat.id, title: 'Confirm' })).status).toBe(200);

    // Bob's chat has it: the agent's words, as they are, and its link as a button.
    await expect.poll(async () => (await messages(chat, bobChat)).filter((m) => m.title !== null).length, { timeout: 30_000 }).toBe(1);
    const got = (await messages(chat, bobChat)).find((m) => m.title !== null)!;
    expect(got.title).toBe("A message from alice@example.test's agent");
    expect(words(got)[0]).toBe('Please approve the *change* request.');
    expect(got.buttons).toEqual([expect.objectContaining({ title: 'Open the link', url: LINK })]);
    // The run asks alice: her chat has its question, and takes her reply.
    await expect
      .poll(async () => (await messages(chat, aliceChat)).filter((m) => m.title === 'An agent waits for your reply').map((m) => words(m).at(-1)), { timeout: 30_000 })
      .toEqual([expect.stringContaining(QUESTION)]);
    expect((await standIn(chat, 'POST', '/press', { user: aliceChat.id, title: chat === 'slack' ? 'Send reply' : 'Reply', text: 'No, leave it.' })).status).toBe(200);
    await expect.poll(async () => (await messages(chat, aliceChat)).map((m) => m.text), { timeout: 15_000 }).toContainEqual(expect.stringMatching(/^Sent to the agent of /));
    expect(await events()).toContainEqual('message: No, leave it.');
    await expect
      .poll(async () => ((await call(alice, 'GET', '/runs')).body as { items: { id: string; state: string }[] }).items.find((r) => r.id === run.id)?.state, { timeout: 60_000 })
      .toBe('done');
    expect(await events()).toContainEqual(`result: sent to bob@example.test on ${NAMES[chat]}`);
    // Her chat has the run's end too.
    await expect.poll(async () => (await messages(chat, aliceChat)).map((m) => m.title), { timeout: 30_000 }).toContainEqual('A run ended');

    // They unlink: the focus goes to Link, and a button in the old chat decides nothing now.
    for (const page of [alice, bob]) {
      await page.goto(`${base}/app/preferences`);
      const section = page.getByTestId(`app-prefs-${chat}`);
      await section.getByTestId(`app-${chat}-unlink`).click();
      await expect(section.getByTestId(`app-${chat}-status`)).toHaveText(`Unlinked from ${NAMES[chat]}`);
      await expect(section.getByTestId(`app-${chat}-link`)).toBeFocused();
    }
    expect((await call(alice, 'GET', `/me/chats/${chat}`)).body).toMatchObject({ chat, bot: true, linked: null });
    expect((await standIn(chat, 'POST', '/press', { user: aliceChat.id, title: 'Decline' })).status).toBe(200);
    await expect.poll(async () => (await messages(chat, aliceChat)).map((m) => m.text).at(-1), { timeout: 15_000 }).toMatch(/isn't linked to Salsa/);
    await call(alice, 'DELETE', `/admin/providers/${providerName}`, undefined, { 'if-match': '*' });
    await alice.context().close();
    await bob.context().close();
  });
}

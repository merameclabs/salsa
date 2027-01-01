// The vision demo, walked end to end on the release binary. `32.demo.walk`'s
// demo.sh starts tools/demo-env.sh's environment (login mode, from an empty state directory, with
// no --web-root) and runs this one test against it; SALSA_DEMO names its demo.json.
//
// Alice does everything through the app's controls (the server's root, where she
// starts, opens it). The agent is this test's own code: a
// registered app (demo-agent, "Demo agent") that signs in as Claude Code does (an OAuth code flow
// with PKCE, returning to a loopback callback of its own) and speaks MCP over HTTP with its Bearer
// token, declaring no elicitation. The evidence is on the targets: files the commands write in a
// fresh directory D.

import { createHash, randomBytes } from 'node:crypto';
import { existsSync, mkdirSync, readFileSync, rmSync } from 'node:fs';
import { type Server, createServer } from 'node:http';

import { type APIRequestContext, type Page, expect, request, test } from '@playwright/test';

import { PROMPT, hookOf, panel, panelOpen, panelStatus, screenText, sessionOpen, typeLine } from '../e2e/app-helpers.ts';
import { card, openInbox } from '../e2e/app-inbox-helpers.ts';
import {
  clickXterm,
  closeSession,
  desktopDrawn,
  desktopPoint,
  desktopStats,
  egressShown,
  psnrAtLeast,
} from '../e2e/desktop-app-helpers.ts';
import { type Vnc, typeKeys } from '../e2e/desktop-helpers.ts';

interface DemoTarget {
  name: string;
  kind: string;
  tags: string[];
  display?: string;
  width?: number;
  height?: number;
}

interface Demo {
  url: string;
  user: { email: string; password: string };
  agent: { client_id: string; name: string; redirect_uri: string };
  targets: DemoTarget[];
}

function demo(): Demo {
  const file = process.env['SALSA_DEMO'];
  if (!file) throw new Error('SALSA_DEMO is unset: it names the demo.json that tools/demo-env.sh writes');
  return JSON.parse(readFileSync(file, 'utf8')) as Demo;
}

const MCP_VERSION = '2026-07-28';
const TARGETS = ['dev-ssh', 'prod-ssh', 'dev-vnc', 'dev-rdp'];

/** A testenv's X display, as desktop-helpers' X tools take it. */
function display(t: DemoTarget | undefined): Vnc {
  if (t?.display === undefined) throw new Error(`demo.json gives no display for ${t?.name}`);
  return { display: t.display } as Vnc;
}

/** A file's lines, or null while it doesn't exist. */
function lines(file: string): string[] | null {
  return existsSync(file) ? readFileSync(file, 'utf8').split('\n').filter((l) => l !== '') : null;
}

/** One `tools/call`'s result. */
interface Result {
  isError: boolean;
  sc: Record<string, unknown>;
  content: { type: string; mimeType?: string; text?: string }[];
  raw: string;
}

/** The scripted agent: its token, and MCP calls at URL/mcp with it. */
class Agent {
  token = '';
  readonly url: string;
  readonly http: APIRequestContext;
  constructor(url: string, http: APIRequestContext) {
    this.url = url;
    this.http = http;
  }

  async call(tool: string, args: Record<string, unknown>): Promise<Result> {
    const headers: Record<string, string> = {
      authorization: `Bearer ${this.token}`,
      'content-type': 'application/json',
      accept: 'application/json, text/event-stream',
      'mcp-protocol-version': MCP_VERSION,
      'mcp-method': 'tools/call',
      'mcp-name': tool,
    };
    if (typeof args['handle'] === 'string') headers['mcp-param-handle'] = args['handle'];
    const response = await this.http.post(`${this.url}/mcp`, {
      headers,
      data: {
        jsonrpc: '2.0',
        id: 1,
        method: 'tools/call',
        params: {
          name: tool,
          arguments: args,
          _meta: {
            'io.modelcontextprotocol/protocolVersion': MCP_VERSION,
            'io.modelcontextprotocol/clientCapabilities': {},
            'salsa/structuredContent': true,
            'io.modelcontextprotocol/clientInfo': { name: 'salsa-demo-walk', version: '32' },
          },
        },
      },
    });
    const raw = await response.text();
    expect(response.status(), `${tool}: ${raw.slice(0, 600)}`).toBe(200);
    const body = JSON.parse(raw) as { result?: { structuredContent: Record<string, unknown>; isError: boolean; content: Result['content'] } };
    expect(body.result, `${tool}: ${raw.slice(0, 600)}`).toBeDefined();
    const result = body.result!;
    return { isError: result.isError, sc: result.structuredContent, content: result.content, raw };
  }

  /** A call that must succeed. */
  async ok(tool: string, args: Record<string, unknown>): Promise<Result> {
    const r = await this.call(tool, args);
    expect(r.isError, `${tool}: ${JSON.stringify(r.sc).slice(0, 600)}`).toBe(false);
    return r;
  }
}

/** The agent's loopback callback: an HTTP server on 127.0.0.1 that keeps the first /callback's
 * query and answers every request with a page. */
function callbackServer(): Promise<{ port: number; server: Server; got: Promise<URLSearchParams> }> {
  let resolveGot: (q: URLSearchParams) => void = () => {};
  const got = new Promise<URLSearchParams>((resolve) => {
    resolveGot = resolve;
  });
  return new Promise((resolve, reject) => {
    const server = createServer((req, res) => {
      const u = new URL(req.url ?? '/', 'http://127.0.0.1');
      if (u.pathname === '/callback') resolveGot(u.searchParams);
      res.writeHead(200, { 'content-type': 'text/html; charset=utf-8' });
      res.end('<!doctype html><title>agent</title><p>Back in the demo agent.</p>');
    });
    server.once('error', reject);
    server.listen(0, '127.0.0.1', () => {
      const address = server.address();
      resolve({ port: typeof address === 'object' && address !== null ? address.port : 0, server, got });
    });
  });
}

/** Opens `target` from the app's home at `url/app/?transport=webtransport`, by its link, and waits
 * until it is open over WebTransport. */
async function openOver(page: Page, url: string, target: string): Promise<void> {
  await page.goto(`${url}/app/?transport=webtransport`);
  await page.getByTestId(`salsa-target-${target}`).click();
  await sessionOpen(page);
  await expect.poll(async () => (await hookOf(page).net())?.transport ?? null).toBe('webtransport');
  expect((await hookOf(page).net())?.status).toContain('connected');
}

/** Alice's desktop step: over WebTransport, as video (V) or, for an RDP desktop,
 * over passthrough, composed in the page; the picture matches the X screen (over passthrough
 * the composite, which `psnrAtLeast` reads); the command she types, `echo WORD >D/FILE`, writes
 * D/`file`. */
async function aliceDesktop(
  page: Page,
  url: string,
  t: DemoTarget,
  d: string,
  word: string,
  file: string,
  egress: 'v' | 'passthrough',
): Promise<void> {
  await openOver(page, url, t.name);
  await desktopDrawn(page);
  await egressShown(page, egress);
  await expect
    .poll(
      async () => {
        const stats = await desktopStats(page);
        return (egress === 'v' ? stats.video?.frames : stats.passthrough?.frames) ?? 0;
      },
      { timeout: 10_000 },
    )
    .toBeGreaterThan(0);
  expect((await desktopStats(page)).egress).toBe(egress);
  await psnrAtLeast(page, display(t), 40, 10_000);
  await clickXterm(page);
  await typeKeys(page, `echo ${word} >${d}/${file}`);
  await page.keyboard.press('Enter');
  await expect.poll(() => lines(`${d}/${file}`), { timeout: 5000 }).toEqual([word]);
  await closeSession(page);
}

test('the vision, end to end, on the release binary', async ({ page }) => {
  const env = demo();
  const url = env.url.replace(/\/$/, '');
  const target = (name: string) => env.targets.find((t) => t.name === name);
  expect(env.targets.map((t) => t.name)).toEqual(TARGETS);
  // D: a short path the targets' shells and xterms write to (all on this machine).
  const d = `/tmp/salsa-demo-${randomBytes(3).toString('hex')}`;
  mkdirSync(d, { mode: 0o700 });
  const http = await request.newContext({ ignoreHTTPSErrors: true });
  const agent = new Agent(url, http);
  const callback = await callbackServer();
  try {
    await test.step('alice signs in', async () => {
      // The server's root opens the app, at its sign-in.
      await page.goto(`${url}/`);
      await expect(page).toHaveURL((u) => u.href.startsWith(`${url}/app/`));
      await expect(page.getByTestId('app-sign-in')).toBeVisible();
      await page.getByTestId('app-sign-in-oidc').click();
      await page.locator('#login').fill(env.user.email);
      await page.locator('#password').fill(env.user.password);
      await page.locator('#submit-login').click();
      await expect(page).toHaveURL(`${url}/app/`);
      await expect(page.getByTestId('app-user-menu')).toHaveText(env.user.email);
      for (const name of TARGETS) await expect(page.getByTestId(`salsa-target-${name}`)).toBeVisible();
    });

    await test.step('a terminal over WebTransport', async () => {
      await openOver(page, url, 'dev-ssh');
      await expect.poll(() => screenText(page), { timeout: 10_000 }).toContain(PROMPT);
      await typeLine(page, 'echo hello-$((6*7))');
      await expect.poll(() => screenText(page), { timeout: 10_000 }).toMatch(/^hello-42$/m);
      await closeSession(page);
    });

    await test.step('a VNC desktop as H.264 video', async () => {
      await aliceDesktop(page, url, target('dev-vnc')!, d, 'alice-on-vnc', 'alice-vnc.txt', 'v');
    });

    await test.step('an RDP desktop over passthrough', async () => {
      await aliceDesktop(page, url, target('dev-rdp')!, d, 'alice-on-rdp', 'alice-rdp.txt', 'passthrough');
    });

    await test.step('alice authorizes the agent', async () => {
      const verifier = randomBytes(32).toString('base64url');
      const state = randomBytes(16).toString('base64url');
      const redirect = `http://127.0.0.1:${callback.port}/callback`;
      const query = new URLSearchParams({
        response_type: 'code',
        client_id: env.agent.client_id,
        redirect_uri: redirect,
        code_challenge: createHash('sha256').update(verifier).digest('base64url'),
        code_challenge_method: 'S256',
        state,
        scope: 'mcp offline_access',
        resource: `${url}/mcp`,
      });
      await page.goto(`${url}/oauth/authorize?${query.toString()}`);
      // The app's consent page.
      await expect(page).toHaveURL(/\/app\/consent\/[A-Za-z0-9_-]{43}$/);
      await expect(page.getByTestId('app-consent-wants')).toHaveText(`${env.agent.name} wants to use Salsa as ${env.user.email}.`);
      await expect(page.getByTestId('app-consent-client-id')).toHaveText(env.agent.client_id);
      await expect(page.getByTestId('app-consent-loopback')).toBeVisible();
      await expect(page.getByTestId('app-consent-loopback')).toHaveText('This app runs on this computer, so Salsa can’t confirm which app is asking. Allow it only if you just started this yourself.');
      const boxes = page.getByTestId('app-consent-target');
      await expect(boxes).toHaveCount(TARGETS.length);
      expect(await boxes.evaluateAll((all) => all.map((b) => (b as HTMLInputElement).value))).toEqual([...TARGETS].sort());
      for (const box of await boxes.all()) await expect(box).toBeChecked();
      await page.getByTestId('app-consent-allow').click();
      const got = await callback.got;
      expect(got.get('state')).toBe(state);
      const code = got.get('code');
      expect(code).toMatch(/^[A-Za-z0-9_-]{43}$/);
      const token = await http.post(`${url}/oauth/token`, {
        form: {
          grant_type: 'authorization_code',
          code: code!,
          redirect_uri: redirect,
          code_verifier: verifier,
          client_id: env.agent.client_id,
          resource: `${url}/mcp`,
        },
      });
      const body = (await token.json()) as Record<string, unknown>;
      expect(token.status(), JSON.stringify(body)).toBe(200);
      expect(typeof body['access_token']).toBe('string');
      expect(typeof body['refresh_token']).toBe('string');
      agent.token = body['access_token'] as string;
    });

    const handles: Record<string, string> = {};
    await test.step('the agent runs commands and edits a file', async () => {
      const opened = await agent.ok('session_open', { target: 'dev-ssh', open_key: `demo-ssh-${randomBytes(4).toString('hex')}` });
      handles['dev-ssh'] = opened.sc['handle'] as string;
      const uname = await agent.ok('shell_run', { handle: handles['dev-ssh'], cmd: 'uname -a' });
      expect(uname.sc['exit_code']).toBe(0);
      expect(`${(uname.sc['head'] as string | null) ?? ''}${(uname.sc['tail'] as string | null) ?? ''}`).toContain('Linux');
      const notes = `${d}/notes.txt`;
      const created = await agent.ok('fs_write', { handle: handles['dev-ssh'], path: notes, if_match: 'absent', content: 'draft\n' });
      const sha = created.sc['sha256'] as string;
      expect(sha).toBe(createHash('sha256').update('draft\n').digest('hex'));
      await agent.ok('fs_write', {
        handle: handles['dev-ssh'],
        path: notes,
        if_match: sha,
        edit: { old_string: 'draft', new_string: 'final' },
      });
      expect(readFileSync(notes, 'utf8')).toBe('final\n');
    });

    await test.step('a held command waits for alice', async () => {
      const opened = await agent.ok('session_open', { target: 'prod-ssh', open_key: `demo-prod-${randomBytes(4).toString('hex')}` });
      handles['prod-ssh'] = opened.sc['handle'] as string;
      const cmd = `echo confirmed-by-alice >${d}/prod.txt`;
      const run = { handle: handles['prod-ssh'], cmd };
      const held = await agent.call('shell_run', run);
      expect(held.isError).toBe(true);
      expect(held.sc['code']).toBe('approval_required');
      const approval = held.sc['approval'] as { id: string; url: string };
      expect(approval.id).toMatch(/^ap-[0-9a-f]{24}$/);
      expect(existsSync(`${d}/prod.txt`)).toBe(false);
      // Alice's Inbox lists it (polled every 5 s): the agent, the target, the command. Confirm.
      await page.goto(`${url}/app/`);
      await openInbox(page);
      const item = card(page, approval.id);
      await expect(item).toBeVisible({ timeout: 20_000 });
      await expect(item.getByTestId('app-confirm-plain')).toContainText(env.agent.name);
      await expect(item.getByTestId('app-confirm-plain')).toContainText('prod-ssh');
      await expect(item.getByTestId('app-confirm-detail')).toHaveText(cmd);
      await item.getByTestId('app-confirm-yes').click();
      await expect(page.getByTestId('app-inbox-status')).toHaveText('Confirmed: run a command on prod-ssh.');
      const decided = await agent.ok('wait_event', { handle: handles['prod-ssh'], approval_id: approval.id });
      expect(decided.sc['event']).toBe('approval_decided');
      expect((decided.sc['approval'] as { status: string }).status).toBe('confirmed');
      // The same call again runs, once.
      const ran = await agent.ok('shell_run', run);
      expect(ran.sc['exit_code']).toBe(0);
      expect(lines(`${d}/prod.txt`)).toEqual(['confirmed-by-alice']);
    });

    const vncFile = `${d}/vnc.txt`;
    await test.step('the agent drives the desktop', async () => {
      const opened = await agent.ok('session_open', { target: 'dev-vnc', open_key: `demo-vnc-${randomBytes(4).toString('hex')}` });
      handles['dev-vnc'] = opened.sc['handle'] as string;
      expect(opened.content.some((c) => c.type === 'image' && c.mimeType === 'image/png')).toBe(true);
      await agent.ok('act', {
        handle: handles['dev-vnc'],
        actions: [
          { type: 'click', x: 200, y: 100 },
          { type: 'type', text: `echo agent-on-vnc >>${vncFile}\n` },
        ],
      });
      await expect.poll(() => lines(vncFile)?.[0] ?? null, { timeout: 5000 }).toBe('agent-on-vnc');
    });

    await test.step('alice watches, takes over and hands back', async () => {
      const handle = handles['dev-vnc']!;
      // Her Inbox lists the agent's live sessions: Watch opens one in her workspace.
      await page.goto(`${url}/app/`);
      await openInbox(page);
      const item = page.locator('tr', { has: page.getByTestId(`app-inbox-session-${handle}`) });
      await expect(item).toBeVisible({ timeout: 20_000 });
      await expect(item.getByTestId('app-inbox-session-agent')).toContainText(env.agent.name);
      await expect(item).toContainText('dev-vnc');
      await item.getByTestId('app-inbox-session-watch').click();
      const tab = page;
      const watching = panel(page, `join.${handle}`);
      await panelOpen(watching);
      await expect(watching.getByTestId('app-lease-state')).toHaveText('The agent is in control.');
      await expect.poll(async () => (await desktopStats(tab)).frames, { timeout: 10_000 }).toBeGreaterThan(0);

      // The agent's pointer shows where it moved.
      await agent.ok('act', { handle, actions: [{ type: 'move', x: 400, y: 300 }] });
      const pointer = tab.getByTestId('remote-pointer');
      await expect(pointer).toBeVisible({ timeout: 5000 });
      const at = await desktopPoint(tab, 400, 300);
      await expect
        .poll(
          async () => {
            const box = await pointer.boundingBox();
            const shape = (await desktopStats(tab)).cursor;
            const hot = shape === null || shape.width === 0 ? { x: 0, y: 0 } : { x: shape.hot_x, y: shape.hot_y };
            if (box === null) return Infinity;
            return Math.max(Math.abs(box.x + hot.x - (at.x - 0.5)), Math.abs(box.y + hot.y - (at.y - 0.5)));
          },
          { timeout: 5000 },
        )
        .toBeLessThanOrEqual(1);

      // Take over: the agent is refused.
      await watching.getByTestId('app-lease-take-over').click();
      await expect(watching.getByTestId('app-lease-state')).toHaveText('You’re in control.');
      const refused = await agent.call('observe', { handle });
      expect(refused.isError).toBe(true);
      expect(refused.sc['code']).toBe('control_revoked');

      // Alice types into the xterm.
      const typed = `echo a-person-was-here >>${vncFile}`;
      await clickXterm(tab);
      await typeKeys(tab, typed);
      await tab.keyboard.press('Enter');
      await expect.poll(() => lines(vncFile), { timeout: 5000 }).toEqual(['agent-on-vnc', 'a-person-was-here']);

      // Hand back: the agent hears of it, in counts, never keys.
      await watching.getByTestId('app-lease-hand-back').click();
      await expect(watching.getByTestId('app-lease-state')).toHaveText('The agent is in control.');
      const returned = await agent.ok('wait_event', { handle });
      expect(returned.sc['event']).toBe('lease_returned');
      const activity = returned.sc['human_activity'] as { took_control: boolean; by: string; key_presses: number };
      expect(activity.took_control).toBe(true);
      expect(activity.by).toMatch(/^u-[0-9a-f]{24}$/);
      expect(activity.key_presses).toBeGreaterThanOrEqual(typed.length + 1);
      expect(returned.raw).not.toContain('a-person');
      const step = returned.sc['step'] as string;
      expect(step).toMatch(/^\d+\.\d+\.\d+$/);
      await agent.ok('act', {
        handle,
        step,
        actions: [
          { type: 'click', x: 200, y: 100 },
          { type: 'type', text: `echo agent-again >>${vncFile}\n` },
        ],
      });
      await expect
        .poll(() => lines(vncFile), { timeout: 5000 })
        .toEqual(['agent-on-vnc', 'a-person-was-here', 'agent-again']);
    });

    await test.step('the agent closes its sessions', async () => {
      for (const name of ['dev-vnc', 'prod-ssh', 'dev-ssh']) {
        await agent.ok('session_close', { handle: handles[name] });
      }
      // The watched session ends in her workspace, and the Inbox lists none of them.
      const handle = handles['dev-vnc']!;
      await expect.poll(async () => (await panelStatus(panel(page, `join.${handle}`))).status, { timeout: 10_000 }).toBe('closed');
      await openInbox(page);
      for (const name of ['dev-vnc', 'prod-ssh', 'dev-ssh']) {
        await expect(page.getByTestId(`app-inbox-session-${handles[name]}`)).toHaveCount(0, { timeout: 15_000 });
      }
    });
  } finally {
    callback.server.close();
    await http.dispose();
    rmSync(d, { recursive: true, force: true });
  }
});

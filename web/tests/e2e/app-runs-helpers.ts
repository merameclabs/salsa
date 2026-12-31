// Agents in the app's e2e helpers: a fake LLM provider (checks/app/vendor.py replaying a Claude transcript,
// made from steps by checks/app/transcript.py) and its provider set up through the admin API of the
// --dev server, with a unique name: the suite runs three times over on several workers against one server.

import { type ChildProcess, execFileSync, spawn } from 'node:child_process';
import { createHash, randomBytes } from 'node:crypto';
import { existsSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import { type Locator, type Page, expect } from '@playwright/test';

import { agentHeaders } from './desktop-helpers.ts';
import { changeWaiting, salsaUrl } from './helpers.ts';

const REPO = fileURLToPath(new URL('../../../', import.meta.url));

/** A step of a transcript: checks/app/transcript.py's words (its docstring lists them), the one
 * builder of the fake vendor's transcripts, which the checks and the harness use too. So a new tool
 * of the runner's, or a change to how a run ends, is an edit there, not here. */
export type Step = string | number;

/** The toolset transcript: click, type salsa, press Return, take a screenshot; then Done,
 * said and ended with the runner's task_done. */
export const TOOLSET: readonly Step[] = ['click', 683, 384, '+', 'type', 'salsa', '+', 'key', 'Return', '+', 'screenshot', 'say', 'Done.', 'done'];

/** The vendor whose API a transcript's answers are: Anthropic's Messages API, OpenAI's Responses
 * API (transcript.py --vendor openai) or Gemini's Interactions API (--vendor gemini). */
export type VendorKind = 'anthropic' | 'openai' | 'gemini';

/** Writes the transcript of `steps` to `file` (checks/app/transcript.py), as `kind`'s answers. */
export function writeTranscript(file: string, steps: readonly Step[], kind: VendorKind = 'anthropic'): void {
  try {
    execFileSync('python3', ['-I', path.join(REPO, 'checks/app/transcript.py'), '--out', file, '--vendor', kind, ...steps.map(String)], { stdio: ['ignore', 'ignore', 'pipe'] });
  } catch (e) {
    throw new Error(`checks/app/transcript.py refused ${JSON.stringify(steps)}: ${String((e as { stderr?: unknown }).stderr ?? e)}`);
  }
}

export interface Vendor {
  readonly port: number;
  readonly key: string;
  readonly log: string;
  readonly child: ChildProcess;
  readonly dir: string;
  stop(): void;
}

/** The fake model's look, a turn of its own after the transcript's (vendor.py's `--look`): the
 * answer a `seen` turn's request gets while its screenshot doesn't show the page ready. */
const LOOK: Step[] = ['say', "The page isn't on my screen yet: I look again.", 'screenshot'];

/** Starts the fake vendor on `transcript` (a file, or the steps of one, as `kind`'s answers), with
 * `holds` (`N:FILE`, its Nth answer, from 0, kept until FILE exists): its port, the key it wants,
 * and its log. Each of `seen` (steps' turns that `holds` holds on a ready file of
 * tools/harness/yardstick-systems') waits also until the screenshot the model was sent shows that
 * page's ready mark, and gets a look until then (vendor.py's `--seen`): its log's lines have
 * `look`. With `byTurn`, a model many runs share: each run's request gets the transcript's answer
 * for its own turn (vendor.py's `--by-turn`), whatever the other runs did. */
export async function startVendor(transcript: string | readonly Step[] = TOOLSET, holds: string[] = [], kind: VendorKind = 'anthropic', seen: number[] = [], byTurn = false): Promise<Vendor> {
  const dir = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-vendor-'));
  let look: number | null = null;
  if (typeof transcript !== 'string') {
    const file = path.join(dir, 'transcript.json');
    try {
      writeTranscript(file, seen.length > 0 ? [...transcript, ...LOOK] : transcript, kind);
    } catch (e) {
      rmSync(dir, { recursive: true, force: true });
      throw e;
    }
    if (seen.length > 0) look = (JSON.parse(readFileSync(file, 'utf8')) as { exchanges: unknown[] }).exchanges.length - 1;
    transcript = file;
  } else if (seen.length > 0) {
    throw new Error('startVendor: `seen` needs the transcript as steps, to add its look');
  }
  const key = `sk-ant-e2e-${randomBytes(12).toString('hex')}`;
  const portFile = path.join(dir, 'port');
  const log = path.join(dir, 'log');
  const args = ['-I', path.join(REPO, 'checks/app/vendor.py'), transcript, '--port-file', portFile, '--log', log,
    '--key-sha256', createHash('sha256').update(key).digest('hex'), ...holds.flatMap((h) => ['--hold', h]),
    ...seen.flatMap((n) => ['--seen', String(n)]), ...(look === null ? [] : ['--look', String(look)]), ...(byTurn ? ['--by-turn'] : [])];
  const child = spawn('python3', args, { stdio: ['ignore', 'ignore', 'inherit'] });
  const deadline = Date.now() + 10_000;
  while (!existsSync(portFile)) {
    if (child.exitCode !== null) throw new Error(`the fake vendor exited (${child.exitCode})`);
    if (Date.now() > deadline) throw new Error('the fake vendor wrote no port within 10 s');
    await new Promise((r) => setTimeout(r, 20));
  }
  const port = Number(readFileSync(portFile, 'utf8'));
  return {
    port,
    key,
    log,
    child,
    dir,
    stop: () => {
      if (child.exitCode === null) child.kill('SIGTERM');
      rmSync(dir, { recursive: true, force: true });
    },
  };
}

/** A CA of the test's own (checks/app/private-ca.sh): its certificate's PEM, a private key's PEM
 * (a server's: what a person might paste by mistake), and the directory to remove. */
export function privateCa(): { pem: string; key: string; dir: string } {
  const dir = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-ca-'));
  execFileSync('bash', [path.join(REPO, 'checks/app/private-ca.sh'), dir], { stdio: ['ignore', 'ignore', 'inherit'] });
  return { pem: readFileSync(path.join(dir, 'ca.pem'), 'utf8'), key: readFileSync(path.join(dir, 'key.pem'), 'utf8'), dir };
}

/** A transcript file of `steps`, and the directory to remove with it. */
export function transcriptFile(steps: readonly Step[]): { path: string; dir: string } {
  const dir = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-transcript-'));
  const file = path.join(dir, 'transcript.json');
  writeTranscript(file, steps);
  return { path: file, dir };
}

/** The steps of a long run: `looks` turns that say a sentence and take a screenshot (no policy
 * holds seeing a desktop), then a click, then the end. */
export function longTranscript(looks: number): Step[] {
  const steps: Step[] = [];
  for (let n = 0; n < looks; n += 1) {
    steps.push('say', `Look ${n + 1}: the window is still drawing, so I will look at the screen once more before I click.`, 'screenshot');
  }
  return [...steps, 'say', 'Now the click.', 'click', 683, 384, 'say', 'Done.', 'done'];
}

/** One message of a Messages request, as the fake vendor's log has it. */
export interface VendorMessage {
  readonly role: string;
  readonly content: readonly { readonly type: string; readonly text?: string; readonly tool_use_id?: string }[];
}

/** The fake vendor's requests, as its log has them: its whole lines. A line the vendor is still
 * writing (a long request's, written in parts) is not one yet, and the next read has it
 * (JSON.parse failed on half a line). The prompt cache's markers
 * (`cache_control`) are set aside: they are the request's, on the last
 * block of its newest turns, never the conversation's, so a spec reads each block as the runner
 * keeps it. `checks/app/runs.sh cache` holds the markers themselves. */
export function vendorRequests(vendor: Vendor): { key_ok: boolean; auth: string | null; path: string; look?: number; body: { messages: VendorMessage[] } }[] {
  if (!existsSync(vendor.log)) return [];
  const text = readFileSync(vendor.log, 'utf8');
  return text
    .slice(0, text.lastIndexOf('\n') + 1)
    .split('\n')
    .filter((l) => l.trim() !== '')
    .map((l) => JSON.parse(l, (k, v: unknown) => (k === 'cache_control' ? undefined : v)) as { key_ok: boolean; auth: string | null; path: string; look?: number; body: { messages: VendorMessage[] } });
}

/** A unique provider name. */
export function providerName(): string {
  return `e2e-${randomBytes(4).toString('hex')}`;
}

/** Sets up provider `name` on `vendor` through the admin API, as --dev's browser. */
export async function setUpProvider(page: Page, name: string, vendor: Vendor, runTokens = 2_000_000): Promise<void> {
  const r = await page.request.put(`${salsaUrl()}/api/v1/admin/providers/${name}`, {
    headers: { 'if-none-match': '*', 'sec-fetch-site': 'same-origin' },
    data: { kind: 'anthropic', model: 'claude-opus-5-5', base_url: `http://127.0.0.1:${vendor.port}`, roles: [], run_tokens: runTokens, key: vendor.key },
  });
  if (r.status() !== 201) throw new Error(`admin_provider_put ${name}: ${r.status()} ${await r.text()}`);
}

/** Chooses provider `name` in an agent panel, once the panel has read its providers (its task
 * field shows then): asked sooner, a panel that hasn't yet has no choice to make, and its run
 * would start on whichever provider comes first, another test's beside this one. */
export async function chooseProvider(agent: Locator, name: string): Promise<void> {
  await expect(agent.getByTestId('salsa-agent-task')).toBeVisible({ timeout: 15_000 });
  // The panel reads its providers twice as it opens (with the panel, and as it is shown), and
  // the tests beside this one add and remove theirs meanwhile: its select is there while more than
  // one is, and goes when this test's is the only one, which is then the one a start uses. So the
  // select seen at first may be gone by the time it is chosen from: wait until `name` is chosen,
  // or there is no choice to make.
  const select = agent.getByTestId('salsa-agent-provider');
  await expect
    .poll(
      async () => {
        if ((await select.count()) === 0) return 'no choice';
        await select.selectOption(name, { timeout: 1_000 }).catch(() => undefined);
        return select.inputValue({ timeout: 1_000 }).catch(() => '');
      },
      { timeout: 15_000 },
    )
    .toMatch(new RegExp(`^(no choice|${name})$`));
}

/** Opens the new-task form's More options (its other targets, its provider), if they are closed. */
export async function moreOptions(scope: Page | Locator): Promise<void> {
  const more = scope.getByTestId('app-runs-new-more');
  // Runs' form shows them once the person is in it.
  if ((await more.count()) === 0) await scope.getByTestId('app-runs-new-task').focus();
  if ((await more.getAttribute('open')) === null) await scope.getByTestId('app-runs-new-more-toggle').click();
  await expect(more).toHaveAttribute('open', '');
}

/** Chooses provider `name` in the new-task form, under its More options. */
export async function formProvider(scope: Page | Locator, name: string): Promise<void> {
  await moreOptions(scope);
  await scope.getByTestId('app-runs-new-provider').selectOption(name);
}

/** Removes provider `name`, if it is there. */
export async function removeProvider(page: Page, name: string): Promise<void> {
  await page.request.delete(`${salsaUrl()}/api/v1/admin/providers/${name}`, { headers: { 'if-match': '*', 'sec-fetch-site': 'same-origin' } });
}

/** A person's act on the lease of agent session `handle` (`pause`, `hand_back`, …), from `salsa`,
 * a page of Salsa's own: the answer's status. */
export async function leaseAs(salsa: Page, handle: string, op: string): Promise<number> {
  return salsa.evaluate(
    async ({ handle, op }) =>
      (
        await fetch(`/api/v1/me/agent-sessions/${encodeURIComponent(handle)}/lease`, {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ op }),
        })
      ).status,
    { handle, op },
  );
}

const MCP_VERSION = '2026-07-28';

/** One MCP tool call as the dev agent (DPoP), as an MCP host makes it. */
export async function devMcp(page: Page, tool: string, args: Record<string, unknown>): Promise<{ sc: Record<string, unknown>; isError: boolean }> {
  const url = `${salsaUrl()}/mcp`;
  const headers: Record<string, string> = {
    ...agentHeaders('POST', url),
    'content-type': 'application/json',
    accept: 'application/json, text/event-stream',
    'mcp-protocol-version': MCP_VERSION,
    'mcp-method': 'tools/call',
    'mcp-name': tool,
  };
  if (typeof args['handle'] === 'string') headers['mcp-param-handle'] = args['handle'];
  const response = await page.request.post(url, {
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
          'io.modelcontextprotocol/clientInfo': { name: 'salsa-e2e-lease', version: '1' },
        },
      },
    },
  });
  expect(response.status(), await response.text()).toBe(200);
  const result = ((await response.json()) as { result: { structuredContent: Record<string, unknown>; isError: boolean } }).result;
  return { sc: result.structuredContent, isError: result.isError };
}

/** Makes the page's reads of `path` (a list) answer the items `change` makes of those the server
 * answers. */
export async function answerItems(page: Page, path: string, change: (items: Record<string, unknown>[]) => Record<string, unknown>[]): Promise<void> {
  await page.route(
    (u) => u.pathname === path,
    async (route) => {
      if (route.request().method() !== 'GET') return route.continue();
      // A read the page gave up (it went elsewhere) fails as the page's own would.
      const response = await route.fetch().catch(() => null);
      if (response === null) return route.abort().catch(() => {});
      if (response.status() !== 200) return route.fulfill({ response });
      const body = (await response.json()) as { items: Record<string, unknown>[] };
      return route.fulfill({ response, json: { ...body, items: change(body.items) } }).catch(() => {});
    },
  );
}

/** Makes the page's reads of `path` (a list) answer only the items `kept` keeps, of what the
 * server answers. */
const keepOnly = (page: Page, path: string, kept: (item: Record<string, unknown>) => boolean) => answerItems(page, path, (items) => items.filter(kept));

/** Makes the page's reads of the runs, the agents' sessions, the confirmations,
 * the targets (and the recent ones) and the providers answer only those on `targets` (and the providers named in
 * `names`), of what the server answers, so that a test sees only what it made. */
export async function onlyRunsOn(page: Page, targets: ReadonlySet<string>, names: ReadonlySet<string>): Promise<void> {
  await onlyRunsOf(page, targets);
  await keepOnly(page, '/api/v1/me/agent-sessions', (s) => targets.has(s['target'] as string));
  await keepOnly(page, '/api/v1/me/approvals', (a) => targets.has(a['target'] as string));
  // The app's one poller reads them with the runs (`waiting_get`).
  await changeWaiting(page, 'sessions', (items) => items.filter((s) => targets.has(s['target'] as string)));
  await changeWaiting(page, 'approvals', (items) => items.filter((a) => targets.has(a['target'] as string)));
  await keepOnly(page, '/api/v1/providers', (p) => names.has(p['name'] as string));
  await keepOnly(page, '/api/v1/targets', (x) => targets.has(x['name'] as string));
  // The target pickers offer the person's recent targets first.
  await keepOnly(page, '/api/v1/me/recent-targets', (x) => targets.has(x['name'] as string));
}

/** Makes the page's reads of the runs answer only those on `targets`: the runs view's Ended list
 * shows its newest ten, and the other tests' runs,
 * started on the same server meanwhile, would push a test's own out of them. */
export async function onlyRunsOf(page: Page, targets: ReadonlySet<string>): Promise<void> {
  await keepOnly(page, '/api/v1/runs', (r) => targets.has(r['target'] as string));
  await changeWaiting(page, 'runs', (items) => items.filter((r) => targets.has(r['target'] as string)));
}

/** Stops --dev's runs still going on `targets` (a test that failed part-way), so that they don't
 * count against its runs at once. */
export async function stopRunsOn(page: Page, targets: ReadonlySet<string>): Promise<void> {
  const runs = await page.request.get(`${salsaUrl()}/api/v1/runs`).catch(() => null);
  if (!runs?.ok()) return;
  for (const r of ((await runs.json()) as { items: { id: string; target: string; ended_at: string | null }[] }).items) {
    if (targets.has(r.target) && r.ended_at === null) await page.request.post(`${salsaUrl()}/api/v1/runs/${r.id}/stop`, { headers: { 'sec-fetch-site': 'same-origin' } });
  }
}

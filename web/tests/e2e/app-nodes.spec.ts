// The Nodes page, on a two-node instance of its own (the suite's shared server is
// never drained): `salsa serve --dev` and a second node joined with a token, on one store, the
// second named with the longest name a node may have (63 characters). The page lists both, serving;
// node 2 drained by the keyboard, Undrain takes the focus and the page says drained; node 1, now the
// last serving, asks first, and Cancel gives the focus back to its Drain; undrained, node 2 serves;
// a refusal says so, and leaves the focus on the button; node 2 removed while its Drain has the
// focus takes its row away at the next read, and the focus to the table (never the page's body);
// node 1, the last, drained through its dialog says it goes on opening new sessions itself.
// No row scrolls sideways or overflows at 1280, 1024 and 768 px, and axe finds nothing, in either
// theme.

import { type ChildProcess, spawn } from 'node:child_process';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { createInterface } from 'node:readline';

import { type Page, expect, test } from '@playwright/test';

import { type Theme, axeViolations, withTheme } from './app-helpers.ts';
import { heldPort, onHeldPort } from './app-held-port.ts';
import { counts, describe as described, laidOut, measure } from './app-overflow-helpers.ts';
import { env, salsaCli } from './desktop-helpers.ts';
import { stopped } from './first-run-helpers.ts';
import { webRoot } from './web-root.ts';

const LONG = `n2-${'a'.repeat(60)}`;

let base = '';
const children: ChildProcess[] = [];

test.afterEach(async () => {
  for (const child of children.splice(0).reverse()) await stopped(child);
  if (base !== '') rmSync(base, { recursive: true, force: true });
  base = '';
});

/** `salsa ARGS…` on the sockets held for `port`, kept for the end, once it prints its first line
 * (salsa serve's listening line). */
function serve(port: number, args: string[]): Promise<void> {
  const child = spawn(...onHeldPort(port, env('SALSA_E2E_BIN'), args), { stdio: ['ignore', 'pipe', 'pipe'] });
  children.push(child);
  const stderr: string[] = [];
  createInterface({ input: child.stderr! }).on('line', (l) => stderr.push(l));
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error(`salsa serve printed nothing within 60 s: ${stderr.join('\n')}`)), 60_000);
    child.once('exit', (code) => reject(new Error(`salsa ${args.join(' ')} exited (${code}): ${stderr.join('\n')}`)));
    createInterface({ input: child.stdout! }).once('line', () => {
      clearTimeout(timer);
      child.removeAllListeners('exit');
      resolve();
    });
  });
}

/** Two nodes of one instance, both `--dev`: node 1's URL. */
async function twoNodes(): Promise<string> {
  base = mkdtempSync(path.join(process.env['GATE_TMP'] ?? tmpdir(), 'app-nodes-'));
  const store = path.join(base, 'store', 'salsa.db');
  mkdirSync(path.dirname(store));
  const ports = [heldPort(), heldPort()];
  const names = ['n1', LONG];
  const states = names.map((_, k) => path.join(base, `node${k + 1}`));
  const configs = names.map((name, k) => {
    const file = path.join(base, `node${k + 1}.toml`);
    writeFileSync(file, `[store]\npath = "${store}"\n\n[node]\nname = "${name}"\n`);
    return file;
  });
  const args = (k: number) => ['serve', '--dev', '--listen', `127.0.0.1:${ports[k]}`, '--state-dir', states[k]!, '--config', configs[k]!, '--web-root', webRoot(), '--webtransport', 'off'];
  await serve(ports[0]!, args(0));
  const token = (JSON.parse(salsaCli(['node', 'token', '--json'], states[0]!).stdout) as { token: string }).token;
  await serve(ports[1]!, [...args(1), '--join', token]);
  return `https://127.0.0.1:${ports[0]}`;
}

/** What overflows on the page now, at each of the widths. */
async function overflows(page: Page): Promise<string[]> {
  const found: string[] = [];
  for (const width of [1280, 1024, 768]) {
    await page.setViewportSize({ width, height: 800 });
    await page.evaluate(laidOut);
    const m = await page.evaluate(measure);
    if (m.found.some((f) => counts(f, width))) found.push(`at ${width}: ${described(m).join('; ')}`);
  }
  return found;
}

test('the Nodes page drains and undrains a node, asks before the last one, and keeps the focus @app', async ({ browser }) => {
  const url = await twoNodes();
  const context = await browser.newContext({ ignoreHTTPSErrors: true, viewport: { width: 1280, height: 800 } });
  const page = await context.newPage();
  await page.goto(`${url}/app/admin/nodes`);
  await expect(page.getByTestId('app-nodes-count')).toHaveText('2 nodes');
  await expect(page.getByTestId('app-nodes-state-n1')).toHaveText('Serving');
  await expect(page.getByTestId(`app-nodes-state-${LONG}`)).toHaveText('Serving');
  expect(await overflows(page)).toEqual([]);
  await page.setViewportSize({ width: 1280, height: 800 });

  // Node 2 drained by the keyboard: Undrain takes the focus, and it holds nothing.
  await page.getByTestId(`app-nodes-drain-${LONG}`).focus();
  await page.keyboard.press('Enter');
  await expect(page.getByTestId(`app-nodes-undrain-${LONG}`)).toBeFocused();
  await expect(page.getByTestId('app-nodes-status')).toHaveText(`Draining ${LONG}: it takes nothing new, and what it holds goes on.`);
  await expect(page.getByTestId(`app-nodes-state-${LONG}`)).toHaveText('Drained: it can be stopped', { timeout: 15_000 });
  expect(await overflows(page)).toEqual([]);
  await page.setViewportSize({ width: 1280, height: 800 });

  // Node 1 is the last serving: Drain asks first, Cancel focused; Escape gives the focus back.
  await page.getByTestId('app-nodes-drain-n1').click();
  const dialog = page.getByTestId('app-nodes-last-dialog');
  await expect(dialog).toBeVisible();
  await expect(page.getByTestId('app-nodes-last-cancel')).toBeFocused();
  await page.keyboard.press('Escape');
  await expect(dialog).toBeHidden();
  await expect(page.getByTestId('app-nodes-drain-n1')).toBeFocused();
  await expect(page.getByTestId('app-nodes-state-n1')).toHaveText('Serving');

  // A refusal (the server failed): said, the focus left on the button.
  await page.route('**/api/v1/admin/nodes/n1/drain', (route) =>
    route.fulfill({ status: 500, contentType: 'application/json', body: JSON.stringify({ error: { code: 'internal', message: 'The store is away.' } }) }),
  );
  await page.getByTestId(`app-nodes-undrain-${LONG}`).click();
  await expect(page.getByTestId(`app-nodes-drain-${LONG}`)).toBeFocused();
  await page.getByTestId('app-nodes-drain-n1').focus();
  await page.keyboard.press('Enter');
  await expect(page.getByTestId('app-nodes-status')).toHaveText('The server failed. Try again.');
  await expect(page.getByTestId('app-nodes-drain-n1')).toBeFocused();
  await expect(page.getByTestId(`app-nodes-state-${LONG}`)).toHaveText('Serving');

  // A refusal for a node gone (the server's 404, routed: the next read still lists n1): said, and
  // the focus on its button, which the list still shows.
  await page.unroute('**/api/v1/admin/nodes/n1/drain');
  await page.route('**/api/v1/admin/nodes/n1/drain', (route) =>
    route.fulfill({ status: 404, contentType: 'application/json', body: JSON.stringify({ error: { code: 'not_found', message: 'no node n1' } }) }),
  );
  await page.getByTestId('app-nodes-drain-n1').focus();
  await page.keyboard.press('Enter');
  await expect(page.getByTestId('app-nodes-status')).toHaveText('There is no node n1 any more.');
  await expect(page.getByTestId('app-nodes-drain-n1')).toBeFocused();

  // Node 2 removed (`salsa node remove --force`) while its Drain has the focus: the next read
  // takes its row away, and the focus goes to the table.
  await page.getByTestId(`app-nodes-drain-${LONG}`).focus();
  const removed = salsaCli(['node', 'remove', LONG, '--force'], path.join(base, 'node1'));
  expect(removed.status, removed.stderr).toBe(0);
  await expect(page.getByTestId('app-nodes-count')).toHaveText('1 node', { timeout: 15_000 });
  await expect(page.getByTestId('app-nodes-table-region')).toBeFocused();

  // n1, the last node serving, drained through its dialog: the status says what the dialog said,
  // that it goes on opening new sessions itself, never that it takes nothing new.
  await page.unroute('**/api/v1/admin/nodes/n1/drain');
  await page.getByTestId('app-nodes-drain-n1').focus();
  await page.keyboard.press('Enter');
  await expect(page.getByTestId('app-nodes-last-cancel')).toBeFocused();
  await page.getByTestId('app-nodes-last-confirm').click();
  await expect(page.getByTestId('app-nodes-status')).toHaveText('No other node serves: n1 goes on opening new sessions itself until one does.');
  await expect(page.getByTestId('app-nodes-undrain-n1')).toBeFocused();
  await context.close();
});

test('no axe violation on the Nodes page, a node drained, in either theme @app', async ({ browser }) => {
  const url = await twoNodes();
  salsaCli(['node', 'drain', LONG], path.join(base, 'node1'));
  const found: string[] = [];
  for (const theme of ['light', 'dark'] as Theme[]) {
    // axe's script goes in through the page's CSP, as app-a11y.spec.ts's does.
    const context = await browser.newContext({ ignoreHTTPSErrors: true, bypassCSP: true });
    const page = await context.newPage();
    await withTheme(page, theme);
    await page.goto(`${url}/app/admin/nodes`);
    await expect(page.getByTestId(`app-nodes-undrain-${LONG}`)).toBeVisible();
    await expect(page.locator('html')).toHaveAttribute('data-theme', theme);
    for (const v of await axeViolations(page)) found.push(`${theme}: ${v}`);
    await page.getByTestId('app-nodes-drain-n1').click();
    await expect(page.getByTestId('app-nodes-last-cancel')).toBeFocused();
    for (const v of await axeViolations(page)) found.push(`${theme}, the last node's dialog: ${v}`);
    await context.close();
  }
  expect(found).toEqual([]);
});

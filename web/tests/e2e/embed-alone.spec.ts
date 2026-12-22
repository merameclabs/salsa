// @salsa/elements' main entry is one self-contained file:
// a host that serves salsa-elements.js alone, with no
// salsa-lists.js beside it, has all seven elements. The page is this test's own, at /alone/ on the
// plain example host's origin (which `[embed]` lists, and whose backend feeds it, as the dev
// principal): its HTML and script are below, and /alone/salsa-elements.js is the package's dist file;
// nothing else is under /alone/, and a request for salsa-lists.js anywhere fails the test.
//
// The same page on `just dev-embed`'s origin of its own: write PAGE_HTML to DIR/index.html, PAGE_JS
// to DIR/page.js, copy web/packages/elements/dist/salsa-elements.js into DIR, and run
// `tools/harness/embed-page DIR`.

import { readFileSync } from 'node:fs';
import path from 'node:path';
import { type Page, expect, test } from '@playwright/test';

import { type Desktop, desktopFor, env } from './desktop-helpers.ts';
import { type Vendor, chooseProvider, providerName, removeProvider, setUpProvider, startVendor } from './app-runs-helpers.ts';

const ELEMENTS_JS = path.join(import.meta.dirname, '..', '..', 'packages', 'elements', 'dist', 'salsa-elements.js');

const PAGE_HTML = `<!doctype html>
<html lang="en">
  <head>
    <meta charset="utf-8">
    <title>salsa-elements.js alone</title>
    <script type="importmap">{"imports": {"@salsa/client": "/vendor/client/salsa-client.js", "@salsa/elements": "./salsa-elements.js"}}</script>
    <script type="module" src="./page.js"></script>
  </head>
  <body>
    <main>
      <salsa-targets data-testid="alone-targets"></salsa-targets>
      <salsa-terminal data-testid="alone-terminal" assets="/vendor/client/" hidden></salsa-terminal>
      <salsa-recordings data-testid="alone-recordings"></salsa-recordings>
      <salsa-confirmations data-testid="alone-confirmations" interval="2"></salsa-confirmations>
      <salsa-agent data-testid="alone-agent"></salsa-agent>
    </main>
  </body>
</html>
`;

// The plain example's elements.js, cut to what this page shows: each element fed by the backend.
const PAGE_JS = `import '@salsa/elements';

const byId = (id) => document.querySelector('[data-testid="' + id + '"]');

async function backend(path, body, signal) {
  const init = body === undefined ? { signal } : { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body), signal };
  const response = await fetch(path, init);
  const answer = await response.json().catch(() => null);
  if (!response.ok) {
    const error = answer?.error ?? {};
    throw Object.assign(new Error(error.message ?? path + ' answered ' + response.status), { code: error.code ?? 'http_' + response.status, retryable: response.status >= 500 });
  }
  return answer;
}

const terminal = byId('alone-terminal');
terminal.tickets = (request, signal) => backend('/tickets', request, signal);
const targets = byId('alone-targets');
targets.source = (_, signal) => backend('/api/targets', undefined, signal).then(({ items }) => ({ items, next_cursor: null }));
targets.addEventListener('salsa-open', ({ detail: { target } }) => {
  if (target.kind !== 'ssh') return;
  terminal.hidden = false;
  terminal.target = target.name;
  terminal.connect();
});
const recordings = byId('alone-recordings');
recordings.source = (_, signal) => backend('/api/recordings', undefined, signal).then(({ items }) => ({ items, next_cursor: null }));
const confirmations = byId('alone-confirmations');
confirmations.source = (signal) => backend('/api/confirmations', undefined, signal);
confirmations.decide = (c, decision) => backend('/api/runs/' + encodeURIComponent(c.run) + '/confirmations/' + encodeURIComponent(c.id), { decision });
const run = (id) => '/api/runs/' + encodeURIComponent(id);
const agent = byId('alone-agent');
agent.source = {
  providers: (signal) => backend('/api/providers', undefined, signal),
  start: (request) => backend('/api/runs', request),
  events: (id, after, signal) => backend(run(id) + '/events' + (after === null ? '' : '?after=' + after), undefined, signal),
  stop: (id) => backend(run(id) + '/stop', {}),
  decide: (id, approval, decision) => backend(run(id) + '/confirmations/' + encodeURIComponent(approval), { decision }),
};
agent.addEventListener('salsa-run', () => confirmations.refresh());
`;

/** Serves this test's page at /alone/ on `host`'s origin: its HTML, its script and the package's
 * salsa-elements.js, and nothing else there. Returns the requests for any salsa-lists.js. */
async function servePage(page: Page, host: string): Promise<string[]> {
  const origin = new URL(host).origin;
  const files: Record<string, { type: string; body: string }> = {
    '/alone/': { type: 'text/html; charset=utf-8', body: PAGE_HTML },
    '/alone/page.js': { type: 'text/javascript', body: PAGE_JS },
    '/alone/salsa-elements.js': { type: 'text/javascript', body: readFileSync(ELEMENTS_JS, 'utf8') },
  };
  await page.route(
    (url) => url.origin === origin && url.pathname.startsWith('/alone/'),
    (route) => {
      const file = files[new URL(route.request().url()).pathname];
      return file === undefined ? route.fulfill({ status: 404, body: 'not here' }) : route.fulfill({ status: 200, contentType: file.type, body: file.body });
    },
  );
  const lists: string[] = [];
  page.on('request', (r) => {
    if (new URL(r.url()).pathname.endsWith('/salsa-lists.js')) lists.push(r.url());
  });
  return lists;
}

let desktops: Desktop[] = [];
let vendors: Vendor[] = [];
let providers: string[] = [];
test.afterEach(async ({ page }) => {
  await Promise.all(desktops.map((d) => d.done()));
  for (const v of vendors) v.stop();
  for (const p of providers) await removeProvider(page, p);
  desktops = [];
  vendors = [];
  providers = [];
});

test.use({ viewport: { width: 1280, height: 1400 } });

test('a page that serves salsa-elements.js alone has the three lists and the agent, and loads no other file of the package @embed', async ({ page }) => {
  test.setTimeout(150_000);
  const errors: string[] = [];
  page.on('pageerror', (e) => errors.push(e.message));
  const vendor = await startVendor();
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);
  await setUpProvider(page, name, vendor);
  // A prod desktop: the agent's act on it is held, and the inbox lists it.
  const desk = await desktopFor(env('SALSA_E2E_STATE'), [], ['--tag', 'prod']);
  desktops.push(desk);
  const lists = await servePage(page, env('SALSA_EMBED_HOST_URL'));

  await page.goto(`${new URL(env('SALSA_EMBED_HOST_URL')).origin}/alone/`);
  // The one file defines all seven tags.
  for (const tag of ['salsa-terminal', 'salsa-desktop', 'salsa-player', 'salsa-targets', 'salsa-recordings', 'salsa-confirmations', 'salsa-agent']) {
    await expect.poll(() => page.evaluate((t) => customElements.get(t) !== undefined, tag), { message: `<${tag}> is defined` }).toBe(true);
  }

  // The targets, from the backend; one opens in the page's terminal.
  const targets = page.getByTestId('alone-targets');
  await expect(targets.getByTestId('salsa-target-dev-ssh')).toContainText('SSH');
  await expect(targets.getByTestId(`salsa-target-${desk.target}`)).toContainText('VNC');
  await targets.getByTestId('salsa-target-dev-ssh').click();
  const terminal = page.getByTestId('alone-terminal');
  await expect.poll(() => terminal.evaluate((e) => (e as any).status.status), { timeout: 15_000 }).toBe('open');
  const session = (await terminal.evaluate((e) => (e as any).status.session)) as string;

  // The recordings list that session's, live.
  const recordings = page.getByTestId('alone-recordings');
  const recording = recordings.getByRole('row').filter({ has: page.getByTestId(`salsa-recording-${session}`) });
  await expect(async () => {
    await recordings.evaluate((e) => (e as any).refresh());
    await expect(recording).toContainText('Live', { timeout: 1_000 });
  }).toPass({ timeout: 15_000 });
  await terminal.evaluate((e) => (e as any).close());

  // The agent directs a run on the prod desktop; it waits, the inbox lists what it waits for, and
  // Confirm there lets it go on to its end.
  const agent = page.getByTestId('alone-agent');
  await agent.evaluate((e, t) => ((e as any).target = t), desk.target);
  await chooseProvider(agent, name);
  await agent.getByTestId('salsa-agent-task').fill('Type salsa in the window');
  await agent.getByTestId('salsa-agent-start').click();
  await expect.poll(() => agent.evaluate((e) => (e as any).current?.state ?? null), { timeout: 30_000 }).toBe('waiting');
  const approval = (await agent.evaluate((e) => (e as any).current.waiting)) as string;
  const held = page.getByTestId('alone-confirmations').getByTestId(`salsa-confirmation-${approval}`);
  await expect(held).toContainText(desk.target, { timeout: 15_000 });
  await held.getByTestId('salsa-confirmation-confirm').click();
  await expect(held).toHaveCount(0, { timeout: 10_000 });
  await expect.poll(() => agent.evaluate((e) => (e as any).current?.state ?? null), { timeout: 30_000 }).toBe('done');
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('Done.');

  expect(lists).toEqual([]);
  expect(errors).toEqual([]);
});

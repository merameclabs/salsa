// The app's Recordings and a recording, on the `--dev` server (its
// browser reads every recording) and, for who reads which, the login server. Each test makes its
// own sessions and finds their recordings by id: the `--dev` server's spool is shared, so no test
// asserts a list's length there.

import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import path from 'node:path';

import { type Page, type Request, expect, test } from '@playwright/test';

import { appSignedIn, appUrl, elementStatus, sessionOpen, terminalReady } from './app-helpers.ts';
import { agentRecording, durableThrough, flood, localDay, recordTerminal, recordingState, screenText } from './app-recordings-helpers.ts';
import { type Desktop, desktopFor, env, rdpDesktopFor, rest } from './desktop-helpers.ts';
import { loginUrl, salsaUrl } from './helpers.ts';

let desktop: Desktop | undefined;
test.afterEach(async () => {
  await desktop?.done();
  desktop = undefined;
});

test('a closed terminal session is found in Recordings by its target, kind and date, and plays back to its last screen @app', async ({ page }) => {
  const { id, line } = await recordTerminal(page);
  const today = await localDay(page);
  const yesterday = await localDay(page, -1);

  // Recordings from the banner: the row, Complete, links to it.
  await page.getByTestId('app-nav-recordings').click();
  await expect(page).toHaveURL(appUrl('recordings'));
  await expect(page.getByTestId('app-nav-recordings')).toHaveAttribute('aria-current', 'page');
  await expect(page.getByTestId('app-recordings-scope')).toHaveText('Every recording in Salsa.');
  const row = page.locator('tr', { has: page.getByTestId(`salsa-recording-${id}`) });
  await expect(row).toContainText('Complete');
  await expect(row).toContainText('dev-ssh');
  await expect(row).toContainText('Terminal');

  // Who or target, Kind and Find show; one target by its name and the days are under More filters,
  // and with no filter there is nothing to clear.
  await expect(page.getByTestId('app-recordings-q')).toBeVisible();
  await expect(page.getByTestId('app-recordings-target')).toBeHidden();
  await expect(page.getByTestId('app-recordings-from')).toBeHidden();
  await expect(page.getByTestId('app-recordings-clear')).toHaveCount(0);
  await page.getByTestId('app-recordings-more').click();
  // Filtered by dev-ssh, Terminal and today: listed, and the URL holds the filter.
  await page.getByTestId('app-recordings-target').fill('dev-ssh');
  await page.getByTestId('app-recordings-kind').selectOption('terminal');
  await page.getByTestId('app-recordings-from').fill(today);
  await page.getByTestId('app-recordings-to').fill(today);
  await page.getByTestId('app-recordings-find').click();
  await expect(page).toHaveURL(appUrl(`recordings?target=dev-ssh&kind=terminal&from=${today}&to=${today}`));
  await expect(page.getByTestId(`salsa-recording-${id}`)).toBeVisible();
  // The list narrowed by them, More filters stays open, and Clear is there.
  await expect(page.getByTestId('app-recordings-target')).toHaveValue('dev-ssh');
  await expect(page.getByTestId('app-recordings-clear')).toBeVisible();
  // By yesterday: not.
  await page.getByTestId('app-recordings-from').fill(yesterday);
  await page.getByTestId('app-recordings-to').fill(yesterday);
  await page.getByTestId('app-recordings-find').click();
  await expect(page).toHaveURL(appUrl(`recordings?target=dev-ssh&kind=terminal&from=${yesterday}&to=${yesterday}`));
  await expect(page.getByTestId('salsa-recordings-count')).toHaveText(/recordings? shown/);
  await expect(page.getByTestId(`salsa-recording-${id}`)).toHaveCount(0);
  // From after To: the To field says so, the list isn't asked (the server would refuse it), and
  // there is no Retry to repeat it.
  let listed = 0;
  page.on('request', (r) => {
    if (new URL(r.url()).pathname === '/api/v1/recordings') listed += 1;
  });
  await page.getByTestId('app-recordings-from').fill(today);
  await page.getByTestId('app-recordings-to').fill(yesterday);
  await page.getByTestId('app-recordings-find').click();
  await expect(page).toHaveURL(appUrl(`recordings?target=dev-ssh&kind=terminal&from=${today}&to=${yesterday}`));
  await expect(page.getByTestId('app-recordings-to-error')).toHaveText('To can’t be before From.');
  await expect(page.getByTestId('app-recordings-to')).toHaveAttribute('aria-invalid', 'true');
  await expect(page.getByTestId('app-recordings-to')).toHaveAccessibleDescription('To can’t be before From.');
  await expect(page.getByTestId('app-error')).toHaveCount(0);
  await expect(page.getByTestId('salsa-recordings-table')).toHaveCount(0);
  expect(listed).toBe(0);

  // Its page: verified; Play to Ended, at 16×, and the last screen holds the marker.
  await page.goto(appUrl(`recordings/${id}`));
  await expect(page.getByTestId('app-recording')).toBeVisible();
  await expect(page.getByTestId('app-recording-verification')).toHaveAttribute('data-ok', 'true');
  await expect(page.getByTestId('app-recording-verification')).toHaveText(/^Verified: unchanged since it was recorded \(\d+ segments?, /);
  await expect(page.getByTestId('app-player-state')).toHaveText('Ready', { timeout: 15_000 });
  await page.getByTestId('app-player-speed').selectOption('16');
  await page.getByTestId('app-player-toggle').click();
  await expect(page.getByTestId('app-player-state')).toHaveText('Ended', { timeout: 30_000 });
  await expect.poll(() => screenText(page)).toContain(line);
  // A seek to 0 empties the screen, and back to the end shows it again.
  const seek = page.getByTestId('app-player-seek');
  await seek.focus();
  await page.keyboard.press('Home');
  await expect(page.getByTestId('app-player-time')).toHaveText(/^0:00 \/ \d+:\d\d$/);
  await expect(page.getByTestId('app-player-state')).toHaveText('Paused');
  await expect.poll(async () => (await screenText(page)).trim()).toBe('');
  await page.keyboard.press('End');
  await expect.poll(() => screenText(page)).toContain(line);

  // Full screen: the screen with its bar, and back.
  const full = page.getByTestId('app-player-fullscreen');
  const fullNow = () => page.evaluate(() => document.fullscreenElement?.contains(document.querySelector('[data-testid="app-player-controls"]')) ?? false);
  await expect(full).toHaveAccessibleName('Full screen');
  await full.click();
  await expect(full).toHaveAccessibleName('Leave full screen');
  expect(await fullNow()).toBe(true);
  await expect(page.getByTestId('app-player-toggle')).toBeVisible();
  await full.click();
  await expect(full).toHaveAccessibleName('Full screen');
  expect(await fullNow()).toBe(false);

  // Download saves ID.cast, asciicast v2.
  const saved = page.waitForEvent('download');
  await page.getByTestId('app-player-download').click();
  const download = await saved;
  expect(download.suggestedFilename()).toBe(`${id}.cast`);
  const text = readFileSync(await download.path(), 'utf8');
  expect((JSON.parse(text.split('\n')[0]!) as { version: number }).version).toBe(2);
  // A Download the server refuses says what it answered, not that the network failed.
  await page.route(`**/api/v1/recordings/${id}/cast`, (route) =>
    route.fulfill({
      status: 403,
      contentType: 'application/problem+json',
      body: JSON.stringify({ type: 'about:blank', title: 'Forbidden', status: 403, code: 'forbidden' }),
    }),
  );
  await page.getByTestId('app-player-download').click();
  await expect(page.getByTestId('app-player-error')).toHaveText('The server refused the request.');
});

test('a search or a target longer than the server takes is refused at its field, with the reason, and Find asks nothing @app', async ({ page }) => {
  await page.goto(appUrl('recordings?kind=terminal'));
  await expect(page.getByTestId('salsa-recordings-count')).toHaveText(/recordings? shown/);
  let listed = 0;
  page.on('request', (r) => {
    if (new URL(r.url()).pathname === '/api/v1/recordings') listed += 1;
  });
  const reason = 'Too long to search: at most 128 bytes (fewer characters in some scripts). Shorten it.';
  const q = page.getByTestId('app-recordings-q');
  const target = page.getByTestId('app-recordings-target');
  await page.getByTestId('app-recordings-more').click();
  // 129 bytes in the search, 43 characters of three bytes each as the target: each said at its
  // field as it is typed, and Find leaves the URL and asks nothing, the focus on the first too long.
  await q.fill('a'.repeat(129));
  await expect(page.getByTestId('app-recordings-q-error')).toHaveText(reason);
  await expect(q).toHaveAttribute('aria-invalid', 'true');
  await target.fill('漢'.repeat(43));
  await expect(page.getByTestId('app-recordings-target-error')).toHaveText(reason);
  await expect(target).toHaveAccessibleDescription(reason);
  await page.getByTestId('app-recordings-find').click();
  await expect(q).toBeFocused();
  await expect(page).toHaveURL(appUrl('recordings?kind=terminal'));
  await q.fill('a'.repeat(128));
  await expect(page.getByTestId('app-recordings-q-error')).toHaveCount(0);
  // (The target folded away: Find opens More filters for it.)
  await page.getByTestId('app-recordings-more').click();
  await expect(target).toBeHidden();
  await page.getByTestId('app-recordings-find').click();
  await expect(target).toBeFocused();
  await expect(page.getByTestId('app-recordings-target-error')).toHaveText(reason);
  await expect(page).toHaveURL(appUrl('recordings?kind=terminal'));
  expect(listed).toBe(0);
  // Within it: asked, and answered.
  await target.fill('漢'.repeat(42));
  await expect(page.getByTestId('app-recordings-target-error')).toHaveCount(0);
  await page.getByTestId('app-recordings-find').click();
  await expect(page).toHaveURL(appUrl(`recordings?q=${'a'.repeat(128)}&target=${encodeURIComponent('漢'.repeat(42))}&kind=terminal`));
  await expect(page.getByTestId('salsa-recordings-count')).toHaveText(/recordings? shown/);
  await expect(page.getByTestId('app-error')).toHaveCount(0);
  expect(listed).toBe(1);
});

test("an agent's desktop recording plays back, and its calls beside it seek to each call @app", async ({ page }) => {
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  // The dev agent opens the desktop, observes, acts and closes it.
  const opened = await rest(page, 'POST', '/sessions', { target: desktop.target, open_key: `rec57-${Date.now()}` });
  expect(opened.status).toBe(201);
  const handle = opened.body.handle as string;
  // The recording is the session's: its `session.opened` entry names the handle.
  const id = agentRecording(handle);
  expect((await rest(page, 'POST', `/sessions/${handle}/observe`, {})).status).toBe(200);
  const acted = await rest(page, 'POST', `/sessions/${handle}/act`, {
    space: 'screen',
    actions: [
      { type: 'click', x: 200, y: 100 },
      { type: 'type', text: 'echo by-the-agent\n' },
    ],
  });
  expect(acted.status).toBe(200);
  await page.waitForTimeout(1000);
  expect((await rest(page, 'DELETE', `/sessions/${handle}`)).status).toBe(204);
  await recordingState(page, id, 'complete');

  // Its page lists the four calls, each after its time.
  await page.goto(appUrl(`recordings/${id}`));
  await expect(page.getByTestId('app-player-state')).toHaveText('Ready', { timeout: 15_000 });
  const calls = page.getByTestId('app-recording-call');
  await expect(calls).toHaveCount(4);
  await expect(page.getByTestId('app-recording-calls')).toHaveAttribute('aria-label', 'Actions and marks');
  // With no run's steps beside them, they are open.
  await expect(page.getByTestId('app-recording-calls-summary')).toHaveText('Actions and marks (4)');
  await expect(calls.first()).toBeVisible();
  const texts = await calls.allTextContents();
  // The dev agent calls REST, whose replies were 201 for the open and 204 for the close (an MCP
  // host's calls are each 200).
  expect(texts.map((t) => t.replace(/^\d+:\d\d · /, ''))).toEqual([
    'Opened the session #1 session_open · 201',
    'Looked at the screen #2 observe · 200',
    'Used the mouse or keyboard #3 act · 200',
    'Closed the session #4 session_close · 204',
  ]);
  // The focus on #3 act's button, and Enter: Paused at that call's time, the row current.
  const act = calls.nth(2);
  const at = Number(await act.getAttribute('data-t-ms'));
  await act.getByRole('button').focus();
  await page.keyboard.press('Enter');
  await expect(page.getByTestId('app-player-state')).toHaveText('Paused', { timeout: 15_000 });
  await expect(act).toHaveAttribute('aria-current', 'true');
  const position = await page.getByTestId('app-player-element').evaluate((e) => (e as unknown as { position: number }).position);
  expect(Math.round(position)).toBe(at);
  // Play to Ended: the desktop draws more frames.
  const presented = await page.getByTestId('app-player-element').evaluate((e) => (e as unknown as { presented: number }).presented);
  await page.getByTestId('app-player-toggle').click();
  await expect(page.getByTestId('app-player-state')).toHaveText('Ended', { timeout: 30_000 });
  await expect
    .poll(() => page.getByTestId('app-player-element').evaluate((e) => (e as unknown as { presented: number }).presented))
    .toBeGreaterThan(presented);
});

/** The dev agent opens `target`, clicks at (200, 100) and types, and closes it: the recording's id,
 * once it is complete. */
async function recordDesktop(page: Page, target: string): Promise<string> {
  const opened = await rest(page, 'POST', '/sessions', { target, open_key: `rec-fit-${target}-${Date.now()}` });
  expect(opened.status).toBe(201);
  const handle = opened.body.handle as string;
  const id = agentRecording(handle);
  expect((await rest(page, 'POST', `/sessions/${handle}/observe`, {})).status).toBe(200);
  const acted = await rest(page, 'POST', `/sessions/${handle}/act`, {
    space: 'screen',
    actions: [
      { type: 'click', x: 200, y: 100 },
      { type: 'type', text: 'echo fitted\n' },
    ],
  });
  expect(acted.status).toBe(200);
  expect((await rest(page, 'DELETE', `/sessions/${handle}`)).status).toBe(204);
  await recordingState(page, id, 'complete');
  return id;
}

/** The player's desktop: its box, its shown canvas, the recorded surface's size, whether the box
 * scrolls, and the recorded pointer's left edge from the shown canvas's (which stands in the
 * box's middle when it is smaller) and its scale (its CSS width over its own, in desktop pixels). */
interface PlayerShown {
  box: { left: number; top: number; width: number; height: number };
  canvas: { left: number; top: number; width: number; height: number };
  surface: [number, number] | null;
  scrolls: boolean;
  pointerLeft: number | null;
  pointerScale: number | null;
}

function playerShown(page: Page): Promise<PlayerShown> {
  return page.getByTestId('app-player-element').evaluate((e) => {
    const root = e.shadowRoot!;
    const canvas = [...root.querySelectorAll<HTMLElement>('canvas[part="screen"]')].find((c) => !c.hidden)!;
    const box = canvas.parentElement!;
    const pointer = root.querySelector<HTMLCanvasElement>('canvas[part="pointer"]');
    const rect = (el: Element) => {
      const r = el.getBoundingClientRect();
      return { left: r.left, top: r.top, width: r.width, height: r.height };
    };
    const player = (e as unknown as { player: { records: { stats(): { surface: [number, number] | null } } } }).player;
    return {
      box: { ...rect(box), width: box.clientWidth, height: box.clientHeight },
      canvas: rect(canvas),
      surface: player.records.stats().surface,
      scrolls: box.scrollWidth > box.clientWidth || box.scrollHeight > box.clientHeight,
      pointerLeft: pointer === null || pointer.hidden ? null : parseFloat(pointer.style.left) - canvas.offsetLeft,
      pointerScale: pointer === null || pointer.hidden || pointer.width === 0 ? null : parseFloat(pointer.style.width) / pointer.width,
    };
  });
}

/** Waits until the player shows the desktop at `zoom`: fitted (whole in its box, one side filling
 * it, its aspect kept, never larger than the desktop, nothing to scroll), or at 100% (one CSS
 * pixel a desktop pixel, scrolling in the box); and the recorded pointer drawn over it at its scale
 * (redrawn as the canvas resizes, before the next paint). */
async function playerAt(page: Page, zoom: 'fit' | '100%'): Promise<PlayerShown> {
  await expect
    .poll(
      async () => {
        const s = await playerShown(page);
        if (s.surface === null) return JSON.stringify(s);
        const [w, h] = s.surface;
        if (s.pointerScale === null || Math.abs(s.pointerScale - s.canvas.width / w) > 0.01) return JSON.stringify(s);
        if (zoom === '100%') {
          const actual = Math.abs(s.canvas.width - w) < 0.5 && Math.abs(s.canvas.height - h) < 0.5;
          return actual && s.scrolls ? zoom : JSON.stringify(s);
        }
        const inside = s.canvas.width <= s.box.width + 0.5 && s.canvas.height <= s.box.height + 0.5;
        const fills = Math.abs(s.canvas.width - s.box.width) < 1 || Math.abs(s.canvas.height - s.box.height) < 1 || s.canvas.width === w;
        const aspect = Math.abs(s.canvas.width / s.canvas.height - w / h) < 0.01;
        return inside && fills && aspect && s.canvas.width <= w && !s.scrolls ? zoom : JSON.stringify(s);
      },
      { timeout: 5000 },
    )
    .toBe(zoom);
  return playerShown(page);
}

test('a desktop recording, VNC or RDP, plays fitted to its player, and at Actual size one pixel a pixel, scrolling @app', async ({ page }) => {
  const state = env('SALSA_E2E_STATE');
  const [vnc, rdp] = await Promise.all([desktopFor(state), rdpDesktopFor(state)]);
  try {
    for (const target of [vnc.target, rdp.target]) {
      const id = await recordDesktop(page, target);
      await page.setViewportSize({ width: 1280, height: 800 });
      await page.goto(appUrl(`recordings/${id}`));
      await expect(page.getByTestId('app-player-state')).toHaveText('Ready', { timeout: 15_000 });
      await expect(page.getByTestId('app-player-zoom')).toHaveValue('fit');
      await page.getByTestId('app-player-speed').selectOption('16');
      await page.getByTestId('app-player-toggle').click();
      await expect(page.getByTestId('app-player-state')).toHaveText('Ended', { timeout: 30_000 });

      // At 1280 × 800: the desktop whole in the player, larger than its box and so scaled down, and
      // the player's controls on the screen with the page unscrolled.
      const fit = await playerAt(page, 'fit');
      const [w] = fit.surface!;
      expect(fit.canvas.width, target).toBeLessThan(w);
      // It stands in the middle of its box, as a live desktop does in its pane.
      expect(Math.abs(fit.canvas.left - fit.box.left - (fit.box.width - fit.canvas.width) / 2), target).toBeLessThanOrEqual(1);
      expect(await page.evaluate(() => window.scrollY)).toBe(0);
      const bar = (await page.getByTestId('app-player-controls').boundingBox())!;
      expect(bar.y + bar.height).toBeLessThanOrEqual(800);

      // Actual size: 1:1, scrolling in the box; the recorded pointer at the same desktop pixel.
      await page.getByTestId('app-player-zoom').selectOption('100%');
      const actual = await playerAt(page, '100%');
      expect(Math.abs(fit.pointerLeft! - (actual.pointerLeft! * fit.canvas.width) / w)).toBeLessThan(1);
      // The page itself never scrolls sideways.
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= document.documentElement.clientWidth)).toBe(true);

      // At 768 wide: still 100%, then fitted again, the page not scrolling sideways.
      await page.setViewportSize({ width: 768, height: 800 });
      await playerAt(page, '100%');
      await page.getByTestId('app-player-zoom').selectOption('fit');
      const narrow = await playerAt(page, 'fit');
      expect(narrow.canvas.width).toBeLessThan(w);
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= document.documentElement.clientWidth)).toBe(true);
    }
  } finally {
    await Promise.all([vnc.done(), rdp.done()]);
  }

  // A terminal's recording is drawn as it is: it has no Zoom.
  const { id } = await recordTerminal(page);
  await page.goto(appUrl(`recordings/${id}`));
  await expect(page.getByTestId('app-player-state')).toHaveText('Ready', { timeout: 15_000 });
  await expect(page.getByTestId('app-player-zoom')).toHaveCount(0);
});

test('a tampered recording shows that it fails verification, and plays nothing @app', async ({ page }) => {
  const { id } = await recordTerminal(page);
  // A byte of segment 0's seal: past the header (its JSON's length is at bytes 10–13), the
  // segment's 4-byte length and its 61 bytes of fields.
  // On a cluster (SALSA_E2E_NODES: cluster.e2e) the spool is the one of the node that held the session.
  const spools = [env('SALSA_E2E_STATE'), ...(process.env['SALSA_E2E_NODE_DIRS'] ?? '').split(',').filter(Boolean)];
  const file = spools.map((dir) => path.join(dir, 'spool', `${id}.rec`)).find((f) => existsSync(f)) ?? path.join(spools[0]!, 'spool', `${id}.rec`);
  const original = readFileSync(file);
  const bytes = Buffer.from(original);
  const first = 14 + bytes.readUInt32BE(10);
  bytes[first + 4 + 61 + 2]! ^= 0x01;
  writeFileSync(file, bytes);
  try {
    await page.goto(appUrl(`recordings/${id}`));
    const verification = page.getByTestId('app-recording-verification');
    await expect(verification).toHaveAttribute('data-ok', 'false');
    await expect(verification).toHaveAttribute('role', 'alert');
    await expect(verification).toHaveText(/^This recording failed its integrity check \(segment 0: .*\) and can’t be played\. Tell an admin\.$/);
    await expect(page.getByTestId('app-player')).toHaveCount(0);
  } finally {
    writeFileSync(file, original);
  }
});

test('a recording whose node is away says which node has it, and plays without a click once that node is back @app', async ({ page }) => {
  const { id } = await recordTerminal(page);
  // What a node answers while the node whose spool has the recording is away
  // (one `salsa serve` has no other node: its answer is stood in for until "the node is back").
  let away = true;
  let asked = 0;
  await page.route(`**/api/v1/recordings/${id}`, (route) => {
    if (!away) return route.fallback();
    asked += 1;
    return route.fulfill({
      status: 503,
      contentType: 'application/problem+json',
      body: JSON.stringify({
        type: 'about:blank',
        title: 'Service Unavailable',
        status: 503,
        code: 'target_unavailable',
        detail: `recording ${id} is on node n1, which is away: it plays again once that node is back`,
        retryable: true,
        errors: null,
      }),
    });
  });
  await page.goto(appUrl(`recordings/${id}`));
  const error = page.getByTestId('app-error');
  await expect(error).toContainText('The server that holds this recording (n1) can’t be reached. It plays once that server is back.');
  await expect(page.getByTestId('app-recording-verification')).toHaveCount(0);
  // Asked again on its own, the message kept while it waits.
  await expect.poll(() => asked, { timeout: 15_000 }).toBeGreaterThan(1);
  await expect(error).toContainText('can’t be reached');
  // The node is back: the page plays it, no Retry clicked.
  away = false;
  await expect(page.getByTestId('app-recording-verification')).toHaveAttribute('data-ok', 'true', { timeout: 15_000 });
  await expect(error).toHaveCount(0);
});

test("a removed node's recording says its node was removed, in the list and on its page, and isn't asked for again @app", async ({ page }) => {
  const { id } = await recordTerminal(page);
  // What a node answers once an admin removed the node
  // whose spool had the recording (one `salsa serve` has no other node: its answers are stood in for).
  await page.route(
    (url) => url.pathname === '/api/v1/recordings',
    async (route) => {
      const response = await route.fetch();
      const list = (await response.json()) as { items: { id: string; state: string }[] };
      for (const item of list.items) if (item.id === id) item.state = 'removed';
      await route.fulfill({ response, json: list });
    },
  );
  let asked = 0;
  await page.route(`**/api/v1/recordings/${id}`, (route) => {
    asked += 1;
    return route.fulfill({
      status: 404,
      contentType: 'application/problem+json',
      body: JSON.stringify({
        type: 'about:blank',
        title: 'Not Found',
        status: 404,
        code: 'not_found',
        detail: `recording ${id} was on node node-3-081d, which was removed (salsa node remove): its file went with that node's spool`,
        retryable: false,
        errors: null,
      }),
    });
  });
  await page.goto(appUrl('recordings'));
  await expect(page.locator('tr', { has: page.getByTestId(`salsa-recording-${id}`) }).locator('[part="state"]')).toHaveText('Server removed');
  await page.getByTestId(`salsa-recording-${id}`).click();
  await expect(page).toHaveURL(appUrl(`recordings/${id}`));
  await expect(page.getByTestId('app-recording-removed')).toHaveText(
    'This recording can’t be played: the server that held it (node-3-081d) was removed, and its file with it.',
  );
  await expect(page.getByTestId('app-error')).toHaveCount(0);
  await expect(page.getByTestId('app-recording-verification')).toHaveCount(0);
  // Not asked again, as an away node's is: no retry brings it back.
  await page.waitForTimeout(6000);
  expect(asked).toBe(1);
});

/** On the login server, as the page's user: opens `target`, prints a line and closes the tab. The
 * recording's id, once it is complete. */
async function recordAs(page: Page, target: string): Promise<string> {
  await page.goto(appUrl(`targets/${target}`, loginUrl()));
  await sessionOpen(page);
  const id = (await elementStatus(page)).session!;
  await terminalReady(page);
  await page.keyboard.type(`echo ${target}-was-here`);
  await page.keyboard.press('Enter');
  await page.waitForTimeout(500);
  await page.getByTestId('app-session-menu').click();
  await page.getByTestId('app-session-close').click();
  await expect(page.getByTestId('app-home')).toBeVisible();
  await recordingState(page, id, 'complete', loginUrl());
  return id;
}

test("a person reads only their own recordings, and an admin and an auditor read everyone's @app", async ({ browser }) => {
  test.setTimeout(120_000);
  const alice = await appSignedIn(browser, 'alice@example.test');
  const bob = await appSignedIn(browser, 'bob@example.test');
  const a = await recordAs(alice, 'dev-ssh');
  const b = await recordAs(bob, 'lab-ssh');

  // alice: hers alone, among the rows, every one hers; bob's page doesn't exist for her.
  await alice.getByTestId('app-nav-recordings').click();
  await expect(alice.getByTestId('app-recordings-scope')).toHaveText('Your recordings and your agents’.');
  await expect(alice.getByTestId(`salsa-recording-${a}`)).toBeVisible();
  await expect(alice.getByTestId(`salsa-recording-${b}`)).toHaveCount(0);
  for (const who of await alice.getByTestId('salsa-recordings-who').allTextContents()) expect(who).toBe('alice@example.test');
  await alice.goto(appUrl(`recordings/${b}`, loginUrl()));
  await expect(alice.getByTestId('app-recording-missing')).toHaveText('This recording doesn’t exist, or you can’t see it.');
  await expect(alice.getByTestId('app-player')).toHaveCount(0);

  // quinn (an auditor) and frank (an admin): both, and every recording's scope.
  const quinn = await appSignedIn(browser, 'quinn@example.test', 'recordings');
  const frank = await appSignedIn(browser, 'frank@example.test', 'recordings');
  for (const page of [quinn, frank]) {
    await expect(page.getByTestId('app-recordings-scope')).toHaveText('Every recording in Salsa.');
    await expect(page.getByTestId(`salsa-recording-${a}`)).toBeVisible();
    await expect(page.getByTestId(`salsa-recording-${b}`)).toBeVisible();
  }
  // quinn plays bob's to its end.
  await quinn.getByTestId(`salsa-recording-${b}`).click();
  await expect(quinn.getByTestId('app-recording-verification')).toHaveAttribute('data-ok', 'true');
  await expect(quinn.getByTestId('app-player-state')).toHaveText('Ready', { timeout: 15_000 });
  await quinn.getByTestId('app-player-speed').selectOption('16');
  await quinn.getByTestId('app-player-toggle').click();
  await expect(quinn.getByTestId('app-player-state')).toHaveText('Ended', { timeout: 30_000 });
  await expect.poll(() => screenText(quinn)).toContain('lab-ssh-was-here');
  // An auditor is no admin: no Connections or Users, and the admin's pages refuse her.
  await expect(quinn.getByTestId('app-nav-admin')).toHaveCount(0);
  await expect(quinn.getByTestId('app-nav-users')).toHaveCount(0);
  await quinn.goto(appUrl('admin/targets', loginUrl()));
  await expect(quinn.getByTestId('app-forbidden')).toBeVisible();
  for (const page of [alice, bob, quinn, frank]) await page.context().close();
});

/** The document's operations: method, and path template as a pattern under /api/v1. */
function operations(): { id: string; method: string; path: RegExp }[] {
  const doc = JSON.parse(readFileSync(new URL('../../../api/openapi.json', import.meta.url), 'utf8')) as {
    servers: { url: string }[];
    paths: Record<string, Record<string, { operationId?: string }>>;
  };
  const found: { id: string; method: string; path: RegExp }[] = [];
  for (const [template, item] of Object.entries(doc.paths)) {
    const pattern = template.replace(/[.*+?^$()|[\]\\]/g, '\\$&').replace(/\{[^}/]+\}/g, '[^/]+');
    for (const [method, op] of Object.entries(item)) {
      if (op.operationId !== undefined) found.push({ id: op.operationId, method: method.toUpperCase(), path: new RegExp(`^${doc.servers[0]!.url}${pattern}$`) });
    }
  }
  return found;
}

test('every request the recordings walk makes is an operation of api/openapi.json @app', async ({ page }) => {
  test.setTimeout(180_000);
  const ops = operations();
  const salsa = new URL(salsaUrl()).origin;
  // Show more needs more than a page (50) of recordings: the spool is shared, and topped up with
  // the dev agent's short sessions when it holds fewer.
  const listed = await page.request.get(`${salsaUrl()}/api/v1/recordings?limit=60`, { headers: { 'Sec-Fetch-Site': 'same-origin' } });
  const have = ((await listed.json()) as { items: unknown[] }).items.length;
  for (let k = have; k < 52; k++) {
    const opened = await rest(page, 'POST', '/sessions', { target: 'dev-ssh', open_key: `rec57-walk-${Date.now()}-${k}` });
    expect(opened.status).toBe(201);
    expect((await rest(page, 'DELETE', `/sessions/${opened.body.handle as string}`)).status).toBe(204);
  }
  // A desktop's recording, and a terminal's.
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  const opened = await rest(page, 'POST', '/sessions', { target: desktop.target, open_key: `rec57-walk-desktop-${Date.now()}` });
  expect(opened.status).toBe(201);
  const handle = opened.body.handle as string;
  const desktopId = agentRecording(handle);
  expect((await rest(page, 'POST', `/sessions/${handle}/observe`, {})).status).toBe(200);
  expect((await rest(page, 'DELETE', `/sessions/${handle}`)).status).toBe(204);
  await recordingState(page, desktopId, 'complete');
  const { id } = await recordTerminal(page);

  // From here, every request of the page, and every CSP or Trusted Types violation.
  const seen: { method: string; url: URL }[] = [];
  page.context().on('request', (r: Request) => {
    const url = new URL(r.url());
    if (url.protocol === 'https:' || url.protocol === 'http:' || url.protocol === 'wss:') seen.push({ method: r.method(), url });
  });
  const violations: string[] = [];
  page.on('console', (m) => {
    if (/Content Security Policy|Trusted Type|TrustedScript|Refused to/i.test(m.text())) violations.push(m.text());
  });
  page.on('pageerror', (e) => violations.push(`pageerror: ${e.message}`));

  // Recordings, a filter, Show more.
  await page.goto(appUrl());
  await page.getByTestId('app-nav-recordings').click();
  await page.getByTestId('app-recordings-more').click();
  await page.getByTestId('app-recordings-target').fill('dev-ssh');
  await page.getByTestId('app-recordings-find').click();
  await expect(page).toHaveURL(appUrl('recordings?target=dev-ssh'));
  // Show more adds the next page: the count grows. It is busy until Clear's list has answered (a
  // first page on its way), so that its page is that list's.
  const cleared = page.waitForResponse((r) => /\/recordings(\?|$)/.test(r.url()) && !r.url().includes('target='));
  await page.getByTestId('app-recordings-clear').click();
  await expect(page).toHaveURL(appUrl('recordings'));
  await cleared;
  const count = page.getByTestId('salsa-recordings-count');
  await expect(page.getByTestId('salsa-recordings-more')).not.toHaveAttribute('aria-disabled', 'true');
  await expect(count).toHaveText(/^\d+ recordings shown$/);
  const shown = Number.parseInt((await count.textContent()) ?? '', 10);
  await page.getByTestId('salsa-recordings-more').click();
  await expect.poll(async () => Number.parseInt((await count.textContent()) ?? '', 10), { timeout: 15_000 }).toBeGreaterThan(shown);
  // A terminal's recording: Play, a seek, Download.
  await page.goto(appUrl(`recordings/${id}`));
  await expect(page.getByTestId('app-player-state')).toHaveText('Ready', { timeout: 15_000 });
  await page.getByTestId('app-player-toggle').click();
  await expect(page.getByTestId('app-player-state')).toHaveText('Ended', { timeout: 30_000 });
  await page.getByTestId('app-player-seek').focus();
  await page.keyboard.press('Home');
  await expect(page.getByTestId('app-player-state')).toHaveText('Paused');
  const saved = page.waitForEvent('download');
  await page.getByTestId('app-player-download').click();
  await saved;
  // A desktop's recording.
  await page.goto(appUrl(`recordings/${desktopId}`));
  await expect(page.getByTestId('app-player-state')).toHaveText('Ready', { timeout: 15_000 });
  await page.getByTestId('app-player-toggle').click();
  await expect(page.getByTestId('app-player-state')).toHaveText('Ended', { timeout: 30_000 });
  // A terminal's skipped lines.
  const { id: live, gaps } = await flood(page);
  // The newest gap's lines are in the recording (its tail isn't durable at once), so the dialog
  // reads them rather than an incomplete page.
  const newest = gaps.at(-1)!;
  await durableThrough(page, live, newest.first + newest.count - 1);
  await page.getByTestId('app-session-menu').click();
  await page.getByTestId('app-session-menu-skipped').click();
  await expect(page.getByTestId('app-skipped-state')).toHaveText(/^Showing \d+ of \d+ lines$|^Loading lines…$/);
  await expect(page.getByTestId('app-skipped-lines').or(page.getByTestId('app-skipped-error'))).toBeVisible({ timeout: 30_000 });
  await page.getByTestId('app-skipped-close').click();
  await page.getByTestId('app-session-menu').click();
  await page.getByTestId('app-session-close').click();
  expect(live).toMatch(/^s-/);

  // Salsa's origin alone: an operation of the document, the app's files, or /swp.
  const called = new Set<string>();
  const stray: string[] = [];
  for (const s of seen) {
    const what = `${s.method} ${s.url.href}`;
    if (s.url.origin !== salsa && !(s.url.protocol === 'wss:' && s.url.host === new URL(salsa).host)) {
      stray.push(what);
      continue;
    }
    const op = ops.find((o) => o.method === s.method && o.path.test(s.url.pathname));
    if (op !== undefined) called.add(op.id);
    else if (!(s.method === 'GET' && s.url.pathname.startsWith('/app/')) && s.url.pathname !== '/swp') stray.push(what);
  }
  expect(stray).toEqual([]);
  for (const op of ['recording_list', 'recording_get', 'recording_cast', 'recording_records', 'recording_lines']) expect(called).toContain(op);
  expect(violations).toEqual([]);
});

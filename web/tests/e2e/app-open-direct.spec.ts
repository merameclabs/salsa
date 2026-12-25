// A page that opens straight on a session's own address loads what that session needs, and
// prepares for the next one (the other kind's workers and WebAssembly) only once this one has
// shown its first picture (first-picture.ts). From home, the app prepares for both kinds while
// the page is idle, before any session, as it did. The person's preferences are asked beside
// `me`, not once it has answered (shell.tsx): a session's page waits for both.

import { type Page, expect, test } from '@playwright/test';

import { appUrl, sessionOpen } from './app-helpers.ts';

/** What the page has fetched of the client's files, by name, with whether the session had shown
 * its first picture (`salsa-ready`) when the request began. */
async function watch(page: Page): Promise<{ file: string; ready: boolean }[]> {
  const seen: { file: string; ready: boolean }[] = [];
  await page.addInitScript(() => {
    (window as unknown as { __ready: boolean }).__ready = false;
    document.addEventListener('salsa-ready', () => void ((window as unknown as { __ready: boolean }).__ready = true), true);
  });
  page.on('request', (request) => {
    const file = new URL(request.url()).pathname.split('/').pop() ?? '';
    if (!/\.wasm$|-worker\.js$/.test(file)) return;
    const entry = { file, ready: false };
    seen.push(entry);
    void page.evaluate(() => (window as unknown as { __ready: boolean }).__ready).then((ready) => void (entry.ready = ready), () => {});
  });
  return seen;
}

test('a terminal opened at its own address fetches no desktop code before its first picture, and prepares after it @app', async ({ page }) => {
  const seen = await watch(page);
  await page.goto(appUrl('targets/dev-ssh'));
  await expect(page.getByTestId('app-session-terminal')).toBeVisible();
  await sessionOpen(page);
  await page.waitForFunction(() => (window as unknown as { __ready: boolean }).__ready);
  // Its own: the net worker and the terminal's WebAssembly, before the picture.
  const before = seen.filter((s) => !s.ready).map((s) => s.file);
  expect(before, before.join(', ')).toContain('net-worker.js');
  expect(before, before.join(', ')).toContain('ghostty-vt.wasm');
  for (const file of ['salsa_codecs_bg.wasm', 'display-worker.js', 'codec-worker.js']) {
    expect(before, `${file} before the first picture`).not.toContain(file);
  }
  // Then the page prepares for whatever opens next: a desktop's workers and codecs too.
  await expect.poll(() => seen.map((s) => s.file), { timeout: 10_000 }).toEqual(expect.arrayContaining(['salsa_codecs_bg.wasm', 'display-worker.js']));
});

test('home prepares for both kinds while it is idle, before any session @app', async ({ page }) => {
  const seen = await watch(page);
  await page.goto(appUrl());
  await expect(page.getByTestId('salsa-target-dev-ssh')).toBeVisible();
  await expect.poll(() => seen.map((s) => s.file), { timeout: 10_000 }).toEqual(expect.arrayContaining(['net-worker.js', 'ghostty-vt.wasm', 'salsa_codecs_bg.wasm', 'display-worker.js']));
});

test('the preferences are asked beside me, not once it has answered @app', async ({ page }) => {
  const asked: string[] = [];
  page.on('request', (request) => {
    const path = new URL(request.url()).pathname;
    if (path.startsWith('/api/v1/')) asked.push(`${request.method()} ${path.slice('/api/v1/'.length)}`);
  });
  // `me` is held back: the preferences don't wait for it.
  let answer = () => {};
  const held = new Promise<void>((resolve) => (answer = resolve));
  await page.route(
    (url) => url.pathname === '/api/v1/me',
    async (route) => {
      await held;
      await route.continue();
    },
  );
  await page.goto(appUrl('targets/dev-ssh'));
  await expect.poll(() => asked, { timeout: 10_000 }).toEqual(expect.arrayContaining(['GET me', 'GET me/preferences']));
  await expect(page.getByTestId('app-session-terminal')).toHaveCount(0);
  answer();
  await expect(page.getByTestId('app-session-terminal')).toBeVisible();
  await sessionOpen(page);
  // Asked once: `me`'s answer asks for them no second time.
  expect(asked.filter((a) => a === 'GET me/preferences'), asked.join(', ')).toHaveLength(1);
});

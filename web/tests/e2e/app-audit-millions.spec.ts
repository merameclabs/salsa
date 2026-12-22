// The audit page on a seeded log: on a `--dev` server of the spec's own, its
// log seeded with `salsa-dev seed --audit` before it starts (the suite's shared server is every
// worker's, and its log the other specs'), the filters read from the log's keys and the page pages
// back with Show more as it did: an actor's ten entries in one page and no Show more; an action's
// 130 in pages of 50, newest first, each once, until Show more goes. Two million entries are
// `app.audit-page`'s measure; the plans, `audit_filters_read_their_first_page_from_an_index`.

import { type ChildProcess, execFileSync, spawn } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { createInterface } from 'node:readline';

import { type Page, expect, test } from '@playwright/test';

import { appUrl } from './app-helpers.ts';
import { env } from './desktop-helpers.ts';
import { webRoot } from './web-root.ts';

/** The seeded actor of ten entries (`salsa-dev seed`'s `AUDIT_FEW`). */
const FEW = 'u-5eedf000000000000000000a';

let server: ChildProcess | null = null;
let url = '';
let dir = '';

test.beforeAll(async () => {
  test.setTimeout(90_000);
  dir = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-audit-'));
  const state = path.join(dir, 'state');
  // Seeded before the server starts: the store is made by the seed.
  const seeded = execFileSync(
    env('SALSA_E2E_DEV_BIN'),
    ['seed', '--state-dir', state, '--targets', '0', '--roles', '1', '--people', '0', '--real', '0', '--audit', '260'],
    { stdio: ['ignore', 'pipe', 'inherit'] },
  );
  const audit = (JSON.parse(seeded.toString()) as { audit: { few: string; few_entries: number } }).audit;
  expect(audit).toMatchObject({ few: FEW, few_entries: 10 });
  const child = spawn(env('SALSA_E2E_BIN'), ['serve', '--dev', '--listen', '127.0.0.1:0', '--state-dir', state, '--web-root', webRoot()], {
    stdio: ['ignore', 'pipe', 'inherit'],
    env: { ...process.env, RUST_LOG: process.env['RUST_LOG'] ?? 'error' },
  });
  server = child;
  const lines = createInterface({ input: child.stdout! });
  const first = await new Promise<string>((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error('salsa serve wrote no line within 30 s')), 30_000);
    lines.once('line', (l) => {
      clearTimeout(timer);
      resolve(l);
    });
    child.once('exit', (code) => reject(new Error(`salsa serve exited (${code}) before it listened`)));
  });
  child.removeAllListeners('exit');
  lines.on('line', () => {});
  const line = JSON.parse(first) as { event?: string; url?: string };
  if (line.event !== 'listening' || typeof line.url !== 'string') throw new Error(`unexpected startup line: ${first}`);
  url = line.url;
});

test.afterAll(async () => {
  if (server !== null && server.exitCode === null && server.signalCode === null) {
    const gone = new Promise<void>((resolve) => server!.once('exit', () => resolve()));
    server.kill('SIGTERM');
    await gone;
  }
  server = null;
  if (dir) rmSync(dir, { recursive: true, force: true });
});

/** The listed entries' seqs, in the order shown. */
function seqsOf(page: Page): Promise<number[]> {
  return page
    .locator('[data-testid^="app-audit-"]')
    .evaluateAll((els) => els
      .map((e) => /^app-audit-(\d+)$/.exec((e as HTMLElement).dataset.testid ?? '')?.[1])
      .filter((s): s is string => s !== undefined)
      .map(Number));
}

function actionsOf(page: Page): Promise<(string | undefined)[]> {
  return page.getByTestId('app-audit-action-cell').evaluateAll((cells) => cells.map((c) => (c as HTMLElement).dataset.action));
}

test("a seeded log's filters find an actor's ten at once and page an action's 130 back with Show more @app", async ({ page }) => {
  test.setTimeout(60_000);
  // The actor's ten, spread through the log: one page, nothing more to show.
  await page.goto(appUrl(`audit?actor=${FEW}`, url));
  await expect(page.getByTestId('app-audit-count')).toHaveText('10 entries shown');
  await expect(page.getByTestId('app-audit-more')).toHaveCount(0);
  for (const who of await page.getByTestId('app-audit-who').allTextContents()) expect(who).toBe(FEW);

  // The action's 130 (every other entry): newest first, 50 at a time, each once, then no more.
  await page.goto(appUrl('audit?action=session.opened', url));
  await expect(page.getByTestId('app-audit-count')).toHaveText('50 entries shown');
  const more = page.getByTestId('app-audit-more');
  await more.click();
  await expect(page.getByTestId('app-audit-count')).toHaveText('100 entries shown');
  await more.click();
  await expect(page.getByTestId('app-audit-count')).toHaveText('130 entries shown');
  await expect(more).toHaveCount(0);
  const seqs = await seqsOf(page);
  expect(seqs).toHaveLength(130);
  expect(seqs.every((s, i) => i === 0 || s < seqs[i - 1]!)).toBe(true);
  expect(new Set(await actionsOf(page))).toEqual(new Set(['session.opened']));

  // The two together: the actor's ten are all opens.
  await page.goto(appUrl(`audit?action=session.opened&actor=${FEW}`, url));
  await expect(page.getByTestId('app-audit-count')).toHaveText('10 entries shown');
});

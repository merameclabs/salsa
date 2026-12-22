// The e2e helpers for the app's recordings: a terminal's recording made in the
// app, a flooded terminal's gaps and its recording durable through them, an agent's found by its handle, a recording's state through the
// API, the player's screen, and the page's local days.

import { type Page, expect } from '@playwright/test';

import { appUrl, auditEntries, elementStatus, gatewayLines, gatewayShows, sessionOpen, terminalReady } from './app-helpers.ts';
import { env } from './desktop-helpers.ts';
import { salsaUrl } from './helpers.ts';

/** The page's local day, `YYYY-MM-DD`, `days` from today. */
export function localDay(page: Page, days = 0): Promise<string> {
  return page.evaluate((days) => {
    const d = new Date();
    d.setDate(d.getDate() + days);
    const pad = (n: number) => String(n).padStart(2, '0');
    return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
  }, days);
}

/** Waits until recording `id` reads `state` through the API of the server at `base`, as the page's
 * own browser. */
export async function recordingState(page: Page, id: string, state: string, base = salsaUrl()): Promise<void> {
  await expect
    .poll(
      async () => {
        const r = await page.request.get(`${base}/api/v1/recordings/${id}`, { headers: { 'Sec-Fetch-Site': 'same-origin' } });
        return r.ok() ? ((await r.json()) as { state: string }).state : `HTTP ${r.status()}`;
      },
      { timeout: 15_000 },
    )
    .toBe(state);
}

/** Opens dev-ssh in the app, prints a marker and closes the tab: the recording's id and the line. */
export async function recordTerminal(page: Page): Promise<{ id: string; line: string }> {
  await page.goto(appUrl());
  await page.getByTestId('salsa-target-dev-ssh').click();
  await sessionOpen(page);
  const id = (await elementStatus(page)).session!;
  await terminalReady(page);
  await page.keyboard.type("printf 'REC57-%s\\n' $RANDOM");
  await page.keyboard.press('Enter');
  await gatewayShows(page, '\nREC57-');
  const line = (await gatewayLines(page)).find((l) => /^REC57-\d+$/.test(l))!;
  await page.getByTestId('app-session-menu').click();
  await page.getByTestId('app-session-close').click();
  await expect(page.getByTestId('app-home')).toBeVisible();
  await recordingState(page, id, 'complete');
  return { id, line };
}

/** A terminal's gap: the session's lines `[first, first + count)` were skipped. */
export type Gap = { first: number; count: number };

/** Opens dev-ssh in the app and floods it until the gateway skips lines for the page's terminal:
 * the session's id and its gaps. */
export async function flood(page: Page): Promise<{ id: string; gaps: Gap[] }> {
  await page.goto(appUrl());
  await page.getByTestId('salsa-target-dev-ssh').click();
  await sessionOpen(page);
  const id = (await elementStatus(page)).session!;
  await terminalReady(page);
  await page.keyboard.type("seq 1 300000; printf 'X-%s\\n' DONE");
  await page.keyboard.press('Enter');
  await gatewayShows(page, 'X-DONE', 90_000);
  const terminal = page.getByTestId('app-session-terminal');
  await expect.poll(() => terminal.evaluate((e) => (e as unknown as { gaps: Gap[] }).gaps.length), { timeout: 30_000 }).toBeGreaterThan(0);
  const gaps = await terminal.evaluate((e) => [...(e as unknown as { gaps: Gap[] }).gaps]);
  return { id, gaps };
}

/** Waits until recording `id` holds line `last`: a live recording's tail isn't durable yet, and a
 * page past it is `complete: false` by design. */
export async function durableThrough(page: Page, id: string, last: number): Promise<void> {
  const url = `${salsaUrl()}/api/v1/recordings/${id}/lines?first=${last}&count=1`;
  await expect
    .poll(async () => ((await (await page.request.get(url, { headers: { 'Sec-Fetch-Site': 'same-origin' } })).json()) as { complete?: boolean }).complete, {
      timeout: 30_000,
    })
    .toBe(true);
}

/** The id of the recording of the dev agent's session `handle`, from its `session.opened` entry. */
export function agentRecording(handle: string): string {
  const entry = auditEntries(env('SALSA_E2E_STATE')).find(
    (e) => e.action === 'session.opened' && (e.detail as { handle?: string } | null)?.handle === handle,
  );
  expect(entry?.subject).toMatch(/^s-[0-9a-f]{24}$/);
  return entry!.subject;
}

/** The element's visible lines. */
export function screenText(page: Page): Promise<string> {
  return page.getByTestId('app-player-element').evaluate((e) => ((e as unknown as { screenText(): string[] | null }).screenText() ?? []).join('\n'));
}

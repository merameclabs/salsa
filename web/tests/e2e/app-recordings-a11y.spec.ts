// Axe-core's WCAG 2.0, 2.1 and 2.2 A and AA rules and its
// best-practice rules find nothing on the recordings' screens, in either theme, on the `--dev` server:
// Recordings with its filters and with the empty state; a terminal's recording and a desktop's,
// its calls listed; a recording that fails verification (the test's own answer, `page.route`); the
// missing state; and a terminal's skipped-lines dialog open. As in app-a11y.spec.ts, axe's
// contexts bypass the CSP.

import { type Page, expect, test } from '@playwright/test';

import { type Theme, appUrl, axeViolations, themed } from './app-helpers.ts';
import { agentRecording, flood, recordTerminal, recordingState } from './app-recordings-helpers.ts';
import { type Desktop, desktopFor, env, rest } from './desktop-helpers.ts';

let desktop: Desktop | undefined;
test.afterEach(async () => {
  await desktop?.done();
  desktop = undefined;
});

const THEMES = ['light', 'dark'] as const;

test('no axe violation in Recordings, a recording, its player and calls, and the skipped-lines dialog, in either theme @app', async ({ browser, page }) => {
  test.setTimeout(240_000);
  // A terminal's recording, and an agent's desktop recording with its calls.
  const { id } = await recordTerminal(page);
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  const opened = await rest(page, 'POST', '/sessions', { target: desktop.target, open_key: `rec57-a11y-${Date.now()}` });
  expect(opened.status).toBe(201);
  const handle = opened.body.handle as string;
  const desktopId = agentRecording(handle);
  expect((await rest(page, 'POST', `/sessions/${handle}/observe`, {})).status).toBe(200);
  expect((await rest(page, 'DELETE', `/sessions/${handle}`)).status).toBe(204);
  await recordingState(page, desktopId, 'complete');

  const found: string[] = [];
  const check = async (p: Page, what: string, theme: Theme) => {
    await expect(p.locator('html')).toHaveAttribute('data-theme', theme);
    for (const v of await axeViolations(p)) found.push(`${what} (${theme}): ${v}`);
  };
  for (const theme of THEMES) {
    const p = await themed(browser, theme);
    // The list, with its filters; and none matching: the empty state.
    await p.goto(appUrl('recordings?kind=terminal'));
    await expect(p.getByTestId('salsa-recordings-table')).toBeVisible();
    await check(p, 'Recordings', theme);
    await p.goto(appUrl('recordings?target=no-such-target-57'));
    await expect(p.getByTestId('salsa-recordings-empty')).toHaveText('No recordings match.');
    await check(p, 'Recordings, none matching', theme);
    // To before From: the To field's error.
    await p.goto(appUrl('recordings?from=2026-11-24&to=2026-11-22'));
    await expect(p.getByTestId('app-recordings-to-error')).toBeVisible();
    await check(p, 'Recordings, To before From', theme);
    // A terminal's recording, ready.
    await p.goto(appUrl(`recordings/${id}`));
    await expect(p.getByTestId('app-player-state')).toHaveText('Ready', { timeout: 15_000 });
    await check(p, "a terminal's recording", theme);
    // A desktop's, its calls listed.
    await p.goto(appUrl(`recordings/${desktopId}`));
    await expect(p.getByTestId('app-player-state')).toHaveText('Ready', { timeout: 15_000 });
    await expect(p.getByTestId('app-recording-call').first()).toBeVisible();
    await check(p, "a desktop's recording and its calls", theme);
    // A recording that fails verification: the test's own answer.
    const bad = 's-57a11957a11957a11957a119';
    await p.route(`**/api/v1/recordings/${bad}`, (route) =>
      route.fulfill({
        status: 200,
        contentType: 'application/json',
        body: JSON.stringify({
          id: bad, kind: 'terminal', target: 'dev-ssh', principal: 'dev', who: 'dev', started_at: '2026-11-23T10:00:00Z',
          duration_ms: 61234, state: 'complete', bytes: 4096,
          verification: { ok: false, error: "segment 0: the seal doesn't open", segments: null, anchored_segments: null, anchor: null },
        }),
      }),
    );
    await p.goto(appUrl(`recordings/${bad}`));
    await expect(p.getByTestId('app-recording-verification')).toHaveAttribute('data-ok', 'false');
    await check(p, 'a recording that fails verification', theme);
    // The missing state: an id no recording has.
    await p.goto(appUrl('recordings/s-000000000000000000000000'));
    await expect(p.getByTestId('app-recording-missing')).toBeVisible();
    await check(p, 'a missing recording', theme);
    // The skipped-lines dialog, open over a flooded terminal.
    expect((await flood(p)).id).toMatch(/^s-/);
    await p.getByTestId('app-session-menu').click();
    await p.getByTestId('app-session-menu-skipped').click();
    await expect(p.getByTestId('app-skipped')).toBeVisible();
    await expect(p.getByTestId('app-skipped-state').or(p.getByTestId('app-skipped-ended'))).toBeVisible();
    await expect(p.getByTestId('app-skipped-state')).not.toHaveText('Loading lines…', { timeout: 30_000 });
    await check(p, 'the skipped-lines dialog', theme);
    await p.getByTestId('app-skipped-close').click();
    await p.getByTestId('app-session-menu').click();
    await p.getByTestId('app-session-close').click();
    await p.context().close();
  }
  expect(found).toEqual([]);
});

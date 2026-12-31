import { randomBytes } from 'node:crypto';
import { spawnSync } from 'node:child_process';
import path from 'node:path';

import { type Page, expect, test } from '@playwright/test';

import { appUrl, hookOf, playerHook } from './app-helpers.ts';
import { durableThrough, flood } from './app-recordings-helpers.ts';
import { salsaUrl } from './helpers.ts';

// The history view behind gap markers, and agent recordings in the page. A flood makes
// the gateway skip lines for the page's congested terminal: each `--- N lines skipped ---` marker
// opens the lines it stands for, which line L of `seq` holds as the number L. The line above a
// marker can be stale, so the lines are judged by the one below it, line first + count.
//
// In the app: the terminal is dev-ssh's session view, flooded by
// app-recordings-helpers.ts's `flood`; the history panel is the skipped-lines dialog, whose name
// is its title and whose state is its "Showing N of M lines"; and its lines are the dialog's
// list. An ended session's dialog doesn't ask the server for lines: the contract's
// `recording_lines` answers them `history_unavailable`, and the dialog points to the recording's
// page. The agent's recording is a row of Recordings, played on its page (`playerHook`). The old
// page's `/api/recordings…` routes went: the contract's `recording_list`
// and `recording_cast` are asked instead.

/** The browser's own requests: `--dev`'s browser is the dev principal. */
const SAME_ORIGIN = { 'Sec-Fetch-Site': 'same-origin' };

/** Scrolls to the newest marker and clicks it: the line below it. */
async function clickNewestMarker(page: Page): Promise<string> {
  const marker = await hookOf(page).revealGapMarker(0);
  expect(marker).not.toBeNull();
  const { row, below } = marker!;
  const { x, y } = await hookOf(page).cellCenter(2, row);
  await page.mouse.click(x, y);
  return below;
}

/** The dialog's lines, as numbers. */
async function shownNumbers(page: Page): Promise<number[]> {
  return (await page.getByTestId('app-skipped-lines').locator('li').allTextContents()).map(Number);
}

test('a gap marker opens the lines it skipped', async ({ page }) => {
  test.setTimeout(180_000);
  const { id, gaps } = await flood(page);
  const newest = gaps.at(-1)!;
  expect(id).toMatch(/^s-[0-9a-f]{24}$/);
  await durableThrough(page, id, newest.first + newest.count - 1);
  const below = Number(await clickNewestMarker(page));
  const n = newest.count;
  expect(below).toBe(newest.first + n);

  const panel = page.getByTestId('app-skipped');
  const title = n === 1 ? '1 line skipped' : `${n} lines skipped`;
  await expect(panel).toBeVisible();
  await expect(panel).toHaveRole('dialog');
  await expect(panel).toHaveAccessibleName(title);
  await expect(page.getByTestId('app-skipped-state')).toHaveText(`Showing ${Math.min(n, 1000)} of ${n} lines`, { timeout: 30_000 });
  await expect(page.getByTestId('app-skipped-title')).toHaveText(title);
  await expect(page.getByTestId('app-skipped-error')).toHaveCount(0);
  const consecutive = (count: number) => Array.from({ length: count }, (_, i) => below - n + i);
  const first = Math.min(n, 1000);
  expect(await shownNumbers(page)).toEqual(consecutive(first));
  const more = page.getByTestId('app-skipped-more');
  if (n > 1000) {
    await expect(more).toBeVisible();
    await expect(more).toHaveText('Show the next 1,000 lines');
    await more.click();
    const second = Math.min(n, 2000);
    await expect.poll(async () => (await shownNumbers(page)).length, { timeout: 30_000 }).toBe(second);
    expect(await shownNumbers(page)).toEqual(consecutive(second));
  } else {
    await expect(more).toHaveCount(0);
  }

  await page.getByTestId('app-skipped-close').click();
  await expect(panel).toBeHidden();
});

test("an ended session's gap marker points to its recording", async ({ page }) => {
  test.setTimeout(180_000);
  const { id, gaps } = await flood(page);
  expect(id).toMatch(/^s-[0-9a-f]{24}$/);
  await page.keyboard.type('exit');
  await page.keyboard.press('Enter');
  await expect(page.getByTestId('app-session-status')).toHaveText('Closed', { timeout: 15_000 });
  // The contract's recording_lines: an ended session's lines aren't the gateway's to give.
  const newest = gaps.at(-1)!;
  const lines = await page.request.get(`${salsaUrl()}/api/v1/recordings/${id}/lines?first=${newest.first}&count=1`, { headers: SAME_ORIGIN });
  expect(lines.status()).toBe(409);
  const problem = (await lines.json()) as { code: string; detail: string };
  expect(problem.code).toBe('history_unavailable');
  expect(problem.detail).toContain('has ended');

  await clickNewestMarker(page);
  await expect(page.getByTestId('app-skipped')).toBeVisible();
  await expect(page.getByTestId('app-skipped-ended')).toContainText('This session’s skipped lines are in its recording.');
  await expect(page.getByTestId('app-skipped-play')).toHaveAttribute('href', `/app/recordings/${id}`);
  await expect(page.getByTestId('app-skipped-lines')).toHaveCount(0);
});

/** One API request's `Authorization` and `DPoP` headers, as the dev principal. */
function apiHeaders(agentFile: string, method: string, url: string): Record<string, string> {
  const devBin = process.env['SALSA_E2E_DEV_BIN'];
  if (!devBin) throw new Error('SALSA_E2E_DEV_BIN is unset: global-setup.ts sets it');
  const out = spawnSync(devBin, ['agent', 'headers', '--agent-file', agentFile, '--method', method, '--url', url], {
    encoding: 'utf8',
    timeout: 30_000,
  });
  if (out.status !== 0) throw new Error(`salsa-dev agent headers failed: ${out.stderr}`);
  const headers: Record<string, string> = {};
  for (const line of out.stdout.split('\n')) {
    const at = line.indexOf(': ');
    if (at > 0) headers[line.slice(0, at)] = line.slice(at + 2);
  }
  return headers;
}

/** When the cast of recording `id` (the contract's recording_cast) shows `text` as a line of
 * output, in seconds, or null. */
async function shownAt(page: Page, id: string, text: string): Promise<number | null> {
  const cast = await page.request.get(`${salsaUrl()}/api/v1/recordings/${id}/cast`, { headers: SAME_ORIGIN });
  if (!cast.ok()) return null;
  // The run's output, a line of its own. Its reply quotes it too (JSON-escaped, in `head`), and
  // the output's record can come just after the reply, so the reply alone doesn't do.
  for (const line of (await cast.text()).split('\n').slice(1)) {
    if (line === '') continue;
    const [t, code, data] = JSON.parse(line) as [number, string, string];
    if (code === 'o' && data.includes(`${text}\r\n`)) return t;
  }
  return null;
}

test("an agent session's recording plays as a transcript", async ({ page }) => {
  test.setTimeout(90_000);
  const bin = process.env['SALSA_E2E_BIN'];
  const state = process.env['SALSA_E2E_STATE'];
  if (!bin || !state) throw new Error('SALSA_E2E_BIN or SALSA_E2E_STATE is unset: global-setup.ts sets them');
  const agentFile = path.join(state, 'dev-agent.json');
  // `salsa exec` keeps one session, `cli:dev-ssh`, opened long ago in a run this long: close it,
  // and this run's exec opens a new one, the newest of Recordings.
  const sessions = `${salsaUrl()}/api/v1/sessions`;
  const open = await page.request.get(sessions, { headers: apiHeaders(agentFile, 'GET', sessions) });
  expect(open.status()).toBe(200);
  for (const s of ((await open.json()) as { sessions: { handle: string; open_key: string | null }[] }).sessions) {
    if (s.open_key !== 'cli:dev-ssh') continue;
    const url = `${sessions}/${s.handle}`;
    // 410 when a parallel run has closed it already.
    expect([204, 410]).toContain((await page.request.delete(url, { headers: apiHeaders(agentFile, 'DELETE', url) })).status());
  }
  const text = `AGENT-${randomBytes(4).toString('hex')}`;
  const exec = spawnSync(bin, ['exec', 'dev-ssh', `printf '%s-%s\\n' ${text.split('-').join(' ')}`], {
    env: { ...process.env, SALSA_AGENT_FILE: agentFile },
    encoding: 'utf8',
    timeout: 60_000,
  });
  expect(exec.status, exec.stderr).toBe(0);
  expect(exec.stdout).toBe(`${text}\n`);

  // The agent recording that holds this run's call, once its records are durable.
  let id = '';
  let at = 0;
  await expect
    .poll(
      async () => {
        const listed = await page.request.get(`${salsaUrl()}/api/v1/recordings?kind=agent`, { headers: SAME_ORIGIN });
        const { items } = (await listed.json()) as { items: { id: string; kind: string }[] };
        for (const r of items.filter((r) => r.kind === 'agent').slice(0, 5)) {
          const t = await shownAt(page, r.id, text);
          if (t !== null) {
            [id, at] = [r.id, t];
            return true;
          }
        }
        return false;
      },
      { timeout: 10_000 },
    )
    .toBe(true);

  await page.goto(appUrl('recordings'));
  const row = page.locator('tr', { has: page.getByTestId(`salsa-recording-${id}`) });
  // Its target, who and kind.
  await expect(row.locator('td').nth(0)).toHaveText('dev-ssh');
  await expect(row.locator('td').nth(1)).toHaveText('dev');
  await expect(row.locator('td').nth(2)).toHaveText('Agent');
  await page.getByTestId(`salsa-recording-${id}`).click();
  // It opens with what the agent did as its picture, the time at its start; Play starts from the top.
  await expect(page.getByTestId('app-player-state')).toHaveText('Paused', { timeout: 15_000 });
  await expect.poll(() => playerHook(page).playerText()).toMatch(new RegExp(`^${text}$`, 'm'));
  await expect(page.getByTestId('app-player-time')).toHaveText(/^0:00 /);
  await page.getByTestId('app-player-speed').selectOption('16');
  await page.getByTestId('app-player-toggle').click();
  await expect(page.getByTestId('app-player-state')).toHaveText('Ended', { timeout: 60_000 });
  await expect.poll(() => playerHook(page).playerText()).toMatch(new RegExp(`^${text}$`, 'm'));
  // Another run's calls may follow in a session it reused: the screen just after this run's
  // output shows it. That output can be the last event, and the slider ends there.
  const seek = page.getByTestId('app-player-seek');
  const end = Number(await seek.getAttribute('max'));
  await seek.fill(String(Math.min(Math.ceil(at * 1000) + 1, end)));
  await expect.poll(() => playerHook(page).playerText()).toMatch(new RegExp(`^\\$ printf [^\\n]*#\\d+[\\s\\S]*^${text}$`, 'm'));
});

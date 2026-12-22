import { type Page, expect, test } from '@playwright/test';
import { readFileSync, readdirSync, writeFileSync } from 'node:fs';
import path from 'node:path';

import { appUrl, copiedJoinLink, hookOf, openAppShell, screenText, typeLine } from './app-helpers.ts';
import { PROMPT, gatewaySnapshot, lastLine, normalize } from './helpers.ts';

// The gateway runs the terminal and the browser applies its diffs. global-setup.ts
// configures dev-ssh on a test sshd, whose shell prompt is `salsa-test$ `. In the app:
// the session's menu copies its join link, and a second page joins by it.

/** The fixture corpus, relative to web/ (npm runs scripts there). */
const FIXTURES = path.resolve('..', 'testdata', 'term');

/** Opens dev-ssh as its controller, waits for the shell's prompt, and returns the session id. */
async function openController(page: Page): Promise<string> {
  await openAppShell(page);
  expect((await hookOf(page).state())?.role).toBe('controller');
  const id = (await hookOf(page).state())?.session ?? '';
  expect(id).toMatch(/^s-[0-9a-f]+$/);
  expect(await copiedJoinLink(page)).toBe(appUrl(`sessions/${id}?kind=terminal`));
  return id;
}

/** Opens the join link in `viewer`. */
async function join(viewer: Page, owner: Page): Promise<void> {
  await viewer.goto(await copiedJoinLink(owner));
  await expect(viewer.getByTestId('app-session-status')).toHaveText('Open');
  expect((await hookOf(viewer).state())?.role).toBe('viewer');
}

test('second viewer sees the same screen', async ({ page, browser }) => {
  await openController(page);
  await typeLine(page, 'echo viewers-$((6*7)); seq 1 5');
  await expect.poll(() => screenText(page)).toMatch(/^viewers-42$/m);
  // The whole output, through the prompt after it, before the controller's screen is the viewer's
  // expectation: `seq`'s lines can come in a later chunk than viewers-42's.
  await expect.poll(() => screenText(page)).toMatch(/^5\s*\nsalsa-test\$/m);
  const viewer = await browser.newPage();
  await join(viewer, page);
  await expect.poll(() => screenText(viewer)).toBe(await screenText(page));

  // Typing in the controller's window shows in the viewer's.
  await typeLine(page, 'echo typed-in-the-first');
  await expect.poll(() => screenText(viewer)).toMatch(/^typed-in-the-first$/m);
  await expect.poll(async () => (await screenText(viewer)) === (await screenText(page))).toBe(true);
  await viewer.close();
});

test('resumes after a dropped connection without duplicating output', async ({ page }) => {
  await openController(page);
  await typeLine(page, 'seq 1 50');
  await expect.poll(async () => lastLine(await screenText(page))).toBe(PROMPT);
  const before = await hookOf(page).stats();

  await hookOf(page).dropConnection();
  // The drop is asynchronous; a resume always starts with a diff.
  await expect.poll(async () => (await hookOf(page).stats()).diffs).toBeGreaterThan(before.diffs);
  await expect.poll(async () => (await hookOf(page).net())?.status).toBe('connected');
  await expect(page.getByTestId('app-session-status')).toHaveText('Open');
  await typeLine(page, 'echo after-$((1+1))-drop');
  await expect.poll(() => screenText(page)).toMatch(/^after-2-drop$/m);
  await expect.poll(async () => lastLine(await screenText(page))).toBe(PROMPT);

  const text = await screenText(page);
  const numbers = text.split('\n').filter((l) => /^\d+$/.test(l));
  expect(numbers.length).toBeGreaterThan(10);
  expect(new Set(numbers).size).toBe(numbers.length);
  expect(text.match(/^after-2-drop$/gm)).toHaveLength(1);
  const after = await hookOf(page).stats();
  expect(after.lastSeq).toBeGreaterThan(before.lastSeq);
  // The browser and the gateway agree.
  const id = (await hookOf(page).state())?.session ?? '';
  expect((await hookOf(page).terminalSnapshot()).lines).toEqual((await gatewaySnapshot(page, id)).lines);
});

test('seq 1 300 reaches the scrollback whole', async ({ page }) => {
  await openController(page);
  // More lines than one diff carries (2 × rows): the gateway catches the browser up through its
  // history instead of skipping lines.
  const { rows } = await hookOf(page).terminalSize();
  expect(300).toBeGreaterThan(2 * rows);
  await typeLine(page, 'seq 1 300');
  // Not just the prompt: right after Enter, it may still be on screen before the command echoes.
  await expect.poll(() => screenText(page)).toMatch(/^300\nsalsa-test\$$/m);
  const lines = await page.evaluate(() => [...window.__salsaAppTest.of().scrollbackLines(), ...window.__salsaAppTest.of().terminalSnapshot().lines]);
  const numbers = lines.filter((l) => /^\d+$/.test(l));
  expect(numbers).toEqual(Array.from({ length: 300 }, (_, i) => String(i + 1)));
});

test('ctrl-c stops a flood', async ({ page }) => {
  await openController(page);
  await typeLine(page, 'yes');
  await expect.poll(() => screenText(page)).toMatch(/^y\ny\ny\ny$/m);
  await page.waitForTimeout(500);
  await page.keyboard.press('Control+C');
  await expect.poll(async () => lastLine(await screenText(page)), { timeout: 2000 }).toBe(PROMPT);
  // It stays stopped.
  const stopped = await screenText(page);
  await page.waitForTimeout(500);
  expect(await screenText(page)).toBe(stopped);
});

test('browser screen matches the gateway snapshot', async ({ page }) => {
  test.setTimeout(120_000);
  const id = await openController(page);
  const fixtures = readdirSync(FIXTURES)
    .filter((f) => f.endsWith('.bin'))
    .sort();
  expect(fixtures.length).toBeGreaterThanOrEqual(9);
  for (const fixture of fixtures) {
    const meta = JSON.parse(readFileSync(path.join(FIXTURES, fixture.replace(/\.bin$/, '.json')), 'utf8')) as {
      description: string;
    };
    // The test shell has no `clear`.
    await typeLine(page, `printf '\\033[H\\033[2J'; cat ${path.join(FIXTURES, fixture)}`);
    // Once the shell's prompt is back, the browser shows exactly what the gateway's engine holds.
    await expect
      .poll(
        async () => {
          const theirs = await gatewaySnapshot(page, id);
          if (!(theirs.lines[theirs.cursor.y] ?? '').includes(PROMPT)) return 'waiting for the prompt';
          const ours = normalize(await hookOf(page).terminalSnapshot());
          return ours === normalize(theirs) ? 'same' : `browser ${ours}\ngateway ${normalize(theirs)}`;
        },
        { message: `${fixture} (${meta.description})`, timeout: 10_000 },
      )
      .toBe('same');
  }
});

test('viewer input is ignored', async ({ page, browser }) => {
  await openController(page);
  const viewer = await browser.newPage();
  await join(viewer, page);
  await typeLine(viewer, 'echo from-the-viewer');
  await viewer.keyboard.press('Control+C');
  await page.waitForTimeout(500);
  expect(await screenText(page)).not.toContain('from-the-viewer');
  expect(await screenText(viewer)).not.toContain('from-the-viewer');
  // The controller's typing still works.
  await typeLine(page, 'echo from-the-controller');
  await expect.poll(() => screenText(viewer)).toMatch(/^from-the-controller$/m);
  await viewer.close();
});

/** A Chromium trace's tasks on the renderers' main threads: each one's wall time and the CPU
 * time its thread spent in it, in ms. */
function mainThreadTasks(trace: Buffer): { ms: number; cpu_ms: number }[] {
  const events = (
    JSON.parse(trace.toString('utf8')) as {
      traceEvents: { name: string; ph: string; pid: number; tid: number; dur?: number; tdur?: number; args?: { name?: string } }[];
    }
  ).traceEvents;
  const main = new Set(events.filter((e) => e.name === 'thread_name' && e.args?.name === 'CrRendererMain').map((e) => `${e.pid}:${e.tid}`));
  return events
    .filter((e) => e.name === 'ThreadControllerImpl::RunTask' && e.ph === 'X' && main.has(`${e.pid}:${e.tid}`))
    .map((e) => ({ ms: (e.dur ?? 0) / 1000, cpu_ms: (e.tdur ?? 0) / 1000 }));
}

test('measures main-thread long tasks during a flood @perf', async ({ page, browser }) => {
  test.setTimeout(60_000);
  await page.addInitScript(() => {
    const tasks: number[] = [];
    (window as unknown as { __longTasks: number[] }).__longTasks = tasks;
    new PerformanceObserver((list) => {
      for (const entry of list.getEntries()) tasks.push(entry.duration);
    }).observe({ type: 'longtask', buffered: true });
  });
  await openController(page);
  // The page's own work in each task is the CPU time its main thread spent in it, from Chromium's
  // trace. A long task's duration is wall-clock: on a busy machine (a build beside this suite) the
  // renderer waits for a core in the middle of a task, and a frame that took 17 ms of CPU lasted
  // 132 ms. That wall-clock number, a person's on a
  // quiet machine, is `02.browser`'s measure, which runs this test alone.
  await browser.startTracing(page, { categories: ['toplevel'] });
  await page.evaluate(() => {
    (window as unknown as { __longTasks: number[] }).__longTasks.length = 0;
  });
  await typeLine(page, 'yes');
  await expect.poll(() => screenText(page)).toMatch(/^y\ny\ny\ny$/m);
  await page.waitForTimeout(5000);
  const tasks = await page.evaluate(() => [...(window as unknown as { __longTasks: number[] }).__longTasks]);
  const traced = mainThreadTasks(await browser.stopTracing());
  await page.keyboard.press('Control+C');
  await expect.poll(async () => lastLine(await screenText(page)), { timeout: 2000 }).toBe(PROMPT);
  const result = {
    longest_task_ms: Math.round(Math.max(0, ...tasks) * 10) / 10,
    long_tasks: tasks.length,
    longest_task_cpu_ms: Math.round(Math.max(0, ...traced.map((t) => t.cpu_ms)) * 10) / 10,
  };
  const out = process.env['SALSA_BROWSER_PERF_OUT'];
  if (out) writeFileSync(out, JSON.stringify(result));
  // The trace saw the page's main thread through the flood (a frame every 100 ms at the least).
  expect(traced.length).toBeGreaterThan(50);
  expect(result.longest_task_cpu_ms).toBeLessThanOrEqual(100);
});

import type { ChildProcess } from 'node:child_process';

import { type Page, expect, test } from '@playwright/test';

import { appUrl, hookOf } from './app-helpers.ts';
import { type Vendor, providerName, removeProvider, setUpProvider, startVendor, stopRunsOn } from './app-runs-helpers.ts';
import { desktopDrawn, devStats } from './desktop-app-helpers.ts';
import { type Desktop, type SshTarget, desktopFor, env, sshTargetFor } from './desktop-helpers.ts';
import { salsaUrl } from './helpers.ts';
import { SlowLink } from './link-helpers.ts';
import { playVideo } from './live-view-helpers.ts';

// A desktop on a person's slow link: opened over WSS
// through the harness's link (tools/harness/link) at 300 kbit/s, with video playing, so that what
// the edge sends always outruns the link. The edge's loop sent the hub's next batch before it read
// what the page had sent, and each batch's send waited seconds on the link: the page's Pongs and
// its VideoReceived went unread, the edge closed the connection for `heartbeat timeout` every 4 s,
// and the rate control never measured the link. The connection now holds, and the target follows
// the link.
//
// The person's agents' runs change beside it, as many agents' do: forty runs of the test's own, on
// two other targets, start and end while the desktop opens and holds. What waits for the person
// (`waiting_get`, the app's one poller) sent every run at each change, about 37 kB, and the
// workspace's agent panel read up to 200 runs to find its own: they took most of the 300 kbit/s,
// no video reached the page for over 4 s, and the connection was closed as silent.
// What waits now sends what changed, and the panel finds its run in it.
//
// What changed is not a few kB at a time: while the desktop's first video fills the link, before
// the rate control has measured it, an answer of what waits can take 7 s to cross, and the next one
// carries three waves of runs, about 17 kB. So the check is what
// `waiting_get` promises, not a size: no answer sends a list or a run that the version it was
// asked from had.

/** How long the connection has to hold from its open. */
const HOLD_MS = 20_000;

/** The link's rate from the server to the page, in kbit/s. */
const DOWN_KBIT = 300;

/** The runs that end around the desktop: `WAVES` of `WAVE`, one every `WAVE_MS`. A person may
 * have 16 runs going at once, the suite's other tests' too, so a wave is a few. */
const WAVES = 8;
const WAVE = 5;
const WAVE_MS = 2500;

let desktop: Desktop | undefined;
let vendor: Vendor | undefined;
let provider: string | undefined;
let others: SshTarget[] = [];
let video: ChildProcess | undefined;
let link: SlowLink | undefined;

test.afterEach(async ({ page }) => {
  video?.kill();
  video = undefined;
  try {
    await stopRunsOn(page, new Set(others.map((o) => o.target)));
    if (provider !== undefined) await removeProvider(page, provider);
    provider = undefined;
    vendor?.stop();
    vendor = undefined;
    for (const o of others) o.done();
    others = [];
  } finally {
    await linkDown();
  }
});

/** Stops the link and the desktop. */
async function linkDown(): Promise<void> {
  try {
    link?.stop();
  } finally {
    // A link that failed to stop still leaves no testenv behind.
    link = undefined;
    await desktop?.done();
    desktop = undefined;
  }
}

/** What `waiting_get` answers, as far as this test reads it. */
interface Waiting {
  version: string;
  approvals: unknown[] | null;
  sessions: unknown[] | null;
  runs: { id: string }[] | null;
  run_ids: string[] | null;
}

/** An answer of what waits the page read, and the version it asked from (null: none, every list). */
interface Read {
  after: string | null;
  answer: Waiting;
}

/** What `reads` sent that the page already had: a line for each list or run an answer carried as
 * the version it was asked from had it, or for an answer to a version no answer gave. The page has,
 * at each version, what the answers up to it carried; the reads come in any order (each body is
 * read apart), so each is checked once the version it was asked from is known. */
function resent(reads: Read[]): string[] {
  const had = new Map<string, { approvals: string; sessions: string; runs: Map<string, string> }>();
  const wrong: string[] = [];
  let left = reads;
  for (;;) {
    const ready = left.filter((r) => r.after === null || had.has(r.after));
    if (ready.length === 0) break;
    left = left.filter((r) => !ready.includes(r));
    for (const { after, answer } of ready) {
      const was = after === null ? undefined : had.get(after);
      const list = (name: 'approvals' | 'sessions'): string => {
        const now = answer[name] === null ? undefined : JSON.stringify(answer[name]);
        if (now !== undefined && now === was?.[name]) wrong.push(`${name} sent again, unchanged, to ${after}`);
        return now ?? was?.[name] ?? '';
      };
      const [approvals, sessions] = [list('approvals'), list('sessions')];
      let runs = was?.runs ?? new Map<string, string>();
      if (answer.runs !== null) {
        const sent = new Map(answer.runs.map((run) => [run.id, JSON.stringify(run)]));
        for (const [id, run] of sent) if (was?.runs.get(id) === run) wrong.push(`run ${id} sent again, unchanged, to ${after}`);
        runs = new Map((answer.run_ids ?? [...sent.keys()]).map((id) => [id, sent.get(id) ?? was?.runs.get(id) ?? '']));
      }
      had.set(answer.version, { approvals, sessions, runs });
    }
  }
  return [...wrong, ...left.map((r) => `an answer to ${r.after}, which no answer gave`)];
}

/** Starts `task` on `target` with `provider` as --dev's browser does (`run_create`), off the
 * page's link: its id. While the person has their most runs going (the other tests' with these),
 * it starts once one has ended. */
async function startRun(page: Page, target: string, name: string, task: string): Promise<string> {
  const deadline = Date.now() + 30_000;
  for (;;) {
    const r = await page.request.post(`${salsaUrl()}/api/v1/runs`, { headers: { 'sec-fetch-site': 'same-origin' }, data: { target, provider: name, task } });
    if (r.status() === 201) return ((await r.json()) as { id: string }).id;
    const text = await r.text();
    if (!text.includes('the most at once') || Date.now() > deadline) throw new Error(`run_create on ${target}: ${r.status()} ${text}`);
    await new Promise((done) => setTimeout(done, 200));
  }
}

/** Starts the forty runs a wave at a time: their ids. */
async function runsAround(page: Page, name: string): Promise<string[]> {
  const ids: string[] = [];
  for (let wave = 0; wave < WAVES; wave += 1) {
    const started = Date.now();
    const made = await Promise.all(Array.from({ length: WAVE }, (_, n) => startRun(page, others[n % others.length]!.target, name, `Check the disk, wave ${wave + 1}, run ${n + 1}`)));
    ids.push(...made);
    await new Promise((done) => setTimeout(done, Math.max(0, WAVE_MS - (Date.now() - started))));
  }
  return ids;
}

test('a WSS desktop opened on a 300 kbit/s link with video playing stays on one connection', async ({ page }) => {
  test.setTimeout(120_000);
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  video = await playVideo(desktop.vnc);
  link = SlowLink.start('page', salsaUrl(), '--delay', '20');
  const base = link.base;

  // The runs' targets and their model: each run says it is done at its first turn.
  others = [sshTargetFor(env('SALSA_E2E_STATE'), [], 'slow'), sshTargetFor(env('SALSA_E2E_STATE'), [], 'slow')];
  vendor = await startVendor(['say', 'The disk is fine.', 'done'], [], 'anthropic', [], true);
  provider = providerName();
  await setUpProvider(page, provider, vendor);

  // Every answer of what waits the page reads, from its first, which has every list.
  const reads: Read[] = [];
  page.on('response', (r) => {
    const url = new URL(r.url());
    if (url.pathname !== '/api/v1/me/waiting' || r.status() !== 200) return;
    r.json().then(
      (answer: Waiting) => reads.push({ after: url.searchParams.get('after'), answer }),
      () => {},
    );
  });

  // The app loads at no limit (its 1.4 MB take a minute and a half at 300 kbit/s), with every
  // session of the page on WSS, which the link carries (WebTransport is UDP, round it).
  await page.goto(appUrl(`?transport=wss&q=${encodeURIComponent(desktop.target)}`, base));
  const open = page.getByTestId('salsa-targets-list').getByRole('link', { name: desktop.target });
  await expect(open).toBeVisible();

  // The page's SWP connections from here on: the desktop opens fresh on the slow link.
  const sockets: { url: string; closed: boolean }[] = [];
  page.on('websocket', (ws) => {
    if (new URL(ws.url()).pathname !== '/swp') return;
    const socket = { url: ws.url(), closed: false };
    sockets.push(socket);
    ws.on('close', () => {
      socket.closed = true;
    });
  });
  link.set('--down', String(DOWN_KBIT));
  // The runs start and end from here on, as the desktop opens and holds.
  const runs = runsAround(page, provider);
  await open.click();
  await desktopDrawn(page, 60_000);
  expect(sockets).toHaveLength(1);
  // It stays on that one connection for 20 s from its open. What is watched is that nothing
  // happens meanwhile (the loop closed it every 4 s), so there is no state to wait for.
  await page.waitForTimeout(HOLD_MS);
  expect(sockets.map((s) => s.closed)).toEqual([false]);
  expect((await hookOf(page).net())?.status).toBe('connected');
  // The page read every list once, and then only what changed: no answer sent a list, or a run,
  // that the version it was asked from had (each of forty runs again, at each change, was about
  // 28 kB of the link).
  expect(reads.filter((r) => r.after === null)).toHaveLength(1);
  expect(reads.filter((r) => r.answer.runs?.length).length).toBeGreaterThan(1);
  expect(resent(reads)).toEqual([]);
  // The forty runs were made, and ended.
  const ids = await runs;
  expect(ids).toHaveLength(WAVES * WAVE);
  await expect
    .poll(async () => {
      const r = await page.request.get(`${salsaUrl()}/api/v1/runs?ended=false&limit=200`);
      const going = ((await r.json()) as { items: { id: string }[] }).items.map((x) => x.id);
      return ids.filter((id) => going.includes(id));
    })
    .toEqual([]);

  // And the rate control has measured the link: the target came down from its 16 Mbit/s start to
  // about the link's rate.
  const rate = async () => (await devStats(page))['video']['rungs']['native']['rate'] as Record<string, any> | null;
  await expect
    .poll(async () => {
      const r = await rate();
      return r?.['incoming_bps'] != null && r['target_bps'] <= 2 * DOWN_KBIT * 1000;
    })
    .toBe(true);
});

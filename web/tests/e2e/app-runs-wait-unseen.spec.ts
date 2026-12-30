// A run's wait on a desktop that can't show what it waits for (a scripted model, a real Chromium on
// the yardstick's systems): a wait must not sleep on in silence when it watches the wrong part of
// the screen, when the page signed it out, or when the desktop is gone or has stopped with its
// connection open; and a desktop that is only slow must not end it. First the control, which
// must wake, so that the others say something. Time a wait needs is had by setting its clock back in
// the store while the server is down (`earlier`): its rules on time are runs/mod.rs's unit tests.
import { execFileSync, spawnSync } from 'node:child_process';
import path from 'node:path';

import { type Browser, type Page, expect, test } from '@playwright/test';

import { type Step, vendorRequests } from './app-runs-helpers.ts';
import { address, base, call, cutDesk, desk, provider, restart, scratch, scripted, setUp, signedIn, state, sys, tearDown, vendor } from './yardstick-helpers.ts';

test.beforeEach(() => setUp({ standIns: ['--no-marks'], relayed: true }));
test.afterEach(tearDown);

/** Boxes in the model's picture: the report's form, whose place says "confirmed" once it is; the
 * page's heading; and a part of the page with nothing in it. None reaches into the 64-pixel tile a
 * field's caret blinks in: Salsa tells of a change by its tiles. */
const FORM = '[0, 405, 700, 428]';
const HEADING = '[0, 290, 700, 335]';
const EMPTY = '[1000, 450, 1200, 700]';

const REPORT = '/weekly/ledger/R-118';

/** alice's hands, on a session of her own: she confirms the report. */
function confirm(): void {
  const form = ['number=R-118', 'total=1,240.50'].flatMap((v) => ['--data-urlencode', v]);
  const r = spawnSync('curl', ['-sSk', '--fail', '-o', path.join(scratch, 'confirmed.html'), ...form, `${sys.url}${REPORT}`], { encoding: 'utf8' });
  if (r.status !== 0) throw new Error(`confirming the report: ${r.stderr}`);
}

interface Asleep {
  readonly alice: Page;
  readonly run: string;
  /** The run as the API has it now. */
  readonly now: () => Promise<any>;
}

/** A run that opens `page` and sleeps, F5 every 4 s, until `region` changes; woken, it waits once
 * more if `again`, and ends. */
async function asleep(b: Browser, region: string, { page = REPORT, signIn = false, again = false } = {}): Promise<Asleep> {
  const alice = await signedIn(b, 'alice@example.test');
  const wait: Step[] = ['say', 'I wait.', 'wait_for', 'the confirmation', 'with', 'check_every', 4, 'with', 'press', '"F5"', 'with', 'region', region];
  const steps: [string | null, Step[]][] = [
    [null, ['say', 'I open it.', ...address(`${sys.url}${page}`)]],
    ...(signIn ? [['login-1', ['say', 'I sign in.', 'type', 'alice', '+', 'key', 'Tab', '+', 'type', sys.users['alice']!, '+', 'key', 'Return']] as [string, Step[]]] : []),
    // What it waits on is what it saw: it looks once the page is there.
    [signIn ? 'new-1' : 'weekly-report-1', ['say', 'I look.', 'computer', 'wait', JSON.stringify({ duration: 2 }), '+', 'screenshot']],
    [null, wait],
    ...(again ? [[null, wait] as [null, Step[]]] : []),
    [null, ['say', 'I heard.', 'done']],
  ];
  await provider(scripted(steps));
  await alice.goto(`${base}/app/`);
  const form = alice.getByTestId('app-runs-new');
  await form.getByTestId('app-runs-new-task').fill('Wait for the confirmation');
  await form.getByTestId('app-runs-new-start').click();
  await expect(form.getByTestId('app-runs-new-status')).toContainText('Started a run', { timeout: 15_000 });
  const run = ((await call(alice, 'GET', '/runs')).body.items as { id: string }[])[0]!.id;
  const now = async () => (await call(alice, 'GET', `/runs/${run}/events`)).body.run;
  await expect.poll(async () => (await now()).wait?.checks ?? 0, { timeout: 60_000, message: 'its checks begin' }).toBeGreaterThan(1);
  expect((await now()).wait).toMatchObject({ failed_checks: 0, last_failure: null, failing_since: null });
  return { alice, run, now };
}

/** Sets the clock of `run`'s wait `seconds` back, between a stop of the server and its start. */
async function earlier(run: string, seconds: number): Promise<void> {
  await restart(() => {
    const set = `import json, sqlite3, sys
db = sqlite3.connect(sys.argv[1], timeout=10)
wait = json.loads(db.execute("SELECT wait FROM runs WHERE id = ?", (sys.argv[2],)).fetchone()[0])
for k in ("started", "failing"):
    if wait.get(k) is not None: wait[k] -= int(sys.argv[3])
db.execute("UPDATE runs SET wait = ? WHERE id = ?", (json.dumps(wait), sys.argv[2]))
db.commit()`;
    execFileSync('python3', ['-I', '-c', set, path.join(state, 'salsa.db'), run, String(seconds)]);
  });
}

/** What the model heard of its newest wait: the words, and whether a picture came with them. */
function heard(): { text: string; picture: boolean } {
  const result = vendorRequests(vendor!).at(-1)?.body.messages.at(-1)?.content[0] as { content?: { type: string; text?: string }[] } | undefined;
  return { text: result?.content?.[0]?.text ?? '', picture: result?.content?.some((c) => c.type === 'image') ?? false };
}

const woke = (wait: Asleep) => expect.poll(async () => (await wait.now()).state, { timeout: 60_000, message: 'the run wakes' }).toBe('done');

test('the control: what it waits for comes where it looks, and it wakes @app', async ({ browser }) => {
  const wait = await asleep(browser, FORM);
  confirm();
  await woke(wait);
  expect(heard().text).toMatch(/^The region you gave changed once Salsa had loaded the page again/);
});

test('it comes beside the region: after 15 minutes the model sees the whole screen, and waits on twice as long @app', async ({ browser }) => {
  const wait = await asleep(browser, EMPTY, { again: true });
  confirm();
  // Salsa looked after it came, and says so: nothing changed where it looks.
  const checks = (await wait.now()).wait.checks as number;
  await expect.poll(async () => (await wait.now()).wait.checks, { timeout: 60_000 }).toBeGreaterThan(checks + 1);
  await wait.alice.goto(`${base}/app/runs`);
  await expect(wait.alice.locator(`[data-run="${wait.run}"]`).getByTestId('app-runs-run-check')).toHaveText(/^Salsa looked \d+ times, last .+ ago\.$/);
  const requests = vendorRequests(vendor!).length;
  await earlier(wait.run, 900);
  await expect.poll(() => vendorRequests(vendor!).length, { timeout: 60_000, message: 'the model hears' }).toBe(requests + 1);
  const said = heard();
  expect(said.text).toMatch(/^Nothing changed in the region you gave, after 1\d min and \d+ checks\. What you wait for may still come/);
  expect(said.picture).toBe(true);
  // It waits again. Another 15 minutes are too few now; 30 aren't.
  await expect.poll(async () => (await wait.now()).wait?.checks ?? 0, { timeout: 60_000 }).toBeGreaterThan(1);
  await earlier(wait.run, 900);
  await expect.poll(async () => (await wait.now()).wait?.checks ?? 0, { timeout: 60_000 }).toBeGreaterThan(3);
  expect((await wait.now()).state).toBe('sleeping');
  await earlier(wait.run, 900);
  await woke(wait);
  expect(heard().text).toMatch(/^Nothing changed in the region you gave, after 3\d min/);
});

test('the page signs it out: the sign-in page where it looks is a change, and it wakes @app', async ({ browser }) => {
  const wait = await asleep(browser, HEADING, { page: '/desk/new', signIn: true });
  const r = spawnSync('curl', ['-sSk', '--fail', '-X', 'POST', `${sys.url}/expire`], { encoding: 'utf8' });
  expect(r.status, r.stderr).toBe(0);
  await woke(wait);
  expect(heard()).toMatchObject({ text: expect.stringMatching(/^The region you gave changed/), picture: true });
});

/** Stops the desktop's `program` (its X server, its VNC server), or lets it go on. */
function freeze(program: 'Xvfb' | 'x11vnc', stop = true): void {
  const pid = spawnSync('pgrep', ['-P', String(desk!.child.pid), program], { encoding: 'utf8' }).stdout.trim();
  expect(pid, `the desktop's ${program}`).toMatch(/^\d+$/);
  process.kill(Number(pid), stop ? 'SIGSTOP' : 'SIGCONT');
}

for (const program of ['Xvfb', 'x11vnc'] as const) test(`the desktop stops, its connection open (${program}): a check of it has failed, and the model hears it doesn't know @app`, async ({ browser }) => {
  const wait = await asleep(browser, FORM);
  freeze(program);
  try {
    confirm();
    await expect.poll(async () => (await wait.now()).wait?.failed_checks ?? 0, { timeout: 60_000 }).toBeGreaterThan(0);
    const asked = await wait.now();
    expect(asked).toMatchObject({ state: 'sleeping', wait: { last_failure: expect.stringMatching(/^desktop_silent: yard-desk hasn't answered for \d+ s, though its connection is open$/) } });
    await earlier(wait.run, 180);
    await expect.poll(() => heard().text, { timeout: 150_000 }).toMatch(/^Salsa couldn't look: its last \d+ checks failed/);
  } finally {
    freeze(program, false);
  }
});

test('a desktop that is slow, nine seconds without an answer each time, ends no wait and fails no check @app', async ({ browser }) => {
  const wait = await asleep(browser, FORM);
  for (let k = 0; k < 6; k++) {
    freeze('Xvfb');
    await wait.alice.waitForTimeout(9_000);
    freeze('Xvfb', false);
    await wait.alice.waitForTimeout(3_000);
    expect(await wait.now()).toMatchObject({ state: 'sleeping', wait: { failed_checks: 0 } });
  }
  confirm();
  await woke(wait);
  expect(heard().text).toMatch(/^The region you gave changed once/);
});

test("the desktop goes away: the run's row says since when Salsa can't look, and after three minutes the model hears it doesn't know @app", async ({ browser }) => {
  const wait = await asleep(browser, FORM);
  cutDesk();
  await expect.poll(async () => (await wait.now()).wait?.failed_checks ?? 0, { timeout: 60_000 }).toBeGreaterThan(1);
  const asked = await wait.now();
  expect(asked).toMatchObject({ state: 'sleeping', wait: { last_failure: expect.stringMatching(/^target_unavailable: /), failing_since: expect.any(String) } });
  await wait.alice.goto(`${base}/app/runs`);
  await expect(wait.alice.locator(`[data-run="${wait.run}"]`).getByTestId('app-runs-run-check')).toHaveText(/^Salsa hasn’t been able to look for \d+ s: target_unavailable: /);
  await earlier(wait.run, 180);
  await expect.poll(async () => ((await call(wait.alice, 'GET', `/runs/${wait.run}/events`)).body.events as { kind: string; detail: { why?: string } }[]).filter((e) => e.kind === 'woke').map((e) => e.detail.why), { timeout: 60_000 }).toEqual(['blind']);
  await expect.poll(() => heard().text, { timeout: 90_000 }).toMatch(/^Salsa couldn't look: its last \d+ checks failed, for \d+ min now, so it doesn't know whether what you wait for has come/);
});

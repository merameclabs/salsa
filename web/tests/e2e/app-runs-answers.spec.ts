// A real model's answers read as answers, on the --dev server with
// the fake provider: a model that answers a plain task in words, with no task_done, leaves its run
// waiting for the person. Its Runs card and home's Needs you show the answer's first lines (its
// Markdown as plain text) with Reply and Mark done, which ends the run done, its summary the answer;
// the ended card says what it did. The agent panel draws the model's Markdown (bold, code, lists, a
// link), and never its HTML. axe on the Runs view with an answer on a card, in both themes.
//
// The suite runs three times over on several workers against one server: the targets (on the test
// sshd), the providers and the runs are the test's own, and the page sees only them (`onlyRunsOn`).

import { type Browser, type Locator, type Page, expect, test } from '@playwright/test';

import { type Theme, appUrl, axeViolations, panel, themed, withoutTestId } from './app-helpers.ts';
import { type SshTarget, env, sshTargetFor } from './desktop-helpers.ts';
import { salsaUrl } from './helpers.ts';
import { type Step, type Vendor, onlyRunsOn, providerName, removeProvider, setUpProvider, startVendor, stopRunsOn, vendorRequests } from './app-runs-helpers.ts';

let vendors: Vendor[] = [];
let providers: string[] = [];
let targets: SshTarget[] = [];
let pages: Page[] = [];
test.afterEach(async () => {
  const page = pages[0];
  if (page !== undefined) {
    await stopRunsOn(page, new Set(targets.map((x) => x.target)));
    for (const p of providers) await removeProvider(page, p);
  }
  for (const v of vendors) v.stop();
  for (const x of targets) x.done();
  for (const p of pages) await p.context().close();
  vendors = [];
  providers = [];
  targets = [];
  pages = [];
});

/** What the model answers, in the Markdown models write: as the audit's real one did, bold and code. */
const ANSWER = 'The kernel is **7.0.0-38-generic**, and `/etc` holds *212* entries.';
/** The same words as a card shows them. */
const PLAIN = 'The kernel is 7.0.0-38-generic, and /etc holds 212 entries.';
/** A longer one, of twenty lines: more than a card shows. */
const LONG = ['Its hostname is **box**.', ...Array.from({ length: 19 }, (_, i) => `It has been up for *${i + 2} days*.`)].join('\n');
/** A model's answer in words, with no task_done: a look, then the answer. */
const ANSWERS = (answer: string): Step[] => ['say', 'I look.', 'shell', 'uname -r', 'chat', answer];

async function pageFor(browser: Browser, theme: Theme = 'light'): Promise<Page> {
  const page = await themed(browser, theme);
  pages.push(page);
  return page;
}

function sshTarget(): string {
  const x = sshTargetFor(env('SALSA_E2E_STATE'), [], 'answers');
  targets.push(x);
  return x.target;
}

/** A provider of its own on a fake vendor replaying `steps`, to each of its runs with `byTurn`: its
 * name and its vendor. */
async function providerFor(page: Page, steps: readonly Step[], byTurn = false): Promise<{ name: string; vendor: Vendor }> {
  const vendor = await startVendor(steps, [], 'anthropic', [], byTurn);
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);
  await setUpProvider(page, name, vendor);
  return { name, vendor };
}

/** Starts `task` on `target` with `provider`, as the app does (`run_create`): the run's id. */
async function startRun(page: Page, target: string, provider: string, task: string): Promise<string> {
  const r = await page.request.post(`${salsaUrl()}/api/v1/runs`, { headers: { 'sec-fetch-site': 'same-origin' }, data: { target, provider, task } });
  expect(r.status(), await r.text()).toBe(201);
  return ((await r.json()) as { id: string }).id;
}

/** Run `id` as the API says it is now. */
async function runOf(page: Page, id: string): Promise<{ state: string; answer: string | null; summary: string | null }> {
  const r = await page.request.get(`${salsaUrl()}/api/v1/runs`);
  const items = ((await r.json()) as { items: { id: string; state: string; answer: string | null; summary: string | null }[] }).items;
  const run = items.find((x) => x.id === id);
  if (run === undefined) throw new Error(`no run ${id}`);
  return run;
}

function row(page: Page, id: string): Locator {
  return page.locator(`[data-testid="app-runs-run"][data-run="${id}"]`);
}

test('a run that answers in words: its card and home show the answer, Mark done ends it done with it, and its ended card says what it did @app', async ({ browser }) => {
  test.setTimeout(180_000);
  const page = await pageFor(browser);
  const first = sshTarget();
  const second = sshTarget();
  const a = await providerFor(page, ANSWERS(ANSWER));
  const b = await providerFor(page, ANSWERS(LONG));
  await onlyRunsOn(page, new Set([first, second]), new Set([a.name, b.name]));
  const one = await startRun(page, first, a.name, 'Find the kernel version and count /etc');
  const two = await startRun(page, second, b.name, 'Run hostname and uptime');
  await expect.poll(async () => [(await runOf(page, one)).state, (await runOf(page, two)).state], { timeout: 30_000 }).toEqual(['asking', 'asking']);

  // Runs: the card says it answered, and shows the answer as plain text, with a field for
  // the reply, Steps and Mark done.
  await page.goto(appUrl('runs'));
  const card = row(page, one);
  await expect(card).toBeVisible({ timeout: 15_000 });
  await expect(page.getByTestId('app-runs-needs').getByTestId('app-runs-run')).toHaveCount(2);
  await expect(card.getByTestId('app-runs-run-state')).toHaveText('It answered, and waits for you: reply, or mark the task done.');
  await expect(card.getByTestId('app-runs-run-said')).toHaveText(`It said: ${PLAIN}`);
  await expect(card.getByTestId('app-runs-run-open')).toHaveText('Steps');
  await expect(card.getByTestId('app-run-reply')).toHaveAccessibleName(`Your reply to the run “Find the kernel version and count…” on ${first}`);
  const done = card.getByTestId('app-runs-run-done');
  await expect(done).toHaveText('That’s all: mark done');
  await expect(done).toHaveAccessibleName(`That’s all: mark done. Ends the run “Find the kernel version and count…” on ${first} with its answer`);
  // It is beside Send; on a phone too, both under the field, and neither reaches past the row.
  const send = card.getByTestId('app-run-reply-send');
  const boxes = async () => Promise.all([send, done, card, card.getByTestId('app-run-reply')].map(async (l) => (await l.boundingBox())!));
  const [sendAt, doneAt] = await boxes();
  expect(doneAt!.x).toBeGreaterThan(sendAt!.x + sendAt!.width);
  expect(Math.abs(doneAt!.y - sendAt!.y)).toBeLessThan(2);
  const size = page.viewportSize()!;
  await page.setViewportSize({ width: 390, height: 844 });
  // The shell takes a phone's layout a moment after the window does its width: measured before,
  // the four are of two layouts.
  await expect(page.getByTestId('app-shell')).toHaveAttribute('data-layout', 'phone');
  const [sendBelow, doneBelow, card390, field390] = await boxes();
  expect(Math.abs(doneBelow!.y - sendBelow!.y)).toBeLessThan(2);
  expect(sendBelow!.y).toBeGreaterThan(field390!.y + field390!.height - 1);
  for (const b of [sendBelow!, doneBelow!]) expect(b.x + b.width).toBeLessThanOrEqual(card390!.x + card390!.width);
  await page.setViewportSize(size);
  // A long answer is its first lines: the card stays a card.
  const long = row(page, two).getByTestId('app-runs-run-said');
  await expect(long).toContainText('It said: Its hostname is box.');
  // The choices it asks for are in sight, over the reply; the lines after the fourteenth are hidden,
  // not drawn over what follows.
  expect(await long.evaluate((e) => e.clientHeight / parseFloat(getComputedStyle(e).lineHeight))).toBeGreaterThan(13);
  expect(await long.evaluate((e) => e.scrollHeight > e.clientHeight + 2)).toBe(true);
  const found: string[] = [];
  for (const v of await axeViolations(page)) found.push(`light: ${v}`);

  // Mark done, from the keyboard: the run ends done, said in the status, and the focus stays on the
  // card, now an ended one that says what it did.
  await done.focus();
  await page.keyboard.press('Enter');
  await expect(page.getByTestId('app-runs-status')).toHaveText(`Marked the run “Find the kernel version and count…” on ${first} done.`, { timeout: 15_000 });
  await expect(card.getByTestId('app-runs-run-task')).toBeFocused();
  await expect(card.getByTestId('app-runs-run-done')).toHaveCount(0);
  expect(await runOf(page, one)).toEqual(expect.objectContaining({ state: 'done', answer: null, summary: ANSWER }));
  await page.locator('main h1').hover();
  await page.locator('main h1').focus();
  const ended = page.getByTestId('app-runs-ended').locator(`[data-run="${one}"]`);
  await expect(ended.getByTestId('app-runs-run-state')).toHaveText('Done.');
  await expect(ended.getByTestId('app-runs-run-summary')).toHaveText(PLAIN);
  // The model was asked once: the end was the person's, not another turn.
  expect(vendorRequests(a.vendor)).toHaveLength(2);

  // Home's Needs you: the other run's answer, and Mark done there.
  await page.goto(appUrl());
  const need = page.locator(`[data-testid="app-home-needs"] [data-testid="app-runs-run"][data-run="${two}"]`);
  await expect(need).toBeVisible({ timeout: 15_000 });
  await expect(need.getByTestId('app-runs-run-said')).toContainText('It said: Its hostname is box.');
  await expect(need.getByTestId('app-runs-run-open')).toHaveText('Steps');
  await expect(need.getByTestId('app-run-reply')).toHaveAccessibleName(`Your reply to the run “Run hostname and uptime” on ${second}`);
  await need.getByTestId('app-runs-run-done').click();
  await expect(page.getByTestId('app-home-now-status')).toHaveText(`Marked the run “Run hostname and uptime” on ${second} done.`, { timeout: 15_000 });
  // The row stays while the person is on it.
  await page.locator('main h1').focus();
  await page.locator('main h1').hover();
  await expect(need).toHaveCount(0, { timeout: 15_000 });
  await expect(page.getByTestId('app-home-needs-empty')).toBeVisible();
  expect(await runOf(page, two)).toEqual(expect.objectContaining({ state: 'done', summary: expect.stringContaining('Its hostname is **box**.') }));

  // The dark theme's axe, on a card with an answer and an ended one with its summary.
  const dark = await pageFor(browser, 'dark');
  const three = sshTarget();
  const c = await providerFor(dark, ANSWERS(ANSWER));
  await onlyRunsOn(dark, new Set([first, three]), new Set([a.name, c.name]));
  const asking = await startRun(dark, three, c.name, 'Find the kernel version');
  await expect.poll(async () => (await runOf(dark, asking)).state, { timeout: 30_000 }).toBe('asking');
  await dark.goto(appUrl('runs'));
  await expect(row(dark, asking).getByTestId('app-runs-run-said')).toBeVisible({ timeout: 15_000 });
  await expect(row(dark, one).getByTestId('app-runs-run-summary')).toBeVisible();
  for (const v of await axeViolations(dark)) found.push(`dark: ${v}`);
  expect(found).toEqual([]);
});

test("the agent panel draws a model's Markdown, and never its HTML; an ended run's summary too @app", async ({ browser }) => {
  test.setTimeout(150_000);
  const page = await pageFor(browser);
  const target = sshTarget();
  const md = [
    '## Result',
    '',
    `The kernel is **7.0.0-38-generic**. See [the notes](https://example.com/notes).`,
    '',
    '- `/etc` holds *212* entries',
    '- <img src=x onerror="window.__salsaXss=1"><b>not bold</b>',
    '',
    '```',
    'uname -r',
    '```',
  ].join('\n');
  const p = await providerFor(page, ANSWERS(md));
  await onlyRunsOn(page, new Set([target]), new Set([p.name]));
  const id = await startRun(page, target, p.name, 'Find the kernel version');
  await expect.poll(async () => (await runOf(page, id)).state, { timeout: 30_000 }).toBe('asking');

  // Reply from the Runs view opens the run's agent panel.
  await page.goto(appUrl('runs'));
  await row(page, id).getByTestId('app-runs-run-open').click();
  const agent = panel(page, target).getByTestId('app-agent-panel');
  const said = agent.getByTestId('salsa-agent-step-model').last();
  await expect(said).toContainText('The kernel is 7.0.0-38-generic.', { timeout: 30_000 });
  await expect(said.locator('strong')).toHaveText(['Result', '7.0.0-38-generic']);
  await expect(said.locator('li')).toHaveCount(2);
  await expect(said.locator('li code')).toHaveText('/etc');
  await expect(said.locator('li em')).toHaveText('212');
  await expect(said.locator('pre code')).toHaveText('uname -r');
  const link = said.getByRole('link', { name: 'the notes' });
  await expect(link).toHaveAttribute('href', 'https://example.com/notes');
  await expect(link).toHaveAttribute('target', '_blank');
  await expect(link).toHaveAttribute('rel', 'noopener noreferrer');
  // Its HTML is text: no element of it, and nothing of it ran.
  await expect(said.locator('img, b')).toHaveCount(0);
  await expect(said.locator('li').last()).toHaveText('<img src=x onerror="window.__salsaXss=1"><b>not bold</b>');
  expect(await page.evaluate(() => (window as { __salsaXss?: number }).__salsaXss)).toBeUndefined();
  // No Markdown mark is left as typed.
  expect(await said.textContent()).not.toMatch(/\*\*|`|##/);

  // Ended done from the API, as Mark done does: the panel's end is the answer, which the step
  // before it said, so the end says it no second time.
  const r = await page.request.post(`${salsaUrl()}/api/v1/runs/${id}/done`, { headers: { 'sec-fetch-site': 'same-origin' } });
  expect(r.status(), await r.text()).toBe(200);
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('Done.', { timeout: 15_000 });
  const end = agent.getByTestId('salsa-agent-step-ended');
  await expect(end).toHaveText('Ended');
  await expect(agent.getByTestId('salsa-agent-steps').locator('strong')).toHaveText(['Result', '7.0.0-38-generic']);
});

test('two runs on one target, both waiting with an answer: Runs and home name each one’s reply field, Steps, Mark done and Stop by its task @app', async ({ browser }) => {
  test.setTimeout(120_000);
  const page = await pageFor(browser);
  const target = sshTarget();
  const a = await providerFor(page, ANSWERS(ANSWER));
  const b = await providerFor(page, ANSWERS('Its hostname is **box**.'));
  await onlyRunsOn(page, new Set([target]), new Set([a.name, b.name]));
  // The first is cut to its first six words; the second is whole.
  const one = await startRun(page, target, a.name, 'Find the kernel version and count the entries of /etc');
  const two = await startRun(page, target, b.name, 'Run hostname');
  await expect.poll(async () => [(await runOf(page, one)).state, (await runOf(page, two)).state], { timeout: 30_000 }).toEqual(['asking', 'asking']);
  const words = { [one]: '“Find the kernel version and count…”', [two]: '“Run hostname”' };

  // Runs: each card's controls are named by its run's task, as well as the target.
  await page.goto(appUrl('runs'));
  await expect(page.getByTestId('app-runs-needs').getByTestId('app-runs-run')).toHaveCount(2, { timeout: 15_000 });
  for (const id of [one, two]) {
    const card = row(page, id);
    await expect(card.getByTestId('app-runs-run-open')).toHaveAccessibleName(`Steps of the run ${words[id]} on ${target}, in its agent panel`);
    await expect(card.getByTestId('app-run-reply')).toHaveAccessibleName(`Your reply to the run ${words[id]} on ${target}`);
    await expect(card.getByTestId('app-runs-run-done')).toHaveAccessibleName(`That’s all: mark done. Ends the run ${words[id]} on ${target} with its answer`);
    await expect(card.getByTestId('app-runs-run-stop')).toHaveAccessibleName(`Stop the run ${words[id]} on ${target}`);
  }
  // A screen reader's list of links tells the two apart.
  await expect(page.getByRole('link', { name: `Steps of the run ${words[one]} on ${target}, in its agent panel`, exact: true })).toHaveCount(1);
  await expect(page.getByRole('link', { name: `Steps of the run ${words[two]} on ${target}, in its agent panel`, exact: true })).toHaveCount(1);

  // Home's Needs you: the same names.
  await page.goto(appUrl());
  for (const id of [one, two]) {
    const need = page.locator(`[data-testid="app-home-needs"] [data-testid="app-runs-run"][data-run="${id}"]`);
    await expect(need.getByTestId('app-runs-run-open')).toHaveAccessibleName(`Steps of the run ${words[id]} on ${target}, in its agent panel`, { timeout: 15_000 });
    await expect(need.getByTestId('app-runs-run-done')).toHaveAccessibleName(`That’s all: mark done. Ends the run ${words[id]} on ${target} with its answer`);
  }

  // Stopped from Runs: the status names which.
  await page.goto(appUrl('runs'));
  await row(page, two).getByTestId('app-runs-run-stop').click();
  await row(page, two).getByTestId('app-runs-run-stop').click();
  await expect(page.getByTestId('app-runs-status')).toHaveText(`Stopped the run ${words[two]} on ${target}.`, { timeout: 15_000 });
});

test('a run that waits for a reply is answered where it is listed: in Runs by keyboard, on home and in the Inbox, and a refused reply keeps its words @app', async ({ browser }) => {
  test.setTimeout(180_000);
  const page = await pageFor(browser);
  const made: { readonly target: string; readonly name: string; readonly vendor: Vendor }[] = [];
  for (let k = 0; k < 3; k++) made.push({ target: sshTarget(), ...(await providerFor(page, ['chat', 'Which file?', 'say', 'Done with it.', 'done'])) });
  await onlyRunsOn(page, new Set(made.map((m) => m.target)), new Set(made.map((m) => m.name)));
  const ids: string[] = [];
  for (const [k, m] of made.entries()) ids.push(await startRun(page, m.target, m.name, `Read a file, ${k}`));
  await expect.poll(() => Promise.all(ids.map(async (id) => (await runOf(page, id)).state)), { timeout: 30_000 }).toEqual(['asking', 'asking', 'asking']);
  const [one = '', two = '', three = ''] = ids;
  const sent = (k: number) => `Sent your reply to the run “Read a file, ${k}” on ${made[k]?.target}.`;

  // Runs, by keyboard: refused, the field says why and keeps the words; sent, the status says so
  // and the focus stays on the row, where the person was.
  await page.goto(appUrl('runs'));
  const card = row(page, one);
  const reply = card.getByTestId('app-run-reply');
  await reply.focus({ timeout: 15_000 });
  const refuse = `**/api/v1/runs/${one}/messages`;
  await page.route(refuse, (route) => route.fulfill({ status: 409, contentType: 'application/json', body: JSON.stringify({ error: { code: 'conflict', message: 'not now', retryable: false } }) }));
  await page.keyboard.type('notes.txt');
  await page.keyboard.press('Enter');
  await expect(reply).toHaveAccessibleDescription('The request failed (conflict).');
  await expect(reply).toHaveValue('notes.txt');
  await page.unroute(refuse);
  await reply.focus();
  await page.keyboard.press('Enter');
  await expect(page.getByTestId('app-runs-status')).toHaveText(sent(0), { timeout: 15_000 });
  await expect(card.getByTestId('app-runs-run-task')).toBeFocused();
  await expect.poll(async () => (await runOf(page, one)).state, { timeout: 30_000 }).toBe('done');
  const first = made[0]?.vendor;
  if (first === undefined) throw new Error('no vendor');
  expect(vendorRequests(first)[1]?.body.messages.at(-1)).toEqual({ role: 'user', content: [{ type: 'text', text: 'notes.txt' }] });

  // Home's Needs you, then the Inbox: the same field, and each says what became of the reply.
  await page.goto(appUrl());
  const need = page.locator(`[data-testid="app-home-needs"] [data-testid="app-runs-run"][data-run="${two}"]`);
  await need.getByTestId('app-run-reply').fill('todo.txt', { timeout: 15_000 });
  await need.getByTestId('app-run-reply-send').click();
  await expect(page.getByTestId('app-home-now-status')).toHaveText(sent(1), { timeout: 15_000 });
  // The row stays while the person is on it.
  await page.locator('main h1').focus();
  await page.locator('main h1').hover();
  await expect(need).toHaveCount(0, { timeout: 15_000 });
  await expect.poll(async () => (await runOf(page, two)).state, { timeout: 30_000 }).toBe('done');

  await page.goto(appUrl('inbox'));
  const asking = page.locator(`[data-testid="app-inbox-replies"] [data-testid="app-runs-run"][data-run="${three}"]`);
  await asking.getByTestId('app-run-reply').fill('plan.txt', { timeout: 15_000 });
  await asking.getByTestId('app-run-reply-send').click();
  await expect(page.getByTestId('app-inbox-replies-status')).toHaveText(sent(2), { timeout: 15_000 });
  await expect(asking).toHaveCount(0);
  await expect(page.locator('#app-inbox-replies-heading')).toBeFocused();
  await expect.poll(async () => (await runOf(page, three)).state, { timeout: 30_000 }).toBe('done');
});

test('two runs with tasks longer than a line need the person: the press after a reply is not lost, and home names each once it is done @app', async ({ browser }) => {
  test.setTimeout(180_000);
  const page = await pageFor(browser);
  const said = 'Deployed the shop to the test host, not the live one.';
  const provider = await providerFor(page, ['chat', 'Which branch?', 'say', said, 'done'], true);
  const on = [sshTarget(), sshTarget()];
  await onlyRunsOn(page, new Set(on), new Set([provider.name]));
  // Longer than a line of a row, as most tasks are.
  const task = (n: number) => `Deploy shop ${n}. ${'Ask me which branch before you build it, and say what you did. '.repeat(4)}`.trim();
  const ids: string[] = [];
  for (const [n, target] of on.entries()) {
    const id = await startRun(page, target, provider.name, task(n));
    await expect.poll(async () => (await runOf(page, id)).state, { timeout: 30_000 }).toBe('asking');
    ids.push(id);
  }
  // The newest is the first row; the other is under it.
  const [below, above] = ids as [string, string];
  await page.goto(appUrl());
  await expect(page.getByTestId('app-home-needs').getByTestId('app-runs-run')).toHaveCount(2, { timeout: 15_000 });

  // Answered from the keyboard, the first keeps its row, with the focus on its task.
  await row(page, above).getByRole('textbox').fill('main');
  await page.keyboard.press('Enter');
  const answered = row(page, above).getByTestId('app-runs-run-task');
  await expect(answered).toBeFocused();
  await expect(row(page, above).getByTestId('app-runs-run-pill')).toHaveText('Done', { timeout: 30_000 });

  // The press that takes the focus off it: nothing moves between the button's going down and up.
  const done = row(page, below).getByTestId('app-runs-run-done');
  await done.hover();
  const before = await done.boundingBox();
  await page.mouse.down();
  await expect(answered).not.toBeFocused();
  expect(await done.boundingBox()).toEqual(before);
  await page.mouse.up();
  await expect.poll(async () => (await runOf(page, below)).state, { timeout: 15_000 }).toBe('done');

  // Off the rows, both are named under Done with what the agent said, each a link to what came of it.
  await page.locator('main h1').focus();
  await page.locator('main h1').hover();
  await expect(page.getByTestId('app-home-done').locator('li')).toHaveCount(2, { timeout: 15_000 });
  const first = page.getByTestId('app-home-done').locator(`[data-run="${above}"]`);
  await expect(first.getByTestId('app-home-done-says')).toHaveText(said);
  expect(await withoutTestId(page), 'controls with no test id').toEqual([]);
  expect(await axeViolations(page)).toEqual([]);
  await first.getByRole('link').click();
  await expect(page).toHaveURL(new RegExp(`/app/recordings/[^/?]+\\?run=${above}$`));
});

test('a run answered from its row that ends done though its last change failed says so in the row it keeps, on one line @app', async ({ browser }) => {
  test.setTimeout(120_000);
  const page = await pageFor(browser);
  const provider = await providerFor(page, ['chat', 'Which branch?', 'shell', 'echo "no space left" >&2; exit 28', 'done'], true);
  const target = sshTarget();
  await onlyRunsOn(page, new Set([target]), new Set([provider.name]));
  const id = await startRun(page, target, provider.name, 'Deploy the shop');
  await expect.poll(async () => (await runOf(page, id)).state, { timeout: 30_000 }).toBe('asking');
  await page.goto(appUrl());
  await row(page, id).getByRole('textbox').fill('main', { timeout: 15_000 });
  await page.keyboard.press('Enter');
  await expect(row(page, id).getByTestId('app-runs-run-pill')).toHaveText('Unfinished', { timeout: 30_000 });
  // Still where the person answered it, in place of why it ended.
  const says = row(page, id).getByTestId('app-runs-run-state');
  await expect(says).toHaveText('Its last change failed: run echo "no space left" >&2; exit 28');
  await expect(says).toHaveAttribute('data-kept', '');
  await expect(says).toBeVisible();
  expect(await says.evaluate((e) => Math.round(e.clientHeight / parseFloat(getComputedStyle(e).lineHeight)))).toBe(1);
});

test('on a phone the bar says what waits for the person on every page, in a session too, and leads to it @app', async ({ browser }) => {
  test.setTimeout(120_000);
  const page = await pageFor(browser);
  await page.setViewportSize({ width: 390, height: 844 });
  const provider = await providerFor(page, ['chat', 'Which branch?', 'done'], true);
  const on = [sshTarget(), sshTarget()];
  await onlyRunsOn(page, new Set(on), new Set([provider.name]));
  await page.goto(appUrl('recordings'));
  const bar = page.getByTestId('app-nav-waits');
  await expect(page.getByTestId('app-nav-toggle')).toBeVisible();
  await expect(bar).toHaveCount(0);
  for (const target of on) {
    const id = await startRun(page, target, provider.name, `Deploy the shop on ${target}`);
    await expect.poll(async () => (await runOf(page, id)).state, { timeout: 30_000 }).toBe('asking');
  }
  await expect(bar).toHaveText('2 runs need you', { timeout: 15_000 });
  await expect(bar).toBeInViewport({ ratio: 1 });
  expect(await axeViolations(page)).toEqual([]);

  // In a session, whose own bar names the next of them, from its beginning.
  await page.goto(appUrl(`targets/${on[0]}`));
  await expect(panel(page, on[0]!).getByTestId('app-session-next')).toBeInViewport({ ratio: 1, timeout: 30_000 });
  await expect(bar).toBeInViewport({ ratio: 1 });
  expect(await axeViolations(page)).toEqual([]);

  // Pressed, it leads to them, and from further down home back to its top.
  await bar.click();
  await expect(page.getByTestId('app-home-needs').getByTestId('app-runs-run')).toHaveCount(2, { timeout: 15_000 });
  await page.evaluate(() => scrollTo(0, 300));
  await expect.poll(() => page.evaluate(() => scrollY)).toBeGreaterThan(0);
  await bar.click();
  await expect.poll(() => page.evaluate(() => scrollY)).toBe(0);
  // Beside the page, the navigation's own counts say it.
  await page.setViewportSize({ width: 1280, height: 800 });
  await expect(bar).toHaveCount(0);
});

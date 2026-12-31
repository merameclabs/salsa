// The elements beyond the viewer: the plain example's second page
// (web/examples/plain/elements.html) draws the targets, the recordings, the confirmations inbox and
// the agent with <salsa-targets>, <salsa-recordings>, <salsa-confirmations> and <salsa-agent>, each
// fed by the page's backend, so the backend stays the only caller of Salsa's API. Global setup
// serves the example as the main server's dev principal.
//
// The suite runs three times over on several workers against one server: each test's provider and
// desktop are its own, and it finds its run's confirmation by its id.

import { existsSync, readFileSync, rmSync } from 'node:fs';
import { randomBytes } from 'node:crypto';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { type Locator, type Page, expect, test } from '@playwright/test';

import { axeViolations, sessionLines } from './app-helpers.ts';
import { type Desktop, desktopFor, env } from './desktop-helpers.ts';
import { type Vendor, providerName, removeProvider, setUpProvider, startVendor, vendorRequests } from './app-runs-helpers.ts';

const page_ = () => `${env('SALSA_EMBED_HOST_URL')}elements`;

let desktops: Desktop[] = [];
let vendors: Vendor[] = [];
let providers: string[] = [];
const files: string[] = [];
test.afterEach(async ({ page }) => {
  await Promise.all(desktops.map((d) => d.done()));
  for (const v of vendors) v.stop();
  for (const p of providers) await removeProvider(page, p);
  for (const f of files.splice(0)) rmSync(f, { force: true, recursive: true });
  desktops = [];
  vendors = [];
  providers = [];
});

test.use({ viewport: { width: 1400, height: 1700 } });

/** The agent element's run, as it last read it. */
async function agentRun(agent: Locator): Promise<{ id: string; state: string; waiting: string | null } | null> {
  return agent.evaluate((e) => (e as any).current);
}

/** Starts `task` on `target` with provider `name` in the page's <salsa-agent>. */
async function startRun(page: Page, target: string, name: string, task: string): Promise<Locator> {
  const agent = page.getByTestId('els-agent');
  await page.getByTestId('els-agent-target').selectOption(target);
  await expect(agent.getByTestId('salsa-agent-task')).toBeVisible();
  // The task shows once the providers are read. The provider is chosen when there is a choice (the
  // other tests' providers are the principal's too); with one alone the element offers none, and
  // the choice isn't in its tree.
  const provider = agent.getByTestId('salsa-agent-provider');
  if (await provider.isVisible()) {
    await expect(provider.locator(`option[value="${name}"]`)).toHaveCount(1);
    await provider.selectOption(name);
  } else {
    await expect(provider).toHaveCount(0);
  }
  await agent.getByTestId('salsa-agent-task').fill(task);
  await agent.getByTestId('salsa-agent-start').click();
  await expect.poll(async () => (await agentRun(agent))?.id ?? '', { timeout: 15_000 }).toMatch(/^ru-[0-9a-f]{24}$/);
  return agent;
}

/** Waits for `element` (a list element) to read its source again `times` times, calling its
 * `refresh()` first when `refresh` is set: each answer is a new `items` array. */
async function readAgain(element: Locator, refresh: boolean, times = 1): Promise<void> {
  for (let i = 0; i < times; i += 1) {
    await element.evaluate((e, call) => {
      (window as any).__salsaItems = (e as any).items;
      if (call) (e as any).refresh();
    }, refresh && i === 0);
    await expect.poll(() => element.evaluate((e) => (e as any).items !== (window as any).__salsaItems), { timeout: 15_000 }).toBe(true);
  }
}

test('the elements list the targets, search them, open one, and play the recording of what was typed in it @embed', async ({ page }) => {
  test.setTimeout(90_000);
  const desk = await desktopFor(env('SALSA_E2E_STATE'));
  desktops.push(desk);
  await page.goto(page_());
  const targets = page.getByTestId('els-targets');
  // The targets the backend offers, each with its kind and its host (muted, as the kind is);
  // one it doesn't offer isn't listed.
  await expect(targets.getByTestId('salsa-target-dev-ssh')).toContainText('SSH');
  const host = targets.getByTestId('salsa-target-dev-ssh').locator('[part="target-host"]');
  await expect(host).toHaveText('127.0.0.1');
  const colour = (part: string) => targets.getByTestId('salsa-target-dev-ssh').locator(`[part="${part}"]`).evaluate((e) => getComputedStyle(e).color);
  expect(await colour('target-host')).toBe(await colour('target-kind'));
  expect(await colour('target-host')).not.toBe(await colour('target-name'));
  await expect(targets.getByTestId(`salsa-target-${desk.target}`)).toContainText('VNC');
  await expect(targets.getByTestId('salsa-target-lab-ssh')).toHaveCount(0);
  await expect(targets.getByTestId('salsa-targets-count')).toHaveText(/^\d+ targets? shown$/);
  // The search asks the source again: only what matches.
  await targets.getByTestId('salsa-targets-search').fill(desk.target);
  await expect(targets.getByTestId('salsa-targets-list').getByRole('listitem')).toHaveCount(1);
  await expect(targets.getByTestId('salsa-targets-count')).toHaveText('1 target shown');
  await targets.getByTestId('salsa-targets-search').fill(`${desk.target}-none`);
  await expect(targets.getByTestId('salsa-targets-none-match')).toHaveText(`No target matches “${desk.target}-none”.`);
  await targets.getByTestId('salsa-targets-search').fill('');
  await expect(targets.getByTestId('salsa-target-dev-ssh')).toBeVisible();
  // A target with the focus keeps it when the host lists them again (refresh(), on a timer, say).
  await targets.getByTestId(`salsa-target-${desk.target}`).focus();
  await readAgain(targets, true);
  await expect(targets.getByTestId(`salsa-target-${desk.target}`)).toBeFocused();
  // And when what it shows changes: a host that gives links makes each target a link in place of its
  // button, and the focus goes with it; without them, a button again.
  const focusedTarget = targets.getByTestId(`salsa-target-${desk.target}`);
  await targets.evaluate((e) => ((e as any).link = (t: { name: string }) => `#target-${t.name}`));
  await expect(focusedTarget).toHaveAttribute('href', `#target-${desk.target}`);
  await expect(focusedTarget).toBeFocused();
  await targets.evaluate((e) => ((e as any).link = null));
  await expect(focusedTarget).toHaveAttribute('type', 'button');
  await expect(focusedTarget).toBeFocused();

  // Its salsa-open event opens dev-ssh in the page's terminal.
  await targets.getByTestId('salsa-target-dev-ssh').click();
  const terminal = page.getByTestId('els-terminal');
  await expect.poll(() => terminal.evaluate((e) => (e as any).status.status), { timeout: 15_000 }).toBe('open');
  const session = (await terminal.evaluate((e) => (e as any).status.session)) as string;
  const word = `els-${randomBytes(4).toString('hex')}`;
  const file = path.join(tmpdir(), `salsa-${word}`);
  files.push(file);
  await terminal.click();
  await page.keyboard.type(`printf '%s-%s\\n' ${word} played | tee ${file}`);
  await page.keyboard.press('Enter');
  await expect.poll(() => (existsSync(file) ? readFileSync(file, 'utf8').trim() : null), { timeout: 10_000 }).toBe(`${word}-played`);
  await expect.poll(() => sessionLines(page, session), { timeout: 10_000 }).toContain(`${word}-played`);

  // Its recording is listed while it is live, and opening it plays it in the <salsa-player> the
  // list's `player` names.
  const recordings = page.getByTestId('els-recordings');
  const open = recordings.getByTestId(`salsa-recording-${session}`);
  const row = recordings.getByRole('row').filter({ has: page.getByTestId(`salsa-recording-${session}`) });
  await expect(async () => {
    await page.getByTestId('els-recordings-refresh').click();
    await expect(open).toBeVisible({ timeout: 1_000 });
  }).toPass({ timeout: 15_000 });
  await expect(row).toContainText('Live');
  await expect(recordings.getByTestId('salsa-recordings-count')).toHaveText(/^\d+ recordings? shown$/);
  // So does a recording's, also when its own row changes (Live, then Complete once the session is
  // closed): the keyboard opens it after the list was read again.
  await open.focus();
  await readAgain(recordings, true);
  await expect(open).toBeFocused();
  await terminal.evaluate((e) => (e as any).close());
  await expect(async () => {
    await readAgain(recordings, true);
    await expect(row).toContainText('Complete', { timeout: 1_000 });
  }).toPass({ timeout: 15_000 });
  await expect(open).toBeFocused();
  await page.keyboard.press('Enter');
  const player = page.getByTestId('els-player');
  await expect.poll(() => player.evaluate((e) => (e as any).recording)).toBe(session);
  await expect
    .poll(() => player.evaluate((e) => ((e as any).screenText() ?? []).join('\n')), { timeout: 30_000 })
    .toContain(`${word}-played`);

  // A vnc target opens in the desktop.
  await targets.getByTestId(`salsa-target-${desk.target}`).click();
  await expect.poll(() => page.getByTestId('els-desktop').evaluate((e) => (e as any).status.status), { timeout: 15_000 }).toBe('open');
});

test('the agent element directs a run, the inbox decides what it waits for, and the run is followed again after a reload @embed', async ({ page }) => {
  test.setTimeout(150_000);
  const vendor = await startVendor();
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);
  await setUpProvider(page, name, vendor);
  // A prod desktop: the agent's act on it is held for a decision.
  const desk = await desktopFor(env('SALSA_E2E_STATE'), [], ['--tag', 'prod']);
  desktops.push(desk);

  await page.goto(page_());
  const agent = await startRun(page, desk.target, name, 'Type salsa in the window');
  await expect(agent.getByTestId('salsa-agent-run-task')).toHaveText(`${name} · ${desk.target}`);
  await expect(agent.getByTestId('salsa-agent-run-task')).toHaveAttribute('title', `On ${name} (claude-opus-5-5): Type salsa in the window`);
  await expect(agent.getByTestId('salsa-agent-step-started')).toContainText('Type salsa in the window');
  // While a run is followed, there is no task form: one run at a time.
  await expect(agent.getByTestId('salsa-agent-task')).toBeHidden();
  await expect(agent.getByTestId('salsa-agent-stop')).toBeVisible();

  // It waits: the agent shows Confirm in place, and the inbox lists the same confirmation.
  await expect.poll(async () => (await agentRun(agent))?.state, { timeout: 30_000 }).toBe('waiting');
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('Waiting for you to confirm an action.');
  await expect(agent.getByTestId('salsa-agent-confirm')).toBeVisible();
  const approval = (await agentRun(agent))!.waiting!;
  expect(approval).toMatch(/^ap-/);

  // A reload follows the same run again, from its first event (the tab kept its id).
  await page.reload();
  await expect.poll(async () => (await agentRun(agent))?.state, { timeout: 15_000 }).toBe('waiting');
  await expect(agent.getByTestId('salsa-agent-step-started')).toHaveCount(1);
  await expect(agent.getByTestId('salsa-agent-confirm')).toBeVisible();

  const inbox = page.getByTestId('els-confirmations');
  const held = inbox.getByTestId(`salsa-confirmation-${approval}`);
  await expect(held).toBeVisible({ timeout: 15_000 });
  await expect(held).toContainText(desk.target);
  // Decided from the inbox by the keyboard: the focus on Confirm stays while the inbox reads again
  // (its interval, and the page's refresh() on the agent's events), and Enter confirms it. It goes
  // from the inbox, and the agent goes on to its end.
  await held.getByTestId('salsa-confirmation-confirm').focus();
  await readAgain(inbox, false, 2);
  await readAgain(inbox, true);
  await expect(held.getByTestId('salsa-confirmation-confirm')).toBeFocused();
  // Its words drawn again (a host's own, here) keep it too.
  await inbox.evaluate((e) => ((e as any).messages = { target: (t: string) => `Held on ${t}` }));
  await expect(held).toContainText(`Held on ${desk.target}`);
  await expect(held.getByTestId('salsa-confirmation-confirm')).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(held).toHaveCount(0, { timeout: 10_000 });
  await expect(agent.getByTestId('salsa-agent-step-decided')).toContainText('You confirmed it.', { timeout: 30_000 });
  await expect.poll(async () => (await agentRun(agent))?.state, { timeout: 30_000 }).toBe('done');
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('Done.');
  await expect(agent.getByTestId('salsa-agent-confirm')).toHaveCount(0);
  await expect(agent.getByTestId('salsa-agent-step-ended')).toHaveCount(1);

  // New task: the form again, and a reload follows nothing.
  await agent.getByTestId('salsa-agent-again').click();
  await expect(agent.getByTestId('salsa-agent-task')).toBeVisible();
  await expect(agent.getByTestId('salsa-agent-task')).toBeFocused();
  await page.reload();
  await expect(agent.getByTestId('salsa-agent-task')).toBeVisible();
  expect(await agentRun(agent)).toBeNull();
});

test('the agent element refuses an empty task, declines in place, and stops the run while its model thinks @embed', async ({ page }) => {
  test.setTimeout(150_000);
  // The vendor's second answer (after the decline) never comes.
  const vendor = await startVendor(undefined, ['1:/nonexistent/never']);
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);
  await setUpProvider(page, name, vendor);
  const desk = await desktopFor(env('SALSA_E2E_STATE'), [], ['--tag', 'prod']);
  desktops.push(desk);

  await page.goto(page_());
  // An empty task is refused in the form, by the element.
  const agent = page.getByTestId('els-agent');
  await page.getByTestId('els-agent-target').selectOption(desk.target);
  await agent.getByTestId('salsa-agent-start').click();
  await expect(agent.getByTestId('salsa-agent-task-error')).toHaveText('Say what the agent should do.');
  await expect(agent.getByTestId('salsa-agent-task')).toHaveAttribute('aria-invalid', 'true');

  await startRun(page, desk.target, name, 'Type salsa in the window');
  await expect.poll(async () => (await agentRun(agent))?.state, { timeout: 30_000 }).toBe('waiting');
  await agent.getByTestId('salsa-agent-decline').click();
  await expect(agent.getByTestId('salsa-agent-step-decided')).toContainText('You declined it.', { timeout: 30_000 });
  await expect(agent.getByTestId('salsa-agent-confirm')).toHaveCount(0);
  // The model is asked again, and its answer never comes: Stop ends the run.
  await expect.poll(() => vendorRequests(vendor).length, { timeout: 30_000 }).toBe(2);
  await expect.poll(async () => (await agentRun(agent))?.state, { timeout: 15_000 }).toBe('running');
  await agent.getByTestId('salsa-agent-stop').click();
  await expect.poll(async () => (await agentRun(agent))?.state, { timeout: 15_000 }).toBe('stopped');
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('Stopped.');
  await expect(agent.getByTestId('salsa-agent-step-ended')).toContainText('Stopped by you');
  await expect(agent.getByTestId('salsa-agent-stop')).toBeHidden();
  await expect(agent.getByTestId('salsa-agent-again')).toBeVisible();
});

test('the agent element replies to a run that asks and wakes one that sleeps, through the page’s backend @embed', async ({ page }) => {
  // The example's source has `message` (the backend's
  // POST /api/runs/ID/messages, run_message) and `wake` (POST /api/runs/ID/wake, run_wake). The
  // model asks; the person's reply is its next turn; then it waits for a change, and Wake makes it
  // look now, and it ends.
  test.setTimeout(150_000);
  const question = 'Which word should I type in the window?';
  const what = 'the build window';
  const vendor = await startVendor(['chat', question, 'say', 'I wait for it.', 'wait_for', what, 'with', 'check_every', '2', 'with', 'until', '600', 'say', 'It came.', 'done']);
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);
  await setUpProvider(page, name, vendor);
  const desk = await desktopFor(env('SALSA_E2E_STATE'));
  desktops.push(desk);

  await page.goto(page_());
  const agent = await startRun(page, desk.target, name, 'Type a word in the window');
  const steps = agent.getByTestId('salsa-agent-steps');
  const status = agent.getByTestId('salsa-agent-status');
  // It asks, and waits for the reply: the box is the reply's.
  await expect(steps.getByTestId('salsa-agent-step-model')).toHaveText(`It said: ${question}`, { timeout: 30_000 });
  await expect(status).toHaveText('Waiting for your reply.', { timeout: 30_000 });
  const box = agent.getByLabel('Your reply to the agent');
  await expect(box).toBeVisible();
  await box.fill('chat');
  await box.press('Enter');
  await expect(steps.getByTestId('salsa-agent-step-message')).toHaveText('You said: chat', { timeout: 15_000 });
  await expect(box).toHaveCount(0);
  // The model's next turn has the reply, after its question.
  await expect.poll(() => vendorRequests(vendor).length, { timeout: 30_000 }).toBe(2);
  expect(vendorRequests(vendor)[1]?.body.messages.at(-1)).toEqual({ role: 'user', content: [{ type: 'text', text: 'chat' }] });

  // It sleeps: Wake, through the backend, and it looks now; then it ends.
  await expect(steps.getByTestId('salsa-agent-step-sleeping')).toHaveText(`It waits for: ${what}`, { timeout: 30_000 });
  const wake = agent.getByTestId('salsa-agent-wake');
  await expect(wake).toHaveText('Wake');
  expect(vendorRequests(vendor)).toHaveLength(2);
  await wake.click();
  await expect(steps.getByTestId('salsa-agent-step-woke')).toHaveText('Woke: You woke it: the agent looks now.', { timeout: 30_000 });
  await expect(status).toHaveText('Done.', { timeout: 30_000 });
  expect(vendorRequests(vendor)).toHaveLength(3);
  await expect(wake).toHaveCount(0);
  await expect(agent.getByTestId('salsa-agent-message-form')).toHaveCount(0);

  // The backend says the words and the wake only to the principal's runs on its targets.
  const none = `ru-${'0'.repeat(24)}`;
  const refused = await page.evaluate(async (id) => {
    const post = (path: string, body: unknown) => fetch(path, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) }).then(async (r) => [r.status, (await r.json()).error.code]);
    return [await post(`/api/runs/${id}/messages`, { text: 'hello' }), await post(`/api/runs/${id}/wake`, {}), await post(`/api/runs/${id}/messages`, { words: 'hello' })];
  }, none);
  expect(refused).toEqual([
    [404, 'not_found'],
    [404, 'not_found'],
    [400, 'invalid_request'],
  ]);
});

test('the inbox element lists a run that asks and one that sleeps, and opens each in the agent element, where the person replies or wakes it @embed', async ({ page }) => {
  // The backend's /api/confirmations lists the runs that
  // wait for the person's words (run_list's `asking` and `sleeping`), and the inbox's Reply and Open
  // call the page's `open`, which follows the run in <salsa-agent>. Both runs are started by the
  // backend, not in the element, as a run another tab or the backend started would be.
  test.setTimeout(150_000);
  const question = 'Which word should I type in the box?';
  const what = 'the nightly build';
  const asker = await startVendor(['chat', question, 'done']);
  const sleeper = await startVendor(['wait_for', what, 'with', 'check_every', '2', 'with', 'until', '600', 'done']);
  vendors.push(asker, sleeper);
  const [askerName, sleeperName] = [providerName(), providerName()];
  providers.push(askerName, sleeperName);
  await setUpProvider(page, askerName, asker);
  await setUpProvider(page, sleeperName, sleeper);
  const [deskA, deskB] = await Promise.all([desktopFor(env('SALSA_E2E_STATE')), desktopFor(env('SALSA_E2E_STATE'))]);
  desktops.push(deskA, deskB);

  await page.goto(page_());
  const start = (task: string, target: string, provider: string) =>
    page.evaluate(
      async (body) => {
        const r = await fetch('/api/runs', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) });
        return (await r.json()).id as string;
      },
      { task, target, provider },
    );
  const asking = await start('Type the word the person gives', deskA.target, askerName);
  const sleeping = await start('Wait for the nightly build', deskB.target, sleeperName);
  expect(asking).toMatch(/^ru-[0-9a-f]{24}$/);
  expect(sleeping).toMatch(/^ru-[0-9a-f]{24}$/);

  // Each is listed with what it is, its task and its words; the agent element follows neither.
  const inbox = page.getByTestId('els-confirmations');
  const agent = page.getByTestId('els-agent');
  const asks = inbox.getByTestId(`salsa-confirmation-${asking}`);
  const sleeps = inbox.getByTestId(`salsa-confirmation-${sleeping}`);
  await expect(asks.getByTestId('salsa-confirmation-kind')).toHaveText('Waiting for your reply', { timeout: 30_000 });
  await expect(asks.getByTestId('salsa-confirmation-task')).toHaveText('Task: Type the word the person gives');
  await expect(asks.getByTestId('salsa-confirmation-what')).toHaveText(question);
  await expect(asks).toContainText(`On ${deskA.target}`);
  await expect(asks.getByTestId('salsa-confirmation-confirm')).toHaveCount(0);
  await expect(sleeps.getByTestId('salsa-confirmation-kind')).toHaveText('Sleeping', { timeout: 30_000 });
  await expect(sleeps.getByTestId('salsa-confirmation-what')).toHaveText(what);
  await expect(sleeps).toContainText(/Until \d/);
  expect(await agentRun(agent)).toBeNull();

  // Reply: the agent follows the run that asks, on its target, with the focus in the reply box.
  await asks.getByTestId('salsa-confirmation-open').focus();
  await expect(asks.getByTestId('salsa-confirmation-open')).toHaveText('Reply');
  await page.keyboard.press('Enter');
  await expect.poll(async () => (await agentRun(agent))?.id, { timeout: 15_000 }).toBe(asking);
  await expect(page.getByTestId('els-agent-target')).toHaveValue(deskA.target);
  const box = agent.getByLabel('Your reply to the agent');
  await expect(box).toBeFocused();
  await page.keyboard.type('chat');
  await page.keyboard.press('Enter');
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('Done.', { timeout: 30_000 });
  expect(vendorRequests(asker)[1]?.body.messages.at(-1)).toEqual({ role: 'user', content: [{ type: 'text', text: 'chat' }] });
  // It no longer waits: the inbox drops it at its next read; the sleeper stays.
  await expect(asks).toHaveCount(0, { timeout: 15_000 });
  await expect(sleeps).toBeVisible();

  // Open: the agent follows the run that sleeps, the focus on its steps, and Wake makes it look now.
  await expect(sleeps.getByTestId('salsa-confirmation-open')).toHaveText('Open');
  await sleeps.getByTestId('salsa-confirmation-open').click();
  await expect.poll(async () => (await agentRun(agent))?.id, { timeout: 15_000 }).toBe(sleeping);
  await expect(page.getByTestId('els-agent-target')).toHaveValue(deskB.target);
  await expect(agent.getByTestId('salsa-agent-log')).toBeFocused();
  expect(vendorRequests(sleeper)).toHaveLength(1);
  await agent.getByTestId('salsa-agent-wake').click();
  await expect(agent.getByTestId('salsa-agent-steps').getByTestId('salsa-agent-step-woke')).toHaveText('Woke: You woke it: the agent looks now.', { timeout: 30_000 });
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('Done.', { timeout: 30_000 });
  await expect(sleeps).toHaveCount(0, { timeout: 15_000 });
});

test('a held step decided elsewhere leaves the agent element’s focus in its log @embed', async ({ page }) => {
  test.setTimeout(150_000);
  const vendor = await startVendor(undefined, ['1:/nonexistent/never']);
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);
  await setUpProvider(page, name, vendor);
  const desk = await desktopFor(env('SALSA_E2E_STATE'), [], ['--tag', 'prod']);
  desktops.push(desk);

  await page.goto(page_());
  const agent = await startRun(page, desk.target, name, 'Type salsa in the window');
  await expect.poll(async () => (await agentRun(agent))?.state, { timeout: 30_000 }).toBe('waiting');
  const run = (await agentRun(agent))!;
  // The keyboard is on the agent's Confirm when the action is declined by another of the host's
  // pages (its backend, here): the Confirm goes with it, and the focus stays in the agent.
  await agent.getByTestId('salsa-agent-confirm').focus();
  const declined = await page.evaluate(
    ({ id, approval }) =>
      fetch(`/api/runs/${encodeURIComponent(id)}/confirmations/${encodeURIComponent(approval)}`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ decision: 'decline' }),
      }).then((r) => r.status),
    { id: run.id, approval: run.waiting! },
  );
  expect(declined).toBeLessThan(300);
  await expect(agent.getByTestId('salsa-agent-step-decided')).toContainText('declined', { timeout: 30_000 });
  await expect(agent.getByTestId('salsa-agent-confirm')).toHaveCount(0);
  await expect(agent.getByTestId('salsa-agent-log')).toBeFocused();
  await agent.getByTestId('salsa-agent-stop').click();
  await expect.poll(async () => (await agentRun(agent))?.state, { timeout: 15_000 }).toBe('stopped');
});

test('the agent element offers what its host gives it: a watch link, Take over, Pause and a message box; and says a run that is gone @embed', async ({ page }) => {
  // What Salsa's app builds its panel from. The example's
  // own source has the least (providers, start, events, stop, decide) and the run's words and wake
  // (message, wake), so the element shows the message box and none of the rest; the test then gives
  // it the rest, and a `message` of its own, as functions of its own.
  test.setTimeout(150_000);
  // The model never answers: the run goes on, its desktop's session open, until it is stopped.
  const vendor = await startVendor(undefined, ['0:/nonexistent/never']);
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);
  await setUpProvider(page, name, vendor);
  const desk = await desktopFor(env('SALSA_E2E_STATE'));
  desktops.push(desk);

  await page.goto(page_());
  await page.evaluate(() => {
    const w = window as any;
    w.__heard = { runs: [], kinds: [], took: null, leased: [], said: [] };
    const agent = document.querySelector('salsa-agent')!;
    agent.addEventListener('salsa-run', (e) => w.__heard.runs.push((e as CustomEvent).detail.run?.id ?? null));
    agent.addEventListener('salsa-events', (e) => w.__heard.kinds.push(...(e as CustomEvent).detail.events.map((x: { kind: string }) => x.kind)));
  });
  const heard = () => page.evaluate(() => (window as any).__heard as { runs: (string | null)[]; kinds: string[]; took: unknown; leased: unknown[]; said: unknown[] });
  const agent = await startRun(page, desk.target, name, 'Type salsa in the window');
  const session = agent.getByTestId('salsa-agent-step-session');
  await expect(session).toBeVisible({ timeout: 30_000 });
  const handle = (await session.locator('.text').textContent()) ?? '';
  expect(handle).toMatch(/^sh-[0-9a-f]{24}$/);

  // Each read's events are said, and what a person watches of the run is its desktop's session.
  expect((await heard()).kinds).toContain('session');
  expect(await agent.evaluate((e) => (e as any).watch)).toEqual({ id: handle, kind: 'desktop', session: handle });
  // With no `lease`, `link` or `takeOver`: no link and no lease; no Wake, since it doesn't sleep;
  // the message box, since the source has `message`.
  await expect(agent.getByTestId('salsa-agent-stop')).toBeVisible();
  await expect(agent.getByTestId('salsa-agent-message-form')).toBeVisible();
  for (const piece of ['watch', 'pause', 'take-over', 'hand-back', 'wake']) await expect(agent.getByTestId(`salsa-agent-${piece}`)).toHaveCount(0);

  // The host gives the rest: the pieces come, in the run already followed (its steps stay).
  await agent.evaluate((e) => {
    const el = e as any;
    const w = window as any;
    el.link = (watch: { id: string }) => `#watch-${watch.id}`;
    el.takeOver = (watch: unknown) => {
      w.__heard.took = watch;
    };
    el.source = {
      ...el.source,
      lease: async (handle: string, op: string) => {
        w.__heard.leased.push([handle, op]);
      },
      message: async (run: string, text: string) => {
        if (text === 'refuse me') throw new Error('Not that one.');
        w.__heard.said.push([run, text]);
      },
    };
  });
  await expect(agent.getByTestId('salsa-agent-watch')).toHaveAttribute('href', `#watch-${handle}`);
  await expect(agent.getByTestId('salsa-agent-watch')).toHaveText('Watch');
  await expect(session).toHaveCount(1);
  const run = (await agentRun(agent))!;
  // Take over is the host's function, with what there is to watch.
  await agent.getByTestId('salsa-agent-take-over').click();
  expect((await heard()).took).toEqual({ id: handle, kind: 'desktop', session: handle });
  // Pause asks the host's `lease` with the agent session's handle, and the focus goes to the steps.
  await agent.getByTestId('salsa-agent-pause').click();
  await expect.poll(async () => (await heard()).leased).toEqual([[handle, 'pause']]);
  await expect(agent.getByTestId('salsa-agent-log')).toBeFocused();
  // The message box: an empty one is refused in place, a rejection is said under it and what was
  // typed stays; Enter sends, and the box is empty for the next.
  const box = agent.getByTestId('salsa-agent-message');
  await expect(agent.getByLabel('Tell the agent what to change')).toBeVisible();
  await box.focus();
  await page.keyboard.press('Enter');
  await expect(agent.getByTestId('salsa-agent-message-error')).toHaveText('Write something to send.');
  await expect(box).toHaveAttribute('aria-invalid', 'true');
  await box.fill('refuse me');
  await expect(agent.getByTestId('salsa-agent-message-error')).toHaveCount(0);
  await page.keyboard.press('Enter');
  await expect(agent.getByTestId('salsa-agent-message-error')).toHaveText('Not that one.');
  await expect(box).toHaveValue('refuse me');
  await box.fill('Look again');
  await page.keyboard.press('Shift+Enter');
  await page.keyboard.type('please');
  await page.keyboard.press('Enter');
  await expect(box).toHaveValue('');
  await expect(box).toBeFocused();
  expect((await heard()).said).toEqual([[run.id, 'Look again\nplease']]);

  // Stopped, the run has nothing to watch, and takes no message.
  await agent.getByTestId('salsa-agent-stop').click();
  await expect.poll(async () => (await agentRun(agent))?.state, { timeout: 15_000 }).toBe('stopped');
  for (const piece of ['watch', 'pause', 'take-over', 'message-form', 'stop']) await expect(agent.getByTestId(`salsa-agent-${piece}`)).toHaveCount(0);
  expect(await agent.evaluate((e) => (e as any).watch)).toBeNull();
  await expect(agent.getByTestId('salsa-agent-log')).toBeFocused();

  // A run the backend doesn't have (the id a host kept, of a run long gone): the element says why,
  // shows the task again, and tells the host there is none, so it forgets the id.
  const before = (await heard()).runs.length;
  await agent.evaluate((e) => {
    (e as any).run = `ru-${'0'.repeat(24)}`;
  });
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText(`no run ru-${'0'.repeat(24)} of yours`);
  await expect(agent.getByTestId('salsa-agent-task')).toBeVisible();
  await expect(agent.getByTestId('salsa-agent-steps')).toHaveCount(0);
  expect(await agent.getAttribute('run')).toBeNull();
  expect((await heard()).runs.slice(before)).toEqual([null]);
  // focus() is the task's while there is no run.
  await agent.evaluate((e) => (e as HTMLElement).focus());
  await expect(agent.getByTestId('salsa-agent-task')).toBeFocused();
});

/** Puts a `<salsa-agent>` on the page with a source of the test's own (`window.__own`): `refuse`
 * makes its next start reject (with a `field` or `inputs`, or neither), `providers` is what it
 * lists, and `__ownPage(run, events)` answers its read of the run's events with them. Its source
 * has no `skills` until `__ownSkills()` gives it one, which lists `skills` (and rejects while
 * `skillsFail`); while `skillsHeld`, its reads wait for `__ownSkillsGo()`. `window.__ownErrors` is
 * the page's `error` events since. */
async function ownAgent(page: Page): Promise<Locator> {
  await page.goto(page_());
  await page.evaluate(() => {
    const w = window as any;
    const own = (w.__own = {
      providers: [
        { name: 'first', model: 'm-1' },
        { name: 'second', model: 'm-2' },
      ],
      refuse: null as { message: string; field?: string; inputs?: Record<string, string> } | null,
      skills: [] as unknown[],
      skillsFail: false,
      skillsRead: 0,
      skillsHeld: false,
      skillsGo: [] as (() => void)[],
      started: [] as unknown[],
      run: null as Record<string, unknown> | null,
      pages: [] as { run: Record<string, unknown>; events: { seq: number }[] }[],
      give: null as (() => void) | null,
      seq: 0,
    });
    const el = document.createElement('salsa-agent') as any;
    el.dataset.testid = 'own-agent';
    el.setAttribute('target', 'box');
    el.style.height = '24rem';
    el.source = {
      providers: async () => ({ items: own.providers }),
      start: async (request: { task: string; target: string; provider?: string }) => {
        const refuse = own.refuse;
        own.refuse = null;
        if (refuse !== null) {
          const { message, ...more } = refuse;
          throw Object.assign(new Error(message), more);
        }
        own.started.push(request);
        own.run = { id: 'ru-own', task: request.task, target: request.target, provider: request.provider ?? 'first', model: 'm', state: 'running', waiting: null, tokens: 0, budget: 100 };
        return own.run;
      },
      events: (_id: string, after: number | null, signal: AbortSignal) =>
        new Promise((resolve, reject) => {
          const give = () => {
            const next = own.pages.shift();
            if (next === undefined) {
              own.give = give;
              return;
            }
            own.run = { ...own.run, ...next.run };
            resolve({ run: own.run, events: next.events, after: next.events.at(-1)?.seq ?? after ?? 0 });
          };
          signal.addEventListener('abort', () => reject(new DOMException('aborted', 'AbortError')));
          give();
        }),
      stop: async () => undefined,
      decide: async () => undefined,
      message: async () => undefined,
    };
    w.__ownPage = (run: Record<string, unknown>, events: [string, string, Record<string, unknown>?][]) => {
      own.pages.push({ run, events: events.map(([kind, text, detail]) => ({ seq: (own.seq += 1), kind, text, detail: detail ?? {} })) });
      const give = own.give;
      own.give = null;
      give?.();
    };
    w.__ownSkills = () => {
      el.source = {
        ...el.source,
        skills: async () => {
          own.skillsRead += 1;
          if (own.skillsHeld) await new Promise<void>((go) => own.skillsGo.push(go));
          if (own.skillsFail) throw new Error('No skills just now.');
          return { items: own.skills };
        },
      };
    };
    w.__ownSkillsGo = () => {
      own.skillsHeld = false;
      for (const go of own.skillsGo.splice(0)) go();
    };
    // What the page's scripts fail with (a ResizeObserver's loop is said here, not thrown).
    w.__ownErrors = [] as string[];
    window.addEventListener('error', (e) => w.__ownErrors.push(e.message));
    document.body.prepend(el);
  });
  return page.getByTestId('own-agent');
}

test('the agent element says a refused start where it belongs, puts the focus where the person acts, and keeps its steps at their end @embed', async ({ page }) => {
  // With a source of the test's own: what no backend of the
  // suite's refuses on demand.
  const agent = await ownAgent(page);
  const own = (set: Record<string, unknown>) => page.evaluate((s) => Object.assign((window as any).__own, s), set);
  const pageOf = (run: Record<string, unknown>, events: [string, string, Record<string, unknown>?][]) =>
    page.evaluate(([r, e]) => (window as any).__ownPage(r, e), [run, events] as const);
  const task = agent.getByTestId('salsa-agent-task');
  const provider = agent.getByTestId('salsa-agent-provider');
  const status = agent.getByTestId('salsa-agent-status');
  await expect(task).toBeVisible();
  await provider.selectOption('second');
  await task.fill('Print a word');

  // A refusal of the task is said on the task, which keeps what was typed.
  await own({ refuse: { message: 'Is too long.', field: 'task' } });
  await agent.getByTestId('salsa-agent-start').click();
  await expect(agent.getByTestId('salsa-agent-task-error')).toHaveText('Is too long.');
  await expect(task).toHaveAttribute('aria-invalid', 'true');
  await expect(task).toHaveValue('Print a word');
  await expect(status).toHaveText('');

  // A refusal of the provider (removed since the list was read) is said on the choice, which is
  // read again and offers what there is now; the task's refusal has gone with the new start.
  await own({ refuse: { message: 'No provider second that you may use.', field: 'provider' }, providers: [{ name: 'first', model: 'm-1' }, { name: 'third', model: 'm-3' }] });
  await agent.getByTestId('salsa-agent-start').click();
  await expect(agent.getByTestId('salsa-agent-provider-error')).toHaveText('No provider second that you may use.');
  await expect(provider).toHaveAttribute('aria-invalid', 'true');
  await expect(agent.getByTestId('salsa-agent-task-error')).toHaveCount(0);
  await expect(provider.locator('option')).toHaveText(['first (m-1)', 'third (m-3)']);
  await expect(provider).toHaveValue('first');

  // A refusal that is no field's is the status line's.
  await own({ refuse: { message: 'You have 16 runs going.' } });
  await provider.selectOption('third');
  await agent.getByTestId('salsa-agent-start').click();
  await expect(status).toHaveText('You have 16 runs going.');
  await expect(agent.getByTestId('salsa-agent-provider-error')).toHaveCount(0);
  await expect(task).toHaveValue('Print a word');

  // Started, on the provider chosen: the focus is on the steps. The run asks: the box is the
  // reply's, and focusRun() puts the focus in it.
  await agent.getByTestId('salsa-agent-start').click();
  await expect(agent.getByTestId('salsa-agent-log')).toBeFocused();
  expect(await page.evaluate(() => (window as any).__own.started)).toEqual([{ task: 'Print a word', target: 'box', provider: 'third' }]);
  // The tokens used are out of sight until three quarters of the budget are: then a line says them.
  const tokens = agent.getByTestId('salsa-agent-tokens');
  await expect(tokens).toHaveClass('unseen');
  await pageOf({ state: 'asking', tokens: 75 }, [['started', 'Print a word'], ['model', 'Which word?'], ['asking', '']]);
  await expect(status).toHaveText('Waiting for your reply.');
  await expect(tokens).toHaveText('75 of 100 tokens used');
  await expect(tokens).toHaveClass('help');
  await expect(agent.getByLabel('Your reply to the agent')).toBeVisible();
  await agent.evaluate((e) => (e as any).focusRun());
  await expect(agent.getByTestId('salsa-agent-message')).toBeFocused();

  // Its steps scroll in their own list, at its end as they come; hidden and shown again, at its
  // end still, with the steps that came meanwhile.
  const log = agent.getByTestId('salsa-agent-log');
  const fromEnd = () => log.evaluate((e) => Math.round(e.scrollHeight - e.scrollTop - e.clientHeight));
  const said = (from: number, count: number): [string, string][] => Array.from({ length: count }, (_, k) => ['model', `Look ${from + k}: the window is still drawing, so I look once more.`]);
  await pageOf({ state: 'running' }, said(1, 30));
  await expect(agent.getByTestId('salsa-agent-step-model')).toHaveCount(31);
  expect(await log.evaluate((e) => e.scrollHeight - e.clientHeight)).toBeGreaterThan(200);
  await expect.poll(fromEnd).toBeLessThanOrEqual(1);
  // Hidden for a frame or more (a tab left and come back to), or hidden and shown in one task with
  // nothing rendered between (a host's script): the browser tells the element of the first by its
  // list's size, and of the second not at all.
  const steps = agent.getByTestId('salsa-agent-step-model');
  const hiddenWhile = (events: [string, string][], how: 'frames' | 'one task' | 'one task, measured') =>
    agent.evaluate(
      async (e, [events, how]) => {
        const el = e as HTMLElement;
        const frames = () => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(() => done(null))));
        el.hidden = true;
        if (how === 'frames') await frames();
        // Drawn in microtasks: the source answers, the element draws and says `salsa-events`.
        const drawn = new Promise((done) => el.addEventListener('salsa-events', done, { once: true }));
        (window as any).__ownPage({ state: 'running' }, events);
        await drawn;
        if (how === 'frames') await frames();
        el.hidden = false;
        // A host that measures what it showed has the browser lay it out before the next frame.
        if (how === 'one task, measured') void el.offsetHeight;
        await frames();
      },
      [events, how] as const,
    );
  let count = 31;
  for (const how of ['frames', 'one task', 'one task, measured', 'frames'] as const) {
    await hiddenWhile(said(count, 10), how);
    count += 10;
    await expect(steps, how).toHaveCount(count);
    await expect(steps.last(), how).toBeInViewport({ ratio: 1 });
    expect(await fromEnd(), how).toBeLessThanOrEqual(1);
    // It follows still: the next step, drawn while it shows, is at its end too.
    await pageOf({ state: 'running' }, said(count, 1));
    count += 1;
    await expect(steps, how).toHaveCount(count);
    await expect.poll(fromEnd, how).toBeLessThanOrEqual(1);
  }
  // Scrolled back by the person, it stays where they are as a step comes.
  // (Once its scroll event has come: the element reads where the list is from it.)
  await log.evaluate(
    (e) =>
      new Promise((done) => {
        e.addEventListener('scroll', () => done(null), { once: true });
        e.scrollTop = 40;
      }),
  );
  expect(await fromEnd()).toBeGreaterThan(200);
  await pageOf({ state: 'running' }, said(count, 1));
  count += 1;
  await expect(steps).toHaveCount(count);
  expect(await log.evaluate((e) => e.scrollTop)).toBe(40);
  // Hidden and shown again, each way, it is still where they are, and stays there as a step comes.
  for (const how of ['frames', 'one task', 'one task, measured', 'frames'] as const) {
    await hiddenWhile(said(count, 1), how);
    count += 1;
    await expect(steps, how).toHaveCount(count);
    expect(await log.evaluate((e) => e.scrollTop), how).toBe(40);
    await pageOf({ state: 'running' }, said(count, 1));
    count += 1;
    await expect(steps, how).toHaveCount(count);
    expect(await log.evaluate((e) => e.scrollTop), how).toBe(40);
  }
  // Scrolled to its end by the person, it follows again.
  await log.evaluate(
    (e) =>
      new Promise((done) => {
        e.addEventListener('scroll', () => done(null), { once: true });
        e.scrollTop = e.scrollHeight;
      }),
  );
  await pageOf({ state: 'running' }, said(count, 1));
  count += 1;
  await expect(steps).toHaveCount(count);
  await expect.poll(fromEnd).toBeLessThanOrEqual(1);
  // Observing its list's size anew never became a loop of the observer's.
  expect(await page.evaluate(() => (window as any).__ownErrors)).toEqual([]);

  // The agent asks for a person: the status says so, and the step is Salsa's sentence for the
  // request's kind, then the agent's own words, as text.
  await pageOf({ state: 'running' }, [
    ['session', '', { handle: 'sh-own', desktop: true }],
    ['lease', 'Paused: the agent asks for a person.', { state: 'paused', request: { kind: 'login', reason: '<b>Sign in</b> for me' } }],
  ]);
  await expect(status).toHaveText('It asks for you.');
  const request = agent.getByTestId('salsa-agent-step-lease');
  await expect(request.locator('.label')).toHaveText('It asks you:');
  await expect(request.locator('.text')).toHaveText('The agent asks you to sign in.');
  await expect(request.getByTestId('salsa-agent-request-reason')).toHaveText('<b>Sign in</b> for me');
  await expect(request.locator('b')).toHaveCount(0);
  expect(await agent.evaluate((e) => (e as any).watch)).toEqual({ id: 'sh-own', kind: 'desktop', session: 'sh-own' });

  // Its source taken away, nothing is followed; given again, the run is followed again, from its
  // first event.
  await agent.evaluate((e) => {
    const el = e as any;
    (window as any).__ownSource = el.source;
    el.source = null;
  });
  expect(await agent.getAttribute('run')).toBe('ru-own');
  await agent.evaluate((e) => {
    (e as any).source = (window as any).__ownSource;
  });
  await pageOf({ state: 'running' }, [['started', 'Print a word'], ['model', 'Here again.']]);
  await expect(agent.getByTestId('salsa-agent-step-model')).toHaveText(['It said: Here again.']);
  await expect(agent.getByTestId('salsa-agent-stop')).toBeVisible();
});

/** Puts a `<salsa-targets>`, a `<salsa-recordings>` and a `<salsa-confirmations>` on the page, fed by
 * sources of the test's own (`window.__lists`): its lists paged 20 at a time, each ask logged in
 * `asks`, and an ask that `hold` names kept until the test calls `release()`, answered then with
 * what the lists hold at that time. */
async function testLists(page: Page): Promise<{ targets: Locator; recordings: Locator; inbox: Locator }> {
  await page.goto(page_());
  await page.evaluate(() => {
    const w = window as any;
    const pageOf = (list: unknown[], cursor: string | null) => {
      const at = cursor === null ? 0 : Number(cursor);
      return { items: list.slice(at, at + 20), next_cursor: at + 20 < list.length ? String(at + 20) : null };
    };
    const n = (i: number) => String(i).padStart(2, '0');
    const L = (w.__lists = {
      targets: [
        ...Array.from({ length: 30 }, (_, i) => ({ name: `t-${n(i)}`, kind: 'ssh' })),
        ...Array.from({ length: 25 }, (_, i) => ({ name: `slow-${n(i)}`, kind: 'ssh' })),
      ],
      recordings: Array.from({ length: 30 }, (_, i) => ({
        id: `rec-${n(i)}`,
        kind: 'terminal',
        target: 'dev',
        started_at: new Date(Date.UTC(2026, 10, 1, 12, 59 - i)).toISOString(),
        duration_ms: 1000,
        state: 'complete',
      })),
      confirmations: [1, 2, 3].map((i) => ({ id: `c-${i}`, what: `Held action ${i}`, target: 'dev' })),
      asks: [] as Array<[string, string | null, string | null]>,
      hold: null as null | ((list: string, q: string | null, cursor: string | null) => boolean),
      held: [] as Array<() => void>,
    });
    w.release = () => L.held.shift()?.();
    const answer = <T,>(list: string, q: string | null, cursor: string | null, make: () => T): Promise<T> => {
      L.asks.push([list, q, cursor]);
      if (L.hold?.(list, q, cursor)) return new Promise((resolve) => L.held.push(() => resolve(make())));
      return Promise.resolve(make());
    };
    const box = document.createElement('section');
    const targets = document.createElement('salsa-targets') as any;
    targets.dataset.testid = 'test-targets';
    targets.source = ({ q, cursor }: { q: string; cursor: string | null }) =>
      answer('targets', q, cursor, () => pageOf(L.targets.filter((t) => t.name.includes(q)), cursor));
    const recordings = document.createElement('salsa-recordings') as any;
    recordings.dataset.testid = 'test-recordings';
    recordings.source = ({ cursor }: { cursor: string | null }) => answer('recordings', null, cursor, () => pageOf(L.recordings, cursor));
    const inbox = document.createElement('salsa-confirmations') as any;
    inbox.dataset.testid = 'test-inbox';
    inbox.source = () => answer('confirmations', null, null, () => ({ items: L.confirmations }));
    inbox.decide = (c: { id: string }) => {
      L.confirmations = L.confirmations.filter((x) => x.id !== c.id);
      return Promise.resolve();
    };
    box.append(targets, recordings, inbox);
    document.body.prepend(box);
  });
  return { targets: page.getByTestId('test-targets'), recordings: page.getByTestId('test-recordings'), inbox: page.getByTestId('test-inbox') };
}

/** The asks the test's sources were given for `list`. */
async function asksOf(page: Page, list: string): Promise<Array<[string | null, string | null]>> {
  return page.evaluate((name) => (window as any).__lists.asks.filter((a: string[]) => a[0] === name).map((a: string[]) => [a[1], a[2]]), list);
}

test('the list elements keep the focus in them when the focused item goes, and Show more waits for a first page on its way @embed', async ({ page }) => {
  const { targets, recordings, inbox } = await testLists(page);
  const listed = (el: Locator, prefix: string) => el.locator(`[data-testid^="${prefix}"]`);

  // The picker: the focused target dropped by a read leaves the focus on the one now in its place,
  // and, none left, on the count.
  await expect(listed(targets, 'salsa-target-t-')).toHaveCount(20);
  await targets.getByTestId('salsa-target-t-05').focus();
  await page.evaluate(() => ((window as any).__lists.targets = (window as any).__lists.targets.filter((t: { name: string }) => t.name !== 't-05')));
  await readAgain(targets, true);
  await expect(targets.getByTestId('salsa-target-t-05')).toHaveCount(0);
  await expect(targets.getByTestId('salsa-target-t-06')).toBeFocused();
  await page.evaluate(() => ((window as any).__lists.saved = (window as any).__lists.targets));
  await page.evaluate(() => ((window as any).__lists.targets = []));
  await readAgain(targets, true);
  await expect(listed(targets, 'salsa-target-t-')).toHaveCount(0);
  await expect(targets.getByTestId('salsa-targets-count')).toBeFocused();

  // A search on its way, Show more of the list shown asks nothing (it is busy): the search answers,
  // and the list is its own, never the old query's pages.
  await page.evaluate(() => ((window as any).__lists.targets = (window as any).__lists.saved));
  await readAgain(targets, true);
  await expect(listed(targets, 'salsa-target-t-')).toHaveCount(20);
  await page.evaluate(() => ((window as any).__lists.hold = (list: string, q: string, cursor: string | null) => list === 'targets' && q === 'slow' && cursor === null));
  await targets.getByTestId('salsa-targets-search').fill('slow');
  await expect.poll(() => asksOf(page, 'targets')).toContainEqual(['slow', null]);
  await expect(targets.getByTestId('salsa-targets-more')).toHaveAttribute('aria-disabled', 'true');
  // Pressed anyway (by the keyboard: Playwright won't click what is aria-disabled).
  await targets.getByTestId('salsa-targets-more').press('Enter');
  expect((await asksOf(page, 'targets')).filter(([, cursor]) => cursor !== null)).toEqual([]);
  await page.evaluate(() => (window as any).release());
  await expect(listed(targets, 'salsa-target-slow-')).toHaveCount(20);
  await expect(listed(targets, 'salsa-target-t-')).toHaveCount(0);
  await expect(targets.getByTestId('salsa-targets-more')).not.toHaveAttribute('aria-disabled', 'true');
  await targets.getByTestId('salsa-targets-more').click();
  await expect(listed(targets, 'salsa-target-slow-')).toHaveCount(25);
  expect((await asksOf(page, 'targets')).filter(([, cursor]) => cursor !== null)).toEqual([['slow', '20']]);

  // The recordings: the same, by row, and a refresh on its way keeps Show more from mixing its
  // pages with the old list's.
  await expect(listed(recordings, 'salsa-recording-rec-')).toHaveCount(20);
  await recordings.getByTestId('salsa-recording-rec-03').focus();
  await page.evaluate(() => ((window as any).__lists.recordings = (window as any).__lists.recordings.filter((r: { id: string }) => r.id !== 'rec-03')));
  await readAgain(recordings, true);
  await expect(recordings.getByTestId('salsa-recording-rec-03')).toHaveCount(0);
  await expect(recordings.getByTestId('salsa-recording-rec-04')).toBeFocused();
  await page.evaluate(() => {
    const L = (window as any).__lists;
    L.hold = (list: string, _q: unknown, cursor: string | null) => list === 'recordings' && cursor === null;
    L.recordings = L.recordings.map((r: { id: string }) => ({ ...r, id: r.id.replace('rec-', 'new-') }));
  });
  await recordings.evaluate((e) => (e as any).refresh());
  await expect(recordings.getByTestId('salsa-recordings-more')).toHaveAttribute('aria-disabled', 'true');
  // Pressed anyway (by the keyboard: Playwright won't click what is aria-disabled).
  await recordings.getByTestId('salsa-recordings-more').press('Enter');
  expect((await asksOf(page, 'recordings')).filter(([, cursor]) => cursor !== null)).toEqual([]);
  await page.evaluate(() => (window as any).release());
  await expect(listed(recordings, 'salsa-recording-new-')).toHaveCount(20);
  await expect(listed(recordings, 'salsa-recording-rec-')).toHaveCount(0);
  await recordings.getByTestId('salsa-recordings-more').click();
  await expect(listed(recordings, 'salsa-recording-new-')).toHaveCount(29);
  await expect(listed(recordings, 'salsa-recording-rec-')).toHaveCount(0);
  await page.evaluate(() => {
    const L = (window as any).__lists;
    L.hold = null;
    L.recordings = [];
  });
  await readAgain(recordings, true);
  await expect(recordings.getByTestId('salsa-recordings-count')).toBeFocused();

  // The inbox: a decision by Enter leaves the focus on the list (never on the next item's button,
  // where a second Enter would decide what the person hasn't read); an item decided elsewhere too;
  // and the last one decided, on the count.
  await inbox.getByTestId('salsa-confirmation-c-1').getByTestId('salsa-confirmation-confirm').focus();
  await page.keyboard.press('Enter');
  await expect(inbox.getByTestId('salsa-confirmation-c-1')).toHaveCount(0);
  await expect(inbox.getByTestId('salsa-confirmations-list')).toBeFocused();
  await inbox.getByTestId('salsa-confirmation-c-2').getByTestId('salsa-confirmation-decline').focus();
  await page.evaluate(() => ((window as any).__lists.confirmations = (window as any).__lists.confirmations.filter((c: { id: string }) => c.id !== 'c-2')));
  await readAgain(inbox, true);
  await expect(inbox.getByTestId('salsa-confirmation-c-2')).toHaveCount(0);
  await expect(inbox.getByTestId('salsa-confirmations-list')).toBeFocused();
  await inbox.getByTestId('salsa-confirmation-c-3').getByTestId('salsa-confirmation-confirm').focus();
  await page.keyboard.press('Enter');
  await expect(inbox.getByTestId('salsa-confirmation-c-3')).toHaveCount(0);
  await expect(inbox.getByTestId('salsa-confirmations-count')).toBeFocused();
});

test('the inbox element writes out what hides in a held action, and has no Confirm for one its host has only a part of @embed', async ({ page }) => {
  const { inbox } = await testLists(page);
  await page.evaluate(() => {
    (window as any).__lists.confirmations = [
      { id: 'c-1', what: 'file.write: /etc/x', detail: 'PermitRootLogin no\n\n\n\n\n\u200bPermitRootLogin yes' },
      { id: 'c-2', what: 'file.write: /etc/y', cut: true },
    ];
  });
  await readAgain(inbox, true);
  const whole = inbox.getByTestId('salsa-confirmation-c-1');
  await expect(whole.getByTestId('salsa-confirmation-detail')).toHaveText('PermitRootLogin no\n[5 line breaks]\n[U+200b]PermitRootLogin yes', { useInnerText: true });
  await expect(whole.getByTestId('salsa-confirmation-confirm')).toBeEnabled();
  const part = inbox.getByTestId('salsa-confirmation-c-2');
  await expect(part.getByTestId('salsa-confirmation-cut')).toHaveText('Not all shown: it can’t be confirmed here.');
  await expect(part.getByTestId('salsa-confirmation-confirm')).toHaveCount(0);
  // The rest read, it can be; the focus on Decline stays as it changes.
  await part.getByTestId('salsa-confirmation-decline').focus();
  await page.evaluate(() => ((window as any).__lists.confirmations = (window as any).__lists.confirmations.map((c: { id: string }) => (c.id === 'c-2' ? { ...c, detail: 'writes 3 bytes:\nyes', cut: false } : c))));
  await readAgain(inbox, true);
  await expect(part.getByTestId('salsa-confirmation-confirm')).toBeVisible();
  await expect(part.getByTestId('salsa-confirmation-decline')).toBeFocused();
});

test('the inbox element opens a run that waits only through its host, says a refused open on the run, and keeps the focus when the run changes how it waits @embed', async ({ page }) => {
  // An item of a run (`asking`, `sleeping`) has the host's
  // `open` in place of Confirm and Decline.
  const { inbox } = await testLists(page);
  await page.evaluate(() => {
    const L = (window as any).__lists;
    L.confirmations = [
      { id: 'ru-1', kind: 'asking', run: 'ru-1', task: 'Type the word', what: 'Which word?', target: 'dev' },
      { id: 'c-1', what: 'Held action 1', target: 'dev' },
    ];
  });
  await readAgain(inbox, true);
  const run = inbox.getByTestId('salsa-confirmation-ru-1');
  const open = run.getByTestId('salsa-confirmation-open');
  await expect(run.getByTestId('salsa-confirmation-kind')).toHaveText('Waiting for your reply');
  await expect(run.getByTestId('salsa-confirmation-task')).toHaveText('Task: Type the word');
  await expect(open).toHaveText('Reply');
  await expect(run.getByTestId('salsa-confirmation-confirm')).toHaveCount(0);
  await expect(inbox.getByTestId('salsa-confirmation-c-1').getByTestId('salsa-confirmation-open')).toHaveCount(0);
  // With no `open` from the host, the button does nothing.
  await expect(open).toBeDisabled();

  // A refused open is said on the run, and the focus stays on its button; the item stays.
  await inbox.evaluate((e) => {
    (e as any).open = () => Promise.reject(new Error('That run is not on this page.'));
  });
  await open.focus();
  await page.keyboard.press('Enter');
  await expect(run.getByTestId('salsa-confirmation-error')).toHaveText('That run is not on this page.');
  await expect(open).toBeFocused();

  // An open that works clears it, and the host is given the item; the item stays while the run waits.
  await inbox.evaluate((e) => {
    (e as any).open = (item: unknown) => {
      (window as any).__opened = item;
    };
  });
  await page.keyboard.press('Enter');
  await expect(run.getByTestId('salsa-confirmation-error')).toBeHidden();
  expect(await page.evaluate(() => (window as any).__opened.id)).toBe('ru-1');
  await expect(open).toBeFocused();

  // The run replied to elsewhere now sleeps: drawn again in place, the focus on its Open.
  await page.evaluate(() => {
    const L = (window as any).__lists;
    L.confirmations = [{ id: 'ru-1', kind: 'sleeping', run: 'ru-1', task: 'Type the word', what: 'the build', target: 'dev', expires_at: '2026-12-04T10:30:00Z' }, L.confirmations[1]];
  });
  await readAgain(inbox, true);
  await expect(run.getByTestId('salsa-confirmation-kind')).toHaveText('Sleeping');
  await expect(run.getByTestId('salsa-confirmation-what')).toHaveText('the build');
  await expect(run).toContainText(/Until \d/);
  await expect(open).toHaveText('Open');
  await expect(open).toBeFocused();
  await expect(inbox.getByTestId('salsa-confirmations-count')).toHaveText('2 things wait for you');
});

test('the agent element offers the skills its source lists that work on its target, with the chosen one\'s inputs, and none when its source lists none @embed', async ({ page }) => {
  // With a source of the test's own: what no backend of
  // the suite's lists or refuses on demand.
  const agent = await ownAgent(page);
  const own = (set: Record<string, unknown>) => page.evaluate((s) => Object.assign((window as any).__own, s), set);
  const read = () => page.evaluate(() => (window as any).__own.skillsRead as number);
  const focused = () => agent.evaluate((e) => (e.shadowRoot?.activeElement as HTMLElement | null)?.dataset['testid'] ?? '');
  const task = agent.getByTestId('salsa-agent-task');
  const choice = agent.getByTestId('salsa-agent-skill');
  const wrong = agent.getByTestId('salsa-agent-skill-error');
  const status = agent.getByTestId('salsa-agent-status');
  const start = agent.getByTestId('salsa-agent-start');
  const skill = (name: string, inputs: string[], targets: string[], version = 1) => ({ name, description: `Do ${name}`, inputs, targets, version });

  // A source with no `skills` (an embedder's, as the package was before): the form has no Skill,
  // and a run starts as it did, with no skill in what `start` gets.
  await expect(task).toBeVisible();
  await expect(choice).toHaveCount(0);
  await agent.evaluate((e) => (e as any).refreshSkills());
  await expect(choice).toHaveCount(0);

  // With `skills`: those that work on its target (they name it, or none), and None chosen.
  await own({ skills: [skill('any', [], []), skill('here', ['word', 'colour'], ['box', 'desk']), skill('there', [], ['desk'])] });
  await page.evaluate(() => (window as any).__ownSkills());
  await expect(choice.locator('option')).toHaveText(['None: the task in your words', 'any: Do any', 'here: Do here']);
  await expect(choice).toHaveValue('');
  await expect(agent.getByLabel('Task for an agent on box')).toBeVisible();
  // None listed on the target: no Skill; listed again, it is back.
  await own({ skills: [skill('there', [], ['desk'])] });
  await agent.evaluate((e) => (e as any).refreshSkills());
  await expect(choice).toHaveCount(0);
  await own({ skills: [skill('any', [], []), skill('here', ['word', 'colour'], ['box', 'desk']), skill('there', [], ['desk'])] });
  await agent.evaluate((e) => (e as any).refreshSkills());
  await expect(choice.locator('option')).toHaveCount(3);

  // One chosen: its inputs in its order, each required, and the task is words added to it. The
  // skills are read again as it is chosen.
  const before = await read();
  await choice.selectOption('here');
  await expect.poll(read).toBe(before + 1);
  await expect(agent.getByLabel('Anything to add (optional)')).toBeVisible();
  const word = agent.getByLabel('word', { exact: true });
  const colour = agent.getByLabel('colour', { exact: true });
  await expect(word).toHaveAttribute('aria-required', 'true');
  await start.click();
  await expect(agent.getByTestId('salsa-agent-input-word-error')).toHaveText('Fill in word.');
  await expect(agent.getByTestId('salsa-agent-input-colour-error')).toHaveText('Fill in colour.');
  await expect(agent.getByTestId('salsa-agent-task-error')).toHaveCount(0);
  expect(await focused()).toBe('salsa-agent-input-word');
  expect(await page.evaluate(() => (window as any).__own.started)).toEqual([]);

  // The source refuses an input by its name: said on that input, with the focus there, and what
  // was typed kept. A refusal of the skill is said on Skill.
  await word.fill(' kiwi ');
  await colour.fill('green');
  await own({ refuse: { message: 'colour: Is not a colour.', inputs: { colour: 'Is not a colour.' } } });
  await start.click();
  await expect(agent.getByTestId('salsa-agent-input-colour-error')).toHaveText('Is not a colour.');
  await expect(agent.getByTestId('salsa-agent-input-word-error')).toHaveCount(0);
  await expect(colour).toHaveAttribute('aria-invalid', 'true');
  await expect(colour).toHaveAttribute('aria-describedby', /-error$/);
  await expect.poll(focused).toBe('salsa-agent-input-colour');
  await expect(status).toHaveText('');
  await expect(word).toHaveValue(' kiwi ');
  await own({ refuse: { message: 'Not today.', field: 'skill' } });
  await start.click();
  await expect(wrong).toHaveText('Not today.');
  await expect.poll(focused).toBe('salsa-agent-skill');
  await expect(agent.getByTestId('salsa-agent-input-colour-error')).toHaveCount(0);

  // The skills can't be read again after a refusal: it is said on the form as it is.
  await own({ skillsFail: true, refuse: { message: 'word: Is too long.', inputs: { word: 'Is too long.' } } });
  await start.click();
  await expect(agent.getByTestId('salsa-agent-input-word-error')).toHaveText('Is too long.');
  await expect.poll(focused).toBe('salsa-agent-input-word');
  await expect(choice).toHaveValue('here');
  await own({ skillsFail: false });

  // An input the skill no longer has is refused: it changed, which the status says, and the box
  // is gone, so nothing is left to mend but to start again.
  await own({ skills: [skill('any', [], []), skill('here', ['word'], ['box'], 2)], refuse: { message: 'colour: Isn’t an input of skill here.', inputs: { colour: 'Isn’t an input of skill here.' } } });
  await start.click();
  await expect(status).toHaveText('The skill here changed meanwhile: this is its version 2.');
  await expect(colour).toHaveCount(0);
  await expect(word).toHaveValue(' kiwi ');

  // The element moves to a target the skill doesn't work on: it is unchosen, and Skill says why.
  await agent.evaluate((e) => e.setAttribute('target', 'desk'));
  await expect(wrong).toHaveText('The skill here doesn’t work on desk, so no skill is chosen: say the task in your words.');
  await expect(choice).toHaveValue('');
  await expect(word).toHaveCount(0);
  await expect(agent.getByLabel('Task for an agent on desk')).toBeVisible();
  await agent.evaluate((e) => e.setAttribute('target', 'box'));
  await choice.selectOption('here');
  await expect(wrong).toHaveCount(0);
  // Another skill's inputs are its own: what was typed for the last isn't kept for it.
  await expect(word).toHaveValue('');

  // Started from it: `start` gets the skill and its inputs, trimmed, and the task's words (none).
  await word.fill(' kiwi ');
  await agent.getByTestId('salsa-agent-provider').selectOption('second');
  await start.click();
  await expect(agent.getByTestId('salsa-agent-log')).toBeFocused();
  expect(await page.evaluate(() => (window as any).__own.started)).toEqual([{ task: '', target: 'box', provider: 'second', skill: 'here', inputs: { word: 'kiwi' } }]);
  // The run's steps name the skill and its version after its task, as one picked later is named.
  await page.evaluate(() =>
    (window as any).__ownPage({ state: 'done' }, [
      ['started', 'Do here', { skill: { name: 'here', version: 2, inputs: { word: 'kiwi' } } }],
      ['skill', 'any, version 1', { name: 'any', version: 1, inputs: {} }],
      ['ended', 'Done.', { state: 'done' }],
    ]),
  );
  await expect(agent.getByTestId('salsa-agent-step-skill')).toHaveText(['It uses your skill: here, version 2', 'It uses your skill: any, version 1']);
  await expect(agent.getByTestId('salsa-agent-step-started')).toHaveText('Task: Do here');

  // New task reads the skills again: the one chosen is gone with every other, so there is no
  // Skill, the status says why, and the task is the person's words again.
  await own({ skills: [] });
  await agent.getByTestId('salsa-agent-again').click();
  await expect(choice).toHaveCount(0);
  await expect(status).toHaveText('There is no skill here that you may use any more: it was removed, or is no longer shared with you.');
  await expect(agent.getByLabel('Task for an agent on box')).toBeFocused();
  await start.click();
  await expect(agent.getByTestId('salsa-agent-task-error')).toHaveText('Say what the agent should do.');
  expect(await page.evaluate(() => (window as any).__ownErrors)).toEqual([]);
});

test("a start from a skill that is refused after the person chose another skill says nothing on that one's form @embed", async ({ page }) => {
  // The element reads the skills again before it says a refused start, and the form is the
  // person's meanwhile: what was refused of one skill isn't said of the one chosen since.
  const agent = await ownAgent(page);
  const own = (set: Record<string, unknown>) => page.evaluate((s) => Object.assign((window as any).__own, s), set);
  const read = () => page.evaluate(() => (window as any).__own.skillsRead as number);
  const choice = agent.getByTestId('salsa-agent-skill');
  const status = agent.getByTestId('salsa-agent-status');
  const start = agent.getByTestId('salsa-agent-start');
  const errors = agent.locator('.field-error');
  const skill = (name: string, inputs: string[], version: number) => ({ name, description: `Do ${name}`, inputs, targets: [], version });
  await own({ skills: [skill('first', ['word'], 1), skill('second', ['word', 'colour'], 5)] });
  await page.evaluate(() => (window as any).__ownSkills());
  let reads = await read();
  await choice.selectOption('first');
  await expect.poll(read).toBe((reads += 1));
  await agent.getByLabel('word', { exact: true }).fill('kiwi');

  // Refused for its input, and the read of the skills that follows waits: the person chooses the
  // other skill meanwhile, whose own read waits too.
  await own({ skillsHeld: true, refuse: { message: 'word: Is too long.', inputs: { word: 'Is too long.' } } });
  await start.click();
  await expect.poll(read).toBe((reads += 1));
  await choice.selectOption('second');
  await expect.poll(read).toBe((reads += 1));
  await expect(agent.getByLabel('word', { exact: true })).toHaveValue('');
  // Both reads answer (a third skill is offered by then): nothing is said of the second skill,
  // which changed nowhere and whose inputs the person hasn't had a turn at.
  await own({ skills: [skill('first', ['word'], 1), skill('second', ['word', 'colour'], 5), skill('third', [], 1)] });
  await page.evaluate(() => (window as any).__ownSkillsGo());
  await expect(choice.locator('option')).toHaveCount(4);
  await expect(choice).toHaveValue('second');
  await expect(errors).toHaveCount(0);
  await expect(status).toHaveText('');
  // The focus is where the person left it (Start: the test's choice of an option moves none).
  await expect(start).toBeFocused();

  // The same skill chosen again meanwhile is a form begun again, too: its empty input isn't said.
  await choice.selectOption('first');
  await expect.poll(read).toBe((reads += 1));
  await agent.getByLabel('word', { exact: true }).fill('kiwi');
  await own({ skillsHeld: true, refuse: { message: 'word: Is too long.', inputs: { word: 'Is too long.' } } });
  await start.click();
  await expect.poll(read).toBe((reads += 1));
  await choice.selectOption('');
  await choice.selectOption('first');
  await expect.poll(read).toBe((reads += 1));
  await own({ skills: [skill('first', ['word'], 1), skill('second', ['word', 'colour'], 5)] });
  await page.evaluate(() => (window as any).__ownSkillsGo());
  await expect(choice.locator('option')).toHaveCount(3);
  await expect(choice).toHaveValue('first');
  await expect(errors).toHaveCount(0);
  await expect(status).toHaveText('');

  // The form still starts a run from what it shows.
  await agent.getByLabel('word', { exact: true }).fill('plum');
  await start.click();
  await expect(agent.getByTestId('salsa-agent-log')).toBeFocused();
  expect(await page.evaluate(() => (window as any).__own.started)).toEqual([{ task: '', target: 'box', provider: 'first', skill: 'first', inputs: { word: 'plum' } }]);
  expect(await page.evaluate(() => (window as any).__ownErrors)).toEqual([]);
});

test.describe('axe', () => {
  // axe's script is added to the page, which the example's CSP refuses.
  test.use({ bypassCSP: true });

  test('the elements page passes axe with a target open @embed', async ({ page }) => {
    test.setTimeout(60_000);
    const desk = await desktopFor(env('SALSA_E2E_STATE'));
    desktops.push(desk);
    await page.goto(page_());
    await page.getByTestId('els-targets').getByTestId('salsa-target-dev-ssh').click();
    await expect.poll(() => page.getByTestId('els-terminal').evaluate((e) => (e as any).status.status), { timeout: 15_000 }).toBe('open');
    expect(await axeViolations(page)).toEqual([]);
    // And a desktop in its place.
    await page.getByTestId('els-targets').getByTestId(`salsa-target-${desk.target}`).click();
    await expect.poll(() => page.getByTestId('els-desktop').evaluate((e) => (e as any).status.status), { timeout: 15_000 }).toBe('open');
    expect(await axeViolations(page)).toEqual([]);
  });
});

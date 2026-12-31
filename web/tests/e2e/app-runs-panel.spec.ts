// The agent panel as a conversation, on the --dev server with a fake LLM provider
// (app-runs-helpers.ts): what a person sees of a run beside its session, and does to it.
//
// - The head at 1280 wide: the run's state in a word (a pill), its provider and target, and Stop,
//   the danger action, at the row's end; under them a row of what else the person may do (Pause,
//   Take over, Watch), each with its name on show. At 800 × 600 it is at most two rows, and the
//   steps have at least half of the panel's height, on a desktop and on a terminal.
// - The steps are a conversation: the task and the person's messages on the person's side, the
//   agent's words on its own, an action a row with an icon that opens to its details, by the mouse
//   and from the keyboard (the steps are one stop for Tab; Enter, the arrows and Escape move in
//   them).
// - A held action is a card at the foot of the steps, which says in plain words what the agent
//   will do and where, and stays in view while the steps scroll. Confirm is one Tab from the steps.
// - A message shows on the person's side at once, before the server has answered; refused, it is
//   back in the box.
// - Pause and Hand back from the keyboard, each an icon with its name.
// - axe finds nothing on the conversation, the card and a message on its way, in either theme.
// - A declined command reads as the person's decision, once ("You declined it."), not as the edge's
//   refusal to the model; a result that failed says Salsa's sentence for its code, the code on
//   `data-code`, with no axe violation in either theme.
// - From a skill: the task box offers Skill, the skills
//   that work on the panel's target, and the chosen one's inputs; an input left empty or too long
//   is refused on it, with the focus there; the run's steps name the skill and its version, as its
//   card in Runs does, and the model is told the skill's instructions and the input; axe finds
//   nothing on the form or the run, in either theme. A skill that changed, moved to another target
//   or was removed while the form was open is shown as it is now, with the reason and the focus.

import { randomBytes } from 'node:crypto';
import { rmSync } from 'node:fs';

import { type Locator, type Page, expect, test } from '@playwright/test';

import { type Theme, appUrl, axeViolations, noSidewaysScroll, openFromHome, panel, panelOpen, ringed, tabTo, themed } from './app-helpers.ts';
import { type Desktop, type SshTarget, desktopFor, env, sshTargetFor } from './desktop-helpers.ts';
import { type Vendor, chooseProvider, longTranscript, providerName, removeProvider, setUpProvider, startVendor, transcriptFile, vendorRequests } from './app-runs-helpers.ts';
import { salsaUrl } from './helpers.ts';

let desktops: Desktop[] = [];
let targets: SshTarget[] = [];
let vendors: Vendor[] = [];
let providers: string[] = [];
let scratch: string[] = [];
let skills: string[] = [];
test.afterEach(async ({ page }) => {
  // A skill a failed test left (--dev's browser is its writer).
  for (const s of skills) await page.request.delete(`${salsaUrl()}/api/v1/skills/${s}`, { headers: { 'if-match': '*', 'sec-fetch-site': 'same-origin' } });
  skills = [];
  await Promise.all(desktops.map((d) => d.done()));
  for (const t of targets) t.done();
  for (const v of vendors) v.stop();
  for (const p of providers) await removeProvider(page, p);
  for (const d of scratch) rmSync(d, { recursive: true, force: true });
  desktops = [];
  targets = [];
  vendors = [];
  providers = [];
  scratch = [];
});

/** A provider of this test's own on `vendor`. */
async function provider(page: Page, vendor: Vendor): Promise<string> {
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);
  await setUpProvider(page, name, vendor);
  return name;
}

/** Opens `target` from home, shows its agent panel, and starts `task` on provider `name`. */
async function startTask(page: Page, target: string, name: string, task: string): Promise<Locator> {
  await page.goto(appUrl());
  await openFromHome(page, target);
  const p = panel(page, target);
  await panelOpen(p);
  await p.getByTestId('app-session-agent').click();
  const agent = p.getByTestId('app-agent-panel');
  await chooseProvider(agent, name);
  await agent.getByTestId('salsa-agent-task').fill(task);
  await agent.getByTestId('salsa-agent-start').click();
  return agent;
}

/** Writes skill `name` through the API, as --dev's browser: a new one, or its next version. */
async function putSkill(page: Page, name: string, inputs: string[], on: string[], description = `Check ${name}`): Promise<void> {
  const made = skills.includes(name);
  if (!made) skills.push(name);
  const r = await page.request.put(`${salsaUrl()}/api/v1/skills/${name}`, {
    headers: { ...(made ? { 'if-match': '*' } : { 'if-none-match': '*' }), 'sec-fetch-site': 'same-origin' },
    data: { description, instructions: `Look at ${name}, then say.`, inputs, targets: on },
  });
  expect(r.status(), await r.text()).toBe(made ? 200 : 201);
}

/** Opens `target` from home and shows its agent panel, with provider `name` chosen. */
async function openPanel(page: Page, target: string, name: string): Promise<Locator> {
  await page.goto(appUrl());
  await openFromHome(page, target);
  const p = panel(page, target);
  await panelOpen(p);
  await p.getByTestId('app-session-agent').click();
  const agent = p.getByTestId('app-agent-panel');
  await chooseProvider(agent, name);
  return agent;
}

/** The boxes of the panel's pieces `ids` (the element's, in its shadow root), and the panel's own. */
function boxes(agent: Locator, ids: readonly string[]): Promise<Record<string, { x: number; y: number; width: number; height: number; right: number; bottom: number }>> {
  return agent.evaluate((e, ids) => {
    const root = e.querySelector('salsa-agent')?.shadowRoot;
    const box = (el: Element | null | undefined) => {
      const r = el?.getBoundingClientRect();
      return { x: r?.x ?? 0, y: r?.y ?? 0, width: r?.width ?? 0, height: r?.height ?? 0, right: r?.right ?? 0, bottom: r?.bottom ?? 0 };
    };
    return Object.fromEntries([['panel', box(e)], ['head', box(root?.querySelector('[part="head"]'))], ...ids.map((id) => [id, box(root?.querySelector(`[data-testid="${id}"]`))])]);
  }, ids);
}

/** A file no target has: the agent's read of it fails. */
const MISSING = '/nonexistent/salsa-e2e-read';
/** Its failure, as the panel says it: its code and Salsa's sentence for it. */
const FAILED_READ = { code: 'not_found', words: 'What the agent named isn’t there.' };

/** The steps after a person declined the run's held call: "You declined it.", once, and no step
 * that says the edge's refusal (`policy_denied`, "declined this action") nor a failure for it. */
async function expectDeclinedOnce(steps: Locator): Promise<void> {
  await expect(steps.getByTestId('salsa-agent-step-decided')).toHaveText('You declined it.');
  await expect(steps.getByText(/declined this action|policy_denied|Not run:/)).toHaveCount(0);
  await expect(steps.locator('[data-code="policy_denied"]')).toHaveCount(0);
}

/** The words of each label on show in the steps (a failed result's "Failed:") that break over
 * more than one line: none should. */
function brokenLabels(agent: Locator): Promise<string[]> {
  return agent.evaluate((e) => {
    const root = e.querySelector('salsa-agent')?.shadowRoot;
    return [...(root?.querySelectorAll('[data-testid="salsa-agent-steps"] .label:not(.unseen)') ?? [])].filter((l) => {
      const r = document.createRange();
      r.selectNodeContents(l);
      return new Set([...r.getClientRects()].map((b) => Math.round(b.top))).size > 1;
    }).map((l) => l.textContent ?? '');
  });
}

/** The test id of the piece of the panel that has the focus, a `summary`'s its step's. */
function focusedPiece(agent: Locator): Promise<string> {
  return agent.evaluate((e) => {
    const at = e.querySelector('salsa-agent')?.shadowRoot?.activeElement;
    return (at?.closest('[data-testid]') as HTMLElement | null)?.dataset['testid'] ?? '';
  });
}

test('a run is a conversation with its state on top, and a held action is a card that stays in view: by the mouse and by the keyboard @app', async ({ page }) => {
  test.setTimeout(180_000);
  await page.setViewportSize({ width: 1280, height: 800 });
  // Eight looks, each the agent's words and a look at the screen, then a click the prod desktop holds.
  const transcript = transcriptFile(longTranscript(8));
  scratch.push(transcript.dir);
  const name = await provider(page, await startVendor(transcript.path));
  const desk = await desktopFor(env('SALSA_E2E_STATE'), [], ['--tag', 'prod']);
  desktops.push(desk);

  const agent = await startTask(page, desk.target, name, 'Click the window once it has drawn');
  const card = agent.getByTestId('salsa-agent-held');
  await expect(card).toBeVisible({ timeout: 90_000 });

  // The head: the state in a word, the provider and target, and Stop, the danger action, at the
  // end of one row; the other controls in a row under it, each with its name on show; and the
  // tokens a meter.
  const pill = agent.getByTestId('salsa-agent-state');
  await expect(pill).toHaveText('Waiting for you');
  await expect(pill).toHaveAttribute('data-tone', 'warning');
  await expect(agent.getByTestId('salsa-agent-run-task')).toHaveText(name);
  await expect(agent.getByTestId('salsa-agent-stop')).toHaveText('Stop');
  await expect(agent.getByTestId('salsa-agent-stop')).toHaveClass(/\bdanger\b/);
  const controls = ['salsa-agent-pause', 'salsa-agent-take-over', 'salsa-agent-watch'] as const;
  for (const [id, named] of [['salsa-agent-pause', 'Pause'], ['salsa-agent-take-over', 'Take over'], ['salsa-agent-watch', 'Watch']] as const) {
    await expect(agent.getByTestId(id)).toHaveAccessibleName(named);
    await expect(agent.getByTestId(id)).toHaveText(named);
    await expect(agent.getByTestId(id).getByText(named)).toBeVisible();
  }
  await expect(agent.getByTestId('salsa-agent-tokens')).toHaveAttribute('role', 'meter');
  const head = await boxes(agent, ['salsa-agent-state', 'salsa-agent-run-task', ...controls, 'salsa-agent-stop', 'salsa-agent-log']);
  const row = head['salsa-agent-stop']!;
  for (const id of ['salsa-agent-state', 'salsa-agent-run-task']) {
    const piece = head[id]!;
    expect(piece.y, `${id} is in Stop's row: ${JSON.stringify(head)}`).toBeLessThan(row.bottom);
    expect(piece.bottom, `${id} is in Stop's row: ${JSON.stringify(head)}`).toBeGreaterThan(row.y);
    expect(piece.right, `${id} is before Stop: ${JSON.stringify(head)}`).toBeLessThanOrEqual(row.x);
  }
  expect(Math.abs(row.right - head['head']!.right), `Stop ends the head's row: ${JSON.stringify(head)}`).toBeLessThanOrEqual(1);
  const second = head[controls[0]]!;
  expect(second.y, `the controls are under Stop's row: ${JSON.stringify(head)}`).toBeGreaterThanOrEqual(row.bottom);
  for (const id of controls) expect(Math.abs(head[id]!.y - second.y), `${id} is in the controls' one row: ${JSON.stringify(head)}`).toBeLessThanOrEqual(1);
  expect(head['head']!.height, JSON.stringify(head)).toBeLessThanOrEqual(row.height + second.height + 8);

  // The conversation: the task on the person's side (the right), the agent's words on its own (the
  // left), neither as wide as the list.
  const steps = agent.getByTestId('salsa-agent-steps');
  const list = (await steps.boundingBox())!;
  const task = (await steps.getByTestId('salsa-agent-step-started').boundingBox())!;
  const said = (await steps.getByTestId('salsa-agent-step-model').first().boundingBox())!;
  expect(Math.abs(task.x + task.width - (list.x + list.width))).toBeLessThanOrEqual(1);
  expect(task.x).toBeGreaterThan(list.x + 8);
  expect(Math.abs(said.x - list.x)).toBeLessThanOrEqual(1);
  expect(said.x + said.width).toBeLessThan(list.x + list.width - 8);
  await expect(steps.getByTestId('salsa-agent-step-started')).toHaveText('Task: Click the window once it has drawn');

  // The card: what the agent will do and where, in plain words; the held call in its details.
  // And what holding it means: it doesn't run unless they confirm. Its title starts the sentence
  // its plain words end, as the Inbox's card says it.
  await expect(card).toHaveAccessibleName('Your agent wants to');
  await expect(card.getByTestId('salsa-agent-held-what')).toHaveText(`Click at (683, 384) on ${desk.target}`);
  await expect(card.getByText('It doesn’t run unless you confirm.', { exact: true })).toBeVisible();
  await expect(card.getByTestId('salsa-agent-held-raw')).toBeHidden();
  // It stays in view while the steps scroll, and the steps scroll under it.
  const log = agent.getByTestId('salsa-agent-log');
  await log.evaluate((e) => {
    e.scrollTop = 0;
  });
  await expect(steps.getByTestId('salsa-agent-step-started')).toBeInViewport({ ratio: 1 });
  await expect(card).toBeInViewport({ ratio: 1 });
  await expect(agent.getByTestId('salsa-agent-confirm')).toBeInViewport({ ratio: 1 });
  const under = await boxes(agent, ['salsa-agent-log', 'salsa-agent-held']);
  expect(under['salsa-agent-held']!.bottom, JSON.stringify(under)).toBeLessThanOrEqual(under['salsa-agent-log']!.bottom);
  expect(under['salsa-agent-held']!.y, JSON.stringify(under)).toBeGreaterThanOrEqual(under['salsa-agent-log']!.y);

  // An action is a row with an icon, on one line; a click opens it to its whole words, and to
  // nothing of the tool's own.
  const action = steps.getByTestId('salsa-agent-step-action').last();
  await expect(action).toHaveText('It does: click at (683, 384)');
  await expect(action.locator('summary svg')).toHaveCount(1);
  await action.locator('summary').click();
  await expect(action.locator('details')).toHaveAttribute('open', '');
  await expect(action.locator('.text')).toHaveCSS('white-space', 'pre-wrap');
  await expect(action.locator('pre')).toHaveCount(0);
  await action.locator('summary').click();
  await expect(action.locator('details')).not.toHaveAttribute('open');

  // From the keyboard: the steps are one stop. Enter goes to the newest action, the arrows between
  // actions, Space opens one, Escape goes back to the steps; and Confirm is the next Tab stop.
  // (The steps are reached as a person reaches them, with Tab: Shift+Tab from Confirm.)
  await agent.getByTestId('salsa-agent-confirm').focus();
  await page.keyboard.press('Shift+Tab');
  await expect(log).toBeFocused();
  await ringed(page);
  await page.keyboard.press('Enter');
  expect(await focusedPiece(agent)).toBe('salsa-agent-step-action');
  await expect(action.locator('summary')).toBeFocused();
  // Its ring shows (ringed() reads a piece with a test id, which a row's summary hasn't).
  await expect(action.locator('summary')).toHaveCSS('outline-style', 'solid');
  await expect(action.locator('summary')).toHaveCSS('outline-width', '2px');
  await page.keyboard.press('ArrowUp');
  const before = steps.getByTestId('salsa-agent-step-action').nth(-2);
  await expect(before.locator('summary')).toBeFocused();
  await expect(before.locator('summary')).toHaveCSS('outline-style', 'solid');
  await expect(before).toBeInViewport({ ratio: 1 });
  await page.keyboard.press('Space');
  await expect(before.locator('details')).toHaveAttribute('open', '');
  await page.keyboard.press('ArrowDown');
  await expect(action.locator('summary')).toBeFocused();
  await page.keyboard.press('ArrowDown');
  await expect(action.locator('summary')).toBeFocused();
  await page.keyboard.press('Escape');
  await expect(log).toBeFocused();
  await page.keyboard.press('Tab');
  await expect(agent.getByTestId('salsa-agent-confirm')).toBeFocused();
  await ringed(page);
  // The card's details, from the keyboard: Shift+Tab is not it (the steps are), so Tab on: Decline,
  // then the message box. The details are a click away, or Enter on them.
  await card.getByText('Details').click();
  await expect(card.getByTestId('salsa-agent-held-raw')).toHaveText(new RegExp(`^pointer.* on ${desk.target}$`));
  await expect(agent.getByTestId('salsa-agent-confirm')).toBeInViewport({ ratio: 1 });

  // Confirmed from the keyboard: the card goes, the focus is on the steps, and the confirmation is
  // two of them.
  await agent.getByTestId('salsa-agent-confirm').focus();
  await page.keyboard.press('Enter');
  await expect(agent.getByTestId('salsa-agent-step-decided')).toHaveText('You confirmed it.', { timeout: 30_000 });
  await expect(card).toHaveCount(0);
  await expect(log).toBeFocused();
  // Decided, the question is no step: the action's row and the decision say it.
  await expect(steps.getByTestId('salsa-agent-step-confirmation')).toHaveCount(0);
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('Done.', { timeout: 30_000 });
  await expect(pill).toHaveText('Done');
  await expect(pill).toHaveAttribute('data-tone', 'neutral');
  // What came of an action is under it, and the end is said.
  // A bare "done" is for a screen reader alone: the next step says as much to the eye.
  await expect(steps.getByTestId('salsa-agent-step-result').last()).toHaveText('Result: done');
  await expect(steps.getByTestId('salsa-agent-step-result').last()).toHaveClass(/\bunseen\b/);
  await expect(steps.getByTestId('salsa-agent-step-ended')).toHaveText('Ended');
});

test('on a terminal run, a held command is a card that says it in plain words, and Decline from the keyboard ends the hold @app', async ({ page }) => {
  test.setTimeout(150_000);
  await page.setViewportSize({ width: 1280, height: 800 });
  const transcript = transcriptFile(['say', 'I will print the date.', 'shell', 'date', 'say', 'It was declined, so I read a file.', 'read', MISSING, 'say', 'It is not there, so I stop.', 'done']);
  scratch.push(transcript.dir);
  const name = await provider(page, await startVendor(transcript.path));
  const ssh = sshTargetFor(env('SALSA_E2E_STATE'), ['--tag', 'prod'], 'run-ssh');
  targets.push(ssh);

  const agent = await startTask(page, ssh.target, name, 'Print the date');
  const card = agent.getByTestId('salsa-agent-held');
  await expect(card).toBeVisible({ timeout: 60_000 });
  const pill = agent.getByTestId('salsa-agent-state');
  await expect(pill).toHaveText('Waiting for you');
  await expect(pill).toHaveAttribute('data-tone', 'warning');
  await expect(agent.getByTestId('salsa-agent-run-task')).toHaveText(name);
  // On a terminal the agent's session isn't the one beside the panel: a line says so while it goes on.
  await expect(agent.getByTestId('app-agent-own-session')).toHaveText('The agent works in a session of its own, not in this terminal. What it runs shows here.');
  // The steps as a conversation: the task on the person's side, the agent's words, the command a row.
  const steps = agent.getByTestId('salsa-agent-steps');
  // It waits for the person, so the steps don't end in the word for an agent at work.
  await expect(steps).not.toHaveAttribute('data-at');
  await expect(steps.getByTestId('salsa-agent-step-started')).toHaveClass(/\bme\b/);
  await expect(steps.getByTestId('salsa-agent-step-model').first()).toHaveText('It said: I will print the date.');
  await expect(steps.getByTestId('salsa-agent-step-action').filter({ hasText: 'run date' }).locator('summary svg')).toHaveCount(1);
  // The card: the command in plain words and where, the policy's words in its details.
  await expect(card.getByTestId('salsa-agent-held-what')).toHaveText(`Run date on ${ssh.target}`);
  await expect(card.getByTestId('salsa-agent-held-raw')).toBeHidden();
  await card.locator('summary').focus();
  await page.keyboard.press('Enter');
  await expect(card.getByTestId('salsa-agent-held-raw')).toHaveText(`shell.run: date on ${ssh.target}`);
  await expect(steps.getByTestId('salsa-agent-step-confirmation')).toHaveCount(0);

  // Declined from the keyboard: the card goes, the focus is on the steps, and the decision is a step.
  await agent.getByTestId('salsa-agent-decline').focus();
  await page.keyboard.press('Enter');
  await expect(steps.getByTestId('salsa-agent-step-decided')).toHaveText('You declined it.', { timeout: 30_000 });
  await expect(card).toHaveCount(0);
  await expect(agent.getByTestId('salsa-agent-log')).toBeFocused();
  await expect(pill).toHaveText('Done', { timeout: 30_000 });
  // The decline is said once, as the person's decision: the edge's refusal to the model after it
  // isn't a step.
  await expectDeclinedOnce(steps);
  // A result that failed says Salsa's sentence for its code, then the server's words, its label on
  // show: on one line, its words wrapping beside it ("Faile / d:").
  const failed = steps.getByTestId('salsa-agent-step-result').filter({ hasText: MISSING });
  await expect(failed).toHaveText(new RegExp(`^Failed: ${FAILED_READ.words} \\S`));
  await expect(failed).toHaveAttribute('data-code', FAILED_READ.code);
  expect(await brokenLabels(agent)).toEqual([]);
  await page.setViewportSize({ width: 800, height: 600 });
  await expect(failed).toBeVisible();
  expect(await brokenLabels(agent)).toEqual([]);
});

test("a message shows on the person's side at once, and is back in the box when it is refused; Pause and Resume from the keyboard @app", async ({ page }) => {
  test.setTimeout(150_000);
  await page.setViewportSize({ width: 1280, height: 800 });
  // The model's first answer never comes: the run is at work, and takes messages.
  const name = await provider(page, await startVendor(undefined, ['0:/nonexistent/never']));
  const desk = await desktopFor(env('SALSA_E2E_STATE'));
  desktops.push(desk);
  const agent = await startTask(page, desk.target, name, 'Type salsa in the window');
  await expect(agent.getByTestId('salsa-agent-step-session')).toBeVisible({ timeout: 30_000 });
  const pill = agent.getByTestId('salsa-agent-state');
  await expect(pill).toHaveText('Working');
  await expect(pill).toHaveAttribute('data-tone', 'info');

  // The server's answer to the message is kept back: the words are on the person's side already,
  // and the box is empty for the next.
  let release: () => void = () => {};
  const kept = new Promise<void>((resolve) => {
    release = resolve;
  });
  let refuse = false;
  await page.route(
    (u) => /^\/api\/v1\/runs\/[^/]+\/messages$/.test(u.pathname),
    async (route) => {
      // The request fails on its way: the app says so in its own words.
      if (refuse) return route.abort();
      await kept;
      return route.continue();
    },
  );
  const box = agent.getByTestId('salsa-agent-message');
  await expect(box).toHaveAttribute('placeholder', 'Tell the agent what to change');
  await box.fill('Use the first window.');
  await page.keyboard.press('Enter');
  const pending = agent.getByTestId('salsa-agent-pending');
  await expect(pending).toHaveText('You said: Use the first window.Sending…');
  await expect(box).toHaveValue('');
  await expect(box).toBeFocused();
  await expect(agent.getByTestId('salsa-agent-step-message')).toHaveCount(0);
  const steps = (await agent.getByTestId('salsa-agent-steps').boundingBox())!;
  const mine = (await pending.boundingBox())!;
  expect(Math.abs(mine.x + mine.width - (steps.x + steps.width))).toBeLessThanOrEqual(1);
  await expect(pending).toBeInViewport({ ratio: 1 });
  // Answered, it is the run's own step, once.
  release();
  await expect(agent.getByTestId('salsa-agent-step-message')).toHaveText('You said: Use the first window.', { timeout: 15_000 });
  await expect(pending).toHaveCount(0);

  // Refused, the words are back in the box, with the reason under it, and not on the person's side.
  refuse = true;
  await box.fill('And then the second.');
  await page.keyboard.press('Enter');
  await expect(agent.getByTestId('salsa-agent-message-error')).toBeVisible();
  await expect(box).toHaveValue('And then the second.');
  await expect(pending).toHaveCount(0);
  await expect(agent.getByTestId('salsa-agent-step-message')).toHaveCount(1);
  await page.unroute((u) => /^\/api\/v1\/runs\/[^/]+\/messages$/.test(u.pathname));

  // While the agent is at work (its model thinks: the vendor holds its answer), the steps end in
  // the word for it.
  await expect(agent.getByTestId('salsa-agent-steps')).toHaveAttribute('data-at', 'Working…');
  await expect(agent.getByTestId('app-agent-own-session')).toHaveCount(0);

  // Pause, from the keyboard: Shift+Tab from the box reaches the steps, then the link that
  // watches, Take over and Pause, and before them Stop; Tab from Stop is Pause. Enter on Pause:
  // the pill says so, and the focus is on the steps.
  await tabTo(page, 'salsa-agent-log', true, 3);
  await tabTo(page, 'salsa-agent-stop', true, 4);
  await ringed(page);
  await tabTo(page, 'salsa-agent-pause', false, 1);
  await ringed(page);
  await page.keyboard.press('Enter');
  await expect(pill).toHaveText('Paused', { timeout: 15_000 });
  await expect(pill).toHaveAttribute('data-tone', 'neutral');
  await expect(agent.getByTestId('salsa-agent-log')).toBeFocused();
  await expect(agent.getByTestId('salsa-agent-pause')).toHaveCount(0);
  // Resume, the same way (nobody took over, so it isn't Hand back): the agent acts again.
  await expect(agent.getByTestId('salsa-agent-hand-back')).toHaveAccessibleName('Resume');
  await expect(agent.getByTestId('salsa-agent-hand-back')).toHaveClass('primary');
  await tabTo(page, 'salsa-agent-hand-back', true, 5);
  await page.keyboard.press('Enter');
  await expect(pill).toHaveText('Working', { timeout: 15_000 });
  await expect(agent.getByTestId('salsa-agent-log')).toBeFocused();

  // Stop, by the mouse: how it ended is the pill's word and the last step.
  await agent.getByTestId('salsa-agent-stop').click();
  await expect(pill).toHaveText('Stopped', { timeout: 15_000 });
  await expect(agent.getByTestId('salsa-agent-step-ended')).toHaveText('Ended: Stopped by you');
  await expect(agent.getByTestId('salsa-agent-message-form')).toHaveCount(0);
});

test('an action nobody confirmed in time is a card that says it hasn’t run, with Ask again and Decline @app', async ({ page }) => {
  test.setTimeout(120_000);
  await page.setViewportSize({ width: 1280, height: 800 });
  const ssh = sshTargetFor(env('SALSA_E2E_STATE'), [], 'run-ssh');
  targets.push(ssh);
  // A run at work whose reads say that its confirmation lapsed, as the server says it of one
  // nobody answered within `[policy] confirm_ttl_s`.
  const lapsed = { approval: `ap-${'9'.repeat(24)}`, text: `shell.run: date on ${ssh.target}`, at: new Date().toISOString(), until: new Date(Date.now() + 3_600_000).toISOString() };
  await page.route(
    (u) => /^\/api\/v1\/runs\/[^/]+\/events$/.test(u.pathname),
    async (route) => {
      try {
        const response = await route.fetch();
        const body = (await response.json()) as { run: { state: string } };
        // While it goes on: its end (Stop, below) is read as the server says it.
        await route.fulfill({ response, json: body.run.state === 'running' ? { ...body, run: { ...body.run, state: 'waiting', lapsed } } : body });
      } catch {
        // The read was given up as the page went.
      }
    },
  );
  const sent: unknown[] = [];
  await page.route(
    (u) => /^\/api\/v1\/runs\/[^/]+\/(ask-again|confirmations\/.+)$/.test(u.pathname),
    (route) => {
      const request = route.request();
      sent.push([request.method(), new URL(request.url()).pathname.replace(/^\/api\/v1\/runs\/[^/]+\//, ''), request.postDataJSON()]);
      return route.fulfill({ json: {} });
    },
  );
  const name = await provider(page, await startVendor(undefined, ['0:/nonexistent/never']));
  const agent = await startTask(page, ssh.target, name, 'Print the date');

  // The pill says who it waits for, and the card what for, in the held card's words: the action,
  // that it hasn't run, and the two things to do about it. It can't be confirmed as it was.
  // (These events have no confirmation of that id, so the action is in the server's words.)
  const card = agent.getByTestId('salsa-agent-lapsed');
  await expect(card).toBeVisible({ timeout: 30_000 });
  await expect(agent.getByTestId('salsa-agent-state')).toHaveText('Waiting for you');
  await expect(card).toHaveAccessibleName('Your agent wants to');
  await expect(card.locator('p')).toHaveText(['Your agent wants to', lapsed.text, 'Nobody answered in time, so it hasn’t run.']);
  await expect(agent.getByTestId('salsa-agent-confirm')).toHaveCount(0);
  await expect(card.getByRole('button')).toHaveText(['Ask again', 'Decline']);
  await card.getByTestId('salsa-agent-ask-again').click();
  await expect.poll(() => sent).toEqual([['POST', 'ask-again', null]]);
  await card.getByTestId('salsa-agent-decline').click();
  await expect.poll(() => sent.slice(1)).toEqual([['POST', `confirmations/${lapsed.approval}`, { decision: 'decline' }]]);

  await agent.getByTestId('salsa-agent-stop').click();
  await expect(agent.getByTestId('salsa-agent-state')).toHaveText('Stopped', { timeout: 15_000 });
});

test('at 800 × 600 the head is at most two rows and the steps have at least half of the panel, on a desktop and on a terminal @app', async ({ page }) => {
  test.setTimeout(180_000);
  await page.setViewportSize({ width: 1280, height: 800 });
  const desk = await desktopFor(env('SALSA_E2E_STATE'));
  desktops.push(desk);
  const ssh = sshTargetFor(env('SALSA_E2E_STATE'), [], 'run-ssh');
  targets.push(ssh);
  for (const target of [desk.target, ssh.target]) {
    await page.setViewportSize({ width: 1280, height: 800 });
    // At work, with everything a run at work has: Stop, the message box, and on a desktop the
    // lease's Pause and Take over and the link that watches.
    const name = await provider(page, await startVendor(undefined, ['0:/nonexistent/never']));
    const agent = await startTask(page, target, name, 'Type salsa in the window');
    await expect(agent.getByTestId('salsa-agent-step-session')).toBeVisible({ timeout: 30_000 });
    await expect(agent.getByTestId('salsa-agent-message')).toBeVisible();
    if (target === desk.target) await expect(agent.getByTestId('salsa-agent-watch')).toBeVisible();

    await page.setViewportSize({ width: 800, height: 600 });
    await expect.poll(() => agent.evaluate((e) => e.scrollHeight - e.clientHeight), target).toBeLessThanOrEqual(1);
    const small = await boxes(agent, ['salsa-agent-log', 'salsa-agent-stop', 'salsa-agent-state', 'salsa-agent-message']);
    const say = `${target}: ${JSON.stringify(small)}`;
    expect(small['salsa-agent-log']!.height, say).toBeGreaterThanOrEqual(small['panel']!.height / 2);
    // Two rows of the head's controls, and the gap between them, at the most.
    expect(small['head']!.height, say).toBeLessThanOrEqual(2 * small['salsa-agent-stop']!.height + 8);
    for (const id of ['salsa-agent-state', 'salsa-agent-stop', 'salsa-agent-message']) await expect(agent.getByTestId(id), target).toBeInViewport({ ratio: 1 });
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), `${target} scrolls sideways`).toBe(true);

    await agent.getByTestId('salsa-agent-stop').click();
    await expect(agent.getByTestId('salsa-agent-state')).toHaveText('Stopped', { timeout: 15_000 });
  }
});

test('no axe violation on the conversation, the held card and a message on its way, in either theme @app', async ({ browser }) => {
  test.setTimeout(240_000);
  const found: string[] = [];
  const check = async (p: Page, what: string, theme: Theme) => {
    for (const v of await axeViolations(p)) found.push(`${theme} ${what}: ${v}`);
  };
  for (const theme of ['light', 'dark'] as const) {
    const page = await themed(browser, theme);
    const vendor = await startVendor(['say', 'I click the window, then I am done.', 'click', 683, 384, 'say', 'Done.', 'done']);
    vendors.push(vendor);
    const name = providerName();
    await setUpProvider(page, name, vendor);
    const desk = await desktopFor(env('SALSA_E2E_STATE'), [], ['--tag', 'prod']);
    desktops.push(desk);
    try {
      const agent = await startTask(page, desk.target, name, 'Click the window');
      const card = agent.getByTestId('salsa-agent-held');
      await expect(card).toBeVisible({ timeout: 60_000 });
      // The card with its details open, an action open, and a message on its way.
      await card.getByText('Details').click();
      await agent.getByTestId('salsa-agent-step-action').last().locator('summary').click();
      await expect(agent.getByTestId('salsa-agent-step-action').last().locator('details')).toHaveAttribute('open', '');
      let release: () => void = () => {};
      const kept = new Promise<void>((resolve) => {
        release = resolve;
      });
      await page.route(
        (u) => /^\/api\/v1\/runs\/[^/]+\/messages$/.test(u.pathname),
        async (route) => {
          await kept;
          await route.continue().catch(() => {});
        },
      );
      await agent.getByTestId('salsa-agent-message').fill('Go on.');
      await agent.getByTestId('salsa-agent-message-send').click();
      await expect(agent.getByTestId('salsa-agent-pending')).toBeVisible();
      await check(page, 'a held card, an open action and a message on its way', theme);
      release();
      await expect(agent.getByTestId('salsa-agent-step-message')).toHaveCount(1, { timeout: 15_000 });
      // Confirmed and done: the whole conversation, with how it ended.
      await agent.getByTestId('salsa-agent-confirm').click();
      await expect(agent.getByTestId('salsa-agent-state')).toHaveText('Done', { timeout: 30_000 });
      await check(page, 'a run that ended done', theme);
    } finally {
      await removeProvider(page, name);
      await page.context().close();
    }
  }
  expect(found).toEqual([]);
});

test("a declined command reads as the person's decision, once, and a failed read in words, with no axe violation in either theme @app", async ({ browser }) => {
  test.setTimeout(240_000);
  const found: string[] = [];
  for (const theme of ['light', 'dark'] as const) {
    const page = await themed(browser, theme);
    await page.setViewportSize({ width: 1280, height: 800 });
    const transcript = transcriptFile(['shell', 'uptime', 'say', 'May I read the load instead?', 'read', MISSING, 'say', 'It is not there.', 'done']);
    scratch.push(transcript.dir);
    const vendor = await startVendor(transcript.path);
    vendors.push(vendor);
    const name = providerName();
    await setUpProvider(page, name, vendor);
    const ssh = sshTargetFor(env('SALSA_E2E_STATE'), ['--tag', 'prod'], `run-dec-${theme}`);
    targets.push(ssh);
    try {
      const agent = await startTask(page, ssh.target, name, 'Say how loaded the machine is');
      await expect(agent.getByTestId('salsa-agent-held')).toBeVisible({ timeout: 60_000 });
      await agent.getByTestId('salsa-agent-decline').click();
      await expect(agent.getByTestId('salsa-agent-state')).toHaveText('Done', { timeout: 30_000 });
      const steps = agent.getByTestId('salsa-agent-steps');
      await expectDeclinedOnce(steps);
      const failed = steps.getByTestId('salsa-agent-step-result').filter({ hasText: MISSING });
      await expect(failed).toHaveAttribute('data-code', FAILED_READ.code);
      await expect(failed).toContainText(FAILED_READ.words);
      for (const v of await axeViolations(page)) found.push(`${theme}: ${v}`);
    } finally {
      await removeProvider(page, name);
      await page.context().close();
    }
  }
  expect(found).toEqual([]);
});

test("in a target's agent panel a person chooses a skill, fills its input and starts it: the run's steps and its card name the skill and its version, with no axe violation in either theme @app", async ({ browser }) => {
  test.setTimeout(240_000);
  const found: string[] = [];
  const check = async (p: Page, what: string, theme: Theme) => {
    for (const v of await axeViolations(p)) found.push(`${theme} ${what}: ${v}`);
  };
  for (const theme of ['light', 'dark'] as const) {
    const page = await themed(browser, theme);
    await page.setViewportSize({ width: 1280, height: 800 });
    const vendor = await startVendor(['say', 'Restarted it.', 'done']);
    vendors.push(vendor);
    const name = providerName();
    await setUpProvider(page, name, vendor);
    const host = sshTargetFor(env('SALSA_E2E_STATE'), [], 'panel-skill');
    targets.push(host);
    const elsewhere = sshTargetFor(env('SALSA_E2E_STATE'), [], 'panel-skill-not');
    targets.push(elsewhere);
    const suffix = randomBytes(4).toString('hex');
    // The longest name a skill may have, with no space in it: the panel wraps it.
    const skill = `e2e-panel-${suffix}-`.padEnd(63, 'x');
    const away = `e2e-panel-away-${suffix}`;
    await putSkill(page, skill, ['service'], [host.target], 'Restart a service');
    await putSkill(page, away, [], [elsewhere.target]);
    try {
      const agent = await openPanel(page, host.target, name);
      // Skill offers the skills that work on this target: not one that names only another.
      const choice = agent.getByTestId('salsa-agent-skill');
      await expect(agent.getByLabel('Skill', { exact: true })).toHaveValue('');
      await expect(choice.locator(`option[value="${skill}"]`)).toHaveText(`${skill}: Restart a service`);
      await expect(choice.locator(`option[value="${away}"]`)).toHaveCount(0);
      await expect(agent.getByLabel(`Task for an agent on ${host.target}`)).toBeVisible();
      await choice.selectOption(skill);
      // Its input is asked for, and the task is words added to it.
      const input = agent.getByLabel('service', { exact: true });
      await expect(input).toBeVisible();
      await expect(agent.getByLabel('Anything to add (optional)')).toBeVisible();

      // Left empty, the input is refused where it is, with the focus on it; so is one too long.
      await agent.getByTestId('salsa-agent-start').click();
      const wrong = agent.getByTestId('salsa-agent-input-service-error');
      await expect(wrong).toHaveText('Fill in service.');
      await expect(input).toHaveAttribute('aria-invalid', 'true');
      expect(await focusedPiece(agent)).toBe('salsa-agent-input-service');
      await check(page, 'a skill chosen, and its input refused', theme);
      await noSidewaysScroll(page);
      await input.fill('x'.repeat(1001));
      await agent.getByTestId('salsa-agent-task').focus();
      await agent.getByTestId('salsa-agent-start').click();
      await expect(wrong).toHaveText('Keep service to 1,000 characters: it has 1001.');
      await expect.poll(() => focusedPiece(agent)).toBe('salsa-agent-input-service');
      await expect(agent.getByTestId('salsa-agent-steps')).toHaveCount(0);

      // Filled in, it starts: the steps name the skill and its version after the task, which is
      // the skill's description, and the focus is on the steps.
      const service = `nginx-${suffix}`;
      await input.fill(service);
      await agent.getByTestId('salsa-agent-start').click();
      await expect(agent.getByTestId('salsa-agent-step-started')).toHaveText('Task: Restart a service', { timeout: 15_000 });
      await expect(agent.getByTestId('salsa-agent-step-skill')).toHaveText(`It uses your skill: ${skill}, version 1`);
      expect(await focusedPiece(agent)).toBe('salsa-agent-log');
      await expect(agent.getByTestId('salsa-agent-state')).toHaveText('Done', { timeout: 30_000 });
      await expect(agent.getByTestId('salsa-agent-step-model').last()).toContainText('Restarted it.');
      await expect(agent.getByTestId('salsa-agent-step-ended')).toHaveText('Ended');
      await check(page, 'a run from a skill that ended done', theme);
      await noSidewaysScroll(page);

      // The model's first request: the skill's instructions and the input, as the person's message.
      const first = vendorRequests(vendor)[0]?.body.messages[0];
      const told = (first?.content ?? []).map((b) => b.text ?? '').join('\n');
      expect(told).toContain(`Carry out the skill "${skill}" (version 1)`);
      expect(told).toContain(`Look at ${skill}, then say.`);
      expect(told).toContain(`- service: ${service}`);
      expect(told).not.toContain('The person adds');

      // New task: the skill is still chosen, its input empty for the next run.
      await agent.getByTestId('salsa-agent-again').click();
      await expect(choice).toHaveValue(skill);
      await expect(input).toHaveValue('');
      expect(await focusedPiece(agent)).toBe('salsa-agent-task');

      // The run's card in Runs names the skill and its version too.
      await page.getByTestId('app-nav-runs').click();
      const card = page.locator(`[data-testid="app-runs-run"][data-target="${host.target}"]`);
      await expect(card.getByTestId('app-runs-run-skill')).toHaveText(`From the skill ${skill}, version 1`);
    } finally {
      await removeProvider(page, name);
      await page.context().close();
    }
  }
  expect(found).toEqual([]);
});

test('the panel shows a skill as it is now when it changed, moved to another target or was removed while its form was open @app', async ({ page }) => {
  test.setTimeout(150_000);
  const vendor = await startVendor(['say', 'Done.', 'done']);
  const name = await provider(page, vendor);
  const host = sshTargetFor(env('SALSA_E2E_STATE'), [], 'panel-stale');
  targets.push(host);
  const elsewhere = sshTargetFor(env('SALSA_E2E_STATE'), [], 'panel-stale-not');
  targets.push(elsewhere);
  const suffix = randomBytes(4).toString('hex');
  const skill = `e2e-panel-stale-${suffix}`;
  // A second skill keeps Skill shown once the first is chosen no more.
  const other = `e2e-panel-other-${suffix}`;
  await putSkill(page, skill, ['service', 'region'], [host.target]);
  await putSkill(page, other, [], [host.target]);

  const agent = await openPanel(page, host.target, name);
  const choice = agent.getByTestId('salsa-agent-skill');
  const status = agent.getByTestId('salsa-agent-status');
  const start = agent.getByTestId('salsa-agent-start');
  const field = (input: string) => agent.getByTestId(`salsa-agent-input-${input}`);
  await choice.selectOption(skill);
  await field('service').fill('nginx');
  await field('region').fill('eu');

  // It gained zone: Start says so, shows zone, and puts the focus there; no run starts.
  await putSkill(page, skill, ['service', 'region', 'zone'], [host.target]);
  await start.click();
  await expect(agent.getByTestId('salsa-agent-input-zone-error')).toHaveText('Fill in zone.');
  expect(await focusedPiece(agent)).toBe('salsa-agent-input-zone');
  await expect(status).toHaveText(`The skill ${skill} changed meanwhile: this is its version 2.`);
  await expect(field('service')).toHaveValue('nginx');
  await expect(field('region')).toHaveValue('eu');

  // It lost region and zone and gained host_name: the old boxes go, the new one says it is empty.
  await putSkill(page, skill, ['service', 'host_name'], [host.target]);
  await field('zone').fill('a');
  await start.click();
  await expect(agent.getByTestId('salsa-agent-input-host_name-error')).toHaveText('Fill in host_name.');
  expect(await focusedPiece(agent)).toBe('salsa-agent-input-host_name');
  await expect(field('region')).toHaveCount(0);
  await expect(field('zone')).toHaveCount(0);
  await expect(status).toHaveText(`The skill ${skill} changed meanwhile: this is its version 3.`);

  // Choosing None and then the skill again shows it as it is now, without a Start.
  await putSkill(page, skill, ['service', 'port'], [host.target]);
  await choice.selectOption('');
  await expect(field('service')).toHaveCount(0);
  await expect(agent.getByLabel(`Task for an agent on ${host.target}`)).toBeVisible();
  await choice.selectOption(skill);
  await expect(field('port')).toBeVisible();
  await expect(field('host_name')).toHaveCount(0);
  await expect(status).toHaveText('');

  // It works on another target only, now: Start unchooses it, and Skill says why, with the focus.
  await field('service').fill('nginx');
  await field('port').fill('80');
  await putSkill(page, skill, ['service', 'port'], [elsewhere.target]);
  await start.click();
  const wrong = agent.getByTestId('salsa-agent-skill-error');
  await expect(wrong).toHaveText(`The skill ${skill} doesn’t work on ${host.target}, so no skill is chosen: say the task in your words.`);
  await expect(choice).toHaveValue('');
  await expect(choice).toHaveAttribute('aria-invalid', 'true');
  expect(await focusedPiece(agent)).toBe('salsa-agent-skill');
  await expect(choice.locator(`option[value="${skill}"]`)).toHaveCount(0);
  await expect(field('port')).toHaveCount(0);

  // On this target again, it is offered once the skills are read again (another is chosen).
  await putSkill(page, skill, ['service'], [host.target]);
  await choice.selectOption(other);
  await expect(wrong).toHaveCount(0);
  await expect(choice.locator(`option[value="${skill}"]`)).toHaveCount(1);
  await choice.selectOption(skill);
  await field('service').fill('nginx');

  // Removed: Start says so on Skill, which no longer offers it, with the focus there.
  const gone = await page.request.delete(`${salsaUrl()}/api/v1/skills/${skill}`, { headers: { 'if-match': '*', 'sec-fetch-site': 'same-origin' } });
  expect(gone.status()).toBe(204);
  await start.click();
  await expect(wrong).toHaveText(`There is no skill ${skill} that you may use any more: it was removed, or is no longer shared with you.`);
  await expect(choice).toHaveValue('');
  expect(await focusedPiece(agent)).toBe('salsa-agent-skill');
  await expect(choice.locator(`option[value="${skill}"]`)).toHaveCount(0);
  await expect(field('service')).toHaveCount(0);

  // Removed before it is chosen (the list was read while it was there): choosing it says so too.
  const last = await page.request.delete(`${salsaUrl()}/api/v1/skills/${other}`, { headers: { 'if-match': '*', 'sec-fetch-site': 'same-origin' } });
  expect(last.status()).toBe(204);
  await choice.selectOption(other);
  await expect(agent.getByTestId('salsa-agent-status').or(wrong).filter({ hasText: `There is no skill ${other} that you may use any more` })).toBeVisible();
  // No run started from any of it, and the task box is still the panel's.
  await expect(agent.getByTestId('salsa-agent-task')).toBeVisible();
  await expect(agent.getByTestId('salsa-agent-steps')).toHaveCount(0);
  expect(vendorRequests(vendor)).toHaveLength(0);
});

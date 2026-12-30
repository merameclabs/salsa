// A task begun in a short chat, on the --dev server with a Claude transcript
// replayed by checks/app/vendor.py: the agent answers the task with a question in words, the panel
// says it waits for the person's reply and the Inbox lists it; the person replies in the panel (Enter
// sends), and the run goes on with the reply, which is the model's next turn as the person's words;
// a message sent while the model thinks reaches its turn after, beside the turn's results; each is a
// step; and the message box goes with the run's end. The same from the keyboard alone; a run's
// Reply (the Runs view's, the Inbox's) and Steps put the keyboard in its agent panel, never in the
// session, whether its tab opens or was open, on a desktop and on a terminal (whose client takes
// the keyboard as it opens), after a full load and after a reload; and axe on the panel with its
// message box, in either theme.
//
// The suite runs three times over on several workers against one server: every provider, target and
// transcript is the test's own, and the panel picks its provider by name.

import { existsSync, rmSync, writeFileSync } from 'node:fs';
import path from 'node:path';

import { type Page, expect, test } from '@playwright/test';

import { type Theme, appUrl, axeViolations, openFromHome, panel, panelElement, panelOpen, screenText, themed, withTheme } from './app-helpers.ts';
import { type Desktop, desktopFor, env, sshTargetFor } from './desktop-helpers.ts';
import {
  type Vendor,
  chooseProvider,
  onlyRunsOf,
  providerName,
  removeProvider,
  setUpProvider,
  startVendor,
  transcriptFile,
  vendorRequests,
} from './app-runs-helpers.ts';

const QUESTION = 'Which word should I type in the window?';

let desktops: Desktop[] = [];
let vendors: Vendor[] = [];
let providers: string[] = [];
let scratch: string[] = [];
let cleanups: (() => void)[] = [];
test.afterEach(async ({ page }) => {
  for (const c of cleanups) c();
  await Promise.all(desktops.map((d) => d.done()));
  for (const v of vendors) v.stop();
  for (const p of providers) await removeProvider(page, p);
  for (const d of scratch) rmSync(d, { recursive: true, force: true });
  desktops = [];
  vendors = [];
  providers = [];
  scratch = [];
  cleanups = [];
});

/** A vendor on the chat's transcript: a question; then, held until the file `go` names exists, a
 * click and the word typed; then the end. Its provider, set up as `page`'s. */
async function chatVendor(page: Page): Promise<{ vendor: Vendor; name: string; go: string }> {
  const tx = transcriptFile(['chat', QUESTION, 'say', 'Typing it.', 'click', 683, 384, '+', 'type', 'chat', 'say', 'I typed chat, and pressed Return.', 'done']);
  scratch.push(tx.dir);
  const go = path.join(tx.dir, 'go');
  const vendor = await startVendor(tx.path, [`1:${go}`]);
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);
  await setUpProvider(page, name, vendor);
  return { vendor, name, go };
}

/** Opens `target` from home, shows its agent panel, and starts `task` on provider `name`. */
async function startTask(page: Page, target: string, name: string, task: string) {
  await page.goto(appUrl());
  await openFromHome(page, target);
  const p = panel(page, target);
  await p.getByTestId('app-session-agent').click();
  const agent = p.getByTestId('app-agent-panel');
  await chooseProvider(agent, name);
  await agent.getByTestId('salsa-agent-task').fill(task);
  await agent.getByTestId('salsa-agent-start').click();
  return agent;
}

test('the agent asks, the person replies in the panel and the run goes on; a message mid-run reaches the next turn @app', async ({ page, context }) => {
  test.setTimeout(150_000);
  const { vendor, name, go } = await chatVendor(page);
  const desk = await desktopFor(env('SALSA_E2E_STATE'));
  desktops.push(desk);
  const task = `Type a word in the window on ${desk.target}`;

  const agent = await startTask(page, desk.target, name, task);
  const steps = agent.getByTestId('salsa-agent-steps');
  // The question is a step, and the run waits for the reply: the box says it is the reply's.
  await expect(steps.getByTestId('salsa-agent-step-model')).toHaveText(`It said: ${QUESTION}`, { timeout: 30_000 });
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('It waits for your reply.', { timeout: 30_000 });
  const box = agent.getByTestId('salsa-agent-message');
  await expect(agent.getByLabel('Your reply to the agent')).toBeVisible();
  expect(vendorRequests(vendor)).toHaveLength(1);

  // The Inbox lists it, with a field for the reply and Steps to its target's panel; the Runs view lists it as needing the person.
  const other = await context.newPage();
  await other.goto(appUrl('inbox'));
  const card = other.getByTestId('app-inbox-replies').getByTestId('app-runs-run').filter({ hasText: task });
  await expect(card).toBeVisible({ timeout: 15_000 });
  await expect(card.getByTestId('app-runs-run-open')).toHaveAccessibleName(`Steps of the run “Type a word in the window…” on ${desk.target}, in its agent panel`);
  await expect(card.getByTestId('app-run-reply')).toHaveAccessibleName(`Your reply to the run “Type a word in the window…” on ${desk.target}`);
  await other.goto(appUrl('runs'));
  const row = other.getByTestId('app-runs-needs').locator(`[data-target="${desk.target}"]`);
  await expect(row.getByTestId('app-runs-run-state')).toHaveText('It answered, and waits for you: reply, or mark the task done.', { timeout: 15_000 });
  await expect(row.getByTestId('app-runs-run-open')).toHaveText('Steps');
  await other.close();

  // An empty reply is refused in place; then the reply, sent with Enter.
  await box.focus();
  await page.keyboard.press('Enter');
  await expect(agent.getByTestId('salsa-agent-message-error')).toHaveText('Write something to send.');
  await expect(agent.getByTestId('salsa-agent-message-error')).toHaveAttribute('role', 'alert');
  // One over the server's limit is refused in place too, naming the limit, and stays in the box.
  const long = 'x'.repeat(20_000);
  await box.fill(long);
  await page.keyboard.press('Enter');
  await expect(agent.getByTestId('salsa-agent-message-error')).toHaveText('This has 20,000 characters: the agent takes at most 4,000. Shorten it.');
  await expect(box).toHaveValue(long);
  await expect(box).toBeFocused();
  expect(vendorRequests(vendor)).toHaveLength(1);
  await box.fill('chat');
  await page.keyboard.press('Enter');
  await expect(steps.getByTestId('salsa-agent-step-message')).toHaveText('You said: chat', { timeout: 15_000 });
  await expect(box).toHaveValue('');
  await expect(box).toBeFocused();
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('Working…');
  await expect(agent.getByLabel('Message to the agent')).toBeVisible();
  // The model's next turn has the reply as the person's words, after its question.
  await expect.poll(() => vendorRequests(vendor).length, { timeout: 15_000 }).toBe(2);
  const second = vendorRequests(vendor)[1]?.body.messages ?? [];
  expect(second.slice(1)).toEqual([
    { role: 'assistant', content: [{ type: 'text', text: QUESTION }] },
    { role: 'user', content: [{ type: 'text', text: 'chat' }] },
  ]);

  // While the model thinks, a message with Send: its turn after has it, after the turn's results.
  await box.fill('Then press Return.');
  await agent.getByTestId('salsa-agent-message-send').click();
  await expect(steps.getByTestId('salsa-agent-step-message')).toHaveText(['You said: chat', 'You said: Then press Return.']);
  expect(existsSync(go)).toBe(false);
  writeFileSync(go, '');
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('Done.', { timeout: 30_000 });
  await expect(steps.getByTestId('salsa-agent-step-ended')).toHaveText('Ended: I typed chat, and pressed Return.');
  const third = vendorRequests(vendor)[2]?.body.messages.at(-1);
  expect(third?.role).toBe('user');
  expect(third?.content.map((c) => c.type)).toEqual(['tool_result', 'tool_result', 'text']);
  expect(third?.content.at(-1)?.text).toBe('Then press Return.');
  // Ended, the run takes no more messages: the box goes.
  await expect(agent.getByTestId('salsa-agent-message-form')).toHaveCount(0);
});

test('the chat from the keyboard alone: Tab from the steps reaches the reply, Enter sends it @app', async ({ page }) => {
  test.setTimeout(150_000);
  const { vendor, name, go } = await chatVendor(page);
  const desk = await desktopFor(env('SALSA_E2E_STATE'));
  desktops.push(desk);
  const agent = await startTask(page, desk.target, name, 'Type a word in the window');
  // Start puts the focus on the steps; the reply box is the next stop.
  await expect(agent.getByTestId('salsa-agent-log')).toBeFocused();
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('It waits for your reply.', { timeout: 30_000 });
  await page.keyboard.press('Tab');
  await expect(agent.getByTestId('salsa-agent-message')).toBeFocused();
  await page.keyboard.type('chat');
  // Shift+Enter is a new line, not a send.
  await page.keyboard.press('Shift+Enter');
  await page.keyboard.type('please');
  await expect(agent.getByTestId('salsa-agent-message')).toHaveValue('chat\nplease');
  await page.keyboard.press('Enter');
  await expect(agent.getByTestId('salsa-agent-step-message')).toHaveText('You said: chat\nplease', { timeout: 15_000 });
  await expect.poll(() => vendorRequests(vendor).length, { timeout: 15_000 }).toBe(2);
  expect(vendorRequests(vendor)[1]?.body.messages.at(-1)).toEqual({ role: 'user', content: [{ type: 'text', text: 'chat\nplease' }] });
  writeFileSync(go, '');
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('Done.', { timeout: 30_000 });
});

test("a run's Reply puts the keyboard in its agent panel's reply box, never in the session; Steps on its steps @app", async ({ page, context }) => {
  test.setTimeout(150_000);
  const second = 'And which colour?';
  const tx = transcriptFile(['chat', QUESTION, 'chat', second, 'say', 'I have both.', 'done']);
  scratch.push(tx.dir);
  const vendor = await startVendor(tx.path);
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);
  await setUpProvider(page, name, vendor);
  const desk = await desktopFor(env('SALSA_E2E_STATE'));
  desktops.push(desk);
  const task = `Ask me two things on ${desk.target}`;
  const agent = await startTask(page, desk.target, name, task);
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('It waits for your reply.', { timeout: 30_000 });

  // A page with no tab of the target: the Runs view's Steps opens it with its agent panel shown and
  // the focus on the reply box, which keeps it once the session has opened beside it.
  const other = await context.newPage();
  await other.goto(appUrl('runs'));
  const row = other.getByTestId('app-runs-needs').locator(`[data-target="${desk.target}"]`);
  await expect(row.getByTestId('app-runs-run-open')).toHaveText('Steps', { timeout: 15_000 });
  await row.getByTestId('app-runs-run-open').click();
  const there = panel(other, desk.target);
  const reply = there.getByTestId('salsa-agent-message');
  await expect(there.getByTestId('app-agent-panel')).toBeVisible();
  await expect(reply).toBeFocused({ timeout: 15_000 });
  await panelOpen(there);
  await expect(reply).toBeFocused();
  await other.keyboard.type('notes.txt');
  await other.keyboard.press('Enter');
  await expect(there.getByTestId('salsa-agent-step-message')).toHaveText('You said: notes.txt', { timeout: 15_000 });
  await expect.poll(() => vendorRequests(vendor).length, { timeout: 15_000 }).toBe(2);
  expect(vendorRequests(vendor)[1]?.body.messages.at(-1)).toEqual({ role: 'user', content: [{ type: 'text', text: 'notes.txt' }] });
  await other.close();

  // The target's tab open, with the keyboard in its session: the Inbox's Steps selects it, and the
  // focus goes to the reply box, not to the session.
  const here = panel(page, desk.target);
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('It waits for your reply.', { timeout: 30_000 });
  await panelOpen(here);
  await panelElement(here).focus();
  await expect(panelElement(here)).toBeFocused();
  await page.getByTestId('app-nav-inbox').click();
  const card = page.getByTestId('app-inbox-replies').getByTestId('app-runs-run').filter({ hasText: task });
  await expect(card).toBeVisible({ timeout: 15_000 });
  await card.getByTestId('app-runs-run-open').click();
  await expect(agent.getByTestId('salsa-agent-message')).toBeFocused({ timeout: 15_000 });
  await page.keyboard.type('Dark, please');
  await page.keyboard.press('Enter');
  await expect(agent.getByTestId('salsa-agent-step-message')).toHaveText(['You said: notes.txt', 'You said: Dark, please'], { timeout: 15_000 });
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('Done.', { timeout: 30_000 });
  expect(vendorRequests(vendor)[2]?.body.messages.at(-1)).toEqual({ role: 'user', content: [{ type: 'text', text: 'Dark, please' }] });

  // Steps of the ended run: beside its recording.
  await onlyRunsOf(page, new Set([desk.target]));
  await panelElement(here).focus();
  await page.getByTestId('app-nav-runs').click();
  const ended = page.getByTestId('app-runs-ended').locator(`[data-target="${desk.target}"]`);
  await expect(ended.getByTestId('app-runs-run-open')).toHaveText('Steps', { timeout: 15_000 });
  await ended.getByTestId('app-runs-run-open').click();
  const steps = page.getByTestId('app-recording-run');
  await expect(steps.getByTestId('salsa-agent-step-message')).toContainText(['You said: notes.txt', 'You said: Dark, please'], { timeout: 15_000 });
});

test("on a terminal target, Reply, a reload and Steps keep the keyboard in the agent panel as the shell opens @app", async ({ page, context }) => {
  test.setTimeout(150_000);
  // A terminal's own: its client takes the keyboard as its terminal is made (ghostty-web's open()
  // too), which, if it took it from the reply box, would send the reply to the host's shell. A
  // target of this test's own on the run's sshd (`sshTargetFor`), since the repeats run side by
  // side.
  const ssh = sshTargetFor(env('SALSA_E2E_STATE'), [], 'chat-ssh');
  cleanups.push(ssh.done);
  const target = ssh.target;
  const second = 'And which colour?';
  const tx = transcriptFile(['chat', QUESTION, 'chat', second, 'say', 'I have both.', 'done']);
  scratch.push(tx.dir);
  const vendor = await startVendor(tx.path);
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);
  await setUpProvider(page, name, vendor);
  const task = `Ask me two things on ${target}`;
  const agent = await startTask(page, target, name, task);
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('It waits for your reply.', { timeout: 30_000 });

  /** Waits until `p`'s terminal has opened and drawn its shell, and the client's second try at
   * the focus (a 0 ms timer) has passed, then says where the focus is. */
  const settled = async (p: Page) => {
    const there = panel(p, target);
    await panelOpen(there);
    await expect.poll(() => screenText(p, `app-panel-${target}`), { timeout: 15_000 }).toContain('$');
    await p.evaluate(() => new Promise((done) => setTimeout(done, 50)));
    return there;
  };

  // A full load of the Runs view, then its Reply: the reply box has the keyboard, and keeps it once
  // the shell has opened beside it; what is typed is the agent's, not the shell's.
  const other = await context.newPage();
  await other.goto(appUrl('runs'));
  const row = other.getByTestId('app-runs-needs').locator(`[data-target="${target}"]`);
  await expect(row.getByTestId('app-runs-run-open')).toHaveText('Steps', { timeout: 15_000 });
  await row.getByTestId('app-runs-run-open').click();
  await expect(other).toHaveURL(/\?focus=agent&run=ru-[0-9a-f]{24}$/);
  let there = await settled(other);
  const reply = there.getByTestId('salsa-agent-message');
  await expect(reply).toBeFocused();
  await other.keyboard.type('notes.txt');
  await expect(reply).toHaveValue('notes.txt');
  await other.keyboard.press('Enter');
  await expect(there.getByTestId('salsa-agent-step-message')).toHaveText('You said: notes.txt', { timeout: 15_000 });
  await expect.poll(() => vendorRequests(vendor).length, { timeout: 15_000 }).toBe(2);
  expect(vendorRequests(vendor)[1]?.body.messages.at(-1)).toEqual({ role: 'user', content: [{ type: 'text', text: 'notes.txt' }] });
  expect(await screenText(other, `app-panel-${target}`)).not.toContain('notes.txt');

  // A reload of the same URL, the run asking again: the reply box once more, after the shell opens.
  await expect(there.getByTestId('salsa-agent-status')).toHaveText('It waits for your reply.', { timeout: 30_000 });
  await other.reload();
  there = await settled(other);
  await expect(there.getByTestId('salsa-agent-message')).toBeFocused();
  await other.keyboard.type('Dark, please');
  await other.keyboard.press('Enter');
  await expect(there.getByTestId('salsa-agent-status')).toHaveText('Done.', { timeout: 30_000 });
  expect(vendorRequests(vendor)[2]?.body.messages.at(-1)).toEqual({ role: 'user', content: [{ type: 'text', text: 'Dark, please' }] });
  expect(await screenText(other, `app-panel-${target}`)).not.toContain('Dark');
  await other.close();

  // A full load of the Runs view in a page with no tab, then Steps of the ended run: beside its
  // recording, with no session opened on the target to read them.
  const last = await context.newPage();
  await onlyRunsOf(last, new Set([target]));
  await last.goto(appUrl('runs'));
  const ended = last.getByTestId('app-runs-ended').locator(`[data-target="${target}"]`);
  await expect(ended.getByTestId('app-runs-run-open').first()).toHaveText('Steps', { timeout: 15_000 });
  await ended.getByTestId('app-runs-run-open').first().click();
  await expect(last.getByTestId('app-recording-run').getByTestId('salsa-agent-status')).toHaveText('Done.', { timeout: 15_000 });
  await expect(last.getByTestId(`app-panel-${target}`)).toHaveCount(0);
});

test('no axe violation on the agent panel while it waits for a reply, in either theme @app', async ({ browser }) => {
  test.setTimeout(180_000);
  const found: string[] = [];
  for (const theme of ['light', 'dark'] as const satisfies readonly Theme[]) {
    const page = await themed(browser, theme);
    const { name } = await chatVendor(page);
    const desk = await desktopFor(env('SALSA_E2E_STATE'));
    desktops.push(desk);
    const agent = await startTask(page, desk.target, name, 'Type a word in the window');
    await expect(agent.getByTestId('salsa-agent-status')).toHaveText('It waits for your reply.', { timeout: 30_000 });
    for (const v of await axeViolations(page)) found.push(`${theme} a run waiting for a reply: ${v}`);
    await agent.getByTestId('salsa-agent-message-send').click();
    await expect(agent.getByTestId('salsa-agent-message-error')).toBeVisible();
    for (const v of await axeViolations(page)) found.push(`${theme} the reply's error: ${v}`);
    const inbox = await page.context().newPage();
    await withTheme(inbox, theme);
    await inbox.goto(appUrl('inbox'));
    await expect(inbox.getByTestId('app-inbox-replies')).toBeVisible({ timeout: 15_000 });
    for (const v of await axeViolations(inbox)) found.push(`${theme} the inbox with a reply waiting: ${v}`);
    await inbox.close();
    await agent.getByTestId('salsa-agent-stop').click();
    await expect(agent.getByTestId('salsa-agent-status')).toHaveText('Stopped.', { timeout: 30_000 });
    await page.context().close();
  }
  expect(found).toEqual([]);
});

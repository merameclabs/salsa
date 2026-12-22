// Read aloud, on the --dev server with a fake LLM provider: the
// agent panel's toggle has the browser's voice (`speechSynthesis`, which this spec stands in for,
// recording each utterance) say the run's answer, its request for a person and its held action, in
// that order; another run that comes to wait for a confirmation is said by its task's first words;
// turned off mid-sentence, it is silent at once (`cancel()`), and says nothing more. The toggle is
// one of the panel's controls, labelled and pressed by the keyboard, axe finds nothing on it in
// either theme, and it is on again after a reload, which says nothing of what came before.
//
// The suite runs three times over on several workers against one server: the targets, the
// providers and the runs are the test's own, and the page sees only its own runs.

import { rmSync } from 'node:fs';

import { type Page, expect, test } from '@playwright/test';

import { type Theme, appUrl, axeViolations, openFromHome, panel, panelOpen, tabTo, themed, withTheme } from './app-helpers.ts';
import { type Desktop, type SshTarget, desktopFor, env, sshTargetFor } from './desktop-helpers.ts';
import { type Vendor, chooseProvider, onlyRunsOn, providerName, removeProvider, setUpProvider, startVendor, stopRunsOn, transcriptFile } from './app-runs-helpers.ts';
import { salsaUrl } from './helpers.ts';

let desktops: Desktop[] = [];
let targets: SshTarget[] = [];
let vendors: Vendor[] = [];
let providers: string[] = [];
let scratch: string[] = [];
let cleanup: Page | null = null;
test.afterEach(async () => {
  const page = cleanup;
  if (page !== null) {
    await stopRunsOn(page, new Set([...desktops.map((d) => d.target), ...targets.map((t) => t.target)]));
    for (const p of providers) await removeProvider(page, p);
  }
  await Promise.all(desktops.map((d) => d.done()));
  for (const t of targets) t.done();
  for (const v of vendors) v.stop();
  for (const d of scratch) rmSync(d, { recursive: true, force: true });
  desktops = [];
  targets = [];
  vendors = [];
  providers = [];
  scratch = [];
  cleanup = null;
});

/** A provider of this test's own on a fake vendor that answers `steps`. */
async function provider(page: Page, steps: (string | number)[]): Promise<string> {
  const transcript = transcriptFile(steps);
  scratch.push(transcript.dir);
  const vendor = await startVendor(transcript.path);
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);
  await setUpProvider(page, name, vendor);
  return name;
}

/** The browser's voice, as this spec stands in for it: what was said (each utterance's text, in
 * order), what is queued (the first being said: an utterance here never ends by itself), and how
 * many times `cancel()` silenced it. */
async function fakeVoice(page: Page): Promise<void> {
  await page.addInitScript(() => {
    const said: string[] = [];
    let queue: string[] = [];
    let cancels = 0;
    class Utterance {
      lang = '';
      readonly text: string;
      constructor(text: string) {
        this.text = text;
      }
    }
    const voice = {
      speak: (u: Utterance) => {
        said.push(u.text);
        queue.push(u.text);
      },
      cancel: () => {
        cancels += 1;
        queue = [];
      },
      get speaking() {
        return queue.length > 0;
      },
      get pending() {
        return queue.length > 1;
      },
      pause: () => {},
      resume: () => {},
      getVoices: () => [],
      addEventListener: () => {},
      removeEventListener: () => {},
    };
    Object.defineProperty(window, 'speechSynthesis', { value: voice, configurable: true });
    Object.defineProperty(window, 'SpeechSynthesisUtterance', { value: Utterance, configurable: true });
    Object.defineProperty(window, 'aloud', { value: { said, queued: () => [...queue], cancels: () => cancels } });
  });
}

type Aloud = { said: string[]; queued: () => string[]; cancels: () => number };
const said = (page: Page) => page.evaluate(() => [...(window as unknown as { aloud: Aloud }).aloud.said]);
const queued = (page: Page) => page.evaluate(() => (window as unknown as { aloud: Aloud }).aloud.queued());
const cancels = (page: Page) => page.evaluate(() => (window as unknown as { aloud: Aloud }).aloud.cancels());

test("with Read aloud on, a run's answer, its request and its held action are said in order, another run's confirmation is said by its task, and off is silent at once @app", async ({ browser }) => {
  test.setTimeout(180_000);
  const page = await themed(browser, 'light');
  cleanup = page;
  await fakeVoice(page);
  // The panel's run, on a prod desktop: an answer in Markdown, a request for a person that no one
  // takes (it ends after 10 s), then a click, which the built-in policy holds; declined, it ends.
  const reason = 'Sign in to the *test bank*, please';
  const name = await provider(page, [
    'say', '## The bank\n\nThe login page is **open**.\n\n- It asks for a password.',
    'ask_person', 'login', reason, 'with', 'wait_seconds', '10',
    'click', 100, 100,
    'say', 'Stopped, as you asked.', 'done',
  ]);
  // Another run, on a prod SSH target: its command waits for a confirmation.
  const other = await provider(page, ['shell', 'date', 'say', 'Printed.', 'done']);
  const desk = await desktopFor(env('SALSA_E2E_STATE'), [], ['--tag', 'prod']);
  desktops.push(desk);
  const ssh = sshTargetFor(env('SALSA_E2E_STATE'), ['--tag', 'prod'], 'run-ssh');
  targets.push(ssh);
  await onlyRunsOn(page, new Set([desk.target, ssh.target]), new Set([name, other]));

  await page.goto(appUrl());
  await openFromHome(page, desk.target);
  const p = panel(page, desk.target);
  await panelOpen(p);
  await p.getByTestId('app-session-agent').click();
  const agent = p.getByTestId('app-agent-panel');
  await chooseProvider(agent, name);

  // The toggle: one of the panel's controls, named, and pressed from the keyboard.
  const toggle = agent.getByTestId('app-agent-aloud');
  await expect(toggle).toHaveAccessibleName('Read aloud');
  await expect(toggle).toHaveAttribute('aria-pressed', 'false');
  await agent.getByTestId('salsa-agent-task').focus();
  await tabTo(page, 'app-agent-aloud', true);
  await page.keyboard.press('Space');
  await expect(toggle).toHaveAttribute('aria-pressed', 'true');
  await expect(toggle).toBeFocused();

  await agent.getByTestId('salsa-agent-task').fill('Open the test bank');
  await agent.getByTestId('salsa-agent-start').click();
  const answer = 'The bank. The login page is open. It asks for a password.';
  const request = 'The agent asks you to sign in. The agent says: Sign in to the test bank, please.';
  await expect.poll(() => said(page), { timeout: 30_000 }).toEqual([answer, request]);
  await expect(agent.getByTestId('salsa-agent-held')).toBeVisible({ timeout: 60_000 });
  const held = 'The agent wants to click at (100, 100), waiting for you.';
  await expect.poll(() => said(page)).toEqual([answer, request, held]);

  // Another run comes to wait for the person: said by its task's first words, after what is said.
  const r = await page.request.post(`${salsaUrl()}/api/v1/runs`, {
    headers: { 'sec-fetch-site': 'same-origin' },
    data: { target: ssh.target, provider: other, task: 'Print the date on the build server, please' },
  });
  expect(r.status(), await r.text()).toBe(201);
  const announced = 'The run “Print the date on the build…” waits for you to confirm an action.';
  await expect.poll(() => said(page), { timeout: 30_000 }).toEqual([answer, request, held, announced]);

  // Off mid-sentence (the voice still says the first, with the rest queued): silent at once.
  expect(await queued(page)).toEqual([answer, request, held, announced]);
  await toggle.click();
  await expect(toggle).toHaveAttribute('aria-pressed', 'false');
  expect(await cancels(page)).toBe(1);
  expect(await queued(page)).toEqual([]);
  // And nothing more: the run declined, its last words aren't said.
  await agent.getByTestId('salsa-agent-decline').click();
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('Done.', { timeout: 30_000 });
  await expect(agent.getByTestId('salsa-agent-step-model').last()).toContainText('Stopped, as you asked.');
  expect(await said(page)).toEqual([answer, request, held, announced]);

  // On again, it holds across a reload, which says nothing of what came before; axe finds nothing
  // on it, in either theme.
  await toggle.click();
  const found: string[] = [];
  for (const theme of ['light', 'dark'] as const satisfies readonly Theme[]) {
    await withTheme(page, theme);
    await page.reload();
    await expect(page.locator('html')).toHaveAttribute('data-theme', theme);
    const again = panel(page, desk.target).getByTestId('app-agent-panel');
    await expect(again.getByTestId('salsa-agent-status')).toHaveText('Done.', { timeout: 30_000 });
    await expect(again.getByTestId('app-agent-aloud')).toHaveAttribute('aria-pressed', 'true');
    for (const v of await axeViolations(page)) found.push(`${theme}: ${v}`);
  }
  expect(found).toEqual([]);
  expect(await said(page)).toEqual([]);
});

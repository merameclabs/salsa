// Talk: the agent panel listens, finds each utterance in the browser,
// sends its words to the run, and its answer is said by Read aloud, during which nothing is heard.
//
// Chromium's fake microphone plays a WAV file once (`%noloop`) from when Talk turns on: two tones
// (two utterances, each followed by silence) become two messages to the running run, one turn of
// the model's; its answer is spoken (this spec stands in for `speechSynthesis`, and says when the
// voice has finished), and a tone played meanwhile is never transcribed (the fake OpenAI counts
// the clips); then "Stop." alone pauses the run's session and is no message, while "Stop the
// import when it's done." is one. After three minutes of silence (the page's clock jumps) Talk
// turns itself off, and says so in the panel; the tab's title says "Listening" while it is on;
// and Escape turns it off. Words said while the start or the message before them is on its way
// (the spec holds the request until both utterances are heard) wait for it and go in turn, and
// what was typed in the message box stays.
//
// The spec has its own --dev server: speech to text is the instance's.

import { type ChildProcess } from 'node:child_process';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';

import { type Page, expect, test as base } from '@playwright/test';

import { appUrl, axeViolations, openFromHome, panel, panelOpen } from './app-helpers.ts';
import { type Step, type Vendor, chooseProvider, startVendor, vendorRequests } from './app-runs-helpers.ts';
import { fakeMicrophone, serve, speechProvider, stopServer, wav } from './app-speech-helpers.ts';
import { type Desktop, desktopFor } from './desktop-helpers.ts';

/** What the fake OpenAI hears in each clip, in turn. */
const HEARD = ['Open the test bank.', 'Then sign in.', 'Stop.', 'Stop the import when it’s done.'];
const ANSWER = 'Which account should I sign in with?';

/** The microphone's sound, from when Talk turns on: [seconds, tone]. The answer is spoken from
 * about 8 s (both messages, then the model's turn); the third tone is played while it is, the last
 * two once it has been said. */
const SOUND: readonly (readonly [number, boolean])[] = [
  [1, false], [1, true], [1.5, false], [1, true], // two utterances, from 1 s and from 3.5 s
  [15.5, false], [1.5, true], // from 20 s: while the answer is spoken
  [6.5, false], [1, true], // from 28 s: "Stop."
  [10, false], [1.5, true], // from 39 s: "Stop the import when it's done."
  [5, false],
];
/** By when the answer must be spoken (the third tone comes after), and when the voice finishes. */
const SPOKEN_BY_MS = 19_000;
const SPOKEN_UNTIL_MS = 23_500;

const test = base.extend<object, { sound: string }>({
  sound: [
    // eslint-disable-next-line no-empty-pattern
    async ({}, use) => {
      const dir = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-talk-'));
      const file = path.join(dir, 'talk.wav');
      wav(file, SOUND);
      await use(file);
      rmSync(dir, { recursive: true, force: true });
    },
    { scope: 'worker' },
  ],
  launchOptions: [
    async ({ launchOptions, sound }, use) => {
      await use({ ...launchOptions, args: [...(launchOptions.args ?? []), ...fakeMicrophone(`${sound}%noloop`)] });
    },
    { scope: 'worker' },
  ],
});
// axe's script goes in by Playwright's own hand, which the app's CSP (Trusted Types) refuses.
test.use({ permissions: ['microphone'], bypassCSP: true });

let server: ChildProcess | null = null;
let state = '';
let desk: Desktop | null = null;
let scratch = '';
const vendors: Vendor[] = [];

test.afterEach(async () => {
  for (const v of vendors.splice(0)) v.stop();
  await desk?.done();
  desk = null;
  await stopServer(server);
  server = null;
  for (const d of [state, scratch]) if (d) rmSync(d, { recursive: true, force: true });
  state = scratch = '';
});

type Voice = { said: string[]; finish: () => void };

/** The spec's own server and desktop, a model on the transcript `steps` (a look at the screen
 * first, held until the file `go` exists), its speech to text the fake OpenAI's `HEARD`, and the
 * desktop's agent panel open on that model. */
async function talkPanel(page: Page, steps: readonly Step[], holds: readonly string[] = []) {
  state = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-talk-state-'));
  let url: string;
  ({ child: server, url } = await serve(state));
  desk = await desktopFor(state);
  scratch = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-talk-holds-'));
  const go = path.join(scratch, 'go');
  const model = await startVendor(steps, [`0:${go}`, ...holds.map((h) => `${h}:${path.join(scratch, `hold-${h}`)}`)]);
  vendors.push(model);
  const made = await page.request.put(`${url}/api/v1/admin/providers/claude`, {
    headers: { 'if-none-match': '*', 'sec-fetch-site': 'same-origin' },
    data: { kind: 'anthropic', model: 'claude-opus-5-5', base_url: `http://127.0.0.1:${model.port}`, roles: [], key: model.key },
  });
  expect(made.status(), await made.text()).toBe(201);
  const whisper = await speechProvider(page, url, HEARD);
  vendors.push(whisper);
  const on = await page.request.put(`${url}/api/v1/admin/speech`, { headers: { 'if-match': '*', 'sec-fetch-site': 'same-origin' }, data: { provider: 'whisper' } });
  expect(on.status(), await on.text()).toBe(200);
  const clips = () => vendorRequests(whisper).length;
  await page.goto(appUrl('', url));
  await openFromHome(page, desk.target);
  const p = panel(page, desk.target);
  await panelOpen(p);
  await p.getByTestId('app-session-agent').click();
  const agent = p.getByTestId('app-agent-panel');
  await chooseProvider(agent, 'claude');
  return { agent, model, go, clips };
}

/** Holds `page`'s requests to `pattern` until both utterances have been transcribed and their
 * words had time to reach the panel, so that the second is said while the request is on its way. */
async function holdUntilBothHeard(page: Page, pattern: string, clips: () => number): Promise<void> {
  await page.route(pattern, async (route) => {
    if (route.request().method() === 'POST') {
      await expect.poll(clips, { timeout: 20_000 }).toBe(2);
      await new Promise((resolve) => setTimeout(resolve, 1500));
    }
    await route.continue();
  });
}

test('with Talk on, two utterances are two messages, the answer is spoken unheard, "Stop" pauses, and silence turns it off @app', async ({ page }) => {
  test.setTimeout(180_000);

  // The browser's voice, as this spec stands in for it: each line is said until the spec finishes it.
  await page.addInitScript(() => {
    const said: string[] = [];
    let queue: string[] = [];
    const voice = {
      speak: (u: { text: string }) => {
        said.push(u.text);
        queue.push(u.text);
      },
      cancel: () => {
        queue = [];
      },
      get speaking() {
        return queue.length > 0;
      },
      get pending() {
        return queue.length > 1;
      },
      getVoices: () => [],
      addEventListener: () => {},
      removeEventListener: () => {},
    };
    class Utterance {
      lang = '';
      readonly text: string;
      constructor(text: string) {
        this.text = text;
      }
    }
    Object.defineProperty(window, 'speechSynthesis', { value: voice, configurable: true });
    Object.defineProperty(window, 'SpeechSynthesisUtterance', { value: Utterance, configurable: true });
    Object.defineProperty(window, 'voice', { value: { said, finish: () => (queue = []) } });
  });
  const spoken = () => page.evaluate(() => [...(window as unknown as { voice: Voice }).voice.said]);
  // The page's clock runs as the real one, until the spec moves it on.
  await page.clock.install();

  // The run's model: a look at the screen, held until the spec says (so that both messages reach
  // its next turn), then the answer, which asks; then a turn that never comes.
  const { agent, model, go, clips } = await talkPanel(page, ['screenshot', 'chat', ANSWER, 'say', 'Done.', 'done'], ['2']);
  await agent.getByTestId('salsa-agent-task').fill('Import the accounts into the test bank');
  await agent.getByTestId('salsa-agent-start').click();
  await expect(agent.getByTestId('salsa-agent-state')).toHaveText('Working', { timeout: 30_000 });

  // Talk: a toggle in the panel's head, named; on, it says Listening there and in the tab's title.
  const toggle = agent.getByTestId('app-agent-talk');
  const status = agent.getByTestId('app-agent-talk-state');
  await expect(toggle).toHaveAccessibleName('Talk');
  await expect(toggle).toHaveAttribute('aria-pressed', 'false');
  const start = Date.now();
  await toggle.click();
  await expect(toggle).toHaveAttribute('aria-pressed', 'true');
  await expect(status).toHaveText('Listening');
  await expect(page).toHaveTitle(/^Listening · /);
  // Read aloud is on with it.
  await expect(agent.getByTestId('app-agent-aloud')).toHaveAttribute('aria-pressed', 'true');
  expect(await axeViolations(page)).toEqual([]);

  // Two utterances, each then silence: two messages to the running run, as typed ones show.
  const messages = agent.getByTestId('salsa-agent-step-message');
  await expect(messages).toHaveText(['You said: Open the test bank.', 'You said: Then sign in.'], { timeout: 20_000 });
  expect(clips()).toBe(2);
  // Both reach the model's next turn; its answer is spoken.
  writeFileSync(go, '');
  await expect.poll(spoken, { timeout: 15_000 }).toEqual([ANSWER]);
  expect(Date.now() - start, 'the answer must be spoken before the third tone plays').toBeLessThan(SPOKEN_BY_MS);
  const turn = vendorRequests(model)[1]?.body.messages.at(-1);
  expect(turn?.content.filter((c) => c.type === 'text').map((c) => c.text)).toEqual(HEARD.slice(0, 2));

  // While it is spoken, the third tone plays, and isn't sent.
  await expect.poll(() => Date.now() - start, { timeout: 30_000 }).toBeGreaterThan(SPOKEN_UNTIL_MS);
  expect(clips()).toBe(2);
  await page.evaluate(() => (window as unknown as { voice: Voice }).voice.finish());

  // "Stop." alone pauses the run's session, and is no message.
  // (The run asks, so its pill still says it waits for the person; Hand back is there for Pause.)
  await expect(status).toHaveText('Listening. Paused, as you said.', { timeout: 20_000 });
  await expect(agent.getByTestId('salsa-agent-hand-back')).toBeVisible();
  await expect(agent.getByTestId('salsa-agent-pause')).toHaveCount(0);
  expect(clips()).toBe(3);
  // "Stop the import when it's done." is a message: the run goes on with it, paused.
  await expect(messages).toHaveText(['You said: Open the test bank.', 'You said: Then sign in.', `You said: ${HEARD[3]}`], { timeout: 20_000 });
  await expect(agent.getByTestId('salsa-agent-state')).toHaveText('Paused');
  expect(clips()).toBe(4);

  // Three minutes of silence: Talk turns itself off, and says so.
  await page.clock.fastForward('03:01');
  await expect(toggle).toHaveAttribute('aria-pressed', 'false');
  await expect(status).toHaveText('Talk turned off after 3 minutes of silence.');
  await expect(page).not.toHaveTitle(/Listening/);
  expect(clips()).toBe(4);

  // Escape turns it off too.
  await toggle.click();
  await expect(status).toHaveText('Listening');
  await page.keyboard.press('Escape');
  await expect(toggle).toHaveAttribute('aria-pressed', 'false');
  await expect(status).toHaveText('');
  await expect(page).not.toHaveTitle(/Listening/);
});

test('with no run open, an utterance said while the run starts is a message to it @app', async ({ page }) => {
  test.setTimeout(120_000);
  // The model looks at the screen, and is held there: the run goes on.
  const { agent, clips } = await talkPanel(page, ['screenshot', 'done']);
  await holdUntilBothHeard(page, '**/api/v1/runs', clips);
  await agent.getByTestId('app-agent-talk').click();
  await expect(agent.getByTestId('salsa-agent-run-task')).toHaveAttribute('title', `On claude (claude-opus-5-5): ${HEARD[0]}`, { timeout: 30_000 });
  await expect(agent.getByTestId('salsa-agent-step-message')).toHaveText([`You said: ${HEARD[1]}`], { timeout: 15_000 });
  expect(clips()).toBe(2);
});

test('an utterance said while a message is on its way is sent after it, and what was typed stays @app', async ({ page }) => {
  test.setTimeout(120_000);
  const { agent, clips } = await talkPanel(page, ['screenshot', 'done']);
  await agent.getByTestId('salsa-agent-task').fill('Import the accounts into the test bank');
  await agent.getByTestId('salsa-agent-start').click();
  await expect(agent.getByTestId('salsa-agent-state')).toHaveText('Working', { timeout: 30_000 });
  const box = agent.getByTestId('salsa-agent-message');
  await box.fill('my typed draft');
  await holdUntilBothHeard(page, '**/api/v1/runs/*/messages', clips);
  await agent.getByTestId('app-agent-talk').click();
  await expect(agent.getByTestId('salsa-agent-step-message')).toHaveText([`You said: ${HEARD[0]}`, `You said: ${HEARD[1]}`], { timeout: 30_000 });
  await expect(box).toHaveValue('my typed draft');
});

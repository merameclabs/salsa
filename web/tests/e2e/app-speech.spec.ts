// Speak to an agent: a task or a message said aloud, transcribed by the
// provider an admin chose, put in the field for the person to read, edit and send.
//
// With no provider for speech there is no microphone; an admin chooses one under Agents, LLM
// providers (Speech to text), and New task has one. The person presses it, speaks (Chromium's fake
// audio capture plays a tone from a WAV file), sees the level, presses it again, and the fake
// OpenAI's words are in the task; Start runs them. The run asks something, and the agent panel's
// reply box has its microphone too: the words go there, and Send sends them. At a phone's width
// the microphone works as well, and axe passes on it in both themes.
//
// The spec has its own --dev server: speech to text is the instance's, and the suite's shared
// server is every worker's.

import { type ChildProcess } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';

import { type Page, expect, test as base } from '@playwright/test';

import { type Theme, appUrl, axeViolations, chooseTarget, withTheme } from './app-helpers.ts';
import { type Vendor, startVendor, vendorRequests } from './app-runs-helpers.ts';
import { fakeMicrophone, serve, speechProvider as whisper, stopServer, wav } from './app-speech-helpers.ts';
import { type Desktop, desktopFor } from './desktop-helpers.ts';

/** What the fake OpenAI hears in each clip, in turn. */
const TASK_WORDS = 'Type the word salsa in the open window';
const REPLY_WORDS = 'The word is salsa';
const QUESTION = 'Which word should I type?';

// The worker's browser takes its microphone from the tone, and asks no one whether it may.
const test = base.extend<object, { tone: string }>({
  tone: [
    // eslint-disable-next-line no-empty-pattern
    async ({}, use) => {
      const dir = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-tone-'));
      const file = path.join(dir, 'tone.wav');
      wav(file, [[1, true]]);
      await use(file);
      rmSync(dir, { recursive: true, force: true });
    },
    { scope: 'worker' },
  ],
  launchOptions: [
    async ({ launchOptions, tone }, use) => {
      await use({ ...launchOptions, args: [...(launchOptions.args ?? []), ...fakeMicrophone(tone)] });
    },
    { scope: 'worker' },
  ],
});
// axe's script goes in by Playwright's own hand, which the app's CSP (Trusted Types) refuses.
test.use({ permissions: ['microphone'], bypassCSP: true });

let server: ChildProcess | null = null;
let state = '';
let url = '';
let desk: Desktop | null = null;
const vendors: Vendor[] = [];

test.beforeEach(async () => {
  test.setTimeout(120_000);
  state = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-speech-'));
  ({ child: server, url } = await serve(state));
});

test.afterEach(async () => {
  await stopServer(server);
  server = null;
  for (const v of vendors.splice(0)) v.stop();
  await desk?.done();
  desk = null;
  if (state) rmSync(state, { recursive: true, force: true });
  state = '';
});

/** A fake OpenAI whose transcriptions are `said`, in turn: set up as the provider `whisper`. */
async function speechProvider(page: Page, said: readonly string[]): Promise<Vendor> {
  const vendor = await whisper(page, url, said);
  vendors.push(vendor);
  return vendor;
}

/** Presses `mic`, sees it listen with a level, and presses it again once it has heard the tone. */
async function speak(mic: ReturnType<Page['getByTestId']>): Promise<void> {
  await mic.click();
  await expect(mic).toHaveAttribute('data-state', 'listening');
  await expect(mic).toHaveAttribute('aria-pressed', 'true');
  // The level follows the tone: what is recorded has the tone in it by then.
  await expect.poll(async () => Number(await mic.evaluate((b) => (b as HTMLElement).style.getPropertyValue('--level') || '0')), { timeout: 10_000 }).toBeGreaterThan(0);
  await mic.click();
}

/** The clips the fake OpenAI was sent: each request's path and the head of its multipart body. */
function clipsTo(vendor: Vendor): { path: string; text: string }[] {
  return vendorRequests(vendor).map((r) => ({ path: r.path, text: (r.body as unknown as { text: string }).text }));
}

test('an admin turns speech on, and a task and a reply said aloud go into their fields and are sent as typed @app', async ({ page }) => {
  const runVendor = await startVendor(['chat', QUESTION, 'say', 'I typed it.', 'done']);
  vendors.push(runVendor);
  desk = await desktopFor(state);
  const made = await page.request.put(`${url}/api/v1/admin/providers/claude`, {
    headers: { 'if-none-match': '*', 'sec-fetch-site': 'same-origin' },
    data: { kind: 'anthropic', model: 'claude-opus-5-5', base_url: `http://127.0.0.1:${runVendor.port}`, roles: [], key: runVendor.key },
  });
  expect(made.status(), await made.text()).toBe(201);
  const speech = await speechProvider(page, [TASK_WORDS, REPLY_WORDS]);

  // With no provider for speech, New task has no microphone.
  await page.goto(appUrl('runs', url));
  const task = page.getByTestId('app-runs-new-task');
  await expect(task).toBeVisible();
  await expect(page.getByTestId('app-runs-new-mic')).toHaveCount(0);

  // An admin chooses the provider that transcribes, under LLM providers.
  await page.goto(appUrl('admin/providers', url));
  const choice = page.getByTestId('app-speech-provider');
  await expect(choice.locator('option')).toHaveText(['Off', 'whisper (gpt-6.2-sol)']);
  await choice.selectOption('whisper');
  await expect(page.getByTestId('app-speech-model')).toHaveValue('gpt-4o-transcribe');
  await page.getByTestId('app-speech-save').click();
  await expect(page.getByTestId('app-speech-status')).toHaveText('Speech to text is on: whisper transcribes, with gpt-4o-transcribe.');

  // New task has its microphone now: the words said go into the task, after what was typed.
  await page.goto(appUrl('runs', url));
  const mic = page.getByTestId('app-runs-new-mic');
  await expect(mic).toHaveAccessibleName('Say it aloud');
  await chooseTarget(page, 'app-runs-new-target', desk.target);
  await page.getByTestId('app-runs-new-provider').selectOption('claude');
  await task.fill('Please:');
  await speak(mic);
  await expect(task).toHaveValue(`Please: ${TASK_WORDS}`);
  await expect(task).toBeFocused();
  await expect(mic).toHaveAttribute('data-state', 'idle');
  // The clip went to OpenAI's transcription endpoint as a WebM file, with the model chosen.
  const clips = clipsTo(speech);
  expect(clips).toHaveLength(1);
  expect(clips[0]!.path).toBe('/v1/audio/transcriptions');
  expect(clips[0]!.text).toContain('gpt-4o-transcribe');
  expect(clips[0]!.text).toContain('filename="clip.webm"\r\nContent-Type: audio/webm');
  // Nothing was sent to an agent by the microphone: the run starts with Start.
  expect(vendorRequests(runVendor)).toHaveLength(0);
  await page.getByTestId('app-runs-new-start').click();
  await expect.poll(() => vendorRequests(runVendor).length, { timeout: 30_000 }).toBeGreaterThan(0);
  expect(JSON.stringify(vendorRequests(runVendor)[0]!.body.messages[0])).toContain(`Please: ${TASK_WORDS}`);

  // The run asks; its agent panel's reply box has a microphone, whose words are sent with Send.
  await page.getByTestId('app-runs-new-started').click();
  const agent = page.locator('salsa-agent');
  const reply = agent.getByTestId('salsa-agent-message');
  await expect(reply).toBeVisible({ timeout: 30_000 });
  await expect(agent.getByTestId('salsa-agent-state')).toHaveText('Waiting for you', { timeout: 30_000 });
  const replyMic = agent.getByTestId('salsa-agent-message-mic');
  await expect(replyMic).toHaveAccessibleName('Say it aloud');
  await speak(replyMic);
  await expect(reply).toHaveValue(REPLY_WORDS);
  await expect(reply).toBeFocused();
  expect(vendorRequests(runVendor)).toHaveLength(1);
  await agent.getByTestId('salsa-agent-message-send').click();
  await expect.poll(() => vendorRequests(runVendor).length, { timeout: 30_000 }).toBeGreaterThan(1);
  expect(JSON.stringify(vendorRequests(runVendor)[1]!.body.messages.at(-1))).toContain(REPLY_WORDS);
  expect(clipsTo(speech)).toHaveLength(2);

  // Turned off, the microphone is gone again.
  await page.goto(appUrl('admin/providers', url));
  await expect(page.getByTestId('app-speech-provider')).toHaveValue('whisper');
  await page.getByTestId('app-speech-provider').selectOption('');
  await page.getByTestId('app-speech-save').click();
  await expect(page.getByTestId('app-speech-status')).toHaveText('Speech to text is off.');
  await page.goto(appUrl('runs', url));
  await expect(page.getByTestId('app-runs-new-task')).toBeVisible();
  await expect(page.getByTestId('app-runs-new-mic')).toHaveCount(0);
});

for (const theme of ['light', 'dark'] as const satisfies readonly Theme[]) {
  test(`the microphone works at a phone's width, and axe passes on it, in the ${theme} theme @app`, async ({ page }) => {
    desk = await desktopFor(state);
    const runVendor = await startVendor(['say', 'Done.', 'done']);
    vendors.push(runVendor);
    const made = await page.request.put(`${url}/api/v1/admin/providers/claude`, {
      headers: { 'if-none-match': '*', 'sec-fetch-site': 'same-origin' },
      data: { kind: 'anthropic', model: 'claude-opus-5-5', base_url: `http://127.0.0.1:${runVendor.port}`, roles: [], key: runVendor.key },
    });
    expect(made.status(), await made.text()).toBe(201);
    await speechProvider(page, [TASK_WORDS]);
    const on = await page.request.put(`${url}/api/v1/admin/speech`, { headers: { 'if-match': '*', 'sec-fetch-site': 'same-origin' }, data: { provider: 'whisper' } });
    expect(on.status(), await on.text()).toBe(200);

    await withTheme(page, theme);
    await page.setViewportSize({ width: 390, height: 844 });
    await page.goto(appUrl('runs', url));
    await expect(page.locator('html')).toHaveAttribute('data-theme', theme);
    const mic = page.getByTestId('app-runs-new-mic');
    await expect(mic).toBeVisible();
    expect(await axeViolations(page)).toEqual([]);
    await speak(mic);
    await expect(page.getByTestId('app-runs-new-task')).toHaveValue(TASK_WORDS);
    expect(await axeViolations(page)).toEqual([]);
    // The page doesn't scroll sideways at this width.
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
  });
}

// Skills by demonstration: a person teaches a skill by doing the
// task once on a desktop, and Salsa's provider drafts it.
//
// - On the --dev server, with a fake vendor (checks/app/vendor.py) whose first answer is the
//   model's `write_skill` and whose next are a run's: the person opens a fresh testenv desktop
//   (an xev window in its middle sees its keys), chooses Teach a skill from the Session menu,
//   clicks the window, types a word and presses Return, and stops. The dialog lists the three
//   steps; the person names the typed word as the input `word` and drafts the skill. The model's
//   request (the vendor's log) has each step in words with its screen, and the input; the Skills
//   page's New skill dialog opens with the draft, which the person edits and saves. A run from it
//   in Runs, with another word as its input, is told the instructions and the word, and types it
//   in the window: the task repeated.
// - All that the person typed is a secret, whose value isn't said or sent, until they say it is
//   none, each by itself, from the keyboard too; a slip is left out; a click shows where it was.
// - A password is in no step, request, skill, store or audit, though the desktop draws the user name
//   while it is typed, which Salsa takes for the password shown: with looks read at once and late,
//   on both canvases.
// - One press unticks exactly those the screen showed, and one takes it back: a password a prompt
//   showed stays a secret until that press, and is in the list the person reads before it.
// - The dialog says which of them the screen showed, and not one it showed nothing of, or stars for,
//   however short and over a lossy picture; nor with the worker that reads the screen kept busy, so
//   that it comes to each act after what was typed is drawn. Nothing on the screen changes between
//   Teach a skill and the first key.
// - The dialog refuses an input name with no letter in it where it is typed; a provider that
//   can't draft says why in the dialog, which stays open to draft again; Cancel teaches nothing;
//   Cancel, Discard and Escape give the keyboard back to the desktop.
// - The Session menu's Send the Windows key is a step (a modifier pressed alone), on VNC and RDP.
// - A provider set up while the dialog is open is offered once the person is back in its tab.
// - On an RDP desktop in physical mode (scancodes), what the person types is steps as on VNC.
// - Stop waits for no search of the screens; a Draft does, and sends whole covers where one failed.
//
// The suite runs three times over on several workers against the same server: the desktop, the
// provider and the skill are the test's own, and the pages see only this test's (`onlyRunsOn`).

import { type ChildProcess } from 'node:child_process';
import { randomBytes } from 'node:crypto';
import { readFileSync, readdirSync } from 'node:fs';
import path from 'node:path';

import { type Locator, type Page, expect, test } from '@playwright/test';

import { appUrl, auditEntries, panel, panelDrawn, panelOpen, panelPoint, chooseTarget } from './app-helpers.ts';
import { type Vendor, onlyRunsOn, providerName, removeProvider, setUpProvider, startVendor, stopRunsOn, vendorRequests } from './app-runs-helpers.ts';
import { desktopInput, desktopKeyboard, desktopRgb, withPreferences } from './desktop-app-helpers.ts';
import { type Desktop, desktopFor, env, fileHolds, keyEvents, rdpDesktopFor, rest, startXev, typeKeys } from './desktop-helpers.ts';
import { salsaUrl } from './helpers.ts';

let desktops: Desktop[] = [];
let vendors: Vendor[] = [];
let providers: string[] = [];
let skills: string[] = [];
let children: ChildProcess[] = [];
test.afterEach(async ({ page }) => {
  for (const c of children) c.kill();
  await stopRunsOn(page, new Set(desktops.map((d) => d.target)));
  await Promise.all(desktops.map((d) => d.done()));
  for (const v of vendors) v.stop();
  for (const p of providers) await removeProvider(page, p);
  for (const s of skills) await page.request.delete(`${salsaUrl()}/api/v1/skills/${s}`, { headers: { 'if-match': '*', 'sec-fetch-site': 'same-origin' } });
  desktops = [];
  vendors = [];
  providers = [];
  skills = [];
  children = [];
});

/** A fresh desktop with an xev window in its middle, opened in its tab: the panel, the window's
 * middle in desktop pixels, and the letters the window saw typed. */
async function openDesktop(page: Page): Promise<{ p: Locator; target: string; x: number; y: number; typed: () => string }> {
  const desk = await desktopFor(env('SALSA_E2E_STATE'));
  desktops.push(desk);
  const v = desk.vnc;
  const [x, y] = [Math.round(v.width / 2), Math.round(v.height / 2)];
  const xev = startXev(v, ['-geometry', `400x300+${x - 200}+${y - 150}`, '-event', 'keyboard']);
  children.push(xev.child);
  await page.goto(appUrl(`targets/${desk.target}`));
  const p = panel(page, desk.target);
  await panelOpen(p, 30_000);
  await panelDrawn(p);
  const typed = () =>
    keyEvents(xev.out())
      .filter((e) => /^press (.|Return)$/.test(e))
      .map((e) => (e === 'press Return' ? '\n' : e.slice(-1)))
      .join('');
  return { p, target: desk.target, x, y, typed };
}

/** Chooses Teach a skill from the panel's Session menu: where desktop pixel (x, y) is on the page
 * then, once the desktop has its size beside the strip (which takes room above it, and the fitted
 * desktop shrinks: two reads two frames apart agree). */
async function teach(p: Locator, x: number, y: number): Promise<{ x: number; y: number }> {
  await p.getByTestId('app-session-menu').click();
  await p.getByTestId('app-session-menu-teach').click();
  await expect(p.getByTestId('app-teach-count')).toHaveText('Teaching a skill: 0 steps so far. Do the task once, then press Stop to check the steps.');
  let last = await panelPoint(p, x, y);
  await expect
    .poll(async () => {
      // Two frames between reads: a resize the strip made is drawn by then.
      await p.page().evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
      const now = await panelPoint(p, x, y);
      const same = now.x === last.x && now.y === last.y;
      last = now;
      return same;
    })
    .toBe(true);
  return last;
}

test('a person does a task once on a desktop, the model drafts a skill from it, the person edits and saves it, and a run from it repeats the task @app', async ({ page }) => {
  test.setTimeout(180_000);
  const suffix = randomBytes(4).toString('hex');
  const name = `e2e-taught-${suffix}`;
  skills.push(name);
  const { p, target, x, y, typed } = await openDesktop(page);
  const word = `kiwi${suffix.replace(/[^0-9]/g, '').slice(0, 3)}`;
  const again = `pear${suffix.replace(/[^0-9]/g, '').slice(0, 3)}`;
  const instructions = '1. Click the window in the middle of the screen.\n2. Type the input `word`, then press Return.';
  const draft = { name, description: 'Types a word in the window', instructions, inputs: ['word'] };
  // This time's word stands in it as the input's example.
  const description = `${draft.description} (word: such as "${word}")`;
  // The model's first answer is the draft; the run's, the task again with the run's word.
  const vendor = await startVendor(['tool', 'write_skill', JSON.stringify(draft), 'click', x, y, '+', 'type', again, '+', 'key', 'Return', 'say', 'Typed it.', 'done']);
  vendors.push(vendor);
  const provider = providerName();
  providers.push(provider);
  await setUpProvider(page, provider, vendor);
  await onlyRunsOn(page, new Set([target]), new Set([provider]));

  // The person teaches: a click on the window, the word, Return; then Stop.
  const at = await teach(p, x, y);
  await page.mouse.click(at.x, at.y);
  await page.keyboard.type(word);
  await page.keyboard.press('Enter');
  await expect.poll(typed, { timeout: 15_000 }).toBe(`${word}\n`);
  await expect(p.getByTestId('app-teach-count')).toHaveText('Teaching a skill: 3 steps so far. Do the task once, then press Stop to check the steps.');
  await p.getByTestId('app-teach-stop').click();
  const dialog = page.getByTestId('app-teach-dialog');
  // What was typed is a secret, and not said, until the person says it is none.
  const secret = dialog.getByTestId('app-teach-secret');
  await expect(secret).toBeChecked();
  await expect(dialog.getByTestId('app-teach-step-text')).toHaveText([`Click at (${x}, ${y})`, 'Type a secret: ••••••', 'Press Return']);
  await expect(dialog.getByTestId('app-teach-input')).toHaveCount(0);
  await secret.uncheck();
  await expect(dialog.getByTestId('app-teach-step-text')).toHaveText([`Click at (${x}, ${y})`, `Type “${word}”`, 'Press Return']);
  // The click shows where it was.
  await expect(dialog.getByTestId('app-teach-step-picture')).toHaveCount(1);
  await dialog.getByTestId('app-teach-about').fill('Name the fruit of the day.');
  // An input's name is made of the person's words, and refused where it is typed when they hold no
  // letter, with the focus there.
  const input = dialog.getByTestId('app-teach-input');
  await input.fill('42');
  await dialog.getByTestId('app-teach-draft').click();
  await expect(input).toBeFocused();
  await expect(dialog.getByRole('alert')).toContainText('Name it in words, with a letter first');
  await input.fill('Word');
  await dialog.getByTestId('app-teach-draft').click();

  // The draft, in the Skills page's New skill dialog.
  await expect(page.locator('main h1')).toHaveText('Skills', { timeout: 30_000 });
  const edit = page.getByTestId('app-skills-edit-dialog');
  await expect(edit.getByTestId('app-skills-edit-text')).toHaveText(`Salsa’s model drafted this skill from what you did on ${target}. Read it, change what is wrong, then press Save.`);
  await expect(edit.getByTestId('app-skills-edit-name')).toHaveValue(name);
  await expect(edit.getByTestId('app-skills-edit-description')).toHaveValue(description);
  await expect(edit.getByTestId('app-skills-edit-instructions')).toHaveValue(instructions);
  await expect(edit.getByTestId('app-skills-edit-inputs')).toHaveValue('word');
  // The draft names its target, so More options is open on it.
  await expect(edit.getByTestId('app-skills-edit-targets')).toBeVisible();
  await expect(edit.getByTestId('app-skills-edit-targets')).toHaveValue(target);
  await expect(edit.getByTestId('app-skills-edit-name')).toBeFocused();

  // The model was shown each step in words with its screen, and the screen at the end; and told
  // the input, never as the value to type.
  const asked = vendorRequests(vendor);
  expect(asked.length).toBe(1);
  const body = asked[0]!.body as unknown as { system: string; tools: { name: string }[]; messages: { content: { type: string; text?: string; source?: { data: string } }[] }[] };
  expect(body.system).toContain(`on the computer ${target} (a desktop, over VNC)`);
  expect(body.tools.map((t) => t.name)).toEqual(['write_skill']);
  const content = body.messages[0]!.content;
  const texts = content.filter((b) => b.type === 'text').map((b) => b.text);
  expect(texts).toContain(`Step 1: Clicked at (${x}, ${y}).`);
  expect(texts.find((t) => t?.startsWith('Step 2:'))).toContain(`Typed the input \`word\`: this time "${word}".`);
  expect(texts).toContain('Step 3: Pressed Return.');
  expect(texts).toContain('What the person says of the task:\n<words>\nName the fruit of the day.\n</words>');
  expect(texts.at(-1)).toBe('Now write the skill with write_skill. Its inputs: word.');
  const screens = content.filter((b) => b.type === 'image').map((b) => b.source?.data);
  const size = await p.getByTestId('app-session-desktop').evaluate((e) => (e as unknown as { size: { width: number; height: number } }).size);
  expect(screens).toEqual(Array(4).fill(`png:${size.width}x${size.height}`));

  // The person edits it, and saves it.
  await edit.getByTestId('app-skills-edit-description').fill('Type a word in the window, then Return');
  await edit.getByTestId('app-skills-save').click();
  await expect(page.getByTestId('app-skills-status')).toHaveText(`Saved ${name}. To use it, press Give a task.`);
  const card = page.locator(`[data-testid="app-skills-skill"][data-skill="${name}"]`);
  await expect(card.getByTestId('app-skills-skill-about')).toHaveText(`Inputs: word · On ${target}`);

  // A run from it, with another word: the model is told the instructions and the word, and the
  // window sees it typed.
  await page.getByTestId('app-nav-runs').click();
  const form = page.getByTestId('app-runs-new');
  await form.getByTestId('app-runs-new-skill').selectOption(name);
  await chooseTarget(form, 'app-runs-new-target', target);
  await form.getByTestId('app-runs-new-input-word').fill(again);
  await form.getByTestId('app-runs-new-start').click();
  await expect(form.getByTestId('app-runs-new-status')).toHaveText(`Started a run on ${target}.`);
  await expect(page.getByTestId('app-runs-ended').locator(`[data-target="${target}"]`).getByTestId('app-runs-run-state')).toHaveText('Done.', { timeout: 60_000 });
  expect(typed()).toBe(`${word}\n${again}\n`);
  const told = (vendorRequests(vendor)[1]?.body.messages[0]?.content ?? []).map((b) => b.text ?? '').join('\n');
  expect(told).toContain(`Carry out the skill "${name}" (version 1)`);
  expect(told).toContain(instructions);
  expect(told).toContain(`- word: ${again}`);
});

test('a draft the provider can not write says why and can be asked for again, and Cancel teaches nothing @app', async ({ page }) => {
  test.setTimeout(120_000);
  const { p, target, x, y } = await openDesktop(page);
  // The model answers in words, then with a draft.
  const name = `e2e-taught-${randomBytes(4).toString('hex')}`;
  skills.push(name);
  const vendor = await startVendor(['chat', "I can't tell what you did.", 'tool', 'write_skill', JSON.stringify({ name, description: 'Clicks the window', instructions: '1. Click the window.', inputs: [] })]);
  vendors.push(vendor);
  const provider = providerName();
  providers.push(provider);
  await setUpProvider(page, provider, vendor);
  const names = new Set([provider]);
  await onlyRunsOn(page, new Set([target]), names);

  // Cancel: no step is kept, and the desktop has the keyboard again.
  const at = await teach(p, x, y);
  await page.mouse.click(at.x, at.y);
  await expect(p.getByTestId('app-teach-count')).toHaveText('Teaching a skill: 1 step so far. Do the task once, then press Stop to check the steps.');
  await p.getByTestId('app-teach-cancel').click();
  await expect(p.getByTestId('app-teach')).toHaveCount(0);
  await expect(page.getByTestId('app-teach-dialog')).toBeHidden();
  await expect(desktopInput(page)).toBeFocused();

  // Stop, then Discard: nothing is drafted, and the desktop has the keyboard again.
  const discarded = await teach(p, x, y);
  await page.mouse.click(discarded.x, discarded.y);
  await p.getByTestId('app-teach-stop').click();
  await page.getByTestId('app-teach-dialog').getByTestId('app-teach-discard').click();
  await expect(page.getByTestId('app-teach-dialog')).toBeHidden();
  await expect(desktopInput(page)).toBeFocused();

  // Again: a click and the Session menu's Send the Windows key, a step of its own (a modifier
  // pressed alone), then Stop.
  const again = await teach(p, x, y);
  await page.mouse.click(again.x, again.y);
  await p.getByTestId('app-session-menu').click();
  await p.getByTestId('app-session-menu-win').click();
  await expect(p.getByTestId('app-teach-count')).toHaveText('Teaching a skill: 2 steps so far. Do the task once, then press Stop to check the steps.');
  await p.getByTestId('app-teach-stop').click();
  const dialog = page.getByTestId('app-teach-dialog');
  await expect(dialog.getByTestId('app-teach-step-text')).toHaveText([`Click at (${x}, ${y})`, 'Press super']);
  // One provider: no choice to make. Another set up meanwhile (in another tab) is offered once the
  // person is back in this one.
  await expect(dialog.getByTestId('app-teach-draft')).toBeVisible();
  await expect(dialog.getByTestId('app-teach-provider')).toHaveCount(0);
  const other = providerName();
  providers.push(other);
  await setUpProvider(page, other, vendor);
  names.add(other);
  await page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')));
  await dialog.getByTestId('app-teach-provider').selectOption(provider);
  // Draft: the model's words come back as the trouble, and the dialog stays.
  await dialog.getByTestId('app-teach-draft').click();
  await expect(dialog.getByTestId('app-teach-status')).toHaveText("No draft came: The model answered without writing a skill: I can't tell what you did. Draft it again, or discard it.", { timeout: 30_000 });
  await expect(dialog.getByTestId('app-teach-draft')).toBeFocused();
  // The Windows key was a slip: left out, it isn't drafted from.
  await dialog.getByTestId('app-teach-step-remove').nth(1).click();
  await expect(dialog.getByTestId('app-teach-step-text')).toHaveText([`Click at (${x}, ${y})`]);
  await dialog.getByTestId('app-teach-draft').click();
  await expect(page.getByTestId('app-skills-edit-dialog').getByTestId('app-skills-edit-name')).toHaveValue(name, { timeout: 30_000 });
  await page.getByTestId('app-skills-cancel').click();
  const asked = vendorRequests(vendor).map((r) => JSON.stringify(r.body));
  expect(asked.length).toBe(2);
  expect(asked[0]).toContain('Pressed super');
  expect(asked[1]).not.toContain('Pressed super');
});

test('a password typed in short parts, with an arrow key between them, is a secret in each part @app', async ({ page }) => {
  test.setTimeout(120_000);
  const { p, x, y, typed } = await openDesktop(page);
  const at = await teach(p, x, y);
  await page.mouse.click(at.x, at.y);
  // Neither part is long enough to be judged alone.
  await page.keyboard.type('ab');
  await page.keyboard.press('ArrowLeft');
  await page.keyboard.type('cd');
  await page.keyboard.press('Enter');
  await expect.poll(typed, { timeout: 15_000 }).toBe('abcd\n');
  await p.getByTestId('app-teach-stop').click();
  const dialog = page.getByTestId('app-teach-dialog');
  await expect(dialog.getByTestId('app-teach-step-text')).toHaveText([`Click at (${x}, ${y})`, 'Type a secret: ••••••', 'Press Left', 'Type a secret: ••••••', 'Press Return']);
  // The screen showed neither: there is nothing to warn of.
  await expect(dialog.getByTestId('app-teach-seen')).toHaveCount(0);
});

test('a PIN of three digits is a secret over a lossy rdp picture, where the screen shows nothing of it or stars, and what it shows is none @app', async ({ page }) => {
  test.setTimeout(120_000);
  const desk = await rdpDesktopFor(env('SALSA_E2E_STATE'), ['--codec', 'progressive']);
  desktops.push(desk);
  await page.goto(appUrl(`targets/${desk.target}`));
  const p = panel(page, desk.target);
  await panelOpen(p, 30_000);
  await panelDrawn(p);
  // The testenv's xterm is at (200, 100): each line's answer, once the prompt shows and once it is typed.
  const shot = async () => (await desktopRgb(page))?.rgb;
  const line = async (text: string) => {
    const before = await shot();
    await page.keyboard.type(text);
    await expect.poll(async () => (await shot()) === before, { timeout: 15_000 }).toBe(false);
    await page.keyboard.press('Enter');
    let last = await shot();
    await expect
      .poll(async () => {
        await page.waitForTimeout(300);
        const now = await shot();
        const same = now === last;
        last = now;
        return same;
      })
      .toBe(true);
  };
  const point = await panelPoint(p, 200, 100);
  await page.mouse.click(point.x, point.y);
  await line(`stars() { while read -rsn1 c && [ "$c" ]; do printf '*'; done; }`);
  await line('clear; read -rsp "PIN: "; read -rp " Floor: "; printf "PIN again: "; stars');
  await teach(p, 200, 100);
  await desktopInput(page).focus();
  for (const typed of ['739', '204', '739']) {
    const before = await shot();
    await page.keyboard.type(typed, { delay: 80 });
    if (typed === '204') await expect.poll(async () => (await shot()) === before, { timeout: 15_000 }).toBe(false);
    await page.waitForTimeout(1000);
    await page.keyboard.press('Enter');
    await page.waitForTimeout(1000);
  }
  await p.getByTestId('app-teach-stop').click();
  const dialog = page.getByTestId('app-teach-dialog');
  await expect(dialog.getByTestId('app-teach-step-text')).toHaveText(['Type a secret: ••••••', 'Press Return', 'Type a secret: ••••••', 'Press Return', 'Type a secret: ••••••', 'Press Return']);
  // Of the three, the screen showed the floor alone.
  await expect(dialog.getByTestId('app-teach-seen-step')).toHaveText(['Step 3: ••••••']);
});

/** Holds each look back for `ms` on its way to the display worker; `window.seen` counts them, and says which canvas is shown. */
async function delayLooks(page: Page, ms: number): Promise<void> {
  await page.addInitScript((ms) => {
    const seen = { delayed: 0, gl: null as boolean | null };
    Object.assign(window, { seen });
    const post = Worker.prototype.postMessage;
    const heard = new WeakSet<Worker>();
    Worker.prototype.postMessage = function (this: Worker, ...args: [unknown, never]) {
      if (!heard.has(this)) {
        heard.add(this);
        this.addEventListener('message', ({ data }) => {
          if (data?.type === 'egress') seen.gl = data.gl;
        });
      }
      if ((args[0] as { type?: string } | null)?.type !== 'look' || ms === 0) return post.apply(this, args);
      seen.delayed++;
      setTimeout(() => post.apply(this, args), ms);
    };
  }, ms);
}

/** Every look reaches the display worker this long after it was asked for, as behind other work. */
const LATE = 900;

// Each egress has a canvas of its own.
for (const egress of ['v', 'passthrough'] as const) {
  test(`a screen read late is judged as it was when the person acted: the dialog says it showed the word, and not what it hid, over ${egress} @app`, async ({ page }) => {
    test.setTimeout(120_000);
    await delayLooks(page, LATE);
    const desk = await rdpDesktopFor(env('SALSA_E2E_STATE'));
    desktops.push(desk);
    await page.goto(`${appUrl(`targets/${desk.target}`)}?egress=${egress}`);
    const p = panel(page, desk.target);
    await panelOpen(p, 30_000);
    await panelDrawn(p);
    const point = await panelPoint(p, 200, 100);
    await page.mouse.click(point.x, point.y);
    // Nothing is drawn for a while after the word's Enter; after the password's, a line of words at once.
    await page.keyboard.type('clear; read -rp "Service: "; sleep 3; read -rsp "Password: "; echo "Welcome back, alice"');
    await page.keyboard.press('Enter');
    await page.waitForTimeout(1000);
    await teach(p, 200, 100);
    await desktopInput(page).focus();
    // Drawn before the look at its first key is read, which would have it as there before the typing.
    const before = (await desktopRgb(page))?.rgb;
    await page.keyboard.type('ledger');
    await expect.poll(async () => (await desktopRgb(page))?.rgb === before, { timeout: LATE, intervals: [20] }).toBe(false);
    await page.waitForTimeout(500);
    await page.keyboard.press('Enter');
    await page.waitForTimeout(4000);
    // The line after it is drawn before the look at its Enter is read, which would have it as what was typed.
    await page.keyboard.type('hunter2x');
    await page.waitForTimeout(LATE + 300);
    await page.keyboard.press('Enter');
    await page.waitForTimeout(LATE + 300);
    expect(await page.evaluate(() => (window as unknown as { seen: object }).seen)).toEqual({ delayed: 4, gl: egress === 'passthrough' });
    await p.getByTestId('app-teach-stop').click();
    const dialog = page.getByTestId('app-teach-dialog');
    await expect(dialog.getByTestId('app-teach-step-text')).toHaveText(['Type a secret: ••••••', 'Press Return', 'Type a secret: ••••••', 'Press Return'], { timeout: 15_000 });
    await expect(dialog.getByTestId('app-teach-seen-step')).toHaveText(['Step 1: l••••••']);
  });

  for (const late of [0, LATE]) {
    test(`a password is sent and kept nowhere, though the user name was drawn while it was typed, over ${egress}, looks ${late} ms late @app`, async ({ page }) => {
      test.setTimeout(120_000);
      await delayLooks(page, late);
      const state = env('SALSA_E2E_STATE');
      const desk = await rdpDesktopFor(state);
      desktops.push(desk);
      const suffix = randomBytes(4).toString('hex');
      const [user, password] = [`alice.${suffix.slice(0, 5)}`, `pw-${suffix}x`];
      const name = `e2e-taught-${suffix}`;
      skills.push(name);
      const vendor = await startVendor(['tool', 'write_skill', JSON.stringify({ name, description: 'Signs in', instructions: '1. Ask the person to sign in.', inputs: [] })]);
      vendors.push(vendor);
      const provider = providerName();
      providers.push(provider);
      await setUpProvider(page, provider, vendor);
      await onlyRunsOn(page, new Set([desk.target]), new Set([provider]));
      const sent: string[] = [];
      page.on('request', (r) => sent.push(`${r.url()} ${r.postData() ?? ''}`));
      await page.goto(`${appUrl(`targets/${desk.target}`)}?egress=${egress}`);
      const p = panel(page, desk.target);
      await panelOpen(p, 30_000);
      await panelDrawn(p);
      const point = await panelPoint(p, 200, 100);
      await page.mouse.click(point.x, point.y);
      // As a slow sign-in page: it shows the user name once some of the password is typed, and nothing of that.
      await page.keyboard.type('clear; read -rsp "User: " u; printf "\\nPassword: "; read -rsn3 a; printf "%s" "$u"; read -rs b; echo');
      await page.keyboard.press('Enter');
      await page.waitForTimeout(1000);
      await teach(p, 200, 100);
      await desktopInput(page).focus();
      for (const typed of [user, password]) {
        await page.keyboard.type(typed, { delay: 40 });
        await page.waitForTimeout(late + 500);
        await page.keyboard.press('Enter');
        await page.waitForTimeout(late + 500);
      }
      expect(await page.evaluate(() => (window as unknown as { seen: { gl: boolean } }).seen.gl)).toBe(egress === 'passthrough');
      await p.getByTestId('app-teach-stop').click();
      const dialog = page.getByTestId('app-teach-dialog');
      const texts = dialog.getByTestId('app-teach-step-text');
      await expect(texts).toHaveText(['Type a secret: ••••••', 'Press Return', 'Type a secret: ••••••', 'Press Return'], { timeout: 15_000 });
      // The screens fooled it, which is what this is about: it takes the password for shown.
      await expect(dialog.getByTestId('app-teach-seen-step')).toHaveText(['Step 3: p••••••']);
      await expect(dialog).not.toContainText(password);
      // The person unticks the user name alone.
      await dialog.getByTestId('app-teach-secret').first().press('Space');
      await expect(texts).toHaveText([`Type “${user}”`, 'Press Return', 'Type a secret: ••••••', 'Press Return']);
      await dialog.getByTestId('app-teach-draft').click();
      const edit = page.getByTestId('app-skills-edit-dialog');
      await expect(edit.getByTestId('app-skills-edit-name')).toHaveValue(name, { timeout: 30_000 });
      await edit.getByTestId('app-skills-save').click();
      await expect(page.getByTestId('app-skills-status')).toHaveText(`Saved ${name}. To use it, press Give a task.`);

      const drafts = sent.filter((r) => r.includes('/api/v1/skill-drafts'));
      expect(drafts.length).toBe(1);
      const { steps } = JSON.parse(drafts[0]!.slice(drafts[0]!.indexOf(' ') + 1)) as { steps: Record<string, unknown>[] };
      expect(steps.map(({ screen: _, ...step }) => step)).toEqual([{ action: 'type', text: user }, { action: 'key', keys: 'Return' }, { action: 'type', secret: true }, { action: 'key', keys: 'Return' }]);
      expect(sent.filter((r) => r.includes(password))).toEqual([]);
      const model = JSON.stringify(vendorRequests(vendor).map((r) => r.body));
      expect(model).toContain(user);
      expect(model).not.toContain(password);
      expect(JSON.stringify((await rest(page, 'GET', `/skills/${name}`)).body)).not.toContain(password);
      expect(JSON.stringify(auditEntries(state))).not.toContain(password);
      // Nor in any file of the server's, its store and its log of writes among them.
      const files = readdirSync(state, { recursive: true, withFileTypes: true }).filter((f) => f.isFile()).map((f) => path.join(f.parentPath, f.name));
      expect(files.length).toBeGreaterThan(3);
      const holds = (file: string) => {
        try {
          return readFileSync(file).includes(password);
        } catch (e) {
          // One that came and went meanwhile.
          if ((e as NodeJS.ErrnoException).code === 'ENOENT') return false;
          throw e;
        }
      };
      expect(files.filter(holds)).toEqual([]);
    });
  }
}

test('a password the screen showed stays a secret until the person unticks what it showed, in one press that lists it, and one press takes that back @app', async ({ page }) => {
  test.setTimeout(120_000);
  const desk = await rdpDesktopFor(env('SALSA_E2E_STATE'));
  desktops.push(desk);
  await page.goto(appUrl(`targets/${desk.target}`));
  const p = panel(page, desk.target);
  await panelOpen(p, 30_000);
  await panelDrawn(p);
  const point = await panelPoint(p, 200, 100);
  await page.mouse.click(point.x, point.y);
  await page.keyboard.type('clear; read -rp "User: "; read -rsp "PIN: "; read -rp " Password: "');
  await page.keyboard.press('Enter');
  await page.waitForTimeout(1000);
  await teach(p, 200, 100);
  await desktopInput(page).focus();
  // The password is an ordinary word, where all can read it; the PIN is hidden. The list tells the
  // user name and the password apart by nothing, their length neither.
  for (const typed of ['sam.example', '739204', 'sunshine']) {
    await page.keyboard.type(typed, { delay: 40 });
    await page.waitForTimeout(1000);
    await page.keyboard.press('Enter');
    await page.waitForTimeout(500);
  }
  await p.getByTestId('app-teach-stop').click();
  const dialog = page.getByTestId('app-teach-dialog');
  const typed = dialog.getByTestId('app-teach-step-text').filter({ hasText: /^Type/ });
  const secret = 'Type a secret: ••••••';
  const [seen, list, press] = [dialog.getByTestId('app-teach-seen'), dialog.getByTestId('app-teach-seen-step'), dialog.getByTestId('app-teach-seen-untick')];
  await expect(typed).toHaveText([secret, secret, secret]);
  await expect(seen).toContainText('One may be a password: read them before you untick.');
  await expect(list).toHaveText(['Step 1: s••••••', 'Step 5: s••••••']);
  await expect(press).toHaveText('No secrets: untick these 2');
  // It is what the person comes to first, and not its button: a Return or a Space more, meant for
  // the desktop, unticks nothing.
  await expect(seen).toBeFocused();
  await expect(seen).toBeInViewport();
  await page.keyboard.press('Enter');
  await page.keyboard.press('Space');
  await expect(typed).toHaveText([secret, secret, secret]);
  await expect(seen).toBeFocused();
  await page.keyboard.press('Tab');
  await expect(press).toBeFocused();
  await expect(dialog).not.toContainText('sunshine');
  // The press unticks those two alone, and says what they are.
  await press.press('Enter');
  await expect(typed).toHaveText(['Type “sam.example”', secret, 'Type “sunshine”']);
  await expect(list).toHaveText(['Step 1: sam.example', 'Step 5: sunshine']);
  await expect(press).toHaveText('Make these 2 Secret again');
  await expect(press).toBeFocused();
  await press.press('Enter');
  await expect(typed).toHaveText([secret, secret, secret]);
  await expect(dialog).not.toContainText('sunshine');
  // Unticked, the one that is a password is ticked by itself: it alone is in the list again.
  await press.press('Enter');
  await dialog.getByTestId('app-teach-secret').last().check();
  await expect(typed).toHaveText(['Type “sam.example”', secret, secret]);
  await expect(list).toHaveText(['Step 5: s••••••']);
});

test('ten typed values are unticked from the keyboard one after the other, each shown as it is, and none before @app', async ({ page }) => {
  test.setTimeout(120_000);
  const { p, x, y } = await openDesktop(page);
  const at = await teach(p, x, y);
  await page.mouse.click(at.x, at.y);
  const words = Array.from({ length: 10 }, (_, i) => `word${i}`);
  for (const word of words) {
    await page.keyboard.type(word);
    await page.keyboard.press('Tab');
  }
  await p.getByTestId('app-teach-stop').click();
  const dialog = page.getByTestId('app-teach-dialog');
  const typed = dialog.getByTestId('app-teach-step-text').filter({ hasText: /^Type/ });
  await expect(typed).toHaveText(words.map(() => 'Type a secret: ••••••'));
  await expect(dialog).toContainText('What you typed is marked Secret and isn’t sent: untick what the skill needs to know.');
  const secret = dialog.getByTestId('app-teach-secret');
  await secret.first().focus();
  for (const [i] of words.entries()) {
    await expect(secret.nth(i)).toBeFocused();
    // The fourth stays one.
    if (i !== 3) await page.keyboard.press('Space');
    await expect(typed).toHaveText(words.map((word, k) => (k <= i && k !== 3 ? `Type “${word}”` : 'Type a secret: ••••••')));
    await page.keyboard.press('ArrowDown');
  }
  await expect(secret.last()).toBeFocused();
  // And back, to tick one again.
  await page.keyboard.press('ArrowUp');
  await page.keyboard.press('Space');
  await expect(typed.nth(8)).toHaveText('Type a secret: ••••••');
  // Another demonstration starts with all of it secret again, though its steps have the same numbers.
  await dialog.getByTestId('app-teach-discard').click();
  const again = await teach(p, x, y);
  await page.mouse.click(again.x, again.y);
  await page.keyboard.type('another');
  await p.getByTestId('app-teach-stop').click();
  await expect(typed).toHaveText(['Type a secret: ••••••']);
});

test('on an rdp desktop in physical mode what the person types is steps, and Escape gives the desktop the keyboard @app', async ({ page }) => {
  test.setTimeout(120_000);
  // A layout of the person's opens an rdp desktop in physical mode: its keys go as scancodes.
  await withPreferences(page, { keyboard_layout: 'us' });
  const desk = await rdpDesktopFor(env('SALSA_E2E_STATE'));
  desktops.push(desk);
  await page.goto(appUrl(`targets/${desk.target}`));
  const p = panel(page, desk.target);
  await panelOpen(p, 30_000);
  await panelDrawn(p);
  expect(await desktopKeyboard(page)).toMatchObject({ mode: 'scancode' });

  // The testenv's xterm is at (200, 100): a click there, a command, Return.
  const at = await teach(p, 200, 100);
  await page.mouse.click(at.x, at.y);
  const file = `taught-${randomBytes(3).toString('hex')}.txt`;
  const line = `echo rdp > ${file}`;
  // As a person types it on a US keyboard: Shift held for `>` (Playwright's `type` holds none).
  // The screen shows some of it before Return: typing it never showed would not be said to show.
  const blank = (await desktopRgb(page))?.rgb;
  await typeKeys(page, line);
  await expect.poll(async () => (await desktopRgb(page))?.rgb === blank, { timeout: 15_000 }).toBe(false);
  await page.keyboard.press('Enter');
  await fileHolds(desk.vnc, file, 'rdp', 15_000);
  await expect(p.getByTestId('app-teach-count')).toHaveText('Teaching a skill: 3 steps so far. Do the task once, then press Stop to check the steps.');
  // The Session menu's Send the Windows key goes as its scancode: a step as on VNC.
  await p.getByTestId('app-session-menu').click();
  await p.getByTestId('app-session-menu-win').click();
  await expect(p.getByTestId('app-teach-count')).toHaveText('Teaching a skill: 4 steps so far. Do the task once, then press Stop to check the steps.');
  await p.getByTestId('app-teach-stop').click();
  const dialog = page.getByTestId('app-teach-dialog');
  const texts = dialog.getByTestId('app-teach-step-text');
  await expect(texts).toHaveText(['Click at (200, 100)', 'Type a secret: ••••••', 'Press Return', 'Press super']);
  await dialog.getByTestId('app-teach-secret').uncheck();
  await expect(texts).toHaveText(['Click at (200, 100)', `Type “${line}”`, 'Press Return', 'Press super']);
  // Marked a secret, what the screen showed is covered on the screens sent: the dialog shows them,
  // and says that some of it may be left.
  await dialog.getByTestId('app-teach-screens').locator('summary').click();
  const screens = dialog.getByTestId('app-teach-screens').getByRole('img');
  // How much of the last screen is a cover's grey: from the prompt to the terminal's edge, or none.
  const covered = () =>
    screens.last().evaluate(async (img: HTMLImageElement) => {
      await img.decode();
      const canvas = new OffscreenCanvas(img.naturalWidth, img.naturalHeight);
      const on = canvas.getContext('2d')!;
      on.drawImage(img, 0, 0);
      const { data } = on.getImageData(0, 0, canvas.width, canvas.height);
      let grey = 0;
      for (let i = 0; i < data.length; i += 4) grey += +(data[i] === 0x77 && data[i + 1] === 0x77 && data[i + 2] === 0x77);
      return grey;
    });
  expect(await covered()).toBe(0);
  await expect(dialog.getByTestId('app-teach-seen')).toHaveCount(0);
  await dialog.getByTestId('app-teach-secret').check();
  await expect(dialog.getByTestId('app-teach-seen-step')).toHaveCount(1);
  await expect(dialog.getByTestId('app-teach-seen-step')).toContainText('Step 2: ');
  await expect.poll(covered).toBeGreaterThan(line.length * 6 * 10);
  await page.keyboard.press('Escape');
  await expect(dialog).toBeHidden();
  await expect(desktopInput(page)).toBeFocused();
});

test('a screen goes to the model only once the secret in it was looked for, and covered whole where it could not be @app', async ({ page }) => {
  test.setTimeout(120_000);
  const desk = await rdpDesktopFor(env('SALSA_E2E_STATE'));
  desktops.push(desk);
  const vendor = await startVendor(['chat', 'Unused.']);
  vendors.push(vendor);
  const provider = providerName();
  providers.push(provider);
  await setUpProvider(page, provider, vendor);
  await onlyRunsOn(page, new Set([desk.target]), new Set([provider]));
  // What the app would have sent: its last screen, as how much of it a cover's grey fills.
  const ends: string[] = [];
  await page.route('**/api/v1/skill-drafts', async (route) => {
    ends.push(route.request().postDataJSON().end);
    await route.fulfill({ json: { draft: null, trouble: 'Not now.' } });
  });
  const covered = () =>
    page.evaluate(async (png) => {
      const image = new Image();
      image.src = `data:image/png;base64,${png}`;
      await image.decode();
      const canvas = new OffscreenCanvas(image.naturalWidth, image.naturalHeight);
      const on = canvas.getContext('2d')!;
      on.drawImage(image, 0, 0);
      const { data } = on.getImageData(0, 0, canvas.width, canvas.height);
      let grey = 0;
      for (let i = 0; i < data.length; i += 4) grey += +(data[i] === 0x77 && data[i + 1] === 0x77 && data[i + 2] === 0x77);
      return (grey * 4) / data.length;
    }, ends.at(-1)!);
  await page.goto(appUrl(`targets/${desk.target}`));
  const p = panel(page, desk.target);
  await panelOpen(p, 30_000);
  await panelDrawn(p);
  // Two lines in the testenv's xterm, each shown before its Return.
  const at = await teach(p, 200, 100);
  await page.mouse.click(at.x, at.y);
  for (const line of ['echo first-value', 'echo other-words']) {
    const before = (await desktopRgb(page))?.rgb;
    await typeKeys(page, line);
    await expect.poll(async () => (await desktopRgb(page))?.rgb === before, { timeout: 15_000 }).toBe(false);
    await page.waitForTimeout(500);
    await page.keyboard.press('Enter');
    await page.waitForTimeout(500);
  }
  // The look for the first is held until it is let go; the look for the second finds no answer.
  await p.locator('salsa-desktop').evaluate((element) => {
    const session = (element as HTMLElement & { session: { covers(fields: readonly number[] | null): Promise<unknown[]> } }).session;
    const covers = session.covers.bind(session);
    const go = new Promise<void>((resolve) => Object.assign(window, { lookNow: resolve }));
    let asks = 0;
    session.covers = async (fields) => {
      if (fields === null || fields.length === 0) return covers(fields);
      if (++asks > 1) return [];
      await go;
      return covers(fields);
    };
  });
  await p.getByTestId('app-teach-stop').click();
  // Stop waits for no look, and asks for none of what the screen showed: that is for a Draft.
  const dialog = page.getByTestId('app-teach-dialog');
  await expect(dialog.getByTestId('app-teach-step-text')).toHaveText(['Click at (200, 100)', 'Type a secret: ••••••', 'Press Return', 'Type a secret: ••••••', 'Press Return']);
  await expect(dialog.getByTestId('app-teach-seen')).toContainText('The screen seems to have shown what you typed in these steps.');
  await expect(dialog.getByTestId('app-teach-screens-note')).toHaveText('Salsa covers a secret on the screens where it finds it, and can miss some: look, and teach again with a made-up value if one shows.');
  await expect(dialog.getByTestId('app-teach-seen-step')).toHaveText([/^Step 2: /, 'Step 4: e••••••']);
  await dialog.getByTestId('app-teach-secret').nth(1).uncheck();
  await expect(dialog.getByTestId('app-teach-step-text').nth(3)).toHaveText('Type “echo other-words”');
  const draft = dialog.getByTestId('app-teach-draft');
  await draft.click();
  await page.waitForTimeout(1000);
  expect(ends).toEqual([]);
  await page.evaluate(() => (window as unknown as { lookNow: () => void }).lookNow());
  await expect.poll(() => ends.length, { timeout: 15_000 }).toBe(1);
  // The line, and no more than some of the screen.
  expect(await covered()).toBeGreaterThan(0.001);
  expect(await covered()).toBeLessThan(0.5);
  await expect(dialog.getByTestId('app-teach-status')).toContainText('Not now.');
  await dialog.getByTestId('app-teach-secret').nth(1).check();
  await draft.click();
  await expect.poll(() => ends.length, { timeout: 15_000 }).toBe(2);
  expect(await covered()).toBe(1);
});

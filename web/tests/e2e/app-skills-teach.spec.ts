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
// - The dialog refuses an input name that breaks the rule where it is typed; a provider that
//   can't draft says why in the dialog, which stays open to draft again; Cancel teaches nothing;
//   Cancel, Discard and Escape give the keyboard back to the desktop.
// - The Session menu's Send the Windows key is a step (a modifier pressed alone), on VNC and RDP.
// - A provider set up while the dialog is open is offered once the person is back in its tab.
// - On an RDP desktop in physical mode (scancodes), what the person types is steps as on VNC.
//
// The suite runs three times over on several workers against the same server: the desktop, the
// provider and the skill are the test's own, and the pages see only this test's (`onlyRunsOn`).

import { type ChildProcess } from 'node:child_process';
import { randomBytes } from 'node:crypto';

import { type Locator, type Page, expect, test } from '@playwright/test';

import { appUrl, panel, panelDrawn, panelOpen, panelPoint, chooseTarget } from './app-helpers.ts';
import { type Vendor, onlyRunsOn, providerName, removeProvider, setUpProvider, startVendor, stopRunsOn, vendorRequests } from './app-runs-helpers.ts';
import { desktopInput, desktopKeyboard, withPreferences } from './desktop-app-helpers.ts';
import { type Desktop, desktopFor, env, fileHolds, keyEvents, rdpDesktopFor, startXev, typeKeys } from './desktop-helpers.ts';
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
  await expect(p.getByTestId('app-teach-count')).toHaveText('Teaching a skill: 0 steps so far. Do the task, then Stop.');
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
  await expect(p.getByTestId('app-teach-count')).toHaveText('Teaching a skill: 3 steps so far. Do the task, then Stop.');
  await p.getByTestId('app-teach-stop').click();
  const dialog = page.getByTestId('app-teach-dialog');
  await expect(dialog.getByTestId('app-teach-step-text')).toHaveText([`Click at (${x}, ${y})`, `Type “${word}”`, 'Press Return']);
  await expect(dialog.getByTestId('app-teach-draft')).toBeFocused();
  // An input's name is refused where it is typed, with the focus there.
  const input = dialog.getByTestId('app-teach-input');
  await input.fill('Word');
  await dialog.getByTestId('app-teach-draft').click();
  await expect(input).toBeFocused();
  await expect(dialog.getByRole('alert')).toContainText('An input name starts with a lowercase letter');
  await input.fill('word');
  await dialog.getByTestId('app-teach-draft').click();

  // The draft, in the Skills page's New skill dialog.
  await expect(page.locator('main h1')).toHaveText('Skills', { timeout: 30_000 });
  const edit = page.getByTestId('app-skills-edit-dialog');
  await expect(edit.getByTestId('app-skills-edit-text')).toHaveText(`Salsa's model drafted this skill from what you did on ${target}. Read it as a colleague would, change what you need, and save it.`);
  await expect(edit.getByTestId('app-skills-edit-name')).toHaveValue(name);
  await expect(edit.getByTestId('app-skills-edit-description')).toHaveValue(draft.description);
  await expect(edit.getByTestId('app-skills-edit-instructions')).toHaveValue(instructions);
  await expect(edit.getByTestId('app-skills-edit-inputs')).toHaveValue('word');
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
  expect(texts.at(-1)).toBe('Now write the skill with write_skill. Its inputs: word.');
  const screens = content.filter((b) => b.type === 'image').map((b) => b.source?.data);
  const size = await p.getByTestId('app-session-desktop').evaluate((e) => (e as unknown as { size: { width: number; height: number } }).size);
  expect(screens).toEqual(Array(4).fill(`png:${size.width}x${size.height}`));

  // The person edits it, and saves it.
  await edit.getByTestId('app-skills-edit-description').fill('Type a word in the window, then Return');
  await edit.getByTestId('app-skills-save').click();
  await expect(page.getByTestId('app-skills-status')).toHaveText(`Created ${name}.`);
  const card = page.locator(`[data-testid="app-skills-skill"][data-skill="${name}"]`);
  await expect(card.getByTestId('app-skills-skill-about')).toHaveText(`Inputs: word · On ${target} · Not shared`);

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
  await expect(p.getByTestId('app-teach-count')).toHaveText('Teaching a skill: 1 step so far. Do the task, then Stop.');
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
  await expect(p.getByTestId('app-teach-count')).toHaveText('Teaching a skill: 2 steps so far. Do the task, then Stop.');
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
  await dialog.getByTestId('app-teach-draft').click();
  await expect(page.getByTestId('app-skills-edit-dialog').getByTestId('app-skills-edit-name')).toHaveValue(name, { timeout: 30_000 });
  await page.getByTestId('app-skills-cancel').click();
  expect(vendorRequests(vendor).length).toBe(2);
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
  await typeKeys(page, line);
  await page.keyboard.press('Enter');
  await fileHolds(desk.vnc, file, 'rdp', 15_000);
  await expect(p.getByTestId('app-teach-count')).toHaveText('Teaching a skill: 3 steps so far. Do the task, then Stop.');
  // The Session menu's Send the Windows key goes as its scancode: a step as on VNC.
  await p.getByTestId('app-session-menu').click();
  await p.getByTestId('app-session-menu-win').click();
  await expect(p.getByTestId('app-teach-count')).toHaveText('Teaching a skill: 4 steps so far. Do the task, then Stop.');
  await p.getByTestId('app-teach-stop').click();
  const dialog = page.getByTestId('app-teach-dialog');
  await expect(dialog.getByTestId('app-teach-step-text')).toHaveText(['Click at (200, 100)', `Type “${line}”`, 'Press Return', 'Press super']);
  await page.keyboard.press('Escape');
  await expect(dialog).toBeHidden();
  await expect(desktopInput(page)).toBeFocused();
});

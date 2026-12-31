// A taught skill's second month: the application it was taught on has changed, and the person puts
// one run of it right.
//
// - On the --dev server, with a fake vendor on a desktop: a run started in the target's panel finds
//   a button renamed and asks; the person answers. It then finds a new field and asks for a person,
//   who takes the desktop over and hands it back with a note. Once it has ended, the panel and the
//   run's card in Runs say that the skill can learn from it. Nothing changes by itself: Improve the
//   skill opens the skill, whose rewrite the model makes from what the person told that run, and
//   what changes is listed (a line renamed, one added, one moved, the description, an input) before
//   they save version 2. The panel then offers nothing more.
// - They take it back: Change has what version 1 said, says what bringing it back changes, and
//   saves it as version 3.

import { randomBytes } from 'node:crypto';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';

import { type Page, expect, test } from '@playwright/test';

import { appUrl, openFromHome, panel, panelOpen } from './app-helpers.ts';
import { type Vendor, chooseProvider, onlyRunsOn, providerName, removeProvider, setUpProvider, startVendor, stopRunsOn, vendorRequests } from './app-runs-helpers.ts';
import { desktopFor, env } from './desktop-helpers.ts';
import { salsaUrl } from './helpers.ts';

const headers = { 'sec-fetch-site': 'same-origin' };
let undo: (() => Promise<unknown> | void)[] = [];
test.afterEach(async () => {
  for (const step of undo.reverse()) await step();
  undo = [];
});

const FIRST = { description: 'File a change', instructions: '1. Open the form.\n2. Tick Urgent.\n3. Fill in `title`.\n4. Press Submit.', inputs: ['title'] };
const SECOND = {
  description: 'File a change for review',
  instructions: '1. Open the form.\n2. Fill in `title`.\n3. Tick Urgent.\n4. Set Cost centre to `centre`.\n5. Press Send for review.',
  inputs: ['title', 'centre'],
};
const THIRD = `${FIRST.instructions}\n5. Read the number.`;
const WHICH = 'There is no Submit any more: I see Send for review and Save draft. Which one?';

async function skillNow(page: Page, name: string) {
  return (await (await page.request.get(`${salsaUrl()}/api/v1/skills/${name}`, { headers })).json()) as { version: number; description: string; instructions: string; inputs: string[] };
}

test('a skill learns what its person put right in a run, once they have read what changes, and they can take it back @app', async ({ page }) => {
  test.setTimeout(150_000);
  const dir = mkdtempSync(path.join(tmpdir(), 'salsa-learn-'));
  undo.push(() => rmSync(dir, { recursive: true }));
  const desk = await desktopFor(env('SALSA_E2E_STATE'));
  undo.push(() => desk.done());
  const skill = `e2e-learn-${randomBytes(4).toString('hex')}`;
  const handedBack = path.join(dir, 'handed-back');
  const vendor: Vendor = await startVendor(
    [
      'chat', WHICH,
      'say', 'The form has a new field.', 'ask_person', 'other', 'Cost centre is required.',
      'say', 'Filed.', 'done',
      'tool', 'write_skill', JSON.stringify({ name: skill, ...SECOND, questions: [] }),
      'tool', 'write_skill', JSON.stringify({ name: skill, ...FIRST, instructions: THIRD, questions: [] }),
    ],
    [`2:${handedBack}`],
  );
  undo.push(() => vendor.stop());
  const provider = providerName();
  await setUpProvider(page, provider, vendor);
  undo.push(() => removeProvider(page, provider));
  undo.push(() => stopRunsOn(page, new Set([desk.target])));
  const made = await page.request.put(`${salsaUrl()}/api/v1/skills/${skill}`, { headers: { ...headers, 'if-none-match': '*' }, data: { ...FIRST, targets: [desk.target] } });
  expect(made.status()).toBe(201);
  undo.push(() => page.request.delete(`${salsaUrl()}/api/v1/skills/${skill}`, { headers: { ...headers, 'if-match': '*' } }));
  await onlyRunsOn(page, new Set([desk.target]), new Set([provider]));

  // The run: a question answered, and a field filled in on the desktop.
  await page.goto(appUrl());
  await openFromHome(page, desk.target);
  const tab = panel(page, desk.target);
  await tab.getByTestId('app-session-agent').click();
  const agent = tab.getByTestId('app-agent-panel');
  await chooseProvider(agent, provider);
  await agent.getByTestId('salsa-agent-skill').selectOption(skill);
  await agent.locator('input').first().fill('Order 7');
  await agent.getByTestId('salsa-agent-start').click();
  await expect(agent).toContainText('Which one?', { timeout: 30_000 });
  await agent.getByTestId('salsa-agent-message').fill('Send for review: they renamed Submit.');
  await agent.getByTestId('salsa-agent-message-send').click();
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('It asks for you.', { timeout: 30_000 });
  const handle = (await agent.getByTestId('salsa-agent-step-session').locator('.text').textContent()) ?? '';
  await agent.getByTestId('salsa-agent-take-over').click();
  const watch = panel(page, `join.${handle}`);
  await panelOpen(watch);
  await expect(watch.getByTestId('app-lease-state')).toHaveText('You’re in control.', { timeout: 15_000 });
  await watch.getByTestId('app-lease-note').fill('It is 4711 for orders.');
  await watch.getByTestId('app-lease-hand-back').click();
  await expect.poll(() => vendorRequests(vendor).length, { timeout: 30_000 }).toBe(3);
  const offer = page.getByTestId('app-agent-learns');
  await expect(offer, 'it goes on').toHaveCount(0);
  writeFileSync(handedBack, '');

  // Ended, it says that the skill can learn from it, in the panel and in Runs.
  await page.getByTestId(`app-tab-${desk.target}`).click();
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('Done.', { timeout: 30_000 });
  const words = `You stepped in during this run. The skill ${skill} can learn from it.`;
  await expect(offer.locator('p')).toHaveText(words);
  await page.goto(appUrl('runs'));
  const card = page.getByTestId('app-runs-ended').locator(`[data-target="${desk.target}"]`);
  await expect(card.getByTestId('app-runs-run-corrected')).toHaveText(words, { timeout: 20_000 });
  await page.goto(appUrl(`targets/${desk.target}?focus=agent`));
  await expect(offer).toBeVisible({ timeout: 30_000 });
  await page.getByTestId('app-agent-improve').click();

  // The model has what they told the run; what changes is read before it is saved.
  const dialog = page.getByTestId('app-skills-edit-dialog');
  await expect(dialog.getByTestId('app-skills-edit-about')).toBeFocused();
  const changes = dialog.getByTestId('app-skills-edit-changes');
  await expect(changes).toHaveCount(0);
  await dialog.getByTestId('app-skills-edit-write').click();
  await expect(dialog.getByTestId('app-skills-edit-instructions')).toHaveValue(SECOND.instructions, { timeout: 15_000 });
  const sent = vendorRequests(vendor)[3]!.body.messages[0]!.content.map((b) => b.text ?? '').join('\n');
  expect(sent).toContain(`<told>\n(The agent: ${WHICH})\nThe person: Send for review: they renamed Submit.\n(The agent: Cost centre is required.)\nThe person: `);
  expect(sent).toContain('It is 4711 for orders.');
  expect(sent).not.toContain('The person says nothing of what went wrong.');
  await expect(changes.getByRole('listitem')).toHaveText([
    'Description: File a change for review (it was: File a change)',
    'Inputs: title centre (it was: title)',
    'Removed: Press Submit.',
    'Moved: Tick Urgent.',
    'Added: Set Cost centre to `centre`.',
    'Added: Press Send for review.',
  ]);
  expect(await skillNow(page, skill), 'nothing is saved yet').toMatchObject({ version: 1, ...FIRST });
  await dialog.getByTestId('app-skills-save').click();
  await expect(page.getByTestId('app-skills-status')).toBeVisible();
  await expect.poll(async () => await skillNow(page, skill)).toMatchObject({ version: 2, ...SECOND });

  // Taken back: version 1's words, what they change, and a version of their own.
  await page.getByTestId(`app-skills-change-${skill}`).click();
  const earlier = dialog.getByTestId('app-skills-edit-earlier');
  await expect(earlier.locator('option')).toHaveText(['Version 2, as it is now', /^Version 1, written /]);
  await earlier.selectOption('1');
  await expect(dialog.getByTestId('app-skills-edit-said')).toContainText('Version 1 is in the fields below.');
  await expect(dialog.getByTestId('app-skills-edit-instructions')).toHaveValue(FIRST.instructions);
  await expect(changes).toContainText('Removed: Set Cost centre to `centre`.');
  await expect(changes).toContainText('Inputs: title (it was: title centre)');
  await earlier.selectOption('');
  await expect(dialog.getByTestId('app-skills-edit-instructions')).toHaveValue(SECOND.instructions);
  await expect(changes).toHaveCount(0);
  // A rewrite of the version brought back, undone: that version again, and what it changes still said.
  await earlier.selectOption('1');
  const brought = await changes.getByRole('listitem').allTextContents();
  await dialog.getByTestId('app-skills-edit-about').fill('Read the number at the end.');
  await dialog.getByTestId('app-skills-edit-write').click();
  await expect(dialog.getByTestId('app-skills-edit-instructions')).toHaveValue(THIRD, { timeout: 15_000 });
  await expect(changes).toContainText('Added: Read the number.');
  await dialog.getByTestId('app-skills-edit-undo').click();
  await expect(dialog.getByTestId('app-skills-edit-instructions')).toHaveValue(FIRST.instructions);
  await expect(earlier).toHaveValue('1');
  await expect(changes.getByRole('listitem')).toHaveText(brought);
  await dialog.getByTestId('app-skills-edit-undo').click();
  await expect(dialog.getByTestId('app-skills-edit-instructions')).toHaveValue(SECOND.instructions);
  await expect(changes).toHaveCount(0);
  await earlier.selectOption('1');
  await dialog.getByTestId('app-skills-save').click();
  await expect.poll(async () => await skillNow(page, skill)).toMatchObject({ version: 3, ...FIRST });
  // Saved, the dialog of a skill with earlier versions closes, and the page says what was saved.
  await expect(dialog).toBeHidden();
  await expect(page.getByTestId('app-skills-status')).toContainText(skill);

  // The skill is no longer as that run had it: the panel offers nothing, and Runs' says so.
  await page.goto(appUrl(`targets/${desk.target}?focus=agent`));
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('Done.', { timeout: 30_000 });
  await expect(offer).toHaveCount(0);
  await page.goto(appUrl('runs'));
  await card.getByTestId('app-runs-run-improve').click();
  await expect(dialog.getByTestId('app-skills-edit-said')).toHaveText('The skill changed since this run: it had version 1, and this is version 3.');
});

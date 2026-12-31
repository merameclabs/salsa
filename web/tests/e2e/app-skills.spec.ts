// Skills: a person teaches Salsa a task in writing, and starts runs from it.
//
// - On the --dev server, with a fake vendor (checks/app/vendor.py) replaying a short transcript: the
//   person writes a skill on the Skills page (its instructions, an input and its one target), starts
//   a run from it in Runs with the input filled in and no words of their own, and the model's first
//   request (the vendor's log) carries the instructions and the input; the run's card names the
//   skill and its version, and the run ends done. A change to the skill is its next version.
// - On the login server: alice (ops) writes a skill; erin (prod) doesn't see it; frank (the admin)
//   sees it and shares it with prod; erin then sees it, with alice as its writer and no Change or
//   Remove, and alice removes it.
// - On the --dev server: the skill a Runs form offers changes (an input gained, one lost) or is
//   removed while the form is open; Start (and choosing the skill again) reads it again, shows its
//   fields as they are now, and says what is wrong, with the focus there.
// - On the --dev server: the New skill dialog says what is wrong with a name or a length in the
//   app's words, with the focus on the first field that is wrong, and a target that isn't one of
//   the person's is refused where it is typed (nothing is saved).
// - On the --dev server: a skill that works on none of the person's targets is unchosen in Runs
//   with the reason on Skill (as chosen, at Start, and once changed to such targets meanwhile); a
//   refusal after which the form unchose the target says so on Target, with the focus there; and
//   an input of 1,001 characters is refused in the app's words.
// - On the --dev server: two skills with descriptions of 280 characters (words; a path with no
//   space in it) stay in their boxes at 1280 and 768 px: the Runs form's Skill list is no wider
//   than Target, chosen or not, and each Skills card wraps its description; no page scrolls
//   sideways.
// - On the --dev server, with a fake vendor: a person tells Salsa a task in their own words; the
//   model writes the skill and asks what it can't tell; their answer has it written again, with what
//   changed listed and Undo; it is saved and started from its card; the run goes wrong, and its
//   card's Improve the skill has the model read the run and what they say; the save is version 2.
//
// The suite runs three times over on several workers against the same servers: every skill,
// provider and target is the test's own (a random suffix), and the runs view sees only this test's
// runs, targets and providers (`onlyRunsOn`).

import { randomBytes } from 'node:crypto';

import { type Locator, type Page, expect, test } from '@playwright/test';

import { appSignedIn, appUrl, noSidewaysScroll, chooseTarget, expectTargetOptions } from './app-helpers.ts';
import { type SshTarget, env, sshTargetFor } from './desktop-helpers.ts';
import { type Vendor, onlyRunsOn, providerName, removeProvider, setUpProvider, startVendor, stopRunsOn, vendorRequests } from './app-runs-helpers.ts';
import { loginUrl, salsaUrl } from './helpers.ts';

let hosts: SshTarget[] = [];
let vendors: Vendor[] = [];
let providers: string[] = [];
let skills: { readonly base: string; readonly name: string }[] = [];
test.afterEach(async ({ page }) => {
  await stopRunsOn(page, new Set(hosts.map((h) => h.target)));
  for (const h of hosts) h.done();
  for (const v of vendors) v.stop();
  for (const p of providers) await removeProvider(page, p);
  // A skill a failed test left: --dev's browser is an admin there; the login server's are removed
  // by the test that made them.
  for (const s of skills) {
    if (s.base === salsaUrl()) await page.request.delete(`${s.base}/api/v1/skills/${s.name}`, { headers: { 'if-match': '*', 'sec-fetch-site': 'same-origin' } });
  }
  hosts = [];
  vendors = [];
  providers = [];
  skills = [];
});

/** The card of skill `name` on the Skills page. */
function skillCard(page: Page, name: string): Locator {
  return page.locator(`[data-testid="app-skills-skill"][data-skill="${name}"]`);
}

/** Writes a new skill on the Skills page `page` shows: its name, description, instructions, inputs
 * and targets (and roles, for an admin). */
async function writeSkill(page: Page, s: { name: string; description: string; instructions: string; inputs?: string; targets?: string }): Promise<void> {
  await page.getByTestId('app-skills-add').click();
  const dialog = page.getByTestId('app-skills-edit-dialog');
  await expect(dialog.getByTestId('app-skills-edit-name')).toBeFocused();
  await dialog.getByTestId('app-skills-edit-name').fill(s.name);
  await dialog.getByTestId('app-skills-edit-description').fill(s.description);
  await dialog.getByTestId('app-skills-edit-instructions').fill(s.instructions);
  await dialog.getByTestId('app-skills-edit-inputs').fill(s.inputs ?? '');
  if (s.targets !== undefined) {
    // The targets are under More options, folded for a new skill.
    await expect(dialog.getByTestId('app-skills-edit-targets')).toBeHidden();
    await dialog.getByTestId('app-skills-edit-more-summary').click();
    await dialog.getByTestId('app-skills-edit-targets').fill(s.targets);
  }
  await dialog.getByTestId('app-skills-save').click();
  await expect(page.getByTestId('app-skills-status')).toHaveText(`Saved ${s.name}. To use it, press Give a task.`);
  await expect(page.getByTestId(`app-skills-change-${s.name}`)).toBeFocused();
}

test('a person writes a skill, starts a run from it with an input, and the model is told its instructions and the input @app', async ({ page }) => {
  test.setTimeout(120_000);
  const host = sshTargetFor(env('SALSA_E2E_STATE'), [], 'skill');
  hosts.push(host);
  const vendor = await startVendor(['say', 'Restarted it.', 'done']);
  vendors.push(vendor);
  const provider = providerName();
  providers.push(provider);
  await setUpProvider(page, provider, vendor);
  await onlyRunsOn(page, new Set([host.target]), new Set([provider]));
  const suffix = randomBytes(4).toString('hex');
  // The longest name a skill may have, with no space in it: the pages wrap it, even a phone's.
  const name = `e2e-skill-${suffix}-`.padEnd(63, 'x');
  skills.push({ base: salsaUrl(), name });
  const steps = `1. Run \`systemctl restart\` on the service.\n2. Check that it is active, step ${suffix}.`;

  // The Skills page, from the banner.
  await page.goto(appUrl(''));
  await page.getByTestId('app-nav-skills').click();
  await expect(page.locator('main h1')).toHaveText('Skills');
  // The page says what a skill is in one line, with New skill at its header's end.
  await expect(page.getByTestId('app-skills-text')).toHaveText('A skill is a task you teach Salsa once, so that an agent can do it again with new values each time.');
  await expect(page.locator('.view-header').getByTestId('app-skills-add')).toHaveText('New skill');
  await writeSkill(page, { name, description: 'Restart a service', instructions: steps, inputs: 'service', targets: host.target });
  const c = skillCard(page, name);
  // The card's one boxed action starts a task; under the list, how to show a skill.
  await expect(c.getByRole('button')).toHaveText(['Give a task', 'Change', 'Delete']);
  await expect(page.getByTestId('app-skills-show')).toContainText('Teach a skill');
  await expect(c.getByTestId('app-skills-skill-description')).toHaveText('Restart a service');
  await expect(c.getByTestId('app-skills-skill-about')).toHaveText(`Inputs: service · On ${host.target}`);
  await expect(c.getByTestId('app-skills-skill-version')).toContainText('Version 1');
  // A second skill of the same name is refused, in the dialog.
  await page.getByTestId('app-skills-add').click();
  const dialog = page.getByTestId('app-skills-edit-dialog');
  await dialog.getByTestId('app-skills-edit-name').fill(name);
  await dialog.getByTestId('app-skills-edit-description').fill('Again');
  await dialog.getByTestId('app-skills-edit-instructions').fill('Again.');
  await dialog.getByTestId('app-skills-save').click();
  await expect(dialog.locator('#app-skills-edit-name-error')).toHaveText(`A skill named ${name} exists: choose another name.`);
  await dialog.getByTestId('app-skills-cancel').click();

  // Runs: the skill, its one target, and its input, which is required.
  await page.getByTestId('app-nav-runs').click();
  const form = page.getByTestId('app-runs-new');
  await form.getByTestId('app-runs-new-skill').selectOption(name);
  await expectTargetOptions(form, 'app-runs-new-target', [host.target]);
  await chooseTarget(form, 'app-runs-new-target', host.target);
  await form.getByTestId('app-runs-new-start').click();
  await expect(form.locator('#app-runs-new-input-service-error')).toHaveText('Fill in service.');
  await expect(form.getByTestId('app-runs-new-input-service')).toBeFocused();
  const service = `nginx-${suffix}`;
  await form.getByTestId('app-runs-new-input-service').fill(service);
  await form.getByTestId('app-runs-new-start').click();
  await expect(form.getByTestId('app-runs-new-status')).toHaveText(`Started a run on ${host.target}.`);
  const card = page.locator(`[data-testid="app-runs-run"][data-target="${host.target}"]`);
  await expect(card.getByTestId('app-runs-run-task')).toHaveText('Restart a service');
  await expect(card.getByTestId('app-runs-run-skill')).toHaveText(`From the skill ${name}, version 1`);
  await expect(page.getByTestId('app-runs-ended').locator(`[data-target="${host.target}"]`).getByTestId('app-runs-run-state')).toHaveText('Done.', { timeout: 30_000 });
  // At a phone's width neither the run's card nor the skill's widens its page.
  const wide = page.viewportSize()!;
  await page.setViewportSize({ width: 375, height: 740 });
  await noSidewaysScroll(page);
  await page.goto(appUrl('skills'));
  await expect(skillCard(page, name)).toBeVisible();
  await noSidewaysScroll(page);
  await page.setViewportSize(wide);

  // The model's first request: the skill's instructions and the input, as the person's message.
  const asked = vendorRequests(vendor);
  expect(asked.length).toBeGreaterThan(0);
  const first = asked[0]?.body.messages[0];
  expect(first?.role).toBe('user');
  const told = (first?.content ?? []).map((b) => b.text ?? '').join('\n');
  expect(told).toContain(`Carry out the skill "${name}" (version 1)`);
  expect(told).toContain(steps);
  expect(told).toContain(`- service: ${service}`);
  expect(told).not.toContain('The person adds');

  // A change is its next version, and the focus is back on its Change.
  await page.getByTestId('app-nav-skills').click();
  await page.getByTestId(`app-skills-change-${name}`).click();
  await expect(dialog.getByTestId('app-skills-edit-description')).toBeFocused();
  await dialog.getByTestId('app-skills-edit-description').fill('Restart a service, then check it');
  await dialog.getByTestId('app-skills-save').click();
  await expect(page.getByTestId('app-skills-status')).toHaveText(`Saved ${name}.`);
  await expect(page.getByTestId(`app-skills-change-${name}`)).toBeFocused();
  await expect(skillCard(page, name).getByTestId('app-skills-skill-version')).toContainText('Version 2');
});

test('the Runs form shows a skill as it is now when it changed or was removed while the form was open @app', async ({ page }) => {
  test.setTimeout(120_000);
  const host = sshTargetFor(env('SALSA_E2E_STATE'), [], 'skill-stale');
  hosts.push(host);
  const vendor = await startVendor(['say', 'Done.', 'done']);
  vendors.push(vendor);
  const provider = providerName();
  providers.push(provider);
  await setUpProvider(page, provider, vendor);
  await onlyRunsOn(page, new Set([host.target]), new Set([provider]));
  const suffix = randomBytes(4).toString('hex');
  const name = `e2e-stale-${suffix}`;
  // A second skill keeps Skill shown once the first is removed.
  const other = `e2e-other-${suffix}`;
  skills.push({ base: salsaUrl(), name }, { base: salsaUrl(), name: other });
  const put = async (skill: string, inputs: string[]) => {
    const r = await page.request.put(`${salsaUrl()}/api/v1/skills/${skill}`, {
      headers: { 'if-match': '*', 'sec-fetch-site': 'same-origin' },
      data: { description: `Check ${skill}`, instructions: 'Look, then say.', inputs, targets: [host.target] },
    });
    expect(r.status(), await r.text()).toBe(200);
  };
  for (const skill of [name, other]) {
    const r = await page.request.put(`${salsaUrl()}/api/v1/skills/${skill}`, {
      headers: { 'if-none-match': '*', 'sec-fetch-site': 'same-origin' },
      data: { description: `Check ${skill}`, instructions: 'Look, then say.', inputs: ['service', 'region'], targets: [host.target] },
    });
    expect(r.status(), await r.text()).toBe(201);
  }

  await page.goto(appUrl('runs'));
  const form = page.getByTestId('app-runs-new');
  const status = form.getByTestId('app-runs-new-status');
  await form.getByTestId('app-runs-new-skill').selectOption(name);
  await chooseTarget(form, 'app-runs-new-target', host.target);
  await form.getByTestId('app-runs-new-input-service').fill('nginx');
  await form.getByTestId('app-runs-new-input-region').fill('eu');

  // It gained zone: Start says so, shows zone, and puts the focus there; no run starts.
  await put(name, ['service', 'region', 'zone']);
  await form.getByTestId('app-runs-new-start').click();
  await expect(form.getByTestId('app-runs-new-input-zone')).toBeFocused();
  await expect(form.locator('#app-runs-new-input-zone-error')).toHaveText('Fill in zone.');
  await expect(status).toHaveText(`The skill ${name} changed meanwhile: this is its version 2.`);
  await expect(form.getByTestId('app-runs-new-input-service')).toHaveValue('nginx');

  // It lost region and zone and gained host_name: the old fields go, the new one says it is empty.
  await put(name, ['service', 'host_name']);
  await form.getByTestId('app-runs-new-input-zone').fill('a');
  await form.getByTestId('app-runs-new-start').click();
  await expect(form.getByTestId('app-runs-new-input-host_name')).toBeFocused();
  await expect(form.locator('#app-runs-new-input-host_name-error')).toHaveText('Fill in host_name.');
  await expect(form.getByTestId('app-runs-new-input-region')).toHaveCount(0);
  await expect(form.getByTestId('app-runs-new-input-zone')).toHaveCount(0);
  await expect(status).toHaveText(`The skill ${name} changed meanwhile: this is its version 3.`);

  // Choosing None and then the skill again shows it as it is now, without a Start.
  await put(name, ['service', 'port']);
  await form.getByTestId('app-runs-new-skill').selectOption('');
  await form.getByTestId('app-runs-new-skill').selectOption(name);
  await expect(form.getByTestId('app-runs-new-input-port')).toBeVisible();
  await expect(form.getByTestId('app-runs-new-input-host_name')).toHaveCount(0);

  // Removed: Start says so on Skill, which no longer offers it, with the focus there.
  await form.getByTestId('app-runs-new-input-service').fill('nginx');
  await form.getByTestId('app-runs-new-input-port').fill('80');
  const gone = await page.request.delete(`${salsaUrl()}/api/v1/skills/${name}`, { headers: { 'if-match': '*', 'sec-fetch-site': 'same-origin' } });
  expect(gone.status()).toBe(204);
  await form.getByTestId('app-runs-new-start').click();
  await expect(form.getByTestId('app-runs-new-skill')).toBeFocused();
  await expect(form.locator('#app-runs-new-skill-error')).toHaveText(`There is no skill ${name} that you may use any more: it was removed, or is no longer shared with you.`);
  await expect(form.getByTestId('app-runs-new-skill')).toHaveValue('');
  await expect(form.getByTestId('app-runs-new-skill').locator(`option[value="${name}"]`)).toHaveCount(0);
  await expect(form.getByTestId('app-runs-new-input-port')).toHaveCount(0);
  // No run started from any of it.
  await expect(page.locator(`[data-testid="app-runs-run"][data-target="${host.target}"]`)).toHaveCount(0);
  expect(vendorRequests(vendor)).toHaveLength(0);
});

test('the New skill dialog says what is wrong in its own words with the focus there, and refuses a target that is not one of the person\'s @app', async ({ page }) => {
  test.setTimeout(120_000);
  const host = sshTargetFor(env('SALSA_E2E_STATE'), [], 'skill-dialog');
  hosts.push(host);
  const suffix = randomBytes(4).toString('hex');
  const name = `e2e-dialog-${suffix}`;
  skills.push({ base: salsaUrl(), name });

  await page.goto(appUrl('skills'));
  await page.getByTestId('app-skills-add').click();
  const dialog = page.getByTestId('app-skills-edit-dialog');
  const field = (id: string) => dialog.getByTestId(`app-skills-edit-${id}`);
  const error = (id: string) => dialog.locator(`#app-skills-edit-${id}-error`);
  await field('name').fill(name);
  await field('description').fill('d'.repeat(281));
  await field('instructions').fill('Look, then say.');
  await field('inputs').fill('service Change-Id');
  // Targets is under More options, which is folded for a new skill; folded again, a refused target opens it.
  const more = dialog.getByTestId('app-skills-edit-more-summary');
  await expect(field('targets')).toBeHidden();
  await more.click();
  await field('targets').fill(`${host.target} Nope_Target`);
  await more.click();
  await expect(field('targets')).toBeHidden();

  // Each field says its own fault, in words; the focus is on the first.
  await dialog.getByTestId('app-skills-save').click();
  await expect(field('targets')).toBeVisible();
  await expect(error('description')).toHaveText('This has 281 characters: at most 280. Shorten it.');
  await expect(error('inputs')).toHaveText('Change-Id can’t be a name here: use lowercase letters, digits and underscores, starting with a letter, 32 at most.');
  await expect(error('targets')).toHaveText('Nope_Target can’t be a name here: use lowercase letters, digits and hyphens.');
  await expect(field('description')).toBeFocused();
  await field('description').fill('Check a service');
  await expect(error('description')).toHaveCount(0);
  await dialog.getByTestId('app-skills-save').click();
  await expect(field('inputs')).toBeFocused();

  // A name that could be a target's and isn't one: the server refuses it, Targets says which, with
  // the focus there, and nothing is saved.
  await field('inputs').fill('service change_id');
  const typo = `nope-${suffix}`;
  await field('targets').fill(`${host.target} ${typo}`);
  await dialog.getByTestId('app-skills-save').click();
  await expect(error('targets')).toHaveText(`Not a target you may use: ${typo}. Check the name, or leave this empty for any of your targets.`);
  await expect(field('targets')).toBeFocused();
  await expect(dialog).toBeVisible();
  expect((await page.request.get(`${salsaUrl()}/api/v1/skills/${name}`, { headers: { 'sec-fetch-site': 'same-origin' } })).status()).toBe(404);

  // With its target named right, it is saved.
  await field('targets').fill(host.target);
  await expect(error('targets')).toHaveCount(0);
  await dialog.getByTestId('app-skills-save').click();
  await expect(page.getByTestId('app-skills-status')).toHaveText(`Saved ${name}. To use it, press Give a task.`);
  await expect(skillCard(page, name).getByTestId('app-skills-skill-about')).toHaveText(`Inputs: service, change_id · On ${host.target}`);

  // A change that adds a mistyped target is refused the same way; the target it has stays.
  await page.getByTestId(`app-skills-change-${name}`).click();
  await field('targets').fill(`${host.target} ${typo}`);
  await dialog.getByTestId('app-skills-save').click();
  await expect(error('targets')).toHaveText(`Not a target you may use: ${typo}. Check the name, or leave this empty for any of your targets.`);
  await expect(field('targets')).toBeFocused();
  await dialog.getByTestId('app-skills-cancel').click();
  await expect(skillCard(page, name).getByTestId('app-skills-skill-version')).toContainText('Version 1');

  // Removed while its dialog is open: Save says so, its card goes, and the focus goes to New skill
  // (not to the Change that went with the card).
  await page.getByTestId(`app-skills-change-${name}`).click();
  await field('description').fill('Check a service, again');
  const removed = await page.request.delete(`${salsaUrl()}/api/v1/skills/${name}`, { headers: { 'if-match': '*', 'sec-fetch-site': 'same-origin' } });
  expect(removed.status()).toBe(204);
  await dialog.getByTestId('app-skills-save').click();
  await expect(page.getByTestId('app-skills-status')).toHaveText(`${name} is gone: someone deleted it.`);
  await expect(skillCard(page, name)).toHaveCount(0);
  await expect(page.getByTestId('app-skills-add')).toBeFocused();
});

test('a skill that works on none of the person\'s targets is unchosen in Runs with the reason, and a target the form unchose is said on Target @app', async ({ page }) => {
  test.setTimeout(120_000);
  const state = env('SALSA_E2E_STATE');
  const host = sshTargetFor(state, [], 'skill-on');
  const second = sshTargetFor(state, [], 'skill-two');
  // A target the skill names, then removed: the skill works on none there is.
  const away = sshTargetFor(state, [], 'skill-away');
  hosts.push(host, second, away);
  const vendor = await startVendor(['say', 'Done.', 'done']);
  vendors.push(vendor);
  const provider = providerName();
  providers.push(provider);
  await setUpProvider(page, provider, vendor);
  await onlyRunsOn(page, new Set([host.target, second.target]), new Set([provider]));
  const suffix = randomBytes(4).toString('hex');
  const name = `e2e-nowhere-${suffix}`;
  const other = `e2e-there-${suffix}`;
  skills.push({ base: salsaUrl(), name }, { base: salsaUrl(), name: other });
  const put = async (skill: string, inputs: string[], targets: string[], made = false) => {
    const r = await page.request.put(`${salsaUrl()}/api/v1/skills/${skill}`, {
      headers: { ...(made ? { 'if-match': '*' } : { 'if-none-match': '*' }), 'sec-fetch-site': 'same-origin' },
      data: { description: `Check ${skill}`, instructions: 'Look, then say.', inputs, targets },
    });
    expect(r.status(), await r.text()).toBe(made ? 200 : 201);
  };
  await put(name, ['service'], [away.target]);
  await put(other, [], [host.target]);
  away.done();
  const nowhere = `You can’t start a run from the skill ${name}: it works only on ${away.target}, which you may not use.`;

  await page.goto(appUrl('runs'));
  const form = page.getByTestId('app-runs-new');
  const status = form.getByTestId('app-runs-new-status');
  const skill = form.getByTestId('app-runs-new-skill');
  const target = form.getByTestId('app-runs-new-target');
  const skillError = form.locator('#app-runs-new-skill-error');
  const targetError = form.locator('#app-runs-new-target-error');

  // Chosen: Skill says why no run starts from it, and is back on None with every target to choose;
  // the target chosen before stays.
  await chooseTarget(form, 'app-runs-new-target', second.target);
  await skill.selectOption(name);
  await expect(skillError).toHaveText(nowhere);
  await expect(skill).toHaveValue('');
  await expect(skill).toBeFocused();
  await expectTargetOptions(form, 'app-runs-new-target', [host.target, second.target]);
  await expect(target).toHaveValue(second.target);
  await expect(form.getByTestId('app-runs-new-input-service')).toHaveCount(0);

  // Changed to work on both targets, it is chosen as it is now; then changed meanwhile to the
  // target that is gone, Start says the same on Skill, with the focus there.
  await put(name, ['service', 'region'], [host.target, second.target, away.target], true);
  await skill.selectOption(name);
  await expect(skillError).toHaveCount(0);
  await expectTargetOptions(form, 'app-runs-new-target', [host.target, second.target]);
  await chooseTarget(form, 'app-runs-new-target', second.target);
  await form.getByTestId('app-runs-new-input-service').fill('nginx');
  await form.getByTestId('app-runs-new-input-region').fill('eu');
  await put(name, ['service', 'region'], [away.target], true);
  await form.getByTestId('app-runs-new-start').click();
  await expect(skillError).toHaveText(nowhere);
  await expect(skill).toBeFocused();
  await expect(skill).toHaveValue('');

  // A refusal that names only an input (region, which the skill lost), after which the form
  // unchose the target the skill no longer works on: Target says so, with the focus there.
  await put(name, ['service', 'region'], [host.target, second.target], true);
  await skill.selectOption(name);
  await chooseTarget(form, 'app-runs-new-target', second.target);
  await form.getByTestId('app-runs-new-input-service').fill('nginx');
  await form.getByTestId('app-runs-new-input-region').fill('eu');
  await put(name, ['service'], [host.target], true);
  await form.getByTestId('app-runs-new-start').click();
  await expect(targetError).toHaveText(`The skill ${name} no longer works on ${second.target}: choose from the targets it works on.`);
  await expect(target).toBeFocused();
  await expect(target).toHaveValue('');
  await expectTargetOptions(form, 'app-runs-new-target', [host.target]);
  await expect(status).toHaveText(`The skill ${name} changed meanwhile: this is its version 5.`);
  await expect(form.getByTestId('app-runs-new-input-region')).toHaveCount(0);

  // An input of 1,001 characters: its field says so in the app's words, before any request.
  await chooseTarget(form, 'app-runs-new-target', host.target);
  await form.getByTestId('app-runs-new-input-service').fill('a'.repeat(1001));
  await form.getByTestId('app-runs-new-start').click();
  await expect(form.locator('#app-runs-new-input-service-error')).toHaveText('Keep service to 1,000 characters: it has 1001.');
  await expect(form.getByTestId('app-runs-new-input-service')).toBeFocused();
  await expect(targetError).toHaveCount(0);

  // No run started from any of it.
  await expect(page.locator('[data-testid="app-runs-run"]')).toHaveCount(0);
  expect(vendorRequests(vendor)).toHaveLength(0);
});

test("a person's skill is theirs until an admin shares it with a role, and another person sees it only then @app", async ({ browser }) => {
  test.setTimeout(120_000);
  const name = `e2e-shared-${randomBytes(4).toString('hex')}`;
  const alice = await appSignedIn(browser, 'alice@example.test', 'skills');
  const erin = await appSignedIn(browser, 'erin@example.test', 'skills');
  const frank = await appSignedIn(browser, 'frank@example.test', 'skills');
  skills.push({ base: loginUrl(), name });
  try {
    // Alice writes it; a person has no roles to set.
    await expect(alice.getByTestId('app-skills-status')).toBeAttached();
    await alice.getByTestId('app-skills-add').click();
    await expect(alice.getByTestId('app-skills-edit-roles')).toHaveCount(0);
    await alice.getByTestId('app-skills-cancel').click();
    await writeSkill(alice, { name, description: 'File a change request', instructions: 'Open the form and fill it in.', inputs: 'change_id' });
    await expect(skillCard(alice, name).getByTestId('app-skills-skill-about')).toHaveText('Inputs: change_id · On any of your targets');

    // Erin doesn't see it.
    await erin.reload();
    await expect(erin.getByTestId('app-skills-list').or(erin.getByTestId('app-skills-empty'))).toBeVisible();
    await expect(skillCard(erin, name)).toHaveCount(0);
    expect((await erin.request.get(`${loginUrl()}/api/v1/skills/${name}`, { headers: { 'sec-fetch-site': 'same-origin' } })).status()).toBe(404);

    // Frank, an admin, sees it and shares it with prod.
    await frank.reload();
    await frank.getByTestId(`app-skills-change-${name}`).click();
    const dialog = frank.getByTestId('app-skills-edit-dialog');
    await dialog.getByTestId('app-skills-edit-more-summary').click();
    await dialog.getByTestId('app-skills-edit-roles').fill('prod');
    await dialog.getByTestId('app-skills-save').click();
    await expect(frank.getByTestId('app-skills-status')).toHaveText(`Saved ${name}.`);
    await expect(skillCard(frank, name).getByTestId('app-skills-skill-about')).toHaveText('Inputs: change_id · On any of your targets · Shared with prod');

    // Erin, who holds prod, sees it now, and may not change or remove it.
    await erin.reload();
    const hers = skillCard(erin, name);
    await expect(hers.getByTestId('app-skills-skill-description')).toHaveText('File a change request');
    await expect(hers.getByTestId('app-skills-skill-version')).toContainText('Version 2');
    await expect(hers.getByTestId('app-skills-skill-owner')).toHaveText(/^Written by (?!u-).+$/);
    await expect(erin.getByTestId(`app-skills-change-${name}`)).toHaveCount(0);
    await expect(erin.getByTestId(`app-skills-remove-${name}`)).toHaveCount(0);

    // Alice removes it, Cancel first focused; the focus goes back to New skill.
    await alice.reload();
    await alice.getByTestId(`app-skills-remove-${name}`).click();
    await expect(alice.getByTestId('app-skills-remove-cancel')).toBeFocused();
    await alice.getByTestId('app-skills-remove-confirm').click();
    await expect(alice.getByTestId('app-skills-status')).toHaveText(`Deleted ${name}.`);
    await expect(alice.getByTestId('app-skills-add')).toBeFocused();
    await expect(skillCard(alice, name)).toHaveCount(0);
    await erin.reload();
    await expect(erin.getByTestId('app-skills-list').or(erin.getByTestId('app-skills-empty'))).toBeVisible();
    await expect(skillCard(erin, name)).toHaveCount(0);
  } finally {
    await alice.request.delete(`${loginUrl()}/api/v1/skills/${name}`, { headers: { 'if-match': '*', 'sec-fetch-site': 'same-origin' } }).catch(() => {});
    for (const p of [alice, erin, frank]) await p.context().close();
  }
});

test('a skill of the longest description stays in its box: the Runs form\'s Skill list and the Skills card wrap or cut it, and no page scrolls sideways @app', async ({ page }) => {
  test.setTimeout(120_000);
  const host = sshTargetFor(env('SALSA_E2E_STATE'), [], 'skill-long');
  hosts.push(host);
  const vendor = await startVendor(['say', 'Done.', 'done']);
  vendors.push(vendor);
  const provider = providerName();
  providers.push(provider);
  await setUpProvider(page, provider, vendor);
  await onlyRunsOn(page, new Set([host.target]), new Set([provider]));
  const suffix = randomBytes(4).toString('hex');
  // 280 characters each, the most a description may have: words, and a path with no space in it.
  const words = `e2e-words-${suffix}`;
  const run = `e2e-run-${suffix}`;
  const sentence = 'Checks the service on the target and its logs, then says what it found, ';
  const long = { [words]: sentence.repeat(4).slice(0, 280).trim(), [run]: `/var/log/${'a1b2c3d4/'.repeat(40)}`.slice(0, 280) };
  skills.push({ base: salsaUrl(), name: words }, { base: salsaUrl(), name: run });
  for (const [skill, description] of Object.entries(long)) {
    const r = await page.request.put(`${salsaUrl()}/api/v1/skills/${skill}`, {
      headers: { 'if-none-match': '*', 'sec-fetch-site': 'same-origin' },
      data: { description, instructions: 'Look, then say.', inputs: [], targets: [host.target] },
    });
    expect(r.status(), await r.text()).toBe(201);
  }

  /** `inner` reaches no further right than `outer`, nor than the window. */
  const within = async (inner: Locator, outer: Locator, what: string) => {
    const [a, b] = await Promise.all([inner.boundingBox(), outer.boundingBox()]);
    const width = page.viewportSize()!.width;
    expect(a!.x + a!.width, `${what} ends within its box`).toBeLessThanOrEqual(b!.x + b!.width + 0.5);
    expect(a!.x + a!.width, `${what} ends within the window`).toBeLessThanOrEqual(width);
  };

  for (const width of [1280, 768]) {
    await page.setViewportSize({ width, height: 800 });
    // Runs: the Skill list is no wider than its field (as Target's), chosen or not.
    await page.goto(appUrl('runs'));
    const form = page.getByTestId('app-runs-new');
    const list = form.getByTestId('app-runs-new-skill');
    await expect(list.locator(`option[value="${run}"]`)).toBeAttached();
    await noSidewaysScroll(page);
    await within(list, form, `Skill at ${width}`);
    for (const skill of [words, run]) {
      await list.selectOption(skill);
      await noSidewaysScroll(page);
      await within(list, form, `Skill at ${width} with ${skill} chosen`);
      const [skillBox, targetBox] = await Promise.all([list.boundingBox(), form.getByTestId('app-runs-new-target').boundingBox()]);
      expect(skillBox!.width, `Skill at ${width} is as wide as Target`).toBeLessThanOrEqual(targetBox!.width + 0.5);
    }

    // Skills: each card's description wraps inside the card.
    await page.goto(appUrl('skills'));
    for (const skill of [words, run]) {
      const card = skillCard(page, skill);
      const description = card.getByTestId('app-skills-skill-description');
      await expect(description).toHaveText(long[skill]!);
      await within(description, card, `${skill}'s description at ${width}`);
      expect(await description.evaluate((e) => e.scrollWidth - e.clientWidth), `${skill}'s description at ${width} spills out of its line`).toBeLessThanOrEqual(1);
    }
    await noSidewaysScroll(page);
  }
});

test('a skill told in words is written by the model, asked about, tried from its card, and improved after a run of it @app', async ({ page }) => {
  test.setTimeout(120_000);
  const host = sshTargetFor(env('SALSA_E2E_STATE'), [], 'teach');
  hosts.push(host);
  const name = `e2e-told-${randomBytes(4).toString('hex')}`;
  skills.push({ base: salsaUrl(), name });
  const wrote = (instructions: string, questions: string[]) => ['tool', 'write_skill', JSON.stringify({ name, description: 'Restart a service', instructions, inputs: ['service'], questions })];
  const first = '1. Restart `service`.\n2. Say so.';
  const asked = 'When do you leave a service alone?';
  const second = '1. If `service` is the database, ask first.\n2. Restart `service`.\n3. Say so.';
  const third = '1. If `service` is the database, ask first.\n2. Restart `service`.\n3. Check that it is active.\n4. Say so.';
  const unsure = 'What should it have done?';
  const vendor = await startVendor([...wrote(first, [asked]), ...wrote(second, []), 'say', 'Restarted, not checked.', 'done', ...wrote(second, [unsure]), ...wrote(third, [])]);
  vendors.push(vendor);
  const provider = providerName();
  providers.push(provider);
  await setUpProvider(page, provider, vendor);
  await onlyRunsOn(page, new Set([host.target]), new Set([provider]));

  // Told in words: the model writes it, and asks.
  await page.goto(appUrl('skills'));
  await page.getByTestId('app-skills-add').click();
  const dialog = page.getByTestId('app-skills-edit-dialog');
  await dialog.getByTestId('app-skills-edit-write').click();
  await expect(dialog.getByTestId('app-skills-edit-said')).toHaveText('Say something first, or answer a question.');
  await expect(dialog.getByTestId('app-skills-edit-about')).toBeFocused();
  await dialog.getByTestId('app-skills-edit-about').fill('Restart the service I name.');
  await dialog.getByTestId('app-skills-edit-write').click();
  await expect(dialog.getByTestId('app-skills-edit-name')).toHaveValue(name, { timeout: 15_000 });
  await expect(dialog.getByTestId('app-skills-edit-instructions')).toHaveValue(first);
  // Its question, answered: saved before the answer is in the skill, the dialog says so.
  const answer = dialog.getByRole('textbox', { name: asked });
  await answer.fill('Never the database without me.');
  await dialog.getByTestId('app-skills-save').click();
  await expect(dialog.getByTestId('app-skills-edit-said')).toContainText('aren’t in the skill yet');
  await dialog.getByTestId('app-skills-edit-write').click();
  await expect(dialog.getByTestId('app-skills-edit-instructions')).toHaveValue(second, { timeout: 15_000 });
  await expect(dialog.getByTestId('app-skills-edit-changes').getByRole('listitem')).toHaveText(['Added: If `service` is the database, ask first.']);
  await dialog.getByTestId('app-skills-edit-undo').click();
  await expect(dialog.getByTestId('app-skills-edit-instructions')).toHaveValue(first);
  await dialog.getByTestId('app-skills-edit-instructions').fill(second);
  await dialog.getByTestId('app-skills-edit-more-summary').click();
  await dialog.getByTestId('app-skills-edit-targets').fill(host.target);
  await dialog.getByTestId('app-skills-save').click();
  await expect(page.getByTestId('app-skills-status')).toHaveText(`Saved ${name}. To use it, press Give a task.`);
  const texts = (n: number) => vendorRequests(vendor)[n]!.body.messages[0]!.content.map((b) => b.text ?? '').join('\n');
  expect(texts(0)).toContain('<words>\nRestart the service I name.\n</words>');
  expect(texts(1)).toContain(`<instructions>\n${first}\n</instructions>`);
  expect(texts(1)).toContain(`You asked: “${asked}” My answer: Never the database without me.`);

  // Tried from its card: Runs has it chosen, and its one target.
  await page.getByTestId(`app-skills-start-${name}`).click();
  const form = page.getByTestId('app-runs-new');
  await expect(form.getByTestId('app-runs-new-skill')).toHaveValue(name);
  await form.getByTestId('app-runs-new-input-service').fill('nginx');
  await expect(form.locator('#app-runs-new-target')).toHaveValue(host.target);
  await form.getByTestId('app-runs-new-start').click();
  const card = page.getByTestId('app-runs-ended').locator(`[data-target="${host.target}"]`);
  await expect(card.getByTestId('app-runs-run-state')).toHaveText('Done.', { timeout: 30_000 });

  // The run's skill is improved with the run alone, which the model may ask about.
  await card.getByTestId('app-runs-run-improve').click();
  await expect(dialog.getByTestId('app-skills-edit-about')).toBeFocused();
  await dialog.getByTestId('app-skills-edit-write').click();
  await expect(dialog.getByRole('textbox', { name: unsure })).toBeVisible({ timeout: 15_000 });
  const alone = texts(vendorRequests(vendor).length - 1);
  expect(alone).toContain('It was started with the inputs `service` "nginx"');
  expect(alone).toContain('The person says nothing of what went wrong.');
  expect(alone).not.toContain('<words>');
  // It didn't check: improved with what they say.
  await dialog.getByTestId('app-skills-edit-about').fill('It never checked.');
  await dialog.getByTestId('app-skills-edit-write').click();
  await expect(dialog.getByTestId('app-skills-edit-instructions')).toHaveValue(third, { timeout: 15_000 });
  await dialog.getByTestId('app-skills-save').click();
  await expect(skillCard(page, name).getByTestId('app-skills-skill-version')).toContainText('Version 2');
  const last = texts(vendorRequests(vendor).length - 1);
  expect(last).toContain('<run>');
  expect(last).toContain('It ended: Restarted, not checked.');
  expect(last).toContain('<words>\nIt never checked.\n</words>');
});

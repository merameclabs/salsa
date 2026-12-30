// What a service principal needs, in the app, for an admin with no shell on the server: from its
// row's menu, a target chosen, the lines `salsa principal check` prints; a missing role's button
// opens its roles with the role in the field, and once saved the same check says it is there; a
// provider's opens its page. On the `--dev` server, whose browser is an admin, with a target and a
// principal of this test's own.

import { expect, test } from '@playwright/test';

import { appUrl } from './app-helpers.ts';
import { env, salsaCli, sshTargetFor } from './desktop-helpers.ts';

test('an admin sees what a service principal still needs for a target, and mends its role from there @app', async ({ page }, info) => {
  const state = env('SALSA_E2E_STATE');
  const id = `${info.repeatEachIndex}-${Math.random().toString(16).slice(2, 8)}`;
  const [name, role] = [`needs-bot-${id}`, `needs-${id}`];
  const on = sshTargetFor(state, ['--role', role], 'needs');
  const dialog = page.getByTestId('app-agents-needs-dialog');
  const line = (what: string) => dialog.getByTestId(`app-agents-needs-line-${what}`);
  try {
    await page.goto(appUrl('admin/agents/new'));
    await page.getByTestId('app-agents-new-name').fill(name);
    await page.getByTestId('app-agents-new-save').click();
    await page.getByTestId('app-agents-files-done').click();

    await page.getByTestId(`app-agents-actions-${name}`).click();
    await page.getByTestId(`app-agents-needs-${name}`).click();
    await expect(dialog).toContainText(`What ${name} needs`);
    const target = dialog.getByTestId('app-agents-needs-target');
    await expect(target).toBeFocused();
    // Nothing chosen: said at the field.
    await page.keyboard.press('Enter');
    await expect(target).toHaveAttribute('aria-invalid', 'true');
    // The names are offered as one is typed.
    await target.fill(on.target);
    await expect(dialog.locator(`datalist option[value="${on.target}"]`)).toHaveCount(1);
    await page.keyboard.press('Enter');

    await expect(line('principal')).toContainText('OK');
    await expect(line('target')).toContainText('OK');
    await expect(line('role')).toContainText('Missing');
    // The words are the command's.
    const said = salsaCli(['principal', 'check', name, '--target', on.target], state);
    expect(said.status).toBe(1);
    const words = (await line('role').locator('span').last().textContent()) ?? '';
    expect(words).toContain(`${name} has no role, and ${on.target} admits ${role}.`);
    expect(said.stdout).toContain(words);

    // One press to its mend: the roles, with this one in the field.
    await dialog.getByRole('button', { name: `Add the role ${role}` }).click();
    await expect(page.getByTestId('app-agents-roles-field')).toHaveValue(role);
    await page.getByTestId('app-agents-roles-save').click();
    // Saved: the same target, checked again.
    await expect(line('role')).toContainText('OK');
    await expect(target).toHaveValue(on.target);

    // A target that isn't there is a line, whose mend is the page that adds one.
    await target.fill(`no-${id}`);
    await page.keyboard.press('Enter');
    await expect(line('target')).toContainText(`no target is named no-${id}`);
    await line('target').getByRole('link', { name: 'Add a connection' }).click();
    await expect(page).toHaveURL(appUrl('admin/targets/new'));
  } finally {
    salsaCli(['principal', 'remove', name], state);
    on.done();
  }
});

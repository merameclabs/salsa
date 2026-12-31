// Helpers for the admin's e2e specs: the form's fields by pointer, the
// secret dialog, saving, and the test sshd's values an admin types.

import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';

import { type Page, expect } from '@playwright/test';

import { appUrl } from './app-helpers.ts';
import { removeTarget, salsaCli, sshd } from './desktop-helpers.ts';

export { sshd } from './desktop-helpers.ts';

/** Why the test sshd refuses `target`'s login, when it does: its principal, TARGET/USER, isn't in
 * the sshd's principals file, which lists global-setup.ts's fixed targets (its `testenv sshd`
 * line's `--target`s) and each name `sshTargetName` or `sshTargetFor` gave. Null when it is
 * listed. */
export function unlistedPrincipal(target: string): string | null {
  const s = sshd();
  const principal = `${target}/${s.user}`;
  const listed = readFileSync(s.principals, 'utf8').split('\n');
  if (listed.includes(principal)) return null;
  return (
    `the test sshd (port ${s.port}) doesn't list the principal ${principal}, so it refuses the ` +
    `certificate of an ssh target named ${target} on it: make a test's own target with ` +
    `sshTargetFor(state) in web/tests/e2e/desktop-helpers.ts, or take its name from ` +
    `sshTargetName() when the test makes it in the admin's form; both list its principal ` +
    `(a target of the whole run's is a '--target' on the \`testenv sshd\` line in ` +
    `web/tests/e2e/global-setup.ts). Its principals file ${s.principals} lists ` +
    `${listed.filter((l) => l !== '').join(', ')}`
  );
}

/** The field at `path` (its pointer without the leading `/`, `/` as `.`). */
export function field(page: Page, path: string) {
  return page.getByTestId(`admin-field-${path}`);
}

/** Fills the text, number or secret field at `path`. */
export async function fill(page: Page, path: string, value: string): Promise<void> {
  await field(page, path).fill(value);
}

/** Opens the form's More options (the settings few people change, folded until then), if closed. */
export async function moreOptions(page: Page): Promise<void> {
  const more = page.getByTestId('app-admin-section-more');
  if ((await more.getAttribute('open')) === null) await page.getByTestId('app-admin-section-more-toggle').click();
  await expect(more).toHaveAttribute('open', '');
}

/** Chooses `value` in the radio group whose discriminator is at `path`. */
export async function choose(page: Page, path: string, value: string): Promise<void> {
  await page.getByTestId(`admin-field-${path}-${value}`).check();
}

/** New secret at the secret field `path`: the dialog's value `value` (name and targets as the
 * dialog offers them, unless given), saved; the dialog closes and the field holds the name. */
export async function newSecret(page: Page, path: string, value: string, name?: string): Promise<string> {
  await page.getByTestId(`admin-secret-new-${path}`).click();
  const dialog = page.getByTestId('app-admin-secret-dialog');
  await expect(dialog).toBeVisible();
  if (name !== undefined) await page.getByTestId('app-admin-secret-name').fill(name);
  const named = await page.getByTestId('app-admin-secret-name').inputValue();
  await page.getByTestId('app-admin-secret-value').fill(value);
  await page.getByTestId('app-admin-secret-save').click();
  await expect(dialog).toBeHidden();
  await expect(field(page, path)).toHaveValue(named);
  await expect(field(page, path)).toBeFocused();
  return named;
}

/** Save: the list, with its status line. */
export async function save(page: Page, name: string): Promise<void> {
  await page.getByTestId('app-admin-save').click();
  await expect(page.getByTestId('app-admin-targets')).toBeVisible();
  await expect(page.getByTestId('app-admin-status')).toHaveText(`Saved ${name}`);
}

/** Duplicate of `name` from Connections' table: its row menu, then Duplicate. */
export async function duplicateFromRow(page: Page, name: string): Promise<void> {
  await page.getByTestId(`app-admin-actions-${name}`).click();
  await page.getByTestId(`app-admin-copy-${name}`).click();
}

/** Opens the Delete dialog of `name` from Connections' table: its row menu, then Delete. */
export async function deleteFromRow(page: Page, name: string): Promise<void> {
  await page.getByTestId(`app-admin-actions-${name}`).click();
  await page.getByTestId(`app-admin-delete-${name}`).click();
  await expect(page.getByTestId('app-admin-delete-dialog')).toBeVisible();
}

/** A file holding a fresh password, in a directory of its own: `remove` deletes both. */
export function passwordFile(password: string): { file: string; remove: () => void } {
  const dir = mkdtempSync(path.join(os.tmpdir(), 'salsa-admin-pw-'));
  const file = path.join(dir, 'password');
  writeFileSync(file, `${password}\n`, { mode: 0o600 });
  return { file, remove: () => rmSync(dir, { recursive: true, force: true }) };
}

/** Removes targets and secrets from a server's inventory and vault, whatever a test left. */
export function cleanUp(state: string, targets: readonly string[], secrets: readonly string[] = []): void {
  for (const name of targets) removeTarget(state, name);
  for (const name of secrets) salsaCli(['secret', 'remove', name], state);
}

/** Opens `target` from home (searched by its name) and waits for its element's first picture
 * (`salsa-ready`). A `salsa-error` first fails it at once with the error's code; an auth_failed
 * whose cause is the test sshd's principals (`unlistedPrincipal`) says so. */
export async function openFromHome(page: Page, base: string, target: string): Promise<void> {
  await page.goto(appUrl(`?q=${encodeURIComponent(target)}`, base));
  const link = page.getByTestId(`salsa-target-${target}`);
  await expect(link).toBeVisible();
  const failed = await link.evaluate(
    (a) =>
      new Promise<{ code: string; message: string } | null>((resolve) => {
        const done = (outcome: { code: string; message: string } | null) => {
          clearTimeout(timer);
          document.removeEventListener('salsa-ready', ready);
          document.removeEventListener('salsa-error', error);
          resolve(outcome);
        };
        const ready = () => done(null);
        const error = (e: Event) => done((e as CustomEvent<{ code: string; message: string }>).detail);
        const timer = setTimeout(() => done({ code: 'timeout', message: 'no salsa-ready within 20 s' }), 20_000);
        document.addEventListener('salsa-ready', ready);
        document.addEventListener('salsa-error', error);
        (a as HTMLAnchorElement).click();
      }),
  );
  if (failed !== null) {
    const why = failed.code === 'auth_failed' ? unlistedPrincipal(target) : null;
    throw new Error(`opening ${target}: ${failed.code}: ${failed.message}${why === null ? '' : `; ${why}`}`);
  }
  await expect(page.getByTestId('app-session-status')).toHaveText('Open');
}

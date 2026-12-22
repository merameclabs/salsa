// Moving from Guacamole, end to end on the login server: the admin imports a Guacamole's
// user-mapping.xml with `salsa import guacamole` (its connection to the run's sshd, its password,
// and its user, who has no email there), and the person, signed in with the email the import
// granted, finds the connection on home and opens it; frank finds it in Connections. Each repeat
// is one person of its own (gus, hal or ivy, whom the server grants nothing and no other test
// signs in as), on a target of its own. The import's mapping itself is salsa-control's unit tests
// (crates/salsa-control/src/guacamole/tests.rs) and its CLI crates/salsa/tests/guacamole.rs.

import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';

import { expect, test } from '@playwright/test';

import { field } from './app-admin-helpers.ts';
import { appSignedIn, appUrl, openFromHome, screenText, sessionOpen, typeLine } from './app-helpers.ts';
import { env, removeTarget, salsaCli, sshTargetName, sshd } from './desktop-helpers.ts';
import { loginUrl } from './helpers.ts';

const PEOPLE = ['gus', 'hal', 'ivy'] as const;

/** XML's escapes for an attribute's or an element's text. */
function xml(text: string): string {
  return text.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');
}

test('a Guacamole user-mapping.xml is imported, and its user opens its connection in the app @app', async ({ browser }, info) => {
  test.setTimeout(120_000);
  const state = env('SALSA_E2E_LOGIN_STATE');
  const s = sshd();
  const user = PEOPLE[info.repeatEachIndex % PEOPLE.length]!;
  const email = `${user}@example.test`;
  const role = `guac-user-${user}`;
  // The connection's name is the target's, which the sshd takes as a principal.
  const name = sshTargetName('guac');
  const secret = `${name}-password`;
  const dir = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-guac-'));
  const mapping = path.join(dir, 'user-mapping.xml');
  writeFileSync(
    mapping,
    [
      '<user-mapping>',
      `  <authorize username="${xml(user)}" password="${xml('guacamole-password')}">`,
      `    <connection name="${xml(name)}">`,
      '      <protocol>ssh</protocol>',
      '      <param name="hostname">127.0.0.1</param>',
      `      <param name="port">${s.port}</param>`,
      `      <param name="username">${xml(s.user)}</param>`,
      '      <param name="password">a &amp; long password</param>',
      '      <param name="font-size">14</param>',
      '    </connection>',
      '  </authorize>',
      '</user-mapping>',
      '',
    ].join('\n'),
  );
  try {
    // The admin's import: the host's pin given, since Guacamole had none; the user's email from
    // the domain.
    const imported = salsaCli(
      ['import', 'guacamole', mapping, '--email-domain', 'example.test', '--pin', `${name}=${s.host_key_sha256}`, '--json'],
      state,
    );
    expect(imported.stderr).toBe('');
    expect(imported.status).toBe(0);
    const report = JSON.parse(imported.stdout) as {
      targets: { name: string; result: string; roles: string[]; secret: string | null; secret_result: string | null; lacks: null | { roles: string[]; secret: string | null } }[];
      grants: { email: string; roles: string[] }[];
      notes: { about: string; level: string; text: string }[];
    };
    expect(report.targets).toEqual([
      { name, from: name, kind: 'ssh', result: 'added', why: null, roles: [role], secret, secret_result: 'set', lacks: null },
    ]);
    expect(report.grants).toEqual([{ from: user, email, roles: [role] }]);
    expect(report.notes).toContainEqual({
      about: `connection "${name}" (${name})`,
      level: 'changed',
      text: "font-size: the terminal follows the app's theme and the browser's zoom",
    });

    // The person signs in with that email: the connection is on home, and opens.
    const page = await appSignedIn(browser, email);
    await openFromHome(page, name);
    await sessionOpen(page, 30_000);
    await typeLine(page, `printf 'X-%s\\n' GUAC`);
    await expect.poll(() => screenText(page), { timeout: 15_000 }).toContain('X-GUAC');
    await page.context().close();

    // frank finds it in Connections, with its role and its password's secret.
    const frank = await appSignedIn(browser, 'frank@example.test');
    await frank.goto(appUrl(`admin/targets/${name}`, loginUrl()));
    await expect(field(frank, 'roles')).toHaveValue(role);
    await expect(field(frank, 'password_ref')).toHaveValue(secret);
    await expect(frank.getByTestId('admin-secret-note-password_ref')).toBeEmpty();
    await frank.context().close();
  } finally {
    removeTarget(state, name);
    salsaCli(['secret', 'remove', secret], state);
    salsaCli(['user', 'revoke', email, role], state);
    rmSync(dir, { recursive: true, force: true });
  }
});

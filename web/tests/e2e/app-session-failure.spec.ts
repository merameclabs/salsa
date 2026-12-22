// A session that fails says why in a person's words, the
// cause and the next step, at 1280 and 768 px: an admin is told where to mend it (its connection
// under Connections), anyone else whom to ask. The code stays on the line's `data-code`.
//
// On the `--dev` server, whose browser is an admin: a vnc testenv of the test's own whose target
// sends a wrong password, and dev-ssh-badpin, whose pin isn't the sshd's host key; and VeNCrypt's:
// an unpinned target on TigerVNC's X509None, named the certificate it presented,
// and a pinned one on x11vnc, which has no VeNCrypt. On the login
// server, bob (role lab, not an admin): an ssh target of the test's own, granted to lab, pinned to
// a key that isn't the sshd's.

import { randomBytes } from 'node:crypto';

import { type Page, expect, test } from '@playwright/test';

import { appSignedIn, appUrl, noSidewaysScroll } from './app-helpers.ts';
import { cleanUp, passwordFile } from './app-admin-helpers.ts';
import { type Desktop, type Vnc, desktopFor, env, salsaCli, sshTargetName, sshd, uniqueName } from './desktop-helpers.ts';

const WIDTHS = [1280, 768];

/** The session failed with `code`, and its line says `sentence`, whole and in the window at each
 * width, with no page scrolling sideways. */
async function saysWhy(page: Page, code: string, sentence: string): Promise<void> {
  const error = page.getByTestId('app-session-error');
  await expect(page.getByTestId('app-session-ended-title')).toContainText('failed');
  await expect(error).toHaveAttribute('data-code', code);
  await expect(error).toHaveText(sentence);
  for (const width of WIDTHS) {
    await page.setViewportSize({ width, height: 800 });
    await expect(error).toBeInViewport({ ratio: 1 });
    await noSidewaysScroll(page);
  }
}

let desktop: Desktop | null = null;
let made: { state: string; targets: string[]; secrets: string[] } | null = null;
test.afterEach(async () => {
  if (made !== null) cleanUp(made.state, made.targets, made.secrets);
  made = null;
  await desktop?.done();
  desktop = null;
});

test('a vnc target with a wrong password tells an admin to set it under Connections @app', async ({ page }) => {
  const state = env('SALSA_E2E_STATE');
  const secret = uniqueName('pw');
  const pw = passwordFile(randomBytes(4).toString('hex'));
  try {
    desktop = await desktopFor(state, ['--password-file', pw.file], ['--password-ref', secret]);
  } finally {
    pw.remove();
  }
  made = { state, targets: [], secrets: [secret] };
  const set = salsaCli(['secret', 'set', secret, '--target', desktop.target, '--replace'], state, 'wrong-pw');
  expect(set.status, set.stderr).toBe(0);

  await page.goto(appUrl(`targets/${desktop.target}`));
  await saysWhy(
    page,
    'auth_failed',
    'The target refused the sign-in: a password, key or answer was wrong, or none is set. Check its user and password secret on its connection under Connections.',
  );
});

test('an ssh target whose host key changed tells an admin to set its new pin under Connections @app', async ({ page }) => {
  await page.goto(appUrl('targets/dev-ssh-badpin'));
  await saysWhy(
    page,
    'host_key_mismatch',
    'The target’s host key or certificate isn’t the one Salsa trusts for it: it changed, or something is in the way. Salsa sent it no password. If you expected the change, set its new pin on its connection under Connections.',
  );
});

test('a vnc target with no pin on a VeNCrypt server shows an admin the certificate it presented @app', async ({ page }) => {
  // TigerVNC offering only X509None: Salsa won't trust a certificate it has no pin for, and the
  // admin's words name the one the server presented, which is the testenv's.
  const state = env('SALSA_E2E_STATE');
  desktop = await desktopFor(state, ['--server', 'tigervnc', '--security', 'x509none']);
  const presented = (desktop.vnc as Vnc & { cert_sha256: string }).cert_sha256;
  expect(presented).toMatch(/^[0-9a-f]{64}$/);

  await page.goto(appUrl(`targets/${desktop.target}`));
  await saysWhy(
    page,
    'certificate_mismatch',
    `The desktop presented a certificate Salsa doesn’t trust for it, with SHA-256 ${presented}: none is pinned yet, it changed, or something is in the way. Salsa sent it no password. If that is the desktop’s own certificate, set it as the certificate pin on its connection under Connections.`,
  );
});

test('a vnc target pinned to a certificate, on a server without VeNCrypt, tells an admin what VNC needs @app', async ({ page }) => {
  // x11vnc offers no VeNCrypt: a pinned target won't connect without TLS.
  const state = env('SALSA_E2E_STATE');
  desktop = await desktopFor(state, [], ['--cert-sha256', randomBytes(32).toString('hex')]);

  await page.goto(appUrl(`targets/${desktop.target}`));
  await saysWhy(
    page,
    'target_unsupported',
    'The target’s remote desktop server offers no sign-in or version Salsa speaks. Change its settings: VNC needs VeNCrypt with an X.509 certificate (X509Vnc, X509Plain or X509None), VNC authentication, Apple Remote Desktop’s or none, and only VeNCrypt’s X.509 when its connection pins a certificate; RDP needs Network Level Authentication.',
  );
});

test('a person who is not an admin is told to ask one @app', async ({ browser }) => {
  const state = env('SALSA_E2E_LOGIN_STATE');
  const s = sshd();
  const target = sshTargetName('badkey');
  made = { state, targets: [target], secrets: [] };
  const wrongPin = `SHA256:${randomBytes(32).toString('base64').replace(/=+$/, '')}`;
  const added = salsaCli(
    ['target', 'add', target, '--kind', 'ssh', '--host', '127.0.0.1', '--port', String(s.port), '--user', s.user, '--host-key', wrongPin, '--role', 'lab'],
    state,
  );
  expect(added.status, added.stderr).toBe(0);

  const page = await appSignedIn(browser, 'bob@example.test', `targets/${target}`);
  await saysWhy(
    page,
    'host_key_mismatch',
    'The target’s host key or certificate isn’t the one Salsa trusts for it: it changed, or something is in the way. Salsa sent it no password. Ask an admin to check it.',
  );
  await page.context().close();
});

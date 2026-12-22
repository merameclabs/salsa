import { randomBytes } from 'node:crypto';
import { readFileSync } from 'node:fs';

import { expect, test } from '@playwright/test';

import { choose, cleanUp, field, fill, newSecret, passwordFile, save } from './app-admin-helpers.ts';
import { appUrl } from './app-helpers.ts';
import { clickXterm, openDesktop } from './desktop-app-helpers.ts';
import { type Vnc, addTarget, env, fileHolds, salsaCli, startVnc, stopVnc, typeKeys, uniqueName } from './desktop-helpers.ts';

// VNC over VeNCrypt: a vnc target pinned to its TigerVNC server's certificate opens
// in the app over X509Vnc, TLS by rustls in the sandboxed adapter and the VNC password inside it:
// it draws, and what is typed in it reaches the desktop's xterm. (Xvnc takes the panel's size, as
// desktop-resize.spec.ts's TigerVNC test shows, so typing, not a screenshot, is the check.) The
// testenv makes a fresh certificate for the name localhost, signed by a fresh CA, and prints its
// SHA-256, the target's pin, and its CA's PEM file. A target whose CA an admin pastes in the
// connection's form, in place of a pin, opens the same way at localhost, and fails at 127.0.0.1,
// which the certificate doesn't name.

test.use({ viewport: { width: 1400, height: 1300 } });

/** A testenv's JSON with VeNCrypt: its sub-type, its certificate's SHA-256 and its CA's PEM file. */
type Vencrypt = Vnc & { security: string; cert_sha256: string; cert_ca: string };

let vnc: Vnc | null = null;
let made: { state: string; targets: string[]; secrets: string[] } | null = null;
test.afterEach(async () => {
  if (made !== null) cleanUp(made.state, made.targets, made.secrets);
  made = null;
  if (vnc !== null) await stopVnc(vnc);
  vnc = null;
});

test("a vnc target pinned to its TigerVNC server's certificate opens over VeNCrypt X509Vnc, and takes keys", async ({ page }) => {
  const state = env('SALSA_E2E_STATE');
  const password = randomBytes(4).toString('hex');
  const pw = passwordFile(password);
  let started: Vencrypt;
  try {
    started = (await startVnc(['--server', 'tigervnc', '--security', 'x509vnc', '--password-file', pw.file])) as Vencrypt;
  } finally {
    pw.remove();
  }
  vnc = started;
  expect(started.security).toBe('x509vnc');
  expect(started.cert_sha256).toMatch(/^[0-9a-f]{64}$/);
  const target = uniqueName('vencrypt');
  const secret = `${target}-pw`;
  made = { state, targets: [target], secrets: [secret] };
  addTarget(state, target, started.port, ['--password-ref', secret, '--cert-sha256', started.cert_sha256]);
  const set = salsaCli(['secret', 'set', secret, '--target', target], state, password);
  expect(set.status, set.stderr).toBe(0);

  await openDesktop(page, target);
  await clickXterm(page);
  await typeKeys(page, 'echo over-vencrypt > v.txt');
  await page.keyboard.press('Enter');
  await fileHolds(started, 'v.txt', 'over-vencrypt', 3000);
});

test("a vnc target whose CA an admin pastes in the form opens over VeNCrypt at the name it signed, and nowhere else", async ({ page }) => {
  test.setTimeout(90_000);
  const state = env('SALSA_E2E_STATE');
  const password = randomBytes(4).toString('hex');
  const pw = passwordFile(password);
  let started: Vencrypt;
  try {
    started = (await startVnc(['--server', 'tigervnc', '--security', 'x509vnc', '--password-file', pw.file])) as Vencrypt;
  } finally {
    pw.remove();
  }
  vnc = started;
  const ca = readFileSync(started.cert_ca, 'utf8');
  expect(ca).toContain('-----BEGIN CERTIFICATE-----');
  const target = uniqueName('vnc-ca');
  const elsewhere = uniqueName('vnc-ca-ip');
  made = { state, targets: [target, elsewhere], secrets: [`${target}-password`, `${elsewhere}-pw`] };

  // The connection's form: the CA's PEM in its own lines, in place of a pin.
  await page.goto(appUrl('admin/targets/new'));
  await fill(page, 'name', target);
  await choose(page, 'kind', 'vnc');
  await fill(page, 'address.host', 'localhost');
  await fill(page, 'address.port', String(started.port));
  await newSecret(page, 'password_ref', password);
  await fill(page, 'cert_ca', ca);
  await expect(field(page, 'cert_ca')).toHaveValue(ca);
  await save(page, target);
  await expect(page.getByTestId(`app-admin-trust-${target}`)).toHaveText('Host CA');
  await page.getByTestId(`app-admin-target-${target}`).click();
  await expect(field(page, 'cert_ca')).toHaveValue(ca.trim());
  await expect(field(page, 'cert_sha256')).toHaveValue('');

  await openDesktop(page, target);
  await clickXterm(page);
  await typeKeys(page, 'echo by-its-ca > ca.txt');
  await page.keyboard.press('Enter');
  await fileHolds(started, 'ca.txt', 'by-its-ca', 3000);

  // At 127.0.0.1 the same server's certificate doesn't name the host: refused, no pin offered.
  addTarget(state, elsewhere, started.port, ['--password-ref', `${elsewhere}-pw`, '--cert-ca', started.cert_ca]);
  const set = salsaCli(['secret', 'set', `${elsewhere}-pw`, '--target', elsewhere], state, password);
  expect(set.status, set.stderr).toBe(0);
  await page.goto(appUrl(`targets/${elsewhere}`));
  const error = page.getByTestId('app-session-error');
  await expect(error).toHaveAttribute('data-code', 'certificate_mismatch');
  await expect(error).toContainText('or have its CA sign one for its host');
  await expect(error).not.toContainText('SHA-256');
});

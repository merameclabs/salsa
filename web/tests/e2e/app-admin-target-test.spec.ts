// Test connection: on a saved target's page, an admin tests its connection (admin_target_test),
// and the page says what each step did: the host reached, its key or certificate the trusted one,
// its credentials taken; or which failed, and why. Each kind (ssh on the test sshd, rdp and vnc
// on testenvs of each test's own) against a reachable host, a port where nothing listens, a
// mispinned host and wrong credentials; a target whose password secret isn't bound (never
// dialed), a vnc host with nothing pinned (not called trusted), and ssh hosts whose sign-in asks
// a person (keyboard-interactive, on the auth server's authsshd: not tried, not refused), and
// credentials refused by a host that would also ask a person (refused, not untried). An rdp
// target that opened says what a session gets, as `salsa rdp probe` reports it. On the `--dev`
// servers, whose browser is an admin.

import { createServer } from 'node:net';
import type { AddressInfo } from 'node:net';
import { randomBytes } from 'node:crypto';

import { type Page, expect, test } from '@playwright/test';

import { appUrl, axeViolations, themed } from './app-helpers.ts';
import { cleanUp, passwordFile } from './app-admin-helpers.ts';
import { type Rdp, type Vnc, addRdpTarget, addTarget, env, salsaCli, sshTargetFor, startRdp, startVnc, stopVnc, uniqueName } from './desktop-helpers.ts';

let made: { state: string; targets: string[]; secrets: string[] } | null = null;
const desktops: Vnc[] = [];
test.afterEach(async () => {
  if (made !== null) cleanUp(made.state, made.targets, made.secrets);
  made = null;
  for (const d of desktops.splice(0)) await stopVnc(d);
});

/** A free port on 127.0.0.1 that nothing listens on. */
function closedPort(): Promise<number> {
  return new Promise((resolve, reject) => {
    const server = createServer();
    server.once('error', reject);
    server.listen(0, '127.0.0.1', () => {
      const { port } = server.address() as AddressInfo;
      server.close(() => resolve(port));
    });
  });
}

type Step = 'passed' | 'failed' | 'untried' | 'none';

/** Tests `target`'s connection from its page, and expects each step and the summary's words. */
async function testOn(page: Page, target: string, steps: readonly [Step, Step, Step], summary: string | RegExp, base?: string): Promise<void> {
  await page.goto(appUrl(`admin/targets/${target}`, base));
  const button = page.getByTestId('admin-test-button');
  await button.click();
  const result = page.getByTestId('admin-test-result');
  await expect(result).toBeVisible({ timeout: 40_000 });
  await expect(button).toBeFocused();
  for (const [i, id] of ['reach', 'trust', 'sign-in'].entries()) {
    await expect(page.getByTestId(`admin-test-${id}`), `${target}'s ${id}`).toHaveAttribute('data-step', steps[i]!);
  }
  await expect(page.getByTestId('admin-test-summary')).toContainText(summary);
}

test('an ssh target is tested from its page: reached, its key trusted, its certificate taken; or what failed @app', async ({ page }) => {
  const state = env('SALSA_E2E_STATE');
  const ok = sshTargetFor(state, [], 'test-ssh');
  const s = ok.sshd;
  const [closed, badpin] = [uniqueName('test-ssh-closed'), uniqueName('test-ssh-badpin')];
  made = { state, targets: [closed, badpin], secrets: [] };
  try {
    for (const [name, port, pin] of [
      [closed, await closedPort(), s.host_key_sha256],
      [badpin, s.port, 'SHA256:' + 'A'.repeat(43)],
    ] as const) {
      const added = salsaCli(['target', 'add', name, '--kind', 'ssh', '--host', '127.0.0.1', '--port', String(port), '--user', s.user, '--host-key', pin], state);
      expect(added.status, added.stderr).toBe(0);
    }
    await testOn(page, ok.target, ['passed', 'passed', 'passed'], `Connected to 127.0.0.1:${s.port}: it is the host you trust, and it took the credentials.`);
    await expect(page.getByTestId('admin-test-detail')).toHaveCount(0);
    // It works, so the next step is its session; a test that failed offers none.
    await expect(page.getByTestId('admin-test-open')).toHaveText(`Open ${ok.target}`);
    await expect(page.getByTestId('admin-test-open')).toHaveAttribute('href', new URL(appUrl(`targets/${ok.target}`)).pathname);
    await expect(page.getByTestId('admin-test-result').locator('dt').nth(2)).toHaveText('Signed in');
    await testOn(page, closed, ['failed', 'untried', 'untried'], 'Salsa couldn’t reach 127.0.0.1:');
    await expect(page.getByTestId('admin-test-open')).toHaveCount(0);
    await expect(page.getByTestId('admin-test-detail')).toContainText('refused');
    await testOn(page, badpin, ['passed', 'failed', 'untried'], 'presented a key that isn’t the trusted one');
    await expect(page.getByTestId('admin-test-detail')).toContainText(s.host_key_sha256);
    // Each test is audited as the admin, the target its subject.
    const audit = salsaCli(['audit', 'list', '--json', '--limit', '0'], state);
    expect(audit.status, audit.stderr).toBe(0);
    const tested = (JSON.parse(audit.stdout) as { entries: Array<{ action: string; subject: string; detail: unknown }> }).entries.filter((e) => e.action === 'target.tested');
    for (const name of [ok.target, closed, badpin]) {
      expect(tested.filter((e) => e.subject === name).map((e) => e.detail)).toEqual([{ kind: 'ssh' }]);
    }
  } finally {
    ok.done();
  }
});

test('an ssh target whose sign-in asks a person is reached and trusted, its sign-in not tried, not refused @app', async ({ page }) => {
  // The auth server's config targets: kbd-otp takes the certificate, then asks a code and a PIN;
  // kbd-two takes only keyboard-interactive; pw-vault signs in with its vaulted password.
  const auth = env('SALSA_AUTH_URL');
  for (const target of ['kbd-otp', 'kbd-two']) {
    await testOn(page, target, ['passed', 'passed', 'untried'], 'it is the host you trust. Its sign-in wasn’t tried', auth);
    await expect(page.getByTestId('admin-test-result')).toHaveAttribute('data-ok', 'true');
    await expect(page.getByTestId('admin-test-detail')).toContainText('only a person answers (keyboard-interactive)');
    await expect(page.getByTestId('admin-test-summary')).not.toContainText('refused');
  }
  await testOn(page, 'pw-vault', ['passed', 'passed', 'passed'], 'it is the host you trust, and it took the credentials.', auth);
});

test('an ssh host that refuses the credentials is a failed sign-in, though it would go on to ask a person @app', async ({ page }) => {
  // The auth server's up-pw and up-cert: an account that lists publickey, password and
  // keyboard-interactive after each refusal, as upstream OpenSSH's default does. up-pw's vaulted
  // password is wrong, and neither's certificate is taken (its principal isn't listed).
  const auth = env('SALSA_AUTH_URL');
  for (const target of ['up-pw', 'up-cert']) {
    await testOn(page, target, ['passed', 'passed', 'failed'], 'refused the credentials', auth);
    await expect(page.getByTestId('admin-test-result')).toHaveAttribute('data-ok', 'false');
    await expect(page.getByTestId('admin-test-detail')).not.toContainText('only a person answers');
  }
  await expect(page.getByTestId('admin-test-detail')).toContainText('refused the certificate for upstream');
  // A failed result's edge isn't a passed one's.
  const edge = () => page.getByTestId('admin-test-result').evaluate((e) => getComputedStyle(e).borderInlineStartColor);
  const failedEdge = await edge();
  await testOn(page, 'pw-vault', ['passed', 'passed', 'passed'], 'it took the credentials.', auth);
  expect(await edge()).not.toBe(failedEdge);
});

test('an rdp target is tested from its page: reached, its certificate pinned, its password taken; or what failed @app', async ({ page }) => {
  test.setTimeout(120_000);
  const state = env('SALSA_E2E_STATE');
  const rdp = await startRdp();
  desktops.push(rdp);
  const names = ['test-rdp', 'test-rdp-closed', 'test-rdp-badpin', 'test-rdp-badpass'].map((p) => uniqueName(p));
  const [ok, closed, badpin, badpass] = names as [string, string, string, string];
  made = { state, targets: names, secrets: names.map((n) => `${n}-pw`) };
  const variants: Array<[string, Rdp]> = [
    [ok, rdp],
    [closed, { ...rdp, port: await closedPort() }],
    [badpin, { ...rdp, cert_sha256: '0'.repeat(64) }],
    [badpass, { ...rdp, password: `${rdp.password}-not` }],
  ];
  for (const [name, at] of variants) addRdpTarget(state, name, at);
  await testOn(page, ok, ['passed', 'passed', 'passed'], `Connected to 127.0.0.1:${rdp.port}`);
  // Once it opened, the test watched the desktop as `salsa rdp probe` does, and says what a
  // session gets: the graphics pipeline's version, video, the codecs and the frame rate; and what
  // it stored for the connection.
  await expect(page.getByTestId('admin-test-probe')).toBeVisible();
  await expect(page.getByTestId('admin-test-probe-gfx')).toHaveText(/^Graphics pipeline 10\.\d+$/);
  await expect(page.getByTestId('admin-test-probe-video')).toHaveText(/^(Allowed|Declined)/);
  await expect(page.getByTestId('admin-test-probe-codecs')).toHaveText(/^[a-z0-9-]+ \(\d+\)/);
  await expect(page.getByTestId('admin-test-probe-rate')).toHaveText(/^At most [1-9]\d* frames? in a second \([1-9]\d* in [\d.]+ s\)$/);
  await expect(page.getByTestId('admin-test-probe-stored')).toHaveText(/^video (allowed|declined)/);
  await expect(page.getByTestId('admin-test-probe-ended')).toHaveCount(0);
  await testOn(page, closed, ['failed', 'untried', 'untried'], 'Salsa couldn’t reach');
  await expect(page.getByTestId('admin-test-probe')).toHaveCount(0);
  await testOn(page, badpin, ['passed', 'failed', 'untried'], 'presented a certificate that isn’t the pinned one');
  await expect(page.getByTestId('admin-test-detail')).toContainText(rdp.cert_sha256);
  await testOn(page, badpass, ['passed', 'passed', 'failed'], 'refused the credentials');
});

test('an rdp host that prefers RemoteFX is reported as a session sees it, and one that closes while watched is said to have ended @app', async ({ page }) => {
  test.setTimeout(120_000);
  const state = env('SALSA_E2E_STATE');
  // FreeRDP's shadow server sending RemoteFX inside the graphics pipeline: it does to a session
  // that advertises it, as a person's full session and `salsa rdp probe` do.
  const rdp = await startRdp(['--codec', 'cavideo']);
  desktops.push(rdp);
  const name = uniqueName('test-rdp-rfx');
  made = { state, targets: [name], secrets: [`${name}-pw`] };
  addRdpTarget(state, name, rdp);
  await testOn(page, name, ['passed', 'passed', 'passed'], `Connected to 127.0.0.1:${rdp.port}`);
  await expect(page.getByTestId('admin-test-probe-codecs')).toContainText(/\bremotefx \(\d+\)/);
  // It draws all the time: far more than the 2 frames a session without RemoteFX got from it.
  const rate = (await page.getByTestId('admin-test-probe-rate').textContent()) ?? '';
  expect(Number(/\((\d+) in/.exec(rate)?.[1]), rate).toBeGreaterThanOrEqual(20);
  await expect(page.getByTestId('admin-test-probe-ended')).toHaveCount(0);

  // The host goes away while the test watches it (it opens in well under a second, then watches
  // for 5): the watch stops there, and the report says the host ended the session, with no
  // version or codecs it didn't learn.
  await page.getByTestId('admin-test-button').click();
  await page.waitForTimeout(3_000);
  await stopVnc(rdp);
  await expect(page.getByTestId('admin-test-probe-ended')).toContainText('The host ended the session after', { timeout: 40_000 });
  await expect(page.getByTestId('admin-test-probe-ended')).toContainText('(target_closed)');
  await expect(page.getByTestId('admin-test-probe-gfx')).toHaveCount(0);
  await expect(page.getByTestId('admin-test-probe-codecs')).toHaveCount(0);
  await expect(page.getByTestId('admin-test-probe-rate')).toHaveText(/ in [0-4](\.\d)? s\)$/);
});

test('a vnc target over VeNCrypt is tested from its page: reached, its certificate pinned, its password taken; or what failed @app', async ({ page }) => {
  test.setTimeout(120_000);
  const state = env('SALSA_E2E_STATE');
  const password = randomBytes(4).toString('hex');
  const pw = passwordFile(password);
  let vnc: Vnc & { cert_sha256: string };
  try {
    vnc = (await startVnc(['--server', 'tigervnc', '--security', 'x509vnc', '--password-file', pw.file])) as Vnc & { cert_sha256: string };
  } finally {
    pw.remove();
  }
  desktops.push(vnc);
  // A plain VNC server, with nothing to pin.
  const plain = await startVnc();
  desktops.push(plain);
  const names = ['test-vnc', 'test-vnc-closed', 'test-vnc-badpin', 'test-vnc-badpass', 'test-vnc-nosecret', 'test-vnc-unpinned'].map((p) => uniqueName(p));
  const [ok, closed, badpin, badpass, nosecret, unpinned] = names as [string, string, string, string, string, string];
  made = { state, targets: names, secrets: names.map((n) => `${n}-pw`) };
  const variants: Array<[string, number, string, string]> = [
    [ok, vnc.port, vnc.cert_sha256, password],
    [closed, await closedPort(), vnc.cert_sha256, password],
    [badpin, vnc.port, '0'.repeat(64), password],
    // VNC authentication reads 8 bytes of a password: another 8 (the testenv's are hex digits).
    [badpass, vnc.port, vnc.cert_sha256, 'wrongpw!'],
  ];
  for (const [name, port, pin, value] of variants) {
    addTarget(state, name, port, ['--password-ref', `${name}-pw`, '--cert-sha256', pin]);
    const set = salsaCli(['secret', 'set', `${name}-pw`, '--target', name], state, value);
    expect(set.status, set.stderr).toBe(0);
  }
  await testOn(page, ok, ['passed', 'passed', 'passed'], `Connected to 127.0.0.1:${vnc.port}`);
  await testOn(page, closed, ['failed', 'untried', 'untried'], 'Salsa couldn’t reach');
  await testOn(page, badpin, ['passed', 'failed', 'untried'], 'presented a certificate that isn’t the pinned one');
  await testOn(page, badpass, ['passed', 'passed', 'failed'], 'refused the credentials');
  // Its password names a secret that isn't bound to it: the host isn't contacted, and the page
  // says what is missing, not that the host refused anything.
  addTarget(state, nosecret, vnc.port, ['--password-ref', `${nosecret}-pw`, '--cert-sha256', vnc.cert_sha256]);
  await testOn(page, nosecret, ['untried', 'untried', 'untried'], 'This connection’s saved settings are incomplete, so Salsa didn’t contact');
  await expect(page.getByTestId('admin-test-summary')).not.toContainText('refused');
  await expect(page.getByTestId('admin-test-detail')).toContainText(`the vault secret ${nosecret}-pw, which isn't bound to it`);
  // Nothing pinned: connected, but not called the host you trust.
  addTarget(state, unpinned, plain.port);
  await testOn(page, unpinned, ['passed', 'none', 'passed'], 'Its identity wasn’t checked: this connection pins no certificate.');
  await expect(page.getByTestId('admin-test-summary')).not.toContainText('the host you trust');
  await expect(page.getByTestId('admin-test-detail')).toContainText('no VeNCrypt certificate to check');
});

test("no axe violation in a test's answer, passed or failed, in either theme @app", async ({ browser }) => {
  const state = env('SALSA_E2E_STATE');
  const ok = sshTargetFor(state, [], 'test-axe');
  const closed = uniqueName('test-axe-closed');
  made = { state, targets: [closed], secrets: [] };
  const found: string[] = [];
  try {
    const added = salsaCli(['target', 'add', closed, '--kind', 'ssh', '--host', '127.0.0.1', '--port', String(await closedPort()), '--user', ok.sshd.user, '--host-key', ok.sshd.host_key_sha256], state);
    expect(added.status, added.stderr).toBe(0);
    for (const theme of ['light', 'dark'] as const) {
      const page = await themed(browser, theme);
      await testOn(page, ok.target, ['passed', 'passed', 'passed'], 'Connected to');
      for (const v of await axeViolations(page)) found.push(`passed (${theme}): ${v}`);
      await testOn(page, closed, ['failed', 'untried', 'untried'], 'Salsa couldn’t reach');
      for (const v of await axeViolations(page)) found.push(`failed (${theme}): ${v}`);
      await page.context().close();
    }
  } finally {
    ok.done();
  }
  expect(found).toEqual([]);
});

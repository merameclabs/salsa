// Host trust from the app: an admin adds an ssh target and an rdp target with
// nothing but the browser, pinning the host key and the certificate the form fetched from the
// host ("Fetch from the host", admin_host_fetch). Nothing is pinned until the admin chooses to,
// and each target then opens. A fetch from a port where nothing listens, or with no address,
// says so. On the `--dev` server, whose browser is an admin; the targets are the tests' own.

import { expect, test } from '@playwright/test';

import { appUrl, axeViolations, themed } from './app-helpers.ts';
import { choose, cleanUp, field, fill, newSecret, openFromHome, save, sshd, unlistedPrincipal } from './app-admin-helpers.ts';
import { type Rdp, env, salsaCli, sshTargetName, startRdp, stopVnc, uniqueName } from './desktop-helpers.ts';
import { salsaUrl } from './helpers.ts';

let made: { state: string; targets: string[]; secrets: string[] } | null = null;
const desktops: Rdp[] = [];
test.afterEach(async () => {
  if (made !== null) cleanUp(made.state, made.targets, made.secrets);
  made = null;
  for (const d of desktops.splice(0)) await stopVnc(d);
});

test('an admin pins an ssh host key fetched from the host, and the target opens @app', async ({ page }) => {
  // A name of this test's own, whose principal the test sshd lists (`sshTargetName`).
  const name = sshTargetName('adm-fetch-ssh');
  made = { state: env('SALSA_E2E_STATE'), targets: [name], secrets: [] };
  const s = sshd();
  await page.goto(appUrl());
  await page.getByTestId('app-nav-admin').click();
  await page.getByTestId('app-admin-add').click();
  await fill(page, 'name', name);
  await expect(field(page, 'kind-ssh')).toBeChecked();

  // No address yet: the fetch says what it needs, and asks nothing.
  await page.getByTestId('admin-fetch-ssh-button').click();
  await expect(page.getByTestId('admin-fetch-ssh-error')).toHaveText('Enter the host and its port first.');

  // A port where nothing listens: the host didn't answer, in words.
  await fill(page, 'address.host', '127.0.0.1');
  await fill(page, 'address.port', '1');
  await page.getByTestId('admin-fetch-ssh-button').click();
  await expect(page.getByTestId('admin-fetch-ssh-error')).toContainText('The host didn’t answer as an SSH server');

  // The sshd's port: what the host presented, shown and not yet pinned.
  await fill(page, 'address.port', String(s.port));
  await fill(page, 'user', s.user);
  await expect(page.getByTestId('admin-fetch-ssh-error')).toHaveCount(0);
  await page.getByTestId('admin-fetch-ssh-button').click();
  const result = page.getByTestId('admin-fetch-ssh-result');
  await expect(result).toContainText(`127.0.0.1:${s.port} presented this key:`);
  await expect(page.getByTestId('admin-fetch-fingerprint')).toHaveText(s.host_key_sha256);
  await expect(page.getByTestId('admin-fetch-algorithm')).not.toBeEmpty();
  await expect(field(page, 'host_trust.sha256')).toHaveValue('');

  // A changed address drops what was fetched: a pin comes only from the address in the form.
  await fill(page, 'address.port', '2');
  await expect(result).toHaveCount(0);
  await fill(page, 'address.port', String(s.port));
  await page.getByTestId('admin-fetch-ssh-button').click();

  // Pin it: the field holds it, and the target saves and opens.
  await page.getByTestId('admin-fetch-ssh-pin').click();
  await expect(field(page, 'host_trust.sha256')).toHaveValue(s.host_key_sha256);
  await expect(page.getByTestId('admin-fetch-ssh-status')).toHaveText('Pinned. Save the connection to keep it.');
  await save(page, name);
  await openFromHome(page, salsaUrl(), name);
  await page.getByTestId('app-session-menu').click();
  await page.getByTestId('app-session-close').click();
  await expect(page.getByTestId('app-home')).toBeVisible();

  // Its edit form fetches again, and finds the pin it holds.
  await page.goto(appUrl(`admin/targets/${name}`));
  await page.getByTestId('admin-fetch-ssh-button').click();
  await expect(page.getByTestId('admin-fetch-ssh-status')).toHaveText('This is the pin already.');
  await expect(page.getByTestId('admin-fetch-ssh-pin')).toHaveCount(0);
});

test('an ssh target the test sshd lists no principal for fails to open, naming global-setup.ts @app', async ({ page }) => {
  // The mistake a new test makes (harness README, "The test hosts"): a target on the sshd whose
  // name neither `sshTargetFor` nor `sshTargetName` gave, nor is one of global-setup.ts's
  // `--target`s. Its open fails on the element's auth_failed, not a 20 s wait for salsa-ready, and
  // the error says what lists a name.
  const name = uniqueName('adm-unlisted-ssh');
  const state = env('SALSA_E2E_STATE');
  made = { state, targets: [name], secrets: [] };
  const s = sshd();
  const added = salsaCli(['target', 'add', name, '--kind', 'ssh', '--host', '127.0.0.1', '--port', String(s.port), '--user', s.user, '--host-key', s.host_key_sha256], state);
  expect(added.status, added.stderr).toBe(0);
  const opened = await openFromHome(page, salsaUrl(), name).then(
    () => null,
    (e: Error) => e.message,
  );
  // auth_failed, the element's error, not the fixture's 20 s timeout.
  expect(opened).toContain(`opening ${name}: auth_failed: `);
  expect(opened).toContain(`doesn't list the principal ${name}/${s.user}`);
  expect(opened).toContain('sshTargetFor(state) in web/tests/e2e/desktop-helpers.ts');
  expect(opened).toContain('sshTargetName()');
  expect(opened).toContain('web/tests/e2e/global-setup.ts');
  expect(opened).toContain(`${s.principals} lists dev-ssh/${s.user}, `);
  // A listed name is no such failure: the hint is for the principal, not any auth_failed.
  expect(unlistedPrincipal('dev-ssh')).toBeNull();
});

test('an admin pins an rdp certificate fetched from the host, and the target opens @app', async ({ page }) => {
  test.setTimeout(120_000);
  const name = uniqueName('adm-fetch-rdp');
  made = { state: env('SALSA_E2E_STATE'), targets: [name], secrets: [`${name}-password`] };
  const rdp = await startRdp();
  desktops.push(rdp);
  await page.goto(appUrl());
  await page.getByTestId('app-nav-admin').click();
  await page.getByTestId('app-admin-add').click();
  await fill(page, 'name', name);
  await choose(page, 'kind', 'rdp');
  await expect(page.getByTestId('admin-fetch-ssh')).toHaveCount(0);
  await fill(page, 'address.host', '127.0.0.1');
  await fill(page, 'address.port', String(rdp.port));
  await page.getByTestId('admin-fetch-rdp-button').click();
  await expect(page.getByTestId('admin-fetch-rdp-result')).toContainText(`127.0.0.1:${rdp.port} presented this certificate:`);
  await expect(page.getByTestId('admin-fetch-sha256')).toHaveText(rdp.cert_sha256);
  // What prints it on a Windows host, to compare.
  await expect(page.getByTestId('admin-fetch-command')).toContainText("'Cert:\\LocalMachine\\Remote Desktop'");
  await expect(page.getByTestId('admin-fetch-subject')).not.toBeEmpty();
  await expect(page.getByTestId('admin-fetch-issuer')).not.toBeEmpty();
  await expect(page.getByTestId('admin-fetch-validity')).toContainText(/^from \d{4}-\d\d-\d\dT.* to \d{4}-/);
  await expect(field(page, 'cert_sha256')).toHaveValue('');
  await page.getByTestId('admin-fetch-rdp-pin').click();
  await expect(field(page, 'cert_sha256')).toHaveValue(rdp.cert_sha256);
  await choose(page, 'login.auth.type', 'ntlm');
  await fill(page, 'login.credentials.user', rdp.user);
  await newSecret(page, 'login.credentials.password_ref', rdp.password);
  await save(page, name);
  await openFromHome(page, salsaUrl(), name);
});

test("no axe violation in a fetch's answer or its refusal, in either theme @app", async ({ browser }) => {
  const s = sshd();
  const found: string[] = [];
  for (const theme of ['light', 'dark'] as const) {
    const page = await themed(browser, theme);
    await page.goto(appUrl('admin/targets/new'));
    await fill(page, 'address.host', '127.0.0.1');
    await fill(page, 'address.port', '1');
    await page.getByTestId('admin-fetch-ssh-button').click();
    await expect(page.getByTestId('admin-fetch-ssh-error')).toBeVisible();
    for (const v of await axeViolations(page)) found.push(`the refusal (${theme}): ${v}`);
    await fill(page, 'address.port', String(s.port));
    await fill(page, 'host_trust.sha256', 'SHA256:' + 'A'.repeat(43));
    await page.getByTestId('admin-fetch-ssh-button').click();
    await expect(page.getByTestId('admin-fetch-ssh-status')).toHaveText('It isn’t the pin the form holds now.');
    for (const v of await axeViolations(page)) found.push(`the answer (${theme}): ${v}`);
    await page.context().close();
  }
  expect(found).toEqual([]);
});

test('only the latest fetch of the form’s address answers: a late one is dropped @app', async ({ page }) => {
  // Two fetches of addresses the form then left are held here (`page.route`) and answered only
  // after the address changed, one with a key and one with a refusal: neither is ever shown, and
  // the key pinned is the sshd's, from the fetch of the address the form holds.
  const s = sshd();
  const [first, second] = [45111, 45112];
  const held = new Map<number, (r: { status: number; json: unknown }) => Promise<void>>();
  const asked = new Map<number, () => void>();
  await page.route(
    (url) => url.pathname === '/api/v1/admin/host-fetch',
    async (route) => {
      const port = (route.request().postDataJSON() as { port: number }).port;
      if (port !== first && port !== second) return route.continue();
      held.set(port, (r) => route.fulfill(r));
      asked.get(port)?.();
    },
  );
  const askedFor = (port: number) => new Promise<void>((resolve) => asked.set(port, resolve));
  const answer = async (port: number, r: { status: number; json: unknown }) => {
    const responded = page.waitForResponse((res) => res.url().endsWith('/api/v1/admin/host-fetch') && (res.request().postDataJSON() as { port: number }).port === port);
    await held.get(port)!(r);
    await responded;
  };

  await page.goto(appUrl('admin/targets/new'));
  await expect(field(page, 'address.port')).toBeVisible();
  // Every answer or refusal the panel shows, as it shows it.
  await page.evaluate(() => {
    const seen: string[] = [];
    (window as unknown as { seenFetches: string[] }).seenFetches = seen;
    new MutationObserver(() => {
      for (const id of ['admin-fetch-ssh-result', 'admin-fetch-ssh-error']) {
        const text = document.querySelector(`[data-testid="${id}"]`)?.textContent;
        if (text && seen.at(-1) !== text) seen.push(text);
      }
    }).observe(document.body, { subtree: true, childList: true, characterData: true });
  });

  await fill(page, 'address.host', '127.0.0.1');
  await fill(page, 'address.port', String(first));
  let wait = askedFor(first);
  await page.getByTestId('admin-fetch-ssh-button').click();
  await wait;
  // The port changes while the fetch goes, and its key comes after: it isn't the form's address's.
  await fill(page, 'address.port', String(second));
  await answer(first, { status: 200, json: { kind: 'ssh', host: '127.0.0.1', port: first, ssh: { algorithm: 'ssh-ed25519', fingerprint: 'SHA256:' + 'B'.repeat(43) }, rdp: null } });
  await expect(page.getByTestId('admin-fetch-ssh-button')).toBeEnabled();

  // A second fetch, then a third of the sshd's port while it is still in flight.
  wait = askedFor(second);
  await page.getByTestId('admin-fetch-ssh-button').click();
  await wait;
  await fill(page, 'address.port', String(s.port));
  await page.getByTestId('admin-fetch-ssh-button').click();
  await expect(page.getByTestId('admin-fetch-fingerprint')).toHaveText(s.host_key_sha256);
  // The second's refusal comes last, and the sshd's key stays.
  await answer(second, { status: 503, json: { type: 'about:blank', title: 'Service Unavailable', status: 503, code: 'target_unavailable', detail: 'late', retryable: false, errors: null } });
  await page.getByTestId('admin-fetch-ssh-pin').click();
  await expect(field(page, 'host_trust.sha256')).toHaveValue(s.host_key_sha256);
  // A fetch after both late answers arrived: they are past, and the pin is the sshd's.
  await page.getByTestId('admin-fetch-ssh-button').click();
  await expect(page.getByTestId('admin-fetch-ssh-status')).toHaveText('This is the pin already.');
  await expect(page.getByTestId('admin-fetch-ssh-result')).toContainText(`127.0.0.1:${s.port} presented this key:`);

  const seen = await page.evaluate(() => (window as unknown as { seenFetches: string[] }).seenFetches);
  expect(seen.filter((text) => !text.includes(`127.0.0.1:${s.port} presented this key:`))).toEqual([]);
});

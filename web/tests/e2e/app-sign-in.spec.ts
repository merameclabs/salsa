// Signing in to the app with OIDC on the login server,
// from a deep link and back to it, and signing out; and a failed sign-in's reason, in the app.
// Each test signs in fresh in its own context (the server's users are shared by every worker).
// The sign-in is a card, and a failed one says why in it, with Try again.
// A sign-in, a failed one and a sign-out are in the audit log.

import { type Page, expect, test } from '@playwright/test';

import { appSignOut, appSignedIn, appUrl, idpSignIn, sessionOpen } from './app-helpers.ts';
import { addVirtualAuthenticator, loginUrl } from './helpers.ts';

/** The passkeys' ids Preferences lists. */
async function passkeyIds(page: Page): Promise<string[]> {
  if ((await page.getByTestId('app-passkeys-list').count()) === 0) return [];
  return page
    .getByTestId('app-passkeys-list')
    .locator('li')
    .evaluateAll((items) => items.map((li) => (li as HTMLElement).dataset['testid']!.replace(/^app-passkey-/, '')));
}

test('signing in with OIDC from a deep link returns to it, and signing out returns to sign-in @app', async ({ browser }) => {
  const context = await browser.newContext({ ignoreHTTPSErrors: true });
  const page = await context.newPage();
  // Signed out, the deep link is sign-in, which keeps the way back.
  await page.goto(appUrl('targets/dev-ssh', loginUrl()));
  await expect(page).toHaveURL(appUrl(`sign-in?return_to=${encodeURIComponent('/app/targets/dev-ssh')}`, loginUrl()));
  await expect(page.getByTestId('app-sign-in')).toBeVisible();
  await expect(page.locator('main h1')).toHaveText('Sign in');
  await expect(page.getByTestId('app-user-menu')).toHaveCount(0);
  // Through the IdP and back to the deep link, where the terminal opens.
  await page.getByTestId('app-sign-in-oidc').click();
  await expect(page.locator('#login')).toBeVisible();
  await idpSignIn(page, 'alice@example.test');
  await expect(page).toHaveURL(appUrl('targets/dev-ssh', loginUrl()));
  await expect(page.getByTestId('app-session-target')).toHaveText('dev-ssh');
  await sessionOpen(page);
  await expect(page.getByTestId('app-user-menu')).toHaveText('alice@example.test');
  // The sign-in's return cookie is gone; the session's is the browser's.
  const cookies = (await context.cookies()).map((c) => c.name);
  expect(cookies).toContain('__Host-salsa_session');
  expect(cookies).not.toContain('__Host-salsa_return');
  // The user's menu has Sign out after the themes.
  await page.getByTestId('app-user-menu').click();
  await expect(page.getByTestId('app-menu-sign-out')).toBeVisible();
  await page.getByTestId('app-menu-sign-out').click();
  await expect(page).toHaveURL(appUrl('sign-in', loginUrl()));
  await expect(page.getByTestId('app-sign-in')).toBeVisible();
  await expect(page.getByTestId('app-user-menu')).toHaveCount(0);
  // The server agrees: `me` is 401, and home is sign-in again.
  const me = await page.evaluate(async () => {
    const r = await fetch('/api/v1/me');
    return { status: r.status, type: r.headers.get('content-type'), code: ((await r.json()) as { code: string }).code };
  });
  expect(me).toEqual({ status: 401, type: 'application/problem+json', code: 'unauthenticated' });
  await page.goto(appUrl('', loginUrl()));
  await expect(page).toHaveURL(appUrl(`sign-in?return_to=${encodeURIComponent('/app/')}`, loginUrl()));
  await context.close();
});

test('a failed sign-in shows its reason in the app @app', async ({ browser }) => {
  const context = await browser.newContext({ ignoreHTTPSErrors: true });
  const page = await context.newPage();
  // The IdP denies: its callback carries `error`, with the flow's own state.
  await page.goto(appUrl(`sign-in?return_to=${encodeURIComponent('/app/?q=dev')}`, loginUrl()));
  // The state is the IdP's authorization request's, which the start's 303 names.
  const authorize = page.waitForRequest((r) => !r.url().startsWith(loginUrl()) && new URL(r.url()).searchParams.has('state'));
  await page.getByTestId('app-sign-in-oidc').click();
  const state = new URL((await authorize).url()).searchParams.get('state');
  await expect(page.locator('#login')).toBeVisible();
  expect(state).toBeTruthy();
  await page.goto(`${loginUrl()}/auth/oidc/callback?error=access_denied&state=${encodeURIComponent(state ?? '')}`);
  await expect(page).toHaveURL(appUrl('sign-in?login_error=login_denied', loginUrl()));
  const error = page.getByTestId('app-sign-in-error');
  await expect(error).toHaveAttribute('role', 'alert');
  await expect(error).toHaveText('The identity provider refused the sign-in. Try again, or ask your administrator for access.');
  await expect(page.getByTestId('app-sign-in-oidc')).toBeVisible();
  expect((await context.cookies()).map((c) => c.name)).not.toContain('__Host-salsa_return');

  // A replayed callback: a sign-in that succeeded, its callback opened again from another
  // browser's sign-in, fails as expired.
  let callback: string | null = null;
  const first = await context.newPage();
  first.on('request', (r) => {
    if (r.url().startsWith(`${loginUrl()}/auth/oidc/callback`)) callback = r.url();
  });
  await first.goto(appUrl('sign-in', loginUrl()));
  await first.getByTestId('app-sign-in-oidc').click();
  await idpSignIn(first, 'alice@example.test');
  await expect(first.getByTestId('app-home')).toBeVisible();
  expect(callback).not.toBeNull();
  const other = await browser.newContext({ ignoreHTTPSErrors: true });
  const replay = await other.newPage();
  await replay.goto(appUrl('sign-in', loginUrl()));
  await replay.getByTestId('app-sign-in-oidc').click();
  await expect(replay.locator('#login')).toBeVisible();
  await replay.goto(callback ?? '');
  await expect(replay).toHaveURL(/\/app\/sign-in\?login_error=login_(expired|failed)$/);
  const code = new URL(replay.url()).searchParams.get('login_error');
  await expect(replay.getByTestId('app-sign-in-error')).toHaveText(
    code === 'login_expired'
      ? 'The sign-in took too long or was started elsewhere. Sign in again.'
      : 'The sign-in failed. Try again, or ask your administrator.',
  );
  await expect(replay.getByTestId('app-user-menu')).toHaveCount(0);
  // A code the catalogue doesn't know is named.
  await replay.goto(appUrl('sign-in?login_error=made_up', loginUrl()));
  await expect(replay.getByTestId('app-sign-in-error')).toHaveText('The sign-in failed (made_up). Try again, or ask your administrator.');
  await other.close();
  await context.close();
});

test("a failed sign-in says why in the card, and Try again signs in: the identity provider's, and a passkey cancelled @app", async ({ browser }) => {
  test.setTimeout(90_000);
  // An unknown code from the identity provider's way back: its reason in the card, and Try again
  // goes to the identity provider again, which signs in.
  const context = await browser.newContext({ ignoreHTTPSErrors: true });
  const page = await context.newPage();
  await page.goto(appUrl('sign-in?login_error=made_up', loginUrl()));
  const card = page.getByTestId('app-sign-in').locator('.welcome-card');
  await expect(card.getByTestId('app-sign-in-error')).toHaveText('The sign-in failed (made_up). Try again, or ask your administrator.');
  await expect(card.getByTestId('app-welcome-brand')).toHaveText('Salsa');
  // The identity provider's way first: it is the primary one.
  await expect(card.locator('.sign-in-methods > *').first()).toHaveAttribute('data-testid', 'app-sign-in-oidc');
  await expect(card.getByTestId('app-sign-in-oidc')).toHaveClass(/primary/);
  await card.getByTestId('app-sign-in-again').click();
  await expect(page.locator('#login')).toBeVisible();
  await idpSignIn(page, 'alice@example.test');
  await expect(page.getByTestId('app-user-menu')).toHaveText('alice@example.test');
  await context.close();

  // A final code has no Try again: another try can't mend it.
  const other = await browser.newContext({ ignoreHTTPSErrors: true });
  const off = await other.newPage();
  await off.goto(appUrl('sign-in?login_error=login_disabled', loginUrl()));
  await expect(off.getByTestId('app-sign-in-error')).toHaveText('An admin has turned off your account.');
  await expect(off.getByTestId('app-sign-in-oidc')).toBeVisible();
  await expect(off.getByTestId('app-sign-in-again')).toHaveCount(0);
  await other.close();

  // A passkey of alice's (other tests add hers meanwhile: this authenticator holds this one alone).
  const alice = await appSignedIn(browser, 'alice@example.test', 'preferences');
  const { cdp, authenticatorId } = await addVirtualAuthenticator(alice);
  await expect(alice.getByTestId('app-passkeys-list').or(alice.getByTestId('app-passkeys-empty'))).toBeVisible();
  const before = await passkeyIds(alice);
  await alice.getByTestId('app-passkey-add').click();
  await expect(alice.getByTestId('app-passkeys-status')).toHaveText('Passkey added');
  const { credentials } = await cdp.send('WebAuthn.getCredentials', { authenticatorId });
  expect(credentials).toHaveLength(1);
  await alice.getByTestId('app-user-menu').click();
  await alice.getByTestId('app-menu-sign-out').click();
  await expect(alice.getByTestId('app-sign-in-passkey')).toBeVisible();

  // Cancelled: the device has no passkey to give, so the browser refuses; the card says so.
  await cdp.send('WebAuthn.clearCredentials', { authenticatorId });
  await alice.getByTestId('app-sign-in-passkey').click();
  await expect(alice.getByTestId('app-sign-in-error')).toHaveText(
    'The passkey sign-in was cancelled, or this device has no passkey for this server. Try again, or use another way to sign in.',
  );
  await expect(alice.getByTestId('app-user-menu')).toHaveCount(0);
  // Try again from the keyboard, still with none: the alert again, and the focus on the passkey's
  // button, which took it as Try again went.
  await alice.getByTestId('app-sign-in-again').focus();
  await alice.keyboard.press('Enter');
  await expect(alice.getByTestId('app-sign-in-again')).toBeVisible();
  await expect(alice.getByTestId('app-sign-in-passkey')).toBeFocused();
  // The passkey back on the device, Try again signs alice in.
  await cdp.send('WebAuthn.addCredential', { authenticatorId, credential: credentials[0]! });
  await alice.getByTestId('app-sign-in-again').click();
  await expect(alice.getByTestId('app-user-menu')).toHaveText('alice@example.test');

  // Its passkey removed again, from Preferences.
  await alice.goto(appUrl('preferences', loginUrl()));
  await expect(alice.getByTestId('app-passkeys-list')).toBeVisible();
  const added = (await passkeyIds(alice)).filter((id) => !before.includes(id));
  expect(added).toHaveLength(1);
  await alice.getByTestId(`app-passkey-remove-${added[0]}`).click();
  await alice.getByTestId('app-passkey-remove-confirm').click();
  await expect(alice.getByTestId(`app-passkey-${added[0]}`)).toHaveCount(0);
  await alice.context().close();
});

/** The audit log's rows as shown, read at once: each one's who, action, its words, subject and detail, newest first. */
async function auditRows(page: Page): Promise<{ who: string; action: string; text: string; subject: string; detail: string }[]> {
  await expect(page.getByTestId('app-audit-table').or(page.getByTestId('app-audit-empty'))).toBeVisible();
  return page.evaluate(() => {
    const all = (id: string) => [...document.querySelectorAll<HTMLElement>(`[data-testid="${id}"]`)];
    const [who, subjects, details] = ['app-audit-who', 'app-audit-subject-cell', 'app-audit-detail'].map(all);
    return all('app-audit-action-cell').map((a, i) => ({
      who: who?.[i]?.textContent?.trim() ?? '',
      action: a.dataset.action ?? '',
      text: a.textContent?.trim() ?? '',
      subject: subjects?.[i]?.textContent ?? '',
      detail: details?.[i]?.textContent ?? '',
    }));
  });
}

test('a sign-in, a failed one and a sign-out are in the audit log, with the method, the address and why @app', async ({ browser }) => {
  // nina (no roles) signs in through the IdP and out again; no other test signs her in, but a
  // repeat of this one can at the same time.
  const nina = await appSignedIn(browser, 'nina@example.test');
  await appSignOut(nina);
  // A callback with no flow of its browser's fails: the address's entry says why.
  const context = await browser.newContext({ ignoreHTTPSErrors: true });
  const stranger = await context.newPage();
  await stranger.goto(`${loginUrl()}/auth/oidc/callback?error=access_denied&state=not-a-flow`);
  await expect(stranger.getByTestId('app-sign-in-error')).toBeVisible();
  await context.close();

  // frank, an admin, finds her sign-in and its end by who and what: the newest is an end, and the
  // sign-in it ended has its subject (one login session's id), with how and from where.
  const frank = await appSignedIn(browser, 'frank@example.test', `audit?action=login&actor=${encodeURIComponent('nina@example.test')}`);
  const pair = async () => {
    const rows = await auditRows(frank);
    const ended = rows[0]?.action === 'login.ended' ? rows[0] : undefined;
    return { ended, signedIn: rows.find((r) => r.action === 'login.signed_in' && r.subject === ended?.subject) };
  };
  await expect.poll(async () => Boolean((await pair()).signedIn)).toBe(true);
  const { ended, signedIn } = await pair();
  expect(ended!.subject).toMatch(/^ls-[0-9a-f]{16}$/);
  expect(signedIn!.detail).toMatch(/^method: oidc, address: \S+$/);
  const address = signedIn!.detail.replace(/^.*address: /, '');
  expect(ended!.detail).toBe(`reason: signed_out, method: oidc, address: ${address}`);
  for (const row of [ended!, signedIn!]) expect(row.who).toBe('nina@example.test');
  expect(ended!.text).toBe('Sign-in session ended');

  // The failed one, by its action and its address: the stranger's, anonymous, with why. Other
  // tests' failed tries (passkeys.spec.ts's) come from this address too, so it is found by its
  // reason, not as the newest; a like try in the minute before it is counted into that one's run,
  // whose entry reads the same.
  await frank.goto(appUrl(`audit?action=login.failed&subject=${encodeURIComponent(address)}`, loginUrl()));
  const strangers = new RegExp(`^method: oidc, address: ${address.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}, reason: no live sign-in for this browser, tries: \\d+$`);
  await expect
    .poll(async () => (await auditRows(frank)).find((r) => strangers.test(r.detail)))
    .toMatchObject({ who: 'anonymous', action: 'login.failed', text: 'Sign-in failed', subject: address });
});

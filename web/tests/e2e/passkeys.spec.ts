// Passkeys: registering one while signed in, signing in with it alone, listing and
// removing, replay, ownership, and dev mode. Each test adds Chromium's virtual authenticator to
// its page before it registers (helpers.ts). alice's passkeys pile up in the login-mode server
// across parallel workers and repeats, so the tests assert on the passkeys they made, never on
// counts. In the app: a person's passkeys are in Preferences, and
// the old page's `/api/passkeys` routes are the contract's `passkey_*` operations.

import { type Page, expect, test } from '@playwright/test';

import { PROMPT, appSignIn, appSignOut, appSignedIn, appUrl, panel, panelOpen, screenText, typeLine } from './app-helpers.ts';
import { addVirtualAuthenticator, loginUrl, salsaUrl } from './helpers.ts';

const SIGN_IN_FAILED = 'The passkey sign-in didn’t work. Try again, or use another way to sign in.';

/**
 * Adds a passkey in Preferences and waits for it to finish: the new passkey's id, which the list
 * shows. Other tests add alice's passkeys meanwhile, so the id comes from the page's own
 * `passkey_create` answer, which a wrapper around the page's `fetch` keeps. (Playwright doesn't
 * read response bodies on a page with a WebAuthn CDP session.)
 */
async function addPasskey(page: Page): Promise<string> {
  await page.goto(appUrl('preferences', loginUrl()));
  await expect(page.getByTestId('app-prefs-passkeys')).toBeVisible();
  await expect(page.getByTestId('app-passkeys-list').or(page.getByTestId('app-passkeys-empty'))).toBeVisible();
  await page.evaluate(() => {
    const w = window as unknown as { __added?: Promise<string> };
    const original = window.fetch;
    let resolve: (id: string) => void = () => {};
    w.__added = new Promise((r) => (resolve = r));
    window.fetch = async (input, init) => {
      const response = await original(input, init);
      const url = new URL(String(input), location.href);
      if (url.pathname === '/api/v1/me/passkeys' && init?.method === 'POST' && response.status === 201) {
        window.fetch = original;
        resolve(((await response.clone().json()) as { id: string }).id);
      }
      return response;
    };
  });
  await page.getByTestId('app-passkey-add').click();
  await expect(page.getByTestId('app-passkeys-status')).toHaveText('Passkey added');
  const id = await page.evaluate(() => (window as unknown as { __added: Promise<string> }).__added);
  await expect(page.getByTestId(`app-passkey-${id}`)).toHaveCount(1);
  return id;
}

/** A call of the contract from the page: its status and JSON body (null when there is none). */
function api(page: Page, path: string, init: { method?: string; headers?: Record<string, string> } = {}): Promise<{ status: number; json: unknown }> {
  return page.evaluate(
    async ({ path, init }) => {
      const response = await fetch(path, { ...init, credentials: 'same-origin' });
      const type = response.headers.get('content-type') ?? '';
      const json = type.startsWith('application/json') || type.startsWith('application/problem+json');
      return { status: response.status, json: json ? ((await response.json()) as unknown) : null };
    },
    { path, init },
  );
}

/** Every passkey id of the page's person: `passkey_list`, each page of it. */
async function passkeyIds(page: Page): Promise<string[]> {
  const ids: string[] = [];
  let cursor: string | null = null;
  do {
    const query: string = cursor === null ? '?limit=200' : `?limit=200&cursor=${encodeURIComponent(cursor)}`;
    const listed = await api(page, `/api/v1/me/passkeys${query}`);
    expect(listed.status).toBe(200);
    const body = listed.json as { items: { id: string }[]; next_cursor: string | null };
    ids.push(...body.items.map((p) => p.id));
    cursor = body.next_cursor;
  } while (cursor !== null);
  return ids;
}

/** Signs out from the user's menu: the sign-in view, and no passkeys. */
async function signOut(page: Page): Promise<void> {
  await appSignOut(page);
  await expect(page.getByTestId('app-prefs-passkeys')).toHaveCount(0);
}

test('registers a passkey and signs in with it alone', async ({ page }) => {
  await addVirtualAuthenticator(page);
  await appSignIn(page, 'alice@example.test');
  await addPasskey(page);
  await signOut(page);

  // From here on, nothing may go to the IdP.
  const login = new URL(appUrl('', loginUrl())).origin;
  const elsewhere: string[] = [];
  page.on('request', (r) => {
    if (new URL(r.url()).origin !== login) elsewhere.push(r.url());
  });
  await expect(page.getByTestId('app-sign-in-passkey')).toHaveText('Sign in with a passkey');
  await page.getByTestId('app-sign-in-passkey').click();
  await expect(page.getByTestId('app-user-menu')).toHaveText('alice@example.test');
  expect(elsewhere).toEqual([]);
  const me = await api(page, '/api/v1/me');
  expect(me.status).toBe(200);
  expect((me.json as { method: string }).method).toBe('passkey');

  await page.getByTestId('app-nav-targets').click();
  await page.getByTestId('salsa-target-dev-ssh').click();
  await panelOpen(panel(page, 'dev-ssh'));
  await expect.poll(() => screenText(page)).toContain(PROMPT);
  await typeLine(page, 'echo passkey-$((40+2))');
  await expect.poll(() => screenText(page)).toContain('passkey-42');
  expect(elsewhere).toEqual([]);
});

test("lists passkeys and removes one, which then can't sign in", async ({ page }) => {
  await addVirtualAuthenticator(page);
  await appSignIn(page, 'alice@example.test');
  const id = await addPasskey(page);
  expect(id).toMatch(/^pk-[0-9a-f]{24}$/);
  const item = page.getByTestId(`app-passkey-${id}`);
  await expect(item).toContainText('Added');
  await expect(item).toContainText('never used');

  await page.getByTestId(`app-passkey-remove-${id}`).click();
  await page.getByTestId('app-passkey-remove-confirm').click();
  await expect(page.getByTestId('app-passkeys-status')).toHaveText('Passkey removed');
  await expect(item).toHaveCount(0);

  await signOut(page);
  await page.getByTestId('app-sign-in-passkey').click();
  await expect(page.getByTestId('app-sign-in-error')).toHaveText(SIGN_IN_FAILED);
  await expect(page.getByTestId('app-sign-in-error')).toBeVisible();
  await expect(page.getByTestId('app-user-menu')).toHaveCount(0);
  expect((await api(page, '/api/v1/me')).status).toBe(401);
});

test("a passkey sign-in can't be replayed", async ({ page }) => {
  await addVirtualAuthenticator(page);
  await appSignIn(page, 'alice@example.test');
  await addPasskey(page);
  await signOut(page);

  const statuses = await page.evaluate(async () => {
    const post = (path: string, body: unknown = {}): Promise<Response> =>
      fetch(path, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) });
    const start = async (): Promise<{ ceremony: string; publicKey: PublicKeyCredentialRequestOptionsJSON }> =>
      (await (await post('/auth/passkey/start')).json()) as {
        ceremony: string;
        publicKey: PublicKeyCredentialRequestOptionsJSON;
      };
    const first = await start();
    const credential = (await navigator.credentials.get({
      publicKey: PublicKeyCredential.parseRequestOptionsFromJSON(first.publicKey),
    })) as PublicKeyCredential;
    const body = { ceremony: first.ceremony, credential: credential.toJSON() };
    const signedIn = (await post('/auth/passkey/finish', body)).status;
    const again = (await post('/auth/passkey/finish', body)).status;
    const second = await start();
    const otherCeremony = (await post('/auth/passkey/finish', { ...body, ceremony: second.ceremony })).status;
    return { signedIn, again, otherCeremony };
  });
  expect(statuses).toEqual({ signedIn: 204, again: 401, otherCeremony: 401 });
});

test("another user can't remove someone's passkey", async ({ page, browser }) => {
  await addVirtualAuthenticator(page);
  await appSignIn(page, 'alice@example.test');
  const id = await addPasskey(page);

  // Even with the passkey's own tag, as `passkey_delete` asks for it.
  const bob = await appSignedIn(browser, 'bob@example.test');
  const removed = await api(bob, `/api/v1/me/passkeys/${id}`, { method: 'DELETE', headers: { 'If-Match': '*' } });
  expect(removed.status).toBe(404);
  expect((removed.json as { code: string }).code).toBe('not_found');
  expect(await passkeyIds(bob)).not.toContain(id);
  await bob.context().close();

  expect(await passkeyIds(page)).toContain(id);
});

test('dev mode offers no passkeys', async ({ page }) => {
  await page.goto(appUrl('preferences', salsaUrl()));
  await expect(page.getByTestId('app-user-menu')).toHaveText('dev (dev mode)');
  await expect(page.getByTestId('app-prefs-form')).toBeVisible();
  await expect(page.getByTestId('app-prefs-passkeys')).toHaveCount(0);
  await expect(page.getByTestId('app-sign-in-passkey')).toHaveCount(0);
  // The contract refuses them: passkeys belong to people who sign in.
  const listed = await api(page, '/api/v1/me/passkeys');
  expect(listed.status).toBe(403);
  expect((listed.json as { code: string }).code).toBe('forbidden');
});

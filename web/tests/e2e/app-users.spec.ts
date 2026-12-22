// Users and roles in the app, on the
// login server. frank is its admin. The test that changes a user changes its own: nina, omar or pia
// by `repeatEachIndex`, whom the server grants nothing and no other test signs in as.
// It puts them back as they were. Only the self-rule test edits frank, and its edits are refused.

import { readFileSync } from 'node:fs';

import { type Page, type Request, expect, test } from '@playwright/test';

import { appSignedIn, appUrl, auditEntries, expectTitle, idpSignIn, meOf, sessionOpen } from './app-helpers.ts';
import { env } from './desktop-helpers.ts';
import { loginUrl } from './helpers.ts';

const PEOPLE = ['nina', 'omar', 'pia'] as const;

/** Signs the page in through the identity provider again, from the sign-in view: the IdP may still
 * know the browser, and then asks nothing. */
async function oidcAgain(page: Page, email: string): Promise<void> {
  await page.getByTestId('app-sign-in-oidc').click();
  const login = page.locator('#login');
  await expect(login.or(page.getByTestId('app-sign-in-error')).or(page.getByTestId('app-user-menu')).first()).toBeVisible();
  if (await login.isVisible()) await idpSignIn(page, email);
}

/** On a user's page, from Users: searches `q`, and opens the user named `email`. */
async function openUser(page: Page, q: string, email: string): Promise<string> {
  await page.getByTestId('app-nav-users').click();
  await expect(page.getByTestId('app-admin-users')).toBeVisible();
  await page.getByTestId('app-admin-users-search').fill(q);
  const row = page.getByTestId('app-admin-users-table').locator('tr', { hasText: email });
  await expect(row).toHaveCount(1);
  await row.getByRole('link').click();
  await expect(page.getByTestId('app-admin-user-form')).toBeVisible();
  return new URL(page.url()).pathname.split('/').pop()!;
}

/** Sets the form's roles and account, and saves: "Saved", or `status` when given. */
async function saveUser(page: Page, roles: string, account: 'active' | 'off', status = 'Saved'): Promise<void> {
  await page.getByTestId('app-admin-user-roles').fill(roles);
  await page.getByTestId(`app-admin-user-account-${account}`).check();
  await page.getByTestId('app-admin-user-save').click();
  await expect(page.getByTestId('app-admin-user-status')).toHaveText(status);
}

test('an admin gives a user a role, turns them off, which ends their session and sign-in, and turns them on @app', async ({ browser }, info) => {
  test.setTimeout(120_000);
  const who = PEOPLE[info.repeatEachIndex % PEOPLE.length]!;
  const email = `${who}@example.test`;

  // The user, in a context of their own: no targets.
  const user = await appSignedIn(browser, email);
  await expect(user.getByTestId('salsa-targets-empty')).toBeVisible();

  // frank gives them lab in Users.
  const frank = await appSignedIn(browser, 'frank@example.test');
  const frankId = (await meOf(frank)).id;
  const id = await openUser(frank, who, email);
  expect(id).toMatch(/^u-[0-9a-f]{24}$/);
  await expect(frank.getByTestId('app-admin-user')).toBeVisible();
  await expect(frank.locator('main h1')).toHaveText(who);
  await expectTitle(frank, `User ${id} · Salsa`);
  await saveUser(frank, 'lab', 'active');

  // Roles lists lab with their email, and lab-ssh.
  await frank.getByTestId('app-nav-users').click();
  await frank.getByTestId('app-admin-people-roles').click();
  await expect(frank.getByTestId('app-admin-roles')).toBeVisible();
  await expect(frank.getByTestId('app-admin-role-lab-people')).toContainText(email);
  await expect(frank.getByTestId('app-admin-role-lab-targets')).toContainText('lab-ssh');

  // The user reloads home and opens lab-ssh.
  await user.reload();
  await user.getByTestId('salsa-target-lab-ssh').click();
  await sessionOpen(user);

  // frank chooses Turned off: before Save, the form says that it signs them out and ends their
  // sessions at once, and Active takes the words away again. Their session is still open.
  await openUser(frank, who, email);
  const warning = frank.getByTestId('app-admin-user-off-warning');
  await expect(warning).toBeEmpty();
  await frank.getByTestId('app-admin-user-account-off').check();
  await expect(warning).toHaveText(
    `Saving this signs ${who} out at once, and ends their open sessions, their agents’ connections and jobs, and the agent runs Salsa started for them, not only their next sign-in. They can’t sign in until you turn them back on.`,
  );
  await frank.getByTestId('app-admin-user-account-active').check();
  await expect(warning).toBeEmpty();
  await expect(user.getByTestId('app-session-error')).toBeHidden();

  // frank turns them off: Save says what it ended, their tab says so within 5 s, their next
  // navigation is sign-in, and an OIDC sign-in is refused with its words.
  await saveUser(frank, 'lab', 'off', `Saved. ${who} is signed out, and their sessions, their agents’ connections and jobs, and the agent runs Salsa started for them have ended.`);
  await expect(warning).toBeEmpty();
  await expect(frank.getByTestId('app-admin-user-state')).toContainText('Turned off');
  await expect(user.getByTestId('app-session-error')).toHaveText('An admin turned off or removed your account, which ended this session.', { timeout: 5_000 });
  await user.getByTestId('app-nav-targets').click();
  await expect(user.getByTestId('app-sign-in')).toBeVisible();
  await oidcAgain(user, email);
  await expect(user.getByTestId('app-sign-in-error')).toHaveText('An admin has turned off your account.');
  await expect(user.getByTestId('app-user-menu')).toHaveCount(0);

  // frank turns them on and takes lab away: they sign in, and have no targets.
  await saveUser(frank, '', 'active');
  await oidcAgain(user, email);
  await expect(user.getByTestId('app-user-menu')).toHaveText(email);
  await expect(user.getByTestId('salsa-targets-empty')).toBeVisible();

  // The audit log: each change by frank's id.
  const mine = auditEntries(env('SALSA_E2E_LOGIN_STATE')).filter((e) => e.actor === frankId && (e.subject === email || e.subject === id));
  expect(mine.map((e) => e.action)).toEqual(['role.granted', 'user.disabled', 'role.revoked', 'user.enabled']);
  expect(mine[0]!.detail).toEqual({ roles: ['lab'] });
  expect(mine[2]!.detail).toEqual({ roles: ['lab'] });
  await user.context().close();
  await frank.context().close();
});

test("an admin can't turn off their own account or take away their own admin role @app", async ({ browser }) => {
  const frank = await appSignedIn(browser, 'frank@example.test');
  await openUser(frank, 'frank', 'frank@example.test');
  const roles = frank.getByTestId('app-admin-user-roles');
  await expect(roles).toHaveValue('admin');

  // Choosing Turned off on their own page says, before Save, that Save will refuse it, and
  // promises no sign-out.
  const warning = frank.getByTestId('app-admin-user-off-warning');
  await frank.getByTestId('app-admin-user-account-off').check();
  await expect(warning).toHaveText('You can’t turn off your own account: Save will refuse it. Another admin can.');
  await frank.getByTestId('app-admin-user-save').click();
  await expect(frank.getByTestId('app-admin-user-refused')).toHaveText("you can't turn off your own account or take away your own admin role");
  await expect(warning).toHaveText('You can’t turn off your own account: Save will refuse it. Another admin can.');

  await frank.getByTestId('app-admin-user-account-active').check();
  await expect(warning).toBeEmpty();
  await roles.fill('');
  await frank.getByTestId('app-admin-user-save').click();
  await expect(frank.getByTestId('app-admin-user-refused')).toHaveText("you can't turn off your own account or take away your own admin role");

  // Nothing changed.
  await frank.reload();
  await expect(frank.getByTestId('app-admin-user-roles')).toHaveValue('admin');
  await expect(frank.getByTestId('app-admin-user-account-active')).toBeChecked();
  expect((await meOf(frank)).admin).toBe(true);
  await frank.context().close();
});

test("Reload on a user's stale alert loads them again, the focus at their roles @app", async ({ browser }) => {
  // frank's own page, its save answered 412 by the test: the server is never asked to change him.
  const frank = await appSignedIn(browser, 'frank@example.test');
  await openUser(frank, 'frank', 'frank@example.test');
  const roles = frank.getByTestId('app-admin-user-roles');
  await expect(roles).toHaveValue('admin');
  const put = /\/api\/v1\/admin\/users\/u-[0-9a-f]{24}$/;
  await frank.route(put, (route) =>
    route.request().method() === 'PUT'
      ? route.fulfill({
          status: 412,
          contentType: 'application/problem+json',
          body: JSON.stringify({ type: 'about:blank', title: 'Precondition Failed', status: 412, code: 'stale', detail: 'the user changed', retryable: false }),
        })
      : route.continue(),
  );
  await roles.fill('admin staff');
  await frank.getByTestId('app-admin-user-save').click();
  const stale = frank.getByTestId('app-admin-user-stale');
  await expect(stale).toContainText('This user changed since you opened it.');
  await frank.unroute(put);

  // Reload with the keyboard: the alert and its button go, the edit is dropped, and the focus is at
  // the reloaded form's roles, not the page's body.
  await frank.getByTestId('app-admin-user-reload').press('Enter');
  await expect(stale).toHaveCount(0);
  await expect(roles).toHaveValue('admin');
  await expect(roles).toBeFocused();

  // A Reload that fails: the error's Retry has the focus, not the page's body; and once the server
  // answers again, Retry loads the user and puts the focus at their roles.
  await frank.route(put, (route) =>
    route.request().method() === 'PUT'
      ? route.fulfill({
          status: 412,
          contentType: 'application/problem+json',
          body: JSON.stringify({ type: 'about:blank', title: 'Precondition Failed', status: 412, code: 'stale', detail: 'the user changed', retryable: false }),
        })
      : route.abort('connectionrefused'),
  );
  await roles.fill('admin staff');
  await frank.getByTestId('app-admin-user-save').click();
  await expect(stale).toContainText('This user changed since you opened it.');
  await frank.getByTestId('app-admin-user-reload').press('Enter');
  const retry = frank.getByTestId('app-error-retry');
  await expect(frank.getByTestId('app-error')).toBeVisible();
  await expect(retry).toBeFocused();
  await frank.unroute(put);
  await retry.press('Enter');
  await expect(roles).toHaveValue('admin');
  await expect(roles).toBeFocused();
  await frank.context().close();
});

test("Save and Remove name the targets where the person's agents' jobs couldn't be stopped @app", async ({ browser }) => {
  // alice's page, its PUT and DELETE answered by the test as the server answers when a target
  // doesn't answer the stop: she is
  // never changed. Signed in once, she is a user.
  await (await appSignedIn(browser, 'alice@example.test')).context().close();
  const frank = await appSignedIn(browser, 'frank@example.test');
  const uri = /\/api\/v1\/admin\/users\/u-[0-9a-f]{24}$/;
  let loaded: unknown = null;
  await frank.route(uri, async (route) => {
    const method = route.request().method();
    if (method === 'PUT') {
      const user = loaded as { settings: object };
      const off = { ...user, settings: { ...user.settings, disabled: true }, disabled_at: new Date().toISOString(), unreached: ['slow-ssh', 'win-1'] };
      await route.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify(off) });
    } else if (method === 'DELETE') {
      await route.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify({ unreached: ['slow-ssh'] }) });
    } else {
      // The server takes a browser's request from its own pages only (route.fetch drops the header).
      const response = await route.fetch({ headers: { ...route.request().headers(), 'sec-fetch-site': 'same-origin' } });
      loaded = await response.json();
      await route.fulfill({ response });
    }
  });
  await openUser(frank, 'alice', 'alice@example.test');
  const name = await frank.locator('main h1').innerText();
  await saveUser(
    frank,
    await frank.getByTestId('app-admin-user-roles').inputValue(),
    'off',
    `Saved. ${name} is signed out, and their sessions, their agents’ connections and jobs, and the agent runs Salsa started for them have ended. Couldn’t reach slow-ssh, win-1 to stop their agents’ jobs there: stop them on the target.`,
  );

  await frank.getByTestId('app-admin-user-remove').click();
  await frank.getByTestId('app-admin-user-remove-confirm').click();
  await expect(frank.getByTestId('app-admin-users-status')).toHaveText(
    `Removed ${name}. Couldn’t reach slow-ssh to stop their agents’ jobs there: stop them on the target.`,
  );
  await frank.unroute(uri);
  await frank.context().close();
});

test("someone who isn't an admin sees no Users, and the users and roles routes refuse them @app", async ({ browser }) => {
  const alice = await appSignedIn(browser, 'alice@example.test');
  await expect(alice.getByTestId('app-nav-targets')).toBeVisible();
  await expect(alice.getByTestId('app-nav-users')).toHaveCount(0);
  for (const path of ['admin/users', 'admin/users/u-0123456789abcdef01234567', 'admin/roles']) {
    await alice.goto(appUrl(path, loginUrl()));
    await expect(alice.getByTestId('app-forbidden')).toBeVisible();
    // The page header's actions are an admin's: no Invite a person or Grant a role beside the
    // refusal.
    await expect(alice.getByTestId('app-admin-users-invite')).toHaveCount(0);
    await expect(alice.getByTestId('app-admin-roles-grant')).toHaveCount(0);
  }
  await alice.context().close();
});

interface Operation {
  readonly id: string;
  readonly method: string;
  readonly path: RegExp;
}

/** The document's operations: method, and path template as a pattern under /api/v1. */
function operations(): Operation[] {
  const doc = JSON.parse(readFileSync(new URL('../../../api/openapi.json', import.meta.url), 'utf8')) as {
    servers: { url: string }[];
    paths: Record<string, Record<string, { operationId?: string }>>;
  };
  const base = doc.servers[0]!.url;
  const found: Operation[] = [];
  for (const [template, item] of Object.entries(doc.paths)) {
    const pattern = template.replace(/[.*+?^$()|[\]\\]/g, '\\$&').replace(/\{[^}/]+\}/g, '[^/]+');
    for (const [method, op] of Object.entries(item)) {
      if (op.operationId === undefined) continue;
      found.push({ id: op.operationId, method: method.toUpperCase(), path: new RegExp(`^${base}${pattern}$`) });
    }
  }
  return found;
}

/** The sign-in routes. */
const SIGN_IN = [
  ['GET', '/auth/methods'],
  ['GET', '/auth/oidc/start'],
  ['GET', '/auth/oidc/callback'],
  ['POST', '/auth/passkey/start'],
  ['POST', '/auth/passkey/finish'],
  ['POST', '/auth/setup/start'],
  ['POST', '/auth/setup/finish'],
  ['POST', '/auth/logout'],
] as const;

test("every request the people admin's walk makes is an operation of api/openapi.json or a sign-in route @app", async ({ browser }) => {
  test.setTimeout(60_000);
  // A user is listed once they have signed in: grace, in a context of her own, outside the walk.
  await (await appSignedIn(browser, 'grace@example.test')).context().close();
  const ops = operations();
  const salsa = new URL(loginUrl()).origin;
  const context = await browser.newContext({ ignoreHTTPSErrors: true });
  const page = await context.newPage();
  const seen: { method: string; url: URL; navigation: boolean; from: string }[] = [];
  context.on('request', (r: Request) => {
    const url = new URL(r.url());
    if (url.protocol !== 'https:' && url.protocol !== 'http:' && url.protocol !== 'wss:') return;
    let from = '';
    try {
      from = r.frame().url();
    } catch {
      from = 'worker';
    }
    seen.push({ method: r.method(), url, navigation: r.isNavigationRequest(), from });
  });
  const violations: string[] = [];
  await page.exposeBinding('__salsaViolation', (_source, text: string) => {
    violations.push(text);
  });
  await page.addInitScript(() => {
    document.addEventListener('securitypolicyviolation', (e) => {
      (window as unknown as { __salsaViolation: (t: string) => void }).__salsaViolation(`${e.violatedDirective} ${e.blockedURI}`);
    });
  });
  page.on('console', (m) => {
    if (/Content Security Policy|Trusted Type|TrustedScript|Refused to/i.test(m.text())) violations.push(`console: ${m.text()}`);
  });
  page.on('pageerror', (e) => violations.push(`pageerror: ${e.message}`));

  // The walk: sign-in; Users and a search; grace's page saved unchanged; Roles; Preferences'
  // passkeys.
  await page.goto(appUrl('', loginUrl()));
  await page.getByTestId('app-sign-in-oidc').click();
  await idpSignIn(page, 'frank@example.test');
  await expect(page.getByTestId('app-user-menu')).toHaveText('frank@example.test');
  await openUser(page, 'grace', 'grace@example.test');
  await expect(page.getByTestId('app-admin-user-roles')).toHaveValue('staff');
  await page.getByTestId('app-admin-user-save').click();
  await expect(page.getByTestId('app-admin-user-status')).toHaveText('Saved');
  await page.getByTestId('app-nav-users').click();
  await page.getByTestId('app-admin-people-roles').click();
  await expect(page.getByTestId('app-admin-roles-table')).toBeVisible();
  await page.getByTestId('app-user-menu').click();
  await page.getByTestId('app-menu-preferences').click();
  await expect(page.getByTestId('app-prefs-passkeys')).toBeVisible();
  await expect(page.getByTestId('app-passkeys-list').or(page.getByTestId('app-passkeys-empty'))).toBeVisible();
  await context.close();

  const idp = seen.find((s) => s.url.origin !== salsa && s.navigation)?.url.origin;
  expect(idp).toBeDefined();
  const called = new Set<string>();
  const stray: string[] = [];
  for (const s of seen) {
    const what = `${s.method} ${s.url.href} (from ${s.from})`;
    if (s.url.origin === salsa) {
      const path = s.url.pathname;
      const op = ops.find((o) => o.method === s.method && o.path.test(path));
      if (op !== undefined) {
        called.add(op.id);
        continue;
      }
      if (SIGN_IN.some(([m, p]) => m === s.method && p === path)) continue;
      if (s.method === 'GET' && path.startsWith('/app/')) continue;
      stray.push(what);
    } else if (s.url.origin === idp && (s.navigation || s.from.startsWith(idp))) {
      continue;
    } else {
      stray.push(what);
    }
  }
  expect(stray).toEqual([]);
  for (const op of ['admin_user_list', 'admin_user_get', 'admin_user_put', 'admin_role_list', 'passkey_list']) {
    expect([...called], op).toContain(op);
  }
  expect(violations).toEqual([]);
});

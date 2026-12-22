// The app's accessibility audit (WCAG 2.2 AA, as the gate tests it):
// axe-core's WCAG 2.0, 2.1 and 2.2 A and AA rules and its best-practice rules find
// nothing on every route of the app, in either theme, and the test fails for a view of `routes.ts`'s
// `VIEWS` it ran no axe on, so a new route can't arrive without one. Each axe run reads the route
// from the page's URL (`match`), so a view that sent the page elsewhere (sign-in, home) isn't
// counted as run.
//
// Each route is here in a state a person meets: empty or filled, a menu open, a missing thing. The
// rest of each route's states (its dialogs, its errors, its stale alerts) are in the axe spec of the
// card that made it: app-admin-a11y (targets), app-users-a11y (first run, users, roles, passkeys), app-invite-a11y (invitations and grants),
// app-workspace-a11y (the workspace and preferences), app-recordings-a11y, app-live-a11y (live and
// the audit log), app-agents-a11y and app-agents-admin-a11y (agents' access), app-mine-a11y,
// app-consent-a11y, app-inbox-a11y (the inbox and a confirmation), app-runs-a11y and
// app-runs-lease-a11y (the agent panel and the lease), app-runs-view-a11y (the runs view, with runs), and app-recent (home with its Recent
// targets, which a user here may or may not have).
//
// axe's own code uses DOM sinks the CSP forbids, so its contexts bypass the CSP; app-contract.spec.ts
// and app.serve keep the CSP itself tested.

import { type Browser, type Page, expect, test } from '@playwright/test';

import { VIEWS, match } from '../../app/src/routes.ts';
import { type Theme, appUrl, axeViolations, copiedJoinLink, idpSignIn, meOf, panel, panelOpen, sessionOpen, themed, withTheme } from './app-helpers.ts';
import { type Desktop, desktopFor, env } from './desktop-helpers.ts';
import { authorizeUrl, loginUrl, registerApp } from './helpers.ts';

let desktop: Desktop | null = null;
test.afterEach(async () => {
  await desktop?.done();
  desktop = null;
});

/** A themed page on the login server, signed in to the app as `email`. */
async function signedInThemed(browser: Browser, theme: Theme, email: string): Promise<Page> {
  const page = await themed(browser, theme);
  await page.goto(appUrl('', loginUrl()));
  await page.getByTestId('app-sign-in-oidc').click();
  await idpSignIn(page, email);
  await expect(page.getByTestId('app-user-menu')).toHaveText(email);
  return page;
}

/** The view of the route the page is at. */
function viewOf(page: Page): string {
  const url = new URL(page.url());
  return match(url.pathname, url.search).view;
}

/** The page's controls (links, buttons, fields, a details' summary, anything else focusable)
 * that have no `data-testid` (design/validation.md §7, "stable test IDs"), outside the elements'
 * shadow roots, which are the elements' own: each as its tag and its text or name. */
function withoutTestId(page: Page): Promise<string[]> {
  return page.evaluate(() => {
    const controls = 'a[href], button, input, select, textarea, summary, [tabindex]:not([tabindex="-1"])';
    return [...document.querySelectorAll<HTMLElement>(controls)]
      .filter((e) => e.dataset['testid'] === undefined && e.getClientRects().length > 0)
      .map((e) => `${e.tagName.toLowerCase()} "${(e.getAttribute('aria-label') ?? e.textContent ?? '').trim().slice(0, 40)}"`);
  });
}

test('no axe violation on any route, in either theme @app', async ({ browser }) => {
  test.setTimeout(240_000);
  const app = await registerApp('e2e-a11y-routes', 'Routes App');
  const target = (desktop = await desktopFor(env('SALSA_E2E_STATE'))).target;
  const found: string[] = [];
  const untested = new Set<string>();
  const run = new Map<Theme, Set<string>>();
  /** Runs axe on the page as the view `view`, once `ready` shows (a test id, or several as
   * `a|b`) and nothing is loading. */
  const check = async (page: Page, view: string, what: string, theme: Theme, ready: string) => {
    await expect(page.locator(ready.split('|').map((id) => `[data-testid="${id}"]`).join(', ')).first()).toBeVisible();
    // (A closed dialog's own list may wait to load until it opens.)
    await expect(page.locator('[data-testid="app-loading"]:visible')).toHaveCount(0);
    await expect(page.locator('html')).toHaveAttribute('data-theme', theme);
    expect(viewOf(page), `${what}: the page's route`).toBe(view);
    for (const v of await axeViolations(page)) found.push(`${what} (${theme}): ${v}`);
    for (const c of await withoutTestId(page)) untested.add(`${view}: ${c}`);
    run.get(theme)?.add(view);
  };
  try {
    for (const theme of ['light', 'dark'] as const) {
      run.set(theme, new Set());
      // Signed out, on the login server: sign-in, a failed one's reason, and first run's link once
      // first run is done.
      const out = await themed(browser, theme);
      await out.goto(appUrl('sign-in', loginUrl()));
      await check(out, 'sign-in', 'sign-in', theme, 'app-sign-in-oidc');
      await out.goto(appUrl('sign-in?login_error=login_denied', loginUrl()));
      await check(out, 'sign-in', 'sign-in with an error', theme, 'app-sign-in-error');
      await out.goto(appUrl('setup', loginUrl()));
      await check(out, 'first-run', "first run's link, first run done", theme, 'app-first-run-done');
      await out.goto(appUrl('invite', loginUrl()));
      await check(out, 'invite', "an invitation's link without its code", theme, 'app-invite-refused');
      await out.context().close();

      // carol has no targets: the empty list.
      const carol = await signedInThemed(browser, theme, 'carol@example.test');
      await check(carol, 'home', 'home, empty', theme, 'salsa-targets-empty');
      await carol.context().close();

      // dave, a person: an app's request on the consent page, and his agents. Other tests give
      // dave connector tokens (watch, connectors), so his list is empty only when this test runs
      // before them: either is his page.
      const dave = await signedInThemed(browser, theme, 'dave@example.test');
      await dave.goto(authorizeUrl(app, theme));
      await check(dave, 'consent', "an app's request", theme, 'app-consent-loopback');
      await dave.goto(appUrl('me/agents', loginUrl()));
      await check(dave, 'mine', 'your agents', theme, 'app-mine-tokens-empty|app-mine-tokens-table');
      await dave.context().close();

      // frank, the login server's admin: Users, his own page, and Roles.
      const frank = await signedInThemed(browser, theme, 'frank@example.test');
      await frank.goto(appUrl('admin/users', loginUrl()));
      await check(frank, 'admin-users', 'Users', theme, 'app-admin-users-table');
      await frank.goto(appUrl(`admin/users/${(await meOf(frank)).id}`, loginUrl()));
      await check(frank, 'admin-user', 'a user', theme, 'app-admin-user-form');
      await frank.goto(appUrl('admin/roles', loginUrl()));
      await check(frank, 'admin-roles', 'Roles', theme, 'app-admin-roles-table');
      await frank.context().close();

      // On the --dev server, whose browser is an admin.
      const page = await themed(browser, theme);
      const at = async (path: string, view: string, what: string, ready: string) => {
        await page.goto(appUrl(path));
        await check(page, view, what, theme, ready);
      };
      await at('', 'home', 'home', 'salsa-targets-list');
      await at('?q=nothing-like-it', 'home', 'home, none-match', 'salsa-targets-none-match');
      await page.getByTestId('app-user-menu').click();
      await check(page, 'home', "the user's menu, open", theme, 'app-user-menu-list');
      await at('nothing/here', 'not-found', 'not found', 'app-not-found');
      await at('gallery', 'gallery', 'the gallery', 'app-gallery');
      await page.getByTestId('gallery-menu-button').click();
      await check(page, 'gallery', "the gallery's menu, open", theme, 'gallery-menu-list');
      await at('preferences', 'preferences', 'Preferences', 'app-prefs-form');
      await at('inbox', 'inbox', 'the inbox', 'app-inbox-confirms');
      await at('runs', 'runs', 'the runs', 'app-runs-needs|app-runs-empty');
      await at('skills', 'skills', 'Skills', 'app-skills-list|app-skills-empty');
      await at('confirmations/ap-000000000000000000000000', 'confirm', 'a confirmation that is not there', 'app-confirm-gone');
      await at('admin/targets', 'admin-targets', 'Connections', 'app-admin-table');
      await at('admin/targets/new', 'admin-new', 'a new target', 'app-admin-save');
      await at('admin/targets/dev-ssh', 'admin-target', "a config target's edit", 'app-admin-read-only');
      await at('admin/enrolment-keys', 'admin-keys', 'Enrolment keys', 'app-keys-table|app-keys-empty');
      await at('admin/agents', 'admin-agents', 'Service principals', 'app-agents-count');
      await at('admin/agents/new', 'admin-agent-new', 'a new principal', 'app-agents-new-save');
      await at('admin/policy', 'admin-policy', 'the policy', 'app-policy-text');
      await at('admin/clients', 'admin-clients', 'hosted clients', 'app-clients-count');
      await at('admin/providers', 'admin-providers', 'LLM providers', 'app-providers-table|app-providers-empty');
      await at('admin/connector-tokens', 'admin-tokens', 'connector tokens', 'app-tokens-count');
      await at('admin/settings', 'admin-settings', "agents' settings", 'app-settings-budgets');
      await at('admin/nodes', 'admin-nodes', 'Nodes', 'app-nodes-table');
      await at('admin/operations', 'admin-operations', 'Operations', 'app-ops-cert');
      await at('recordings', 'recordings', 'Recordings', 'salsa-recordings-count');
      await at('recordings/s-000000000000000000000000', 'recording', 'a missing recording', 'app-recording-missing');
      await at('audit', 'audit', 'the audit log', 'app-audit-table');

      // A desktop's session: its screen is an application with a name (design/validation.md §7).
      const desk = await page.context().newPage();
      await withTheme(desk, theme);
      await desk.goto(appUrl(`targets/${target}`));
      await sessionOpen(desk);
      await expect(desk.getByRole('application', { name: 'Remote desktop' })).toBeVisible();
      await check(desk, 'session', "a desktop's session", theme, 'app-session-desktop');

      // A terminal's session, its join link in a viewer's page, and the two among the live ones.
      await page.goto(appUrl('targets/dev-ssh'));
      await sessionOpen(page);
      await check(page, 'session', "a terminal's session", theme, 'app-session-terminal');
      const link = await copiedJoinLink(page);
      const id = /\/app\/sessions\/([^?]+)/.exec(link)?.[1] ?? '';
      const viewer = await page.context().newPage();
      await withTheme(viewer, theme);
      await viewer.goto(link);
      await panelOpen(panel(viewer, `join.${id}`));
      await check(viewer, 'join', 'a joined session', theme, 'app-session-terminal');
      await viewer.close();
      const live = await page.context().newPage();
      await withTheme(live, theme);
      await live.goto(appUrl('live'));
      await check(live, 'live', 'live sessions', theme, 'app-live-grid');
      await desk.close();
      await page.context().close();
    }
  } finally {
    app.server.close();
  }
  expect(found).toEqual([]);
  expect([...untested], 'controls with no test id').toEqual([]);
  // Every view had an axe run in each theme.
  for (const [theme, views] of run) expect(VIEWS.filter((v) => !views.has(v)), `views with no axe run (${theme})`).toEqual([]);
  expect([...run.keys()]).toEqual(['light', 'dark']);
});

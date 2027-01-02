// The walk: the product rules, black-box. From a signed-out
// deep link to signing out, on the login server, every request the app's page makes is one of:
// an operation of api/openapi.json (its method, and its path template under /api/v1, read from
// the document itself); `GET /auth/methods`, `GET /auth/oidc/start`, `GET /auth/oidc/callback` (the IdP's redirect) or
// `POST /auth/logout`; a `GET` of /app/…; or the SWP connection (/swp). The IdP's own pages, on its
// origin, are the only other origin. And no Content-Security-Policy or Trusted Types violation
// happens, the CSP being the server's, unchanged.

import { readFileSync } from 'node:fs';

import { type Request, expect, test } from '@playwright/test';

import { appUrl, idpSignIn, sessionOpen } from './app-helpers.ts';
import { loginUrl } from './helpers.ts';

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
  expect(base).toBe('/api/v1');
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

const SIGN_IN = [
  // The sign-in view reads which sign-ins the server has.
  ['GET', '/auth/methods'],
  ['GET', '/auth/oidc/start'],
  ['GET', '/auth/oidc/callback'],
  ['POST', '/auth/logout'],
] as const;

test('every request the app makes is an operation of api/openapi.json or a sign-in route, and the CSP holds @app', async ({ browser }) => {
  test.setTimeout(60_000);
  const ops = operations();
  const salsa = new URL(loginUrl()).origin;
  const context = await browser.newContext({ ignoreHTTPSErrors: true });
  const page = await context.newPage();

  // Every request of the page (its workers' included), as METHOD URL, with whose document made it.
  const seen: { method: string; url: URL; navigation: boolean; from: string }[] = [];
  const record = (r: Request) => {
    const url = new URL(r.url());
    if (url.protocol !== 'https:' && url.protocol !== 'http:' && url.protocol !== 'wss:') return;
    let from = '';
    try {
      from = r.frame().url();
    } catch {
      from = 'worker';
    }
    seen.push({ method: r.method(), url, navigation: r.isNavigationRequest(), from });
  };
  context.on('request', record);
  const sockets: string[] = [];
  page.on('websocket', (ws) => sockets.push(ws.url()));
  // CSP and Trusted Types violations: the document's event, and the console's reports.
  const violations: string[] = [];
  await page.exposeBinding('__salsaViolation', (_source, text: string) => {
    violations.push(text);
  });
  await page.addInitScript(() => {
    document.addEventListener('securitypolicyviolation', (e) => {
      (window as unknown as { __salsaViolation: (t: string) => void }).__salsaViolation(
        `${e.violatedDirective} ${e.blockedURI} ${e.sourceFile}:${e.lineNumber}`,
      );
    });
  });
  page.on('console', (m) => {
    const text = m.text();
    if (/Content Security Policy|Trusted Type|TrustedScript|Refused to/i.test(text)) violations.push(`console: ${text}`);
  });
  page.on('pageerror', (e) => violations.push(`pageerror: ${e.message}`));

  // The walk: a deep link, signed out; sign-in through the IdP and back; the terminal; home and a
  // search; the gallery, not found; the theme; sign-out.
  await page.goto(appUrl('targets/dev-ssh', loginUrl()));
  await expect(page.getByTestId('app-sign-in')).toBeVisible();
  await page.getByTestId('app-sign-in-oidc').click();
  await idpSignIn(page, 'alice@example.test');
  await expect(page).toHaveURL(appUrl('targets/dev-ssh', loginUrl()));
  await sessionOpen(page);
  await page.keyboard.type('echo contract');
  await page.keyboard.press('Enter');
  await page.getByTestId('app-session-menu').click();
  await page.getByTestId('app-session-close').click();
  await expect(page.getByTestId('salsa-targets-list')).toBeVisible();
  await page.getByTestId('salsa-targets-search').fill('dev');
  await expect(page.getByTestId('salsa-targets-count')).toHaveText('1 target shown');
  await page.getByTestId('salsa-target-dev-ssh').click();
  await sessionOpen(page);
  await page.goBack();
  await expect(page.getByTestId('app-home')).toBeVisible();
  await page.goto(appUrl('gallery', loginUrl()));
  await expect(page.getByTestId('app-gallery')).toBeVisible();
  await page.goto(appUrl('nothing/here', loginUrl()));
  await page.getByTestId('app-not-found-home').click();
  await expect(page.getByTestId('salsa-targets-list')).toBeVisible();
  await page.getByTestId('app-user-menu').click();
  await page.getByTestId('app-menu-theme-dark').click();
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'dark');
  await page.getByTestId('app-user-menu').click();
  await page.getByTestId('app-menu-sign-out').click();
  await expect(page.getByTestId('app-sign-in')).toBeVisible();
  await page.goto(appUrl('', loginUrl()));
  await expect(page.getByTestId('app-sign-in')).toBeVisible();
  await context.close();

  // Salsa's origin: an operation, a sign-in route, the app's files, or /swp. The IdP's: its own
  // pages, reached by navigation. Nothing else.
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
      if (path === '/swp') continue;
      stray.push(what);
    } else if (s.url.origin === idp && (s.navigation || s.from.startsWith(idp))) {
      continue;
    } else {
      stray.push(what);
    }
  }
  expect(stray).toEqual([]);
  for (const ws of sockets) expect(new URL(ws).pathname).toBe('/swp');
  // The walk reached each of the app's operations (the shell reads the preferences once
  // after `me`; Agents in the app: a target's tab reads the providers for its agent panel, which
  // finds its run in what waits; the shell reads the person's pending confirmations, for the
  // banner's Inbox, and their agents' sessions, for its requests, both
  // with the runs in one read that waits for a change;
  // Home reads the targets the person opened last; home's task box
  // reads the person's targets, providers and skills, as the runs view's form does;
  // home reads the folders at the top; an open session reads the ways it moves files, for its
  // Files button).
  expect([...called].sort()).toEqual(['launch_create', 'me', 'preferences_get', 'provider_list', 'recent_target_list', 'session_files', 'skill_list', 'target_get', 'target_group_list', 'target_list', 'waiting_get']);
  expect(violations).toEqual([]);
});

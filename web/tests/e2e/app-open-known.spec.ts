// A target opened from home's list: the list said its
// kind, so its tab makes its element and launches its session at once, with `target_get` beside
// the launch rather than before it (one request fewer before the session's connection). That
// answer is the target as it is now: one changed since home listed it opens as it is now, the
// other element, and one removed is not found.

import { type Page, type Request, expect, test } from '@playwright/test';

import { appUrl, sessionOpen } from './app-helpers.ts';
import { type Desktop, type SshTarget, addTarget, desktopFor, env, removeTarget, salsaCli, sshTargetFor, sshTargetName, sshd } from './desktop-helpers.ts';

let desktop: Desktop | undefined;
let made: string[] = [];
let ssh: SshTarget | undefined;
test.afterEach(async () => {
  const state = env('SALSA_E2E_STATE');
  for (const name of made) removeTarget(state, name);
  made = [];
  ssh?.done();
  ssh = undefined;
  await desktop?.done();
  desktop = undefined;
});

/** The API operation a request is: its method and path under `/api/v1`, or null. */
function operation(r: Request): string | null {
  const p = new URL(r.url()).pathname;
  return p.startsWith('/api/v1/') ? `${r.method()} ${p.slice('/api/v1'.length)}` : null;
}

/** Home searched for `name`, its tile shown: the list has said its kind. */
async function listed(page: Page, name: string, kind: 'SSH' | 'VNC'): Promise<void> {
  await page.goto(appUrl(`?q=${encodeURIComponent(name)}`));
  await expect(page.getByTestId(`salsa-target-${name}`)).toBeVisible();
  await expect(page.getByTestId(`salsa-target-${name}`)).toContainText(kind);
}

/** Opens `name` from home's list (`kind` there) and holds its `target_get` until the session's
 * launch has been asked: a tab that waited for that answer launches only once it is let go, 10 s
 * later. Then the launch, whose answer has its ticket, and `target_get` beside it, once. */
async function opensBesideTargetGet(page: Page, name: string, kind: 'SSH' | 'VNC'): Promise<void> {
  await listed(page, name, kind);
  const asked: string[] = [];
  page.on('request', (r) => {
    const op = operation(r);
    if (op !== null) asked.push(op);
  });
  let launched!: () => void;
  const launch = new Promise<void>((resolve) => (launched = resolve));
  page.on('request', (r) => {
    if (operation(r) === 'POST /launches') launched();
  });
  // Whether the launch was asked while `target_get` was held (false: held 10 s, then let go).
  let launchedWhileHeld: boolean | null = null;
  await page.route(`**/api/v1/targets/${name}`, async (route) => {
    launchedWhileHeld = await Promise.race([launch.then(() => true), new Promise<boolean>((resolve) => setTimeout(() => resolve(false), 10_000))]);
    await route.continue();
  });
  await page.getByTestId(`salsa-target-${name}`).click();
  if (kind === 'SSH') await expect(page.getByTestId('app-session-terminal')).toBeVisible();
  else await expect(page.getByTestId('app-session-desktop')).toHaveAttribute('protocol', 'vnc');
  await sessionOpen(page);
  expect(launchedWhileHeld).toBe(true);
  const ops = asked.filter((op) => op === 'POST /launches' || op === 'POST /tickets' || op === `GET /targets/${name}`);
  expect(ops.filter((op) => op === `GET /targets/${name}`)).toHaveLength(1);
  // The launch is redeemed in its own request: no redeem follows it.
  expect(ops.filter((op) => op === 'POST /launches')).toHaveLength(1);
  expect(ops).not.toContain('POST /tickets');
}

test("a target home lists launches its session without waiting for target_get, which reads its files beside it @app", async ({ page }) => {
  ssh = sshTargetFor(env('SALSA_E2E_STATE'), [], 'known');
  await opensBesideTargetGet(page, ssh.target, 'SSH');
  // Its files, as `target_get` said them (an ssh target's default, both ways).
  await page.getByTestId('app-session-menu').click();
  await expect(page.getByTestId('app-session-menu-upload')).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.getByTestId('app-session-error')).toBeHidden();
});

test('a VNC target home lists launches its desktop without waiting for target_get @app', async ({ page }) => {
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  await opensBesideTargetGet(page, desktop.target, 'VNC');
  await expect(page.getByTestId('app-session-terminal')).toHaveCount(0);
  await expect(page.getByTestId('app-session-error')).toBeHidden();
});

test('a target changed under an open home page opens as it is now, either way, and one removed is not found @app', async ({ page }) => {
  test.setTimeout(90_000);
  const state = env('SALSA_E2E_STATE');
  desktop = await desktopFor(state);
  const s = sshd();

  // Listed as VNC, an SSH terminal now: the terminal opens, never a desktop.
  const toSsh = sshTargetName('known');
  made.push(toSsh);
  addTarget(state, toSsh, desktop.vnc.port);
  await listed(page, toSsh, 'VNC');
  removeTarget(state, toSsh);
  const added = salsaCli(['target', 'add', toSsh, '--kind', 'ssh', '--host', '127.0.0.1', '--port', String(s.port), '--user', s.user, '--host-key', s.host_key_sha256], state);
  expect(added.status, added.stderr).toBe(0);
  await page.getByTestId(`salsa-target-${toSsh}`).click();
  await expect(page.getByTestId('app-session-terminal')).toBeVisible();
  await sessionOpen(page);
  await expect(page.getByTestId('app-session-desktop')).toHaveCount(0);
  await expect(page.getByTestId('app-session-error')).toBeHidden();
  await page.getByTestId('app-session-menu').click();
  await page.getByTestId('app-session-close').click();
  await expect(page.getByTestId('app-home')).toBeVisible();

  // Listed as SSH, a VNC desktop now: the desktop opens.
  ssh = sshTargetFor(state, [], 'known');
  const toVnc = ssh.target;
  await listed(page, toVnc, 'SSH');
  removeTarget(state, toVnc);
  addTarget(state, toVnc, desktop.vnc.port);
  await page.getByTestId(`salsa-target-${toVnc}`).click();
  await expect(page.getByTestId('app-session-desktop')).toHaveAttribute('protocol', 'vnc');
  await sessionOpen(page);
  await expect(page.getByTestId('app-session-terminal')).toHaveCount(0);
  await expect(page.getByTestId('app-session-error')).toBeHidden();
  await page.getByTestId('app-session-menu').click();
  await page.getByTestId('app-session-close').click();
  await expect(page.getByTestId('app-home')).toBeVisible();

  // Listed, then removed: not found, as a typed address of no target is.
  await listed(page, toVnc, 'VNC');
  removeTarget(state, toVnc);
  await page.getByTestId(`salsa-target-${toVnc}`).click();
  await expect(page.getByTestId('app-not-found')).toContainText(`No target ${toVnc}, or you may not use it.`);
});

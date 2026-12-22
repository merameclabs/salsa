// A sign-out and an expired sign-in, on the login server: a sign-out in another tab of the
// same browser, and the browser's sign-in running out, detach the terminal and the desktop open in
// a tab (the server closes their connections, 4004); each says why, and goes on where it was once
// the browser is signed in again. alice's session in another browser, on a sign-in of its own,
// goes on throughout. The expiry is the sign-in's `expires_at` set to now in the server's store
// (its least `[login] session_ttl_s` is 5 minutes): what the server reads is the same.
// checks/app/signout.sh holds the same over SWP.

import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import path from 'node:path';

import { type Locator, type Page, expect, test } from '@playwright/test';

import { appSignIn, appSignOut, appSignedIn, appUrl, idpSignIn, openFromHome, panel, panelOpen, panelStatus, screenText, sessionOpen, typeLine } from './app-helpers.ts';
import { desktopFor, env, sshTargetFor } from './desktop-helpers.ts';
import { loginUrl } from './helpers.ts';

const PAUSED = 'You are signed out, so this session is paused. Sign in again, and it goes on where it was. Sign in in a new tab';

/** Ends the sign-in `page`'s browser holds, as its expiry does: its `expires_at` is now. */
async function expire(page: Page, state: string): Promise<void> {
  const cookie = (await page.context().cookies()).find((c) => c.name === '__Host-salsa_session');
  expect(cookie).toBeDefined();
  const hash = createHash('sha256').update(cookie!.value).digest('hex');
  execFileSync('python3', [
    '-I',
    '-c',
    `import sqlite3, sys, time
db = sqlite3.connect(sys.argv[1], timeout=10)
n = db.execute("UPDATE login_sessions SET expires_at = ? WHERE token_sha256 = ?", (int(time.time()) - 1, bytes.fromhex(sys.argv[2]))).rowcount
db.commit()
sys.exit(0 if n == 1 else 1)`,
    path.join(state, 'salsa.db'),
    hash,
  ]);
}

/** Both panels say they are paused, their sessions waiting for the sign-in. */
async function paused(panels: readonly Locator[]): Promise<void> {
  for (const p of panels) {
    await expect(p.getByTestId('app-session-signed-out')).toHaveText(PAUSED, { timeout: 5_000 });
    expect((await panelStatus(p)).status).toBe('reconnecting');
  }
}

/** Both panels' sessions are open again: the same sessions, saying nothing of a sign-in. */
async function resumed(panels: readonly Locator[], ids: readonly (string | null)[]): Promise<void> {
  for (const [i, p] of panels.entries()) {
    await expect.poll(async () => panelStatus(p), { timeout: 10_000 }).toMatchObject({ status: 'open', session: ids[i] });
    await expect(p.getByTestId('app-session-signed-out')).toHaveCount(0);
  }
}

test('a sign-out in another tab and the sign-in’s expiry pause a terminal and a desktop, which go on once signed in again; another browser’s goes on @app', async ({ browser }) => {
  test.setTimeout(180_000);
  const state = env('SALSA_E2E_LOGIN_STATE');
  const ssh = sshTargetFor(state, ['--role', 'ops'], 'out');
  const desk = await desktopFor(state, [], ['--role', 'ops']);
  try {
    // alice's terminal and desktop, in one tab.
    const page = await appSignedIn(browser, 'alice@example.test');
    await openFromHome(page, ssh.target);
    const term = panel(page, ssh.target);
    await panelOpen(term, 30_000);
    await expect.poll(() => screenText(page, `app-panel-${ssh.target}`)).toContain('$');
    await typeLine(page, "printf 'BEFORE-%s\\n' SIGNOUT");
    await expect.poll(() => screenText(page, `app-panel-${ssh.target}`)).toContain('BEFORE-SIGNOUT');
    await openFromHome(page, desk.target);
    const desktop = panel(page, desk.target);
    await panelOpen(desktop, 30_000);
    const panels = [term, desktop] as const;
    const ids = [(await panelStatus(term)).session, (await panelStatus(desktop)).session];
    expect(ids[0]).toMatch(/^s-/);
    expect(ids[1]).toMatch(/^s-/);

    // More of the app's tabs in the same browser: each finds itself signed out and signed in again
    // too, and says so to the others, while the sessions' tab waits for its sign-in (a tab's
    // message that reached it once it was signed in again redrew its sessions as new ones).
    for (const where of ['runs', 'recordings', 'inbox']) {
      const more = await page.context().newPage();
      await more.goto(appUrl(where, loginUrl()));
      await expect(more.getByTestId('app-user-menu')).toHaveText('alice@example.test');
    }
    await page.bringToFront();

    // alice in another browser, on a sign-in of its own, with a terminal there too.
    const other = await appSignedIn(browser, 'alice@example.test');
    await openFromHome(other, ssh.target);
    await sessionOpen(other, 30_000);
    const goesOn = async (marker: string) => {
      expect((await panelStatus(panel(other, ssh.target))).status).toBe('open');
      await typeLine(other, `printf 'OTHER-%s\\n' ${marker}`);
      await expect.poll(() => screenText(other)).toContain(`OTHER-${marker}`);
    };

    // A second tab of the first browser signs out: both sessions pause, and say why.
    const tab = await page.context().newPage();
    await tab.goto(appUrl('', loginUrl()));
    await expect(tab.getByTestId('app-user-menu')).toHaveText('alice@example.test');
    await appSignOut(tab);
    await paused(panels);
    await goesOn('SIGNEDOUT');

    // Signed in again, in that tab: both go on where they were.
    await appSignIn(tab, 'alice@example.test');
    await resumed(panels, ids);
    await page.getByTestId(`app-tab-${ssh.target}`).click();
    await expect.poll(() => screenText(page, `app-panel-${ssh.target}`)).toContain('BEFORE-SIGNOUT');
    await typeLine(page, "printf 'AFTER-%s\\n' SIGNIN");
    await expect.poll(() => screenText(page, `app-panel-${ssh.target}`)).toContain('AFTER-SIGNIN');

    // The browser's sign-in runs out: both pause again. Signed in again through the note's own
    // link, in a new tab, while the second tab sits at sign-in: both go on.
    await expire(page, state);
    await paused(panels);
    await goesOn('EXPIRED');
    await tab.goto(appUrl('sign-in', loginUrl()));
    await expect(tab.getByTestId('app-sign-in')).toBeVisible();
    const [signIn] = await Promise.all([page.context().waitForEvent('page'), term.getByTestId('app-session-sign-in').click()]);
    await expect(signIn.getByTestId('app-sign-in')).toBeVisible();
    await signIn.getByTestId('app-sign-in-oidc').click();
    await idpSignIn(signIn, 'alice@example.test');
    await expect(signIn.getByTestId('app-user-menu')).toHaveText('alice@example.test');
    await resumed(panels, ids);
    await expect(tab.getByTestId('app-user-menu')).toHaveText('alice@example.test');
    await goesOn('LAST');

    // Someone else signs in in this browser: alice's paused sessions close, rather than stay drawn
    // (and resume as nobody's) in bob's page.
    await appSignOut(tab);
    await paused(panels);
    await appSignIn(tab, 'bob@example.test');
    await expect(page.getByTestId('app-user-menu')).toHaveText('bob@example.test');
    await expect(page.getByTestId(`app-tab-${ssh.target}`)).toHaveCount(0);
    await expect(term).toHaveCount(0);
    await expect(desktop).toHaveCount(0);
    await page.context().close();
    await other.context().close();
  } finally {
    ssh.done();
    await desk.done();
  }
});

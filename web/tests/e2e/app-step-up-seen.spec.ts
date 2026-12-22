// Step-up for recordings and live monitoring: an admin sees someone else's screen after a passkey
// they used in the last 10 minutes. A login server of the test's own, with step-up on, where alice
// (ops) works in a terminal and frank (admin) signs in through the test IdP, whose sign-in never
// counts, and adds a passkey, which isn't using it. Watch from Live asks him to confirm it's him:
// Cancel says what the watch needs, Reopen and Use your passkey join it, and a reload joins it
// again unasked. On a new sign-in, alice's recording asks: Escape leaves its details and, where its
// player would be, what playing needs, with Confirm it's you, which plays it. On another, Live's
// thumbnail waits for the passkey, and Confirm it's you shows alice's screen. Once alice shares
// her session, frank, who may use its target, joins it by its link on a new sign-in, unasked, and
// its recording still asks. Alice's own recording plays for her unasked.

import { appendFileSync, mkdirSync, readFileSync, rmSync } from 'node:fs';
import path from 'node:path';

import { type Page, expect, test } from '@playwright/test';

import { appSignOut, axeViolations, elementStatus, headingFocused, idpSignIn, joinUrl, screenText, sessionOpen, terminalReady, typeLine } from './app-helpers.ts';
import { pageApi } from './app-inbox-helpers.ts';
import { ownLogin } from './app-own-login.ts';
import { sshTargetFor, sshd } from './desktop-helpers.ts';
import { addVirtualAuthenticator } from './helpers.ts';

/** Signs `page` in on the server at `url` as `email` through the IdP, at the app's `route`. */
async function signIn(page: Page, url: string, route: string, email: string): Promise<void> {
  await page.goto(`${url}/app/${route}`);
  await page.getByTestId('app-sign-in-oidc').click();
  await idpSignIn(page, email);
  await expect(page.getByTestId('app-user-menu')).toHaveText(email);
}

/** The status and the problem's code of a GET of `route` under the API, as the page's person. */
function apiGet(page: Page, route: string): Promise<{ status: number; code: string | null }> {
  return page.evaluate(async (route) => {
    const response = await fetch(`/api/v1/${route}`);
    // A refusal's code; an answer's body is left unread.
    if (!response.ok) return { status: response.status, code: ((await response.json()) as { code: string }).code };
    await response.body?.cancel();
    return { status: response.status, code: null };
  }, route);
}

test('an admin confirms with their passkey before they watch a session, play a recording or see Live’s screens that aren’t theirs @app', async ({ browser }) => {
  test.setTimeout(180_000);
  const base = test.info().outputPath('step-up-seen');
  rmSync(base, { recursive: true, force: true });
  mkdirSync(base, { recursive: true });
  // No [admin] table: roles ["admin"], and step-up on, the defaults.
  const server = await ownLogin(base, {
    grants: [
      ['frank@example.test', 'admin'],
      ['frank@example.test', 'ops'],
      ['alice@example.test', 'ops'],
    ],
    loopback: true,
  });
  try {
    const { url } = server;
    // A terminal target of the test's own on the run's sshd, which trusts this server's user CA.
    appendFileSync(sshd().user_ca_keys, readFileSync(path.join(server.state, 'keys', 'ssh-user-ca.pub'), 'utf8'));
    const ssh = sshTargetFor(server.state, ['--role', 'ops'], 'seen');

    // alice works in her terminal.
    const hers = await browser.newContext({ ignoreHTTPSErrors: true });
    const alice = await hers.newPage();
    await signIn(alice, url, `targets/${ssh.target}`, 'alice@example.test');
    await sessionOpen(alice);
    await terminalReady(alice);
    await typeLine(alice, 'echo ALICE-WAS-HERE');
    await expect.poll(() => screenText(alice)).toContain('ALICE-WAS-HERE\n');
    const session = (await elementStatus(alice)).session ?? '';
    expect(session).not.toBe('');

    // frank signs in through the IdP and adds a passkey: neither is using one.
    // bypassCSP: axe is added to his pages.
    const context = await browser.newContext({ ignoreHTTPSErrors: true, bypassCSP: true });
    const page = await context.newPage();
    await addVirtualAuthenticator(page);
    await signIn(page, url, 'preferences', 'frank@example.test');
    await page.getByTestId('app-passkey-add').click();
    await expect(page.getByTestId('app-passkeys-status')).toHaveText('Passkey added');

    // Live lists alice's session; its thumbnail waits for his passkey, and the page says so.
    const dialog = page.getByTestId('app-step-up');
    const message = page.getByTestId('app-step-up-message');
    const thumb = page.getByTestId('app-live-thumb');
    await page.goto(`${url}/app/live`);
    await expect(thumb).toHaveAttribute('data-state', 'locked');
    await expect(thumb).toHaveText('Needs your passkey');
    await expect(page.getByTestId('app-live-step-up')).toContainText('Seeing other people’s screens needs your passkey.');
    await expect(dialog).toBeHidden();

    // Watch asks. Cancel: the watch failed, and says what it needs.
    await page.getByTestId('app-live-watch').click();
    await expect(dialog).toBeVisible();
    await expect(message).toHaveText('Watching someone else’s session needs your passkey. Use it, and the session opens.');
    await expect(page.getByTestId('app-step-up-use')).toBeFocused();
    await page.getByTestId('app-step-up-cancel').click();
    await expect(dialog).toBeHidden();
    await expect(page.getByTestId('app-session-error')).toHaveText('Watching someone else’s session needs your passkey. Reopen to confirm it’s you.');
    // Reopen asks again, and Use your passkey joins it: he sees what alice typed.
    await page.getByTestId('app-session-reconnect').click();
    await expect(dialog).toBeVisible();
    await page.getByTestId('app-step-up-use').click();
    await expect(dialog).toBeHidden();
    await sessionOpen(page);
    await expect.poll(() => screenText(page)).toContain('ALICE-WAS-HERE\n');
    // A reload joins it again, unasked: the watch he opened stays open to his sign-in.
    await page.reload();
    await sessionOpen(page);
    await expect(dialog).toBeHidden();

    // A new sign-in holds no recent passkey. alice's recording: its details and its verification
    // show, and playing it asks. Escape: where the player would be, what playing needs.
    await page.goto(`${url}/app/recordings`);
    await appSignOut(page);
    await signIn(page, url, `recordings/${session}`, 'frank@example.test');
    await expect(dialog).toBeVisible();
    await expect(message).toHaveText('Playing someone else’s recording needs your passkey. Use it, and the recording plays.');
    await page.keyboard.press('Escape');
    await expect(dialog).toBeHidden();
    await expect(page.getByTestId('app-recording-details')).toBeVisible();
    await expect(page.getByTestId('app-recording-verification')).toHaveAttribute('data-ok', 'true');
    await expect(page.getByTestId('app-recording-step-up')).toContainText('Playing someone else’s recording needs your passkey.');
    await expect(page.getByTestId('app-recording-confirm')).toBeFocused();
    await expect(page.getByTestId('app-player')).toHaveCount(0);
    expect(await axeViolations(page)).toEqual([]);
    // The server refuses its content, not what tells of it.
    expect(await apiGet(page, `recordings/${session}/cast`)).toEqual({ status: 403, code: 'step_up_required' });
    expect(await apiGet(page, `recordings/${session}/lines?first=0&count=1`)).toEqual({ status: 403, code: 'step_up_required' });
    expect((await apiGet(page, `recordings/${session}`)).status).toBe(200);
    expect((await apiGet(page, 'recordings')).status).toBe(200);
    // Confirm it's you, and Use your passkey: it plays.
    await page.getByTestId('app-recording-confirm').click();
    await expect(dialog).toBeVisible();
    await page.getByTestId('app-step-up-use').click();
    await expect(dialog).toBeHidden();
    await expect(page.getByTestId('app-player-state')).toHaveText('Ready');
    await expect(page.getByTestId('app-recording-step-up')).toHaveCount(0);
    await headingFocused(page);
    expect((await apiGet(page, `recordings/${session}/cast`)).status).toBe(200);

    // On another sign-in, Live's thumbnail waits; Confirm it's you shows alice's screen.
    await appSignOut(page);
    await signIn(page, url, 'live', 'frank@example.test');
    await expect(thumb).toHaveAttribute('data-state', 'locked');
    expect(await apiGet(page, `live-sessions/${session}/thumbnail`)).toEqual({ status: 403, code: 'step_up_required' });
    expect(await axeViolations(page)).toEqual([]);
    await page.getByTestId('app-live-confirm').click();
    await expect(dialog).toBeVisible();
    await expect(message).toHaveText('Seeing other people’s screens needs your passkey. Use it, and their screens show.');
    await page.getByTestId('app-step-up-use').click();
    await expect(dialog).toBeHidden();
    await expect(thumb).toHaveAttribute('data-state', 'text');
    await expect(page.getByTestId('app-live-thumb-text')).toContainText('ALICE-WAS-HERE');
    await expect(page.getByTestId('app-live-step-up')).toHaveCount(0);
    // With the passkey used just now, a watch asks nothing more.
    await page.getByTestId('app-live-watch').click();
    await sessionOpen(page);
    await expect(dialog).toBeHidden();

    // alice shares her session with whoever may use its target, as frank may. On a new sign-in,
    // which holds no recent passkey, its link joins him unasked, as it does anyone it is shared
    // with, and the lines a watch skips are his to read; playing its recording still asks.
    expect((await pageApi(alice, 'POST', `/live-sessions/${session}/share`)).status).toBe(204);
    await page.goto(`${url}/app/recordings`);
    await appSignOut(page);
    await signIn(page, url, 'preferences', 'frank@example.test');
    await page.goto(joinUrl(session, '', url));
    await sessionOpen(page);
    await expect(dialog).toBeHidden();
    await expect.poll(() => screenText(page)).toContain('ALICE-WAS-HERE\n');
    expect((await apiGet(page, `recordings/${session}/lines?first=0&count=1`)).status).toBe(200);
    expect(await apiGet(page, `recordings/${session}/cast`)).toEqual({ status: 403, code: 'step_up_required' });

    // alice's own recording plays for her, unasked.
    await alice.goto(`${url}/app/recordings/${session}`);
    await expect(alice.getByTestId('app-player-state')).toHaveText('Ready');
    await expect(alice.getByTestId('app-step-up')).toBeHidden();

    await context.close();
    await hers.close();
  } finally {
    await server.stop();
    rmSync(base, { recursive: true, force: true });
  }
});

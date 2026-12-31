// Sharing a session with another person, on the login server (alice ops, dave ops and lab, bob
// lab, frank admin; dev-ssh is ops'). alice shares her terminal from its Session menu (Share to
// watch), which copies its join link: dave, who may use dev-ssh, opens it and watches as a viewer,
// named in her bar, and sees what she types; his keys don't reach her shell. bob, who may not use
// dev-ssh, is refused as for no session, as dave was before she shared it. The share and the
// watch are in the audit log, as hers and his (session.shared, session.watched).

import { randomBytes } from 'node:crypto';

import { expect, test } from '@playwright/test';

import { appSignedIn, appUrl, elementStatus, joinUrl, meOf, panel, panelOpen, screenText, sessionOpen, typeLine } from './app-helpers.ts';
import { pageApi } from './app-inbox-helpers.ts';
import { grantClipboard } from './desktop-helpers.ts';
import { loginUrl } from './helpers.ts';

test("a person shares her session's join link, and who may use its target watches it; who may not is refused @app", async ({ browser }) => {
  test.setTimeout(120_000);
  const alice = await appSignedIn(browser, 'alice@example.test');
  await grantClipboard(alice.context(), loginUrl());
  const dave = await appSignedIn(browser, 'dave@example.test');
  const bob = await appSignedIn(browser, 'bob@example.test');
  const frank = await appSignedIn(browser, 'frank@example.test');
  try {
    await alice.goto(appUrl('targets/dev-ssh', loginUrl()));
    await sessionOpen(alice);
    const id = (await elementStatus(alice)).session!;
    const link = joinUrl(id, '', loginUrl());

    // Before she shares it, dave may not join it, though he may use dev-ssh: as for no session.
    await dave.goto(link);
    await expect(dave.getByTestId('app-session-error')).toHaveAttribute('data-code', 'unknown_session', { timeout: 15_000 });
    // The session has no name to him: its end says so plainly, not with its id for a name.
    await expect(dave.getByTestId('app-session-ended-title')).toHaveText('This session failed.');

    // Share a watch link: the toast says who may watch, until when, and the link, which is copied.
    await alice.getByTestId('app-session-menu').click();
    await expect(alice.getByTestId('app-session-menu-share')).toHaveText('Share a watch link');
    await alice.getByTestId('app-session-menu-share').click();
    const toast = alice.getByTestId('app-toast').filter({ hasText: 'until this session ends' });
    await expect(toast).toContainText(`Link copied. Anyone who can use dev-ssh can watch with it until this session ends: ${link}`);
    expect(await alice.evaluate(() => navigator.clipboard.readText())).toBe(link);
    // The keyboard is back in her terminal.
    await expect(alice.getByTestId('app-session-terminal')).toBeFocused();

    // dave opens it: a viewer, named in her bar, who sees what she types.
    await dave.goto(link);
    const watching = panel(dave, `join.${id}`);
    await panelOpen(watching);
    expect((await elementStatus(dave)).role).toBe('viewer');
    // He is told he only watches, and who is in control; the live sessions aren't his to read, so no link to them.
    await expect(watching.getByTestId('app-session-view-only')).toHaveText('View only');
    await expect(watching.getByTestId('app-session-view-only')).toHaveAttribute('title', /^View only: alice.* is in control\.$/);
    await expect(watching.getByTestId('app-session-live')).toHaveCount(0);
    await expect(alice.getByTestId('app-session-watchers')).toHaveText(/^Watching \(2\): .*dave/);
    const word = `shared-${randomBytes(3).toString('hex')}`;
    await typeLine(alice, `printf 'X-%s\\n' ${word}`);
    await expect.poll(() => screenText(dave), { timeout: 10_000 }).toContain(`X-${word}`);
    // A viewer has no Share a watch link of his own, and his keys don't reach her shell.
    await dave.getByTestId('app-session-menu').click();
    await expect(dave.getByTestId('app-session-menu-copy-link')).toBeVisible();
    await expect(dave.getByTestId('app-session-menu-share')).toHaveCount(0);
    await dave.keyboard.press('Escape');
    const typed = `typed-${randomBytes(3).toString('hex')}`;
    await dave.getByTestId('app-session-terminal').click();
    await dave.keyboard.type(typed);
    await typeLine(alice, `printf 'Y-%s\\n' done`);
    await expect.poll(() => screenText(alice), { timeout: 10_000 }).toContain('Y-done');
    expect(await screenText(alice)).not.toContain(typed);

    // bob may not use dev-ssh: refused, as for a session that doesn't exist.
    await bob.goto(link);
    await expect(bob.getByTestId('app-session-error')).toHaveAttribute('data-code', 'unknown_session', { timeout: 15_000 });
    await expect(bob.getByTestId('app-session-error')).toHaveText('This session is no longer there: it ended, or Salsa restarted.');
    expect((await pageApi(bob, 'POST', '/launches', { join: id })).status).toBe(404);
    expect((await pageApi(bob, 'POST', `/live-sessions/${id}/share`)).status).toBe(404);

    // The audit log has her share and his watch, by each of them, of her session.
    const [aliceId, daveId] = [(await meOf(alice)).id, (await meOf(dave)).id];
    const entries = await pageApi(frank, 'GET', `/audit?subject=${id}&action=session`);
    const said = (entries.body.items as { action: string; actor: string; detail: Record<string, unknown> }[])
      .filter((e) => e.action === 'session.shared' || e.action === 'session.watched')
      .map((e) => [e.action, e.actor, e.detail['owner'], e.detail['target']]);
    expect(said.sort()).toEqual([
      ['session.shared', aliceId, aliceId, 'dev-ssh'],
      ['session.watched', daveId, aliceId, 'dev-ssh'],
    ]);
  } finally {
    for (const page of [alice, dave, bob, frank]) await page.context().close();
  }
});

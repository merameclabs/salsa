// Approver role: a policy holds a call for an approver who isn't the agent's own user. A login
// server of the test's own, with `[admin] approver_roles = ["approve"]` and a policy that holds
// every command for an approver, where alice and carol hold ops and bob approve. alice's connector
// token runs a command on a target of ops': held. alice's Inbox shows it waiting for an approver,
// with no Confirm or Decline, and her banner doesn't count it; its page says it waits for an
// approver, and her decision through the API is 403. carol, no approver, doesn't see it. bob's
// Inbox counts it and says whose agent asks; he confirms it, and alice's agent's call runs.

import { appendFileSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import path from 'node:path';

import { type BrowserContext, type Page, expect, test } from '@playwright/test';

import { idpSignIn } from './app-helpers.ts';
import { card, holdCommand, mintToken, openInbox, pageApi, tokenMcp } from './app-inbox-helpers.ts';
import { ownLogin } from './app-own-login.ts';
import { salsaCli, sshTargetFor, sshd } from './desktop-helpers.ts';

/** Signs `page` in on the server at `url` as `email` through the IdP, at the app's home. */
async function signIn(page: Page, url: string, email: string): Promise<void> {
  await page.goto(`${url}/app/`);
  await page.getByTestId('app-sign-in-oidc').click();
  await idpSignIn(page, email);
  await expect(page.getByTestId('app-user-menu')).toHaveText(email);
}

test('a call held for an approver waits for another person, who confirms it in their Inbox @app', async ({ browser }) => {
  test.setTimeout(180_000);
  const base = test.info().outputPath('approver');
  rmSync(base, { recursive: true, force: true });
  mkdirSync(base, { recursive: true });
  const server = await ownLogin(base, {
    admin: ['step_up = false', 'approver_roles = ["approve"]'],
    grants: [
      ['alice@example.test', 'ops'],
      ['carol@example.test', 'ops'],
      ['bob@example.test', 'approve'],
    ],
    loopback: true,
  });
  const contexts: BrowserContext[] = [];
  try {
    const { url, state } = server;
    appendFileSync(sshd().user_ca_keys, readFileSync(path.join(state, 'keys', 'ssh-user-ca.pub'), 'utf8'));
    const ssh = sshTargetFor(state, ['--role', 'ops'], 'approver');
    const policy = path.join(base, 'policy.cedar');
    const builtIn = salsaCli(['policy', 'show', '--built-in'], state);
    expect(builtIn.status, builtIn.stderr).toBe(0);
    writeFileSync(
      policy,
      `${builtIn.stdout}\n@id("second-person")\n@hold("approver")\npermit (principal, action == Salsa::Action::"shell.run", resource);\n`,
    );
    const set = salsaCli(['policy', 'set', policy], state);
    expect(set.status, set.stderr).toBe(0);

    const person = async (email: string) => {
      const context = await browser.newContext({ ignoreHTTPSErrors: true });
      contexts.push(context);
      const page = await context.newPage();
      await signIn(page, url, email);
      return page;
    };
    const alice = await person('alice@example.test');
    const { token } = await mintToken(alice, [ssh.target]);
    const held = await holdCommand(alice, token, ssh.target, 'echo SECOND-PERSON', url);

    // alice: hers waits for an approver, with no buttons, and her banner doesn't count it.
    await openInbox(alice);
    const hers = card(alice, held.id);
    await expect(hers.getByTestId('app-confirm-approver')).toHaveText('Waits for an approver: another person confirms it.');
    await expect(hers.getByTestId('app-confirm-yes')).toHaveCount(0);
    await expect(hers.getByTestId('app-confirm-no')).toHaveCount(0);
    await expect(alice.getByTestId('app-nav-inbox-badge')).toHaveText('');
    await alice.goto(held.url);
    await expect(alice.getByTestId('app-confirm-state')).toHaveText('It waits for an approver.');
    const refused = await pageApi(alice, 'POST', `/me/approvals/${held.id}`, { decision: 'confirm' });
    expect(refused.status, JSON.stringify(refused.body)).toBe(403);

    // carol, who isn't an approver, doesn't see it.
    const carol = await person('carol@example.test');
    expect((await pageApi(carol, 'GET', `/me/approvals/${held.id}`)).status).toBe(404);
    await openInbox(carol);
    await expect(card(carol, held.id)).toHaveCount(0);

    // bob, an approver: counted, whose agent asks, and his Confirm lets alice's agent's call run.
    const bob = await person('bob@example.test');
    await openInbox(bob);
    await expect(bob.getByTestId('app-nav-inbox-badge')).toHaveText('1');
    const his = card(bob, held.id);
    await expect(his.getByTestId('app-confirm-approver')).toHaveText('For an approver: alice@example.test’s agent asks.');
    await expect(his.getByTestId('app-confirm-detail')).toHaveText('echo SECOND-PERSON');
    await his.getByTestId('app-confirm-yes').click();
    await expect(bob.getByTestId('app-inbox-status')).toHaveText(/^Confirmed: /);
    await expect(card(bob, held.id)).toHaveCount(0);
    const ran = await tokenMcp(alice, token, 'shell_run', held.call, url);
    expect(ran.isError, JSON.stringify(ran.sc)).toBe(false);
    expect(ran.sc['head']).toContain('SECOND-PERSON');
    ssh.done();
  } finally {
    for (const c of contexts) await c.close();
    await server.stop();
  }
});

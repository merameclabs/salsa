// A held call's link in the app, on the login server, as erin (who
// holds prod-ssh, tagged prod, so the built-in policy holds its commands): a connector token of hers
// runs a command there, held; its link, opened signed out, goes through sign-in and back to the
// confirmation, where she confirms it and the agent's call runs. One withdrawn (her kill of the
// token's agent) says it expired. Another person's link says there is no such confirmation of
// theirs; their inbox doesn't list it, and their agents' sessions aren't hers.
//
// erin's confirmations are shared with confirm.spec.ts's, which run beside these: each test finds
// its own by its id.

import { randomBytes } from 'node:crypto';

import { expect, test } from '@playwright/test';

import { appSignedIn, appUrl, idpSignIn } from './app-helpers.ts';
import { card, holdCommand, mintToken, pageApi, tokenMcp } from './app-inbox-helpers.ts';
import { loginUrl } from './helpers.ts';

test("a held call's link opens its confirmation in the app through sign-in, and confirmed there the call runs @app", async ({ browser }) => {
  test.setTimeout(120_000);
  const erin = await appSignedIn(browser, 'erin@example.test');
  const { token } = await mintToken(erin, ['prod-ssh']);
  const suffix = randomBytes(4).toString('hex');
  const held = await holdCommand(erin, token, 'prod-ssh', `echo inbox-${suffix}`);
  expect(held.url).toBe(`${loginUrl()}/app/confirmations/${held.id}`);

  // Signed out, the link goes through sign-in and comes back to the confirmation.
  const context = await browser.newContext({ ignoreHTTPSErrors: true });
  const page = await context.newPage();
  try {
    await page.goto(held.url);
    await expect(page.getByTestId('app-sign-in')).toBeVisible();
    await page.getByTestId('app-sign-in-oidc').click();
    await idpSignIn(page, 'erin@example.test');
    await expect(page).toHaveURL(held.url);
    await expect(page.getByTestId('app-confirm-state')).toHaveText('Waiting for you');
    const c = card(page, held.id);
    await expect(c.getByTestId('app-confirm-plain')).toHaveText(/ wants to run a command on prod-ssh$/);
    await expect(c.getByTestId('app-confirm-what')).toHaveText('Connector token · shell.run');
    await expect(c.getByTestId('app-confirm-detail')).toHaveText(`echo inbox-${suffix}`);
    await c.getByTestId('app-confirm-yes').click();
    await expect(page.getByTestId('app-confirm-state')).toHaveText('Confirmed: it runs when the agent tries again.');
    const ran = await tokenMcp(page, token, 'shell_run', held.call);
    expect(ran.isError, JSON.stringify(ran.sc)).toBe(false);
    expect(ran.sc['head']).toContain(`inbox-${suffix}`);
  } finally {
    await context.close();
    await erin.context().close();
  }
});

test('a confirmation withdrawn says it expired, and another person finds no such confirmation of theirs @app', async ({ browser }) => {
  test.setTimeout(120_000);
  const erin = await appSignedIn(browser, 'erin@example.test');
  const alice = await appSignedIn(browser, 'alice@example.test');
  try {
    const { token, agent } = await mintToken(erin, ['prod-ssh']);
    const held = await holdCommand(erin, token, 'prod-ssh', `echo withdrawn-${randomBytes(4).toString('hex')}`);

    // alice: no such confirmation of hers, to read or to decide; her inbox doesn't list it, and
    // erin's agent's session isn't among her agents'.
    await alice.goto(held.url);
    await expect(alice.getByTestId('app-confirm-gone')).toBeVisible();
    expect((await pageApi(alice, 'POST', `/me/approvals/${held.id}`, { decision: 'confirm' })).status).toBe(404);
    const theirs = await pageApi(alice, 'GET', '/me/approvals');
    expect((theirs.body.items as { id: string }[]).map((a) => a.id)).not.toContain(held.id);
    const sessions = await pageApi(alice, 'GET', '/me/agent-sessions');
    expect((sessions.body.items as { handle: string }[]).map((s) => s.handle)).not.toContain(held.call['handle']);
    const hers = await pageApi(erin, 'GET', '/me/agent-sessions');
    expect((hers.body.items as { handle: string }[]).map((s) => s.handle)).toContain(held.call['handle']);

    // erin kills the token's agent: its confirmations are withdrawn, and the link says it expired.
    await erin.goto(held.url);
    await expect(erin.getByTestId('app-confirm-state')).toHaveText('Waiting for you');
    const killed = await pageApi(erin, 'POST', `/me/agents/${encodeURIComponent(agent)}/kill`, { reason: 'inbox' });
    expect(killed.status, JSON.stringify(killed.body)).toBe(200);
    await expect(erin.getByTestId('app-confirm-state')).toHaveText('Expired: no one answered in time, or the agent was stopped.', { timeout: 10_000 });
    await expect(card(erin, held.id).getByTestId('app-confirm-yes')).toHaveCount(0);
    expect((await pageApi(erin, 'POST', `/me/approvals/${held.id}`, { decision: 'confirm' })).status).toBe(412);
    await erin.goto(appUrl('inbox', loginUrl()));
    await expect(erin.getByTestId('app-inbox')).toBeVisible();
    await expect(card(erin, held.id)).toHaveCount(0);
  } finally {
    await erin.context().close();
    await alice.context().close();
  }
});

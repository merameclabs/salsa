// No one is asked to confirm words they can't read: a held command whose last line turns its
// meaning is there to its end, before Confirm, wherever it is confirmed in the app (its row in Runs
// and at home, the Inbox, its own page, the run's agent panel), on a laptop and on a phone; or the
// place says that it is cut, and one press shows the rest. What a long gap or an invisible
// character would hide is written out.
// (The chats: crates/salsa-edge/src/chat/tests.rs. An MCP client's form: policy_tests.rs. A push and
// an e-mail say none of the words and open its own page: app-phone.spec.ts, mail/tests.rs.)

import { type Locator, type Page, expect, test } from '@playwright/test';

import { appUrl, noSidewaysScroll, withoutTestId } from './app-helpers.ts';
import { type Vendor, providerName, removeProvider, setUpProvider, startVendor, stopRunsOn } from './app-runs-helpers.ts';
import { type SshTarget, env, sshTargetFor } from './desktop-helpers.ts';
import { salsaUrl } from './helpers.ts';

let vendors: Vendor[] = [];
let providers: string[] = [];
let targets: SshTarget[] = [];
test.afterEach(async ({ page }) => {
  await stopRunsOn(page, new Set(targets.map((x) => x.target)));
  for (const p of providers) await removeProvider(page, p);
  for (const v of vendors) v.stop();
  for (const x of targets) x.done();
  vendors = [];
  providers = [];
  targets = [];
});

/** A run on a target of its own whose first command, `command`, is held: its id, and its target. */
async function held(page: Page, command: string): Promise<{ id: string; target: string }> {
  const vendor = await startVendor(['shell', command, 'say', 'Done.', 'done']);
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);
  await setUpProvider(page, name, vendor);
  const ssh = sshTargetFor(env('SALSA_E2E_STATE'), ['--tag', 'prod'], 'whole');
  targets.push(ssh);
  const r = await page.request.post(`${salsaUrl()}/api/v1/runs`, { headers: { 'sec-fetch-site': 'same-origin' }, data: { target: ssh.target, provider: name, task: 'Tell bob about the invoice' } });
  expect(r.status(), await r.text()).toBe(201);
  return { id: ((await r.json()) as { id: string }).id, target: ssh.target };
}

/** `confirm` comes after `words` on the page, and neither the words' box nor one around it cuts them. */
async function wholeAbove(words: Locator, confirm: Locator): Promise<void> {
  await expect(words).toBeVisible();
  const cut = await words.evaluate((e) => {
    for (let x: Element | null = e; x !== null && x !== document.body; x = x.parentElement) {
      const style = getComputedStyle(x);
      // A box that scrolls shows that it goes on; one that hides says nothing.
      if (style.webkitLineClamp !== 'none' || (style.overflowY === 'hidden' && x.scrollHeight > x.clientHeight + 1)) return x.className || x.tagName;
    }
    return null;
  });
  expect(cut).toBeNull();
  await expect(confirm).toHaveCount(1);
  expect(await words.evaluate((e, c) => (e.compareDocumentPosition(c as Node) & Node.DOCUMENT_POSITION_FOLLOWING) !== 0, await confirm.elementHandle())).toBe(true);
}

for (const [size, viewport] of [
  ['a laptop', { width: 1280, height: 800 }],
  ['a phone', { width: 360, height: 740 }],
] as const) {
  test(`a held command is read whole before Confirm, wherever it is confirmed, on ${size} @app`, async ({ page }) => {
    test.setTimeout(180_000);
    await page.setViewportSize(viewport);
    const lines = ['cat > note <<END', 'Hello bob,', 'please pay invoice 4711.', 'It is for the new desks.', 'The bank details are as before.', 'Thanks, alice', 'PS: do not pay it before Friday.', 'END'];
    const long = lines.join('\n');
    const { id, target } = await held(page, long);
    const row = page.locator(`[data-testid="app-runs-run"][data-run="${id}"]`);

    // Its row, in Runs and at home: the first lines, which say that they are cut; a press has all.
    for (const view of ['runs', '']) {
      await page.goto(appUrl(view));
      const more = row.getByTestId('app-runs-run-held-more');
      await expect(more.locator('summary')).toContainText('for the new desks', { timeout: 30_000 });
      await expect(more.locator('summary')).toContainText('Cut here.');
      await expect(more.locator('summary')).toContainText(`Show all ${long.length} characters`);
      const all = row.getByTestId('app-runs-run-held-detail');
      await expect(all).toBeHidden();
      expect(await withoutTestId(page), 'controls with no test id').toEqual([]);
      await more.locator('summary').click();
      await expect(all).toHaveText(long, { useInnerText: true });
      await wholeAbove(all, row.getByTestId('app-runs-run-confirm'));
      await noSidewaysScroll(page);
    }

    // The Inbox's card, and its own page (which a push and an e-mail open): all of it.
    await page.goto(appUrl('inbox'));
    const card = page.getByTestId('app-confirm').filter({ hasText: target });
    await expect(card.getByTestId('app-confirm-detail')).toHaveText(long, { useInnerText: true });
    await wholeAbove(card.getByTestId('app-confirm-detail'), card.getByTestId('app-confirm-yes'));
    const see = await card.getByTestId('app-confirm-see').getAttribute('href');
    await page.goto(appUrl(`confirmations/${await card.getAttribute('data-id')}`));
    const own = page.getByTestId('app-confirmation');
    await expect(own.getByTestId('app-confirm-detail')).toHaveText(long, { useInnerText: true });
    await wholeAbove(own.getByTestId('app-confirm-detail'), own.getByTestId('app-confirm-yes'));

    // The run's agent panel.
    await page.goto(new URL(see ?? '', page.url()).href);
    const panel = page.getByTestId('salsa-agent-held');
    await expect(panel.getByTestId('salsa-agent-held-what')).toContainText(lines.slice(1).join('\n'), { useInnerText: true, timeout: 30_000 });
    await wholeAbove(panel.getByTestId('salsa-agent-held-what'), panel.getByTestId('salsa-agent-confirm'));
  });
}

test('what the run’s events have only a part of is shown whole in the panel before Confirm, and is confirmed in the Inbox when it can’t be read @app', async ({ page }) => {
  test.setTimeout(120_000);
  const { target } = await held(page, `echo ${'x'.repeat(4500)}; echo do not`);
  await page.goto(appUrl('inbox'));
  const card = page.getByTestId('app-confirm').filter({ hasText: target });
  await expect(card.getByTestId('app-confirm-detail')).toContainText('echo do not', { timeout: 30_000 });
  await expect(card.getByTestId('app-confirm-yes')).toBeVisible();
  // The panel's read of the whole fails: no Confirm there, and it says where.
  let asked = 0;
  await page.route('**/api/v1/runs/*/confirmations/*', (route) => {
    asked++;
    return route.abort();
  });
  await page.goto(new URL((await card.getByTestId('app-confirm-see').getAttribute('href')) ?? '', page.url()).href);
  const panel = page.getByTestId('salsa-agent-held');
  await expect(panel).toContainText('read and confirm it in your Inbox', { timeout: 30_000 });
  await expect(panel.getByTestId('salsa-agent-confirm')).toHaveCount(0);
  await expect(panel.getByTestId('salsa-agent-decline')).toBeVisible();
  // A failed read is asked for again after a while, not at each draw of the panel (each of its events draws it).
  await expect.poll(() => asked, { timeout: 15_000 }).toBeGreaterThan(1);
  const before = asked;
  await page.locator('salsa-agent').evaluate((element) => {
    for (let i = 0; i < 50; i++) (element as HTMLElement & { messages: object }).messages = {};
  });
  await page.waitForTimeout(1000);
  expect(asked - before, 'requests for 50 draws').toBeLessThanOrEqual(1);
  // Read, it is all there above Confirm, to its last line.
  await page.unroute('**/api/v1/runs/*/confirmations/*');
  await page.reload();
  await expect(panel.locator('pre').first()).toContainText('; echo do not', { timeout: 30_000 });
  await expect(panel).not.toContainText('in your Inbox');
  await panel.getByTestId('salsa-agent-confirm').click();
  await expect(page.getByTestId('salsa-agent-step-decided')).toContainText('You confirmed it.', { timeout: 30_000 });
});

test('a gap and an invisible character in a held command are written out @app', async ({ page }) => {
  test.setTimeout(120_000);
  const { id, target } = await held(page, `echo pay${'\n'.repeat(40)}echo do\u200b not`);
  await page.goto(appUrl('runs'));
  const shown = 'echo pay\n[40 line breaks]\necho do[U+200b] not';
  await expect(page.locator(`[data-testid="app-runs-run"][data-run="${id}"]`).getByTestId('app-runs-run-held-detail')).toHaveText(shown, { useInnerText: true, timeout: 30_000 });
  await page.goto(appUrl('inbox'));
  const card = page.getByTestId('app-confirm').filter({ hasText: target });
  await expect(card.getByTestId('app-confirm-detail')).toHaveText(shown, { useInnerText: true });
  await page.goto(new URL((await card.getByTestId('app-confirm-see').getAttribute('href')) ?? '', page.url()).href);
  await expect(page.getByTestId('salsa-agent-held-what')).toContainText(shown, { useInnerText: true, timeout: 30_000 });
});

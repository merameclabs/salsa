// What needs an admin (an admin's operations page): the admin opens Operations from the banner and
// reads the shared --dev server as it is: its self-signed certificate (the SHA-256 the server
// serves, which isn't due), the store read moments ago, and the node's name. Then the same page
// over an answer that needs them (a `[tls]` certificate 3 days from its end, the node fenced, three
// calls waiting for two approvers): what needs them comes first, the certificate's line before the
// rest, and each part's card says it. With `--acme`: the self-signed certificate served until the
// ACME server's first comes, then the ACME server's, whose renewal is late. Someone who isn't an admin (alice, on the login server) has
// no Operations in the banner, and the page refuses her. axe finds nothing, in either theme.

import { expect, test } from '@playwright/test';

import { appUrl, axeViolations, idpSignIn, themed } from './app-helpers.ts';
import { loginUrl } from './helpers.ts';

const NEEDS = {
  node: 'n1',
  confirmations: [
    { approver: 'u-aaaaaaaaaaaaaaaaaaaaaaaa', name: 'alice@example.test', pending: 2, oldest_at: '2026-12-13T09:00:00Z' },
    { approver: 'u-bbbbbbbbbbbbbbbbbbbbbbbb', name: 'bob@example.test', pending: 1, oldest_at: '2026-12-13T09:30:00Z' },
  ],
  certificate: { kind: 'configured', sha256: 'ab'.repeat(32), not_before: '2026-01-01T00:00:00Z', not_after: '2026-12-16T00:00:00Z', days_left: 3, due: true },
  outage: { locking: 'lease', stale_after_s: 300, lease_s: 14400, stale_ms: 412_000, fenced: true, frozen: false, ending: false, applied: 7 },
  disk: { free_bytes: 1_200_000_000, total_bytes: 30_000_000_000, low: true, full_in_hours: 9 },
};

test('an admin reads what needs them on the Operations page @app', async ({ browser }) => {
  test.setTimeout(90_000);
  const found: string[] = [];
  for (const theme of ['light', 'dark'] as const) {
    const page = await themed(browser, theme);
    await page.goto(appUrl());
    const answered = page.waitForResponse((r) => new URL(r.url()).pathname === '/api/v1/admin/operations' && r.status() === 200);
    await page.getByTestId('app-nav-operations').click();
    await expect(page).toHaveURL(/\/app\/admin\/operations$/);
    await expect(page.locator('main h1')).toHaveText('Operations');
    const answer = await answered;
    const ops = (await answer.json()) as { node: string; certificate: { sha256: string } };
    await expect(page.getByTestId('app-ops-cert-kind')).toHaveText('Self-signed, renewed by the server');
    await expect(page.getByTestId('app-ops-cert-sha256')).toHaveText(ops.certificate.sha256);
    await expect(page.getByTestId('app-ops-cert-ends')).toContainText('days left');
    await expect(page.getByTestId('app-ops-cert')).toHaveAttribute('data-ok', 'true');
    await expect(page.getByTestId('app-ops-outage-state')).toHaveText('Reading its store');
    await expect(page.getByRole('heading', { name: `The store, from node ${ops.node}` })).toBeVisible();
    await expect(page.getByTestId('app-ops-disk')).toHaveText(/^[\d.,]+ GB free of [\d.,]+ GB, for its recordings/);
    for (const v of await axeViolations(page)) found.push(`as it is (${theme}): ${v}`);

    // An answer that needs them: the certificate first, then the disk, the fence, the calls waiting.
    await page.route((u) => u.pathname === '/api/v1/admin/operations', (route) => route.fulfill({ json: NEEDS }));
    await page.reload();
    const needs = page.getByTestId('app-ops-needs').getByRole('listitem');
    await expect(needs).toHaveText([
      /^The HTTPS certificate ends in 3 days \(.+\): replace \[tls\] cert_file and key_file, then restart salsa serve\.$/,
      /^The disk with node n1's recordings is full in about 9 hours at today's pace: 1\.2 GB left of 30 GB\. Once it is full no session opens/,
      /^Node n1 is fenced: it hasn't read its store's kill log for 412 s/,
      '3 agent calls wait for a person\'s confirmation.',
    ]);
    await expect(page.getByTestId('app-ops-nothing')).toHaveCount(0);
    await expect(page.getByTestId('app-ops-cert')).toHaveAttribute('data-ok', 'false');
    await expect(page.getByTestId('app-ops-cert-kind')).toHaveText('Configured ([tls])');
    await expect(page.getByTestId('app-ops-disk')).toHaveAttribute('data-ok', 'false');
    await expect(page.getByTestId('app-ops-disk')).toHaveText(/state directory\. Full in about 9 hours at today's pace\.$/);
    await expect(page.getByTestId('app-ops-outage')).toHaveAttribute('data-ok', 'false');
    await expect(page.getByTestId('app-ops-outage-state')).toHaveText('Fenced: no new session, resume or join');
    await expect(page.getByTestId('app-ops-approver-u-aaaaaaaaaaaaaaaaaaaaaaaa')).toHaveText('alice@example.test');
    await expect(page.getByTestId('app-ops-confirmations').getByRole('row')).toHaveCount(3);
    for (const v of await axeViolations(page)) found.push(`needing them (${theme}): ${v}`);
    await page.context().close();
  }
  expect(found).toEqual([]);
});

test("an --acme server's certificate needs the admin until it comes, and when its renewal is late @app", async ({ browser }) => {
  const page = await themed(browser, 'light');
  const settled = { disk: null, confirmations: [], outage: { ...NEEDS.outage, stale_ms: 1000, fenced: false } };
  const waiting = { ...NEEDS, ...settled, certificate: { ...NEEDS.certificate, kind: 'acme_waiting', days_left: 396 } };
  const late = { ...NEEDS, ...settled, certificate: { ...NEEDS.certificate, kind: 'acme', days_left: 1 } };
  let answer: object = waiting;
  await page.route((u) => u.pathname === '/api/v1/admin/operations', (route) => route.fulfill({ json: answer }));
  await page.goto(appUrl('admin/operations'));
  const needs = page.getByTestId('app-ops-needs').getByRole('listitem');
  await expect(needs).toHaveText([/^No HTTPS certificate from the ACME server yet: browsers are shown the self-signed one, and warn\. The log's “ACME: the order failed” says why/]);
  await expect(page.getByTestId('app-ops-cert-kind')).toHaveText("Self-signed, until the ACME server's first comes");
  await expect(page.getByTestId('app-ops-cert')).toHaveAttribute('data-ok', 'false');
  answer = late;
  await page.reload();
  await expect(needs).toHaveText([/^The HTTPS certificate from the ACME server ends .+, and renewing it has failed for over an hour: the log's/]);
  await expect(page.getByTestId('app-ops-cert-kind')).toHaveText('From the ACME server, renewed by the server');
  await page.context().close();
});

test("someone who isn't an admin has no Operations, and the page refuses them @app", async ({ browser }) => {
  const alice = await themed(browser, 'light');
  await alice.goto(appUrl('admin/operations', loginUrl()));
  await alice.getByTestId('app-sign-in-oidc').click();
  await idpSignIn(alice, 'alice@example.test');
  await expect(alice.getByTestId('app-forbidden')).toBeVisible();
  await expect(alice.getByTestId('app-nav-recordings')).toBeVisible();
  await expect(alice.getByTestId('app-nav-operations')).toHaveCount(0);
  await alice.context().close();
});

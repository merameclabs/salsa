// Guacamole's JSON authentication, on the login server: an application's backend makes Guacamole's encrypted
// JSON with `openssl`, by the recipe in Guacamole's manual (tools/guacamole-json/encrypt-json.sh),
// under the key it shares with the server ([guacamole_json], global-setup.ts), and posts it to
// /api/tokens; its user's browser opens Salsa with the token it got back, or with the blob itself
// (`?data=`). One connection opens at once in the workspace, as Guacamole opens it; several are
// listed. The sign-in is named by the JSON's username, has nothing of a person's but its own
// connections, and its token is spent at its first use. A connection with `join` watches the
// session that another sign-in's connection with that `id` has open.

import { type Browser, type Page, expect, test } from '@playwright/test';

import { appSignedIn, panel, panelOpen, screenText, typeLine } from './app-helpers.ts';
import { startVnc, stopVnc } from './desktop-helpers.ts';
import { admitted, post, seal, sshConnection, userJson } from './guacamole-json-helpers.ts';
import { loginUrl } from './helpers.ts';

const SAME_ORIGIN = { 'Sec-Fetch-Site': 'same-origin' };

/** A fresh browser on `path` of the login server. */
async function browse(browser: Browser, address: string): Promise<Page> {
  const context = await browser.newContext({ ignoreHTTPSErrors: true });
  const page = await context.newPage();
  await page.goto(`${loginUrl()}${address}`);
  return page;
}

/** The targets the answer's connections opened as, by connection name. */
function targets(body: Record<string, unknown>): Record<string, string> {
  const salsa = body['salsa'] as { connections: Record<string, { target: string }> };
  return Object.fromEntries(Object.entries(salsa.connections).map(([name, c]) => [name, c.target]));
}

/** The banner has its connections alone: no runs, inbox, recordings or admin's places. */
async function connectionsAlone(page: Page, username: string): Promise<void> {
  await expect(page.getByTestId('app-user-menu')).toContainText(`${username} (Guacamole JSON, gk-`);
  await expect(page.getByTestId('app-nav-targets')).toBeVisible();
  for (const place of ['runs', 'inbox', 'recordings', 'skills', 'live', 'audit', 'admin', 'users']) {
    await expect(page.getByTestId(`app-nav-${place}`)).toHaveCount(0);
  }
}

/** Search finds its connection and offers nothing it may not do (no runs read, no New task, no
 * Preferences), and a person's pages are not found for it. */
async function nothingOfAPersons(page: Page, target: string): Promise<void> {
  await page.getByTestId('app-nav-search').click();
  const options = page.getByTestId('app-palette-option');
  await expect(options.filter({ hasText: 'Sign out' })).toHaveCount(1);
  for (const text of ['New task', 'Preferences']) await expect(options.filter({ hasText: text })).toHaveCount(0);
  await page.getByTestId('app-palette-field').fill(target.slice(-5));
  await expect(options.filter({ hasText: target })).toHaveCount(1);
  await expect(page.getByTestId('app-palette-error')).toHaveCount(0);
  await page.keyboard.press('Escape');
  for (const address of ['/app/runs', '/app/preferences', '/app/inbox', '/app/live']) {
    await page.goto(`${loginUrl()}${address}`);
    await expect(page.getByTestId('app-not-found-view'), address).toBeVisible();
  }
}

test('a blob made with openssl gives a token, which lands the browser in an ssh terminal as its username, once @app', async ({ browser }) => {
  test.setTimeout(90_000);
  const username = `carol-${Date.now()}`;
  const made = await post(seal(userJson(username, { 'Web 1': sshConnection() })));
  expect(made.status, JSON.stringify(made.body)).toBe(200);
  expect(made.body).toMatchObject({ username, dataSource: 'json', availableDataSources: ['json'] });
  const token = made.body['authToken'] as string;
  const target = targets(made.body)['Web 1']!;
  admitted(target);

  const page = await browse(browser, `/?token=${encodeURIComponent(token)}`);
  await expect(page).toHaveURL(new RegExp(`/app/targets/${target}$`));
  const term = panel(page, target);
  await panelOpen(term, 30_000);
  await expect.poll(() => screenText(page, `app-panel-${target}`)).toContain('$');
  await typeLine(page, "printf 'GUAC-%s\\n' JSON");
  await expect.poll(() => screenText(page, `app-panel-${target}`)).toContain('GUAC-JSON');
  await connectionsAlone(page, username);
  // Its session has no agent and no share: a person's.
  await expect(page.getByTestId('app-session-agent')).toHaveCount(0);

  // An admin sees its session in Live as any person's, named by its username and the key.
  const admin = await appSignedIn(browser, 'frank@example.test', 'live');
  await admin.getByTestId('app-live-q').fill(username);
  await expect(admin.getByTestId('app-live-who').first()).toContainText(`${username} (Guacamole JSON, gk-`);
  await admin.context().close();
  await nothingOfAPersons(page, target);

  // The token is spent: another browser with it is at the sign-in, signed in as no one.
  const again = await browse(browser, `/?token=${encodeURIComponent(token)}`);
  await expect(again).toHaveURL(/\/app\/sign-in\?login_error=login_failed/);
  await expect(again.getByTestId('app-user-menu')).toHaveCount(0);
  await again.context().close();
  await page.context().close();
});

for (const how of ['token', 'data'] as const) {
  test(`a blob with an ssh and a vnc connection, by its ${how === 'token' ? 'token' : 'data in the address'}, lists both and opens the desktop @app`, async ({ browser }) => {
    test.setTimeout(120_000);
    const vnc = await startVnc();
    try {
      const username = `dana-${how}-${Date.now()}`;
      const blob = seal(
        userJson(username, {
          Shell: sshConnection(),
          Desk: { protocol: 'vnc', parameters: { hostname: '127.0.0.1', port: String(vnc.port) } },
        }),
      );
      let page: Page;
      if (how === 'token') {
        const made = await post(blob);
        expect(made.status, JSON.stringify(made.body)).toBe(200);
        page = await browse(browser, `/?token=${encodeURIComponent(made.body['authToken'] as string)}`);
      } else {
        page = await browse(browser, `/?${new URLSearchParams({ data: blob }).toString()}`);
      }
      await expect(page).toHaveURL(/\/app\/$/);
      await connectionsAlone(page, username);
      // Both, and nothing else: its own two targets.
      const listed = page.locator('[data-testid^="salsa-target-gj-"]');
      await expect(listed).toHaveCount(2);
      const names = await listed.evaluateAll((links) => links.map((l) => l.getAttribute('data-testid')!.replace('salsa-target-', '')));
      const desk = names.find((n) => n.endsWith('-desk'))!;
      const shell = names.find((n) => n.endsWith('-shell'))!;
      expect([desk, shell].every(Boolean), names.join(' ')).toBe(true);
      await expect(page.getByTestId('salsa-target-dev-ssh')).toHaveCount(0);

      await page.getByTestId(`salsa-target-${desk}`).click();
      await expect(page.getByTestId('app-session-target')).toHaveText(desk);
      await panelOpen(panel(page, desk), 30_000);
      await expect(panel(page, desk).locator('salsa-desktop')).toBeVisible();

      admitted(shell);
      await page.getByTestId('app-nav-targets').click();
      await page.getByTestId(`salsa-target-${shell}`).click();
      await panelOpen(panel(page, shell), 30_000);
      await expect.poll(() => screenText(page, `app-panel-${shell}`)).toContain('$');
      await page.context().close();
    } finally {
      await stopVnc(vnc);
    }
  });
}

test('a join watches the session its id has open: the opener sees the watcher, whose keys reach nothing, and the audit log says why @app', async ({ browser }) => {
  test.setTimeout(120_000);
  const stamp = Date.now();
  const id = `student-${stamp}`;
  const teacher = `teacher-${stamp}`;
  // The teacher's blob: a join of the student's connection, in place of a protocol and a host,
  // without read-only: Guacamole would let it type.
  const teacherBlob = seal(userJson(teacher, { Watch: { join: id, parameters: {} } }));

  // Before the student opens it, the join is refused with why, and signs the browser in as no one.
  const early = await post(teacherBlob);
  expect(early.status, JSON.stringify(early.body)).toBe(200);
  const watch = (early.body['salsa'] as { connections: Record<string, { join: string; notes: string[] }> }).connections['Watch']!;
  expect(watch.join).toBe(id);
  expect(watch.notes[0]).toContain('as a watcher, read-only: Guacamole would let it type');
  const refused = await browse(browser, `/?token=${encodeURIComponent(early.body['authToken'] as string)}`);
  await expect(refused).toHaveURL(/\/app\/sign-in\?login_error=join_not_open$/);
  await expect(refused.getByTestId('app-sign-in-error')).toContainText('The session to watch isn’t open');
  await expect(refused.getByTestId('app-user-menu')).toHaveCount(0);
  await refused.context().close();

  // The student, signed in by a blob of its own, opens its connection, which has the id.
  const student = await post(seal(userJson(`student-${stamp}`, { Desk: { ...sshConnection(), id } })));
  expect(student.status, JSON.stringify(student.body)).toBe(200);
  const target = targets(student.body)['Desk']!;
  admitted(target);
  const page = await browse(browser, `/?token=${encodeURIComponent(student.body['authToken'] as string)}`);
  const term = panel(page, target);
  await panelOpen(term, 30_000);
  await expect.poll(() => screenText(page, `app-panel-${target}`)).toContain('$');
  await typeLine(page, "printf 'STUDENT-%s\\n' FIRST");
  await expect.poll(() => screenText(page, `app-panel-${target}`)).toContain('STUDENT-FIRST');

  // The teacher, in another browser, lands on the student's session, as a watcher.
  const made = await post(teacherBlob);
  expect(made.status, JSON.stringify(made.body)).toBe(200);
  const watcher = await browse(browser, `/?token=${encodeURIComponent(made.body['authToken'] as string)}`);
  await expect(watcher).toHaveURL(/\/app\/sessions\/[^/?]+\?kind=terminal$/);
  const session = decodeURIComponent(new URL(watcher.url()).pathname.split('/').pop()!);
  const joined = panel(watcher, `join.${session}`);
  await panelOpen(joined, 30_000);
  await expect.poll(() => screenText(watcher, `app-panel-join.${session}`)).toContain('STUDENT-FIRST');
  await joined.getByTestId('app-session-menu').click();
  await joined.getByTestId('app-session-details').click();
  await expect(joined.getByTestId('app-details-role')).toHaveText('Watching');
  await watcher.keyboard.press('Escape');

  // The student sees who watches, as with any join.
  await expect(term.getByTestId('app-session-watchers')).toHaveText(/^Watching \(2\): /);
  await expect(term.getByTestId('app-session-watchers')).toContainText(`${teacher} (Guacamole JSON, gk-`);
  await expect(page.getByTestId('app-toast').filter({ hasText: 'started watching' })).toContainText(teacher);

  // The teacher's keys reach nothing: what the student types next shows on both screens, and
  // the teacher's line on neither.
  await typeLine(watcher, "printf 'TEACHER-%s\\n' TYPED");
  await typeLine(page, "printf 'STUDENT-%s\\n' SECOND");
  await expect.poll(() => screenText(watcher, `app-panel-join.${session}`)).toContain('STUDENT-SECOND');
  expect(await screenText(page, `app-panel-${target}`)).not.toContain('TEACHER');
  expect(await screenText(watcher, `app-panel-join.${session}`)).not.toContain('TEACHER');

  // The audit log: the teacher's sign-in says its join is a watcher's, and why its keys reach
  // nothing; its watch of the student's session is audited as any join is.
  const me = (await (await watcher.request.get(`${loginUrl()}/api/v1/me`, { headers: SAME_ORIGIN })).json()) as { id: string };
  const admin = await appSignedIn(browser, 'frank@example.test', 'live');
  const audit = async (query: string): Promise<{ action: string; actor: string; detail: Record<string, unknown> }[]> => {
    const answer = await admin.request.get(`${loginUrl()}/api/v1/audit?${query}&limit=50`, { headers: SAME_ORIGIN });
    expect(answer.status()).toBe(200);
    return ((await answer.json()) as { items: { action: string; actor: string; detail: Record<string, unknown> }[] }).items;
  };
  const signedIn = await audit(`action=login.signed_in&subject=${me.id}`);
  expect(signedIn).toHaveLength(1);
  expect((signedIn[0]!.detail['joins'] as Record<string, string>)['Watch']).toContain('its keys and pointer reach nothing');
  await expect.poll(async () => (await audit(`action=session.watched&subject=${session}`)).map((e) => e.actor)).toContain(me.id);
  await admin.context().close();
  await watcher.context().close();
  await page.context().close();
});

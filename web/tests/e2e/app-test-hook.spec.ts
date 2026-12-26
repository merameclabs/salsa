// The app's test hook (web/tests/test-hook.ts): the old page's
// `__salsaTest` for each session element of a workspace, named by its panel, its element or its
// session id, and a recording's player's. It reads each session's own
// screen, and it exposes no secret: no launch code, ticket or key material, and no object of the
// page's. The app doesn't carry it: the test puts it in
// the page (app-helpers.ts's `withHook`, which `hookOf` calls).

import { type Page, expect, test } from '@playwright/test';

import { appUrl, hookOf, openAppShell, panel, panelOpen, playerHook, screenText, typeLine, withHook } from './app-helpers.ts';
import { recordTerminal } from './app-recordings-helpers.ts';
import { PROMPT, lastLine } from './helpers.ts';

/** Goes to `url` in place, as the app's own links do: the workspace keeps its tabs. */
async function goInPlace(page: Page, url: string): Promise<void> {
  await page.evaluate((u) => {
    history.pushState(null, '', u);
    dispatchEvent(new PopStateEvent('popstate'));
  }, url);
}

/** Runs `printf 'WORD-%s\n' DONE` in the shown terminal, and waits for its whole output. */
async function mark(page: Page, word: string): Promise<void> {
  await typeLine(page, `printf '${word}-%s\\n' DONE`);
  await expect.poll(() => screenText(page)).toMatch(new RegExp(`^${word}-DONE$`, 'm'));
}

test('in a workspace with two sessions, the hook reads each one its own screen @app', async ({ page, browser }) => {
  // The workspace's first session: dev-ssh, here.
  await openAppShell(page);
  const own = (await hookOf(page).state())?.session ?? '';
  expect(own).toMatch(/^s-[0-9a-f]+$/);
  await mark(page, 'first');
  // A second session, another shell of dev-ssh, opened elsewhere and joined in place.
  const other = await browser.newPage();
  await openAppShell(other);
  const theirs = (await hookOf(other).state())?.session ?? '';
  expect(theirs).not.toBe(own);
  await mark(other, 'second');
  await goInPlace(page, `/app/sessions/${theirs}?kind=terminal`);
  await panelOpen(panel(page, `join.${theirs}`));
  await expect.poll(() => hookOf(page, `app-panel-join.${theirs}`).terminalText()).toMatch(/^second-DONE$/m);

  // Each panel's hook is its own session's: by the panel's test id, and by the session id.
  const sessions = await page.evaluate(() => window.__salsaAppTest.sessions());
  expect(sessions).toEqual([
    { kind: 'terminal', session: own, panel: 'app-panel-dev-ssh', shown: false },
    { kind: 'terminal', session: theirs, panel: `app-panel-join.${theirs}`, shown: true },
  ]);
  const first = await hookOf(page, 'app-panel-dev-ssh').terminalText();
  const second = await hookOf(page, `app-panel-join.${theirs}`).terminalText();
  expect(first).toMatch(/^first-DONE$/m);
  expect(first).not.toContain('second-DONE');
  expect(second).toMatch(/^second-DONE$/m);
  expect(second).not.toContain('first-DONE');
  expect(await hookOf(page, own).terminalText()).toBe(first);
  expect(await hookOf(page, theirs).terminalText()).toBe(second);
  // With none named, the hook is the shown one's; each says who it is.
  expect(await hookOf(page).terminalText()).toBe(second);
  expect(await hookOf(page, 'app-panel-dev-ssh').state()).toMatchObject({ session: own, role: 'controller', status: 'open' });
  expect(await hookOf(page, theirs).state()).toMatchObject({ session: theirs, role: 'viewer', status: 'open' });

  // The hidden one goes on: its shell's output reaches its own screen, not the shown one's.
  await typeLine(other, `printf 'later-%s\\n' DONE`);
  await expect.poll(() => hookOf(page, `app-panel-join.${theirs}`).terminalText()).toMatch(/^later-DONE$/m);
  await page.getByTestId('app-tab-dev-ssh').click();
  await panelOpen(panel(page, 'dev-ssh'));
  await typeLine(page, `printf 'back-%s\\n' DONE`);
  await expect.poll(() => hookOf(page, 'app-panel-dev-ssh').terminalText()).toMatch(/^back-DONE$/m);
  await expect.poll(async () => lastLine(await hookOf(page, 'app-panel-dev-ssh').terminalText())).toBe(PROMPT);
  expect(await hookOf(page, theirs).terminalText()).not.toContain('back-DONE');
  expect(await hookOf(page, 'app-panel-dev-ssh').terminalText()).not.toContain('later-DONE');
  // A name that is no session's is an error, not another session's hook.
  await expect(hookOf(page, 's-0000').terminalText()).rejects.toThrow(/no session element is s-0000/);
  await other.close();
});

test('the hook exposes no secret @app', async ({ page }) => {
  // What the launch and the ticket's redeem answered: the code and the ticket.
  const secrets: string[] = [];
  page.on('response', async (response) => {
    const path = new URL(response.url()).pathname;
    if (path !== '/api/v1/launches' && path !== '/api/v1/tickets') return;
    // A launch's answer has its code and, redeemed at once, its ticket; a redeem's is the ticket.
    const body = (await response.json().catch(() => ({}))) as { code?: string; ticket?: string | { ticket?: string } };
    const ticket = typeof body.ticket === 'object' ? body.ticket.ticket : body.ticket;
    for (const secret of [body.code, ticket]) if (typeof secret === 'string') secrets.push(secret);
  });
  await page.goto(appUrl());
  await page.getByTestId('salsa-target-dev-ssh').click();
  await expect(page.getByTestId('app-session-status')).toHaveText('Open');
  // The app's own code, with a session open, has no hook: only the test's puts one in.
  expect(await page.evaluate(() => '__salsaAppTest' in window)).toBe(false);
  await expect.poll(() => screenText(page)).toContain(PROMPT);
  await expect.poll(() => secrets.length).toBe(2);

  // The hook is two functions, and a session's is functions; nothing else hangs off either.
  const shape = await page.evaluate(() => {
    const app = window.__salsaAppTest as unknown as Record<string, unknown>;
    const one = window.__salsaAppTest.of() as unknown as Record<string, unknown>;
    return {
      app: Object.keys(app).map((k) => [k, typeof app[k]]),
      session: Object.keys(one).map((k) => [k, typeof one[k]]),
      frozen: Object.isFrozen(app) && Object.isFrozen(one),
    };
  });
  expect(shape.app).toEqual([
    ['sessions', 'function'],
    ['of', 'function'],
  ]);
  expect(shape.session.every(([, type]) => type === 'function')).toBe(true);
  expect(shape.frozen).toBe(true);
  const members = shape.session.map(([name]) => name!);
  // No key: an element's session keeps its own pair, and the old page's `popKey` isn't here.
  expect(members).not.toContain('popKey');

  // Every member's answer (a desktop's members fail on a terminal), as JSON: none holds a secret,
  // and none is an object of the page's (each is data, the same after a JSON round trip).
  const answers = await page.evaluate(async (names) => {
    const hook = window.__salsaAppTest.of() as unknown as Record<string, (...a: unknown[]) => unknown>;
    // Plain data: no element, key, session or other object of the page's.
    const plain = (v: unknown): boolean =>
      v === null ||
      ['string', 'number', 'boolean', 'undefined'].includes(typeof v) ||
      (Array.isArray(v) && v.every(plain)) ||
      (typeof v === 'object' && Object.getPrototypeOf(v) === Object.prototype && Object.values(v as object).every(plain));
    // What changes the session, or feeds it, isn't read.
    const acts = new Set(['dropConnection', 'setVisibility', 'loseGl', 'reclaimDecoder', 'failNextWrite', 'dropAudioDatagrams', 'replayDisplay']);
    const out: Record<string, { json: string; plain: boolean } | { error: string }> = {};
    for (const name of names) {
      if (acts.has(name)) continue;
      try {
        const value = await hook[name]!(0, 0);
        out[name] = { json: JSON.stringify(value) ?? 'undefined', plain: plain(value) };
      } catch (e) {
        out[name] = { error: String(e) };
      }
    }
    const listed = window.__salsaAppTest.sessions();
    out['sessions'] = { json: JSON.stringify(listed), plain: plain(listed) };
    return out;
  }, members);
  expect(Object.keys(answers).length).toBeGreaterThan(20);
  expect(JSON.parse((answers['terminalSnapshot'] as { json: string }).json).lines.join('\n')).toContain(PROMPT);
  const text = JSON.stringify(answers);
  for (const secret of [...secrets, 'v4.public.']) expect(text.includes(secret), `the hook gave out ${secret.slice(0, 12)}…`).toBe(false);
  for (const [name, answer] of Object.entries(answers)) {
    if ('plain' in answer) expect(answer.plain, `${name} answers data`).toBe(true);
    else expect(answer.error, name).toMatch(/not a desktop|not a terminal/);
  }
});

test("a recording player's hook reads its player, and exposes no secret @app", async ({ page }) => {
  // What the launch and the ticket's redeem answered, for the session recorded.
  const secrets: string[] = [];
  page.on('response', async (response) => {
    const path = new URL(response.url()).pathname;
    if (path !== '/api/v1/launches' && path !== '/api/v1/tickets') return;
    // A launch's answer has its code and, redeemed at once, its ticket; a redeem's is the ticket.
    const body = (await response.json().catch(() => ({}))) as { code?: string; ticket?: string | { ticket?: string } };
    const ticket = typeof body.ticket === 'object' ? body.ticket.ticket : body.ticket;
    for (const secret of [body.code, ticket]) if (typeof secret === 'string') secrets.push(secret);
  });
  const { id, line } = await recordTerminal(page);
  expect(secrets.length).toBe(2);
  await withHook(page);
  await page.goto(appUrl(`recordings/${id}`));
  await expect(page.getByTestId('app-player-state')).toHaveText('Ready', { timeout: 15_000 });
  await page.getByTestId('app-player-speed').selectOption('16');
  await page.getByTestId('app-player-toggle').click();
  await expect(page.getByTestId('app-player-state')).toHaveText('Ended', { timeout: 30_000 });

  // The player's hook is functions, frozen, by the element's test id or anything in its shadow
  // root; the app's hook is still its two functions.
  const shape = await page.evaluate(() => {
    const app = window.__salsaAppTest as unknown as Record<string, unknown>;
    const one = window.__salsaAppTest.of('app-player-element') as unknown as Record<string, unknown>;
    const inside = document.querySelector('salsa-player')!.shadowRoot!.firstElementChild!;
    return {
      app: Object.keys(app),
      player: Object.keys(one).map((k) => [k, typeof one[k]]),
      frozen: Object.isFrozen(one),
      same: window.__salsaAppTest.of(inside) === window.__salsaAppTest.of('app-player-element'),
    };
  });
  expect(shape.app).toEqual(['sessions', 'of']);
  expect(shape.player.map(([name]) => name)).toEqual([
    'kind',
    'playerText',
    'playerPosition',
    'selection',
    'desktopPlayer',
    'desktopSnapshot',
    'desktopRgb',
    'desktopStats',
    'desktopAudio',
    'setVisibility',
  ]);
  expect(shape.player.every(([, type]) => type === 'function')).toBe(true);
  expect(shape.frozen).toBe(true);
  expect(shape.same).toBe(true);

  // A terminal's recording: its screen and position; the desktop's members say it isn't one.
  const player = playerHook(page);
  expect(await player.kind()).toBe('player');
  expect(await player.playerText()).toContain(line);
  expect(await player.playerPosition()).toBeGreaterThan(0);
  expect(await player.selection()).toBe('');
  expect(await player.desktopPlayer()).toBeNull();
  await expect(player.desktopSnapshot()).rejects.toThrow(/not a desktop recording/);
  await expect(player.setVisibility('hidden', {})).rejects.toThrow(/not a desktop recording/);

  // Every member's answer but setVisibility's, as JSON: none holds a secret, and each is data.
  const answers = await page.evaluate(async () => {
    const hook = window.__salsaAppTest.of('app-player-element') as unknown as Record<string, () => unknown>;
    const plain = (v: unknown): boolean =>
      v === null ||
      ['string', 'number', 'boolean', 'undefined'].includes(typeof v) ||
      (Array.isArray(v) && v.every(plain)) ||
      (typeof v === 'object' && Object.getPrototypeOf(v) === Object.prototype && Object.values(v as object).every(plain));
    const out: Record<string, { json: string; plain: boolean } | { error: string }> = {};
    for (const name of Object.keys(hook)) {
      if (name === 'setVisibility') continue;
      try {
        const value = await hook[name]!();
        out[name] = { json: JSON.stringify(value) ?? 'undefined', plain: plain(value) };
      } catch (e) {
        out[name] = { error: String(e) };
      }
    }
    return out;
  });
  const text = JSON.stringify(answers);
  for (const secret of [...secrets, 'v4.public.']) expect(text.includes(secret), `the hook gave out ${secret.slice(0, 12)}…`).toBe(false);
  for (const [name, answer] of Object.entries(answers)) {
    if ('plain' in answer) expect(answer.plain, `${name} answers data`).toBe(true);
    else expect(answer.error, name).toMatch(/not a desktop recording/);
  }
});

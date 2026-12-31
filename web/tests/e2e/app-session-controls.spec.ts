// A workspace tab's controls, each as the
// old page's own test reads it: the Session menu's keys and Paste
// (desktop-input.spec.ts, desktop-keyboard.spec.ts), the clipboard's toast and notices
// (desktop-clipboard.spec.ts, terminal-fidelity.spec.ts), keyboard-interactive prompts
// (auth-prompts.spec.ts), the details and Mute (desktop-audio.spec.ts), screen-reader mode
// (screen-reader.spec.ts), and the recording's paused input (recordings.spec.ts).

import { type ChildProcess, spawn } from 'node:child_process';
import { randomBytes } from 'node:crypto';
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';

import { type Locator, type Page, expect, test } from '@playwright/test';

import { appUrl, focused, panel, panelDrawn, panelElement, panelOpen, panelPoint, panelStatus, sessionLines } from './app-helpers.ts';
import { pageApi } from './app-inbox-helpers.ts';
import { OTP_CODE, OTP_PIN, TWO_FIRST, TWO_SECOND } from './auth-accounts.ts';
import {
  type Desktop,
  type Vnc,
  desktopFor,
  env,
  grantClipboard,
  localClipboard,
  playTone,
  rdpDesktopFor,
  setLocalClipboard,
  stopTone,
  typeKeys,
  xEnv,
  xGet,
  xtermCell,
} from './desktop-helpers.ts';
import { PROMPT, salsaUrl } from './helpers.ts';

test.use({ viewport: { width: 1400, height: 1300 } });

let desktop: Desktop | undefined;
let tone: ChildProcess | undefined;
test.afterEach(async () => {
  stopTone(tone);
  tone = undefined;
  await desktop?.done();
  desktop = undefined;
});

/** The auth server's app (`SALSA_AUTH_URL`): kbd-otp, kbd-two, pw-vault, and its recording. */
function authUrl(): string {
  return env('SALSA_AUTH_URL');
}

/** A text no other test uses: letters and digits. */
function token(label: string): string {
  return `${label}${randomBytes(5).toString('hex')}`;
}

/** Opens `target`'s tab on the `--dev` server at its deep link, and waits for it to open (and a
 * desktop's first picture). */
async function openTab(page: Page, target: string, base = salsaUrl()): Promise<Locator> {
  await page.goto(appUrl(`targets/${target}`, base));
  const p = panel(page, target);
  await panelOpen(p, 30_000);
  if ((await p.getByTestId('app-session-desktop').count()) > 0) await panelDrawn(p);
  return p;
}

/** Clicks the xterm of a panel's testenv (the X server gives keys to the window under the pointer). */
async function clickXterm(page: Page, p: Locator): Promise<void> {
  const at = await panelPoint(p, 200, 100);
  await page.mouse.click(at.x, at.y);
}

/** Chooses a Session menu item. */
async function choose(p: Locator, item: string): Promise<void> {
  await p.getByTestId('app-session-menu').click();
  await p.getByTestId(`app-session-menu-${item}`).click();
}

/** xev in the testenv's X display, its output kept. */
function startXev(v: Vnc, args: string[]): { child: ChildProcess; out: () => string } {
  const child = spawn('xev', args, { env: xEnv(v.display) });
  let out = '';
  child.stdout!.on('data', (d: Buffer) => {
    out += d.toString();
  });
  return { child, out: () => out };
}

/** xev's key events, in order: `press Control_L`, `release Delete`, … */
function keyEvents(out: string): string[] {
  const events: string[] = [];
  for (const block of out.split('\n\n')) {
    const kind = /^(KeyPress|KeyRelease) event/m.exec(block);
    const name = /keysym 0x[0-9a-f]+, ([A-Za-z0-9_]+)\)/.exec(block);
    if (kind !== null && name !== null) events.push(`${kind[1] === 'KeyPress' ? 'press' : 'release'} ${name[1]}`);
  }
  return events;
}

/** Shows each of `words` alone at the start of a row of the testenv's xterm, from row 0. */
async function showWords(page: Page, p: Locator, v: Vnc, words: string[]): Promise<void> {
  const marker = `shown-${randomBytes(4).toString('hex')}`;
  await clickXterm(page, p);
  await page.keyboard.type(`printf '\\33[H\\33[2J'; ${words.map((w) => `echo ${w}`).join('; ')}; touch ${marker}`);
  await page.keyboard.press('Enter');
  await expect.poll(() => existsSync(path.join(v.dir, marker)), { timeout: 5000 }).toBe(true);
}

/** Double-clicks the word at (`col`, `row`) of the xterm: x11vnc sends a mouse selection at once. */
async function selectWord(page: Page, p: Locator, v: Vnc, col: number, row: number): Promise<void> {
  const cell = xtermCell(v, col, row);
  const at = await panelPoint(p, cell.x, cell.y);
  await page.waitForTimeout(300);
  await page.mouse.dblclick(at.x, at.y);
}

/** A panel's toasts of `kind`. */
function toasts(p: Locator, kind: string): Locator {
  return p.locator(`[data-testid="app-toast"][data-kind="${kind}"]`);
}

test('the session menu sends Ctrl+Alt+Del, Win and Alt+Tab to a desktop, and pastes the local clipboard @app', async ({ page, context }) => {
  test.setTimeout(60_000);
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  const p = await openTab(page, desktop.target);
  const menu = p.getByTestId('app-session-menu');
  await expect(menu).toHaveAccessibleName('Session menu');
  await menu.click();
  const list = p.getByTestId('app-session-menu-list');
  await expect(list).toBeVisible();
  for (const [id, text] of [
    ['ctrl-alt-del', 'Send Ctrl+Alt+Del'],
    ['win', 'Send the Windows key'],
    ['alt-tab', 'Send Alt+Tab'],
    ['paste', 'Paste from this computer'],
    ['copy-link', 'Copy join link'],
  ] as const) {
    await expect(p.getByTestId(`app-session-menu-${id}`)).toHaveText(text);
  }
  // A vnc desktop has no sound: no Mute.
  await expect(p.getByTestId('app-session-menu-mute')).toHaveCount(0);
  await page.keyboard.press('Escape');

  // In a window at the screen's lower right, printing key events; the pointer over it.
  const xev = startXev(v, ['-geometry', '300x200+650+450', '-event', 'keyboard']);
  try {
    const over = await panelPoint(p, 800, 550);
    await page.mouse.click(over.x, over.y);
    await expect
      .poll(
        async () => {
          await page.keyboard.press('z');
          return keyEvents(xev.out()).includes('release z');
        },
        { timeout: 5000 },
      )
      .toBe(true);
    // The poll may have pressed z again before the first release came. Keys arrive in order, so
    // once a last key's release is the last event, every z before it has arrived too.
    await page.keyboard.press('x');
    await expect.poll(() => keyEvents(xev.out()).at(-1), { timeout: 3000 }).toBe('release x');
    let seen = keyEvents(xev.out()).length;
    const sends = async (item: string, events: string[]) => {
      await choose(p, item);
      await expect.poll(() => keyEvents(xev.out()).slice(seen), { timeout: 3000 }).toEqual(events);
      seen += events.length;
      // The focus returns to the element.
      await expect.poll(() => focused(page)).toBe('app-session-desktop');
    };
    await sends('ctrl-alt-del', ['press Control_L', 'press Alt_L', 'press Delete', 'release Delete', 'release Alt_L', 'release Control_L']);
    await sends('win', ['press Super_L', 'release Super_L']);
    await sends('alt-tab', ['press Alt_L', 'press Tab', 'release Tab', 'release Alt_L']);
  } finally {
    xev.child.kill();
  }
  expect((await panelStatus(p)).status).toBe('open');

  // Paste without the permission: a toast, and nothing reaches the X server.
  await clickXterm(page, p);
  const before = xGet(v);
  await choose(p, 'paste');
  await expect(toasts(p, 'paste')).toHaveText(/Blocked: the browser didn’t let the page read your clipboard/);
  await page.waitForTimeout(500);
  expect(xGet(v)).toBe(before);

  // With it: the local clipboard's text reaches the X server, and the xterm's line holds it.
  await grantClipboard(context, salsaUrl());
  const text = token('pastedbymenu');
  await setLocalClipboard(page, text);
  await clickXterm(page, p);
  // xterm types a paste once the selection's owner answers, so it goes to a `cat` already
  // running, and each Enter writes what has arrived so far.
  await typeKeys(page, 'cat > pasted.txt');
  await page.keyboard.press('Enter');
  await choose(p, 'paste');
  await expect.poll(() => xGet(v), { timeout: 5000 }).toBe(text);
  await expect.poll(() => focused(page)).toBe('app-session-desktop');
  const file = path.join(v.dir, 'pasted.txt');
  await expect
    .poll(
      async () => {
        await page.keyboard.press('Enter');
        return existsSync(file) ? readFileSync(file, 'utf8').trim() : null;
      },
      { timeout: 3000 },
    )
    .toBe(text);
  await page.keyboard.press('Control+D');
});

test("text the browser won't write to the clipboard shows a toast whose button copies it @app", async ({ page, context }) => {
  test.setTimeout(60_000);
  // No clipboard-write permission: headless Chromium refuses every write, as a browser does when
  // the page hasn't the person's activation.
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  const p = await openTab(page, desktop.target);
  const word = token('toasted');
  await showWords(page, p, v, [word]);
  const toast = toasts(p, 'clipboard');
  await expect(toast).toHaveCount(0);
  await selectWord(page, p, v, 3, 0);
  await expect(toast).toBeVisible({ timeout: 5000 });
  await expect(toast).toContainText('The browser didn’t let Salsa write to your clipboard');
  await expect(p.getByTestId('app-toasts').getByRole('status')).toHaveCount(1);
  const action = toast.getByTestId('app-toast-action');
  await expect(action).toHaveText('Copy it here');
  // The toast never takes the focus.
  expect(await page.evaluate(() => document.activeElement?.closest('.ds-toast') ?? null)).toBeNull();
  // The text is nowhere in the page's DOM: only in the toast's state.
  expect(await page.content()).not.toContain(word);
  // With the permission, the button writes the text in its click, and the toast hides.
  await grantClipboard(context, salsaUrl());
  await action.click();
  await expect(toast).toHaveCount(0);
  expect(await localClipboard(page)).toBe(word);

  // A refused text can be dismissed instead.
  await context.clearPermissions();
  const another = token('dismissed');
  await showWords(page, p, v, [another]);
  await page.waitForTimeout(600);
  await selectWord(page, p, v, 3, 0);
  await expect(toast).toBeVisible({ timeout: 5000 });
  await toast.getByTestId('app-toast-dismiss').click();
  await expect(toast).toHaveCount(0);
});

test('a blocked paste and a blocked link show as notices @app', async ({ page, context }) => {
  test.setTimeout(60_000);
  await grantClipboard(context, salsaUrl());
  desktop = await desktopFor(env('SALSA_E2E_STATE'), [], ['--clipboard', 'from-remote']);
  const v = desktop.vnc;
  const p = await openTab(page, desktop.target);
  const pasted = token('refused');
  await setLocalClipboard(page, pasted);
  await clickXterm(page, p);
  await choose(p, 'paste');
  const blocked = toasts(p, 'clipboard_to_remote');
  await expect(blocked).toHaveText(/Blocked: this target doesn’t accept pasted text/, { timeout: 5000 });
  expect(xGet(v)).not.toBe(pasted);
  expect(xGet(v, 'primary')).not.toBe(pasted);

  // A terminal's link with a disallowed scheme: removed, with its notice.
  await page.goto(appUrl('targets/dev-ssh'));
  const ssh = panel(page, 'dev-ssh');
  await panelOpen(ssh);
  const id = (await panelStatus(ssh)).session!;
  await expect.poll(() => sessionLines(page, id)).toContain(PROMPT);
  await panelElement(ssh).click();
  await page.keyboard.type("printf '\\e]8;;javascript:alert(1)\\e\\\\JS\\e]8;;\\e\\\\\\n'; echo LINK-$((1+1))");
  await page.keyboard.press('Enter');
  await expect.poll(() => sessionLines(page, id)).toMatch(/^LINK-2$/m);
  const link = toasts(ssh, 'hyperlink');
  await expect(link).toHaveText(/Removed a link with a disallowed scheme \(javascript\)/, { timeout: 5000 });
  // Without an action it hides after 5 s (the pointer and the focus being elsewhere).
  await page.mouse.move(5, 5);
  await expect(link).toHaveCount(0, { timeout: 8000 });
});

test("keyboard-interactive prompts show in the app's dialog, and their answers open the session @app", async ({ page }) => {
  // kbd-otp: the certificate, then a code (echoed) and a PIN (not).
  await page.goto(appUrl('targets/kbd-otp', authUrl()));
  const p = panel(page, 'kbd-otp');
  const dialog = page.getByTestId('app-prompt-dialog');
  await expect(dialog).toBeVisible({ timeout: 15_000 });
  expect(await dialog.evaluate((d) => d.matches(':modal'))).toBe(true);
  await expect(dialog).toHaveAccessibleName('kbd-otp asks:');
  await expect(dialog).toContainText("Salsa's test server asks for a code and a PIN.");
  await expect(p.getByTestId('app-session-status')).toHaveText('Waiting for your answer');
  await expect(page.getByTestId('app-tab-kbd-otp')).toHaveAccessibleName('kbd-otp, waiting for your answer');
  const input = (i: number) => dialog.getByTestId(`app-prompt-input-${i}`);
  await expect(input(0)).toHaveAccessibleName('Verification code:');
  await expect(input(1)).toHaveAccessibleName('PIN:');
  await expect(input(0)).toHaveAttribute('type', 'text');
  await expect(input(1)).toHaveAttribute('type', 'password');
  for (const i of [0, 1]) await expect(input(i)).toHaveAttribute('autocomplete', 'off');
  await expect(input(0)).toBeFocused();
  // Enter moves to the next field, and in the last submits.
  await page.keyboard.type(OTP_CODE);
  await page.keyboard.press('Enter');
  await expect(input(1)).toBeFocused();
  await page.keyboard.type(OTP_PIN);
  await page.keyboard.press('Enter');
  await expect(dialog).toBeHidden();
  await panelOpen(p);
  await expect(page.getByTestId('app-tab-kbd-otp')).toHaveAccessibleName('kbd-otp');
  // Nothing typed is left in the page.
  const html = await page.content();
  expect(html).not.toContain(OTP_CODE);
  expect(html).not.toContain(OTP_PIN);

  // kbd-two: two rounds, each with its own answers.
  await page.goto(appUrl('targets/kbd-two', authUrl()));
  const two = panel(page, 'kbd-two');
  await expect(dialog).toBeVisible({ timeout: 15_000 });
  await expect(input(0)).toHaveAccessibleName('First:');
  await expect(input(0)).toHaveAttribute('type', 'password');
  await input(0).fill(TWO_FIRST);
  await page.getByTestId('app-prompt-submit').click();
  await expect(input(0)).toHaveAccessibleName('Second:');
  await expect(input(0)).toHaveAttribute('type', 'text');
  await expect(input(0)).toHaveValue('');
  await expect(input(0)).toBeFocused();
  await page.keyboard.type(TWO_SECOND);
  await page.keyboard.press('Enter');
  await panelOpen(two);
  await expect(dialog).toBeHidden();

  // Cancel closes the session and its tab, as Close does.
  await page.goto(appUrl('targets/kbd-otp', authUrl()));
  await expect(dialog).toBeVisible({ timeout: 15_000 });
  await input(0).fill('half-typed');
  await page.getByTestId('app-prompt-cancel').click();
  await expect(dialog).toBeHidden();
  await expect(page.getByTestId('app-tab-kbd-otp')).toHaveCount(0);
  await expect(page.getByTestId('app-home')).toBeVisible();
  await expect(page.getByTestId('salsa-targets-search')).toBeFocused();
});

test('the details show the transport, the egress, the display, the keyboard and the sound, and Mute silences it @app', async ({ page }) => {
  test.setTimeout(90_000);
  const d = await rdpDesktopFor(env('SALSA_E2E_STATE'), ['--audio']);
  desktop = d;
  const p = await openTab(page, d.target);
  tone = playTone(d.vnc, ['--hz', '1000', '--ms', '40000']);
  // Details is the Session menu's: a checkbox item, which shows the panel over the
  // screen's corner.
  const toggle = p.getByTestId('app-session-details');
  const details = p.getByTestId('app-session-details-panel');
  await expect(toggle).toHaveAttribute('role', 'menuitemcheckbox');
  await expect(toggle).toHaveAttribute('aria-checked', 'false');
  await expect(details).toBeHidden();
  await p.getByTestId('app-session-menu').click();
  await toggle.click();
  await expect(toggle).toHaveAttribute('aria-checked', 'true');
  await expect(details).toBeVisible();
  const value = (key: string) => p.getByTestId(`app-details-${key}`);
  await expect(value('session')).toHaveText((await panelStatus(p)).session!);
  await expect(value('role')).toHaveText('In control');
  await expect(value('transport')).toHaveText('WebTransport');
  await expect(value('egress')).toHaveText('Passthrough', { timeout: 10_000 });
  await expect(value('display')).toHaveText(/^\d+ × \d+( at \d+%)?$/);
  // Headless Chromium detects no layout (README §11): translated.
  await expect(value('keyboard')).toHaveText('Translated');
  // The sound: playing, or held by the browser until a click into the desktop.
  await expect(value('sound')).toHaveText(/^(Playing|Click the desktop to play)$/, { timeout: 10_000 });
  if ((await value('sound').textContent()) === 'Click the desktop to play') await panelElement(p).click();
  await expect(value('sound')).toHaveText('Playing', { timeout: 10_000 });

  // Mute, a checkbox of the menu: this session's sound alone.
  await p.getByTestId('app-session-menu').click();
  const mute = p.getByTestId('app-session-menu-mute');
  await expect(mute).toHaveAttribute('role', 'menuitemcheckbox');
  await expect(mute).toHaveAttribute('aria-checked', 'false');
  await mute.click();
  await expect(value('sound')).toHaveText('Muted');
  await expect.poll(() => focused(page)).toBe('app-session-desktop');
  await expect(panelElement(p)).toHaveAttribute('muted', '');
  await p.getByTestId('app-session-menu').click();
  await expect(mute).toHaveAttribute('aria-checked', 'true');
  await mute.click();
  await expect(value('sound')).toHaveText('Playing');
});

test("screen-reader mode mirrors the terminal's rows and announces new output @app", async ({ page }) => {
  const p = await openTab(page, 'dev-ssh');
  const id = (await panelStatus(p)).session!;
  await expect.poll(() => sessionLines(page, id)).toContain(PROMPT);
  const mirror = () => p.getByTestId('sr-rows').getByRole('listitem').allTextContents();
  const said = () => p.getByTestId('sr-live').locator('p').allTextContents();
  // Off until it is turned on.
  await expect(p.getByTestId('sr-rows')).toHaveCount(0);
  await p.getByTestId('app-session-menu').click();
  const item = p.getByTestId('app-session-menu-screen-reader');
  await expect(item).toHaveAttribute('role', 'menuitemcheckbox');
  await expect(item).toHaveAttribute('aria-checked', 'false');
  await item.click();
  await expect.poll(() => focused(page)).toBe('app-session-terminal');
  await expect(p.getByTestId('sr-live')).toHaveAttribute('aria-live', 'polite');

  // The mirror: the terminal's rows, as the gateway has them.
  await page.keyboard.type('echo mirror-$((6*7)); seq 1 3');
  await page.keyboard.press('Enter');
  const trim = (rows: string[]) => {
    const lines = rows.map((r) => r.trimEnd());
    while (lines.length > 0 && lines.at(-1) === '') lines.pop();
    return JSON.stringify(lines);
  };
  // The gateway has the command's whole output, through the prompt after it, before its rows are
  // the mirror's expectation: `seq`'s lines can reach it in a later chunk than mirror-42's.
  await expect
    .poll(async () => trim((await sessionLines(page, id)).split('\n')))
    .toContain(JSON.stringify(['mirror-42', '1', '2', '3', PROMPT]).slice(1));
  await expect.poll(async () => trim(await mirror())).toBe(trim((await sessionLines(page, id)).split('\n')));
  expect(await mirror()).toContain('mirror-42');
  // Its output is announced (within the reader's 100 ms), before anything more is typed: an
  // announcement covers what changed since the last, and typed text is left out only at its start.
  await expect.poll(async () => (await said()).join('\n')).toContain('mirror-42');

  // The live region announces new output once, and not the typed command.
  await page.keyboard.type('echo salsa-$((6*7))');
  await page.keyboard.press('Enter');
  await expect.poll(async () => (await said()).join('\n')).toContain('salsa-42');
  await page.waitForTimeout(500);
  const all = await said();
  expect(all.join('\n').split('salsa-42').length - 1, JSON.stringify(all)).toBe(1);
  expect(all.filter((a) => a.includes('echo salsa-')), JSON.stringify(all)).toEqual([]);
  await p.getByTestId('app-session-menu').click();
  await expect(item).toHaveAttribute('aria-checked', 'true');
  await page.keyboard.press('Escape');
});

test('input paused while the recording is behind is said in the session @app', async ({ page }) => {
  // pw-vault on the auth server, which records fail_closed with freeze_after_s = 5.
  const p = await openTab(page, 'pw-vault', authUrl());
  const id = (await panelStatus(p)).session!;
  const lines = async () => {
    const response = await page.request.get(`${authUrl()}/api/dev/sessions/${id}/snapshot`);
    return response.ok() ? ((await response.json()) as { lines: string[] }).lines.join('\n') : '';
  };
  await expect.poll(lines).toContain(PROMPT);
  const stall = async (stalled: boolean) => {
    const response = await page.request.post(`${authUrl()}/api/dev/sessions/${id}/spool`, { data: { stall: stalled } });
    expect(response.status()).toBe(200);
  };
  const paused = p.getByTestId('app-session-recording');
  await expect(paused).toBeHidden();
  await expect(paused).toHaveAttribute('role', 'status');

  // The spool stalls and output goes on: the recording falls behind, and input pauses.
  await stall(true);
  await panelElement(p).click();
  await page.keyboard.type('echo STALLED-$((6*7))');
  await page.keyboard.press('Enter');
  await expect.poll(lines).toMatch(/^STALLED-42$/m);
  await expect(paused).toBeVisible({ timeout: 8000 });
  await expect(paused).toHaveText('Input is paused: this session’s recording is behind. What you type is ignored until it catches up.');
  await page.keyboard.type('echo NEVER-$((1+1))');
  await page.keyboard.press('Enter');
  await page.waitForTimeout(700);

  // The stall ends: the line goes, and a toast says input resumed.
  await stall(false);
  await expect(paused).toBeHidden({ timeout: 3000 });
  await expect(toasts(p, 'recording')).toHaveText(/Input resumed: the recording caught up/);
  await page.keyboard.type('echo AFTER-$((2+3))');
  await page.keyboard.press('Enter');
  await expect.poll(lines).toMatch(/^AFTER-5$/m);
  expect(await lines()).not.toContain('NEVER');
});

test('a session reopened after one that ended with its input paused doesn’t say it is paused @app', async ({ page }) => {
  // pw-vault on the auth server, as above: its recording falls behind, and input pauses.
  const p = await openTab(page, 'pw-vault', authUrl());
  const id = (await panelStatus(p)).session!;
  const lines = async (session: string) => {
    const response = await page.request.get(`${authUrl()}/api/dev/sessions/${session}/snapshot`);
    return response.ok() ? ((await response.json()) as { lines: string[] }).lines.join('\n') : '';
  };
  await expect.poll(() => lines(id)).toContain(PROMPT);
  expect((await page.request.post(`${authUrl()}/api/dev/sessions/${id}/spool`, { data: { stall: true } })).status()).toBe(200);
  await panelElement(p).click();
  await page.keyboard.type('echo STALLED-$((6*7))');
  await page.keyboard.press('Enter');
  const paused = p.getByTestId('app-session-recording');
  await expect(paused).toBeVisible({ timeout: 8000 });

  // The session ends while it is paused (an admin ends it), and says nothing more of its input.
  expect((await pageApi(page, 'POST', `/admin/live-sessions/${id}/end`)).status).toBe(204);
  const reopen = p.getByRole('button', { name: 'Reopen' });
  await expect(reopen).toBeVisible({ timeout: 15_000 });
  await expect(paused).toBeHidden();

  // Reopen starts a session of its own, whose recording isn't behind: no line, and it types.
  await reopen.click();
  await panelOpen(p, 30_000);
  const reopened = (await panelStatus(p)).session!;
  expect(reopened).not.toBe(id);
  await expect(paused).toBeHidden();
  await expect.poll(() => lines(reopened)).toContain(PROMPT);
  await panelElement(p).click();
  await page.keyboard.type('echo REOPENED-$((4+4))');
  await page.keyboard.press('Enter');
  await expect.poll(() => lines(reopened)).toMatch(/^REOPENED-8$/m);
  await expect(paused).toBeHidden();
});

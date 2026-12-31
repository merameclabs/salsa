// The user's guide and the administrator's guide, walked as they say, on a
// server of the walk's own (app-guide-helpers.ts): the admin from first run to a target, a provider
// and a person with a role (docs/guides/admin.md); the person signing in, opening a terminal,
// playing its recording, directing an agent on a desktop, confirming its held action, taking over
// and handing back, and adding a passkey (docs/guides/user.md). Each guide's picture is taken at its
// moment here (guideShot), and fails the test when the committed one is stale.

import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { crc32, deflateSync } from 'node:zlib';

import { type Browser, type Page, expect, test } from '@playwright/test';

import { PROMPT, hookOf, idpSignIn, panel, playerHook, panelDrawn, panelOpen, panelPoint, screenText, typeLine } from './app-helpers.ts';
import { field, fill, save } from './app-admin-helpers.ts';
import { type GuideServer, startGuideServer } from './app-guide-helpers.ts';
import { type Vendor, startVendor, vendorRequests } from './app-runs-helpers.ts';
import { type Vnc, fileHolds, typeKeys, xtermCell } from './desktop-helpers.ts';
import { desktopRgb } from './desktop-app-helpers.ts';
import type { CanvasRgb } from '../../packages/client/src/display/protocol.ts';
import { type Box, GUIDE_IMAGES, type Picture, WINDOW, decodePng, guideShot, movedStale, renameIsStale, stale, writeGuideShot } from './embed-shots.ts';
import { addVirtualAuthenticator } from './helpers.ts';

/** The guides' pictures are of this window. */
const VIEWPORT = { width: 1280, height: 960 };

let server: GuideServer | null = null;
let vendor: Vendor | null = null;
let scratch: string | null = null;
test.afterEach(async () => {
  vendor?.stop();
  await server?.stop();
  if (scratch !== null) rmSync(scratch, { recursive: true, force: true });
  server = null;
  vendor = null;
  scratch = null;
});

/** A page of a new browser, with a virtual authenticator, at the guides' size. */
async function newBrowserPage(browser: Browser): Promise<Page> {
  const context = await browser.newContext({ ignoreHTTPSErrors: true, viewport: VIEWPORT });
  const page = await context.newPage();
  await addVirtualAuthenticator(page);
  return page;
}

/** Nothing has the focus, so no focus ring is in a picture; and the pointer is in the page's
 * corner, so nothing is drawn as under it (a field's border, where the last click was and what a
 * resize since has put there). */
async function blurred(page: Page): Promise<void> {
  await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
  await page.mouse.move(0, 0);
}

/** Waits until the session `which` shows, on row `row` of the testenv's xterm, the shell's
 * prompt and the cursor after it: a desktop's text can't be read, so its pixels are counted. */
async function promptShown(page: Page, which: string, v: Vnc, row: number): Promise<void> {
  const prompt = 'salsa-test$ '.length;
  const [first, cursor, below] = [xtermCell(v, 0, row), xtermCell(v, prompt, row), xtermCell(v, prompt, row + 1)];
  const half = (below.y - cursor.y) / 2;
  const dark = (shown: CanvasRgb, x0: number, x1: number) => {
    if (shown === null) return 0;
    const rgb = Buffer.from(shown.rgb, 'base64');
    let n = 0;
    for (let y = Math.round(cursor.y - half); y < Math.round(cursor.y + half); y++) {
      for (let x = x0; x < x1; x++) {
        const o = (y * shown.width + x) * 3;
        if (rgb[o]! + rgb[o + 1]! + rgb[o + 2]! < 3 * 96) n++;
      }
    }
    return n / ((x1 - x0) * 2 * half);
  };
  const cell = cursor.x - xtermCell(v, prompt - 1, row).x;
  await expect
    .poll(
      async () => {
        const shown = await desktopRgb(page, which);
        // Text is a few dark pixels of its cells; the cursor's block, most of its cell.
        const text = dark(shown, Math.round(first.x - cell / 2), Math.round(cursor.x - cell / 2));
        const block = dark(shown, Math.round(cursor.x - cell / 2 + 1), Math.round(cursor.x + cell / 2 - 1));
        return text > 0.05 && block > 0.5;
      },
      { timeout: 10_000 },
    )
    .toBe(true);
}

/** The box, in the page's pixels, of the cell the shown terminal's cursor is in. */
async function cursorCell(page: Page): Promise<Box> {
  const hook = hookOf(page);
  const { cursor } = await hook.terminalSnapshot();
  const [a, b] = [await hook.cellCenter(cursor.x, cursor.y), await hook.cellCenter(cursor.x + 1, cursor.y + 1)];
  const [width, height] = [b.x - a.x, b.y - a.y];
  return { x: Math.floor(a.x - width / 2), y: Math.floor(a.y - height / 2), width: Math.ceil(width) + 1, height: Math.ceil(height) + 1 };
}

test('the guides walked: an admin sets up a new server from first run, and a person uses it @app', async ({ browser }) => {
  test.setTimeout(300_000);
  server = await startGuideServer();
  const s = server;
  scratch = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-guide-'));
  const thought = path.join(scratch, 'go');
  // The model's second answer (the end) waits until the person has taken over and handed back.
  vendor = await startVendor(undefined, [`1:${thought}`]);
  const admin = await newBrowserPage(browser);
  const person = await newBrowserPage(browser);

  await test.step("the administrator's guide: first run", async () => {
    await admin.goto(s.link);
    await expect(admin.getByTestId('app-first-run')).toBeVisible();
    await admin.getByTestId('app-first-run-email').fill('root@example.test');
    await admin.getByTestId('app-first-run-name').fill('Robin Root');
    await blurred(admin);
    // The link's code isn't a field: nothing on the card changes from one server to the next.
    await expect(admin.getByTestId('app-first-run-code')).toHaveCount(0);
    const firstRun = {};
    await guideShot(admin, 'admin-first-run.png', firstRun);
    await renameIsStale(admin, admin.getByTestId('app-first-run-submit'), 'Make a passkey and continue', firstRun);
    await renameIsStale(admin, admin.getByRole('heading', { level: 1 }), 'Set up your Salsa', firstRun);
    const intro = 'You’re this server’s first admin. Your device keeps a passkey for you: it signs you in, with no password.';
    await renameIsStale(admin, admin.getByText(/^You’re this server’s first admin/), intro, firstRun);
    await admin.getByTestId('app-first-run-submit').click();
    await expect(admin.getByTestId('app-user-menu')).toHaveText('root@example.test');
    await expect(admin.getByTestId('app-checklist-provider')).toHaveAttribute('data-done', 'false');
    await expect(admin.getByTestId('app-checklist-target')).toHaveAttribute('data-done', 'false');
    await guideShot(admin, 'admin-checklist.png');
    await renameIsStale(admin, admin.getByTestId('app-nav-users'), 'People');
    // A letter.
    await renameIsStale(admin, admin.getByTestId('app-nav-users'), 'User');
  });

  await test.step("the administrator's guide: a terminal and a desktop for the role ops", async () => {
    await admin.getByTestId('app-checklist-target-link').click();
    await expect(admin.getByTestId('app-admin-target-new')).toBeVisible();
    await fill(admin, 'name', 'web-1');
    await expect(field(admin, 'kind-ssh')).toBeChecked();
    await fill(admin, 'address.host', '127.0.0.1');
    await fill(admin, 'address.port', String(s.sshd.port));
    await fill(admin, 'user', s.sshd.user);
    await fill(admin, 'host_trust.sha256', s.sshd.host_key_sha256);
    await fill(admin, 'roles', 'ops');
    await blurred(admin);
    await guideShot(admin.getByTestId('app-admin-target-new'), 'admin-new-target.png', {
      // The sshd's port, user and key, and in the host's set-up (open until a test passes) this
      // server's own CA, made at its first start: its key and its fingerprint.
      volatile: [
        field(admin, 'address.port'),
        field(admin, 'user'),
        field(admin, 'host_trust.sha256'),
        admin.getByTestId('admin-ssh-setup-key'),
        admin.getByTestId('admin-ssh-setup-fingerprint'),
      ],
    });
    await save(admin, 'web-1');

    await admin.getByTestId('app-admin-add').click();
    await fill(admin, 'name', 'desk-1');
    await admin.getByTestId('admin-field-kind-vnc').check();
    await fill(admin, 'address.host', '127.0.0.1');
    await fill(admin, 'address.port', String(s.vnc.port));
    await fill(admin, 'roles', 'ops');
    await fill(admin, 'tags', 'prod');
    await save(admin, 'desk-1');
  });

  await test.step("the administrator's guide: an LLM provider for ops", async () => {
    await admin.getByTestId('app-nav-agents').click();
    await admin.getByTestId('app-agents-nav-providers').click();
    await admin.getByTestId('app-providers-add').click();
    const dialog = admin.getByTestId('app-providers-edit-dialog');
    await dialog.getByTestId('app-providers-edit-more-summary').click();
    await expect(dialog.getByTestId('app-providers-edit-name')).toHaveValue('claude');
    await dialog.getByTestId('app-providers-edit-url').fill(`http://127.0.0.1:${vendor!.port}`);
    await dialog.getByTestId('app-providers-edit-roles').fill('ops');
    await dialog.getByTestId('app-providers-edit-key').fill(vendor!.key);
    // The dialog is taller than the guides' window, and scrolls in it: a taller window shows the
    // whole of it, from its heading to Set up.
    await admin.setViewportSize({ width: VIEWPORT.width, height: 1200 });
    await blurred(admin);
    // The dialog slides in as it opens, and this walk fills it in before it has come to rest: a
    // picture taken on the way has it between two rows of pixels, its lines a shade lighter.
    await dialog.evaluate((d) => Promise.all(d.getAnimations({ subtree: true }).map((a) => a.finished)));
    await guideShot(dialog, 'admin-provider.png', { volatile: [dialog.getByTestId('app-providers-edit-url')] });
    await admin.setViewportSize(VIEWPORT);
    await dialog.getByTestId('app-providers-save').click();
    await expect(admin.getByTestId('app-providers-status')).toHaveText('claude is set up.');
  });

  await test.step("the user's guide: signing in, with nothing to open yet", async () => {
    await person.goto(`${s.url}/app/`);
    await expect(person.getByTestId('app-sign-in')).toBeVisible();
    // Its ways to sign in, once the page has read which the server has.
    await expect(person.getByTestId('app-sign-in-oidc')).toBeVisible();
    await expect(person.getByTestId('app-sign-in-passkey')).toBeVisible();
    await guideShot(person, 'user-sign-in.png');
    await person.getByTestId('app-sign-in-oidc').click();
    await idpSignIn(person, 'alice@example.test');
    await expect(person.getByTestId('app-user-menu')).toHaveText('alice@example.test');
    await expect(person.getByTestId('app-home')).toContainText('You have no targets yet');
  });

  await test.step("the administrator's guide: the person's role", async () => {
    await admin.getByTestId('app-nav-users').click();
    const row = admin.getByTestId('app-admin-users-table').locator('tr', { hasText: 'alice@example.test' });
    await row.getByRole('link').click();
    await expect(admin.getByTestId('app-admin-user-form')).toBeVisible();
    await admin.getByTestId('app-admin-user-roles').fill('ops');
    await admin.getByTestId('app-admin-user-save').click();
    await expect(admin.getByTestId('app-admin-user-status')).toHaveText('Saved');
    await blurred(admin);
    const details = admin.getByTestId('app-admin-user-details');
    await guideShot(admin, 'admin-user.png', {
      // The identity provider's address (its port), and the times.
      volatile: [details.locator('dd').nth(1), details.locator('dd').nth(3), details.locator('dd').nth(4)],
    });
  });

  await test.step("the user's guide: home, and a terminal", async () => {
    await person.reload();
    await expect(person.getByTestId('salsa-target-web-1')).toBeVisible();
    await expect(person.getByTestId('salsa-target-desk-1')).toBeVisible();
    await blurred(person);
    await guideShot(person, 'user-home.png');
    await person.getByTestId('salsa-target-web-1').click();
    const p = panel(person, 'web-1');
    await panelOpen(p);
    // The first session says the escape chord once, as a toast: read, and dismissed.
    const hint = p.getByTestId('app-session-tip');
    await expect(hint).toContainText('leaves the session');
    await hint.getByTestId('app-session-tip-dismiss').click();
    await expect(hint).toHaveCount(0);
    await expect.poll(() => screenText(person)).toContain(PROMPT);
    await typeLine(person, "printf 'Hello from %s\\n' Salsa");
    // The prompt after the output is the last thing the shell prints.
    await expect.poll(() => screenText(person)).toMatch(/Hello from Salsa\nsalsa-test\$\s*$/);
    await p.getByTestId('app-session-menu').click();
    await expect(p.getByTestId('app-session-menu-list')).toBeVisible();
    // The cursor blinks: a picture has its block or not, by when it is taken.
    await guideShot(person, 'user-terminal.png', { volatile: [await cursorCell(person)] });
    await person.keyboard.press('Escape');
  });

  await test.step("the administrator's guide: the live sessions", async () => {
    await admin.getByTestId('app-nav-live').click();
    // The cards, the list's default.
    const card = admin.getByTestId('app-live-card');
    await expect(card).toHaveCount(1);
    await expect(card).toContainText('web-1');
    await expect(admin.getByTestId('app-live-thumb-text')).toContainText('Hello from Salsa', { timeout: 15_000 });
    await blurred(admin);
    // Since when ("5 seconds ago") is the moment's: masked. It moves nothing else, on a line of
    // its own. (A terminal's screen is its text as it is now, and carries no age.)
    await guideShot(admin, 'admin-live.png', {
      volatile: [card.locator('.live-card-since')],
    });
  });

  await test.step("the administrator's guide: the audit log, found by a family as it says", async () => {
    await admin.getByTestId('app-nav-audit').click();
    await expect(admin.getByTestId('app-audit-table')).toBeVisible();
    // "What (an action such as `session.ended`, or a family such as `session`)".
    await admin.getByTestId('app-audit-action').fill('session');
    await admin.getByTestId('app-audit-find').click();
    await expect(admin.getByTestId('app-audit-action-cell').first()).toBeVisible();
    // Each shows its phrase, and keeps its name.
    const actions = await admin.getByTestId('app-audit-action-cell').evaluateAll((cells) => cells.map((c) => (c as HTMLElement).dataset.action ?? ''));
    expect(actions).toContain('session.opened');
    for (const action of actions) expect(action).toMatch(/^session\./);
  });

  await test.step("the user's guide: the terminal's recording, played", async () => {
    await panel(person, 'web-1').getByTestId('app-session-menu').click();
    await panel(person, 'web-1').getByTestId('app-session-close').click();
    await person.getByTestId('app-nav-recordings').click();
    const link = person.getByTestId('salsa-recordings-table').locator('a[data-testid^="salsa-recording-"]');
    await expect(link).toHaveCount(1);
    await link.click();
    await expect(person.getByTestId('app-player-state')).toHaveText('Ready', { timeout: 15_000 });
    await person.getByTestId('app-player-speed').selectOption('16');
    await person.getByTestId('app-player-toggle').click();
    await expect(person.getByTestId('app-player-state')).toHaveText('Ended', { timeout: 30_000 });
    await expect.poll(() => playerHook(person).playerText()).toContain('Hello from Salsa');
    await blurred(person);
    await guideShot(person, 'user-recording.png', {
      // The clocks, and the seek bar's thumb at the end, a pixel either way.
      volatile: [
        person.getByRole('heading', { level: 1 }),
        person.getByTestId('app-recording-details'),
        // Whether the server has anchored its segments yet, which it does on its own clock.
        { row: person.getByTestId('app-recording-verification') },
        person.getByTestId('app-player-time'),
        person.getByTestId('app-player-seek'),
      ],
    });
  });

  await test.step("the user's guide: an agent on a desktop, its held action confirmed", async () => {
    await person.getByTestId('app-nav-targets').click();
    await person.getByTestId('salsa-target-desk-1').click();
    const p = panel(person, 'desk-1');
    await panelOpen(p);
    await p.getByTestId('app-session-agent').click();
    const agent = p.getByTestId('app-agent-panel');
    await agent.getByTestId('salsa-agent-task').fill('Type salsa in the window');
    await agent.getByTestId('salsa-agent-start').click();
    await expect(agent.getByTestId('salsa-agent-status')).toHaveText('Waiting for you to confirm an action.', { timeout: 30_000 });
    // The banner's Inbox counts the action held for the person, and Runs the run that needs them:
    // their poller reads both on its own clock, so the picture waits for them.
    await expect(person.getByTestId('app-nav-inbox-badge')).toHaveText('1', { timeout: 15_000 });
    await expect(person.getByTestId('app-nav-runs-badge')).toHaveText('1');
    // The toolbar's Ask shows once the server says the policy allows it.
    await expect(p.getByTestId('app-session-ask')).toBeVisible();
    await blurred(person);
    await guideShot(person, 'user-agent.png', { volatile: [agent.getByTestId('salsa-agent-step-session')] });
    await agent.getByTestId('salsa-agent-confirm').click();
    await expect(agent.getByTestId('salsa-agent-step-decided')).toHaveText('You confirmed it.', { timeout: 30_000 });
    // The banner's Inbox no longer counts it (the decision reads what waits again): the pictures
    // after this one show no count.
    await expect(person.getByTestId('app-nav-inbox-badge')).toHaveText('', { timeout: 15_000 });
    // The model has the screen after its action, and thinks (until `thought`).
    await expect.poll(() => vendorRequests(vendor!).length, { timeout: 30_000 }).toBe(2);
  });

  await test.step("the user's guide: taking over from the agent, and handing back", async () => {
    const p = panel(person, 'desk-1');
    const agent = p.getByTestId('app-agent-panel');
    const handle = (await agent.getByTestId('salsa-agent-step-session').locator('.text').textContent()) ?? '';
    await agent.getByTestId('salsa-agent-pause').click();
    await expect(agent.getByTestId('salsa-agent-status')).toHaveText('Paused.');
    await agent.getByTestId('salsa-agent-take-over').click();
    const w = panel(person, `join.${handle}`);
    await panelOpen(w);
    await expect(w.getByTestId('app-lease-state')).toHaveText('You’re in control.', { timeout: 15_000 });
    // The desktop takes no click or key before its first picture (typed
    // before it, the click and the keys went nowhere, and mine.txt never came).
    await panelDrawn(w);
    const at = await panelPoint(w, 200, 100);
    await person.mouse.click(at.x, at.y);
    await typeKeys(person, 'echo mine > mine.txt');
    await person.keyboard.press('Enter');
    await fileHolds(s.vnc, 'mine.txt', 'mine', 10_000);
    // The shell's next prompt, which it prints after the file, on the screen the page shows.
    await promptShown(person, `app-panel-join.${handle}`, s.vnc, 1);
    // Runs counts the run whose desktop the person holds, on its poller's clock: the picture
    // waits for it.
    await expect(person.getByTestId('app-nav-runs-badge')).toHaveText('1', { timeout: 15_000 });
    await blurred(person);
    // The session's handle, in the rows of its heading and its tab list (its width moves the tab's
    // underline, which is its wrapper's border, under the tab's own box); and the desktop, a video whose edges vary a pixel with the encoder's passes (the
    // xterm's right edge, grey or not from one run to the next).
    await guideShot(person, 'user-take-over.png', {
      volatile: [
        { row: person.getByRole('heading', { level: 1 }) },
        { row: person.getByTestId('app-tabs') },
        w.getByTestId('app-session-desktop'),
      ],
    });
    await w.getByTestId('app-lease-hand-back').click();
    await expect(w.getByTestId('app-lease-state')).toHaveText('The agent is in control.');
    writeFileSync(thought, '');
    await person.getByTestId('app-tab-desk-1').click();
    await expect(agent.getByTestId('salsa-agent-status')).toHaveText('Done.', { timeout: 30_000 });
  });

  await test.step("the user's guide: a passkey, and signing in with it", async () => {
    await person.getByTestId('app-user-menu').click();
    await person.getByTestId('app-menu-preferences').click();
    await expect(person.getByTestId('app-prefs-form')).toBeVisible();
    await person.getByTestId('app-passkey-add').click();
    await expect(person.getByTestId('app-passkeys-status')).toHaveText('Added a passkey.');
    await blurred(person);
    await guideShot(person.getByTestId('app-prefs-passkeys'), 'user-passkeys.png', { volatile: [person.getByTestId('app-passkeys-list')] });
    await person.getByTestId('app-user-menu').click();
    await person.getByTestId('app-menu-sign-out').click();
    await person.getByTestId('app-sign-in-passkey').click();
    await expect(person.getByTestId('app-user-menu')).toHaveText('alice@example.test');
  });

  await admin.context().close();
  await person.context().close();
});

test("a guide's picture is stale when what the app shows has changed, and not for a pixel here and there @app", () => {
  const picture = decodePng(readFileSync(path.join(GUIDE_IMAGES, 'user-home.png')));
  const changed = (at: (x: number, y: number) => boolean) => {
    const rgba = Uint8Array.from(picture.rgba);
    for (let y = 0; y < picture.height; y++) {
      for (let x = 0; x < picture.width; x++) {
        const o = (y * picture.width + x) * 4;
        if (at(x, y)) rgba[o] = rgba[o]! ^ 0xff;
      }
    }
    return { ...picture, rgba };
  };
  expect(stale(picture, picture)).toBeNull();
  // An edge antialiased otherwise: a pixel in every square.
  expect(stale(picture, changed((x, y) => x % WINDOW === 3 && y % WINDOW === 0))).toBeNull();
  // A word: half the pixels of a box a word's size. And a letter's worth: a 5×4 box.
  expect(stale(picture, changed((x, y) => x >= 40 && x < 110 && y >= 10 && y < 26 && (x + y) % 2 === 0))).toMatch(/^\d+ of the 16×16 pixels at x \d+, y \d+ differ/);
  expect(stale(picture, changed((x, y) => x >= 600 && x < 605 && y >= 500 && y < 504))).toMatch(/at x 5\d\d, y [45]\d\d differ/);
  // Unless it is a part the test said changes from run to run.
  expect(stale(picture, changed((x, y) => x >= 40 && x < 110 && y >= 10 && y < 26), [{ x: 40, y: 10, width: 70, height: 16 }])).toBeNull();
  // A shift of colour, spread too thin for any square: a pixel in sixteen, everywhere.
  expect(stale(picture, changed((x, y) => x % 4 === 0 && y % 4 === 0))).toMatch(/% of its pixels differ/);
  // Another size.
  const other = decodePng(readFileSync(path.join(GUIDE_IMAGES, 'admin-provider.png')));
  expect(stale(picture, other)).toMatch(/^it is \d+×\d+, and the app now shows/);
});

/** `p` as an RGBA PNG, unfiltered: a picture a run could have taken. */
function encodePng(p: Picture): Buffer {
  const chunk = (kind: string, body: Buffer) => {
    const head = Buffer.alloc(8);
    head.writeUInt32BE(body.length, 0);
    head.write(kind, 4, 'latin1');
    const crc = Buffer.alloc(4);
    crc.writeUInt32BE(crc32(Buffer.concat([head.subarray(4), body])), 0);
    return Buffer.concat([head, body, crc]);
  };
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(p.width, 0);
  ihdr.writeUInt32BE(p.height, 4);
  ihdr.set([8, 6, 0, 0, 0], 8);
  const raw = Buffer.alloc(p.height * (p.width * 4 + 1));
  for (let y = 0; y < p.height; y++) raw.set(p.rgba.subarray(y * p.width * 4, (y + 1) * p.width * 4), y * (p.width * 4 + 1) + 1);
  return Buffer.concat([Buffer.from('89504e470d0a1a0a', 'hex'), chunk('IHDR', ihdr), chunk('IDAT', deflateSync(raw)), chunk('IEND', Buffer.alloc(0))]);
}

test('just guide-shots keeps a picture that differs by noise byte for byte, and writes one that is missing or stale @app', () => {
  const committed = readFileSync(path.join(GUIDE_IMAGES, 'user-home.png'));
  const picture = decodePng(committed);
  const changed = (at: (x: number, y: number) => boolean) => {
    const rgba = Uint8Array.from(picture.rgba);
    for (let y = 0; y < picture.height; y++) {
      for (let x = 0; x < picture.width; x++) {
        const o = (y * picture.width + x) * 4;
        if (at(x, y)) rgba[o] = rgba[o]! ^ 0xff;
      }
    }
    return encodePng({ ...picture, rgba });
  };
  const dir = mkdtempSync(path.join(tmpdir(), 'guide-shots-'));
  try {
    const file = path.join(dir, 'user-home.png');
    writeFileSync(file, committed);
    // The noise of a run: an edge antialiased otherwise, a pixel in every square. Kept as it was.
    const noisy = changed((x, y) => x % WINDOW === 3 && y % WINDOW === 0);
    expect(noisy.equals(committed)).toBe(false);
    const kept = writeGuideShot(dir, 'user-home.png', noisy, { masked: [] });
    expect(kept.written).toBe(false);
    expect(kept.line).toMatch(/^user-home\.png kept \(\d+ of \d+ pixels differ/);
    expect(readFileSync(file).equals(committed)).toBe(true);
    // The same picture: kept.
    expect(writeGuideShot(dir, 'user-home.png', committed, { masked: [] }).written).toBe(false);
    // A word renamed (a box a word's size, half its pixels): written.
    const renamed = changed((x, y) => x >= 40 && x < 110 && y >= 10 && y < 26 && (x + y) % 2 === 0);
    const wrote = writeGuideShot(dir, 'user-home.png', renamed, { masked: [] });
    expect(wrote).toEqual({ written: true, line: expect.stringMatching(/^user-home\.png written: \d+ of the 16×16 pixels at x \d+, y \d+ differ/) });
    expect(readFileSync(file).equals(renamed)).toBe(true);
    // Unless the word is a part the test said changes from run to run.
    writeFileSync(file, committed);
    expect(writeGuideShot(dir, 'user-home.png', renamed, { masked: [{ x: 40, y: 10, width: 70, height: 16 }] }).written).toBe(false);
    expect(readFileSync(file).equals(committed)).toBe(true);
    // Another size: written.
    const other = readFileSync(path.join(GUIDE_IMAGES, 'admin-provider.png'));
    expect(writeGuideShot(dir, 'user-home.png', other, { masked: [] }).line).toMatch(/^user-home\.png written: it is \d+×\d+, and the app now shows/);
    expect(readFileSync(file).equals(other)).toBe(true);
    // Missing, or not a picture: written.
    expect(writeGuideShot(dir, 'new-one.png', committed, { masked: [] })).toEqual({ written: true, line: 'new-one.png written: it was missing' });
    expect(readFileSync(path.join(dir, 'new-one.png')).equals(committed)).toBe(true);
    writeFileSync(file, 'not a png');
    expect(writeGuideShot(dir, 'user-home.png', committed, { masked: [] }).line).toBe("user-home.png written: the one there doesn't read (not a PNG)");
    expect(readFileSync(file).equals(committed)).toBe(true);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("a part a random name moves along its row is found where it moved, and is stale when it changed @app", () => {
  // The embedder's agent: Confirm and Decline stand after the held act's text, which names a
  // random desktop (masking their row let a renamed button pass).
  const was = decodePng(readFileSync(path.join(GUIDE_IMAGES, 'embedding-react-agent.png')));
  const row = { x: 0, y: 205, width: was.width, height: 34 };
  const buttons = { x: 555, y: 208, width: 145, height: 28 };
  // The row as it would be with a name `by` pixels longer: what follows moves right.
  const shifted = (by: number, also: (x: number, y: number, o: number, rgba: Uint8Array) => void = () => {}) => {
    const rgba = Uint8Array.from(was.rgba);
    for (let y = row.y; y < row.y + row.height; y++) {
      for (let x = was.width - 1; x >= buttons.x + by; x--) {
        const o = (y * was.width + x) * 4;
        rgba.set(was.rgba.subarray(o - by * 4, o - by * 4 + 4), o);
        also(x, y, o, rgba);
      }
    }
    return { ...was, rgba };
  };
  expect(movedStale(was, was, buttons)).toBeNull();
  expect(movedStale(was, shifted(37), { ...buttons, x: buttons.x + 37 })).toBeNull();
  expect(movedStale(was, shifted(-21), { ...buttons, x: buttons.x - 21 })).toBeNull();
  // A word of it changed: a box a few letters wide inverted, wherever it moved.
  const renamed = shifted(37, (x, y, o, rgba) => {
    if (x >= buttons.x + 37 + 12 && x < buttons.x + 37 + 40 && y >= buttons.y + 6 && y < buttons.y + 20) rgba[o] = rgba[o]! ^ 0xff;
  });
  expect(movedStale(was, renamed, { ...buttons, x: buttons.x + 37 })).toMatch(/matches nowhere along that row/);
  expect(movedStale(was, renamed, buttons)).toMatch(/matches nowhere along that row/);
});

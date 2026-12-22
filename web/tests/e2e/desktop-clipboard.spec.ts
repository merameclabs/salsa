import { randomBytes } from 'node:crypto';
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';

import { type Page, expect, test } from '@playwright/test';

import { auditEntries } from './app-helpers.ts';
import {
  clickXterm,
  desktopClipboard,
  desktopInput,
  desktopKeys,
  grantClipboard,
  openDesktop,
  selectWord,
  sessionId,
  showWords,
  toasts,
} from './desktop-app-helpers.ts';
import { type Desktop, desktopFor, env, fileHolds, localClipboard, rdpDesktopFor, setLocalClipboard, typeKeys, xGet } from './desktop-helpers.ts';

// A desktop's clipboard in the app, text only: a paste sends the
// local clipboard's text before its keystroke; text copied on the target reaches the local
// clipboard, through a copy chord's promise, directly, or by the app's toast where the browser
// refuses; and a target's policy blocks a direction, with a notice (the app's toast of the
// notice's kind).
//
// - One browser has one clipboard, which a worker's tests share: each test uses tokens of its
//   own, and none asserts that the clipboard is empty.
// - x11vnc holds back a desktop's copies for 15 s after a viewer connects, except a mouse
//   selection, which it sends at once: text from the target starts with a double-click on a
//   word in the xterm. xterm's words stop at `-`: the tokens are letters and digits.

test.use({ viewport: { width: 1400, height: 1300 } });

let desktop: Desktop | undefined;

test.afterEach(async () => {
  await desktop?.done();
  desktop = undefined;
});

/** A text no other test uses: letters and digits. */
function token(label: string): string {
  return `${label}${randomBytes(5).toString('hex')}`;
}

/** The session's clipboard notices: a toast of a `clipboard_to_remote` or `clipboard_from_remote`
 * notice. */
const notice = (page: Page) => page.locator('[data-testid="app-toast"][data-kind^="clipboard_"]:visible');
/** The app's toast that offers a text the browser refused to write. */
const offer = (page: Page) => toasts(page, 'clipboard');

test('pasting sends the local clipboard to a vnc desktop before the keystroke', async ({ page, context }) => {
  await grantClipboard(context);
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  await openDesktop(page, desktop.target);
  await clickXterm(page);

  // The browser's own chord: the page reads the paste event's text, with no prompt, and sends it
  // before the key.
  const first = token('pasteone');
  await setLocalClipboard(page, first);
  await page.keyboard.press('Control+V');
  await expect.poll(() => xGet(v), { timeout: 5000 }).toBe(first);
  expect(xGet(v, 'primary')).toBe(first);
  expect((await desktopClipboard(page)).sent).toBe(1);
  // The `v` went too, once, after the text: Control down, V down, V up, Control up.
  const keys = await desktopKeys(page);
  expect(keys.map((k) => [k.keysym, k.down])).toEqual([
    [0xffe3, true],
    [0x56, true],
    [0x56, false],
    [0xffe3, false],
  ]);
  // (The pty takes Ctrl+V as "the next key is literal": an `x`, and Ctrl+U then erases the line.)
  await page.keyboard.press('x');
  await page.keyboard.press('Control+U');

  // Shift+Insert is the browser's paste chord and xterm's own, for PRIMARY: the xterm pastes what
  // the X server holds when the keystroke arrives. It pastes the new text, not the one before, so
  // the text was the target's before the keystroke.
  const second = token('pastetwo');
  await setLocalClipboard(page, second);
  await page.keyboard.type('cat > pasted.txt');
  await page.keyboard.press('Enter');
  await page.keyboard.press('Shift+Insert');
  // xterm asks the selection's owner for the text, and types it when the answer comes: each
  // Enter writes what has arrived so far as a line.
  await expect
    .poll(
      async () => {
        await page.keyboard.press('Enter');
        return existsSync(path.join(v.dir, 'pasted.txt')) ? readFileSync(path.join(v.dir, 'pasted.txt'), 'utf8').trim() : null;
      },
      { timeout: 5000 },
    )
    .toBe(second);
  await page.keyboard.press('Control+D');
  expect(xGet(v)).toBe(second);
  expect((await desktopClipboard(page)).sent).toBe(2);
  // Nothing was refused, and the field kept nothing of the paste.
  await expect(notice(page)).toHaveCount(0);
  await expect(desktopInput(page)).toHaveValue('');
});

test('text selected in the desktop reaches the local clipboard', async ({ page, context }) => {
  await grantClipboard(context);
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  await openDesktop(page, desktop.target);
  const word = token('selected');
  await showWords(page, v, [word]);
  // A double-click on the word, in the page: xterm selects it, and the page writes it, with no
  // key and no click on a toast.
  await selectWord(page, v, 3, 0);
  await expect.poll(() => localClipboard(page), { timeout: 5000 }).toBe(word);
  const stats = await desktopClipboard(page);
  expect(stats.received).toBeGreaterThanOrEqual(1);
  expect(stats.written).toBeGreaterThanOrEqual(1);
  expect(stats).toMatchObject({ promised: 0, failed: 0, toast: false });
  await expect(offer(page)).toHaveCount(0);
  await expect(notice(page)).toHaveCount(0);
});

test("a copy chord takes the desktop's next text", async ({ page, context }) => {
  await grantClipboard(context);
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  await openDesktop(page, desktop.target);
  const [first, second] = [token('copyone'), token('copytwo')];
  await showWords(page, v, [first, second]);
  // A first selection, written directly: it ends x11vnc's hold on what the desktop copies.
  await selectWord(page, v, 3, 0);
  await expect.poll(() => localClipboard(page), { timeout: 5000 }).toBe(first);
  expect((await desktopClipboard(page)).promised).toBe(0);
  // The edge forwards a target's text at most twice a second.
  await page.waitForTimeout(600);
  // The copy chord, in whose handler the page asks the browser to write a promise; then the
  // desktop's next text, which the promise resolves with.
  await page.keyboard.press('Control+C');
  await selectWord(page, v, 3, 1);
  await expect.poll(() => localClipboard(page), { timeout: 5000 }).toBe(second);
  await expect.poll(async () => (await desktopClipboard(page)).promised, { timeout: 3000 }).toBe(1);
  expect(await desktopClipboard(page)).toMatchObject({ failed: 0, toast: false });
  // The chord went to the desktop as keys, like any other.
  const keys = (await desktopKeys(page)).filter((k) => k.down).map((k) => k.keysym);
  expect(keys.slice(-2)).toEqual([0xffe3, 0x43]);
});

test('where the browser refuses the write, a toast offers the text', async ({ page, context }) => {
  // No clipboard-write permission: headless Chromium refuses every write, as a browser does
  // when the page hasn't the user's activation.
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  await openDesktop(page, desktop.target);
  const word = token('toasted');
  await showWords(page, v, [word]);
  const toast = offer(page);
  await expect(toast).toHaveCount(0);
  await selectWord(page, v, 3, 0);
  await expect(toast).toBeVisible({ timeout: 5000 });
  await expect(toast).toContainText('The browser didn’t let Salsa write to your clipboard');
  // Announced: the toasts' list is a status.
  await expect(page.locator('[data-testid="app-toasts"]:visible').getByRole('status')).toContainText('The browser didn’t let Salsa write to your clipboard');
  const copy = toast.getByTestId('app-toast-action');
  await expect(copy).toHaveText('Copy it here');
  const refused = await desktopClipboard(page);
  expect(refused).toMatchObject({ written: 0, toast: true });
  expect(refused.failed).toBeGreaterThanOrEqual(1);
  // With the permission, the button writes the text in its click (the app's, with the text the
  // toast holds), and the toast hides.
  await grantClipboard(context);
  await copy.click();
  await expect(toast).toHaveCount(0);
  await expect.poll(() => localClipboard(page)).toBe(word);

  // A refused text can be dismissed instead, and the session's end hides the toast.
  await page.context().clearPermissions();
  const another = token('dismissed');
  await showWords(page, v, [another]);
  await page.waitForTimeout(600);
  await selectWord(page, v, 3, 0);
  await expect(toast).toBeVisible({ timeout: 5000 });
  await toast.getByTestId('app-toast-dismiss').click();
  await expect(toast).toHaveCount(0);
});

test("a to-remote target blocks the desktop's text, with a notice", async ({ page, context }) => {
  await grantClipboard(context);
  desktop = await desktopFor(env('SALSA_E2E_STATE'), [], ['--clipboard', 'to-remote']);
  const v = desktop.vnc;
  await openDesktop(page, desktop.target);
  // Its own direction works: a paste reaches the X server.
  const pasted = token('toremote');
  await setLocalClipboard(page, pasted);
  await clickXterm(page);
  // xterm types the paste when the selection's owner answers, which can be after keys pressed
  // later (a Ctrl+U that erased the line before the text came, which then led the next command):
  // so it goes to a `cat` already running, and each Enter writes what has arrived so far.
  await page.keyboard.type('cat > pasted.txt');
  await page.keyboard.press('Enter');
  await page.keyboard.press('Shift+Insert');
  await expect.poll(() => xGet(v), { timeout: 5000 }).toBe(pasted);
  const file = path.join(v.dir, 'pasted.txt');
  await expect
    .poll(
      async () => {
        await page.keyboard.press('Enter');
        return existsSync(file) ? readFileSync(file, 'utf8').trim() : null;
      },
      { timeout: 5000 },
    )
    .toBe(pasted);
  await page.keyboard.press('Control+D');
  // The desktop's text is refused, with the notice, and the local clipboard keeps what it had.
  const word = token('blocked');
  await showWords(page, v, [word]);
  await selectWord(page, v, 3, 0);
  await expect(notice(page).locator('.ds-toast-text')).toHaveText('Blocked: this target doesn’t allow copying text out', { timeout: 5000 });
  await expect(notice(page)).toHaveAttribute('data-kind', 'clipboard_from_remote');
  expect(await localClipboard(page)).toBe(pasted);
  expect(await desktopClipboard(page)).toMatchObject({ received: 0, written: 0, toast: false });
});

test('a from-remote target blocks a paste, with a notice', async ({ page, context }) => {
  await grantClipboard(context);
  desktop = await desktopFor(env('SALSA_E2E_STATE'), [], ['--clipboard', 'from-remote']);
  const v = desktop.vnc;
  await openDesktop(page, desktop.target);
  const pasted = token('refused');
  await setLocalClipboard(page, pasted);
  await clickXterm(page);
  await page.keyboard.press('Control+V');
  await expect(notice(page).locator('.ds-toast-text')).toHaveText('Blocked: this target doesn’t accept pasted text', { timeout: 5000 });
  await expect(notice(page)).toHaveAttribute('data-kind', 'clipboard_to_remote');
  // The text never reached the X server, in either selection.
  expect(xGet(v)).not.toBe(pasted);
  expect(xGet(v, 'primary')).not.toBe(pasted);
  // The keystroke still went: the page sent the text and the key, and the edge refused the text.
  expect((await desktopKeys(page)).filter((k) => k.down).map((k) => k.keysym)).toEqual([0xffe3, 0x56]);
  // (The pty takes Ctrl+V as "the next key is literal": an `x`, and Ctrl+U then erases the line.)
  await page.keyboard.press('x');
  await page.keyboard.press('Control+U');
  // Its own direction works: a word selected on the desktop reaches the local clipboard.
  const word = token('fromremote');
  await showWords(page, v, [word]);
  await selectWord(page, v, 3, 0);
  await expect.poll(() => localClipboard(page), { timeout: 5000 }).toBe(word);
});

test('an rdp desktop without a clipboard channel says so', async ({ page, context }) => {
  await grantClipboard(context);
  desktop = await rdpDesktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  await openDesktop(page, desktop.target);
  await setLocalClipboard(page, token('nowhere'));
  await clickXterm(page);
  // FreeRDP's shadow server has no clipboard channel: the text has nowhere to go, and the
  // page says so two seconds later. The keystroke isn't held for it, and still arrives: the pty
  // takes Ctrl+V as "the next key is literal", so the Ctrl+U after it lands in the file as a
  // byte (0x15) instead of erasing the line.
  // (Typed with Shift held where a US keyboard needs it: the shadow server ignores the Unicode
  // events that a shifted character without Shift would be.)
  await typeKeys(page, "echo 'a");
  await page.keyboard.press('Control+V');
  await page.keyboard.press('Control+U');
  await typeKeys(page, "b' > k.txt");
  await page.keyboard.press('Enter');
  await fileHolds(v, 'k.txt', 'a\u0015b', 5000);
  // The notice is a blocked paste's: its kind, and its words.
  await expect(notice(page).locator('.ds-toast-text')).toHaveText('This desktop has no clipboard', { timeout: 5000 });
  await expect(notice(page)).toHaveAttribute('data-kind', 'clipboard_to_remote');
  expect((await desktopClipboard(page)).sent).toBe(1);
  // Typing still works after it.
  await typeKeys(page, 'echo still-typing > s.txt');
  await page.keyboard.press('Enter');
  await fileHolds(v, 's.txt', 'still-typing', 5000);
});

/** A 2 × 1 PNG: a green pixel and a blue one. */
const PNG = 'iVBORw0KGgoAAAANSUhEUgAAAAIAAAABCAIAAAB7QOjdAAAADUlEQVR4nGP4zwAE/wEHAAH/4iOeWQAAAABJRU5ErkJggg==';

/** Puts `text`, its HTML (`<b>text</b>`) and the PNG on the local clipboard, as one copy. */
async function setRichClipboard(page: Page, text: string): Promise<void> {
  await page.evaluate(
    async ({ text, png }) => {
      const bytes = Uint8Array.from(atob(png), (c) => c.charCodeAt(0));
      await navigator.clipboard.write([
        new ClipboardItem({
          'text/plain': new Blob([text], { type: 'text/plain' }),
          'text/html': new Blob([`<b>${text}</b>`], { type: 'text/html' }),
          'image/png': new Blob([bytes], { type: 'image/png' }),
        }),
      ]);
    },
    { text, png: PNG },
  );
}

/** The session's `to_remote` transfers, each its formats. */
function sentFormats(session: string): string[] {
  return auditEntries(env('SALSA_E2E_STATE'))
    .filter((e) => e.action === 'clipboard.transferred' && e.subject === session)
    .map((e) => e.detail as { direction: string; formats: string })
    .filter((d) => d.direction === 'to_remote')
    .map((d) => d.formats);
}

test('a rich paste sends its HTML and image with its text, by the chord and by the menu', async ({ page, context }) => {
  await grantClipboard(context);
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  await openDesktop(page, desktop.target);
  const session = await sessionId(page);
  await clickXterm(page);

  // The chord: the paste event's three formats go as one `Rich`, before the key. The edge takes
  // every format (the target's default), and VNC's cut text carries the text.
  const chord = token('richchord');
  await setRichClipboard(page, chord);
  await page.keyboard.press('Control+V');
  await expect.poll(() => xGet(v), { timeout: 5000 }).toBe(chord);
  expect(await desktopClipboard(page)).toMatchObject({ sent: 1, richSent: 1 });
  // The key went once, after the paste: Control down, V down, V up, Control up.
  expect((await desktopKeys(page)).map((k) => [k.keysym, k.down])).toEqual([
    [0xffe3, true],
    [0x56, true],
    [0x56, false],
    [0xffe3, false],
  ]);
  await expect.poll(() => sentFormats(session), { timeout: 5000 }).toEqual(['text,html,image']);
  await page.keyboard.press('x');
  await page.keyboard.press('Control+U');

  // The session menu's Paste reads every format with `clipboard.read()`.
  const menu = token('richmenu');
  await setRichClipboard(page, menu);
  await page.getByTestId('app-session-menu').click();
  await page.getByTestId('app-session-menu-paste').click();
  await expect.poll(() => xGet(v), { timeout: 5000 }).toBe(menu);
  expect(await desktopClipboard(page)).toMatchObject({ sent: 2, richSent: 2 });
  await expect.poll(() => sentFormats(session), { timeout: 5000 }).toEqual(['text,html,image', 'text,html,image']);
  await expect(notice(page)).toHaveCount(0);
  await expect(desktopInput(page)).toHaveValue('');
});

/** `text`, `html` (or `htmlBytes` of it) and an image as one copy on the local clipboard: the
 * 2 × 1 PNG (`png: 'small'`), or 64 × 64 pixels of noise (`'noise'`, several kB). Chromium
 * re-encodes a PNG it is given to write, so an image's size is its pixels', not its bytes'. */
async function setFormats(page: Page, formats: { text?: string; html?: string; htmlBytes?: number; png?: 'small' | 'noise' }): Promise<void> {
  await page.evaluate(
    async ({ formats, png }) => {
      const data: Record<string, Blob> = {};
      if (formats.text !== undefined) data['text/plain'] = new Blob([formats.text], { type: 'text/plain' });
      const html = formats.htmlBytes === undefined ? formats.html : `<p>${'h'.repeat(formats.htmlBytes)}</p>`;
      if (html !== undefined) data['text/html'] = new Blob([html], { type: 'text/html' });
      if (formats.png === 'small') {
        data['image/png'] = new Blob([Uint8Array.from(atob(png), (c) => c.charCodeAt(0))], { type: 'image/png' });
      } else if (formats.png === 'noise') {
        const canvas = new OffscreenCanvas(64, 64);
        const context = canvas.getContext('2d');
        if (context === null) throw new Error('no 2d context');
        const pixels = context.createImageData(64, 64);
        crypto.getRandomValues(pixels.data);
        for (let i = 3; i < pixels.data.length; i += 4) pixels.data[i] = 255;
        context.putImageData(pixels, 0, 0);
        data['image/png'] = await canvas.convertToBlob({ type: 'image/png' });
      }
      await navigator.clipboard.write([new ClipboardItem(data)]);
    },
    { formats, png: PNG },
  );
}

/** The session's clipboard entries, each `action formats reason`. */
function clipEntries(session: string): string[] {
  return auditEntries(env('SALSA_E2E_STATE'))
    .filter((e) => e.action.startsWith('clipboard.') && e.subject === session)
    .map((e) => {
      const d = e.detail as { formats?: string; reason?: string };
      return [e.action, d.formats ?? '-', d.reason ?? ''].join(' ').trim();
    });
}

test('a rich format too large or not taken is left out and named, and the rest of the paste goes', async ({ page, context }) => {
  await grantClipboard(context);
  // Images of up to 2000 bytes: the 2 × 1 PNG fits, and 64 × 64 pixels of noise (over 12 kB)
  // doesn't.
  desktop = await desktopFor(env('SALSA_E2E_STATE'), [], ['--clipboard-max-image-bytes', '2000']);
  const v = desktop.vnc;
  await openDesktop(page, desktop.target);
  const session = await sessionId(page);
  await clickXterm(page);
  const says = (words: string) => notice(page).filter({ hasText: words });

  // An image alone that the edge lets through: VNC can't take it, and says so of the image.
  await setFormats(page, { png: 'small' });
  await page.keyboard.press('Control+V');
  await expect(says('Left out the image: this desktop can’t take it')).toBeVisible({ timeout: 5000 });
  await page.keyboard.press('x');
  await page.keyboard.press('Control+U');

  // HTML over the wire's 1 MiB beside a short text: the page leaves the HTML out, and the text
  // goes (before, the whole paste was refused as text too large).
  const short = token('short');
  await setFormats(page, { text: short, htmlBytes: 1100 * 1024 });
  await page.keyboard.press('Control+V');
  await expect.poll(() => xGet(v), { timeout: 5000 }).toBe(short);
  await expect(says('Left out the HTML: it is too large for this target')).toBeVisible({ timeout: 5000 });
  await page.keyboard.press('x');
  await page.keyboard.press('Control+U');

  // An image over the target's limit with its text and HTML: the edge leaves the image out and
  // names it; the text and HTML cross. (The edge sends one notice a second per direction: the
  // adapter's above was one.)
  await page.waitForTimeout(1100);
  const text = token('withimage');
  await setFormats(page, { text, html: `<b>${text}</b>`, png: 'noise' });
  await page.keyboard.press('Control+V');
  await expect.poll(() => xGet(v), { timeout: 5000 }).toBe(text);
  await expect(says('Left out the image: it is too large for this target')).toBeVisible({ timeout: 5000 });
  await page.keyboard.press('x');
  await page.keyboard.press('Control+U');
  await expect(says('the text is too large')).toHaveCount(0);
  await expect
    .poll(() => clipEntries(session).sort(), { timeout: 5000 })
    .toEqual(
      [
        'clipboard.transferred image',
        'clipboard.blocked image unsupported',
        'clipboard.transferred text',
        'clipboard.transferred text,html',
        'clipboard.blocked image size',
      ].sort(),
    );
  await expect(desktopInput(page)).toHaveValue('');
});

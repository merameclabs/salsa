import assert from 'node:assert/strict';
import { test } from 'node:test';

import { Composer, type KeyLike, PASTE_IMAGE_WAIT_MS, PASTE_KEY_WAIT_MS, isCopyChord, isEscapeChord, isPasteChord } from './compose.ts';
import { MAX_CLIPBOARD_IMAGE, MAX_CLIPBOARD_TEXT, PNG_SIGNATURE } from './swp/clipboard.ts';
import { utf8Length } from './swp/message.ts';
import { KeyTracker } from './keysym.ts';

/** A key event; `mods` holds the letters of the modifiers held: c, a, s, m. */
function ev(key: string, code: string, mods = '', more: Partial<KeyLike> = {}): KeyLike {
  return {
    key,
    code,
    isComposing: false,
    ctrlKey: mods.includes('c'),
    altKey: mods.includes('a'),
    shiftKey: mods.includes('s'),
    metaKey: mods.includes('m'),
    ...more,
  };
}

/** `n` bytes of a PNG: its signature, then zeros. */
function png(n: number): Uint8Array {
  const out = new Uint8Array(n);
  out.set(PNG_SIGNATURE);
  return out;
}

/** A composer wired as the desktop view wires it, with what it sent, in order. */
function rig(apple = false) {
  const sent: string[] = [];
  const keys = new KeyTracker();
  const timers = new Map<number, { fn: () => void; ms: number }>();
  let nextTimer = 0;
  const hex = (n: number) => n.toString(16);
  const composer = new Composer(
    {
      key(e, down) {
        const keysym = down ? keys.down(e) : keys.up(e);
        if (keysym === null) return false;
        sent.push(`${down ? 'press' : 'release'} ${hex(keysym)}`);
        return true;
      },
      keysym: (keysym, down) => sent.push(`${down ? 'press' : 'release'} ${hex(keysym)}`),
      clipboard: (clip) =>
        sent.push(
          clip.html === undefined && clip.png === undefined
            ? `text ${clip.text}`
            : `rich ${[clip.text === undefined ? '' : `text=${clip.text}`, clip.html === undefined ? '' : `html=${clip.html}`, clip.png === undefined ? '' : `png=${clip.png.length}`].filter((f) => f !== '').join(' ')}`,
        ),
      clipboardTooLarge: (format) => sent.push(`too large: ${format}`),
      copyChord: () => sent.push('copy'),
      release() {
        for (const keysym of keys.releaseAll()) sent.push(`release ${hex(keysym)}`);
      },
      escape: () => sent.push('escape'),
    },
    {
      setTimeout(fn, ms) {
        timers.set(++nextTimer, { fn, ms });
        return nextTimer;
      },
      clearTimeout: (timer) => void timers.delete(timer as number),
    },
    apple,
  );
  /** Runs every timer that is set. */
  const elapse = () => {
    for (const [id, timer] of [...timers]) {
      timers.delete(id);
      timer.fn();
    }
  };
  return { composer, sent, timers, elapse };
}

test('a composing keydown sends nothing and its text comes at compositionend', () => {
  const { composer, sent } = rig();
  // An IME's keys: `isComposing`, or keyCode 229 where the browser doesn't say. Not prevented.
  assert.equal(composer.keydown(ev('Process', 'KeyN', '', { isComposing: true })), false);
  assert.equal(composer.keydown(ev('n', 'KeyN', '', { keyCode: 229 })), false);
  assert.equal(composer.keydown(ev('Dead', 'Quote')), false);
  // Its input events carry the composition's text so far: not text.
  composer.input({ data: 'に', inputType: 'insertCompositionText', isComposing: true });
  composer.input({ data: '日本', inputType: 'insertCompositionText', isComposing: true });
  assert.deepEqual(sent, []);
  composer.compositionend('日本');
  assert.deepEqual(sent, ['press 10065e5', 'release 10065e5', 'press 100672c', 'release 100672c']);
  // A browser that sends the composition's text once more after it ended: not sent twice.
  composer.input({ data: '日本', inputType: 'insertCompositionText', isComposing: false });
  composer.input({ data: '日本', inputType: 'insertFromComposition', isComposing: false });
  assert.equal(sent.length, 4);
  // A composition that was cancelled ends with no text.
  composer.compositionend('');
  assert.equal(sent.length, 4);
  // An ordinary key is sent, and is the page's no longer.
  assert.equal(composer.keydown(ev('a', 'KeyA')), true);
  assert.equal(composer.keyup(ev('a', 'KeyA')), true);
  assert.deepEqual(sent.slice(4), ['press 61', 'release 61']);
});

test("an input event's text is sent once, as keysym pairs by code point", () => {
  const { composer, sent } = rig();
  // An emoji picker, a dead key's result, `insertText` from a script: one event, no key.
  composer.input({ data: 'é😀', inputType: 'insertText', isComposing: false });
  assert.deepEqual(sent, ['press e9', 'release e9', 'press 101f600', 'release 101f600']);
  sent.length = 0;
  // A line feed is Return and a tab is Tab; other controls are skipped.
  composer.input({ data: 'a\n\tb\u0007', inputType: 'insertText', isComposing: false });
  assert.deepEqual(sent, ['press 61', 'release 61', 'press ff0d', 'release ff0d', 'press ff09', 'release ff09', 'press 62', 'release 62']);
  sent.length = 0;
  // No data, a paste's text and a composition's are not text here.
  composer.input({ data: null, inputType: 'insertLineBreak', isComposing: false });
  composer.input({ data: 'pasted', inputType: 'insertFromPaste', isComposing: false });
  composer.input({ data: 'pasted', inputType: 'insertFromPasteAsQuotation', isComposing: false });
  composer.input({ data: 'x', inputType: 'insertText', isComposing: true });
  assert.deepEqual(sent, []);
  // Text typed while a key is held leaves the key held: it is released by its own keyup.
  composer.keydown(ev('Shift', 'ShiftLeft', 's'));
  composer.input({ data: 'ß', inputType: 'insertText', isComposing: false });
  composer.keyup(ev('Shift', 'ShiftLeft'));
  assert.deepEqual(sent, ['press ffe1', 'press df', 'release df', 'release ffe1']);
});

test("a paste chord's key waits for the paste event and goes after the clipboard text", () => {
  const { composer, sent, timers } = rig();
  // Ctrl+V, as a browser gives it: keydown Control, keydown V, paste, keyup V, keyup Control.
  assert.equal(composer.keydown(ev('Control', 'ControlLeft', 'c')), true);
  // Matched by code: Playwright names the key `V`. Its default isn't prevented, so the browser
  // fires `paste`; and the key isn't sent yet.
  assert.equal(composer.keydown(ev('V', 'KeyV', 'c')), false);
  assert.deepEqual(sent, ['press ffe3']);
  assert.deepEqual([...timers.values()].map((t) => t.ms), [PASTE_KEY_WAIT_MS]);
  composer.paste('hello from here');
  assert.deepEqual(sent, ['press ffe3', 'text hello from here', 'press 56']);
  assert.equal(timers.size, 0, 'the key went: nothing waits');
  composer.keyup(ev('V', 'KeyV', 'c'));
  composer.keyup(ev('Control', 'ControlLeft'));
  assert.deepEqual(sent.slice(3), ['release 56', 'release ffe3']);

  // Shift+Insert, xterm's own paste: the text, then Insert.
  sent.length = 0;
  composer.keydown(ev('Shift', 'ShiftLeft', 's'));
  assert.equal(composer.keydown(ev('Insert', 'Insert', 's')), false);
  composer.paste('é 日本 😀');
  composer.keyup(ev('Insert', 'Insert', 's'));
  composer.keyup(ev('Shift', 'ShiftLeft'));
  assert.deepEqual(sent, ['press ffe1', 'text é 日本 😀', 'press ff63', 'release ff63', 'release ffe1']);

  // A paste with no chord before it (the browser's menu) sends the text alone.
  sent.length = 0;
  composer.paste('from the menu');
  assert.deepEqual(sent, ['text from the menu']);
  // An empty clipboard still fires `paste`: no text, and the key goes.
  sent.length = 0;
  composer.keydown(ev('v', 'KeyV', 'c'));
  composer.paste('');
  assert.deepEqual(sent, ['press 76']);
  // Text over 1 MiB isn't sent; the page says so, and the key still goes.
  sent.length = 0;
  composer.keyup(ev('v', 'KeyV', 'c'));
  composer.keydown(ev('v', 'KeyV', 'c'));
  composer.paste('x'.repeat(MAX_CLIPBOARD_TEXT + 1));
  assert.deepEqual(sent, ['release 76', 'too large: text', 'press 76']);
  // Exactly 1 MiB goes, counted in UTF-8 bytes.
  sent.length = 0;
  composer.paste('é'.repeat(MAX_CLIPBOARD_TEXT / 2));
  assert.equal(sent.length, 1);
  assert.ok(sent[0]!.startsWith('text é'));
  composer.paste('é'.repeat(MAX_CLIPBOARD_TEXT / 2) + 'a');
  assert.equal(sent[1], 'too large: text');
  assert.equal(utf8Length('aé日😀'), 1 + 2 + 3 + 4);
  assert.equal(utf8Length('\ud800'), new TextEncoder().encode('\ud800').length, 'a lone surrogate, as U+FFFD');

  // The chords, by code and platform.
  assert.ok(isPasteChord(ev('v', 'KeyV', 'c'), false));
  assert.ok(isPasteChord(ev('V', 'KeyV', 'cs'), false));
  assert.ok(!isPasteChord(ev('v', 'KeyV', 'ca'), false), 'AltGr+V is a character');
  assert.ok(!isPasteChord(ev('v', 'KeyV', 'm'), false));
  assert.ok(isPasteChord(ev('v', 'KeyV', 'm'), true));
  assert.ok(!isPasteChord(ev('v', 'KeyV', 'c'), true));
  assert.ok(isPasteChord(ev('Insert', 'Insert', 's'), true));
  assert.ok(!isPasteChord(ev('Insert', 'Insert'), false));
  assert.ok(isCopyChord(ev('c', 'KeyC', 'c'), false));
  assert.ok(isCopyChord(ev('x', 'KeyX', 'c'), false));
  assert.ok(isCopyChord(ev('Insert', 'Insert', 'c'), false));
  assert.ok(isCopyChord(ev('c', 'KeyC', 'm'), true));
  assert.ok(!isCopyChord(ev('c', 'KeyC', 'ca'), false));
  assert.ok(!isCopyChord(ev('c', 'KeyC'), false));
  // A copy chord is sent like any key, and tells the clipboard.
  const copy = rig();
  copy.composer.keydown(ev('Control', 'ControlLeft', 'c'));
  assert.equal(copy.composer.keydown(ev('c', 'KeyC', 'c')), true);
  assert.deepEqual(copy.sent, ['press ffe3', 'press 63', 'copy']);
});

test('a paste chord with no paste event still sends its key, once', () => {
  // At its keyup.
  let { composer, sent, timers, elapse } = rig();
  composer.keydown(ev('Control', 'ControlLeft', 'c'));
  composer.keydown(ev('v', 'KeyV', 'c'));
  assert.deepEqual(sent, ['press ffe3']);
  composer.keyup(ev('v', 'KeyV', 'c'));
  assert.deepEqual(sent, ['press ffe3', 'press 76', 'release 76']);
  assert.equal(timers.size, 0);
  elapse();
  composer.paste('');
  assert.deepEqual(sent, ['press ffe3', 'press 76', 'release 76'], 'not twice');

  // At the next key event, before that key.
  ({ composer, sent, timers, elapse } = rig());
  composer.keydown(ev('v', 'KeyV', 'c'));
  composer.keydown(ev('a', 'KeyA', 'c'));
  assert.deepEqual(sent, ['press 76', 'press 61']);
  // …a keyup of another key counts.
  ({ composer, sent, timers, elapse } = rig());
  composer.keydown(ev('Control', 'ControlLeft', 'c'));
  composer.keydown(ev('v', 'KeyV', 'c'));
  composer.keyup(ev('Control', 'ControlLeft'));
  assert.deepEqual(sent, ['press ffe3', 'press 76', 'release ffe3']);

  // After 100 ms.
  ({ composer, sent, timers, elapse } = rig());
  composer.keydown(ev('v', 'KeyV', 'c'));
  assert.deepEqual(sent, []);
  elapse();
  assert.deepEqual(sent, ['press 76']);
  // A late paste event still sends its text, and no second key.
  composer.paste('late');
  composer.keyup(ev('v', 'KeyV', 'c'));
  assert.deepEqual(sent, ['press 76', 'text late', 'release 76']);

  // When the field loses focus: the key, then the release of everything held.
  ({ composer, sent, timers, elapse } = rig());
  composer.keydown(ev('Shift', 'ShiftLeft', 's'));
  composer.keydown(ev('Insert', 'Insert', 's'));
  composer.blur();
  assert.deepEqual(sent, ['press ffe1', 'press ff63', 'release ff63', 'release ffe1']);
  assert.equal(timers.size, 0);
  elapse();
  assert.equal(sent.length, 4);

  // A repeat of the chord: each keydown waits for its own paste event.
  ({ composer, sent, timers, elapse } = rig());
  composer.keydown(ev('v', 'KeyV', 'c'));
  composer.paste('one');
  composer.keydown(ev('v', 'KeyV', 'c'));
  composer.paste('one');
  assert.deepEqual(sent, ['text one', 'press 76', 'text one', 'press 76']);
});

test('the escape chord sends no Enter and releases what is held', () => {
  const { composer, sent } = rig();
  // Ctrl, Alt and Shift go down as keys, as any others.
  composer.keydown(ev('Control', 'ControlLeft', 'c'));
  composer.keydown(ev('Alt', 'AltLeft', 'ca'));
  composer.keydown(ev('Shift', 'ShiftLeft', 'cas'));
  assert.deepEqual(sent, ['press ffe3', 'press ffe9', 'press ffe1']);
  // The chord: prevented, no Return sent, everything held released newest first, and focus out.
  assert.equal(composer.keydown(ev('Enter', 'Enter', 'cas')), true);
  assert.deepEqual(sent.slice(3), ['release ffe1', 'release ffe9', 'release ffe3', 'escape']);
  assert.ok(!sent.includes('press ff0d'));
  // A repeat of the chord's keydown: prevented again, and still no Return.
  const before = sent.length;
  assert.equal(composer.keydown(ev('Enter', 'Enter', 'cas')), true);
  assert.deepEqual(sent.slice(before), ['escape']);
  assert.ok(!sent.includes('press ff0d'));

  // What is and isn't the chord: by code, with all three modifiers and no Meta.
  assert.ok(isEscapeChord(ev('Enter', 'Enter', 'cas')));
  assert.ok(!isEscapeChord(ev('Enter', 'NumpadEnter', 'cas')));
  assert.ok(!isEscapeChord(ev('Enter', 'Enter', 'ca')));
  assert.ok(!isEscapeChord(ev('Enter', 'Enter', 'cs')));
  assert.ok(!isEscapeChord(ev('Enter', 'Enter', 'as')));
  assert.ok(!isEscapeChord(ev('Enter', 'Enter', 'casm')));
  assert.ok(!isEscapeChord(ev('Escape', 'Escape', 'cas')));
  // Enter with fewer modifiers is a key.
  const plain = rig();
  assert.equal(plain.composer.keydown(ev('Enter', 'Enter', 'c')), true);
  assert.deepEqual(plain.sent, ['press ff0d']);
});

test("a rich paste's HTML goes with its text, and its image's keys wait for the image", async () => {
  const { composer, sent, timers } = rig();
  // HTML: at once, with the text, as one paste; then the chord's key.
  composer.keydown(ev('Control', 'ControlLeft', 'c'));
  composer.keydown(ev('v', 'KeyV', 'c'));
  composer.paste({ text: 'hi', html: '<b>hi</b>' });
  assert.deepEqual(sent, ['press ffe3', 'rich text=hi html=<b>hi</b>', 'press 76']);
  composer.keyup(ev('v', 'KeyV', 'c'));
  sent.length = 0;

  // An image: the key and every key event after the paste wait, in order, until its bytes come.
  composer.keydown(ev('v', 'KeyV', 'c'));
  let resolve: (png: Uint8Array | null) => void = () => {};
  const shot = new Promise<Uint8Array | null>((r) => (resolve = r));
  composer.paste({ text: 'shot', png: shot });
  assert.deepEqual([...timers.values()].map((t) => t.ms), [PASTE_IMAGE_WAIT_MS], "the image's wait alone");
  assert.equal(composer.keyup(ev('v', 'KeyV', 'c')), true, 'held, so prevented');
  assert.equal(composer.keydown(ev('a', 'KeyA', 'c')), true);
  composer.keyup(ev('a', 'KeyA', 'c'));
  assert.deepEqual(sent, [], 'nothing before the image');
  resolve(png(20));
  await shot;
  await Promise.resolve();
  assert.deepEqual(sent, ['rich text=shot png=20', 'press 76', 'release 76', 'press 61', 'release 61']);
  assert.equal(timers.size, 0);
  composer.keyup(ev('Control', 'ControlLeft'));
  sent.length = 0;

  // An image that is never read: after PASTE_IMAGE_WAIT_MS the rest goes without it.
  const never = new Promise<Uint8Array | null>(() => {});
  composer.paste({ text: 'late', html: '<i>late</i>', png: never });
  composer.keydown(ev('b', 'KeyB'));
  assert.deepEqual(sent, []);
  for (const [id, timer] of [...timers]) {
    timers.delete(id);
    timer.fn();
  }
  assert.deepEqual(sent, ['rich text=late html=<i>late</i>', 'press 62']);
  composer.keyup(ev('b', 'KeyB'));
  sent.length = 0;

  // An image over 8 MiB is left out and named, and its text goes, as the server would.
  const big = Promise.resolve(png(MAX_CLIPBOARD_IMAGE + 1));
  composer.paste({ text: 'big', png: big });
  await big;
  await Promise.resolve();
  assert.deepEqual(sent, ['text big', 'too large: image']);
  // HTML over 1 MiB beside a short text (whatever the target takes): the text goes.
  sent.length = 0;
  composer.paste({ text: 'shortfifteen', html: 'h'.repeat(MAX_CLIPBOARD_TEXT + 1) });
  assert.deepEqual(sent, ['text shortfifteen', 'too large: html']);
  // A text over 1 MiB with its HTML within: the HTML goes, the text is named.
  sent.length = 0;
  composer.paste({ text: 't'.repeat(MAX_CLIPBOARD_TEXT + 1), html: '<b>x</b>' });
  assert.deepEqual(sent, ['rich html=<b>x</b>', 'too large: text']);
  // Nothing within the limits: nothing is sent, the image named.
  sent.length = 0;
  const aloneBig = Promise.resolve(png(MAX_CLIPBOARD_IMAGE + 1));
  composer.paste({ text: '', png: aloneBig });
  await aloneBig;
  await Promise.resolve();
  assert.deepEqual(sent, ['too large: image']);
  // An image alone, and HTML alone.
  sent.length = 0;
  const alone = Promise.resolve(png(12));
  composer.paste({ text: '', png: alone });
  await alone;
  await Promise.resolve();
  composer.paste({ text: '', html: '<p>x</p>' });
  assert.deepEqual(sent, ['rich png=12', 'rich html=<p>x</p>']);
  // Bytes that aren't a PNG are left out, as the wire takes none (the server would end the
  // connection): the text goes alone.
  sent.length = 0;
  const notPng = Promise.resolve(new Uint8Array(20));
  composer.paste({ text: 'odd', png: notPng });
  await notPng;
  await Promise.resolve();
  assert.deepEqual(sent, ['text odd']);
});

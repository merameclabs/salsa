import assert from 'node:assert/strict';
import { test } from 'node:test';

import { COPY_WAIT_MS, DesktopClipboard, clipboardItemData, formatsOf, pasteable } from './clipboard.ts';

/** Lets every settled promise's reactions run. */
const settle = async () => {
  for (let i = 0; i < 5; i++) await Promise.resolve();
};

/** A clipboard that allows writes, or refuses them, with what it holds and what was asked. */
function rig(allowed = true) {
  const state = { allowed, held: 'what the user had', calls: [] as string[], toasts: [] as boolean[] };
  const timers = new Map<number, { fn: () => void; ms: number }>();
  let nextTimer = 0;
  const refused = () => Promise.reject(new DOMException('Write permission denied.', 'NotAllowedError'));
  const clipboard = new DesktopClipboard(
    {
      writeText(text) {
        state.calls.push('writeText');
        if (!state.allowed) return refused();
        state.held = text;
        return Promise.resolve();
      },
      write(clip) {
        state.calls.push(`write ${formatsOf(clip).join(',')}`);
        if (!state.allowed) return refused();
        state.held = `${clip.text ?? ''}|${clip.html ?? ''}|${clip.png?.length ?? ''}`;
        return Promise.resolve();
      },
      // As a browser does: a refusal comes at once; otherwise the write waits for the item's
      // promise, and a rejected promise leaves the clipboard as it was.
      async writePromised(text) {
        state.calls.push('write');
        if (!state.allowed) {
          text.catch(() => {});
          return refused();
        }
        state.held = await text;
      },
    },
    {
      setTimeout(fn, ms) {
        timers.set(++nextTimer, { fn, ms });
        return nextTimer;
      },
      clearTimeout: (timer) => void timers.delete(timer as number),
    },
    (show) => state.toasts.push(show),
  );
  const elapse = () => {
    for (const [id, timer] of [...timers]) {
      timers.delete(id);
      timer.fn();
    }
  };
  return { clipboard, state, timers, elapse };
}

test("a copy chord's promise resolves with the next remote text", async () => {
  const { clipboard, state, timers } = rig();
  // The chord: the write is asked for at once, in the keystroke's handler, and waits.
  clipboard.copyChord();
  assert.deepEqual(state.calls, ['write']);
  assert.deepEqual([...timers.values()].map((t) => t.ms), [COPY_WAIT_MS]);
  await settle();
  assert.equal(state.held, 'what the user had', 'nothing is written before the text comes');
  // The desktop's text arrives: the promise resolves with it, and the timer is gone.
  clipboard.received('copied on the desktop');
  await settle();
  assert.equal(state.held, 'copied on the desktop');
  assert.equal(timers.size, 0);
  assert.deepEqual(clipboard.stats(), { sent: 0, received: 1, written: 1, promised: 1, failed: 0, toast: false, richSent: 0, richReceived: 0 });
  assert.deepEqual(state.calls, ['write'], 'no second write');

  // A new chord replaces one that waits: the older write is given up, the newer takes the text.
  clipboard.copyChord();
  clipboard.copyChord();
  assert.equal(timers.size, 1);
  clipboard.received('second');
  await settle();
  assert.equal(state.held, 'second');
  assert.deepEqual(clipboard.stats(), { sent: 0, received: 2, written: 2, promised: 2, failed: 0, toast: false, richSent: 0, richReceived: 0 });
  // The text after that has no promise waiting: it is written directly.
  clipboard.received('third');
  await settle();
  assert.equal(state.held, 'third');
  assert.equal(clipboard.stats().promised, 2);
  assert.equal(state.calls.at(-1), 'writeText');
});

test('a copy chord with no remote text rejects after 2 s and writes nothing', async () => {
  const { clipboard, state, timers, elapse } = rig();
  assert.equal(COPY_WAIT_MS, 2000);
  clipboard.copyChord();
  elapse();
  await settle();
  // The promise rejected: the local clipboard keeps what it had, and nothing counts as refused.
  assert.equal(state.held, 'what the user had');
  assert.equal(timers.size, 0);
  assert.deepEqual(clipboard.stats(), { sent: 0, received: 0, written: 0, promised: 0, failed: 0, toast: false, richSent: 0, richReceived: 0 });
  assert.deepEqual(state.toasts, []);
  // A text that comes later is no longer the chord's: it is written directly.
  clipboard.received('late');
  await settle();
  assert.equal(state.held, 'late');
  assert.deepEqual(clipboard.stats(), { sent: 0, received: 1, written: 1, promised: 0, failed: 0, toast: false, richSent: 0, richReceived: 0 });
  // The session's end gives up a waiting chord the same way.
  clipboard.copyChord();
  clipboard.end();
  await settle();
  assert.equal(state.held, 'late');
  assert.equal(timers.size, 0);
});

test('remote text with no copy chord is written directly, and a refused write shows the toast', async () => {
  const { clipboard, state } = rig();
  clipboard.received('selected with the mouse');
  await settle();
  assert.equal(state.held, 'selected with the mouse');
  assert.deepEqual(state.calls, ['writeText']);
  assert.deepEqual(clipboard.stats(), { sent: 0, received: 1, written: 1, promised: 0, failed: 0, toast: false, richSent: 0, richReceived: 0 });
  assert.deepEqual(state.toasts, []);

  // The browser refuses: the user's own clipboard is left alone, and the toast offers the text.
  state.allowed = false;
  state.held = 'what the user had';
  clipboard.received('refused text');
  await settle();
  assert.equal(state.held, 'what the user had');
  assert.deepEqual(state.toasts, [true]);
  assert.deepEqual(clipboard.stats(), { sent: 0, received: 2, written: 1, promised: 0, failed: 1, toast: true, richSent: 0, richReceived: 0 });
  // A copy chord the browser refuses outright: the text that comes next is offered too.
  clipboard.copyChord();
  await settle();
  clipboard.received('after a refused chord');
  await settle();
  assert.equal(state.held, 'what the user had');
  assert.equal(clipboard.stats().failed, 2);
  assert.equal(clipboard.stats().toast, true);
  // A later write that works makes the offer stale: the toast hides.
  state.allowed = true;
  clipboard.received('written after all');
  await settle();
  assert.equal(state.held, 'written after all');
  assert.deepEqual(state.toasts, [true, false]);
  assert.equal(clipboard.stats().toast, false);
  // Texts sent the other way are only counted.
  clipboard.sent();
  assert.equal(clipboard.stats().sent, 1);
});

test("the toast's button writes the newest text", async () => {
  const { clipboard, state } = rig(false);
  clipboard.received('older');
  await settle();
  clipboard.received('newest');
  await settle();
  assert.deepEqual(state.toasts, [true], 'one toast, with the newer text');
  // The click, where the browser allows the write: the newest text, then the toast hides.
  state.allowed = true;
  clipboard.toastCopy();
  await settle();
  assert.equal(state.held, 'newest');
  assert.deepEqual(state.toasts, [true, false]);
  assert.deepEqual(clipboard.stats(), { sent: 0, received: 2, written: 1, promised: 0, failed: 2, toast: false, richSent: 0, richReceived: 0 });
  // The text is dropped with the toast: a second click writes nothing.
  state.held = 'something else';
  clipboard.toastCopy();
  await settle();
  assert.equal(state.held, 'something else');

  // A click that is refused too keeps the toast; dismissing drops the text.
  state.allowed = false;
  clipboard.received('still refused');
  await settle();
  clipboard.toastCopy();
  await settle();
  assert.equal(clipboard.stats().toast, true);
  clipboard.toastDismiss();
  assert.equal(clipboard.stats().toast, false);
  state.allowed = true;
  clipboard.toastCopy();
  await settle();
  assert.equal(state.held, 'something else', 'nothing was kept to write');
  // The session's end hides it and drops the text.
  state.allowed = false;
  clipboard.received('at the end');
  await settle();
  assert.equal(clipboard.stats().toast, true);
  clipboard.end();
  assert.equal(clipboard.stats().toast, false);
  assert.equal(state.toasts.at(-1), false);
});

test('a rich copy is written with every format, ends a chord\'s wait, and the toast offers it all', async () => {
  const { clipboard, state, timers } = rig();
  // A chord waits; a rich copy comes: the promise ends (the clipboard keeps what it had), and the
  // copy is written directly with its three formats.
  clipboard.copyChord();
  clipboard.receivedRich({ text: 't', html: '<b>t</b>', png: Uint8Array.of(1, 2) });
  await settle();
  assert.deepEqual(state.calls, ['write', 'write text,html,image']);
  assert.equal(state.held, 't|<b>t</b>|2');
  assert.equal(timers.size, 0, 'nothing waits');
  assert.deepEqual(
    { received: clipboard.stats().received, richReceived: clipboard.stats().richReceived, written: clipboard.stats().written },
    { received: 1, richReceived: 1, written: 1 },
  );

  // Refused: the toast offers it, and its button writes every format.
  const refusing = rig(false);
  refusing.clipboard.receivedRich({ html: '<i>x</i>' });
  await settle();
  assert.deepEqual(refusing.state.toasts, [true]);
  refusing.state.allowed = true;
  refusing.clipboard.toastCopy();
  await settle();
  assert.deepEqual(refusing.state.calls, ['write html', 'write html']);
  assert.equal(refusing.state.held, '|<i>x</i>|');
  assert.deepEqual(refusing.state.toasts, [true, false]);
});

test("a rich copy's item, and what a host's paste() may hand in", async () => {
  const data = clipboardItemData({ text: 'a', html: '<b>a</b>', png: Uint8Array.of(0x89) });
  assert.deepEqual(Object.keys(data), ['text/plain', 'text/html', 'image/png']);
  assert.equal(await data['text/html']!.text(), '<b>a</b>');
  assert.equal(data['image/png']!.type, 'image/png');
  const png = Uint8Array.of(0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0);
  assert.deepEqual(pasteable({ text: '', html: '<b>', png }), { html: '<b>', png });
  assert.deepEqual(pasteable({ text: 'x', png: Uint8Array.of(1, 2, 3) }), { text: 'x' }, 'not a PNG');
  assert.deepEqual(pasteable({ text: 5 as unknown as string }), {});
});

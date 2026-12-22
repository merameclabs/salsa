import assert from 'node:assert/strict';
import { test } from 'node:test';

import { ANNOUNCE_CAP, Announcer, type ReaderSource } from './screen-reader.ts';

/** A primary screen of `rows`, `scrolled` lines down, over `history` (line n is history[n]). */
function screen(rows: string[], scrolled = 0, history: string[] = []): ReaderSource {
  return { scrolled, alt: false, rows, scrollbackLine: (n) => history[n] ?? null };
}

test('announces only what changed on a row', () => {
  const a = new Announcer();
  a.prime(screen(['$', '']));
  assert.equal(a.announce(screen(['$', '']), 0), '', 'nothing changed');
  // Output after the prompt: only the new suffix.
  assert.equal(a.announce(screen(['$ hello', '']), 0), ' hello');
  // A rewritten row: all of it.
  assert.equal(a.announce(screen(['$ help', '']), 0), '$ help');
  // New lines, top to bottom.
  assert.equal(a.announce(screen(['$ help', 'one', 'two']), 0), 'one\ntwo');
  // A scroll keeps lines' numbers: only the new line is new.
  assert.equal(a.announce(screen(['one', 'two', '$'], 1, ['$ help']), 0), '$');
  // Lines that scrolled off unseen are read from the scrollback, oldest first.
  const history = ['$ help', 'one', 'two', 'three', 'four'];
  assert.equal(a.announce(screen(['five', 'six', '$'], 5, history), 0), 'three\nfour\nfive\nsix\n$');
  // The alternate screen has its own rows, and leaving it doesn't repeat the primary screen.
  const alt: ReaderSource = { scrolled: 5, alt: true, rows: ['less', 'page'], scrollbackLine: () => null };
  assert.equal(a.announce(alt, 0), 'less\npage');
  assert.equal(a.announce(screen(['five', 'six', '$'], 5, history), 0), '');
});

test('does not announce echoed typing', () => {
  const a = new Announcer();
  a.prime(screen(['$', '']));
  for (const ch of 'echo hi') a.typed(ch, 0);
  // The echo arrives in pieces, then the output with the next prompt.
  assert.equal(a.announce(screen(['$ ech', '']), 10), '');
  assert.equal(a.announce(screen(['$ echo hi', '']), 20), '');
  assert.equal(a.announce(screen(['$ echo hi', 'hi', '$']), 30), 'hi\n$');
  // A character typed over 5 s ago is forgotten, so real output that starts with it is read.
  a.typed('x', 0);
  assert.equal(a.announce(screen(['$ echo hi', 'hi', '$', 'xyz']), 6000), 'xyz');
  // At a no-echo prompt the typed characters never show; output after them is read whole.
  for (const ch of 'pw') a.typed(ch, 7000);
  assert.equal(a.announce(screen(['$ echo hi', 'hi', '$', 'xyz', 'got 2']), 7100), 'got 2');
});

test('caps an announcement at 2000 characters', () => {
  const a = new Announcer();
  a.prime(screen(['$', '']));
  const long = 'x'.repeat(3000);
  const text = a.announce(screen([long, '']), 0);
  assert.equal(text.length, ANNOUNCE_CAP);
  assert.ok(text.endsWith('…'));
  // A flood of thousands of lines reads only as many scrolled lines as the cap holds, newest
  // last, without walking them all.
  const history = Array.from({ length: 100_000 }, (_, i) => `line ${i}`);
  let reads = 0;
  const src: ReaderSource = {
    scrolled: 100_000,
    alt: false,
    rows: ['$', ''],
    scrollbackLine: (n) => {
      reads += 1;
      return history[n] ?? null;
    },
  };
  const flood = a.announce(src, 0);
  assert.ok(flood.length <= ANNOUNCE_CAP);
  assert.ok(reads < 400, `${reads} scrollback reads`);
  assert.ok(flood.includes('line 99999'), 'the newest lines are read');
  assert.ok(!flood.includes('line 0\n'));
  // Nothing to say: nothing appended.
  assert.equal(a.announce(src, 0), '');
});

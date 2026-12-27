import assert from 'node:assert/strict';
import { test } from 'node:test';

import type { Diff } from '../swp/terminal.ts';
import { type DiffFields, HOLD_MS, type HeldAck, StillAcks } from './still-ack.ts';

const bytes = (s: string) => new TextEncoder().encode(s);
const diff = (seq: number, data: string, more: Partial<Diff> = {}): DiffFields => ({ seq, epoch: 1, cols: 80, rows: 24, data: bytes(data), full: false, ...more });

/** A clock and one-shot timers a test moves by hand. */
function world() {
  const w = {
    now: 1_000_000,
    handed: [] as HeldAck[][],
    timers: [] as { at: number; f: () => void }[],
    set: 0,
    advance(ms: number) {
      w.now += ms;
      for (const t of w.timers.splice(0)) (t.at <= w.now ? t.f : () => w.timers.push(t))();
    },
  };
  const acks = new StillAcks(
    (held) => w.handed.push(held),
    () => w.now,
    {
      set: (f, ms) => {
        w.set += 1;
        const t = { at: w.now + ms, f };
        w.timers.push(t);
        return t;
      },
      clear: (t) => void w.timers.splice(w.timers.indexOf(t as (typeof w.timers)[number]), 1),
    },
  );
  return { w, acks };
}

/** A page whose predictions aren't shown, after its first diff. */
function quiet() {
  const { w, acks } = world();
  assert.deepEqual(acks.take(diff(1, '\x1b[2J$ \x1b[1;3H\x1b[?25h\x1b[1 q', { full: true })), []);
  acks.setPrompt(false);
  return { w, acks };
}

test("an ack that comes alone, with no prediction shown, doesn't go to the page: it goes ahead of the next diff, with the time it came", () => {
  const { w, acks } = quiet();
  // The key's echo: a cell, then the cursor's place. Nothing is held, no timer is set.
  assert.deepEqual(acks.take(diff(2, '\x1b[1;3Ha\x1b[1;4H')), []);
  assert.equal(w.set, 0);
  // 50 ms later its ack, in a diff that only places the cursor where it is: held.
  w.advance(50);
  const came = w.now;
  assert.equal(acks.take(diff(3, '\x1b[1;4H', { echo_ack: 1 })), null);
  // The next key's echo, 60 ms on, goes to the page after that ack, which has its own time.
  w.advance(60);
  const next = diff(4, '\x1b[1;4Hb\x1b[1;5H');
  assert.deepEqual(acks.take(next), [{ seq: 1, at: came }]);
  assert.equal(next.echo_ack, undefined, "the diff's own ack is its own");
  assert.deepEqual(w.handed, [], 'nothing went to the page with no diff');
  assert.equal(w.timers.length, 0, 'the hold ended with the diff');
  // Two held before a diff: both, oldest first, each with its time.
  w.advance(50);
  assert.equal(acks.take(diff(5, '\x1b[1;5H', { echo_ack: 2 })), null);
  w.advance(10);
  assert.equal(acks.take(diff(6, '\x1b[1;5H', { echo_ack: 3 })), null);
  assert.deepEqual(acks.take(diff(7, '\x1b[1;5Hc\x1b[1;6H', { echo_ack: 3 })), [
    { seq: 2, at: came + 110 },
    { seq: 3, at: came + 120 },
  ]);
});

test('an ack held with no diff after it is handed over within the hold, once, and an idle terminal has no timer', () => {
  const { w, acks } = quiet();
  assert.equal(w.timers.length, 0, 'nothing held: no timer');
  assert.deepEqual(acks.take(diff(2, '\x1b[1;3Ha\x1b[1;4H')), []);
  const came = w.now;
  assert.equal(acks.take(diff(3, '\x1b[1;4H', { echo_ack: 1 })), null);
  assert.equal(w.timers.length, 1);
  w.advance(HOLD_MS - 1);
  assert.deepEqual(w.handed, []);
  // A second ack meanwhile doesn't put the first one's hand-over off.
  assert.equal(acks.take(diff(4, '\x1b[1;4H', { echo_ack: 2 })), null);
  assert.equal(w.set, 1);
  w.advance(1);
  assert.deepEqual(w.handed, [[{ seq: 1, at: came }, { seq: 2, at: came + HOLD_MS - 1 }]]);
  // Handed over, the terminal quiet: no timer, and nothing more comes.
  assert.equal(w.timers.length, 0);
  w.advance(10 * HOLD_MS);
  assert.equal(w.handed.length, 1);
  assert.deepEqual(acks.take(diff(5, '\x1b[1;4Hb\x1b[1;5H')), []);
});

test('a diff that moves the cursor, or does anything else, goes to the page', () => {
  const { acks } = quiet();
  // The cursor alone, to another place (an arrow key).
  assert.deepEqual(acks.take(diff(2, '\x1b[1;2H', { echo_ack: 1 })), []);
  // And back where the first diff left it: another place than the last diff's.
  assert.deepEqual(acks.take(diff(3, '\x1b[1;3H')), []);
  // The same place, with the cursor hidden; with new colours; with a gap; on a new screen.
  assert.deepEqual(acks.take(diff(4, '\x1b[1;3H\x1b[?25l')), []);
  assert.deepEqual(acks.take(diff(5, '\x1b[1;3H', { colors: [1, 2, 3] })), []);
  assert.deepEqual(acks.take(diff(6, '\x1b[1;3H', { gap: [1, 2] })), []);
  assert.deepEqual(acks.take(diff(7, '\x1b[1;3H', { epoch: 2 })), []);
  assert.deepEqual(acks.take(diff(8, '\x1b[1;3H', { epoch: 2, cols: 100 })), []);
  // The first column and the top left have their short forms, as the encoder writes them.
  assert.deepEqual(acks.take(diff(9, 'x\x1b[5H', { epoch: 2, cols: 100 })), []);
  assert.equal(acks.take(diff(10, '\x1b[5H', { epoch: 2, cols: 100, echo_ack: 3 })), null);
  assert.deepEqual((acks.take(diff(11, '\x1b[5;1H', { epoch: 2, cols: 100 })) ?? []).map((a) => a.seq), [3], 'another spelling is another diff');
});

test("the round trip decides as the page's typeahead does: shown above 16 ms, until it falls to 8", () => {
  const { w, acks } = quiet();
  const alone = (seq: number) => acks.take(diff(seq, '\x1b[1;3H', { echo_ack: seq }));
  // No sample yet, and a short round trip: held.
  assert.equal(alone(2), null);
  acks.srtt(5);
  assert.equal(alone(3), null);
  // Between the two triggers nothing changes: still held.
  acks.srtt(12);
  assert.equal(alone(4), null);
  acks.srtt(16);
  assert.deepEqual(w.handed, []);
  // Above 16 ms predictions are shown: what was held goes at once, and acks go as they come.
  acks.srtt(17);
  assert.deepEqual((w.handed as HeldAck[][]).flat().map((a) => a.seq), [2, 3, 4]);
  assert.deepEqual(alone(5), []);
  // It stays so down to 8 ms, where it ends.
  acks.srtt(9);
  assert.deepEqual(alone(6), []);
  acks.srtt(8);
  assert.equal(alone(7), null);
});

test('while predictions are shown every diff goes to the page, and what was held goes at once', () => {
  const { w, acks } = world();
  acks.setPrompt(true);
  assert.deepEqual(acks.take(diff(1, '$ \x1b[1;3H', { full: true })), []);
  // Shown: the ack alone goes to the page, marked as changing nothing, which is what has the
  // page ask for no frame for it.
  const alone = diff(2, '\x1b[1;3H', { echo_ack: 1 });
  assert.deepEqual(acks.take(alone), []);
  assert.equal(alone.still, true);
  assert.equal(alone.echo_ack, 1);
  // A diff that changes anything isn't marked: the cursor elsewhere, a cell, the cursor hidden.
  for (const data of ['\x1b[1;4H', '\x1b[1;4Hx\x1b[1;5H', '\x1b[1;5H\x1b[?25l']) {
    const other = diff(2, data, { echo_ack: 1 });
    assert.deepEqual(acks.take(other), []);
    assert.equal(other.still, undefined, JSON.stringify(data));
  }
  assert.deepEqual(acks.take(diff(2, '\x1b[1;3H')), []);
  acks.setPrompt(false);
  const came = w.now;
  assert.equal(acks.take(diff(3, '\x1b[1;3H', { echo_ack: 2 })), null);
  // Predictions are shown again: what was held is the page's now, with its time.
  w.advance(20);
  acks.setPrompt(true);
  assert.deepEqual(w.handed, [[{ seq: 2, at: came }]]);
  acks.setPrompt(true);
  assert.equal(w.handed.length, 1);
  assert.equal(w.timers.length, 0);
  assert.deepEqual(acks.take(diff(4, '\x1b[1;3H', { echo_ack: 3 })), []);
});

test('a full diff and a new attachment start again, and drop what was held', () => {
  const { w, acks } = quiet();
  assert.equal(acks.take(diff(2, '\x1b[1;3H', { echo_ack: 4 })), null);
  // A full diff drops the page's predictions: the held ack isn't theirs.
  assert.deepEqual(acks.take(diff(3, '\x1b[2J$ \x1b[1;3H', { full: true })), []);
  assert.equal(acks.take(diff(4, '\x1b[1;3H', { echo_ack: 5 })), null);
  acks.reset();
  // Nothing known of the page's screen: the same bytes go to it.
  assert.deepEqual(acks.take(diff(5, '\x1b[1;3H', { echo_ack: 6 })), []);
  // A diff that doesn't end with a place leaves none to compare with.
  assert.deepEqual(acks.take(diff(6, 'x')), []);
  assert.deepEqual(acks.take(diff(7, '\x1b[1;3H')), []);
  w.advance(10 * HOLD_MS);
  assert.deepEqual(w.handed, [], 'what was dropped is never handed over');
  assert.equal(w.timers.length, 0);
});

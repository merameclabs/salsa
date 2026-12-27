import assert from 'node:assert/strict';
import { test } from 'node:test';

import { type AppliedDiff, type KeyPress, type ScreenView, Typeahead } from './typeahead.ts';

/** A fake emulator screen: rows of text, and a cursor. */
class Screen implements ScreenView {
  rows: number;
  cols: number;
  cells: string[][];
  cursor = { x: 0, y: 0, visible: true };
  constructor(cols = 20, rows = 3) {
    this.cols = cols;
    this.rows = rows;
    this.cells = Array.from({ length: rows }, () => Array<string>(cols).fill(''));
  }
  cellText(col: number, row: number): string {
    return this.cells[row]![col]!;
  }
  /** Writes `text` at the cursor, as the program's echo would. */
  echo(text: string): void {
    for (const ch of text) {
      this.cells[this.cursor.y]![this.cursor.x] = ch;
      this.cursor.x += 1;
    }
  }
  /** Erases the cell left of the cursor, as a shell's echo of Backspace does. */
  backspace(): void {
    this.cursor.x -= 1;
    this.cells[this.cursor.y]![this.cursor.x] = '';
  }
}

const press = (key: string, mods: Partial<KeyPress> = {}): KeyPress => ({
  key,
  ctrl: false,
  alt: false,
  meta: false,
  release: false,
  ...mods,
});

const diff = (echoAck?: number, d: Partial<AppliedDiff> = {}): AppliedDiff => ({
  echoAck,
  full: false,
  newEpoch: false,
  scrolled: false,
  switched: false,
  ...d,
});

/** A controller's typeahead at 100 ms, at a prompt `$ ` on row 0. */
function setup(): { t: Typeahead; s: Screen } {
  const t = new Typeahead();
  t.setController(true);
  t.setSrtt(100);
  const s = new Screen();
  s.echo('$ ');
  return { t, s };
}

/** Types `text`, one numbered key each from `seq`; returns the next seq. */
function type(t: Typeahead, s: Screen, text: string, seq: number, now = 0): number {
  for (const ch of text) t.key(press(ch), seq++, s, now);
  return seq;
}

test('predicts printable keys at the end of the line', () => {
  const { t, s } = setup();
  type(t, s, 'ab', 1);
  assert.deepEqual(
    t.predictions.map((p) => [p.col, p.row, p.text, p.seq]),
    [
      [2, 0, 'a', 1],
      [3, 0, 'b', 2],
    ],
  );
  assert.deepEqual(t.predictedCursor(s), { col: 4, row: 0 });
  // Backspace predicts a blank to the left, and moves the cursor there.
  t.key(press('Backspace'), 3, s, 0);
  assert.deepEqual(t.predictedCursor(s), { col: 3, row: 0 });
  assert.deepEqual(t.predictions.map((p) => [p.col, p.text]), [
    [2, 'a'],
    [3, ''],
  ]);
  // Not predicted: in the middle of a line, with Ctrl, out of range, or with the cursor hidden.
  for (const [k, screen] of [
    [press('x', { ctrl: true }), s],
    [press('€'), s],
    [press('­'), s],
    [press('ab'), s],
  ] as const) {
    const fresh = setup();
    assert.equal(fresh.t.key(k, 1, screen, 0), null, k.key);
  }
  const mid = setup();
  mid.s.cells[0]![10] = 'x';
  assert.equal(mid.t.key(press('a'), 1, mid.s, 0), null);
  const hidden = setup();
  hidden.s.cursor.visible = false;
  assert.equal(hidden.t.key(press('a'), 1, hidden.s, 0), null);
  const edge = setup();
  edge.s.cursor.x = edge.s.cols - 1;
  assert.equal(edge.t.key(press('a'), 1, edge.s, 0), null);
  // Modifier keys and releases change nothing.
  const quiet = setup();
  const epoch = quiet.t.epoch;
  assert.equal(quiet.t.key(press('Shift'), 1, quiet.s, 0), null);
  assert.equal(quiet.t.key(press('a', { release: true }), undefined, quiet.s, 0), null);
  assert.equal(quiet.t.epoch, epoch);
  assert.equal(quiet.t.waiting, false);
});

test('shows predictions only after one from their epoch is confirmed', () => {
  const { t, s } = setup();
  type(t, s, 'e', 1);
  assert.equal(t.shown().length, 0, 'tentative until confirmed');
  // A diff that isn't its echo leaves it tentative.
  t.diff(diff(), s, 5);
  assert.equal(t.predictions.length, 1, 'not judged before its echo or its ack');
  assert.equal(t.shown().length, 0);
  // The echo arrives, and confirms the prediction: the cell was blank when it was made.
  s.echo('e');
  assert.deepEqual(t.diff(diff(), s, 10), [1]);
  assert.equal(t.predictions.length, 0);
  assert.equal(t.confirmedEpoch, t.epoch);
  assert.equal(t.stats.confirmed, 1);
  // The ack that comes later, alone, has nothing left to judge.
  t.diff(diff(1), s, 60);
  assert.deepEqual([t.stats.confirmed, t.stats.dropped, t.stats.mispredicted], [1, 0, 0]);
  // The rest of the word is shown at once, underlined at 100 ms.
  type(t, s, 'cho', 2);
  assert.equal(t.shown().length, 3);
  assert.equal(t.underline, true);
  t.markDrawn();
  assert.equal(t.stats.shown, 3);
});

test('a line typed at a steady pace is confirmed by its echoes, whose acks are a key behind', () => {
  const { t, s } = setup();
  // Each key's echo comes in a diff that acknowledges the key before it, as the gateway sends
  // them while a person types.
  let now = 0;
  for (const [i, ch] of [...'echo hi'].entries()) {
    const p = t.key(press(ch), i + 1, s, now);
    assert.notEqual(p, null, ch);
    assert.equal(t.isShown(p!), i > 0, `'${ch}' is shown at once after the first echo`);
    s.echo(ch);
    t.diff(diff(i === 0 ? undefined : i), s, now + 25);
    // A space shows nothing its cell didn't: it waits for its ack, in the next key's echo.
    assert.equal(t.predictions.length, ch === ' ' ? 1 : 0, `'${ch}' is confirmed by its echo`);
    now += 100;
  }
  assert.deepEqual([t.stats.confirmed, t.stats.dropped, t.stats.mispredicted], [7, 0, 0]);
});

test('an echo confirms only what it shows: a blank, or another character, waits for the ack', () => {
  const { t, s } = setup();
  type(t, s, 'a', 1);
  s.echo('a');
  t.diff(diff(1), s, 60);
  // Backspace predicts a blank where the screen still has the 'a': no diff's screen can tell
  // its echo from a screen that never had it, so only its ack judges it.
  t.key(press('Backspace'), 2, s, 70);
  t.diff(diff(1), s, 80);
  assert.equal(t.predictions.length, 1, 'the blank waits for its ack');
  s.backspace();
  t.diff(diff(1), s, 90);
  assert.equal(t.predictions.length, 1, 'even once the cell is blank');
  t.diff(diff(2), s, 130);
  assert.deepEqual([t.predictions.length, t.stats.confirmed], [0, 2]);
  // Typed, erased and typed again before the first echo is back: the cell shows the first
  // key's echo, which is not the last key's. Its ack judges it.
  const again = setup();
  type(again.t, again.s, 'a', 1);
  again.s.echo('a');
  again.t.diff(diff(1), again.s, 60);
  type(again.t, again.s, 'b', 2);
  again.t.key(press('Backspace'), 3, again.s, 70);
  type(again.t, again.s, 'b', 4, 80);
  assert.deepEqual(again.t.predictions.map((p) => [p.col, p.text, p.seq]), [[3, 'b', 4]]);
  again.s.echo('b');
  again.t.diff(diff(1), again.s, 90);
  assert.equal(again.t.predictions.length, 1, "the first b's echo confirms nothing");
  again.s.backspace();
  again.t.diff(diff(2), again.s, 100);
  again.s.echo('b');
  again.t.diff(diff(3), again.s, 110);
  assert.equal(again.t.predictions.length, 1, 'nor does its own, before its ack');
  again.t.diff(diff(4), again.s, 160);
  assert.deepEqual([again.t.predictions.length, again.t.stats.mispredicted], [0, 0]);
  // At a prompt that echoes a star for each key, nothing is confirmed by an echo, and the ack
  // refutes the tentative prediction quietly.
  const star = setup();
  type(star.t, star.s, 'p', 1);
  star.s.echo('*');
  assert.deepEqual(star.t.diff(diff(), star.s, 10), []);
  assert.equal(star.t.predictions.length, 1);
  assert.equal(star.t.shown().length, 0);
  star.t.diff(diff(1), star.s, 260);
  assert.deepEqual([star.t.predictions.length, star.t.confirmedEpoch, star.t.stats.mispredicted], [0, 0, 0]);
});

test('a wrong shown prediction rolls back and starts a new epoch', () => {
  const { t, s } = setup();
  type(t, s, 'a', 1);
  s.echo('a');
  t.diff(diff(1), s, 60);
  let seq = type(t, s, 'bc', 2);
  t.markDrawn();
  assert.equal(t.shown().length, 2);
  // The program echoes something else.
  s.echo('BC');
  const epoch = t.epoch;
  t.diff(diff(seq - 1), s, 120);
  assert.equal(t.stats.mispredicted, 1);
  assert.equal(t.predictions.length, 0);
  assert.ok(t.epoch > epoch);
  // The new epoch is tentative again.
  seq = type(t, s, 'd', seq);
  assert.equal(t.shown().length, 0);
});

test('a wrong tentative prediction is dropped quietly', () => {
  const { t, s } = setup();
  // A no-echo prompt: the screen never shows the keys.
  const seq = type(t, s, 'pw', 1);
  t.diff(diff(seq - 1), s, 60);
  assert.equal(t.stats.mispredicted, 0);
  assert.equal(t.stats.shown, 0);
  assert.equal(t.predictions.length, 0);
  assert.equal(t.confirmedEpoch, 0);
  // Still nothing shown while typing on.
  type(t, s, 'xyz', seq);
  assert.equal(t.shown().length, 0);
});

test('makes no prediction until an unpredicted key is acknowledged', () => {
  const { t, s } = setup();
  type(t, s, 'l', 1);
  s.echo('l');
  t.diff(diff(1), s, 60);
  const epoch = t.epoch;
  // Enter starts a new epoch, and the next keys wait for its ack.
  assert.equal(t.key(press('Enter'), 2, s, 70), null);
  assert.ok(t.epoch > epoch);
  assert.equal(t.waiting, true);
  assert.equal(t.key(press('x'), 3, s, 80), null);
  // The ack for Enter alone isn't enough once 'x' went unpredicted too.
  s.cursor = { x: 2, y: 1, visible: true };
  s.cells[1]![0] = '$';
  t.diff(diff(2), s, 120);
  assert.equal(t.waiting, true);
  t.diff(diff(3), s, 130);
  assert.equal(t.waiting, false);
  // Predictions anchor on the new prompt's cursor.
  const p = t.key(press('y'), 4, s, 140);
  assert.deepEqual([p?.col, p?.row], [2, 1]);
  // A paste and an unpredictable key work the same way.
  t.paste(5);
  assert.equal(t.waiting, true);
  const m = new Typeahead();
  m.setController(true);
  const e = m.epoch;
  m.mouse();
  assert.equal(m.epoch, e + 1);
});

test('scrolls, full diffs and reconnects drop predictions', () => {
  for (const d of [{ full: true }, { newEpoch: true }, { switched: true }, { scrolled: true }]) {
    const { t, s } = setup();
    type(t, s, 'ab', 1);
    const epoch = t.epoch;
    t.diff(diff(undefined, d), s, 10);
    assert.equal(t.predictions.length, 0, JSON.stringify(d));
    assert.equal(t.stats.dropped, 2);
    assert.equal(t.stats.mispredicted, 0);
    assert.ok(t.epoch > epoch);
  }
  const { t, s } = setup();
  type(t, s, 'ab', 1);
  t.key(press('Enter'), 3, s, 0);
  t.reset();
  assert.equal(t.predictions.length, 0);
  assert.equal(t.waiting, false);
});

test('srtt triggers display above 16 ms and underline above 80 ms, with hysteresis', () => {
  const t = new Typeahead();
  t.setController(true);
  assert.deepEqual([t.enabled, t.underline], [false, false], 'no SRTT yet');
  const steps: [number, boolean, boolean][] = [
    [16, false, false],
    [17, true, false],
    [9, true, false],
    [8, false, false],
    [12, false, false],
    [21, true, false],
    [81, true, true],
    [51, true, true],
    [50, true, false],
    [80, true, false],
    [5, false, false],
  ];
  for (const [ms, enabled, underline] of steps) {
    t.setSrtt(ms);
    assert.deepEqual([t.enabled, t.underline], [enabled, underline], `${ms} ms`);
  }
  // Only the controller is ever enabled.
  const viewer = new Typeahead();
  viewer.setSrtt(200);
  assert.equal(viewer.enabled, false);
  viewer.setController(true);
  assert.equal(viewer.enabled, true);
  viewer.setController(false);
  assert.equal(viewer.enabled, false);
});

test('expired predictions are dropped', () => {
  const { t, s } = setup();
  type(t, s, 'a', 1, 0);
  t.expire(1999);
  assert.equal(t.predictions.length, 1);
  t.expire(2001);
  assert.equal(t.predictions.length, 0);
  assert.equal(t.stats.dropped, 1);
  assert.equal(t.stats.mispredicted, 0);
  // At a long round trip, three SRTTs.
  t.setSrtt(1000);
  type(t, s, 'b', 2, 5000);
  t.expire(7500);
  assert.equal(t.predictions.length, 1);
  t.expire(8001);
  assert.equal(t.predictions.length, 0);
});

test('the controller numbers its input only while predictions could be shown soon', () => {
  const t = new Typeahead();
  assert.equal(t.numbers(), false, 'a viewer numbers nothing');
  t.setController(true);
  assert.equal(t.numbers(), true, 'before the first SRTT');
  t.setSrtt(2);
  assert.equal(t.numbers(), false, 'a short round trip: no echo acks to pay for');
  t.setSrtt(8);
  assert.equal(t.numbers(), false, 'at the display\'s lower trigger');
  t.setSrtt(9);
  assert.equal(t.numbers(), true, 'above the display\'s lower trigger');
  // A numbered input still to be judged keeps the numbers going after the SRTT falls.
  const s = new Screen();
  s.echo('$ ');
  t.key(press('Enter'), 1, s, 0);
  t.setSrtt(2);
  assert.equal(t.numbers(), true, 'Enter is still to be acknowledged');
  t.diff(diff(1), s, 10);
  assert.equal(t.numbers(), false);
  // An input sent without a number starts a new epoch: nothing shown before one is confirmed.
  const epoch = t.epoch;
  t.unnumbered();
  assert.equal(t.epoch, epoch + 1);
  const v = new Typeahead();
  const e = v.epoch;
  v.unnumbered();
  assert.equal(v.epoch, e, "a viewer's input changes nothing");
});

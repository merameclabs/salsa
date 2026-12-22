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
  // The echo arrives; the ack covering it confirms the prediction.
  s.echo('e');
  t.diff(diff(), s, 10);
  assert.equal(t.predictions.length, 1, 'not judged before its ack');
  t.diff(diff(1), s, 60);
  assert.equal(t.predictions.length, 0);
  assert.equal(t.confirmedEpoch, t.epoch);
  assert.equal(t.stats.confirmed, 1);
  // The rest of the word is shown at once, underlined at 100 ms.
  type(t, s, 'cho', 2);
  assert.equal(t.shown().length, 3);
  assert.equal(t.underline, true);
  t.markDrawn();
  assert.equal(t.stats.shown, 3);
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

test('srtt triggers display above 30 ms and underline above 80 ms, with hysteresis', () => {
  const t = new Typeahead();
  t.setController(true);
  assert.deepEqual([t.enabled, t.underline], [false, false], 'no SRTT yet');
  const steps: [number, boolean, boolean][] = [
    [30, false, false],
    [31, true, false],
    [21, true, false],
    [20, false, false],
    [81, true, true],
    [51, true, true],
    [50, true, false],
    [80, true, false],
    [10, false, false],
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
  t.setSrtt(21);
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

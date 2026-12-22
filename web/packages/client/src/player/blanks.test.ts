import assert from 'node:assert/strict';
import { test } from 'node:test';

import { Blanked, MAX_FIELDS, MAX_SHOWN } from './blanks.ts';
import { Kind, type RecordEntry } from '../records.ts';

const event = (v: unknown, kind: number = Kind.event): RecordEntry => ({
  t_us: 0,
  kind,
  payload: new TextEncoder().encode(JSON.stringify(v)),
});
const region = (x: number) => ({ x, y: 300, width: 240, height: 32 });
const typed = (x: number) => event({ event: 'secret_typed', call: 3, secret_ref: 'otp', region: region(x) });
const gone = (x: number) => event({ event: 'secret_field_gone', region: region(x) });

test('a typed field is blanked from its secret_typed until its secret_field_gone', () => {
  const b = new Blanked();
  assert.equal(b.take(event({ event: 'lease', op: 'take' })), false);
  assert.equal(b.take(typed(400)), true);
  // Typed again: one blank.
  assert.equal(b.take(typed(400)), false);
  assert.equal(b.take(typed(10)), true);
  assert.deepEqual(b.fields, [region(400), region(10)]);
  // Another kind's bytes, a broken payload or region, change nothing.
  assert.equal(b.take(event({ event: 'secret_field_gone', region: region(400) }, Kind.reply)), false);
  assert.equal(b.take({ t_us: 0, kind: Kind.event, payload: new Uint8Array([0x7b]) }), false);
  assert.equal(b.take(event({ event: 'secret_typed', region: { x: 1, y: 2, width: 0, height: 3 } })), false);
  assert.equal(b.take(event({ event: 'secret_typed', region: { x: -1, y: 2, width: 4, height: 3 } })), false);
  assert.equal(b.take(gone(400)), true);
  assert.deepEqual(b.fields, [region(10)]);
  assert.equal(b.take(gone(400)), false);
  b.clear();
  assert.deepEqual(b.fields, []);
});

test('at most MAX_FIELDS are blanked, the oldest ending first', () => {
  const b = new Blanked();
  for (let x = 0; x <= MAX_FIELDS; x++) assert.equal(b.take(typed(x)), true);
  assert.equal(b.fields.length, MAX_FIELDS);
  assert.deepEqual(b.fields[0], region(1));
});

test("a seek takes the marks up to its target, after the last frame too, and playback doesn't take them again", () => {
  const at = (t_us: number, r: RecordEntry): RecordEntry => ({ ...r, t_us });
  // The queue a seek leaves: what follows its last FrameEnd, the field typed and gone in it.
  const queue = [at(10, typed(400)), at(20, event({ event: 'lease' })), at(30, gone(400)), at(40, typed(10))];
  const b = new Blanked();
  // To between the marks: the field typed is greyed.
  assert.equal(b.ahead(queue, 25), true);
  assert.deepEqual(b.fields, [region(400)]);
  // On, in the same stream: only the marks not taken yet.
  assert.equal(b.ahead(queue, 30), true);
  assert.deepEqual(b.fields, []);
  assert.equal(b.ahead(queue, 30), false);
  // Playback passes them, a few at a time: nothing greyed again.
  assert.equal(b.pass(queue.slice(0, 1)), false);
  assert.equal(b.pass(queue.slice(1, 3)), false);
  assert.deepEqual(b.fields, []);
  // What the seek didn't reach is taken as it passes.
  assert.equal(b.pass(queue.slice(3)), true);
  assert.deepEqual(b.fields, [region(10)]);
  // A new stream: nothing taken ahead.
  b.clear();
  assert.equal(b.pass([typed(400)]), true);
});

test("a screen's blanks are greyed until the next, with the fields typed since", () => {
  const screen = (fields: unknown[], inks: unknown[]) => event({ event: 'secret_blanks', fields, inks });
  const at = (x: number, y: number) => ({ x, y, width: 240, height: 32 });
  const b = new Blanked();
  assert.equal(b.take(typed(400)), true);
  // The terminal scrolled a line: the field a line up, the echo there.
  const [moved, echo] = [at(400, 287), at(420, 287)];
  assert.equal(b.take(screen([moved], [echo])), true);
  assert.deepEqual(b.fields, [moved, echo]);
  assert.equal(b.take(screen([moved], [echo])), false);
  // Another field typed: greyed with the screen's until the next screen.
  assert.equal(b.take(typed(10)), true);
  assert.deepEqual(b.fields, [moved, echo, region(10)]);
  // The first field's end ends no screen's place.
  assert.equal(b.take(gone(400)), false);
  // The field gone, the echo greyed where it is; what isn't a place is skipped.
  assert.equal(b.take(screen([{ x: 1 }], [echo, at(-1, 0)])), true);
  assert.deepEqual(b.fields, [echo]);
  // A screen that greyed nothing.
  assert.equal(b.take(screen([], [])), true);
  assert.deepEqual(b.fields, []);
  // At most MAX_SHOWN places of one; a seek's new stream forgets them.
  const many = Array.from({ length: MAX_SHOWN + 1 }, (_, x) => at(x, 0));
  assert.equal(b.take(screen(many.slice(0, 10), many.slice(10))), true);
  assert.equal(b.fields.length, MAX_SHOWN);
  b.clear();
  assert.deepEqual(b.fields, []);
});

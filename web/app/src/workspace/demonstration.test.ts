import assert from 'node:assert/strict';
import test from 'node:test';

import { MAX_STEPS, Recorder, type Tapped, draftSteps, fieldsOf, inputFaults, typedBy } from './demonstration.ts';

const press = (x: number, y: number, buttons = 1): Tapped => ({ kind: 'pointer', x, y, buttons });
const release = (x: number, y: number): Tapped => ({ kind: 'pointer', x, y, buttons: 0 });
const down = (keysym: number): Tapped => ({ kind: 'key', keysym, down: true });
const up = (keysym: number): Tapped => ({ kind: 'key', keysym, down: false });
const keys = (text: string): Tapped[] => [...text].flatMap((c) => [down(c.codePointAt(0)!), up(c.codePointAt(0)!)]);

function recorder(): { r: Recorder; clock: { t: number }; made: number[]; feed: (...inputs: Tapped[]) => void } {
  const clock = { t: 0 };
  const r = new Recorder(() => clock.t);
  const made: number[] = [];
  const feed = (...inputs: Tapped[]) => {
    for (const i of inputs) {
      const step = r.take(i);
      if (step !== null) made.push(step.id);
    }
  };
  return { r, clock, made, feed };
}

test('clicks, a drag, a double-click and a right-click are steps made at their press', () => {
  const { r, clock, made, feed } = recorder();
  feed(press(10, 20), { kind: 'pointer', x: 11, y: 21, buttons: 1 }, release(12, 21));
  feed(press(100, 100), release(300, 200));
  clock.t = 1000;
  feed(press(50, 50), release(50, 50));
  clock.t = 1200;
  feed(press(51, 49), release(51, 49));
  clock.t = 2000;
  feed(press(70, 70, 2 | 4), release(70, 70));
  assert.deepEqual(
    r.steps.map((s) => s.act),
    [
      { action: 'click', x: 10, y: 20 },
      { action: 'drag', x: 100, y: 100, to_x: 300, to_y: 200 },
      { action: 'double_click', x: 50, y: 50 },
      { action: 'right_click', x: 70, y: 70 },
    ],
  );
  // Each step wanted its screen once, at its press; the double-click's second press made none.
  assert.deepEqual(made, [1, 2, 3, 4]);
});

test('a second click too late or elsewhere is a click of its own', () => {
  const { r, clock, feed } = recorder();
  feed(press(50, 50), release(50, 50));
  clock.t = 600;
  feed(press(50, 50), release(50, 50));
  clock.t = 700;
  feed(press(80, 50), release(80, 50));
  assert.deepEqual(
    r.steps.map((s) => s.act.action),
    ['click', 'click', 'click'],
  );
});

test('typed text runs together, Backspace takes a character back, and other keys are named', () => {
  const { r, made, feed } = recorder();
  feed(press(5, 5), release(5, 5));
  // Shift for a capital types it; it is no step.
  feed(down(0xffe1), down(0x53), up(0x53), up(0xffe1), ...keys('alsx'), down(0xff08), up(0xff08), ...keys('a'));
  feed(down(0xff0d), up(0xff0d));
  feed(down(0xffe3), down(0x6c), up(0x6c), up(0xffe3));
  feed(down(0xffe3), down(0xffe1), down(0x54), up(0x54), up(0xffe1), up(0xffe3));
  feed(down(0xffe1), down(0xff09), up(0xff09), up(0xffe1));
  feed(...keys('é'), down(0x0100_20ac));
  assert.deepEqual(
    r.steps.map((s) => s.act),
    [
      { action: 'click', x: 5, y: 5 },
      { action: 'type', text: 'Salsa' },
      { action: 'key', keys: 'Return' },
      { action: 'key', keys: 'ctrl+l' },
      { action: 'key', keys: 'ctrl+shift+t' },
      { action: 'key', keys: 'shift+Tab' },
      { action: 'type', text: 'é€' },
    ],
  );
  assert.deepEqual(made, [1, 2, 3, 4, 5, 6, 7]);
  // Backspace over the whole text takes its step away; one with nothing typed is a key.
  const b = recorder();
  b.feed(...keys('ab'), down(0xff08), down(0xff08), down(0xff08));
  assert.deepEqual(
    b.r.steps.map((s) => s.act),
    [{ action: 'key', keys: 'BackSpace' }],
  );
  // A click between two runs of typing makes two texts.
  const c = recorder();
  c.feed(...keys('ab'), press(1, 1), release(1, 1), ...keys('cd'));
  assert.deepEqual(
    c.r.steps.map((s) => s.act),
    [
      { action: 'type', text: 'ab' },
      { action: 'click', x: 1, y: 1 },
      { action: 'type', text: 'cd' },
    ],
  );
});

test('Alt or Super pressed alone is a step at its release; Shift or Ctrl alone, or one in a chord, is none', () => {
  const { r, made, feed } = recorder();
  // The Windows key (held long enough to repeat), then typing and Return: how a program is opened.
  feed(down(0xffeb), down(0xffeb), up(0xffeb), ...keys('notepad'), down(0xff0d), up(0xff0d));
  // Alt alone, right Super alone, Shift and Ctrl alone.
  feed(down(0xffe9), up(0xffe9), down(0xffec), up(0xffec), down(0xffe1), up(0xffe1), down(0xffe3), up(0xffe3));
  // In a chord, with another modifier, or with a click between: no step of its own.
  feed(down(0xffe9), down(0xff09), up(0xff09), up(0xffe9));
  feed(down(0xffeb), down(0xffe1), up(0xffe1), up(0xffeb));
  feed(down(0xffe3), down(0xffe9), up(0xffe9), up(0xffe3));
  feed(down(0xffeb), press(3, 3), release(3, 3), up(0xffeb));
  // Typing goes on in a new step after it.
  feed(...keys('ab'), down(0xffe9), up(0xffe9), ...keys('cd'));
  assert.deepEqual(
    r.steps.map((s) => s.act),
    [
      { action: 'key', keys: 'super' },
      { action: 'type', text: 'notepad' },
      { action: 'key', keys: 'Return' },
      { action: 'key', keys: 'alt' },
      { action: 'key', keys: 'super' },
      { action: 'key', keys: 'alt+Tab' },
      { action: 'click', x: 3, y: 3 },
      { action: 'type', text: 'ab' },
      { action: 'key', keys: 'alt' },
      { action: 'type', text: 'cd' },
    ],
  );
  // Each wanted its screen as it was made.
  assert.deepEqual(made, [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
});

test('a demonstration holds at most its steps, and says it is full', () => {
  const { r, feed } = recorder();
  for (let i = 0; i < MAX_STEPS + 3; i++) feed(down(0xff0d), up(0xff0d));
  assert.equal(r.steps.length, MAX_STEPS);
  assert.equal(r.full, true);
});

test('keysyms type their characters', () => {
  assert.equal(typedBy(0x41), 'A');
  assert.equal(typedBy(0xe9), 'é');
  assert.equal(typedBy(0x0100_20ac), '€');
  assert.equal(typedBy(0xff0d), null);
});

test('a control character types nothing, and makes no step', () => {
  // C0 (a key event of "\0" comes as 0x01000000), DEL, C1, and a lone surrogate.
  for (const keysym of [0x0100_0000, 0x0100_0001, 0x0100_001f, 0x0100_007f, 0x0100_0080, 0x0100_009f, 0x0100_d800, 0x0100_dfff, 0x7f, 0x9f]) {
    assert.equal(typedBy(keysym), null, keysym.toString(16));
  }
  assert.equal(typedBy(0x0100_00a0), '\u00a0');
  const { r, feed } = recorder();
  feed(...keys('abc'), down(0x0100_0000), up(0x0100_0000), ...keys(' d'));
  assert.deepEqual(
    r.steps.map((s) => s.act),
    [{ action: 'type', text: 'abc d' }],
  );
});

test('the draft request carries each step with its screen and its input, and faults name the steps', () => {
  const { r, feed } = recorder();
  feed(press(5, 5), release(5, 5), ...keys('nginx'), down(0xff0d));
  r.steps[0]!.screen = 'A';
  r.steps[2]!.screen = 'C';
  const inputs = new Map([[2, ' service ']]);
  assert.deepEqual(draftSteps(r.steps, inputs, new Set(), 'END'), [
    { action: 'click', x: 5, y: 5, screen: 'A' },
    { action: 'type', text: 'nginx', input: 'service', screen: 'C' },
    { action: 'key', keys: 'Return', screen: 'C' },
  ]);
  const two = recorder();
  two.feed(...keys('a'), press(1, 1), release(1, 1), ...keys('b'), press(2, 2), release(2, 2), ...keys('c'));
  assert.deepEqual(
    inputFaults(
      two.r.steps,
      new Map([
        [1, 'word'],
        [3, 'word'],
        [5, '42'],
      ]),
    ),
    { bad: [5], twice: [3] },
  );
});

test("a secret's step goes without its text, typing that goes on without its screen, and a step's place with its screen's size", () => {
  const { r, feed } = recorder();
  feed(press(500, 400), release(500, 400), ...keys('alice'), down(0xff09), ...keys('hunter2'), down(0xff0d), ...keys('next'));
  r.steps.forEach((s, i) => {
    s.screen = `S${i}`;
    s.scale = [0.5, 0.25];
  });
  const sent = draftSteps(r.steps, new Map([[2, 'User name'], [4, 'password']]), new Set([4]), 'END');
  assert.deepEqual(sent, [
    { action: 'click', x: 250, y: 100, screen: 'S0' },
    { action: 'type', text: 'alice', input: 'user_name', screen: 'S1' },
    { action: 'key', keys: 'Tab' },
    { action: 'type', secret: true },
    { action: 'key', keys: 'Return', screen: 'S4' },
    { action: 'type', text: 'next', screen: 'S5' },
  ]);
  assert.ok(!JSON.stringify(sent).includes('hunter2'));
});

test('a form filled in with the keyboard alone is shown as the key that sends it found it', () => {
  const r = new Recorder(() => 0);
  const tap = (keysym: number) => {
    const step = r.take({ kind: 'key', keysym, down: true });
    if (step !== null) step.screen = `S${step.id}`;
  };
  for (const c of 'a') tap(c.charCodeAt(0));
  tap(0xff09);
  tap(0x62);
  tap(0xffbf); // F2
  tap(0x63);
  const sent = draftSteps(r.steps, new Map(), new Set(), 'END');
  assert.deepEqual(sent.map((s) => ('keys' in s ? s.keys : 'type')), ['type', 'Tab', 'type', 'F2', 'type']);
  assert.deepEqual(sent.map((s) => s.screen), ['S1', undefined, undefined, 'S4', 'S5']);
});

test("a field's typing is one over the keys that edit it, and ends with what leaves the field", () => {
  const { r, feed } = recorder();
  feed(...keys('alice'), down(0xff09), ...keys('ab'), down(0xff51), ...keys('cd'), down(0xffff), ...keys('e'), down(0xff0d), ...keys('x'), press(1, 1), release(1, 1), ...keys('y'));
  const texts = fieldsOf(r.steps).map((field) => field.map((s) => (s.act.action === 'type' ? s.act.text : '')));
  assert.deepEqual(texts, [['alice'], ['ab', 'cd', 'e'], ['x'], ['y']]);
  // A chord that goes somewhere else ends it: the address bar, the page before.
  const other = recorder();
  other.feed(...keys('ab'), down(0xffe3), down(0x6c), up(0xffe3), ...keys('cd'), down(0xffe9), down(0xff51), up(0xffe9), ...keys('ef'));
  assert.equal(fieldsOf(other.r.steps).length, 3);
});

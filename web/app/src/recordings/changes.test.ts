// What a run submitted, read from its trajectory (changes.ts).

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { parseTrajectory } from '../trajectory.ts';
import { changesOf } from './changes.ts';

const sha = (n: number) => String(n).repeat(64);
const click = (x: number) => ({ type: 'click', x, y: 5 });
const type = (text: string) => ({ type: 'type', text });
const key = (keys: string) => ({ type: 'key', keys });
const wait = { type: 'wait', ms: 1000 };

/** The changes of a run whose calls did `acts`, each answered by the screen of its number. */
function changes(...acts: (readonly object[] | string)[]) {
  const lines = acts.map((actions, k) =>
    JSON.stringify({
      call: {
        call: k,
        t_ms: k * 1000,
        tool: typeof actions === 'string' ? actions : 'act',
        arguments: typeof actions === 'string' ? {} : { actions },
        outcome: 'complete',
        result: { image: { width: 100, height: 50 }, screen: { width: 200, height: 100 } },
        images: [sha(k)],
      },
    }),
  );
  return changesOf(parseTrajectory(lines.join('\n'))).map((c) => [Number(c.sha[0]), c.typed.join('|'), c.x]);
}

test('each form sent is a change: what was typed, and the screen after the press that sent it', () => {
  assert.deepEqual(
    changes(
      [key('ctrl+l'), type('http://rooms.example.com/new'), key('Return'), wait],
      [click(50)],
      [click(50), type('Audit'), click(50), type('04.01.2027'), wait],
      [click(6), wait],
      [click(7), wait, click(50), type('Interviews')],
      [key('Return')],
    ),
    [
      [3, 'Audit|04.01.2027', 0.06],
      [5, 'Interviews', 0],
    ],
  );
});

test('a press that goes to the next field sends nothing, and a secret is only said to be one', () => {
  assert.deepEqual(changes('observe', [click(10), type('alice')], [click(10)], [{ type: 'type_secret', ref: 'otp' }], [click(20)]), [[4, 'alice|•••', 0.2]]);
  assert.deepEqual(changes('observe', [type('a'), click(10)], [type('b'), click(20)]), [[2, 'a|b', 0.2]]);
});

test('the last screen always ends them, also of a run that typed nothing', () => {
  assert.deepEqual(changes('observe', [{ type: 'scroll', x: 1, y: 1 }], 'observe'), [[2, '', 0]]);
  assert.deepEqual(changes([type('a'), key('Return')], [click(40)]), [
    [0, 'a', 0],
    [1, '', 0.4],
  ]);
  assert.deepEqual(changes(), []);
});

test('a change says where its act pressed, across and down the screen it was shown before', () => {
  const call = (k: number, actions: readonly object[] | null) => ({
    call: { call: k, t_ms: k * 1000, tool: actions === null ? 'observe' : 'act', arguments: actions === null ? {} : { actions }, outcome: 'complete', result: { image: { width: 100, height: 50 }, screen: { width: 200, height: 100 } }, images: [sha(k)] },
  });
  const lines = [call(0, null), call(1, [type('a'), { type: 'click', x: 25, y: 40 }])].map((c) => JSON.stringify(c));
  const [change] = changesOf(parseTrajectory(lines.join('\n')));
  assert.deepEqual([change?.x, change?.y], [0.25, 0.8]);
});

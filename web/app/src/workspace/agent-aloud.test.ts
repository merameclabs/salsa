// What the agent panel says aloud of its run: its words as plain
// text, a long answer to its first lines, its request with Salsa's sentence, and a held action in
// the words of the action it was held at; nothing else of its steps.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import type { AgentEvent } from '@salsa/elements';

import { aloudOf, plainText, spoken } from './agent-aloud.ts';

let seq = 0;
const ev = (kind: string, text = '', detail: Record<string, unknown> = {}): AgentEvent => ({ seq: ++seq, kind, text, detail });

test("Markdown's marks aren't read", () => {
  assert.equal(
    plainText('## Disk use\n\nThe disk is **42%** full, and `/var/log` holds *most* of it: see [the docs](https://example.com/a_b).\n\n- one_two\n2. three\n\n---\n```\ndu -sh\n```'),
    'Disk use\nThe disk is 42% full, and /var/log holds most of it: see the docs.\none_two\nthree\ndu -sh',
  );
  assert.equal(plainText('2 * 3 * 4, snake_case_name'), '2 * 3 * 4, snake_case_name');
});

test('a long answer is read to its first lines, and says there is more', () => {
  assert.equal(spoken('Done'), 'Done.');
  assert.equal(spoken('One.\nTwo\n\nThree?'), 'One. Two. Three?');
  assert.equal(spoken('One.\nTwo.\nThree.\nFour.'), 'One. Two. Three. There is more in the agent panel.');
  const long = `${'word '.repeat(100)}end`;
  const said = spoken(long);
  assert.match(said, /^(word ){59}word… There is more in the agent panel\.$/);
  assert.equal(spoken(`Short.\n${'x'.repeat(400)}`), 'Short. There is more in the agent panel.');
});

test("a run's answer, its request and its held action are said in their order, and nothing else", () => {
  const events = [
    ev('started', 'Clean the disk'),
    ev('session', '', { handle: 'sh-1' }),
    ev('model', 'The disk is **42%** full.'),
    ev('usage', '', { tokens: 10 }),
    ev('lease', 'The agent asks for a person', { state: 'agent', request: { kind: 'approval', reason: 'Approve the *cleanup*' } }),
    ev('action', 'run rm -rf /var/tmp/old', { tool: 'shell_run' }),
    ev('confirmation', 'shell.run: rm -rf /var/tmp/old on dev', { approval: 'ap-1' }),
  ];
  assert.deepEqual(aloudOf(events, events.slice(2), 'ap-1'), [
    'The disk is 42% full.',
    'The agent asks you to approve something. The agent says: Approve the cleanup.',
    'The agent wants to run rm -rf /var/tmp/old, waiting for you.',
  ]);
  // Only what is new is said; a confirmation decided meanwhile isn't.
  assert.deepEqual(aloudOf(events, events.slice(5), null), []);
  // A take-over's lease event, and a lease with no request, say nothing.
  const taken = [ev('lease', '', { state: 'person', request: { kind: 'login', reason: 'x' } }), ev('lease', '', { state: 'agent', request: null })];
  assert.deepEqual(aloudOf(taken, taken, null), []);
  // Held with no action said before it: the policy's words.
  const bare = [ev('confirmation', 'keyboard: type secret', { approval: 'ap-2' })];
  assert.deepEqual(aloudOf(bare, bare, 'ap-2'), ['The agent wants to keyboard: type secret, waiting for you.']);
});

test('its ending summary is said when it is not the words it said last', () => {
  const same = [ev('model', 'Cleaned: 3 GB free.'), ev('ended', 'Cleaned: 3 GB free.', { state: 'done' })];
  assert.deepEqual(aloudOf(same, same, null), ['Cleaned: 3 GB free.']);
  const other = [ev('model', 'Looking.'), ev('ended', 'Freed 3 GB.', { state: 'done' })];
  assert.deepEqual(aloudOf(other, other.slice(1), null), ['Freed 3 GB.']);
  const failed = [ev('ended', 'The provider refused', { state: 'failed' })];
  assert.deepEqual(aloudOf(failed, failed, null), []);
});

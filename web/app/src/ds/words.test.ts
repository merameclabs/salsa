// A table's values break between words, and a long word only after its punctuation, or anywhere in
// a part still too long ("admi/n", "frank@example.te/st").

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { WHOLE, pieces } from './words.ts';

const texts = (text: string) => pieces(text).map((piece) => (piece.long ? `<${piece.text}>` : piece.text));

test('a short word, or words of them, is one piece', () => {
  for (const text of ['admin', 'Withdraw', 'admin, ops', 'Nov 30, 2026, 10:15 AM', 'bob@example.test', '127.0.0.1:46711', '']) {
    assert.deepEqual(texts(text), [text]);
  }
});

test('a long word breaks after its punctuation, never inside a short part', () => {
  assert.deepEqual(texts('frank@example.test'), ['frank@', 'example.', 'test']);
  assert.deepEqual(texts('Dana dana@example.test'), ['Dana dana@', 'example.', 'test']);
  assert.deepEqual(texts('web-1.lab.example.com:2222'), ['web-', '1.', 'lab.', 'example.', 'com:', '2222']);
});

test('a part longer than WHOLE breaks anywhere, and only it', () => {
  const run = 'x'.repeat(200);
  assert.deepEqual(texts(run), [`<${run}>`]);
  assert.deepEqual(texts(`Dana ${run} ops`), ['Dana ', `<${run}>`, ' ops']);
  const email = `${'a'.repeat(60)}@${'b'.repeat(63)}.example.test`;
  assert.deepEqual(texts(email), [`<${'a'.repeat(60)}@>`, `<${'b'.repeat(63)}.>`, 'example.', 'test']);
  for (const text of [run, email, `Dana ${run} ops`]) {
    assert.equal(pieces(text).map((piece) => piece.text).join(''), text);
    assert.ok(pieces(text).every((piece) => piece.long === piece.text.length > WHOLE));
  }
});

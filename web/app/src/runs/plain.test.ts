// A model's Markdown as a run's card shows it: plain text.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { plainOf } from './plain.ts';

test("a model's Markdown is its words on a card", () => {
  assert.equal(plainOf('The kernel is **7.0.0-38-generic**, and `/etc` holds 212 entries.'), 'The kernel is 7.0.0-38-generic, and /etc holds 212 entries.');
  assert.equal(plainOf('## Result\n- *one*\n- __two__ and _three_'), 'Result\n- one\n- two and three');
  assert.equal(plainOf('See [the docs](https://example.com/x) and ![a shot](x.png).'), 'See the docs and a shot.');
  assert.equal(plainOf('```sh\nuname -r\n```\nDone.'), 'uname -r\nDone.');
  assert.equal(plainOf('``a `b` c``'), 'a `b` c');
  // What isn't a mark stays: a lone star, snake_case, a product's 2 * 3.
  assert.equal(plainOf('2 * 3 = 6, in snake_case_name, 5*'), '2 * 3 = 6, in snake_case_name, 5*');
  // No markup is made: tags stay as text.
  assert.equal(plainOf('<b>hi</b> **x**'), '<b>hi</b> x');
});

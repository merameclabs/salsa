// The agent panel's Markdown: the forms models write, read into
// blocks and pieces; what isn't one stays as text, and nothing becomes markup.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { blocks, inline } from './markdown.ts';

test('emphasis, code and links are pieces; what is in code stays as it is', () => {
  assert.deepEqual(inline('The kernel is **7.0.0-38-generic**, and `/etc` holds *212* entries.'), [
    'The kernel is ',
    { tag: 'strong', in: ['7.0.0-38-generic'] },
    ', and ',
    { tag: 'code', in: ['/etc'] },
    ' holds ',
    { tag: 'em', in: ['212'] },
    ' entries.',
  ]);
  assert.deepEqual(inline('`a **b** c` and __*both*__'), [{ tag: 'code', in: ['a **b** c'] }, ' and ', { tag: 'strong', in: [{ tag: 'em', in: ['both'] }] }]);
  assert.deepEqual(inline('[the docs](https://example.com/a_b) and [x](javascript:alert(1))'), [
    { tag: 'a', href: 'https://example.com/a_b', in: ['the docs'] },
    ' and ',
    '[x](javascript:alert(1)',
    ')',
  ]);
  // Not marks: a product, snake_case, a lone star.
  assert.deepEqual(inline('2 * 3 in snake_case_name, 5*'), ['2 * 3 in snake_case_name, 5*']);
  // Markup is text.
  assert.deepEqual(inline('<img src=x onerror=alert(1)> **<b>**'), ['<img src=x onerror=alert(1)> ', { tag: 'strong', in: ['<b>'] }]);
});

test('paragraphs keep their line breaks; headings, lists, code and breaks are blocks', () => {
  const md = '## Result\n\nHostname: **box**\nUptime: 3 days\n\n- one\n- `two`\n\n- three\n3. third\n4. fourth\n\n---\n```sh\nuname -r\n\n  # kept\n```\nDone.';
  assert.deepEqual(blocks(md), [
    { tag: 'h', in: ['Result'] },
    { tag: 'p', in: ['Hostname: ', { tag: 'strong', in: ['box'] }, '\nUptime: 3 days'] },
    { tag: 'ul', start: 1, items: [['one'], [{ tag: 'code', in: ['two'] }], ['three']] },
    { tag: 'ol', start: 3, items: [['third'], ['fourth']] },
    { tag: 'hr' },
    { tag: 'pre', text: 'uname -r\n\n  # kept' },
    { tag: 'p', in: ['Done.'] },
  ]);
  // An unclosed fence runs to the end; a plain answer is one paragraph.
  assert.deepEqual(blocks('```\nx'), [{ tag: 'pre', text: 'x' }]);
  assert.deepEqual(blocks('Which word should I type?'), [{ tag: 'p', in: ['Which word should I type?'] }]);
});

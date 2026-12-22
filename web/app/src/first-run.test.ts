// First run's link.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { codeFromFragment, formatCode, normalizeCode } from './first-run.ts';

test("a first-run link's code is read from its fragment, and a typed code is normalized", () => {
  const code = 'K7QM-3XPA-9VHT-2DWR-6NBE';
  assert.equal(codeFromFragment(`#code=${code}`), formatCode(code));
  assert.equal(codeFromFragment(`code=${code}`), formatCode(code));
  assert.equal(codeFromFragment('#code=k7qm3xpa9vht2dwr6nbe'), code);
  assert.equal(codeFromFragment('#x=1&code=K7QM-3XPA'), 'K7QM-3XPA');
  for (const none of ['', '#', '#code=', '#code=%20', '#other=K7QM']) assert.equal(codeFromFragment(none), null, none);
  assert.equal(normalizeCode(' k7qm-3xpa 9vht-2dwr\t6nbe '), 'K7QM3XPA9VHT2DWR6NBE');
  assert.equal(normalizeCode(code), 'K7QM3XPA9VHT2DWR6NBE');
  assert.equal(formatCode('k7qm3xpa9vht2dwr6nbe'), code);
  assert.equal(formatCode(''), '');
});

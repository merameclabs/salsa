// What a host's sshd needs: the form's lines are the docs'.

import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';

import { SSHD_LINES, principalOf } from './ssh-host.ts';

test("the sshd_config lines the ssh form shows are the homelab guide's and the operator guide's", () => {
  for (const doc of ['../../../../docs/homelab.md', '../../../../docs/guides/operator.md']) {
    const text = readFileSync(new URL(doc, import.meta.url), 'utf8');
    assert.ok(text.includes(SSHD_LINES.split('\n').map((l) => `   ${l}`).join('\n')), doc);
  }
});

test('a principal is NAME/USER once the form has both', () => {
  assert.equal(principalOf('db01', 'alice'), 'db01/alice');
  assert.equal(principalOf('', 'alice'), null);
  assert.equal(principalOf('db01', ''), null);
});

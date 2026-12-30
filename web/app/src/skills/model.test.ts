import assert from 'node:assert/strict';
import test from 'node:test';

import type { Skill } from '@salsa/api';

import { INPUT, LIMITS, NAME, aboutOf, firstOf, inputErrorsNow, inputFaults, inputName, lineChanges, lostTargets, namesOf, runRequest, targetsFor, wrongNames } from './model.ts';

const skill: Skill = {
  name: 'restart',
  owner: 'dev',
  owner_name: null,
  description: 'Restart a service',
  instructions: 'Restart it.',
  targets: ['dev-ssh'],
  inputs: ['service', 'host_name'],
  roles: [],
  version: 2,
  editable: true,
  created_at: '2026-11-29T00:00:00Z',
  updated_at: '2026-11-29T00:00:00Z',
  etag: '"x"',
};

test('names are split on spaces and commas, once each, in order', () => {
  assert.deepEqual(namesOf(' change_id, service  change_id\n'), ['change_id', 'service']);
  assert.deepEqual(namesOf('   '), []);
});

test("a skill's inputs left empty or too long are what is wrong, in its order", () => {
  assert.deepEqual(inputFaults(skill, { host_name: '  ', other: 'x' }), [
    { name: 'service', fault: 'empty', length: 0 },
    { name: 'host_name', fault: 'empty', length: 0 },
  ]);
  assert.deepEqual(inputFaults(skill, { service: 'nginx', host_name: 'a' }), []);
  // The server's most is 1,000 characters, trimmed, counted as it counts them (code points).
  assert.deepEqual(inputFaults(skill, { service: ` ${'a'.repeat(1000)} `, host_name: 'é'.repeat(1001) }), [{ name: 'host_name', fault: 'long', length: 1001 }]);
  assert.deepEqual(inputFaults(skill, { service: '😀'.repeat(1000), host_name: 'a' }), []);
});

test("an input's name is made of the words a person gives it", () => {
  assert.equal(inputName(' Change number '), 'change_number');
  assert.equal(inputName('Prénom (client)'), 'prenom_client');
  assert.equal(inputName('2nd reason'), 'nd_reason');
  assert.equal(inputName('42'), '');
  assert.equal(inputName('change_id'), 'change_id');
});

test('a rewrite is told by the lines it added and removed, whatever their numbers', () => {
  const said = (was: string, now: string) => lineChanges(was, now).map((c) => `${c.kind}: ${c.line}`);
  assert.deepEqual(said('1. Open it.\n2. Save.', '1. Open it.\n2. Ask how risky it is.\n\n3. Save.'), ['added: Ask how risky it is.']);
  assert.deepEqual(said('1. Pick Low.', '1. Pick High.'), ['removed: Pick Low.', 'added: Pick High.']);
  assert.deepEqual(said('1. A\n2. B', '1. A\n2. B'), []);
  // A step moved, one said twice, and one of two the same taken away.
  assert.deepEqual(said('1. Open\n2. Fill\n3. Check\n4. Send', '1. Open\n2. Check\n3. Fill\n4. Send'), ['moved: Fill']);
  assert.deepEqual(said('1. Send\n2. Open\n3. Fill', '1. Open\n2. Fill\n3. Send'), ['moved: Send']);
  assert.deepEqual(said('1. Wait\n2. Send', '1. Wait\n2. Send\n3. Wait'), ['added: Wait']);
  assert.deepEqual(said('1. Wait\n2. Send\n3. Wait', '1. Wait\n2. Send'), ['removed: Wait']);
  assert.deepEqual(said('1. Open\n2. Press Submit', '1. Open\n2. Fill in the cost centre\n3. Press Send'), ['removed: Press Submit', 'added: Fill in the cost centre', 'added: Press Send']);
  // The longest there can be are compared too, line by line where they aren't the same.
  const many = (n: string) => Array.from({ length: 5000 }, (_, i) => `${n}${i}`).join('\n');
  assert.equal(lineChanges(many('a'), many('b')).length, 10_000);
  assert.deepEqual(said(many('a'), `${many('a')}\nend`), ['added: end']);
});

test('what the person says is their answers, each with its question, then their words', () => {
  assert.equal(aboutOf(['Which risk?', 'Who?'], [' Low ', ' '], ' Check it. '), 'You asked: “Which risk?” My answer: Low\n\nCheck it.');
  assert.equal(aboutOf(['Which risk?'], [], '  '), '');
});

test('a list of names says its first bad name, else that they are too many', () => {
  assert.deepEqual(wrongNames(['service', 'Change-Id', '9x'], INPUT, 16), { bad: 'Change-Id' });
  assert.deepEqual(wrongNames(['change_id', 'a1'], INPUT, 16), null);
  assert.deepEqual(wrongNames(['a'.repeat(33)], INPUT, 16), { bad: 'a'.repeat(33) });
  assert.deepEqual(wrongNames(['dev-ssh', 'dev_ssh'], NAME, 8), { bad: 'dev_ssh' });
  assert.deepEqual(
    wrongNames(
      Array.from({ length: 9 }, (_, i) => `t${i}`),
      NAME,
      LIMITS.targets,
    ),
    { most: 8 },
  );
  assert.deepEqual(wrongNames([], NAME, 8), null);
});

test('the focus goes to the first field that is wrong, in the order given', () => {
  const order = ['name', 'description', 'inputs', 'targets'] as const;
  assert.equal(firstOf(order, { targets: 'x', inputs: 'y' }), 'inputs');
  assert.equal(firstOf(order, {}), null);
});

test('a skill changed meanwhile loses the targets it no longer names', () => {
  const mine = [{ name: 'dev-ssh' }, { name: 'dev-vnc' }];
  assert.deepEqual(lostTargets({ ...skill, targets: ['dev-vnc'] }, mine, ['dev-ssh', 'dev-vnc']), ['dev-ssh']);
  assert.deepEqual(lostTargets({ ...skill, targets: [] }, mine, ['dev-ssh', 'dev-vnc']), []);
  // A skill that names only targets the person may not use works on none of theirs.
  assert.deepEqual(targetsFor({ ...skill, targets: ['prod-ssh', 'nope-target'] }, mine), []);
  assert.deepEqual(lostTargets({ ...skill, targets: ['prod-ssh'] }, mine, ['dev-ssh']), ['dev-ssh']);
});

test("a run from a skill starts on the skill's targets, or any when it names none", () => {
  const all = [{ name: 'dev-ssh' }, { name: 'dev-vnc' }];
  assert.deepEqual(targetsFor(skill, all), [{ name: 'dev-ssh' }]);
  assert.deepEqual(targetsFor({ ...skill, targets: [] }, all), all);
  assert.deepEqual(targetsFor(null, all), all);
});

test("run_create's body names the skill and only its inputs, trimmed, and a task only when there is one", () => {
  assert.deepEqual(runRequest('Do it', { target: 'dev-ssh' }, null, {}, ''), { task: 'Do it', target: 'dev-ssh' });
  assert.deepEqual(runRequest('', { target: 'dev-ssh' }, skill, { service: ' nginx ', host_name: 'a', other: 'x' }, 'claude'), {
    skill: 'restart',
    inputs: { service: 'nginx', host_name: 'a' },
    target: 'dev-ssh',
    provider: 'claude',
  });
  assert.deepEqual(runRequest('Only the replica', { targets: ['dev-ssh', 'b'] }, skill, { service: 's', host_name: 'h' }, ''), {
    skill: 'restart',
    inputs: { service: 's', host_name: 'h' },
    task: 'Only the replica',
    targets: ['dev-ssh', 'b'],
  });
});

test("after a refusal, a skill's inputs are checked as it is now", () => {
  const required = (name: string) => `Fill in ${name}.`;
  // It gained `zone` while the form was open: the server says it is required, the form shows it.
  const gained = { ...skill, inputs: ['service', 'host_name', 'zone'] };
  assert.deepEqual(inputErrorsNow(gained, { service: 'nginx', host_name: 'a' }, { zone: 'is required' }, required), {
    errors: { zone: 'Fill in zone.' },
    unplaced: [],
  });
  // The server's answer named only `zone`, but the skill read again has `region` too, empty.
  const more = { ...skill, inputs: ['service', 'region', 'zone'] };
  assert.deepEqual(inputErrorsNow(more, { service: 'nginx', host_name: 'a', zone: 'x'.repeat(1001) }, { zone: 'must be 1 to 1000 characters, with no NUL', host_name: "isn't an input of skill restart" }, required).errors, {
    region: 'Fill in region.',
    zone: 'must be 1 to 1000 characters, with no NUL',
  });
  // It lost `host_name`: no error is filed under a field the form no longer has.
  const lost = { ...skill, inputs: ['service', 'region'] };
  const now = inputErrorsNow(lost, { service: 'nginx', host_name: 'a' }, { host_name: "isn't an input of skill restart", region: 'is required' }, required);
  assert.deepEqual(now.errors, { region: 'Fill in region.' });
  assert.deepEqual(now.unplaced, ["host_name: isn't an input of skill restart"]);
});

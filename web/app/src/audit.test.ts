// The audit log's filters (Live sessions and the audit log), in a time zone that isn't UTC and isn't on the hour.

process.env.TZ = 'Asia/Kolkata';

import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';

import { has } from './messages/index.ts';

import { NO_AUDIT_FILTER, auditBackwards, auditFilterOf, auditFilterQuery, auditQuery, detailParts } from './audit.ts';

test("an audit filter becomes the log's query, its days local midnights", () => {
  const filter = auditFilterOf(new URLSearchParams('action=session.&actor=alice%40example.test&subject=s-1&from=2026-11-23&to=2026-11-24&junk=1'));
  assert.deepEqual(filter, { action: 'session.', actor: 'alice@example.test', subject: 's-1', from: '2026-11-23', to: '2026-11-24' });
  assert.deepEqual(auditQuery(filter), {
    action: 'session.',
    actor: 'alice@example.test',
    subject: 's-1',
    since: '2026-11-22T18:30:00.000Z',
    until: '2026-11-24T18:30:00.000Z',
  });
  assert.equal(auditFilterQuery(filter), 'action=session.&actor=alice%40example.test&subject=s-1&from=2026-11-23&to=2026-11-24');
  assert.deepEqual(auditFilterOf(new URLSearchParams('action=&actor=')), NO_AUDIT_FILTER);
  assert.equal(auditFilterQuery(NO_AUDIT_FILTER), '');
  assert.deepEqual(auditQuery(NO_AUDIT_FILTER), {});
  assert.deepEqual(auditQuery({ ...NO_AUDIT_FILTER, from: 'nope' }), {});
});

test('To before From is backwards; the same day is not', () => {
  assert.equal(auditBackwards({ ...NO_AUDIT_FILTER, from: '2026-11-24', to: '2026-11-23' }), true);
  assert.equal(auditBackwards({ ...NO_AUDIT_FILTER, from: '2026-11-24', to: '2026-11-24' }), false);
  assert.equal(auditBackwards({ ...NO_AUDIT_FILTER, to: '2026-11-23' }), false);
});

/** A detail's member that is no name. */
const plain = (key: string, text: string) => ({ key, text, id: null });

test("an entry's detail reads as its members in order, nulls left out", () => {
  assert.deepEqual(detailParts({ owner: 'u-1', target: 'dev-ssh' }), [plain('owner', 'u-1'), plain('target', 'dev-ssh')]);
  assert.deepEqual(detailParts({ entries: 3, action: null, roles: ['a', 'b'] }), [plain('entries', '3'), plain('roles', '["a","b"]')]);
  assert.deepEqual(detailParts({}), []);
});

test("a detail's owner the entry names is shown as who that is, and keeps its id", () => {
  const names = { 'u-1': 'erin@example.test' };
  assert.deepEqual(detailParts({ owner: 'u-1', target: 'dev-ssh' }, names), [{ key: 'owner', text: 'erin@example.test', id: 'u-1' }, plain('target', 'dev-ssh')]);
  // An id the entry names no one for stays as it is; so does anything that isn't a string, and a
  // value that is only the name of one of an object's own members.
  assert.deepEqual(detailParts({ owner: 'u-2', n: 1 }, names), [plain('owner', 'u-2'), plain('n', '1')]);
  assert.deepEqual(detailParts({ owner: 'toString' }, names), [plain('owner', 'toString')]);
  assert.deepEqual(detailParts({ owner: 'u-1' }, { 'u-1': 7 }), [plain('owner', 'u-1')]);
  assert.deepEqual(detailParts({ owner: 'u-1' }, { 'u-1': '' }), [plain('owner', 'u-1')]);
  // Only the owner is a principal: a target named as the owner's id is shown as it is named.
  assert.deepEqual(detailParts({ owner: 'u-1', target: 'u-1' }, names), [{ key: 'owner', text: 'erin@example.test', id: 'u-1' }, plain('target', 'u-1')]);
});

test('every action the server audits has a short phrase in the audit log (ux-live-audit)', () => {
  // The actions are `Event::action`'s, in salsa-control's audit.rs: a new one needs its phrase.
  const source = readFileSync(new URL('../../../crates/salsa-control/src/audit.rs', import.meta.url), 'utf8');
  const body = source.slice(source.indexOf('pub fn action(&self)'));
  const actions = [...body.slice(0, body.indexOf('\n    }\n')).matchAll(/=> "([a-z_]+\.[a-z_.]+)"/g)].map((m) => m[1]!);
  assert.ok(actions.length >= 50, `found ${actions.length} actions`);
  assert.ok(actions.includes('session.ended') && actions.includes('audit.exported'));
  assert.deepEqual(
    actions.filter((action) => !has(`audit.what.${action}`)),
    [],
  );
});

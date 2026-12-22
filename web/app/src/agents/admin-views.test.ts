// Agents' access for admins' words and rules.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import type { AdminClient, AdminMail, SettingsKey } from '@salsa/api';

import { CLIENT_ID, grantRows, mailInUseText, mailSavedText, rangeText, sectionTitle, settingText, urisOf } from './admin-views.ts';

const key = (over: Partial<SettingsKey>): SettingsKey => ({ key: 'k', value: null, default: null, min: null, max: null, redacted: false, ...over });

test("a pre-registration's redirect URIs are split on spaces, commas and lines, each once", () => {
  assert.deepEqual(urisOf(' https://a.example/cb,https://b.example/cb\nhttps://a.example/cb  '), ['https://a.example/cb', 'https://b.example/cb']);
  assert.deepEqual(urisOf('   '), []);
});

test("a client ID is a name by the server's rule", () => {
  for (const ok of ['my-app', 'a', '0', 'a'.repeat(63)]) assert.ok(CLIENT_ID.test(ok), ok);
  for (const bad of ['', 'My-app', '-app', 'a'.repeat(64), 'https://app.example/cimd', 'a_b']) assert.ok(!CLIENT_ID.test(bad), bad);
});

test("every client's grants are a row each, by client", () => {
  const grant = (id: string) => ({ id, user: 'u', who: 'w', assurance: 'registered', created_at: '', last_used_at: null, targets: null, agent: id, sessions: 0, jobs: 0, killed: null }) as const;
  const client = (client_id: string, ids: string[]) => ({ client_id, grants: ids.map(grant) }) as unknown as AdminClient;
  const rows = grantRows([client('a', ['g1', 'g2']), client('b', []), client('c', ['g3'])]);
  assert.deepEqual(rows.map((r) => [r.client.client_id, r.grant.id]), [['a', 'g1'], ['a', 'g2'], ['c', 'g3']]);
});

test('a setting is told in words, a secret never', () => {
  assert.equal(settingText(key({ value: 1200 })), '1200');
  assert.equal(settingText(key({ value: true })), 'Yes');
  assert.equal(settingText(key({ value: false })), 'No');
  assert.equal(settingText(key({ value: [] })), 'None');
  assert.equal(settingText(key({ value: ['openid', 'email'] })), 'openid, email');
  assert.equal(settingText(key({ value: null })), 'Not set');
  assert.equal(settingText(key({ value: null, redacted: true })), 'Set, never shown');
  assert.equal(settingText(key({ value: 'https://siem.example/a', redacted: true })), 'https://siem.example/a (its credentials not shown)');
  assert.equal(rangeText(key({ min: 1, max: 1000 })), '1 to 1000');
  assert.equal(rangeText(key({})), '');
});

test("a section's heading names its table", () => {
  assert.equal(sectionTitle({ table: 'server', name: null, keys: [] }), 'The server');
  assert.equal(sectionTitle({ table: 'limits', name: null, keys: [] }), '[limits]');
  assert.equal(sectionTitle({ table: 'witness', name: 'siem', keys: [] }), '[[witness]] siem');
});

const mailSettings = (host: string, port: number) => ({ host, port, security: 'none' as const, user: null, from: 'salsa@example.test' });
const appMail = (host: string, port: number): AdminMail['app'] => ({
  settings: mailSettings(host, port),
  password: { set: false, updated_at: null },
  updated_at: '2026-12-04T00:00:00Z',
  etag: '"a"',
});

test('a save while the config names [smtp] says the config still wins, as the in-use line does', () => {
  const both: AdminMail = { in_use: 'config', config: mailSettings('config.example', 2525), app: appMail('app.example', 25), etag: '"a"' };
  assert.equal(mailInUseText(both), 'Mail goes through config.example:2525, which the server’s configuration names ([smtp]): it wins over what is set here until it names none.');
  assert.equal(mailSavedText(both), 'Saved, and kept: the server’s configuration names its own ([smtp]), so mail still goes through config.example:2525 until it names none.');
  assert.doesNotMatch(mailSavedText(both), /from now on/);
  const app: AdminMail = { in_use: 'app', config: null, app: appMail('app.example', 25), etag: '"a"' };
  assert.equal(mailInUseText(app), 'Mail goes through app.example:25, set here.');
  assert.equal(mailSavedText(app), 'Saved. Mail goes out through it from now on.');
  assert.equal(mailInUseText({ in_use: 'none', config: null, app: null, etag: null }), 'No mail server is set up: no one is e-mailed.');
});

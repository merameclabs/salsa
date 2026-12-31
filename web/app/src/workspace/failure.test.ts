// A session that fails says why in a person's words:
// every code a session's failure can carry has a sentence, and the list is pinned against the
// lists the server keeps (the SWP spec's and the adapters'), so a new code without words fails here.

import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';

import { t } from '../messages/index.ts';
import { FAILURES, failureText, reopens, whyIn } from './failure.ts';

const ROOT = new URL('../../../../', import.meta.url);
const read = (file: string) => readFileSync(new URL(file, ROOT), 'utf8');

/** The text between `start` and the first `end` after it. */
function between(text: string, start: string, end: string): string {
  const from = text.indexOf(start);
  assert.ok(from >= 0, `${start} not found`);
  const to = text.indexOf(end, from);
  assert.ok(to >= 0, `${end} not found after ${start}`);
  return text.slice(from, to);
}

/** Each backquoted lowercase word of `text`. */
function quoted(text: string): string[] {
  return [...text.matchAll(/`([a-z][a-z_]*)`/g)].map((m) => m[1] ?? '');
}

/** The codes the server names (the SWP's spec, the adapters'), each list with where it is. The
 * client's own (a failed launch, a lost connection) are failure.ts's to list. */
function theirs(): Record<string, string[]> {
  const ipc = between(read('crates/salsa-ipc/src/lib.rs'), 'impl FailCode {', '\n}\n');
  const swp = read('crates/salsa-proto/README.md');
  // The sentences name a few words that aren't codes: `Open`'s fields, a kind, a ticket's kind,
  // `Closed`'s fields and the reasons that aren't failures.
  const words = new Set(['cols', 'rows', 'egress', 'size', 'rdp', 'view', 'reason', 'exit_status', 'exit_signal', 'exit', 'client_closed']);
  const codes = (from: string, to: string) => quoted(between(swp, from, to)).filter((w) => !words.has(w));
  const open = codes('A failed `Open`', 'The connection stays open.');
  const order = codes('is checked in this order:', '- **Opening:**');
  const decode = quoted(between(swp, '| Level | Codes |', 'Every channel'));
  const closed = codes('| 9 | `Closed` |', '\n');
  return {
    "salsa-ipc's FailCode": [...ipc.matchAll(/=> "([a-z_]+)"/g)].map((m) => m[1] ?? ''),
    "SWP §5's Closed reasons": closed,
    "SWP §7a's failed Open": open,
    "SWP §7a's checks of an attachment": order,
    "SWP §8's decode errors": decode,
  };
}

test('every code a session can fail with is listed, and each list read is whole', () => {
  const listed = new Set(FAILURES);
  assert.equal(listed.size, FAILURES.length, 'a code is listed twice');
  for (const [where, codes] of Object.entries(theirs())) {
    // Each list read has codes, so a moved heading fails here, not silently.
    assert.ok(codes.length >= 3, `${where}: read ${codes.length} codes`);
    for (const code of codes) assert.ok(listed.has(code), `${where} names ${code}, which failure.ts doesn't list`);
  }
});

test('each listed code has a sentence of its own, for an admin and for anyone else', () => {
  for (const code of FAILURES) {
    for (const admin of [false, true]) {
      const text = failureText(code, admin);
      assert.notEqual(text, t('session.error.other', { code }), `${code} has no words`);
      assert.doesNotMatch(text, /\b[a-z]+_[a-z_]+\b/, `${code}: its words name a code`);
      assert.match(text, /^[A-Z].*\.$/, `${code}: a sentence`);
    }
  }
});

test('the reasons a person setting a target up meets say what to do, and where', () => {
  for (const code of ['auth_failed', 'host_key_mismatch', 'certificate_mismatch', 'target_unreachable', 'target_unsupported']) {
    assert.match(failureText(code, true), /under Connections|Change its settings/, `${code}: an admin is told where`);
    assert.match(failureText(code, false), /ask an admin/i, `${code}: anyone else is told whom to ask`);
    assert.notEqual(failureText(code, true), failureText(code, false), code);
  }
  assert.equal(
    failureText('auth_failed', false),
    'The target refused the sign-in: a password, key or answer was wrong, or none is set. Reopen to try again; if it goes on, ask an admin to check its password.',
  );
  assert.match(failureText('auth_failed', true), /password secret on its connection under Connections\.$/);
  assert.match(failureText('host_key_mismatch', true), /set its new pin on its connection under Connections\.$/);
  // The protocol's own faults share their words.
  assert.equal(failureText('truncated', false), failureText('ticket_used', false));
});

test("a Proxmox console that didn't open says what Proxmox refused, not what a dial or a sign-in does", () => {
  for (const [code, why] of [
    ['target_unreachable', 'proxmox_not_running'],
    ['target_unreachable', 'proxmox_refused'],
    ['auth_failed', 'proxmox_token'],
  ] as const) {
    assert.equal(whyIn({ proxmox: why }), why);
    for (const admin of [false, true]) {
      const text = failureText(code, admin, null, why);
      assert.match(text, /Proxmox/, `${why}, admin ${admin}`);
      assert.notEqual(text, failureText(code, admin), `${why}: its own words, admin ${admin}`);
      assert.doesNotMatch(text, /\b[a-z]+_[a-z_]+\b/, `${why}: its words name a code`);
      assert.match(text, /^[A-Z].*\.$/, `${why}: a sentence`);
    }
    assert.match(failureText(code, false, null, why), /ask an admin/i, `${why}: anyone else is told whom to ask`);
    assert.notEqual(failureText(code, true, null, why), failureText(code, false, null, why), why);
  }
  assert.match(failureText('target_unreachable', true, null, 'proxmox_not_running'), /Start it in Proxmox, then reopen it\.$/);
  assert.match(failureText('auth_failed', true, null, 'proxmox_token'), /Authorization header under Connections/);
});

test("a certificate Salsa doesn't trust: an admin is shown the one presented, and no one is told a pin exists", () => {
  // A vnc target with no pin on a VeNCrypt server fails certificate_mismatch too.
  const sha = '0123456789abcdef'.repeat(4);
  for (const admin of [false, true]) {
    const text = failureText('certificate_mismatch', admin);
    assert.match(text, /none is pinned yet/, `admin ${admin}`);
    assert.doesNotMatch(text, /the one pinned/, `admin ${admin}`);
  }
  assert.match(failureText('certificate_mismatch', true), /server’s log/);
  const shown = failureText('certificate_mismatch', true, sha);
  assert.match(shown, new RegExp(`with SHA-256 ${sha}: none is pinned yet,`));
  assert.match(shown, /set it as the certificate pin on its connection under Connections\.$/);
  // Only an admin's words name it, and only for that code.
  assert.equal(failureText('certificate_mismatch', false, sha), failureText('certificate_mismatch', false));
  assert.equal(failureText('auth_failed', true, sha), failureText('auth_failed', true));
});

test("a server without what the target needs: an admin is told VNC's VeNCrypt X.509, and that a pinned target takes only it", () => {
  const text = failureText('target_unsupported', true);
  assert.match(text, /VeNCrypt with an X\.509 certificate/);
  assert.match(text, /only VeNCrypt’s X\.509 when its connection pins a certificate/);
  assert.match(text, /RDP needs Network Level Authentication\.$/);
});

test('a server that draws in a way Salsa doesn’t show: the person is told that, not what a sign-in needs', () => {
  // @salsa/client's salsa-error carries why as `unsupported` (its error-message.test.ts pins that).
  assert.equal(whyIn({ unsupported: 'legacy' }), 'legacy');
  assert.equal(whyIn({ unsupported: 'drawing' }), 'drawing');
  for (const why of ['legacy', 'drawing'] as const) {
    for (const admin of [false, true]) {
      const text = failureText('target_unsupported', admin, null, why);
      assert.notEqual(text, failureText('target_unsupported', admin), `${why}, admin ${admin}`);
      assert.doesNotMatch(text, /Network Level Authentication|VeNCrypt/, `${why}, admin ${admin}`);
      assert.match(text, /^[A-Z].*\.$/);
    }
    // xrdp hosts: a legacy host's lean target opens full from then on, so anyone reopens it.
    const next = why === 'legacy' ? /Salsa has switched to it\. Reopen it\.$/ : /Ask an admin/;
    assert.match(failureText('target_unsupported', false, null, why), next);
  }
  // The person needs only what to do; why is the admin's to read.
  assert.equal(failureText('target_unsupported', false, null, 'legacy'), 'This desktop needs another kind of session, and Salsa has switched to it. Reopen it.');
  assert.match(failureText('target_unsupported', true, null, 'legacy'), /graphics pipeline, which only a full session shows/);
  assert.match(failureText('target_unsupported', true, null, 'legacy'), /this connection’s sessions are lean\. Salsa opens its sessions full from now on: reopen it\.$/);
  assert.match(failureText('target_unsupported', true, null, 'drawing'), /RemoteFX or NSCodec, drawing orders, or a graphics codec/);
  // Only target_unsupported's words change.
  assert.equal(failureText('target_protocol', true, null, 'legacy'), failureText('target_protocol', true));
});

test('a computer that waits for an admin says so, and names Admit for an admin, not a dial’s causes', () => {
  // @salsa/client's salsa-error carries it as `unreachable` (its error-message.test.ts pins that).
  assert.equal(whyIn({ unreachable: 'waiting' }), 'waiting');
  for (const admin of [false, true]) {
    const text = failureText('target_unreachable', admin, null, 'waiting');
    assert.match(text, /^This computer waits for an admin to admit it, and nobody can open it until then\./);
    assert.doesNotMatch(text, /address|port|off/, `admin ${admin}`);
  }
  assert.match(failureText('target_unreachable', true, null, 'waiting'), /Admit it under Connections \(its row’s Admit\), then reopen it\.$/);
  assert.match(failureText('target_unreachable', false, null, 'waiting'), /Ask an admin to admit it\.$/);
  // A computer whose Salsa client isn't connected: that, not an address nobody gave it.
  assert.equal(whyIn({ unreachable: 'offline' }), 'offline');
  for (const admin of [false, true]) {
    const text = failureText('target_unreachable', admin, null, 'offline');
    assert.match(text, /^This computer’s Salsa client isn’t connected: /);
    assert.doesNotMatch(text, /address|port/, `admin ${admin}`);
  }
  // Only target_unreachable's words change with it, and its own change with no other.
  assert.equal(failureText('target_unsupported', true, null, 'waiting'), failureText('target_unsupported', true));
  assert.equal(failureText('target_unreachable', true, null, 'legacy'), failureText('target_unreachable', true));
  assert.equal(failureText('target_closed', false, null, 'waiting'), failureText('target_closed', false));
});

test("a code the app doesn't know still says it, and a code named like a message's key isn't one", () => {
  assert.equal(failureText('brand_new', false), 'The session failed (brand_new). Reopen to try again; if it goes on, give an admin that code.');
  assert.equal(failureText('brand_new', true), 'The session failed (brand_new). Reopen to try again; if it goes on, give an admin that code.');
  assert.equal(failureText('other', false), 'The session failed (other). Reopen to try again; if it goes on, give an admin that code.');
  assert.equal(failureText('protocol', true), failureText('truncated', true));
});

test('an end a Reopen can only meet again offers none, and says why without asking for one; any other keeps it', () => {
  // Access taken away, the target removed, the account
  // turned off, or a target the person may not use (what a Reopen after those met).
  for (const code of ['access_revoked', 'target_removed', 'revoked', 'unknown_target', 'not_found', 'forbidden']) {
    assert.ok(FAILURES.includes(code), code);
    assert.equal(reopens(code), false, code);
    for (const admin of [false, true]) assert.doesNotMatch(failureText(code, admin), /reopen|try again/i, `${code}, admin ${admin}`);
  }
  for (const code of [null, 'connection_lost', 'target_closed', 'target_unreachable', 'adapter_failed', 'node_lost', 'ended_by_admin', 'busy', 'brand_new']) {
    assert.equal(reopens(code), true, String(code));
  }
  assert.equal(failureText('target_removed', false), 'An admin removed this target, which ended this session.');
  assert.notEqual(failureText('target_removed', false), failureText('access_revoked', false));
});

test('an RDS broker’s redirect that wasn’t followed says its own cause and fix, never the broker’s (the target’s)', () => {
  // @salsa/client's salsa-error carries the server's word as `redirect`, with its own code alone
  // (its connection.test.ts pins that).
  const cases = [
    ['target_unsupported', 'no_session_hosts', /lists no session hosts/],
    ['target_unsupported', 'unnamed_session_host', /by address alone/],
    ['target_denied', 'unlisted_session_host', /isn’t one of its session hosts/],
    ['certificate_mismatch', 'session_host_pin', /isn’t its pin; the broker’s is fine/],
    ['target_protocol', 'redirected_again', /follows an RDS broker once/],
  ] as const;
  for (const [code, word, admins] of cases) {
    assert.equal(whyIn({ redirect: word }), word);
    const admin = failureText(code, true, null, word);
    assert.match(admin, admins);
    assert.match(admin, /Session hosts|server’s log/);
    // Never the target's own fix: its address, its pin, NLA, a retry.
    assert.doesNotMatch(admin, /loopback|metadata|Network Level Authentication|set it as the certificate pin on its connection|Try again/);
    const everyone = failureText(code, false, null, word);
    assert.match(everyone, /RDS broker.*Ask an admin to check its session hosts\.$/);
    assert.doesNotMatch(everyone, /Network Level Authentication|Try again/);
  }
  // A redirect's word is the why over any other the event carries; with none, there is none.
  assert.equal(whyIn({ redirect: 'no_session_hosts', unsupported: 'legacy' }), 'no_session_hosts');
  assert.equal(whyIn({}), null);
});

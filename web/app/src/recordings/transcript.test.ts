import assert from 'node:assert/strict';
import { test } from 'node:test';

import { plainCast } from './transcript.ts';

const WORDS = { held: 'Waited for a person to confirm it.', confirmed: 'Confirmed.', declined: 'Declined.', expired: 'Nobody answered in time.' };
const HEADER = '{"version":2,"width":120,"height":40,"timestamp":1798690110,"title":"prod-ssh · s-1","env":{"TERM":"xterm-256color"}}';
const out = (t: number, text: string) => JSON.stringify([t, 'o', text]);
const call = (t: number, n: number, line: string) => out(t, `\r\n\u001b[1m${line}\u001b[0m\u001b[2m  #${n}\u001b[0m\r\n`);
const refused = (t: number, n: number, ap: string) =>
  out(t, `\u001b[1;31m#${n} failed:\u001b[0m approval_required: Confirm: agent run ru-1 (run) wants to run "df -h /" on prod-ssh (held by confirm-prod). Confirm it at https://salsa.example.com/app/confirmations/${ap}, wait with wait_event (approval_id ${ap}), then make the same call again.\r\n`);
const heard = (t: number, event: string, ap: string, status: string) => out(t, `event=${event} approval={"id":"${ap}","status":"${status}","expires_at":"2026-12-31T04:13:30Z"}\r\n`);
const note = (t: number, text: string) => out(t, `\u001b[2m${text}\u001b[0m\r\n`);

test('a held command that was confirmed reads as a wait and its answer, with no failure, id or timeout', () => {
  const cast = [
    HEADER,
    call(0.06, 1, 'opens the session'),
    call(0.09, 2, '$ df -h /'),
    refused(0.1, 2, 'ap-1'),
    call(0.11, 3, 'wait_event approval_id=ap-1 timeout_ms=25000'),
    heard(25.11, 'timeout', 'ap-1', 'pending'),
    call(25.12, 4, 'wait_event approval_id=ap-1 timeout_ms=25000'),
    heard(36.53, 'approval_decided', 'ap-1', 'confirmed'),
    call(36.54, 5, '$ df -h /'),
    out(36.63, 'Filesystem      Size  Used Avail Use% Mounted on\r\n'),
    note(36.63, '[exited 0]'),
    '',
  ].join('\n');
  const want = [
    HEADER,
    call(0.06, 1, 'opens the session'),
    call(0.09, 2, '$ df -h /'),
    note(0.1, 'Waited for a person to confirm it.'),
    note(36.53, 'Confirmed.'),
    call(36.54, 5, '$ df -h /'),
    out(36.63, 'Filesystem      Size  Used Avail Use% Mounted on\r\n'),
    note(36.63, '[exited 0]'),
    '',
  ].join('\n');
  const plain = plainCast(cast, WORDS);
  assert.equal(plain, want);
  assert.doesNotMatch(plain, /failed|approval|wait_event|timeout|ap-1/);
});

test('a declined or unanswered confirmation says so, and MCP’s held reply reads the same', () => {
  const mcp = out(1, "\r\n\u001b[1;31m#2 failed:\u001b[0m it waits for a person's confirmation\r\n");
  assert.equal(plainCast(mcp, WORDS), out(1, '\r\n\u001b[2mWaited for a person to confirm it.\u001b[0m\r\n'));
  assert.equal(plainCast(heard(2, 'approval_decided', 'ap-1', 'declined'), WORDS), note(2, 'Declined.'));
  assert.equal(plainCast(heard(2, 'approval_decided', 'ap-1', 'expired'), WORDS), note(2, 'Nobody answered in time.'));
  assert.equal(plainCast(heard(2, 'approval_decided', 'ap-1', 'used'), WORDS), note(2, 'Confirmed.'));
});

test('what it doesn’t know stays as the server wrote it', () => {
  const kept = [
    HEADER,
    // A call that did fail.
    out(1, '\u001b[1;31m#2 failed:\u001b[0m policy_denied: no rule allows it\r\n'),
    // A wait for something else, and what it heard.
    call(2, 3, 'wait_event timeout_ms=0'),
    out(3, 'event=timeout\r\n'),
    // An answer of a status it has no words for, a mark, and a line that isn't JSON.
    heard(4, 'approval_decided', 'ap-1', 'new'),
    JSON.stringify([5, 'm', 'input resumed']),
    'not json',
    // A command's own output that looks like a wait's.
    out(6, 'event=timeout approval=none\r\n'),
  ].join('\n');
  assert.equal(plainCast(kept, WORDS), kept);
});

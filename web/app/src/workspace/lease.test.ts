import assert from 'node:assert/strict';
import { test } from 'node:test';

import { t } from '../messages/index.ts';
import { HELD_MS, askTakeOver, claimHeld, claimTakeOver, forgetTakeOver, handKey, handTakes, holdAcrossReload, keptFromAgent, leaseButtons, leaseAsks, leaseHandle, leaseKey, leaseRequestView, onTakeOverAsked, requestKey } from './lease.ts';

test('the lease bar says who acts, and offers what each state and role allow', () => {
  for (const role of ['viewer', null] as const) {
    assert.equal(t(leaseKey('agent', role)), 'The agent is in control.');
    assert.deepEqual(leaseButtons('agent', role), { pause: true, takeOver: true, handBack: false });
    assert.equal(t(leaseKey('paused', role)), 'Paused: no one is in control.');
    assert.deepEqual(leaseButtons('paused', role), { pause: false, takeOver: true, handBack: true });
    assert.equal(t(leaseKey('person', role)), 'Another tab or person is in control.');
    assert.deepEqual(leaseButtons('person', role), { pause: false, takeOver: true, handBack: true });
  }
  assert.equal(t(leaseKey('person', 'controller')), 'You are in control.');
  assert.deepEqual(leaseButtons('person', 'controller'), { pause: false, takeOver: false, handBack: true });
});

test("a press or a key takes over only a watched agent's desktop no person holds, with the preference on", () => {
  // The agent acts, or it is paused: a watcher's hand takes over.
  assert.equal(handTakes('agent', 'viewer', true, true), true);
  assert.equal(handTakes('paused', 'viewer', true, true), true);
  // The preference off; not watching (the session isn't open, or the attachment has no slot).
  assert.equal(handTakes('agent', 'viewer', true, false), false);
  assert.equal(handTakes('agent', 'viewer', false, true), false);
  assert.equal(handTakes('agent', null, true, true), false);
  // A person holds it: this tab (its keys are the desktop's), or another, whom a stray click
  // never takes it from.
  assert.equal(handTakes('person', 'controller', true, true), false);
  assert.equal(handTakes('person', 'viewer', true, true), false);
});

test('Escape counts towards a pause, a modifier alone and the escape chord go on, any other key takes over', () => {
  const chord = 'Ctrl+Alt+Shift+Enter';
  assert.equal(handKey('Escape', null, chord), 'escape');
  for (const key of ['Control', 'Shift', 'Alt', 'AltGraph', 'Meta', 'CapsLock']) assert.equal(handKey(key, null, chord), 'pass', key);
  assert.equal(handKey('Enter', chord, chord), 'pass');
  assert.equal(handKey('Enter', 'Ctrl+Alt+Enter', chord), 'take');
  for (const key of ['a', 'Enter', 'Tab', ' ', 'F5', 'ArrowUp']) assert.equal(handKey(key, null, chord), 'take', key);
});

test("the agent's request reads as Salsa's sentence, whatever its kind", () => {
  assert.equal(t(requestKey('login')), 'The agent asks you to sign in.');
  assert.equal(t(requestKey('2fa')), 'The agent asks you to enter a second factor.');
  assert.equal(t(requestKey('captcha')), 'The agent asks you to solve a CAPTCHA.');
  assert.equal(t(requestKey('approval')), 'The agent asks you to approve something.');
  assert.equal(t(requestKey('other')), 'The agent asks you for help.');
  // A kind a newer server sends reads as other's, never as undefined.
  assert.equal(t(requestKey('constructor')), 'The agent asks you for help.');
});

test("a watch id's handle", () => {
  assert.equal(leaseHandle('sh-0123456789abcdef01234567'), 'sh-0123456789abcdef01234567');
  assert.equal(leaseHandle('sh-0123456789abcdef01234567/j-0123456789abcdef01234567'), 'sh-0123456789abcdef01234567');
});

test('a take-over asked with no tab open is the next tab\'s, once', () => {
  assert.equal(claimTakeOver('sh-1'), false);
  assert.equal(askTakeOver('sh-1'), false);
  assert.equal(claimTakeOver('sh-2'), false);
  assert.equal(claimTakeOver('sh-1'), true);
  assert.equal(claimTakeOver('sh-1'), false);
});

test('a take-over asked of an open tab reaches it, and leaves nothing for a later tab', () => {
  // With the session's tab open, the panel's Take over did nothing, and the request
  // it left made a tab opened later by Watch take over.
  let taken = 0;
  const leave = onTakeOverAsked('sh-3', () => (taken += 1));
  assert.equal(askTakeOver('sh-3'), true);
  assert.equal(taken, 1);
  assert.equal(askTakeOver('sh-3'), true);
  assert.equal(taken, 2);
  assert.equal(claimTakeOver('sh-3'), false);
  // Another session's tab hears nothing of it.
  assert.equal(askTakeOver('sh-4'), false);
  assert.equal(taken, 2);
  forgetTakeOver('sh-4');
  // Closed, the tab hears no more; the next request waits for a tab again.
  leave();
  assert.equal(askTakeOver('sh-3'), false);
  assert.equal(taken, 2);
  forgetTakeOver('sh-3');
});

test('a take-over no tab took is forgotten', () => {
  assert.equal(askTakeOver('sh-5'), false);
  forgetTakeOver('sh-5');
  assert.equal(claimTakeOver('sh-5'), false);
});

// The old page's lease bar tests that `31.web.unit-required` and `46.web.unit-required`
// name, asked of the app's lease bar under the same titles.

test('the lease bar offers what each lease state and role allow', () => {
  // The agent holds it: anyone may take over or pause, no one hand back.
  for (const role of ['viewer', 'controller'] as const) {
    assert.equal(t(leaseKey('agent', role)), 'The agent is in control.');
    assert.deepEqual(leaseButtons('agent', role), { takeOver: true, handBack: false, pause: true });
    assert.equal(t(leaseKey('paused', role)), 'Paused: no one is in control.');
    assert.deepEqual(leaseButtons('paused', role), { takeOver: true, handBack: true, pause: false });
  }
  // A person holds it: this attachment, or another viewer.
  assert.equal(t(leaseKey('person', 'controller')), 'You are in control.');
  assert.deepEqual(leaseButtons('person', 'controller'), { takeOver: false, handBack: true, pause: false });
  assert.equal(t(leaseKey('person', 'viewer')), 'Another tab or person is in control.');
  assert.deepEqual(leaseButtons('person', 'viewer'), { takeOver: true, handBack: true, pause: false });
  // The handle is the watch id up to its `/`.
  assert.equal(leaseHandle('sh-0123456789abcdef01234567'), 'sh-0123456789abcdef01234567');
  assert.equal(leaseHandle('sh-0123456789abcdef01234567/j-0123456789abcdef01234567'), 'sh-0123456789abcdef01234567');
});

test("the lease bar shows the agent's request", () => {
  const reason = '<b>Sign in</b> to the test bank';
  assert.deepEqual(leaseRequestView({ kind: 'login', reason }, true), {
    what: 'The agent asks you to sign in.',
    label: 'In the agent’s words (Salsa hasn’t checked them):',
    reason,
  });
  assert.equal(leaseRequestView({ kind: 'login', reason }, true)?.reason, reason, 'the reason as text, markup and all');
  assert.deepEqual(leaseRequestView({ kind: '2fa', reason: 'x' }, true), {
    what: 'The agent asks you to enter a second factor.',
    label: 'In the agent’s words (Salsa hasn’t checked them):',
    reason: 'x',
  });
  // None hides it, and so does an attachment that isn't open (not a watch any more).
  assert.equal(leaseRequestView(null, true), null);
  assert.equal(leaseRequestView(undefined, true), null);
  assert.equal(leaseRequestView({ kind: 'other', reason: 'x' }, false), null);
});

test("the tab says the agent's request needs the person until one holds the session", () => {
  const request = { kind: 'login', reason: 'Sign in' };
  assert.equal(leaseAsks({ state: 'paused', request }, true), true);
  // A person took it over (this tab's or another's): it is being done, not waiting.
  assert.equal(leaseAsks({ state: 'person', request }, true), false);
  assert.equal(leaseAsks({ state: 'paused', request: null }, true), false);
  assert.equal(leaseAsks({ state: 'paused' }, true), false);
  assert.equal(leaseAsks({ state: 'paused', request }, false), false);
  assert.equal(leaseAsks(null, true), false);
});

test('a page that goes while its person holds a session goes on with it once, if it is back soon', () => {
  const kept = new Map<string, string>();
  const page = new EventTarget();
  const stubs = {
    sessionStorage: { getItem: (k: string) => kept.get(k) ?? null, setItem: (k: string, v: string) => kept.set(k, v), removeItem: (k: string) => kept.delete(k) },
    addEventListener: page.addEventListener.bind(page),
    removeEventListener: page.removeEventListener.bind(page),
  };
  const before = Object.fromEntries(Object.keys(stubs).map((k) => [k, Object.getOwnPropertyDescriptor(globalThis, k)]));
  for (const [k, value] of Object.entries(stubs)) Object.defineProperty(globalThis, k, { value, configurable: true });
  try {
    const end = holdAcrossReload('sh-1');
    assert.equal(claimHeld('sh-1'), false);
    page.dispatchEvent(new Event('pagehide'));
    assert.equal(claimHeld('sh-2'), false);
    assert.equal(claimHeld('sh-1'), true);
    assert.equal(claimHeld('sh-1'), false);
    page.dispatchEvent(new Event('pagehide'));
    assert.equal(claimHeld('sh-1', Date.now() + HELD_MS + 1), false);
    // Handed back: a page that goes then remembers nothing.
    end();
    page.dispatchEvent(new Event('pagehide'));
    assert.equal(claimHeld('sh-1'), false);
  } finally {
    for (const [k, d] of Object.entries(before)) d === undefined ? Reflect.deleteProperty(globalThis, k) : Object.defineProperty(globalThis, k, d);
  }
});

test('what a terminal shows while its person signs in is kept from the agent, and nothing else is', () => {
  assert.equal(keptFromAgent('terminal', 'login'), true);
  assert.equal(keptFromAgent('terminal', '2fa'), true);
  assert.equal(keptFromAgent('terminal', 'other'), false);
  assert.equal(keptFromAgent('terminal', undefined), false);
  assert.equal(keptFromAgent('desktop', 'login'), false);
});

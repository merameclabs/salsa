// A resume waits for the browser to be signed in again.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { announceSignedIn, setSignedIn, watchSignIn, whenSignedIn } from './signed-in.ts';

test('a wait for the sign-in ends once the shell says the browser is signed in, or as it is given up', async () => {
  const live = new AbortController().signal;
  await whenSignedIn(live);
  setSignedIn(false);
  let done = 0;
  const first = whenSignedIn(live).then(() => (done += 1));
  const second = whenSignedIn(live).then(() => (done += 1));
  const given = new AbortController();
  const gone = whenSignedIn(given.signal);
  given.abort(new Error('closed'));
  await assert.rejects(gone, /closed/);
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(done, 0, 'signed out, nothing goes on');
  setSignedIn(true);
  await Promise.all([first, second]);
  assert.equal(done, 2);
  // An aborted signal rejects at once.
  setSignedIn(false);
  const aborted = new AbortController();
  aborted.abort(new Error('before'));
  await assert.rejects(whenSignedIn(aborted.signal), /before/);
  setSignedIn(true);
});

// A tab's message that the browser is signed in, heard once this tab was signed in
// again, read `me` again, which drew its sessions anew (opened as new ones). The look is for a page
// that is signed out at that moment only.
test('another tab’s sign-in, or the tab shown again, looks again only while this page is signed out', async () => {
  let out = true;
  let looked = 0;
  const doc = Object.assign(new EventTarget(), { visibilityState: 'visible' as DocumentVisibilityState });
  const stop = watchSignIn(() => out, () => (looked += 1), doc);
  // Each message reaches every other channel of its name: a probe's tells when it has come.
  const said = async () => {
    const probe = new BroadcastChannel('salsa.sign-in');
    const heard = new Promise((resolve) => (probe.onmessage = resolve));
    announceSignedIn();
    await heard;
    probe.close();
    await new Promise((resolve) => setTimeout(resolve, 10));
  };
  const shown = (state: DocumentVisibilityState) => {
    doc.visibilityState = state;
    doc.dispatchEvent(new Event('visibilitychange'));
  };
  try {
    await said();
    assert.equal(looked, 1, 'signed out, another tab’s sign-in looks again');
    shown('visible');
    assert.equal(looked, 2, 'signed out, the tab shown again looks again');
    shown('hidden');
    assert.equal(looked, 2, 'hidden, nothing');
    out = false;
    await said();
    shown('visible');
    assert.equal(looked, 2, 'signed in again, neither reads `me` again');
  } finally {
    stop();
  }
  out = true;
  await said();
  assert.equal(looked, 2, 'stopped, nothing');
});

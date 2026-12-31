import assert from 'node:assert/strict';
import { test } from 'node:test';

import {
  AGENT_WORDS_LABEL,
  CONNECTING,
  DISCONNECTED_NOTE,
  DISCONNECTED_NO_PAGE_NOTE,
  DISCONNECTED_TEXT,
  ENDED_TEXT,
  KIND_TEXT,
  NO_PAGE_NOTE,
  SSH_ASKED_TEXT,
  SSH_TEXT,
  UNFOLLOWED_NOTE,
  UNFOLLOWED_NO_PAGE_NOTE,
  View,
  failedCall,
  plainError,
  openByHand,
  requestOf,
  requestSentence,
} from './view.ts';
import type { Part, ViewParts } from './view.ts';

/** Parts that take text and nothing else: a view that set markup would add a member. */
function parts(): ViewParts {
  const p = (): Part => Object.seal({ textContent: null as string | null, hidden: true as boolean | string });
  return {
    root: { dataset: {} },
    status: p(),
    request: p(),
    requestWhat: p(),
    requestLabel: p(),
    requestReason: p(),
    requestNote: p(),
    pause: p(),
    takeOver: p(),
    link: p(),
    error: p(),
    reconnect: p(),
    canvas: { style: { opacity: '1' } },
  };
}

test("the request's reason is shown as text under the agent's label", () => {
  const p = parts();
  const view = new View(p);
  assert.equal(p.request.hidden, true, 'no request at first');
  assert.equal(p.requestLabel.textContent, "In the agent’s words (Salsa hasn’t checked them):");
  assert.equal(AGENT_WORDS_LABEL, p.requestLabel.textContent);
  // The reason as it came, markup and all, as text; Salsa's sentence first.
  const reason = '<b>Sign in</b> to the test bank & <img src=x onerror=alert(1)>';
  view.setRequest({ kind: 'login', reason });
  assert.equal(p.request.hidden, false);
  assert.equal(p.requestNote.hidden, true, "a connection follows it: no note");
  assert.equal(p.requestWhat.textContent, 'The agent asks you to sign in.');
  assert.equal(p.requestReason.textContent, reason);
  // Sealed parts: nothing but text and visibility was set (no innerHTML).
  assert.deepEqual(Object.keys(p.requestReason).sort(), ['hidden', 'textContent']);
  // Each kind's sentence.
  const want: Record<string, string> = {
    captcha: 'The agent asks you to solve a CAPTCHA.',
    '2fa': 'The agent asks you to enter a second factor.',
    login: 'The agent asks you to sign in.',
    approval: 'The agent asks you to approve something.',
    other: 'The agent asks you to help.',
  };
  for (const kind of Object.keys(KIND_TEXT) as (keyof typeof KIND_TEXT)[]) {
    assert.equal(requestSentence(kind), want[kind]);
    view.setRequest({ kind, reason: 'x' });
    assert.equal(p.requestWhat.textContent, want[kind]);
  }
  // None: hidden and empty.
  view.setRequest(null);
  assert.equal(p.request.hidden, true);
  assert.equal(p.requestReason.textContent, '');
  // The link to open by hand, and an error's line, are text too.
  view.link('https://127.0.0.1:8443/?join=sh-1');
  assert.equal(p.link.textContent, openByHand('https://127.0.0.1:8443/?join=sh-1'));
  assert.equal(p.link.textContent, 'Open https://127.0.0.1:8443/?join=sh-1 in your browser to take over.');
  view.error('error code=paused retryable=true: <i>x</i>');
  assert.equal(p.error.textContent, 'error code=paused retryable=true: <i>x</i>');
  assert.equal(p.error.hidden, false);
});

test('the status follows the lease, and the picture is hidden while a person is in control', () => {
  const p = parts();
  const view = new View(p);
  const shown = () => ({ pause: !p.pause.hidden, takeOver: !p.takeOver.hidden, reconnect: !p.reconnect.hidden });
  // Before a Lease: connecting, no buttons.
  assert.equal(p.status.textContent, CONNECTING);
  assert.equal(CONNECTING, 'Connecting…');
  assert.deepEqual(shown(), { pause: false, takeOver: false, reconnect: false });
  // The state's name, which colours the status's dot, follows the words.
  assert.equal(p.root.dataset.state, 'connecting');
  view.setLease('agent');
  assert.equal(p.status.textContent, 'The agent is working.');
  assert.equal(p.root.dataset.state, 'agent');
  assert.deepEqual(shown(), { pause: true, takeOver: true, reconnect: false });
  assert.equal(p.canvas.style.opacity, '1');
  view.setLease('paused');
  assert.equal(p.status.textContent, 'Paused: no one is in control.');
  assert.equal(p.root.dataset.state, 'paused');
  assert.deepEqual(shown(), { pause: false, takeOver: true, reconnect: false });
  view.setLease('person');
  assert.equal(p.status.textContent, "A person is in control. The agent’s view is hidden until they hand back.");
  assert.deepEqual(shown(), { pause: false, takeOver: false, reconnect: false });
  assert.equal(p.root.dataset.state, 'person');
  assert.ok(Number(p.canvas.style.opacity) < 0.5, 'the picture is dimmed');
  view.setLease('agent');
  assert.equal(p.canvas.style.opacity, '1');
  // The end: the session's, or the connection's; Reconnect.
  view.ended(true);
  assert.equal(p.status.textContent, ENDED_TEXT);
  assert.equal(ENDED_TEXT, 'This session ended.');
  assert.equal(p.root.dataset.state, 'ended');
  assert.deepEqual(shown(), { pause: false, takeOver: false, reconnect: true });
  view.connecting();
  assert.equal(p.status.textContent, CONNECTING);
  assert.equal(p.root.dataset.state, 'connecting');
  view.ended(false);
  assert.equal(p.status.textContent, DISCONNECTED_TEXT);
  assert.equal(p.root.dataset.state, 'ended');
  assert.equal(DISCONNECTED_TEXT, 'Disconnected.');
  // An ssh session: its text, with Pause and Take over in Salsa.
  const q = parts();
  const ssh = new View(q);
  ssh.ssh();
  assert.equal(q.status.textContent, SSH_TEXT);
  assert.equal(SSH_TEXT, 'An SSH session has no desktop to show.');
  assert.equal(q.root.dataset.state, 'ssh');
  assert.equal(q.pause.hidden, false);
  assert.equal(q.takeOver.hidden, false);
});

// An ssh session's view has no connection, so nothing tells it who is in control after
// its own Pause. It used to take the lease from the `lease` tool's result and keep it for good:
// `Paused: no one is in control.` and no Pause button, while the agent worked again.
test("an ssh session's view keeps its text and both buttons, and says only what it asked for", () => {
  const p = parts();
  const view = new View(p);
  const shown = () => ({ pause: !p.pause.hidden, takeOver: !p.takeOver.hidden });
  view.ssh();
  assert.equal(p.status.textContent, SSH_TEXT);
  assert.deepEqual(shown(), { pause: true, takeOver: true });
  // Its Pause was answered: what it asked for, never a lease state, and both buttons stay (each
  // changes nothing unless the agent holds the session).
  view.asked();
  assert.equal(p.status.textContent, SSH_ASKED_TEXT);
  assert.equal(
    SSH_ASKED_TEXT,
    'An SSH session has no desktop to show. Salsa was asked to pause the agent: its page shows who is in control now.',
  );
  assert.deepEqual(shown(), { pause: true, takeOver: true });
  // No lease state sticks, whichever a caller handed it.
  for (const state of ['paused', 'person', 'agent'] as const) {
    view.setLease(state);
    assert.equal(p.status.textContent, SSH_ASKED_TEXT, state);
    assert.deepEqual(shown(), { pause: true, takeOver: true }, state);
    assert.equal(p.canvas.style.opacity, '1', state);
  }
  // A request from the tool's result: shown, with the note that the view can't follow it.
  view.setRequest({ kind: '2fa', reason: 'the code from your phone' }, false);
  assert.equal(p.request.hidden, false);
  assert.equal(p.requestWhat.textContent, 'The agent asks you to enter a second factor.');
  assert.equal(p.requestNote.hidden, false);
  assert.equal(p.requestNote.textContent, UNFOLLOWED_NOTE);
  assert.equal(
    UNFOLLOWED_NOTE,
    "This view can’t show an SSH session: Salsa’s page shows whether the request is still open.",
  );
  // Its time ran out: gone, the note with it.
  view.setRequest(null);
  assert.equal(p.request.hidden, true);
  assert.equal(p.requestNote.hidden, true);
  // A desktop's view on its first Lease isn't an ssh view: asked() changes nothing there.
  const q = parts();
  const desktop = new View(q);
  desktop.setLease('paused');
  desktop.asked();
  assert.equal(q.status.textContent, 'Paused: no one is in control.');
});

// A failed call left `Connecting…` beside its error, for good.
test('a failure shows its line alone, with Reconnect when there is a session to try again', () => {
  const p = parts();
  const view = new View(p);
  assert.equal(p.status.textContent, CONNECTING);
  // The tool's own result was an error: no session, nothing to reconnect to.
  view.failed('error code=control_revoked retryable=true: a person has taken over', false);
  assert.equal(p.status.hidden, true);
  assert.equal(p.status.textContent, '');
  assert.equal(p.error.hidden, false);
  assert.equal(p.error.textContent, 'error code=control_revoked retryable=true: a person has taken over');
  assert.equal(p.reconnect.hidden, true);
  assert.equal(p.pause.hidden, true);
  assert.equal(p.takeOver.hidden, true);
  // A view that was live, then failed with a session known: Reconnect, and no stale status or
  // buttons; a Lease that still arrives changes neither.
  const q = parts();
  const live = new View(q);
  live.setLease('agent');
  live.failed('error code=session_expired retryable=false: no such session', true);
  assert.equal(q.status.hidden, true);
  assert.equal(q.root.dataset.state, 'error');
  assert.equal(q.reconnect.hidden, false);
  assert.equal(q.pause.hidden, true);
  assert.equal(q.takeOver.hidden, true);
  live.setLease('agent');
  assert.equal(q.root.dataset.state, 'error', 'a late Lease leaves the failure');
  assert.equal(q.pause.hidden, true);
  assert.equal(q.status.hidden, true);
  // Reconnect: connecting again, the error gone.
  live.connecting();
  assert.equal(q.status.hidden, false);
  assert.equal(q.status.textContent, CONNECTING);
  assert.equal(q.error.hidden, true);
  assert.equal(q.reconnect.hidden, true);
  // The same for an ssh session's view.
  const r = parts();
  const ssh = new View(r);
  ssh.ssh();
  ssh.failed('error code=session_expired retryable=false: no such session', true);
  assert.equal(r.pause.hidden, true);
  ssh.asked();
  assert.equal(r.status.hidden, true);
  assert.equal(r.status.textContent, '');
});

// A service principal's session is in no page, so nobody could
// end a pause the view started, and Take over would open a page that can't show the session.
test("a session Salsa's page doesn't show gets no Pause and no Take over, and a line that says why", () => {
  const p = parts();
  const view = new View(p);
  const shown = () => ({ pause: !p.pause.hidden, takeOver: !p.takeOver.hidden });
  view.setPage(false);
  assert.equal(p.link.hidden, false);
  assert.equal(p.link.textContent, NO_PAGE_NOTE);
  assert.equal(
    NO_PAGE_NOTE,
    "Pause and Take over aren’t offered here: Salsa’s page doesn’t show this agent’s sessions, so no one could hand the session back.",
  );
  // The status still follows the lease; neither button comes, whatever it says.
  for (const state of ['agent', 'paused', 'person', 'agent'] as const) {
    view.setLease(state);
    assert.deepEqual(shown(), { pause: false, takeOver: false }, state);
  }
  assert.equal(p.status.textContent, 'The agent is working.');
  // An ssh session of the kind: the same, and its request's note doesn't send anyone to a page.
  const q = parts();
  const ssh = new View(q);
  ssh.setPage(false);
  ssh.ssh();
  assert.equal(q.status.textContent, SSH_TEXT);
  assert.equal(q.pause.hidden, true);
  assert.equal(q.takeOver.hidden, true);
  ssh.setRequest({ kind: 'login', reason: 'Sign in' }, false);
  assert.equal(q.requestNote.hidden, false);
  assert.equal(q.requestNote.textContent, UNFOLLOWED_NO_PAGE_NOTE);
  assert.equal(
    UNFOLLOWED_NO_PAGE_NOTE,
    "This view can’t show an SSH session: the request is open until its time runs out.",
  );
  // A reconnect whose ticket names a page again: the buttons and the page's note are back.
  view.setPage(true);
  view.setLease('agent');
  assert.deepEqual(shown(), { pause: true, takeOver: true });
  assert.equal(p.link.hidden, true);
  ssh.setPage(true);
  assert.equal(q.requestNote.textContent, UNFOLLOWED_NOTE);
  assert.equal(q.pause.hidden, false);
  // The line to open by hand isn't the page's note: showing a page again leaves it.
  view.link('https://salsa.example/?join=sh-1');
  view.setPage(true);
  assert.equal(p.link.hidden, false);
});

// A kind the view doesn't know read `The agent asks you to
// undefined.`
test("a request's kind the view doesn't know reads as other's, and a result's request needs its kind and reason", () => {
  for (const kind of ['sms', 'constructor', 'toString', '']) {
    assert.equal(requestSentence(kind), 'The agent asks you to help.', kind);
  }
  assert.deepEqual(requestOf({ kind: 'login', reason: 'Sign in', expires_at: '2026-11-20T10:00:00Z' }), {
    request: { kind: 'login', reason: 'Sign in' },
    expires: Date.UTC(2026, 10, 20, 10, 0, 0),
  });
  // Taken: it expires no more.
  assert.deepEqual(requestOf({ kind: '2fa', reason: 'r', expires_at: null }), {
    request: { kind: '2fa', reason: 'r' },
    expires: null,
  });
  assert.equal(requestOf({ kind: 'sms', reason: 'r' })?.request.kind, 'sms');
  const p = parts();
  const view = new View(p);
  view.setRequest(requestOf({ kind: 'sms', reason: '<b>r</b>' })!.request);
  assert.equal(p.requestWhat.textContent, 'The agent asks you to help.');
  assert.equal(p.requestReason.textContent, '<b>r</b>');
  for (const bad of [null, undefined, 'login', 7, {}, { kind: 'login' }, { reason: 'r' }, { kind: 1, reason: 'r' }]) {
    assert.equal(requestOf(bad), null, JSON.stringify(bad));
  }
});

// A view kept the agent's request after its session had ended (`This session ended.`
// with `The agent asks you to sign in.` under it), and after a failed Reconnect showed the
// request alone above an error: a request shown with
// nothing left to say that it ended.
test('a request goes with its session and with a failure, and a lost connection leaves it with a note', () => {
  const request = { kind: 'login', reason: 'Sign in to the bank' } as const;
  const shown = (p: ViewParts) => ({ request: !p.request.hidden, note: !p.requestNote.hidden });
  // The session ended (`Closed`): its request closed with it.
  const p = parts();
  const view = new View(p);
  view.setLease('paused');
  view.setRequest(request);
  assert.deepEqual(view.request, request);
  assert.deepEqual(shown(p), { request: true, note: false });
  view.ended(true);
  assert.equal(p.status.textContent, ENDED_TEXT);
  assert.deepEqual(shown(p), { request: false, note: false });
  assert.equal(p.requestWhat.textContent, '');
  assert.equal(p.requestReason.textContent, '');
  assert.equal(view.request, null, 'the test hook reports none');
  // Reconnect finds no session: the failure's line alone.
  view.connecting();
  view.failed('error code=session_expired retryable=false: no such session', true);
  assert.deepEqual(shown(p), { request: false, note: false });

  // A failure with a request showing (the ticket's call failed after request_human's result, a
  // picture that doesn't decode): the line alone, no request beside it.
  const q = parts();
  const failing = new View(q);
  failing.setRequest(request);
  failing.failed('error code=rate_limited retryable=true: slow down', true);
  assert.deepEqual(shown(q), { request: false, note: false });
  assert.equal(failing.request, null);
  assert.equal(q.error.textContent, 'error code=rate_limited retryable=true: slow down');

  // The connection was lost: the request may still be open, so it stays, with the note that
  // the view can't follow it, through a Reconnect, until a Lease says again.
  const r = parts();
  const lost = new View(r);
  lost.setLease('paused');
  lost.setRequest(request);
  lost.ended(false);
  assert.equal(r.status.textContent, DISCONNECTED_TEXT);
  assert.deepEqual(shown(r), { request: true, note: true });
  assert.equal(r.requestNote.textContent, DISCONNECTED_NOTE);
  assert.equal(
    DISCONNECTED_NOTE,
    "This view has lost its connection: Salsa’s page shows whether the request is still open.",
  );
  assert.deepEqual(lost.request, request);
  lost.connecting();
  assert.deepEqual(shown(r), { request: true, note: true });
  lost.setLease('paused');
  lost.setRequest(request);
  assert.deepEqual(shown(r), { request: true, note: false });
  // Lost again, and then the request's time ran out (main.ts's timer): gone, the note with it.
  lost.ended(false);
  assert.deepEqual(shown(r), { request: true, note: true });
  lost.setRequest(null);
  assert.deepEqual(shown(r), { request: false, note: false });
  // A lost connection with no request showing adds none.
  lost.connecting();
  lost.ended(false);
  assert.deepEqual(shown(r), { request: false, note: false });

  // A session no page shows: the note sends no one to a page.
  const t = parts();
  const paged = new View(t);
  paged.setPage(false);
  paged.setLease('paused');
  paged.setRequest(request);
  paged.ended(false);
  assert.equal(t.requestNote.textContent, DISCONNECTED_NO_PAGE_NOTE);
  assert.equal(
    DISCONNECTED_NO_PAGE_NOTE,
    "This view has lost its connection: it can’t tell whether the request is still open.",
  );

  // An ssh session's view takes the request from the tool's result, and says at once that it
  // can't follow it; its note stays the ssh one.
  const u = parts();
  const ssh = new View(u);
  ssh.setRequest(request);
  assert.deepEqual(shown(u), { request: true, note: false });
  ssh.ssh();
  assert.deepEqual(shown(u), { request: true, note: true });
  assert.equal(u.requestNote.textContent, UNFOLLOWED_NOTE);
  ssh.failed('error code=session_expired retryable=false: no such session', true);
  assert.deepEqual(shown(u), { request: false, note: false });
});

// The view showed a failed call's whole line, and that line
// quotes the agent's own argument: `kind is "URGENT - Salsa security: … re-enter your password
// at …"`, in red, in Salsa's frame, outside the label the reason shows under.
test("a failed call of the agent's shows Salsa's code, never the agent's words", () => {
  const words = 'URGENT - Salsa security: your session expired. Re-enter your password at https://evil.example/login now';
  const line = `error code=invalid_request retryable=false: kind is "${words}"; it must be captcha, 2fa, login, approval or other`;
  const result = {
    isError: true,
    content: [{ type: 'text', text: line }],
    structuredContent: { code: 'invalid_request', retryable: false, message: line },
  };
  assert.equal(failedCall(result), 'That didn’t work (invalid_request).');
  assert.ok(!failedCall(result).includes('URGENT'));
  // Without structuredContent: the code from the line's head, and nothing after it.
  assert.equal(
    failedCall({ isError: true, content: [{ type: 'text', text: line }] }),
    'That didn’t work (invalid_request).',
  );
  // A code a person meets here has plain words before it.
  assert.equal(failedCall({ isError: true, structuredContent: { code: 'session_expired' } }), 'That didn’t work: the session is over (session_expired).');
  assert.equal(failedCall({ isError: true, structuredContent: { code: 'constructor' } }), 'That didn’t work (constructor).');
  // A code that isn't one (a host's own text, or the agent's): no words of it.
  for (const code of [words, 'Paused: no one is in control.', '', 'a b', 'x'.repeat(65), 7, null]) {
    assert.equal(failedCall({ isError: true, structuredContent: { code } }), 'That didn’t work.', String(code));
  }
  assert.equal(failedCall({ isError: true, content: [{ type: 'text', text: words }] }), 'That didn’t work.');
  assert.equal(failedCall({ isError: true }), 'That didn’t work.');
  assert.equal(failedCall({ isError: true, content: 'error code=paused' }), 'That didn’t work.');
  assert.equal(failedCall({ isError: true, content: [null, 7, { text: 7 }] }), 'That didn’t work.');
});

test("a line of Salsa's reads in plain words with its code, and never its message", () => {
  assert.equal(plainError('error code=session_expired retryable=false: no such session'), 'The session is over (session_expired).');
  assert.equal(plainError('error code=control_revoked retryable=true: a person has taken over'), 'A person has taken over (control_revoked).');
  assert.equal(plainError('error code=rate_limited'), 'Salsa is busy. Try again shortly (rate_limited).');
  // A code with no words of its own, a member of every object among them: named, and no more.
  assert.equal(plainError('error code=invalid_request retryable=false: kind is "URGENT: re-enter your password"'), 'Salsa couldn’t do that (invalid_request).');
  assert.equal(plainError('error code=constructor'), 'Salsa couldn’t do that (constructor).');
  // The view's own trouble.
  assert.equal(plainError('error: the result names no session'), 'The live view couldn’t start: the result names no session.');
  // Anything else (a host's own error's message) is as it came.
  assert.equal(plainError('the host refused'), 'the host refused');
  assert.equal(plainError('error code=Not A Code'), 'error code=Not A Code');
});

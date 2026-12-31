// `<salsa-agent>`'s model: a run's events as steps, its lease, what a person watches of it, the
// action it holds in plain words, and the word its state is said in.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { readFileSync } from 'node:fs';

import { FAILURES } from './agent-words.ts';
import { type AgentEvent, type AgentRun, REFUSALS, actionKind, agentSteps as steps, agentWatch, asksOf, goesOn, heldOf, leaseOf, ofTarget, pillOf, sessionOf, skillsOn, toneOf, watchIn } from './agent-model.ts';

const event = (seq: number, kind: string, text: string, detail: Record<string, unknown> = {}): AgentEvent => ({ seq, kind, text, detail });

const run = (over: Partial<AgentRun> = {}): AgentRun => ({
  id: 'ru-000000000000000000000001',
  task: 'Type salsa',
  target: 'fake',
  provider: 'claude',
  model: 'claude-opus-5-5',
  state: 'running',
  waiting: null,
  wait: null,
  tokens: 0,
  budget: 1000,
  ...over,
  targets: over.targets ?? [over.target ?? 'fake'],
});

test("a run's events become steps, a waiting confirmation with its approval", () => {
  const events = [
    event(0, 'started', 'Type salsa', { target: 'fake' }),
    event(1, 'action', 'open fake', { tool: 'session_open' }),
    event(2, 'session', '', { handle: 'sh-1', desktop: true }),
    event(3, 'usage', '', { tokens: 1560, budget: 1000 }),
    event(4, 'model', 'Clicking.'),
    event(5, 'action', 'click at (1, 2)', { tool: 'act' }),
    event(6, 'confirmation', 'keyboard on fake', {
      approval: 'ap-1',
      expires_at: null,
    }),
  ];
  const waiting = steps(events, 'ap-1');
  assert.deepEqual(
    waiting.map((s) => s.label),
    ['started', 'action', 'session', 'model', 'action', 'confirmation'],
  );
  assert.equal(waiting.at(-1)?.approval, 'ap-1');
  assert.equal(waiting.at(-1)?.text, 'keyboard on fake');
  // Once decided, the confirmation is no step: its action before it and the decision after it say it.
  const decided = steps(
    [
      ...events,
      event(7, 'decided', 'declined', {
        approval: 'ap-1',
        decision: 'declined',
      }),
      event(8, 'result', 'policy_denied: no', { tool: 'act', ok: false }),
    ],
    null,
  );
  assert.deepEqual(decided.map((s) => s.label), ['started', 'action', 'session', 'model', 'action', 'declined']);
  // One no action said (its event lost) stays, in the policy's words, and asks nothing.
  const bare = steps(events.filter((e) => e.seq !== 5), null);
  assert.deepEqual([bare.at(-1)?.label, bare.at(-1)?.text, bare.at(-1)?.approval], ['confirmation', 'keyboard on fake', null]);
  // The declined call's refusal (the edge's words to the model) isn't a step: the decision says it.
  assert.deepEqual(
    decided.slice(-2).map((s) => s.label),
    ['action', 'declined'],
  );
  assert.deepEqual(watchIn(events), { id: 'sh-1', kind: 'desktop', session: 'sh-1' });
  assert.equal(watchIn([event(2, 'session', '', { handle: 'sh-2', desktop: false })]), null);
});

test("a terminal run's watch is the terminal its runner opened for a person, once there is one", () => {
  const opened = event(1, 'session', '', { handle: 'sh-2', desktop: false });
  const command = event(2, 'result', 'exit 0', { tool: 'shell_run', ok: true });
  const terminal = (seq: number, job: string) => event(seq, 'result', 'still running', { tool: 'shell_run', ok: true, watch: `sh-2/${job}` });
  assert.equal(watchIn([opened, command]), null);
  assert.deepEqual(watchIn([opened, command, terminal(3, 'j-1')]), { id: 'sh-2/j-1', kind: 'terminal', session: 'sh-2' });
  // The newest terminal, when its shell ended and the runner opened another.
  assert.deepEqual(watchIn([opened, terminal(3, 'j-1'), command, terminal(4, 'j-2')]), { id: 'sh-2/j-2', kind: 'terminal', session: 'sh-2' });
  // A watch id of another session isn't this run's; nor is one before the session opened.
  assert.equal(watchIn([opened, event(3, 'result', '', { tool: 'shell_run', ok: true, watch: 'sh-9/j-1' })]), null);
  assert.equal(watchIn([terminal(0, 'j-1')]), null);
});

test('what only looked is told from what may have changed something, and its exit code is an answer', () => {
  const listed = steps(
    [
      event(0, 'action', 'run grep x y', { tool: 'shell_run', looks: true }),
      event(1, 'result', 'exit 1', { tool: 'shell_run', ok: true }),
      event(2, 'action', 'run make', { tool: 'shell_run' }),
      event(3, 'result', 'exit 1', { tool: 'shell_run', ok: true }),
      event(4, 'action', 'read /x', { tool: 'fs_read', looks: true }),
      event(5, 'result', 'not_found: no file', { tool: 'fs_read', ok: false }),
    ],
    null,
  );
  assert.deepEqual(
    listed.map((s) => [s.label, s.looks]),
    [['action', true], ['result', false], ['action', false], ['failed', false], ['action', true], ['failed', false]],
  );
  // The mark is Salsa's own: the raw action doesn't show it.
  assert.equal(listed[0]?.action?.raw, '{"tool":"shell_run"}');
});

test("a terminal whose shell ended is no longer watched, and its session's lease is still the run's", () => {
  const opened = event(1, 'session', '', { handle: 'sh-2', desktop: false });
  const terminal = (seq: number, job: string) => event(seq, 'result', 'still running', { tool: 'shell_run', ok: true, watch: `sh-2/${job}` });
  const gone = (seq: number, job: string) => event(seq, 'result', "your terminal's shell has ended", { tool: 'shell_run', ok: true, ended: `sh-2/${job}` });
  // Once its shell ended, the panel offers neither Watch nor Take over of it.
  assert.equal(watchIn([opened, terminal(2, 'j-1'), gone(3, 'j-1')]), null);
  // The next ask's terminal is watched again; an older terminal's end doesn't hide it.
  assert.deepEqual(watchIn([opened, terminal(2, 'j-1'), gone(3, 'j-1'), terminal(4, 'j-2')]), { id: 'sh-2/j-2', kind: 'terminal', session: 'sh-2' });
  assert.equal(watchIn([opened, terminal(2, 'j-1'), gone(3, 'j-1'), terminal(4, 'j-2'), gone(5, 'j-2')]), null);
  // Its end is a step in words, as a command's result is.
  assert.deepEqual(
    steps([gone(3, 'j-1')], null).map((s) => [s.label, s.text]),
    [['result', "your terminal's shell has ended"]],
  );
  assert.equal(sessionOf([opened, gone(3, 'j-1')]), 'sh-2');
  assert.equal(sessionOf([gone(3, 'j-1')]), null);
});

test("a run's lease events are steps, the agent's request with its own words, and say who acts now", () => {
  const events = [
    event(0, 'session', '', { handle: 'sh-1', desktop: true }),
    event(1, 'lease', 'Paused: no one acts on the session.', { state: 'paused', request: null }),
    event(2, 'lease', 'A person took over: the agent waits for the hand-back.', { state: 'person', request: null }),
    event(3, 'lease', 'Handed back: the agent acts again.', { state: 'agent', request: null }),
    event(4, 'lease', 'Paused: the agent asks for a person.', { state: 'paused', request: { kind: 'login', reason: '<b>Sign in</b>' } }),
  ];
  const listed = steps(events, null);
  assert.deepEqual(
    listed.map((s) => [s.label, s.text, s.request]),
    [
      ['session', 'sh-1', null],
      ['lease', 'Paused: no one acts on the session.', null],
      ['lease', 'A person took over: the agent waits for the hand-back.', null],
      ['lease', 'Handed back: the agent acts again.', null],
      ['request', '', { kind: 'login', reason: '<b>Sign in</b>' }],
    ],
  );
  assert.equal(leaseOf([]), 'agent');
  assert.equal(leaseOf(events.slice(0, 2)), 'paused');
  assert.equal(leaseOf(events.slice(0, 3)), 'person');
  assert.equal(leaseOf(events.slice(0, 4)), 'agent');
  assert.equal(leaseOf(events), 'paused');
  // A person who took the request over is said as a take-over.
  const taken = event(5, 'lease', 'A person took over: the agent waits for the hand-back.', { state: 'person', request: { kind: 'login', reason: '<b>Sign in</b>' } });
  assert.deepEqual(
    steps([...events, taken], null)
      .slice(-1)
      .map((s) => [s.label, s.text, s.request]),
    [['lease', 'A person took over: the agent waits for the hand-back.', null]],
  );
  // The agent asks for a person while its newest lease event says so.
  assert.equal(asksOf(events), true);
  assert.equal(asksOf(events.slice(0, 4)), false);
  assert.equal(asksOf([...events, event(5, 'lease', 'A person took over: the agent waits for the hand-back.', { state: 'person', request: null })]), false);
  assert.equal(asksOf([...events, taken]), false);
  assert.equal(asksOf([]), false);
  // A detail this app doesn't know says nothing of the lease.
  assert.equal(leaseOf([...events, event(5, 'lease', '?', { state: 'gone' })]), 'paused');
});

test("agent-run-conversation: the person's messages are steps in their words, the agent's asking is the status's, and a going run takes messages", () => {
  const listed = steps(
    [
      event(0, 'started', 'Print salsa- and a word'),
      event(1, 'model', 'Which word?'),
      event(2, 'asking', ''),
      event(3, 'message', 'chat <b>now</b>'),
      event(4, 'usage', '', { tokens: 10, budget: 1000 }),
    ],
    null,
  );
  assert.deepEqual(
    listed.map((s) => [s.label, s.text]),
    [
      ['started', 'Print salsa- and a word'],
      ['model', 'Which word?'],
      ['message', 'chat <b>now</b>'],
    ],
  );
  for (const state of ['starting', 'running', 'waiting', 'asking'] as const) assert.equal(goesOn(run({ state })), true, state);
  for (const state of ['done', 'failed', 'stopped', 'budget', 'killed'] as const) assert.equal(goesOn(run({ state })), false, state);
  assert.equal(goesOn(null), false);
});

test("agent-run-provider-trouble: a provider's trouble one after another is one step, its newest; the run goes on and is no one's to act for", () => {
  const events = [
    event(0, 'started', 'Print salsa', { target: 'box' }),
    event(1, 'retrying', 'The provider claude couldn’t answer: it answered 429. Salsa asks it again in 1 s.', { status: 429, tries: 1 }),
    event(2, 'retrying', 'The provider claude couldn’t answer: it answered 529. Salsa asks it again in 2 s.', { status: 529, tries: 2 }),
    event(3, 'model', 'Printing.'),
    event(4, 'retrying', 'The provider claude couldn’t answer: it answered 503. Salsa asks it again in 2 s.', { status: 503, tries: 1 }),
  ];
  assert.deepEqual(
    steps(events, null).map((s) => [s.label, s.text, s.as]),
    [
      ['started', 'Print salsa', 'person'],
      // Of the server's sentence, when Salsa asks again.
      ['retrying', 'Salsa asks it again in 2 s.', 'note'],
      ['model', 'Printing.', 'agent'],
      ['retrying', 'Salsa asks it again in 2 s.', 'note'],
    ],
  );
  const held = run({ state: 'retrying' });
  assert.equal(goesOn(held), true);
  assert.equal(pillOf(held, 'agent', false), 'retrying');
  assert.equal(toneOf('retrying'), 'neutral');
});

test('agent-tasks-long: a wait is a step as it begins and ends, a restart one too; a sleeping run watches nothing and says what it waits for', () => {
  const events = [
    event(0, 'started', 'Wait for the file', { target: 'box' }),
    event(1, 'session', '', { handle: 'sh-1', desktop: true }),
    event(2, 'model', 'I wait.'),
    event(3, 'sleeping', 'the file', { until: '2026-11-30T10:00:00Z', check_every: 60, command: 'test -e /tmp/x' }),
    event(4, 'resumed', '', {}),
  ];
  assert.deepEqual(
    steps(events, null).map((s) => [s.label, s.text]),
    [
      ['started', 'Wait for the file'],
      ['session', 'sh-1'],
      ['model', 'I wait.'],
      ['sleeping', 'the file'],
      ['resumed', ''],
    ],
  );
  // One that held an action for the person's confirmation says that it didn't run.
  assert.equal(steps([event(1, 'resumed', '', { held: true })], null)[0]?.label, 'resumed-held');
  // It holds no session while it waits: nothing to watch.
  assert.equal(watchIn(events), null);
  assert.equal(sessionOf(events), null);
  // Woken, it opens its session again: the newest is watched.
  const woke = [...events, event(5, 'woke', 'It came: the agent goes on.', { why: 'came', checks: 3, waited_s: 125 }), event(6, 'session', '', { handle: 'sh-2', desktop: true })];
  assert.equal(steps(woke, null).at(-2)?.label, 'woke');
  assert.deepEqual(watchIn(woke), { id: 'sh-2', kind: 'desktop', session: 'sh-2' });
  assert.equal(sessionOf(woke), 'sh-2');
  const asleep = run({ state: 'sleeping', wait: { what: 'the file', until: '2026-11-30T10:00:00Z' } });
  assert.ok(goesOn(asleep), 'a sleeping run takes messages');
});

test('agent-tasks-long: a restart ends the sessions a run held, until it opens one again', () => {
  const opened = event(1, 'session', '', { handle: 'sh-1', desktop: true });
  const terminal = event(1, 'session', '', { handle: 'sh-2', desktop: false });
  const job = event(2, 'result', '', { tool: 'request_human', ok: true, watch: 'sh-2/j-1' });
  // The server restarted while the run held its session (an asking run, or one
  // a runner of the old kind reopened in its wait): the session is gone, nothing to watch.
  for (const held of [[opened], [terminal, job]]) {
    const restarted = [...held, event(3, 'resumed', '', {})];
    assert.notEqual(watchIn(held), null);
    assert.equal(watchIn(restarted), null);
    assert.equal(sessionOf(restarted), null);
  }
  // Its resumed runner opens one again: that one is watched.
  const again = [opened, event(3, 'resumed', '', {}), event(4, 'session', '', { handle: 'sh-3', desktop: true })];
  assert.deepEqual(watchIn(again), { id: 'sh-3', kind: 'desktop', session: 'sh-3' });
  assert.equal(sessionOf(again), 'sh-3');
});

test("a run over several targets: each target's tab follows it, and watches and leases its own session (agent-run-several-targets)", () => {
  const events = [
    event(0, 'session', '', { handle: 'sh-ssh', desktop: false, target: 'dev-ssh', recording: 's-1' }),
    event(1, 'session', '', { handle: 'sh-vnc', desktop: true, target: 'dev-vnc', recording: 's-2' }),
    event(2, 'lease', 'On dev-vnc: A person took over: the agent waits for the hand-back.', { state: 'person', request: null, handle: 'sh-vnc', target: 'dev-vnc' }),
    event(3, 'lease', 'On dev-ssh: Paused: the agent asks for a person.', { state: 'paused', request: { kind: 'other', reason: 'Type it' }, handle: 'sh-ssh', target: 'dev-ssh' }),
  ];
  assert.deepEqual(watchIn(ofTarget(events, 'dev-vnc')), { id: 'sh-vnc', kind: 'desktop', session: 'sh-vnc' });
  assert.equal(watchIn(ofTarget(events, 'dev-ssh')), null);
  assert.equal(sessionOf(ofTarget(events, 'dev-ssh')), 'sh-ssh');
  assert.equal(leaseOf(ofTarget(events, 'dev-vnc')), 'person');
  assert.equal(leaseOf(ofTarget(events, 'dev-ssh')), 'paused');
  assert.equal(asksOf(ofTarget(events, 'dev-vnc')), false);
  assert.equal(asksOf(ofTarget(events, 'dev-ssh')), true);
  // What a host watches of it on each target, and of all its events when it names none.
  assert.deepEqual(agentWatch(events, 'dev-vnc'), { id: 'sh-vnc', kind: 'desktop', session: 'sh-vnc' });
  assert.equal(agentWatch(events, 'dev-ssh'), null);
  assert.deepEqual(agentWatch(events), { id: 'sh-vnc', kind: 'desktop', session: 'sh-vnc' });
});

test('long-tasks-across-several-targets: a wait on one target closes the sessions on every one, until they open again', () => {
  const opened = [
    event(0, 'session', '', { handle: 'sh-ssh', desktop: false, target: 'dev-ssh', recording: 's-1' }),
    event(1, 'session', '', { handle: 'sh-vnc', desktop: true, target: 'dev-vnc', recording: 's-2' }),
  ];
  const asleep = [...opened, event(2, 'sleeping', 'the approval on dev-ssh', { until: '2026-12-01T10:00:00Z', check_every: 60, command: 'test -e ok', target: 'dev-ssh' })];
  assert.deepEqual(agentWatch(opened, 'dev-vnc'), { id: 'sh-vnc', kind: 'desktop', session: 'sh-vnc' });
  for (const target of ['dev-vnc', 'dev-ssh']) {
    assert.equal(agentWatch(asleep, target), null);
    assert.equal(sessionOf(ofTarget(asleep, target)), null);
  }
  assert.equal(steps(asleep, null).at(-1)?.text, 'the approval on dev-ssh');
  const awake = [
    ...asleep,
    event(3, 'woke', 'It came: the agent goes on.', { why: 'came', checks: 2, waited_s: 120 }),
    event(4, 'session', '', { handle: 'sh-ssh2', desktop: false, target: 'dev-ssh', recording: 's-1' }),
    event(5, 'session', '', { handle: 'sh-vnc2', desktop: true, target: 'dev-vnc', recording: 's-2' }),
  ];
  assert.deepEqual(agentWatch(awake, 'dev-vnc'), { id: 'sh-vnc2', kind: 'desktop', session: 'sh-vnc2' });
  assert.equal(sessionOf(ofTarget(awake, 'dev-ssh')), 'sh-ssh2');
});

test('a step is drawn as whose it is: the person\'s words, the agent\'s, an action, its result, a request, or a note', () => {
  const events = [
    event(0, 'started', 'Type salsa'),
    event(1, 'model', 'Typing.'),
    event(2, 'action', 'type “salsa”', { tool: 'act' }),
    event(3, 'result', 'done', { tool: 'act', ok: true }),
    event(4, 'message', 'And Return.'),
    event(5, 'lease', 'It asks you', { state: 'paused', request: { kind: 'login', reason: 'Sign in' } }),
    event(6, 'lease', 'You took over', { state: 'person', request: { kind: 'login', reason: 'Sign in' } }),
    event(7, 'ended', 'Done.', { state: 'done' }),
  ];
  assert.deepEqual(
    steps(events, null).map((s) => s.as),
    ['person', 'agent', 'action', 'result', 'person', 'request', 'note', 'note'],
  );
  assert.deepEqual(steps(events, null)[2]?.action, { kind: 'type', raw: '{"tool":"act"}' });
  assert.equal(steps(events, null)[1]?.action, null);
});

test("an action's kind is its tool's, and a desktop act's the first of its actions", () => {
  const kind = (tool: string, text: string) => actionKind(event(1, 'action', text, { tool }));
  assert.equal(kind('act', 'click at (683, 384), type “salsa”, press Return'), 'click');
  assert.equal(kind('act', 'right click at (1, 2)'), 'click');
  assert.equal(kind('act', 'double-click at (1, 2)'), 'click');
  assert.equal(kind('act', 'right triple-click at (1, 2)'), 'click');
  assert.equal(kind('act', 'move the pointer at (1, 2)'), 'click');
  assert.equal(kind('act', 'scroll at (1, 2)'), 'click');
  assert.equal(kind('act', 'drag'), 'click');
  assert.equal(kind('act', 'press the mouse button'), 'click');
  assert.equal(kind('act', 'type “click”'), 'type');
  assert.equal(kind('act', 'press Return'), 'key');
  assert.equal(kind('act', 'wait 500 ms'), 'wait');
  assert.equal(kind('act', 'act'), 'other');
  assert.equal(kind('shell_run', 'run click'), 'command');
  assert.equal(kind('shell_run', 'open a terminal for you: sh'), 'command');
  assert.equal(kind('shell_write', 'type “y”, enter in its terminal'), 'type');
  assert.equal(kind('observe', 'look at the screen'), 'look');
  assert.equal(kind('fs_read', 'read /etc/motd'), 'other');
  assert.equal(kind('fs_write', 'write /etc/motd (3 bytes)'), 'other');
  assert.equal(kind('session_open', 'open desk-1'), 'other');
  assert.equal(actionKind(event(1, 'action', 'type x')), 'other');
});

test('a held action says what the agent will do in the words of the action it was held at, and where', () => {
  const events = [
    event(0, 'started', 'Type salsa'),
    event(1, 'action', 'click at (683, 384), type “salsa”', { tool: 'act' }),
    event(2, 'confirmation', 'keyboard: click 683,384 left x1; type "salsa" on desk-1', { approval: 'ap-1' }),
  ];
  assert.deepEqual(heldOf(events, 'ap-1', 'desk-1'), {
    approval: 'ap-1',
    what: 'Click at (683, 384), type “salsa”',
    on: 'desk-1',
    raw: 'keyboard: click 683,384 left x1; type "salsa" on desk-1',
    more: '',
    cut: false,
    approver: false,
  });
  // It waits for none, or for one its events don't have yet.
  assert.equal(heldOf(events, null, 'desk-1'), null);
  assert.equal(heldOf(events, 'ap-2', 'desk-1'), null);
  // A run over several targets says the target in the action's words.
  const several = [event(1, 'action', 'run date on prod-ssh', { tool: 'shell_run', target: 'prod-ssh' }), event(2, 'confirmation', 'shell.run: date on prod-ssh', { approval: 'ap-1' })];
  assert.deepEqual(heldOf(several, 'ap-1', 'dev-ssh'), { approval: 'ap-1', what: 'Run date on prod-ssh', on: '', raw: 'shell.run: date on prod-ssh', more: '', cut: false, approver: false });
  // With no action said before it, the policy's words are all there is.
  const alone = [event(1, 'model', 'Hm.'), event(2, 'confirmation', 'shell.run: date on prod-ssh', { approval: 'ap-1' })];
  assert.deepEqual(heldOf(alone, 'ap-1', 'prod-ssh'), { approval: 'ap-1', what: 'shell.run: date on prod-ssh', on: '', raw: 'shell.run: date on prod-ssh', more: '', cut: false, approver: false });
  // Held for an approver (approver role): not the run's person's to decide.
  const approver = [event(1, 'confirmation', 'shell.run: date on prod-ssh', { approval: 'ap-1', hold: 'approver' })];
  assert.equal(heldOf(approver, 'ap-1', 'prod-ssh')?.approver, true);
  // The newest confirmation of that id (a restart writes a held call twice).
  const twice = [...events, event(3, 'resumed', ''), event(4, 'action', 'click at (1, 2)', { tool: 'act' }), event(5, 'confirmation', 'keyboard: click 1,2 left x1 on desk-1', { approval: 'ap-1' })];
  assert.equal(heldOf(twice, 'ap-1', 'desk-1')?.what, 'Click at (1, 2)');
});

test("the pill says a run's state, and while it runs who acts on its session", () => {
  assert.equal(pillOf(run({ state: 'running' }), 'agent', false), 'running');
  assert.equal(pillOf(run({ state: 'running' }), 'paused', false), 'paused');
  assert.equal(pillOf(run({ state: 'running' }), 'paused', true), 'asks');
  assert.equal(pillOf(run({ state: 'running' }), 'person', true), 'yours');
  // A run that waits or has ended says so, whoever has its session.
  assert.equal(pillOf(run({ state: 'waiting' }), 'paused', false), 'waiting');
  assert.equal(pillOf(run({ state: 'done' }), 'person', false), 'done');
  // Done though its last change failed.
  assert.equal(pillOf(run({ state: 'done', failed_step: { text: 'run exit 28' } }), 'agent', false), 'unfinished');
  assert.equal(toneOf('unfinished'), 'warning');
  const tones = Object.fromEntries(['starting', 'running', 'waiting', 'asking', 'asks', 'yours', 'paused', 'sleeping', 'done', 'failed', 'budget', 'killed', 'stopped', 'new'].map((p) => [p, toneOf(p)]));
  assert.deepEqual(tones, {
    starting: 'info', running: 'info',
    waiting: 'warning', asking: 'warning', asks: 'warning', yours: 'warning',
    paused: 'neutral', sleeping: 'neutral', stopped: 'neutral', new: 'neutral',
    done: 'neutral',
    failed: 'danger', budget: 'danger', killed: 'danger',
  });
});

test("a confirmation that expired is said so: it is neither the person's yes nor their no", () => {
  const decided = (decision: string) => steps([event(1, 'decided', decision, { approval: 'ap-1', decision })], null)[0];
  assert.deepEqual([decided('confirmed')?.label, decided('declined')?.label, decided('expired')?.label], ['confirmed', 'declined', 'expired']);
  assert.equal(decided('expired')?.text, '');
});

test('a decision another person made is said by their name, or as an approver’s when the server gives none', () => {
  const said = (decision: string, by?: string) => {
    const held = event(1, 'confirmation', 'shell.run: date', { approval: 'ap-1', hold: 'approver' });
    const step = steps([held, event(2, 'decided', decision, { approval: 'ap-1', decision, ...(by === undefined ? {} : { by_who: by }) })], null).at(-1);
    return [step?.label, step?.text];
  };
  assert.deepEqual(said('confirmed', 'bob@example.com'), ['confirmed-by', 'bob@example.com']);
  assert.deepEqual(said('declined', 'bob@example.com'), ['declined-by', 'bob@example.com']);
  assert.deepEqual(said('confirmed'), ['confirmed-other', '']);
  assert.deepEqual(said('expired', 'bob@example.com'), ['expired', '']);
});

test('a run started from a skill names it and its version after its task, as a skill picked later is named', () => {
  const from = steps(
    [
      event(0, 'started', 'Restart a service', { target: 'box', skill: { name: 'restart', version: 3, inputs: { service: 'nginx' } } }),
      event(1, 'model', 'Restarting.'),
      event(2, 'skill', 'check-disk, version 1', { name: 'check-disk', version: 1, inputs: {} }),
    ],
    null,
  );
  assert.deepEqual(
    from.map((s) => [s.seq, s.kind, s.label, s.text, s.as]),
    [
      [0, 'started', 'started', 'Restart a service', 'person'],
      [0, 'skill', 'skill', 'restart, version 3', 'note'],
      [1, 'model', 'model', 'Restarting.', 'agent'],
      [2, 'skill', 'skill', 'check-disk, version 1', 'note'],
    ],
  );
  // A plain task's start, or one whose skill isn't a name and a version, has its task alone.
  for (const detail of [{ target: 'box' }, { skill: null }, { skill: { name: 'restart' } }, { skill: 'restart' }]) {
    assert.deepEqual(steps([event(0, 'started', 'Print salsa', detail)], null).map((s) => s.kind), ['started']);
  }
});

test('the skills a run on a target may start from are those that name no target, or it', () => {
  const skill = (name: string, targets: string[]) => ({ name, description: '', inputs: [], targets, version: 1 });
  const all = [skill('any', []), skill('here', ['box', 'desk']), skill('there', ['desk'])];
  assert.deepEqual(skillsOn(all, 'box').map((k) => k.name), ['any', 'here']);
  assert.deepEqual(skillsOn(all, 'other').map((k) => k.name), ['any']);
  assert.deepEqual(skillsOn([], 'box'), []);
});

test("a person's decline is one step, and a result that failed is its code and the server's words", () => {
  const held = [
    event(0, 'action', 'run uptime', { tool: 'shell_run' }),
    event(1, 'confirmation', 'shell.run: uptime on prod-ssh', { approval: 'ap-1', expires_at: null }),
  ];
  const decided = (decision: string) => event(2, 'decided', decision, { approval: 'ap-1', decision });
  const denied = event(3, 'result', 'policy_denied: the dev user declined this action', { tool: 'shell_run', ok: false });
  // Declined: "You declined it.", once, and not the edge's policy_denied to the model after it.
  const declined = steps([...held, decided('declined'), denied, event(4, 'model', 'May I read /proc/loadavg instead?')], null);
  assert.deepEqual(declined.map((s) => s.label), ['action', 'declined', 'model']);
  assert.equal(declined[1]?.text, '');
  // Only the declined call's own refusal goes: a later call the policy refuses is a step.
  const later = event(6, 'result', 'policy_denied: no policy permits shell.run on prod-ssh', { tool: 'shell_run', ok: false });
  const again = steps([...held, decided('declined'), denied, event(5, 'action', 'run w', { tool: 'shell_run' }), later], null);
  assert.deepEqual(again.map((s) => [s.label, s.code, s.text]).slice(-2), [
    ['action', '', 'run w'],
    ['refused', 'policy_denied', 'no policy permits shell.run on prod-ssh'],
  ]);
  // A decline whose call came back with another error keeps that error.
  const gone = event(3, 'result', 'session_expired: the session has ended', { tool: 'shell_run', ok: false });
  assert.deepEqual(steps([...held, decided('declined'), gone], null).slice(-1).map((s) => [s.label, s.code, s.text]), [['failed', 'session_expired', 'the session has ended']]);
  // Expired and confirmed: their steps, and what comes after is kept.
  assert.deepEqual(steps([...held, decided('expired'), later], null).slice(-2).map((s) => s.label), ['expired', 'refused']);
  assert.deepEqual(steps([...held, decided('confirmed'), event(3, 'result', 'exit 0', { tool: 'shell_run', ok: true })], null).slice(-2).map((s) => [s.label, s.code]), [['confirmed', ''], ['result', '']]);
  // A person's pause or take-over is a refusal too, not a failure, and so is an action the policy lets
  // go only while a person watches (require_observer); a failure with no code is its words.
  for (const code of ['paused', 'control_revoked', 'observer_required']) assert.equal(steps([event(0, 'result', `${code}: held`, { tool: 'act', ok: false })], null)[0]?.label, 'refused');
  // What the server says of a hold is for the model (which tool to wait with): the code's sentence is all.
  for (const code of ['paused', 'control_revoked']) assert.equal(steps([event(0, 'result', `${code}: call wait_event`, { tool: 'act', ok: false })], null)[0]?.text, '');
  assert.deepEqual(REFUSALS, ['policy_denied', 'paused', 'control_revoked', 'observer_required']);
  const bare = steps([event(0, 'result', 'Not run: something', { tool: 'act', ok: false })], null)[0];
  assert.deepEqual([bare?.label, bare?.code, bare?.text], ['failed', '', 'Not run: something']);
});

// The API's error codes, as the edge says them (crates/salsa-edge/src/api.rs, `Code::as_str`).
function apiCodes(): string[] {
  const source = readFileSync(new URL('../../../../crates/salsa-edge/src/api.rs', import.meta.url), 'utf8');
  const body = /pub\(crate\) fn as_str\(self\) -> &'static str \{\n\s*match self \{\n([\s\S]*?)\n\s*\}\n\s*\}/.exec(source)?.[1] ?? '';
  return [...new Set([...body.matchAll(/=> "([a-z_]+)"/g)].map((m) => m[1]!))].sort();
}

test('each error code an action can come back with has a sentence of its own, as the app says it', () => {
  const codes = apiCodes();
  assert.ok(codes.includes('policy_denied') && codes.length > 20, `read the codes: ${codes.join(' ')}`);
  // `approval_required` is a confirmation, never a result; `agent_killed` ends the run.
  assert.deepEqual(Object.keys(FAILURES).sort(), codes.filter((c) => c !== 'approval_required' && c !== 'agent_killed'));
  assert.deepEqual(FAILURES, {
    policy_denied: 'Salsa’s policy for agents doesn’t allow this action.',
    paused: 'The session is paused, so the agent waits until it is handed back.',
    control_revoked: 'A person is in control, so the agent waits until they hand back.',
    unauthenticated: 'Salsa no longer recognised the agent, so it didn’t act.',
    forbidden: 'The agent may not do this here.',
    permission_denied: 'The target’s account may not read or write there.',
    target_denied: 'Salsa may not connect to the target’s address.',
    invalid_request: 'The agent’s request wasn’t valid, so Salsa didn’t act.',
    not_found: 'What the agent named isn’t there.',
    session_expired: 'The session had ended.',
    precondition_failed: 'What the agent acted on had changed, so it didn’t act.',
    out_of_bounds: 'The agent pointed outside the screen, so it didn’t act.',
    stale_observation: 'The screen had changed since the agent last looked, so it didn’t act.',
    target_unavailable: 'The target couldn’t be reached.',
    host_key_mismatch: 'The target’s host key isn’t the one Salsa knows, so Salsa didn’t connect.',
    auth_failed: 'The target refused the sign-in.',
    recording_behind: 'The session’s recording was behind, so Salsa held the action.',
    recording_invalid: 'The recording failed its check.',
    history_unavailable: 'Salsa can’t show that history.',
    rate_limited: 'The agent is over one of its limits, or too many of its actions wait for you.',
    busy: 'Salsa is busy starting other sessions.',
    store_away: 'Salsa’s database couldn’t be reached. Try again in a moment.',
    internal: 'Something went wrong inside Salsa.',
    invalid_client: 'Salsa didn’t know the app the agent named.',
    invalid_redirect_uri: 'Salsa didn’t know the address the agent named.',
    precondition_required: 'Salsa needed the version the agent changes, and it named none.',
    stale: 'What the agent changed had changed meanwhile.',
    exists: 'That name is taken already.',
    step_up_required: 'Salsa needed a person’s passkey for this, so the agent didn’t act.',
    observer_required: 'Salsa needed a person watching for this, so the agent didn’t act.',
  });
  // No sentence says a code (those that are words, `paused`, `stale`…, may be words of one).
  for (const [code, words] of Object.entries(FAILURES)) assert.doesNotMatch(words, /[a-z]+_[a-z_]+/, `${code}'s sentence names no code`);
  // Salsa's app says the same words (its catalogue, web/app/src/messages/en.ts).
  const en = readFileSync(new URL('../../../app/src/messages/en.ts', import.meta.url), 'utf8');
  const app = Object.fromEntries([...en.matchAll(/^ {2}'agent\.failure\.([a-z_]+)': '([^']*)',$/gm)].map((m) => [m[1]!, m[2]!]));
  assert.deepEqual(app, { ...FAILURES, other: 'It didn’t work ({code}).', none: 'It didn’t work.' });
  for (const [key, words] of [['refused', 'Not run:'], ['failed', 'Failed:'], ['declined', 'You declined it.'], ['expired', 'Nobody answered in time: the confirmation expired.']]) {
    assert.ok(en.includes(`'agent.step.${key}': '${words}',`), `the app's agent.step.${key} is ${words}`);
  }
});

test('a held call has what its action’s words don’t say, and whether that is all', () => {
  const held = (detail: Record<string, unknown>) => heldOf([event(0, 'action', 'run ls', { tool: 'shell_run' }), event(1, 'confirmation', 'shell.run: ls on fake', { approval: 'ap-1', ...detail })], 'ap-1', 'fake');
  const { more, cut } = held({ more: 'env A="1"', cut: true })!;
  assert.deepEqual([more, cut], ['env A="1"', true]);
  const plain = held({})!;
  assert.deepEqual([plain.what, plain.more, plain.cut], ['Run ls', '', false]);
});

test("an end in the agent's last words says them once: the step before it has them", () => {
  const said = [event(0, 'started', 'Print it'), event(1, 'model', 'Printed.')];
  const same = steps([...said, event(2, 'ended', 'Printed.')], null).at(-1)!;
  assert.deepEqual([same.kind, same.label, same.text], ['ended', 'ended-said', '']);
  // Other words, or words that weren't the step just before, are the end's own.
  const other = steps([...said, event(2, 'ended', 'Stopped by you')], null).at(-1)!;
  assert.deepEqual([other.label, other.text], ['ended', 'Stopped by you']);
  const later = steps([...said, event(2, 'message', 'And then?'), event(3, 'ended', 'Printed.')], null).at(-1)!;
  assert.deepEqual([later.label, later.text], ['ended', 'Printed.']);
});

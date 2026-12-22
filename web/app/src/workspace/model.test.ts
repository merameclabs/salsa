// The workspace's model.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { EMPTY, MAX_SESSIONS, close, hrefOf, joinedOf, keyOf, open, routeOf, select, selectedTab, withJoined, withKind } from './model.ts';

test("a target's tab and a join's tab are opened, selected and closed, and closing selects a neighbour", () => {
  let ws = EMPTY;
  const a = open(ws, { view: 'session', target: 'dev-ssh' });
  assert.equal(a.result, 'opened');
  ws = a.ws;
  assert.deepEqual(ws.tabs, [{ key: 't:dev-ssh', kind: 'target', name: 'dev-ssh', sessionKind: null }]);
  assert.equal(ws.selected, 't:dev-ssh');
  const b = open(ws, { view: 'join', session: 's1', kind: 'desktop' });
  assert.equal(b.result, 'opened');
  ws = b.ws;
  assert.deepEqual(ws.tabs[1], { key: 's:s1', kind: 'join', name: 's1', sessionKind: 'desktop' });
  assert.equal(ws.selected, 's:s1');
  ws = open(ws, { view: 'session', target: 'dev-vnc' }).ws;
  assert.deepEqual(ws.tabs.map((tab) => tab.key), ['t:dev-ssh', 's:s1', 't:dev-vnc']);
  // One tab per target and per joined session: opening again selects it.
  const again = open(ws, { view: 'session', target: 'dev-ssh' });
  assert.equal(again.result, 'selected');
  assert.equal(again.ws.tabs.length, 3);
  assert.equal(again.ws.selected, 't:dev-ssh');
  assert.equal(open(again.ws, { view: 'join', session: 's1', kind: 'desktop' }).result, 'selected');
  ws = select(again.ws, 's:s1');
  assert.equal(selectedTab(ws)?.name, 's1');
  assert.equal(select(ws, 't:none'), ws);
  // The tabs' keys and URLs: a target's by name, a join's with its kind.
  assert.equal(keyOf({ view: 'join', session: 'x', kind: 'terminal' }), 's:x');
  assert.deepEqual(ws.tabs.map(hrefOf), ['/app/targets/dev-ssh', '/app/sessions/s1?kind=desktop', '/app/targets/dev-vnc']);
  ws = withKind(ws, 't:dev-vnc', 'desktop');
  assert.equal(ws.tabs[2]?.sessionKind, 'desktop');
  // Closing the selected tab selects its right neighbour, else its left, else none.
  ws = close(ws, 's:s1');
  assert.deepEqual(ws.tabs.map((tab) => tab.key), ['t:dev-ssh', 't:dev-vnc']);
  assert.equal(ws.selected, 't:dev-vnc');
  ws = close(ws, 't:dev-vnc');
  assert.equal(ws.selected, 't:dev-ssh');
  // Closing another tab keeps the selection.
  ws = open(ws, { view: 'session', target: 'b' }).ws;
  ws = select(ws, 't:dev-ssh');
  ws = close(ws, 't:b');
  assert.equal(ws.selected, 't:dev-ssh');
  assert.equal(close(ws, 't:none'), ws);
  ws = close(ws, 't:dev-ssh');
  assert.deepEqual(ws, { tabs: [], selected: null });
  assert.equal(selectedTab(ws), null);
});

test('the workspace holds at most eight sessions', () => {
  assert.equal(MAX_SESSIONS, 8);
  let ws = EMPTY;
  for (let k = 0; k < MAX_SESSIONS; k += 1) {
    const next = open(ws, k % 2 === 0 ? { view: 'session', target: `t${k}` } : { view: 'join', session: `s${k}`, kind: 'terminal' });
    assert.equal(next.result, 'opened', `tab ${k + 1}`);
    ws = next.ws;
  }
  assert.equal(ws.tabs.length, 8);
  const ninth = open(ws, { view: 'session', target: 'ninth' });
  assert.equal(ninth.result, 'full');
  assert.equal(ninth.ws, ws);
  assert.equal(open(ws, { view: 'join', session: 's9', kind: 'desktop' }).result, 'full');
  // An open tab is still selected when the workspace is full.
  const again = open(ws, { view: 'session', target: 't0' });
  assert.equal(again.result, 'selected');
  assert.equal(again.ws.selected, 't:t0');
  // One closed, the ninth opens.
  assert.equal(open(close(ws, 't:t0'), { view: 'session', target: 'ninth' }).result, 'opened');
});

test("a join's tab is named by its session once that is read, and a target's tab never is", () => {
  let ws = open(EMPTY, { view: 'session', target: 'dev-ssh' }).ws;
  ws = open(ws, { view: 'join', session: 's1', kind: 'terminal' }).ws;
  const route = { view: 'join', session: 's1', kind: 'terminal' } as const;
  assert.equal(joinedOf(ws, route), null);
  const joined = { target: 'dev-ssh', who: 'erin@example.test' };
  ws = withJoined(ws, 's:s1', joined);
  assert.deepEqual(ws.tabs[1], { key: 's:s1', kind: 'join', name: 's1', sessionKind: 'terminal', joined });
  assert.deepEqual(joinedOf(ws, route), joined);
  // Another join's route, a target's route and a target's tab have none.
  assert.equal(joinedOf(ws, { view: 'join', session: 's2', kind: 'terminal' }), null);
  assert.equal(joinedOf(ws, { view: 'session', target: 'dev-ssh' }), null);
  assert.equal(withJoined(ws, 't:dev-ssh', joined).tabs[0]?.joined, undefined);
  // The tab keeps its URL, and goes with its name when it is closed.
  assert.equal(hrefOf(ws.tabs[1]!), '/app/sessions/s1?kind=terminal');
  assert.equal(joinedOf(close(ws, 's:s1'), route), null);
});

test("an admin's unlisted watch is a tab of its own, which keeps asking for one (invisible monitoring)", () => {
  const listed = { view: 'join', session: 's1', kind: 'desktop' } as const;
  const unlisted = { ...listed, unlisted: true } as const;
  let ws = open(EMPTY, listed).ws;
  const opened = open(ws, unlisted);
  assert.equal(opened.result, 'opened');
  ws = opened.ws;
  assert.deepEqual(ws.tabs[1], { key: 'u:s1', kind: 'join', name: 's1', sessionKind: 'desktop', unlisted: true });
  assert.equal(keyOf(unlisted), 'u:s1');
  assert.deepEqual(routeOf(ws.tabs[1]!), unlisted);
  assert.deepEqual(routeOf(ws.tabs[0]!), listed);
  assert.equal(hrefOf(ws.tabs[1]!), '/app/sessions/s1?kind=desktop&unlisted=1');
  assert.equal(open(ws, unlisted).result, 'selected');
});

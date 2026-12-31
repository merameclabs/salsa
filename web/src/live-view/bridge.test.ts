import assert from 'node:assert/strict';
import { test } from 'node:test';

import { Bridge, BridgeError, PROTOCOL_VERSION } from './bridge.ts';
import type { BridgeHandlers, BridgeWindow } from './bridge.ts';

type Posted = { message: Record<string, unknown>; origin: string };

/** A window whose parent records what the bridge posts, and whose message events the test sends. */
function fakeWindow() {
  const posted: Posted[] = [];
  const parent = {
    postMessage(message: Record<string, unknown>, origin: string) {
      posted.push({ message, origin });
    },
  };
  let listener: ((event: MessageEvent) => void) | null = null;
  const win: BridgeWindow = {
    parent,
    addEventListener(_type, l) {
      listener = l;
    },
  };
  const deliver = (source: unknown, origin: string, data: unknown) =>
    listener!({ source, origin, data } as unknown as MessageEvent);
  return { win, parent, posted, deliver };
}

const tick = () => new Promise((r) => setTimeout(r, 0));

function bridge(handlers: BridgeHandlers = {}) {
  const w = fakeWindow();
  return { ...w, bridge: new Bridge(w.win, handlers) };
}

const HOST = 'http://localhost:4001';

test('the bridge takes messages only from its parent, and pins the origin that answered', async () => {
  const inputs: unknown[] = [];
  const { bridge: b, parent, posted, deliver } = bridge({ toolInput: (a) => inputs.push(a) });
  // A request before the host answered ui/initialize isn't sent, and an "answer" to it pins no
  // origin: only ui/initialize's own does.
  let early: unknown = 'unsettled';
  void b.callTool('lease', { handle: 'sh-1', op: 'pause' }).then((r) => (early = r));
  assert.equal(posted.length, 0);
  const init = b.initialize('1.2.3');
  deliver(parent, 'https://evil.example', { jsonrpc: '2.0', id: 1, result: { isError: false } });
  await tick();
  assert.equal(b.origin, null);
  assert.equal(early, 'unsettled');
  // ui/initialize goes to the parent, to any origin: the host's isn't known yet.
  assert.equal(posted.length, 1);
  assert.equal(posted[0]!.origin, '*');
  const request = posted[0]!.message;
  assert.equal(request.method, 'ui/initialize');
  assert.deepEqual(request.params, {
    appInfo: { name: 'salsa-live-view', version: '1.2.3' },
    appCapabilities: { availableDisplayModes: ['inline'] },
    protocolVersion: PROTOCOL_VERSION,
  });
  const answer = { jsonrpc: '2.0', id: request.id, result: { protocolVersion: PROTOCOL_VERSION, hostCapabilities: { openLinks: {} } } };
  // Not from the parent, or not JSON-RPC 2.0: ignored.
  deliver({ other: true }, HOST, answer);
  deliver(parent, HOST, { ...answer, jsonrpc: '1.0' });
  deliver(parent, HOST, JSON.stringify(answer));
  deliver(null, HOST, answer);
  let settled = false;
  void init.then(() => (settled = true));
  await tick();
  assert.equal(settled, false, 'nothing answered it yet');
  assert.equal(b.origin, null);
  // The parent's answer: its origin is pinned.
  deliver(parent, HOST, answer);
  const host = await init;
  assert.deepEqual(host.hostCapabilities, { openLinks: {} });
  assert.equal(b.origin, HOST);
  // Every later message goes to that origin only: initialized first.
  assert.equal(posted[1]!.message.method, 'ui/notifications/initialized');
  assert.equal(posted[1]!.origin, HOST);
  // Messages from another origin, even the parent's window, are ignored.
  const input = { jsonrpc: '2.0', method: 'ui/notifications/tool-input', params: { arguments: { handle: 'sh-1' } } };
  deliver(parent, 'https://evil.example', input);
  deliver({}, HOST, input);
  assert.deepEqual(inputs, []);
  deliver(parent, HOST, input);
  assert.deepEqual(inputs, [{ handle: 'sh-1' }]);
  // A request's answer from another origin doesn't settle it.
  const call = b.callTool('lease', { handle: 'sh-1', op: 'pause' });
  const sent = posted.at(-1)!;
  assert.equal(sent.origin, HOST);
  assert.equal(sent.message.method, 'tools/call');
  deliver(parent, 'https://evil.example', { jsonrpc: '2.0', id: sent.message.id, result: { isError: false } });
  deliver(parent, HOST, { jsonrpc: '2.0', id: sent.message.id, error: { code: -32602, message: 'Unknown tool: lease' } });
  await assert.rejects(call, (e: unknown) => e instanceof BridgeError && e.code === -32602);
});

test("the bridge initializes, then takes the tool's input and result, and answers teardown", async () => {
  const seen: string[] = [];
  let tornDown = false;
  const { bridge: b, parent, posted, deliver } = bridge({
    toolInput: (a) => seen.push(`input ${JSON.stringify(a)}`),
    toolResult: (r) => seen.push(`result ${JSON.stringify(r)}`),
    teardown: async () => {
      await tick();
      tornDown = true;
      seen.push('teardown');
    },
  });
  // Nothing but ui/initialize goes before the host answers it.
  b.notify('ui/notifications/size-changed', { width: 1, height: 1 });
  assert.equal(posted.length, 0);
  const init = b.initialize('1.2.3');
  deliver(parent, HOST, { jsonrpc: '2.0', id: posted[0]!.message.id, result: {} });
  await init;
  assert.deepEqual(
    posted.map((p) => p.message.method),
    ['ui/initialize', 'ui/notifications/initialized'],
  );
  deliver(parent, HOST, { jsonrpc: '2.0', method: 'ui/notifications/tool-input', params: { arguments: { handle: 'sh-1', run_id: 'r/l' } } });
  deliver(parent, HOST, {
    jsonrpc: '2.0',
    method: 'ui/notifications/tool-result',
    params: { isError: false, structuredContent: { handle: 'sh-1' } },
  });
  assert.deepEqual(seen, [
    'input {"handle":"sh-1","run_id":"r/l"}',
    'result {"isError":false,"structuredContent":{"handle":"sh-1"}}',
  ]);
  // tools/call goes through the host, and its answer comes back.
  const call = b.callTool('live_view_ticket', { handle: 'sh-1' });
  const req = posted.at(-1)!.message;
  assert.deepEqual(req.params, { name: 'live_view_ticket', arguments: { handle: 'sh-1' } });
  deliver(parent, HOST, { jsonrpc: '2.0', id: req.id, result: { structuredContent: { kind: 'vnc' } } });
  assert.deepEqual(await call, { structuredContent: { kind: 'vnc' } });
  // size-changed, now that the host listens.
  b.notify('ui/notifications/size-changed', { width: 640, height: 480 });
  assert.deepEqual(posted.at(-1), {
    message: { jsonrpc: '2.0', method: 'ui/notifications/size-changed', params: { width: 640, height: 480 } },
    origin: HOST,
  });
  // ping, and an unknown request.
  deliver(parent, HOST, { jsonrpc: '2.0', id: 'p1', method: 'ping' });
  await tick();
  assert.deepEqual(posted.at(-1)!.message, { jsonrpc: '2.0', id: 'p1', result: {} });
  deliver(parent, HOST, { jsonrpc: '2.0', id: 9, method: 'ui/other' });
  await tick();
  assert.equal((posted.at(-1)!.message.error as { code: number }).code, -32601);
  // Teardown: the view closes what it holds first, then answers {}.
  deliver(parent, HOST, { jsonrpc: '2.0', id: 7, method: 'ui/resource-teardown', params: {} });
  assert.equal(tornDown, false);
  await tick();
  await tick();
  assert.equal(tornDown, true);
  assert.deepEqual(posted.at(-1), { message: { jsonrpc: '2.0', id: 7, result: {} }, origin: HOST });
});

test("the host's context reaches the view: ui/initialize's, then each change, from the pinned origin alone", async () => {
  const contexts: unknown[] = [];
  const { bridge: b, parent, posted, deliver } = bridge({ hostContext: (c) => contexts.push(c) });
  const init = b.initialize('1.2.3');
  deliver(parent, HOST, { jsonrpc: '2.0', id: posted[0]!.message.id, result: { hostContext: { theme: 'dark', displayMode: 'inline' } } });
  await init;
  assert.deepEqual(contexts, [{ theme: 'dark', displayMode: 'inline' }]);
  deliver(parent, HOST, { jsonrpc: '2.0', method: 'ui/notifications/host-context-changed', params: { theme: 'light' } });
  assert.deepEqual(contexts[1], { theme: 'light' });
  // Another origin's, or another window's: not heard.
  deliver(parent, 'https://evil.example', { jsonrpc: '2.0', method: 'ui/notifications/host-context-changed', params: { theme: 'dark' } });
  deliver({ other: true }, HOST, { jsonrpc: '2.0', method: 'ui/notifications/host-context-changed', params: { theme: 'dark' } });
  assert.equal(contexts.length, 2);
  // A host that answers with no context says nothing.
  const quiet: unknown[] = [];
  const second = bridge({ hostContext: (c) => quiet.push(c) });
  const again = second.bridge.initialize('1.2.3');
  second.deliver(second.parent, HOST, { jsonrpc: '2.0', id: second.posted[0]!.message.id, result: {} });
  await again;
  assert.deepEqual(quiet, []);
});

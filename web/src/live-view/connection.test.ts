import assert from 'node:assert/strict';
import { test } from 'node:test';

import { generatePopKey, popInput, publicJwk, verifyPop } from '@salsa/client/internal/net/pop.ts';
import { decodeControl, encodeControl } from '@salsa/client/internal/swp/control.ts';
import type { ControlMessage } from '@salsa/client/internal/swp/control.ts';
import { decodeFrames, encodeMessageFrames } from '@salsa/client/internal/swp/frame.ts';
import { LiveConnection, liveCodecs, liveEgress, readTicket, watchUrlOf } from './connection.ts';
import type { LiveEvents, LiveSocket } from './connection.ts';

/** A socket the test plays the edge on: what the view sent, decoded, and a way to answer. */
class FakeSocket implements LiveSocket {
  binaryType = 'blob';
  url: string;
  sent: ControlMessage[] = [];
  closed: [number | undefined, string | undefined] | null = null;
  onopen: ((event: unknown) => void) | null = null;
  onmessage: ((event: { data: unknown }) => void) | null = null;
  onclose: ((event: { code?: number; reason?: string }) => void) | null = null;
  onerror: ((event: unknown) => void) | null = null;

  constructor(url: string) {
    this.url = url;
  }

  send(data: Uint8Array<ArrayBuffer>): void {
    for (const frame of decodeFrames(data)) {
      assert.equal(frame.channel, 0, 'a live view sends on channel 0 only');
      this.sent.push(decodeControl(frame.payload));
    }
  }

  close(code?: number, reason?: string): void {
    this.closed = [code, reason];
  }

  /** The edge sends `m`. */
  receive(m: ControlMessage): void {
    const bytes = encodeMessageFrames(0, encodeControl(m));
    this.onmessage!({ data: bytes.slice().buffer });
  }
}

/** Waits until `f` holds, or fails after 5 s: as `net/connection.test.ts`'s, since an ECDSA
 * signature can take longer than a fixed short wait on a loaded machine. */
async function until(what: string, f: () => boolean): Promise<void> {
  const deadline = Date.now() + 5000;
  while (!f()) {
    if (Date.now() > deadline) assert.fail(`waited 5 s for ${what}`);
    await new Promise((r) => setTimeout(r, 1));
  }
}

function events(log: string[]): LiveEvents {
  return {
    joined: (m) => log.push(`joined ${m.role}`),
    lease: (m) => log.push(`lease ${m.state} ${m.request ?? '-'}`),
    marks: (m) => log.push(`marks ${m.ids.join(',')}`),
    video: (m) => log.push(`video ${m.type}`),
    cursor: (m) => log.push(`cursor ${m.type}`),
    error: (code) => log.push(`error ${code}`),
    ended: (closed, why) => log.push(`ended ${closed} ${why}`),
  };
}

test('the live view proves its key and joins with v, or stills without VideoDecoder', async () => {
  // v where the browser has VideoDecoder, else stills.
  assert.equal(liveEgress({ VideoDecoder: class {} }), 'v');
  assert.equal(liveEgress({}), 'stills');
  assert.equal(liveEgress({ VideoDecoder: 'not a constructor' }), 'stills');
  // The codecs its VideoDecoder takes, in the server's order: its Join says them.
  const takes = (...prefixes: string[]) => ({
    VideoDecoder: {
      isConfigSupported: (config: object) =>
        Promise.resolve({ supported: prefixes.some((p) => (config as { codec: string }).codec.startsWith(p)) }),
    },
  });
  assert.deepEqual(await liveCodecs(takes('av01', 'vp09', 'avc1')), ['av1', 'vp9', 'h264']);
  assert.deepEqual(await liveCodecs(takes('avc1', 'vp09')), ['vp9', 'h264']);
  assert.deepEqual(await liveCodecs(takes()), []);
  assert.deepEqual(await liveCodecs({}), []);
  assert.deepEqual(await liveCodecs({ VideoDecoder: { isConfigSupported: () => Promise.reject(new Error('no')) } }), []);

  for (const egress of ['v', 'stills'] as const) {
    const key = await generatePopKey();
    const jwk = await publicJwk(key.publicKey);
    // The key can't leave the view.
    assert.equal(key.privateKey.extractable, false);
    const log: string[] = [];
    let socket: FakeSocket | null = null;
    const ticket = 'v4.public.ticket';
    const edge = 'e-0123456789abcdef';
    const conn = new LiveConnection(
      {
        ticket,
        url: 'wss://127.0.0.1:8443/swp/live',
        edge,
        handle: 'sh-0123456789abcdef01234567',
        egress,
        ...(egress === 'v' ? { video: Promise.resolve(['av1' as const]) } : {}),
        key: key.privateKey,
        userAgent: 'test',
        socket: (url) => (socket = new FakeSocket(url)),
      },
      events(log),
    );
    const s = socket as unknown as FakeSocket;
    assert.equal(s.url, 'wss://127.0.0.1:8443/swp/live');
    assert.equal(s.binaryType, 'arraybuffer');
    // Hello: lite, with the view ticket.
    s.onopen!({});
    assert.deepEqual(s.sent[0], { type: 'Hello', versions: [1], client_mode: 'lite', user_agent: 'test', ticket });
    // The proof: the view's key over the PoP input, transport wss.
    const nonce = new Uint8Array(32).fill(7);
    s.receive({ type: 'Challenge', nonce });
    await until('a Proof', () => s.sent.length === 2);
    const proof = s.sent[1]!;
    assert.equal(proof.type, 'Proof');
    const input = await popInput(nonce, ticket, edge, 'wss');
    assert.equal(await verifyPop(jwk, input, (proof as { signature: Uint8Array<ArrayBuffer> }).signature), true);
    assert.equal(await verifyPop(jwk, await popInput(nonce, ticket, edge, 'webtransport'), (proof as { signature: Uint8Array<ArrayBuffer> }).signature), false);
    // Welcome: the Join, of the handle, with the egress.
    s.receive({ type: 'Welcome', version: 1, connection_id: 'c-1', server_version: 'x', heartbeat_ms: 5000 });
    await until('a Join', () => s.sent.length === 3);
    // (and, when the view said them, the codecs it decodes.)
    assert.deepEqual(s.sent[2], {
      type: 'Join',
      session_id: 'sh-0123456789abcdef01234567',
      egress,
      ...(egress === 'v' ? { video: ['av1'] } : {}),
    });
    // Every Ping gets its Pong.
    s.receive({ type: 'Ping', nonce: 42 });
    await until('a Pong', () => s.sent.length === 4);
    assert.deepEqual(s.sent[3], { type: 'Pong', nonce: 42 });
    s.receive({ type: 'Joined', session_id: 'sh-0123456789abcdef01234567', channel: 16, viewer_id: 'v-1', role: 'viewer' });
    s.receive({ type: 'Lease', state: 'paused', role: 'viewer', request: 'login', reason: 'Sign in' });
    // The agent's marks.
    s.receive({ type: 'Marks', screen: [1024, 768], ids: [1], kinds: ['point'], rects: [5, 6, 0, 0], labels: [''], texts: [''] });
    s.receive({ type: 'Closed', reason: 'client_closed' });
    await until('the end', () => log.length === 4);
    assert.deepEqual(log, ['joined viewer', 'lease paused login', 'marks 1', 'ended true client_closed']);
    assert.deepEqual(s.closed, [1000, 'closed']);
    conn.close();
    assert.equal(s.sent.length, 4, 'nothing after the end');
  }
});

// The view used the result's `url` and `watch_url` as given. The
// server builds both from a checked authority; a host that changed the result could not.
test('the view connects only to a wss URL, and opens only an https one', () => {
  const desktop = {
    handle: 'sh-1',
    kind: 'vnc',
    ticket: 'v4.public.x',
    url: 'wss://salsa.example/swp/live',
    edge: 'e-1',
    expires_at: '2026-11-20T10:00:00Z',
    watch_url: 'https://salsa.example/?join=sh-1',
  };
  assert.deepEqual(readTicket(desktop), {
    kind: 'vnc',
    ticket: 'v4.public.x',
    url: 'wss://salsa.example/swp/live',
    edge: 'e-1',
    watch_url: 'https://salsa.example/?join=sh-1',
  });
  // An ssh session: nothing to connect to. A session no page shows: no watch_url.
  const ssh = { ...desktop, kind: 'ssh', ticket: null, url: null, edge: null, watch_url: null };
  assert.deepEqual(readTicket(ssh), { kind: 'ssh', ticket: null, url: null, edge: null, watch_url: null });
  // Another scheme to connect to: the answer is refused whole.
  for (const url of ['ws://salsa.example/swp/live', 'https://salsa.example/swp/live', 'javascript:alert(1)', 'swp/live', 7]) {
    assert.equal(readTicket({ ...desktop, url }), null, String(url));
  }
  assert.equal(readTicket({ ...desktop, kind: 5 }), null);
  // Salsa on plain http://localhost (the quick start): ws: and http: to a loopback host alone.
  for (const host of ['localhost:8443', '127.0.0.1:8443', '[::1]:8443']) {
    const local = { ...desktop, url: `ws://${host}/swp/live`, watch_url: `http://${host}/app/inbox` };
    assert.deepEqual(readTicket(local), {
      kind: 'vnc',
      ticket: 'v4.public.x',
      url: local.url,
      edge: 'e-1',
      watch_url: local.watch_url,
    });
  }
  for (const url of ['ws://localhost.salsa.example/swp/live', 'ws://10.0.0.1/swp/live']) {
    assert.equal(readTicket({ ...desktop, url }), null, url);
  }
  assert.equal(watchUrlOf('http://localhost.salsa.example/app/inbox'), null);
  // Another scheme to open: no page to open, so no Take over.
  for (const url of ['http://salsa.example/', 'javascript:alert(1)', 'data:text/html,x', '/?join=sh-1', '', 7, undefined]) {
    assert.equal(watchUrlOf(url), null, String(url));
    assert.equal(readTicket({ ...desktop, watch_url: url })?.watch_url, null, String(url));
  }
  assert.equal(watchUrlOf('https://127.0.0.1:8443/?join=sh-1'), 'https://127.0.0.1:8443/?join=sh-1');
});

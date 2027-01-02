import assert from 'node:assert/strict';
import { test } from 'node:test';

import {
  type ControlMessage,
  type DisplayMessage,
  type TerminalMessage,
  Channel,
  type FeedbackMessage,
  type Frame,
  type InputMessage,
  ByteWriter,
  decodeControl,
  decodeDatagram,
  decodeInput,
  decodeFeedback,
  decodeFrames,
  encodeControl,
  encodeCursor,
  encodeDisplay,
  encodeFrame,
  encodeTerminal,
  encodeVideo,
} from '../swp/index.ts';
import { type ConnectionEvents, DIAL_AHEAD_MS, LAUNCH_AHEAD_MS, RECEIVED_HOLD_MS, SwpConnection, presentedIn, proxmoxIn, redirectIn, truncateUtf8, unreachableIn, unsupportedIn } from './connection.ts';
import { generatePopKey } from './pop.ts';
import type { NetState, PointerSent, PromptState, SessionState } from './protocol.ts';
import { type DialAhead, type Ticket, TicketError, type TicketRequest, type TicketSource } from './tickets.ts';
import type { Dialers, Transport } from './transport.ts';

const URL_ = 'wss://127.0.0.1:8443/swp';

test('truncateUtf8 keeps whole characters within the byte limit', () => {
  assert.equal(truncateUtf8('abc', 256), 'abc');
  assert.equal(truncateUtf8('a'.repeat(300), 256).length, 256);
  const cut = truncateUtf8('é'.repeat(200), 255);
  assert.equal(cut, 'é'.repeat(127));
});

/** Waits for what the connection does after promise reactions, WebCrypto among them: until `done`
 * holds, or fails after 5 s. A fixed wait was too short for an ECDSA signature on a loaded machine. */
async function until(done: () => boolean, what: string): Promise<void> {
  const deadline = Date.now() + 5000;
  while (!done()) {
    if (Date.now() > deadline) assert.fail(`waited 5 s for ${what}`);
    await new Promise((resolve) => setTimeout(resolve, 5));
  }
}

test('over WebTransport, bulk frames wait for the attachment and are dropped after Closed', async () => {
  // The host's ticket, with a certificate hash.
  const hash = 'cd'.repeat(32);
  const tickets: TicketSource = () =>
    Promise.resolve({ ticket: 'the-ticket', url: URL_, edge: 'e-1', webtransport: { certificate_hashes: [hash] } });
  // One transport, which the test plays the server on.
  const sent: ControlMessage[] = [];
  const closes: (number | undefined)[] = [];
  const link: Transport = {
    name: 'webtransport',
    onframes: null,
    ondatagram: null,
    onfault: null,
    onerror: null,
    onclose: null,
    send: (bytes) => {
      for (const frame of decodeFrames(bytes)) if (frame.channel === 0) sent.push(decodeControl(frame.payload));
    },
    sendDatagram: () => false,
    close: (code) => void closes.push(code),
  };
  const offered: string[][] = [];
  const dialers: Dialers = {
    webtransport: (hashes) => {
      offered.push(hashes);
      return { ready: Promise.resolve(link), abort: () => {} };
    },
    wss: () => ({ ready: new Promise<Transport>(() => {}), abort: () => {} }),
    setTimeout: () => undefined,
    clearTimeout: () => {},
  };
  const states: NetState[] = [];
  const sessions: SessionState[] = [];
  const heard: string[] = [];
  const events: ConnectionEvents = {
    state: (state) => void states.push(state),
    session: (state) => void sessions.push(state),
    diff: () => {},
    modes: () => {},
    notice: () => {},
    files: () => {},
    clipboard: () => {},
    desktopClipboard: () => {},
    prompt: () => {},
    rtt: () => {},
    displayEdge: (edge) => void heard.push(edge),
    display: (payload) => void heard.push(`display ${payload[0]}`),
    video: (payload) => void heard.push(`video ${payload[0]}`),
    cursor: () => {},
    cursorPosition: () => {},
    act: () => {},
    pointerSent: () => {},
    audio: () => {},
  };
  const main = (message: ControlMessage) =>
    link.onframes?.([{ channel: 0, flags: 0, payload: encodeControl(message) }], false);
  const bulk = (channel: number, first: number) =>
    link.onframes?.([{ channel, flags: 0, payload: new Uint8Array([first]) }], true);
  const connection = new SwpConnection('test', await generatePopKey(), events, { dialers, tickets });
  try {
    assert.equal(states.at(-1)?.transport, null, 'no transport before a connection');
    // What the page's WebCodecs decodes goes with the desktop's Open.
    connection.askVideo(['av1', 'h264']);
    connection.openDesktop('dev-vnc', 'v');
    await until(() => sent.length > 0, 'Hello');
    // The ticket was redeemed before the race, its hashes went to the dialer, and Hello carries
    // it on the winner.
    assert.deepEqual(offered, [[hash]]);
    assert.equal(states.at(-1)?.transport, 'webtransport');
    assert.equal(sent[0]?.type, 'Hello');
    assert.equal((sent[0] as { ticket?: string }).ticket, 'the-ticket');
    main({ type: 'Challenge', nonce: new Uint8Array(32) });
    await until(() => sent.length > 1, 'the answer to Challenge');
    assert.equal(sent[1]?.type, 'Proof');
    assert.equal(sent[2]?.type, 'Open', 'the Open follows the Proof, before Welcome');
    assert.deepEqual((sent[2] as { video?: string[] }).video, ['av1', 'h264']);
    main({ type: 'Welcome', version: 1, connection_id: 'c-1', server_version: 't', heartbeat_ms: 1000 });
    assert.equal(sent.filter((m) => m.type === 'Open').length, 1, 'Welcome sends it no second time');

    // Video comes on its stream before Opened comes on the main stream: kept, not refused.
    bulk(17, 1);
    bulk(17, 2);
    assert.deepEqual(heard, []);
    assert.deepEqual(closes, []);
    main({ type: 'Opened', session_id: 's-1', channel: 16, viewer_id: 'v-1' });
    assert.deepEqual(heard, ['begin', 'video 1', 'video 2'], 'after the attachment, in their order');
    assert.equal(sessions.at(-1)?.status, 'open');
    // From here on, as they come.
    bulk(17, 3);
    bulk(16, 4);
    assert.deepEqual(heard.slice(3), ['video 3', 'display 4']);

    // Closed comes on the main stream before the streams' last frames: those are dropped.
    main({ type: 'Closed', reason: 'client_closed' });
    assert.equal(heard.at(-1), 'end');
    const before = heard.length;
    bulk(17, 5);
    bulk(16, 6);
    assert.equal(heard.length, before);
    assert.deepEqual(closes, [], 'neither is a protocol error');
    assert.equal(states.at(-1)?.status, 'connected');
  } finally {
    connection.dispose();
  }
});

// Kept in step with the frame codec the test above plays the server with.
test('a frame the test encodes is one the connection decodes', () => {
  const out = new ByteWriter();
  const frame: Frame = { channel: 17, flags: 0, payload: new Uint8Array([1, 2]) };
  encodeFrame(frame, out);
  assert.deepEqual(decodeFrames(out.finish()), [frame]);
});

/** A connection the test plays the server for, over a fresh link at each dial: what it sent on
 * channels 0 and 2, and what it handed the display worker. */
async function desktopHarness(name: 'webtransport' | 'wss' = 'webtransport', source?: TicketSource) {
  const tickets: TicketSource =
    source ??
    (() =>
      Promise.resolve({ ticket: 'the-ticket', url: URL_, edge: 'e-1', webtransport: { certificate_hashes: ['ab'.repeat(32)] } }));
  const sessions: SessionState[] = [];
  const control: ControlMessage[] = [];
  const feedback: FeedbackMessage[] = [];
  /** Channel 2's messages by the send that carried them: one WebSocket message each. */
  const feedbackSends: FeedbackMessage[][] = [];
  const heard: string[] = [];
  const links: Transport[] = [];
  /** Channel 1's messages, each with how it went: as a datagram or on the main stream. */
  const input: [InputMessage, 'datagram' | 'stream'][] = [];
  const pointers: PointerSent[] = [];
  const dial = () => {
    const link: Transport = {
      name,
      onframes: null,
      ondatagram: null,
      onfault: null,
      onerror: null,
      onclose: null,
      send: (bytes) => {
        const sent: FeedbackMessage[] = [];
        for (const frame of decodeFrames(bytes)) {
          if (frame.channel === 0) control.push(decodeControl(frame.payload));
          if (frame.channel === 1) input.push([decodeInput(frame.payload), 'stream']);
          if (frame.channel === 2) sent.push(decodeFeedback(frame.payload));
        }
        feedback.push(...sent);
        if (sent.length > 0) feedbackSends.push(sent);
      },
      // As the WebTransport link does: one whole frame per datagram, none over WSS.
      sendDatagram: (bytes) => {
        if (name === 'wss') return false;
        const frame = decodeDatagram(bytes);
        assert.equal(frame.channel, 1);
        input.push([decodeInput(frame.payload), 'datagram']);
        return true;
      },
      close: () => {},
    };
    links.push(link);
    return { ready: Promise.resolve(link), abort: () => {} };
  };
  const dialers: Dialers = {
    webtransport: dial,
    wss: () => ({ ready: new Promise<Transport>(() => {}), abort: () => {} }),
    setTimeout: () => undefined,
    clearTimeout: () => {},
  };
  const events: ConnectionEvents = {
    state: () => {},
    session: (state) => void sessions.push(state),
    diff: () => {},
    modes: () => {},
    notice: () => {},
    files: () => {},
    clipboard: () => {},
    desktopClipboard: () => {},
    prompt: () => {},
    rtt: () => {},
    displayEdge: (edge, continues) => void heard.push(continues === true ? `${edge} continues` : edge),
    display: (payload) => void heard.push(`display ${payload[0]}`),
    video: () => {},
    cursor: () => {},
    cursorPosition: () => {},
    act: (act) => void heard.push(`act ${act.kind}${act.keys === undefined ? '' : ` ${act.keys}`}`),
    pointerSent: (sent) => void pointers.push(sent),
    audio: () => {},
  };
  const connection = new SwpConnection('test', await generatePopKey(), events, { dialers, tickets });
  const link = () => links.at(-1)!;
  const main = (message: ControlMessage) =>
    link().onframes?.([{ channel: 0, flags: 0, payload: encodeControl(message) }], false);
  const display = (m: DisplayMessage) =>
    link().onframes?.([{ channel: 16, flags: 0, payload: encodeDisplay(m) }], true);
  /** The handshake on the newest link, up to Welcome. */
  const handshake = async () => {
    await until(() => control.at(-1)?.type === 'Hello', 'Hello');
    const hello = control.length;
    main({ type: 'Challenge', nonce: new Uint8Array(32) });
    await until(() => control.slice(hello).some((m) => m.type === 'Proof'), 'Proof');
    // The attachment follows the Proof at once, before Welcome.
    const after = control.slice(hello).map((m) => m.type);
    assert.match(after[after.indexOf('Proof') + 1] ?? 'nothing', /^(Open|Join|Resume)$/, `the attachment behind the Proof: ${after.join(' ')}`);
    main({ type: 'Welcome', version: 1, connection_id: 'c-1', server_version: 't', heartbeat_ms: 1000 });
    const again = control.slice(hello).filter((m) => m.type === 'Open' || m.type === 'Join' || m.type === 'Resume');
    assert.equal(again.length, 1, 'Welcome sends it no second time');
  };
  /** The last message the connection sent on channel 0 other than its round-trip probes. */
  const attached = () => control.filter((m) => m.type !== 'Ping').at(-1);
  const restore = () => {
    connection.dispose();
  };
  return { connection, control, attached, feedback, feedbackSends, heard, input, pointers, links, main, display, handshake, restore, sessions };
}

/** Until a held `Received` has gone alone. */
const heldOut = () => new Promise((resolve) => setTimeout(resolve, RECEIVED_HOLD_MS + 30));

/** A feedback message without `Received.held_ms`, which depends on the clock. */
function unheld(m: FeedbackMessage | undefined): FeedbackMessage | undefined {
  if (m?.type !== 'Received') return m;
  return { type: 'Received', frame: m.frame };
}

/** A layout epoch's start, and frame 1: four messages. */
const START: DisplayMessage[] = [
  { type: 'Epoch', epoch: 1, reason: 'start' },
  { type: 'Layout', width: 64, height: 64 },
  { type: 'FrameBegin', frame: 1 },
  { type: 'FrameEnd', frame: 1 },
];

test("a resume carries display_seq, and Resumed's echo continues the stream", async () => {
  const h = await desktopHarness();
  try {
    h.connection.openDesktop('dev-rdp', 'passthrough');
    await h.handshake();
    assert.equal(h.attached()?.type, 'Open');
    h.main({ type: 'Opened', session_id: 's-1', channel: 16, viewer_id: 'v-1' });
    for (const m of START) h.display(m);
    assert.equal(h.connection.displaySeq, 4);
    // The connection drops: the resume carries what the page holds.
    h.links.at(-1)!.onclose?.({ code: 1006, reason: '' });
    await new Promise((resolve) => setTimeout(resolve, 250));
    await h.handshake();
    const resume = h.attached();
    assert.equal(resume?.type, 'Resume');
    assert.equal((resume as { display_seq?: number }).display_seq, 4);
    assert.equal((resume as { egress?: string }).egress, 'passthrough');
    // Resumed's echo: the display worker keeps its state, and the count goes on.
    h.heard.length = 0;
    h.main({ type: 'Resumed', session_id: 's-1', channel: 16, role: 'controller', display_seq: 4 });
    assert.deepEqual(h.heard, ['begin continues']);
    h.display({ type: 'FrameBegin', frame: 2 });
    h.display({ type: 'FrameEnd', frame: 2 });
    assert.equal(h.connection.displaySeq, 6);
    await heldOut();
    assert.deepEqual(unheld(h.feedback.at(-1)), { type: 'Received', frame: 2 });

    // A page that lost its picture resumes without display_seq, and starts again.
    h.connection.forgetDisplay();
    h.links.at(-1)!.onclose?.({ code: 1006, reason: '' });
    await new Promise((resolve) => setTimeout(resolve, 250));
    await h.handshake();
    const fresh = h.attached();
    assert.equal(fresh?.type, 'Resume');
    assert.equal((fresh as { display_seq?: number }).display_seq, undefined);
    h.heard.length = 0;
    h.main({ type: 'Resumed', session_id: 's-1', channel: 16, role: 'controller' });
    assert.deepEqual(h.heard, ['begin'], 'everything starts again');
    assert.equal(h.connection.displaySeq, 0);
  } finally {
    h.restore();
  }
  // An echo the Resume didn't carry is a protocol error.
  const bad = await desktopHarness();
  try {
    const closes: (number | undefined)[] = [];
    bad.connection.openDesktop('dev-rdp', 'passthrough');
    await bad.handshake();
    bad.links.at(-1)!.close = (code) => void closes.push(code);
    bad.main({ type: 'Opened', session_id: 's-1', channel: 16, viewer_id: 'v-1' });
    for (const m of START) bad.display(m);
    bad.links.at(-1)!.onclose?.({ code: 1006, reason: '' });
    await new Promise((resolve) => setTimeout(resolve, 250));
    await bad.handshake();
    bad.links.at(-1)!.close = (code) => void closes.push(code);
    bad.main({ type: 'Resumed', session_id: 's-1', channel: 16, role: 'controller', display_seq: 99 });
    assert.deepEqual(closes, [4000]);
  } finally {
    bad.restore();
  }
});

test('display_seq counts a Packed as the messages it carries', async () => {
  const h = await desktopHarness();
  try {
    h.connection.openDesktop('dev-rdp', 'passthrough');
    await h.handshake();
    h.main({ type: 'Opened', session_id: 's-1', channel: 16, viewer_id: 'v-1' });
    for (const m of START) h.display(m);
    assert.equal(h.connection.displaySeq, 4);
    // One message, as ever; or as many as it says, none of which is read here.
    h.display({ type: 'Packed', data: new Uint8Array([1, 2, 3]) });
    assert.equal(h.connection.displaySeq, 5);
    h.display({ type: 'Packed', data: new Uint8Array([1, 2, 3]), count: 40 });
    assert.equal(h.connection.displaySeq, 45);
  } finally {
    h.restore();
  }
});

test('display_seq restarts where a passthrough stream begins and counts on across a later Epoch', async () => {
  const h = await desktopHarness();
  const video = () =>
    h.links.at(-1)!.onframes?.(
      [
        {
          channel: 17,
          flags: 0,
          payload: encodeVideo({
            type: 'VideoConfig',
            codec: 'avc1.42e01f',
            width: 64,
            height: 64,
            picture_width: 64,
            picture_height: 64,
          }),
        },
      ],
      true,
    );
  try {
    h.connection.openDesktop('dev-rdp', 'passthrough');
    await h.handshake();
    h.main({ type: 'Opened', session_id: 's-1', channel: 16, viewer_id: 'v-1' });
    // The stream's first Epoch is message 1.
    for (const m of START) h.display(m);
    assert.equal(h.connection.displaySeq, 4);
    // A later Epoch (the host's reset) is one more message, not a new count.
    h.display({ type: 'Epoch', epoch: 2, reason: 'reset' });
    assert.equal(h.connection.displaySeq, 5);
    h.display({ type: 'Layout', width: 64, height: 64 });
    h.display({ type: 'FrameBegin', frame: 2 });
    h.display({ type: 'FrameEnd', frame: 2 });
    assert.equal(h.connection.displaySeq, 8);
    await heldOut();
    assert.deepEqual(unheld(h.feedback.at(-1)), { type: 'Received', frame: 2 }, 'the new epoch is a layout epoch');
    // The slot goes to V: the stream is over.
    video();
    assert.equal(h.connection.displaySeq, 0);
    // It comes back at an Epoch: a new stream, from 1.
    h.display({ type: 'Epoch', epoch: 3, reason: 'reset' });
    assert.equal(h.connection.displaySeq, 1);
    h.display({ type: 'Layout', width: 64, height: 64 });
    h.display({ type: 'FrameBegin', frame: 3 });
    h.display({ type: 'FrameEnd', frame: 3 });
    assert.equal(h.connection.displaySeq, 4);
    // A resume continues it after the return, and the count goes on across a later Epoch.
    h.links.at(-1)!.onclose?.({ code: 1006, reason: '' });
    await new Promise((resolve) => setTimeout(resolve, 250));
    await h.handshake();
    const resume = h.attached();
    assert.equal((resume as { display_seq?: number }).display_seq, 4);
    h.main({ type: 'Resumed', session_id: 's-1', channel: 16, role: 'controller', display_seq: 4 });
    h.display({ type: 'Epoch', epoch: 4, reason: 'reset' });
    assert.equal(h.connection.displaySeq, 5);
    // A begin that doesn't continue starts again: the next Epoch is message 1.
    h.links.at(-1)!.onclose?.({ code: 1006, reason: '' });
    await new Promise((resolve) => setTimeout(resolve, 250));
    await h.handshake();
    h.main({ type: 'Resumed', session_id: 's-1', channel: 16, role: 'controller' });
    assert.equal(h.connection.displaySeq, 0);
    h.display({ type: 'Epoch', epoch: 5, reason: 'refresh' });
    assert.equal(h.connection.displaySeq, 1);
    // The page forgets its display (a lost picture): 0 again.
    h.connection.forgetDisplay();
    assert.equal(h.connection.displaySeq, 0);
    // A lost picture (a lean primary's): 0 again; what the server
    // sent before it heard Lost counts, and its next Epoch, where the stream starts again, is
    // message 1. A later Epoch counts on.
    h.display({ type: 'Epoch', epoch: 6, reason: 'refresh' });
    h.display({ type: 'Layout', width: 64, height: 64 });
    h.connection.lost();
    assert.equal(h.connection.displaySeq, 0);
    h.display({ type: 'FrameBegin', frame: 7 });
    h.display({ type: 'FrameEnd', frame: 7 });
    assert.equal(h.connection.displaySeq, 2);
    h.display({ type: 'Epoch', epoch: 7, reason: 'reset' });
    assert.equal(h.connection.displaySeq, 1);
    h.display({ type: 'Layout', width: 64, height: 64 });
    h.display({ type: 'Epoch', epoch: 8, reason: 'reset' });
    assert.equal(h.connection.displaySeq, 3);
  } finally {
    h.restore();
  }
});

test("a terminal's page says whether it is visible: after it attaches when it isn't, and at each change", async () => {
  const h = await desktopHarness('wss');
  try {
    // A watched tty job, joined while its tab is hidden.
    h.connection.join('sh-1/j-1', 'v');
    h.connection.visibility('hidden');
    await h.handshake();
    assert.deepEqual(h.feedback, []);
    h.main({ type: 'Joined', session_id: 's-1', channel: 3, viewer_id: 'v-1', role: 'viewer' });
    assert.deepEqual(h.feedback.splice(0), [{ type: 'Visibility', state: 'hidden' }]);
    h.connection.visibility('visible');
    h.connection.visibility('visible');
    h.connection.visibility('hidden');
    assert.deepEqual(h.feedback.splice(0), [
      { type: 'Visibility', state: 'visible' },
      { type: 'Visibility', state: 'hidden' },
    ]);
  } finally {
    h.restore();
  }
});

test("a watcher's Follow along goes at each change and after each attachment while on; an agent's acts reach the page", async () => {
  const h = await desktopHarness();
  try {
    // On before the join: sent right after Joined.
    h.connection.join('sh-1', 'stills');
    h.connection.followAlong(true);
    await h.handshake();
    assert.deepEqual(h.feedback, []);
    h.main({ type: 'Joined', session_id: 's-1', channel: 16, viewer_id: 'v-1', role: 'viewer' });
    assert.deepEqual(h.feedback.splice(0), [{ type: 'FollowAlong', on: true }]);
    // Each change once.
    h.connection.followAlong(true);
    h.connection.followAlong(false);
    h.connection.followAlong(false);
    h.connection.followAlong(true);
    assert.deepEqual(h.feedback.splice(0), [
      { type: 'FollowAlong', on: false },
      { type: 'FollowAlong', on: true },
    ]);
    // An agent's act on channel 4 reaches the page.
    h.links.at(-1)!.onframes?.([{ channel: 4, flags: 0, payload: encodeCursor({ type: 'Act', kind: 'key', keys: 'Ctrl+S' }) }], false);
    assert.equal(h.heard.at(-1), 'act key Ctrl+S');
    // A resume while on says it again: the server's slot starts off at each attachment.
    h.links.at(-1)!.onclose?.({ code: 1006, reason: '' });
    await new Promise((resolve) => setTimeout(resolve, 250));
    await h.handshake();
    h.main({ type: 'Resumed', session_id: 's-1', channel: 16, role: 'viewer' });
    assert.deepEqual(h.feedback.splice(0), [{ type: 'FollowAlong', on: true }]);
  } finally {
    h.restore();
  }
});

test('Received follows each FrameEnd of a layout epoch, and Visibility each change', async () => {
  const h = await desktopHarness();
  try {
    h.connection.openDesktop('dev-rdp', 'passthrough');
    // Hidden before the session opens: sent right after Opened.
    h.connection.visibility('hidden');
    await h.handshake();
    assert.deepEqual(h.feedback, []);
    h.main({ type: 'Opened', session_id: 's-1', channel: 16, viewer_id: 'v-1' });
    assert.deepEqual(h.feedback.splice(0), [{ type: 'Visibility', state: 'hidden' }]);
    for (const m of START) h.display(m);
    h.display({ type: 'FrameBegin', frame: 2 });
    h.display({ type: 'FrameEnd', frame: 2 });
    // Frame 1's goes when frame 2's FrameEnd comes; frame 2's, with no Presented, at the hold's
    // end, saying how long it was held.
    assert.deepEqual(h.feedback.map(unheld), [{ type: 'Received', frame: 1 }]);
    await heldOut();
    const last = h.feedback.at(-1) as FeedbackMessage | undefined;
    assert.equal(last?.type === 'Received' && last.frame === 2 && (last.held_ms ?? 0) >= RECEIVED_HOLD_MS - 5, true, JSON.stringify(last));
    assert.deepEqual(h.feedback.splice(0).map(unheld), [
      { type: 'Received', frame: 1 },
      { type: 'Received', frame: 2 },
    ]);
    // Received goes before the display worker has the FrameEnd.
    assert.equal(h.heard.at(-1), 'display 6');
    // Each change once; the same state again sends nothing.
    h.connection.visibility('hidden');
    h.connection.visibility('away');
    h.connection.visibility('visible');
    assert.deepEqual(h.feedback.splice(0), [
      { type: 'Visibility', state: 'away' },
      { type: 'Visibility', state: 'visible' },
    ]);
    h.connection.lost();
    assert.deepEqual(h.feedback.splice(0), [{ type: 'Lost' }]);
    // A rects epoch (no Layout): no Received.
    h.display({ type: 'Epoch', epoch: 2, reason: 'refresh' });
    h.display({ type: 'CreateSurface', surface: 1, width: 8, height: 8 });
    h.display({ type: 'FrameBegin', frame: 3 });
    h.display({ type: 'FrameEnd', frame: 3 });
    assert.deepEqual(h.feedback, []);
  } finally {
    h.restore();
  }
});

test("a frame's Received waits for its Presented, and both go in one message", async () => {
  const h = await desktopHarness('wss');
  try {
    h.connection.openDesktop('dev-rdp', 'passthrough');
    await h.handshake();
    // The page asks for the display stream packed.
    assert.equal((h.attached() as { pack?: string }).pack, 'zstd');
    h.main({ type: 'Opened', session_id: 's-1', channel: 16, viewer_id: 'v-1' });
    for (const m of START) h.display(m);
    assert.equal(h.feedbackSends.length, 0, 'held for its Presented');
    await new Promise((resolve) => setTimeout(resolve, 5));
    h.connection.presented(1);
    assert.equal(h.feedbackSends.length, 1);
    const [received, presented] = h.feedbackSends[0] as FeedbackMessage[];
    assert.equal(received?.type, 'Received');
    assert.equal(received?.type === 'Received' && received.frame, 1);
    assert.ok(received?.type === 'Received' && (received.held_ms ?? 0) >= 4 && received.held_ms! <= RECEIVED_HOLD_MS, JSON.stringify(received));
    assert.deepEqual(presented, { type: 'Presented', frame: 1 });
    // A Presented of a frame before the held one goes alone, and the held one waits on.
    h.display({ type: 'FrameBegin', frame: 2 });
    h.display({ type: 'FrameEnd', frame: 2 });
    h.display({ type: 'FrameBegin', frame: 3 });
    h.display({ type: 'FrameEnd', frame: 3 });
    h.feedbackSends.length = 0;
    h.connection.presented(2);
    assert.deepEqual(h.feedbackSends.map((s) => s.map(unheld)), [[{ type: 'Presented', frame: 2 }]]);
    h.connection.presented(3);
    assert.deepEqual(h.feedbackSends.slice(1).map((s) => s.map(unheld)), [
      [
        { type: 'Received', frame: 3 },
        { type: 'Presented', frame: 3 },
      ],
    ]);
    // The attachment's end drops a held Received: nothing goes after it.
    h.display({ type: 'FrameBegin', frame: 4 });
    h.display({ type: 'FrameEnd', frame: 4 });
    h.feedbackSends.length = 0;
    h.main({ type: 'Closed', reason: 'client_closed' });
    await heldOut();
    assert.deepEqual(h.feedbackSends, []);
  } finally {
    h.restore();
  }
});

test('motion goes as a datagram and presses on the stream, every Pointer numbered from 1', async () => {
  const h = await desktopHarness('webtransport');
  try {
    h.connection.openDesktop('dev-vnc', 'v');
    await h.handshake();
    // Nothing goes before the attachment.
    h.connection.pointer({ x: 1, y: 1, buttons: 0 });
    assert.equal(h.input.length, 0);
    h.main({ type: 'Opened', session_id: 's-1', channel: 16, viewer_id: 'v-1' });
    // A drag: motion, a press, motion with it held, a release, motion; then a wheel notch.
    h.connection.pointer({ x: 10, y: 10, buttons: 0 });
    h.connection.pointer({ x: 11, y: 10, buttons: 1 });
    h.connection.pointer({ x: 12, y: 10, buttons: 1 });
    h.connection.pointer({ x: 13, y: 10, buttons: 1 });
    h.connection.pointer({ x: 14, y: 10, buttons: 0 });
    h.connection.pointer({ x: 15, y: 10, buttons: 0 });
    h.connection.pointer({ x: 15, y: 10, buttons: 0, wheel: 2 });
    h.connection.pointer({ x: 16, y: 10, buttons: 0 });
    const got = h.input.map(([m, via]) => {
      assert.equal(m.type, 'Pointer');
      const p = m as { seq?: number; buttons: number; wheel?: number };
      return [p.seq, p.buttons, p.wheel ?? null, via];
    });
    assert.deepEqual(got, [
      [1, 0, null, 'datagram'],
      [2, 1, null, 'stream'],
      [3, 1, null, 'datagram'],
      [4, 1, null, 'datagram'],
      [5, 0, null, 'stream'],
      [6, 0, null, 'datagram'],
      [7, 0, 2, 'stream'],
      [8, 0, null, 'datagram'],
    ]);
    // The test hook hears each, with its path.
    assert.deepEqual(
      h.pointers.map((p) => [p.seq, p.via, p.buttons, p.wheel]),
      got.map(([seq, buttons, wheel, via]) => [seq, via, buttons, wheel]),
    );
    assert.ok(h.pointers.every((p) => p.at > 1e12), 'timed as wall-clock ms');
    // A resume numbers from 1 again, and the first Pointer with no button held is motion.
    h.links.at(-1)!.onclose?.({ code: 1006, reason: '' });
    await new Promise((resolve) => setTimeout(resolve, 250));
    await h.handshake();
    assert.equal(h.attached()?.type, 'Resume');
    h.main({ type: 'Resumed', session_id: 's-1', channel: 16, role: 'controller' });
    h.input.length = 0;
    h.connection.pointer({ x: 20, y: 20, buttons: 0 });
    h.connection.pointer({ x: 21, y: 20, buttons: 4 });
    assert.deepEqual(
      h.input.map(([m, via]) => [(m as { seq?: number }).seq, via]),
      [
        [1, 'datagram'],
        [2, 'stream'],
      ],
    );
  } finally {
    h.restore();
  }
});

test("a locked pointer's relative motion goes on the stream, with its dx and dy", async () => {
  const h = await desktopHarness('webtransport');
  try {
    h.connection.openDesktop('dev-rdp', 'v');
    await h.handshake();
    h.main({ type: 'Opened', session_id: 's-1', channel: 16, viewer_id: 'v-1' });
    h.connection.pointer({ x: 10, y: 10, buttons: 0 });
    h.connection.pointer({ x: 13, y: 8, buttons: 0, dx: 3, dy: -2 });
    h.connection.pointer({ x: 13, y: 8, buttons: 1, dx: 0, dy: 0 });
    h.connection.pointer({ x: 14, y: 8, buttons: 0 });
    assert.deepEqual(
      h.input.map(([m, via]) => {
        const p = m as { seq?: number; dx?: number; dy?: number };
        return [p.seq, p.dx ?? null, p.dy ?? null, via];
      }),
      [
        [1, null, null, 'datagram'],
        [2, 3, -2, 'stream'],
        [3, 0, 0, 'stream'],
        [4, null, null, 'stream'],
      ],
    );
  } finally {
    h.restore();
  }
});

test('over WSS every Pointer goes on the stream, numbered', async () => {
  const h = await desktopHarness('wss');
  try {
    h.connection.openDesktop('dev-vnc', 'v');
    await h.handshake();
    h.main({ type: 'Opened', session_id: 's-1', channel: 16, viewer_id: 'v-1' });
    h.connection.pointer({ x: 10, y: 10, buttons: 0 });
    h.connection.pointer({ x: 11, y: 10, buttons: 1 });
    h.connection.pointer({ x: 12, y: 10, buttons: 1 });
    h.connection.pointer({ x: 12, y: 10, buttons: 0 });
    assert.deepEqual(
      h.input.map(([m, via]) => [(m as { seq?: number }).seq, via]),
      [
        [1, 'stream'],
        [2, 'stream'],
        [3, 'stream'],
        [4, 'stream'],
      ],
    );
    assert.deepEqual(
      h.pointers.map((p) => p.via),
      ['stream', 'stream', 'stream', 'stream'],
    );
  } finally {
    h.restore();
  }
});

/** A WebTransport certificate hash, so the harness's dialer is used. */
const HASHES = { certificate_hashes: ['ab'.repeat(32)] };

test('each attachment asks the ticket source, and a resume after a drop asks again', async () => {
  const asked: TicketRequest[] = [];
  const signals: AbortSignal[] = [];
  let n = 0;
  const source: TicketSource = (request, signal) => {
    asked.push(request);
    signals.push(signal);
    n += 1;
    return Promise.resolve({ ticket: `ticket-${n}`, url: URL_, edge: 'e-1', webtransport: HASHES });
  };
  const h = await desktopHarness('webtransport', source);
  try {
    h.connection.openDesktop('dev-rdp', 'v');
    await h.handshake();
    const hello = h.control.find((m) => m.type === 'Hello') as { ticket?: string } | undefined;
    assert.equal(hello?.ticket, 'ticket-1', "Hello carries the source's ticket");
    assert.equal(asked.length, 1);
    const open = asked[0]!;
    assert.equal(open.kind, 'open');
    assert.equal(open.kind === 'open' ? open.target : null, 'dev-rdp');
    assert.deepEqual(Object.keys(open.jwk).sort(), ['crv', 'kty', 'x', 'y']);
    h.main({ type: 'Opened', session_id: 's-1', channel: 16, viewer_id: 'v-1' });
    // A drop: the resume asks again, for the session's slot, with the same key.
    h.links.at(-1)!.onclose?.({ code: 1006, reason: '' });
    await until(() => asked.length === 2, 'the resume to ask the source');
    assert.deepEqual(asked[1], { kind: 'resume', session: 's-1', viewer: 'v-1', jwk: open.jwk });
    await h.handshake();
    const hellos = h.control.filter((m) => m.type === 'Hello') as { ticket?: string }[];
    assert.equal(hellos.at(-1)?.ticket, 'ticket-2', 'each attachment has its own ticket');
    assert.equal(h.attached()?.type, 'Resume');
    // A join asks too.
    h.connection.dispose();
    const j = await desktopHarness('webtransport', source);
    try {
      j.connection.join('s-2', 'v');
      await until(() => asked.length === 3, 'the join to ask the source');
      assert.deepEqual({ ...asked[2], jwk: undefined }, { kind: 'join', session: 's-2', jwk: undefined });
      // dispose aborts a request in flight.
    } finally {
      j.restore();
    }
    assert.ok(signals.slice(0, 2).every((s) => !s.aborted), 'answered requests are not aborted');
  } finally {
    h.restore();
  }
});

test('a connection closed with 4005 (the session moved to another edge) resumes at once, a drop after the backoff', async () => {
  const asked: TicketRequest[] = [];
  const source: TicketSource = (request) => {
    asked.push(request);
    return Promise.resolve({ ticket: `ticket-${asked.length}`, url: URL_, edge: 'e-1', webtransport: HASHES });
  };
  const h = await desktopHarness('webtransport', source);
  try {
    h.connection.openDesktop('dev-rdp', 'v');
    await h.handshake();
    h.main({ type: 'Opened', session_id: 's-1', channel: 16, viewer_id: 'v-1' });
    h.links.at(-1)!.onclose?.({ code: 4005, reason: 'the session moves to another edge' });
    // Within the first backoff's 100 ms.
    await new Promise((res) => setTimeout(res, 30));
    assert.equal(asked.length, 2, 'the resume is asked at once');
    assert.equal(asked[1]?.kind, 'resume');
    assert.notEqual(h.sessions.at(-1)?.status, 'error');
    await h.handshake();
    assert.equal(h.attached()?.type, 'Resume');
    // A drop waits for the backoff.
    h.links.at(-1)!.onclose?.({ code: 1006, reason: '' });
    await new Promise((res) => setTimeout(res, 30));
    assert.equal(asked.length, 2, 'a drop waits for the backoff');
    await until(() => asked.length === 3, 'the resume after the backoff');
  } finally {
    h.restore();
  }
});

test("a live view's resume answered by Joined takes the new slot's viewer id, and the next resume names it", async () => {
  // An embed view's slot goes with its connection: its Resume joins the desktop again, and the
  // edge answers Joined with the new slot.
  const asked: TicketRequest[] = [];
  const source: TicketSource = (request) => {
    asked.push(request);
    return Promise.resolve({ ticket: `ticket-${asked.length}`, url: URL_, edge: 'e-1', webtransport: HASHES });
  };
  const h = await desktopHarness('webtransport', source);
  try {
    h.connection.join('sh-1', 'v');
    await h.handshake();
    h.main({ type: 'Joined', session_id: 'sh-1', channel: 16, viewer_id: 'v-1', role: 'viewer' });
    for (const [was, now] of [
      ['v-1', 'v-2'],
      ['v-2', 'v-3'],
    ] as const) {
      h.links.at(-1)!.onclose?.({ code: 1006, reason: '' });
      await until(() => asked.at(-1)?.kind === 'resume' && (asked.at(-1) as { viewer: string }).viewer === was, `a resume of ${was}`);
      await h.handshake();
      assert.equal(h.attached()?.type, 'Resume');
      h.main({ type: 'Joined', session_id: 'sh-1', channel: 16, viewer_id: now, role: 'viewer' });
      const state = h.sessions.at(-1);
      assert.deepEqual([state?.status, state?.viewerId, state?.role], ['open', now, 'viewer']);
    }
  } finally {
    h.restore();
  }
});

test("a refused Open's certificate_mismatch keeps the certificate the target presented, and nothing else of a message", async () => {
  const sha = '0123456789abcdef'.repeat(4);
  const source: TicketSource = () => Promise.resolve({ ticket: 't', url: URL_, edge: 'e-1', webtransport: HASHES });
  for (const [code, message, presented] of [
    ['certificate_mismatch', `presented ${sha}`, sha],
    ['certificate_mismatch', undefined, undefined],
    ['certificate_mismatch', `presented ${sha.toUpperCase()}`, undefined],
    ['auth_failed', `presented ${sha}`, undefined],
  ] as const) {
    const h = await desktopHarness('webtransport', source);
    try {
      h.connection.openDesktop('dev-vnc', 'v');
      await h.handshake();
      h.main({ type: 'Error', code, ...(message === undefined ? {} : { message }) });
      await until(() => h.sessions.at(-1)?.status === 'error', 'the error');
      assert.equal(h.sessions.at(-1)?.error, code);
      assert.equal(h.sessions.at(-1)?.presented, presented, `${code} ${message}`);
    } finally {
      h.restore();
    }
  }
  assert.equal(presentedIn('certificate_mismatch', `presented ${sha} and more`), null);
  assert.equal(presentedIn('certificate_mismatch', `presented ${sha.slice(1)}`), null);
});

test("a refused Open's target_unsupported keeps why, legacy or drawing, and nothing else of a message", async () => {
  const source: TicketSource = () => Promise.resolve({ ticket: 't', url: URL_, edge: 'e-1', webtransport: HASHES });
  for (const [code, message, unsupported] of [
    ['target_unsupported', 'legacy', 'legacy'],
    ['target_unsupported', 'drawing', 'drawing'],
    ['target_unsupported', undefined, undefined],
    ['target_unsupported', 'legacy: set the class to full', undefined],
    ['target_protocol', 'legacy', undefined],
  ] as const) {
    const h = await desktopHarness('webtransport', source);
    try {
      h.connection.openDesktop('dev-rdp', 'v');
      await h.handshake();
      h.main({ type: 'Error', code, ...(message === undefined ? {} : { message }) });
      await until(() => h.sessions.at(-1)?.status === 'error', 'the error');
      assert.equal(h.sessions.at(-1)?.error, code);
      assert.equal(h.sessions.at(-1)?.unsupported, unsupported, `${code} ${message}`);
      assert.equal(h.sessions.at(-1)?.presented, undefined);
    } finally {
      h.restore();
    }
  }
  assert.equal(unsupportedIn('target_unsupported', 'toString'), null);
});

test("a refused Open's target_unreachable keeps waiting (its computer waits for an admin), and nothing else of a message", async () => {
  const source: TicketSource = () => Promise.resolve({ ticket: 't', url: URL_, edge: 'e-1', webtransport: HASHES });
  for (const [code, message, unreachable] of [
    ['target_unreachable', 'waiting', 'waiting'],
    ['target_unreachable', undefined, undefined],
    ['target_unreachable', 'waiting: pc-1 waits', undefined],
    ['target_unsupported', 'waiting', undefined],
  ] as const) {
    const h = await desktopHarness('webtransport', source);
    try {
      h.connection.openDesktop('pc-1', 'v');
      await h.handshake();
      h.main({ type: 'Error', code, ...(message === undefined ? {} : { message }) });
      await until(() => h.sessions.at(-1)?.status === 'error', 'the error');
      assert.equal(h.sessions.at(-1)?.error, code);
      assert.equal(h.sessions.at(-1)?.unreachable, unreachable, `${code} ${message}`);
      assert.equal(h.sessions.at(-1)?.unsupported, undefined);
    } finally {
      h.restore();
    }
  }
  assert.equal(unreachableIn('target_unreachable', 'offline'), 'offline');
  assert.equal(unreachableIn('target_unreachable', 'toString'), null);
});

test("a refused Open's Proxmox word (a console that didn't open) is kept with its own code alone", async () => {
  const source: TicketSource = () => Promise.resolve({ ticket: 't', url: URL_, edge: 'e-1', webtransport: HASHES });
  for (const [code, message, proxmox] of [
    ['target_unreachable', 'proxmox_not_running', 'proxmox_not_running'],
    ['target_unreachable', 'proxmox_refused', 'proxmox_refused'],
    ['auth_failed', 'proxmox_token', 'proxmox_token'],
    ['auth_failed', 'proxmox_not_running', undefined],
    ['target_unreachable', 'proxmox_not_running: VM 102 is stopped', undefined],
    ['auth_failed', undefined, undefined],
  ] as const) {
    const h = await desktopHarness('webtransport', source);
    try {
      h.connection.openDesktop('pve-vm', 'v');
      await h.handshake();
      h.main({ type: 'Error', code, ...(message === undefined ? {} : { message }) });
      await until(() => h.sessions.at(-1)?.status === 'error', 'the error');
      assert.equal(h.sessions.at(-1)?.error, code);
      assert.equal(h.sessions.at(-1)?.proxmox, proxmox, `${code} ${message}`);
      assert.equal(h.sessions.at(-1)?.unreachable, undefined);
      assert.equal(h.sessions.at(-1)?.redirect, undefined);
    } finally {
      h.restore();
    }
  }
  assert.equal(proxmoxIn('auth_failed', 'toString'), null);
});

test("a refused Open's redirect word (an RDS broker's redirect not followed) is kept with its own code alone", async () => {
  const source: TicketSource = () => Promise.resolve({ ticket: 't', url: URL_, edge: 'e-1', webtransport: HASHES });
  for (const [code, message, redirect] of [
    ['target_denied', 'unlisted_session_host', 'unlisted_session_host'],
    ['certificate_mismatch', 'session_host_pin', 'session_host_pin'],
    ['target_protocol', 'redirected_again', 'redirected_again'],
    ['target_unsupported', 'no_session_hosts', 'no_session_hosts'],
    ['target_unsupported', 'unnamed_session_host', 'unnamed_session_host'],
    ['target_denied', 'session_host_pin', undefined],
    ['target_denied', 'unlisted_session_host: rdsh9', undefined],
    ['target_denied', undefined, undefined],
  ] as const) {
    const h = await desktopHarness('webtransport', source);
    try {
      h.connection.openDesktop('farm', 'v');
      await h.handshake();
      h.main({ type: 'Error', code, ...(message === undefined ? {} : { message }) });
      await until(() => h.sessions.at(-1)?.status === 'error', 'the error');
      assert.equal(h.sessions.at(-1)?.error, code);
      assert.equal(h.sessions.at(-1)?.redirect, redirect, `${code} ${message}`);
      assert.equal(h.sessions.at(-1)?.presented, undefined);
      assert.equal(h.sessions.at(-1)?.unsupported, undefined);
    } finally {
      h.restore();
    }
  }
  assert.equal(redirectIn('target_denied', 'toString'), null);
});

test("a ticket source's TicketError code is the session's error, and a ticket without a wss url is refused", async () => {
  // A refusal the source names: the open ends with its code, and nothing is dialed.
  const refused = await desktopHarness('webtransport', () => Promise.reject(new TicketError('forbidden', 'not this one')));
  try {
    refused.connection.openDesktop('dev-rdp', 'v');
    await until(() => refused.sessions.at(-1)?.status === 'error', 'the error');
    assert.equal(refused.sessions.at(-1)?.error, 'forbidden');
    assert.equal(refused.links.length, 0);
  } finally {
    refused.restore();
  }
  // Any other failure is ticket_source.
  const broken = await desktopHarness('webtransport', () => Promise.reject(new Error('the backend is down')));
  try {
    broken.connection.openDesktop('dev-rdp', 'v');
    await until(() => broken.sessions.at(-1)?.status === 'error', 'the error');
    assert.equal(broken.sessions.at(-1)?.error, 'ticket_source');
  } finally {
    broken.restore();
  }
  // A ticket that doesn't pass the checks is ticket_invalid, and is never dialed.
  const bad: unknown[] = [
    { ticket: 't', url: 'https://127.0.0.1:8443/swp', edge: 'e-1', webtransport: null },
    { ticket: 't', url: 'ws://127.0.0.1:8443/swp', edge: 'e-1', webtransport: null },
    { ticket: 't', url: 'not a url', edge: 'e-1', webtransport: null },
    { ticket: 'x'.repeat(4097), url: URL_, edge: 'e-1', webtransport: null },
    { ticket: 't', url: URL_, edge: 1, webtransport: null },
    { ticket: 't', url: URL_, edge: 'e-1', webtransport: { certificate_hashes: ['nothex'] } },
    null,
  ];
  for (const ticket of bad) {
    const h = await desktopHarness('webtransport', () => Promise.resolve(ticket as Ticket));
    try {
      h.connection.openDesktop('dev-rdp', 'v');
      await until(() => h.sessions.at(-1)?.status === 'error', 'the error');
      assert.equal(h.sessions.at(-1)?.error, 'ticket_invalid', JSON.stringify(ticket)?.slice(0, 80));
      assert.equal(h.links.length, 0);
    } finally {
      h.restore();
    }
  }
  // A resume retries a source that failed without a name, then ends at a named refusal.
  let calls = 0;
  const flaky = await desktopHarness('webtransport', (request) => {
    calls += 1;
    if (request.kind === 'open') return Promise.resolve({ ticket: 'ok', url: URL_, edge: 'e-1', webtransport: HASHES });
    return Promise.reject(calls === 2 ? new Error('blip') : new TicketError('not_found'));
  });
  try {
    flaky.connection.openDesktop('dev-rdp', 'v');
    await flaky.handshake();
    flaky.main({ type: 'Opened', session_id: 's-1', channel: 16, viewer_id: 'v-1' });
    flaky.links.at(-1)!.onclose?.({ code: 1006, reason: '' });
    await until(() => flaky.sessions.at(-1)?.error === 'not_found', 'the resume to end at not_found');
    assert.equal(calls, 3, 'the unnamed failure was retried once');
  } finally {
    flaky.restore();
  }
});

test('close() gives up a launch the server has not seen, and a Close sent ends the session at a drop', async () => {
  // While the ticket is asked for: the request is aborted, the session closes, nothing is dialed,
  // and the answer that comes anyway is dropped.
  let answer: ((ticket: Ticket) => void) | null = null;
  const signals: AbortSignal[] = [];
  const slow = await desktopHarness('webtransport', (_request, signal) => {
    signals.push(signal);
    return new Promise((resolve) => {
      answer = resolve;
    });
  });
  try {
    slow.connection.openDesktop('dev-vnc', 'v');
    await until(() => signals.length === 1, 'the source to be asked');
    slow.connection.close();
    assert.equal(signals[0]!.aborted, true, "the source's signal aborts at close()");
    assert.equal(slow.sessions.at(-1)?.status, 'closed');
    assert.equal(slow.sessions.at(-1)?.error, undefined);
    answer!({ ticket: 'late', url: URL_, edge: 'e-1', webtransport: HASHES });
    await new Promise((r) => setTimeout(r, 20));
    assert.equal(slow.links.length, 0, 'a ticket answered after close() is never used');
    assert.equal(slow.sessions.at(-1)?.status, 'closed');
  } finally {
    slow.restore();
  }
  // During the handshake: the transport is closed, and no Open is sent.
  const h = await desktopHarness('webtransport');
  try {
    h.connection.openDesktop('dev-vnc', 'v');
    await until(() => h.attached()?.type === 'Hello', 'Hello');
    h.connection.close();
    assert.equal(h.sessions.at(-1)?.status, 'closed');
    main(h, { type: 'Challenge', nonce: new Uint8Array(32) });
    await new Promise((r) => setTimeout(r, 20));
    assert.ok(!h.control.some((m) => m.type === 'Proof' || m.type === 'Open' || m.type === 'Close'), 'nothing more is sent');
  } finally {
    h.restore();
  }
  // Once Open is sent: Close follows it; a drop before Closed ends the session, without a resume.
  let asked = 0;
  const o = await desktopHarness('webtransport', () => {
    asked += 1;
    return Promise.resolve({ ticket: `t-${asked}`, url: URL_, edge: 'e-1', webtransport: HASHES });
  });
  try {
    o.connection.openDesktop('dev-vnc', 'v');
    await o.handshake();
    assert.equal(o.attached()?.type, 'Open');
    o.connection.close();
    assert.equal(o.attached()?.type, 'Close');
    o.main({ type: 'Opened', session_id: 's-1', channel: 16, viewer_id: 'v-1' });
    o.links.at(-1)!.onclose?.({ code: 1006, reason: '' });
    await new Promise((r) => setTimeout(r, 20));
    assert.equal(o.sessions.at(-1)?.status, 'closed');
    assert.equal(asked, 1, 'no resume is asked for');
  } finally {
    o.restore();
  }
  // Its Open behind its Proof, before Welcome: the server will read it, so Close follows it.
  const w = await desktopHarness('webtransport');
  try {
    w.connection.openDesktop('dev-vnc', 'v');
    await until(() => w.attached()?.type === 'Hello', 'Hello');
    main(w, { type: 'Challenge', nonce: new Uint8Array(32) });
    await until(() => w.attached()?.type === 'Open', 'the Open behind the Proof');
    w.connection.close();
    assert.equal(w.attached()?.type, 'Close');
  } finally {
    w.restore();
  }
  // During a resume's backoff: the resume is given up, and the session closes.
  let n = 0;
  const r = await desktopHarness('webtransport', () => {
    n += 1;
    return n === 1
      ? Promise.resolve({ ticket: 't-1', url: URL_, edge: 'e-1', webtransport: HASHES })
      : Promise.reject(new TicketError('busy'));
  });
  try {
    r.connection.openDesktop('dev-vnc', 'v');
    await r.handshake();
    r.main({ type: 'Opened', session_id: 's-1', channel: 16, viewer_id: 'v-1' });
    r.links.at(-1)!.onclose?.({ code: 1006, reason: '' });
    await until(() => n === 2, 'the resume to ask');
    r.connection.close();
    assert.equal(r.sessions.at(-1)?.status, 'closed');
    await new Promise((res) => setTimeout(res, 400));
    assert.equal(n, 2, 'no resume is asked for after close()');
  } finally {
    r.restore();
  }
});

test("a resume the server refuses because its store is away is asked again, not given up", async () => {
  // The session goes on at the server meanwhile, so the page keeps asking.
  let n = 0;
  const r = await desktopHarness('webtransport', () => {
    n += 1;
    return n === 1
      ? Promise.resolve({ ticket: 't-1', url: URL_, edge: 'e-1', webtransport: HASHES })
      : Promise.reject(new TicketError('store_away'));
  });
  try {
    r.connection.openDesktop('dev-vnc', 'v');
    await r.handshake();
    r.main({ type: 'Opened', session_id: 's-1', channel: 16, viewer_id: 'v-1' });
    r.links.at(-1)!.onclose?.({ code: 1006, reason: '' });
    await until(() => n === 3, 'the resume to ask again after store_away');
    assert.notEqual(r.sessions.at(-1)?.status, 'error', 'the session failed on store_away');
  } finally {
    r.connection.close();
    r.restore();
  }
});

function main(h: { links: Transport[] }, message: ControlMessage): void {
  h.links.at(-1)!.onframes?.([{ channel: 0, flags: 0, payload: encodeControl(message) }], false);
}

test("a terminal joiner's first Watchers comes with its attachment, after the Modes that precedes it", async () => {
  // The server sends a joining terminal `Joined`, the
  // latest `Modes` on the terminal's channel, then `Watchers`. That list names whoever was there
  // already, who didn't start watching; only a later list announces anyone.
  const sent: ControlMessage[] = [];
  const link: Transport = {
    name: 'webtransport',
    onframes: null,
    ondatagram: null,
    onfault: null,
    onerror: null,
    onclose: null,
    send: (bytes) => {
      for (const frame of decodeFrames(bytes)) if (frame.channel === 0) sent.push(decodeControl(frame.payload));
    },
    sendDatagram: () => false,
    close: () => {},
  };
  const dialers: Dialers = {
    webtransport: () => ({ ready: Promise.resolve(link), abort: () => {} }),
    wss: () => ({ ready: new Promise<Transport>(() => {}), abort: () => {} }),
    setTimeout: () => undefined,
    clearTimeout: () => {},
  };
  const tickets: TicketSource = () =>
    Promise.resolve({ ticket: 't', url: URL_, edge: 'e-1', webtransport: { certificate_hashes: ['cd'.repeat(32)] } });
  const sessions: SessionState[] = [];
  const events: ConnectionEvents = {
    state: () => {},
    session: (state) => void sessions.push(state),
    diff: () => {},
    modes: () => {},
    notice: () => {},
    files: () => {},
    clipboard: () => {},
    desktopClipboard: () => {},
    prompt: () => {},
    rtt: () => {},
    displayEdge: () => {},
    display: () => {},
    video: () => {},
    cursor: () => {},
    cursorPosition: () => {},
    act: () => {},
    pointerSent: () => {},
    audio: () => {},
  };
  const main = (message: ControlMessage) =>
    link.onframes?.([{ channel: 0, flags: 0, payload: encodeControl(message) }], false);
  const terminal = (message: TerminalMessage) =>
    link.onframes?.([{ channel: Channel.terminal, flags: 0, payload: encodeTerminal(message) }], false);
  const watchers = (numbers: number[]): ControlMessage => ({
    type: 'Watchers',
    count: numbers.length,
    numbers,
    names: numbers.map((n) => `p${n}`),
    roles: numbers.map((n) => (n === 1 ? 'controller' : 'viewer')),
    you: 2,
  });
  const connection = new SwpConnection('test', await generatePopKey(), events, { dialers, tickets });
  try {
    connection.join('s-1', 'v');
    await until(() => sent.length > 0, 'Hello');
    main({ type: 'Challenge', nonce: new Uint8Array(32) });
    await until(() => sent.length > 1, 'Proof');
    assert.deepEqual(sent.map((m) => m.type), ['Hello', 'Proof', 'Join'], 'the Join follows the Proof, before Welcome');
    main({ type: 'Welcome', version: 1, connection_id: 'c-1', server_version: 't', heartbeat_ms: 1000 });
    assert.equal(sent.filter((m) => m.type === 'Join').length, 1, 'Welcome sends it no second time');
    main({ type: 'Joined', session_id: 's-1', channel: Channel.terminal, viewer_id: 'v-2', role: 'viewer' });
    terminal({ type: 'Modes', mouse: 0, focus: false, alt_scroll: false, releases: false });
    main(watchers([1, 2]));
    assert.equal(sessions.at(-1)?.watchers?.withAttachment, true, 'the list that came with the join');
    // A diff, then someone else: that list is a change, and announces them.
    terminal({ type: 'Diff', seq: 1, epoch: 1, cols: 80, rows: 24, data: new Uint8Array(), full: true });
    main(watchers([1, 2, 3]));
    assert.equal(sessions.at(-1)?.watchers?.withAttachment, false);
  } finally {
    connection.dispose();
  }
});

test("a join that opens a tty job's watch session is asked the login's questions, and answers them before Joined", async () => {
  // A watch session logs in as the person who joins,
  // and its target's keyboard-interactive prompts come to that join, between `Join` and `Joined`.
  const sent: ControlMessage[] = [];
  const link: Transport = {
    name: 'webtransport',
    onframes: null,
    ondatagram: null,
    onfault: null,
    onerror: null,
    onclose: null,
    send: (bytes) => {
      for (const frame of decodeFrames(bytes)) if (frame.channel === 0) sent.push(decodeControl(frame.payload));
    },
    sendDatagram: () => false,
    close: () => {},
  };
  const dialers: Dialers = {
    webtransport: () => ({ ready: Promise.resolve(link), abort: () => {} }),
    wss: () => ({ ready: new Promise<Transport>(() => {}), abort: () => {} }),
    setTimeout: () => undefined,
    clearTimeout: () => {},
  };
  const tickets: TicketSource = () =>
    Promise.resolve({ ticket: 't', url: URL_, edge: 'e-1', webtransport: { certificate_hashes: ['cd'.repeat(32)] } });
  const sessions: SessionState[] = [];
  const prompts: PromptState[] = [];
  const events: ConnectionEvents = {
    state: () => {},
    session: (state) => void sessions.push(state),
    diff: () => {},
    modes: () => {},
    notice: () => {},
    files: () => {},
    clipboard: () => {},
    desktopClipboard: () => {},
    prompt: (prompt) => void prompts.push(prompt),
    rtt: () => {},
    displayEdge: () => {},
    display: () => {},
    video: () => {},
    cursor: () => {},
    cursorPosition: () => {},
    act: () => {},
    pointerSent: () => {},
    audio: () => {},
  };
  const main = (message: ControlMessage) =>
    link.onframes?.([{ channel: 0, flags: 0, payload: encodeControl(message) }], false);
  const connection = new SwpConnection('test', await generatePopKey(), events, { dialers, tickets });
  try {
    connection.join('sh-1/j-1', 'v');
    await until(() => sent.length > 0, 'Hello');
    main({ type: 'Challenge', nonce: new Uint8Array(32) });
    await until(() => sent.length > 2, 'Join');
    main({ type: 'Welcome', version: 1, connection_id: 'c-1', server_version: 't', heartbeat_ms: 1000 });
    main({ type: 'AuthPrompt', round: 1, prompts: ['Code: '], echo: [0], instruction: 'A code, please.' });
    assert.equal(sessions.at(-1)?.status, 'prompt');
    assert.deepEqual(prompts, [{ round: 1, prompts: [{ text: 'Code: ', echo: false }], instruction: 'A code, please.' }]);
    connection.answer(1, ['271828']);
    const answer = sent.at(-1);
    assert.equal(answer?.type, 'AuthAnswer');
    assert.equal(sessions.at(-1)?.status, 'connecting');
    main({ type: 'Joined', session_id: 'sh-1/j-1', channel: Channel.terminal, viewer_id: 'v-2', role: 'viewer', recording: 's-2' });
    assert.equal(sessions.at(-1)?.status, 'open');
    assert.equal(sessions.at(-1)?.role, 'viewer');
    // The watch session's recording, where the lines its terminal skips are read.
    assert.deepEqual([sessions.at(-1)?.sessionId, sessions.at(-1)?.recording], ['sh-1/j-1', 's-2']);
  } finally {
    connection.dispose();
  }
});

test('each VideoFrame sends its VideoReceived at once, with the arrival on the page clock', async () => {
  const h = await desktopHarness('wss');
  const video = (m: Parameters<typeof encodeVideo>[0]) =>
    h.links.at(-1)!.onframes?.([{ channel: 17, flags: 0, payload: encodeVideo(m) }], true);
  try {
    h.connection.openDesktop('dev-vnc', 'v');
    await h.handshake();
    h.main({ type: 'Opened', session_id: 's-1', channel: 16, viewer_id: 'v-1' });
    video({ type: 'VideoConfig', codec: 'avc1.42e01f', width: 64, height: 64, picture_width: 64, picture_height: 64 });
    assert.equal(h.feedback.length, 0, 'a VideoConfig is no access unit');
    const before = Math.floor(performance.now() * 1000);
    video({ type: 'VideoFrame', frame: 7, key: true, refine: false, data: new Uint8Array([0, 0, 0, 1, 0x65]) });
    video({ type: 'VideoFrame', frame: 8, key: false, refine: false, data: new Uint8Array([0, 0, 0, 1, 0x41]) });
    const after = Math.ceil(performance.now() * 1000);
    assert.deepEqual(
      h.feedback.map((m) => (m.type === 'VideoReceived' ? m.frame : m.type)),
      [7, 8],
    );
    assert.equal(h.feedbackSends.length, 2, 'one message each, as it arrives');
    for (const m of h.feedback) {
      assert.ok(m.type === 'VideoReceived' && m.at_us >= before && m.at_us <= after, JSON.stringify(m));
    }
    const [a, b] = h.feedback as { at_us: number }[];
    assert.ok(b!.at_us >= a!.at_us, 'the page clock never goes back');
  } finally {
    h.restore();
  }
});

/** A connection whose tickets the test hands over one by one, over links the test plays the server
 * on: each WSS dial and each WebTransport dial is recorded, with what it was sent and whether it
 * was given up. */
async function aheadHarness(dialAhead: string | DialAhead | null = null) {
  const waiting: ((ticket: Ticket) => void)[] = [];
  const asked: TicketRequest[] = [];
  const signals: AbortSignal[] = [];
  const tickets: TicketSource = (request, signal) => {
    asked.push(request);
    signals.push(signal);
    return new Promise((resolve) => void waiting.push(resolve));
  };
  type Dialed = { kind: 'wss' | 'webtransport'; link: Transport; sent: ControlMessage[]; aborted: boolean; open: () => void };
  const dialed: Dialed[] = [];
  const dial = (kind: 'wss' | 'webtransport'): { ready: Promise<Transport>; abort: () => void } => {
    let open = () => {};
    const ready = new Promise<Transport>((resolve) => {
      open = () => resolve(entry.link);
    });
    const entry: Dialed = {
      kind,
      sent: [],
      aborted: false,
      open,
      link: {
        name: kind,
        onframes: null,
        ondatagram: null,
        onfault: null,
        onerror: null,
        onclose: null,
        send: (bytes) => {
          for (const frame of decodeFrames(bytes)) if (frame.channel === 0) entry.sent.push(decodeControl(frame.payload));
        },
        sendDatagram: () => false,
        close: () => {
          entry.aborted = true;
        },
      },
    };
    entry.open = open;
    dialed.push(entry);
    return { ready, abort: () => void (entry.aborted = true) };
  };
  const dialers: Dialers = {
    webtransport: () => dial('webtransport'),
    wss: () => dial('wss'),
    setTimeout: () => undefined,
    clearTimeout: () => {},
  };
  const sessions: SessionState[] = [];
  const events: ConnectionEvents = {
    state: () => {},
    session: (state) => void sessions.push(state),
    diff: () => {},
    modes: () => {},
    notice: () => {},
    files: () => {},
    clipboard: () => {},
    desktopClipboard: () => {},
    prompt: () => {},
    rtt: () => {},
    displayEdge: () => {},
    display: () => {},
    video: () => {},
    cursor: () => {},
    cursorPosition: () => {},
    act: () => {},
    pointerSent: () => {},
    audio: () => {},
  };
  const connection = new SwpConnection('test', await generatePopKey(), events, { dialers, tickets, dialAhead });
  /** Opens a desktop, and waits until its ticket is asked. */
  const open = async () => {
    const before = asked.length;
    connection.openDesktop('dev-vnc', 'v');
    await until(() => asked.length > before, 'the ticket asked');
  };
  const answer = (ticket: Partial<Ticket> = {}) =>
    waiting.shift()!({ ticket: 'the-ticket', url: URL_, edge: 'e-1', webtransport: null, ...ticket });
  return { connection, dialed, open, answer, sessions, asked, signals };
}

test("a ticket asked ahead of its open is the open's: one launch, on the connection dialed with it", async () => {
  const h = await aheadHarness(URL_);
  try {
    h.connection.launchAhead('dev-vnc');
    await until(() => h.asked.length === 1, 'the ticket asked ahead');
    assert.deepEqual(h.asked[0], { kind: 'open', target: 'dev-vnc', jwk: h.asked[0]!.jwk });
    assert.deepEqual(h.dialed.map((d) => d.kind), ['wss'], 'dialed ahead with it');
    assert.equal(h.sessions.length, 0, 'no session yet');
    // A second one changes nothing.
    h.connection.launchAhead('dev-vnc');
    h.connection.launchAhead('other');
    await new Promise((resolve) => setTimeout(resolve, 5));
    assert.equal(h.asked.length, 1);

    // The open takes it: no second launch, no second dial, and its Open goes behind the Hello.
    h.connection.openDesktop('dev-vnc', 'v');
    assert.equal(h.sessions.at(-1)?.status, 'connecting');
    h.dialed[0]!.open();
    h.answer();
    await until(() => h.dialed[0]!.sent.length > 0, 'Hello on the connection dialed ahead');
    assert.equal(h.dialed[0]!.sent[0]?.type, 'Hello');
    assert.equal(h.asked.length, 1, 'one launch');
    assert.equal(h.dialed.length, 1, 'one dial');
    assert.equal(h.signals[0]!.aborted, false);
    h.connection.close();

    // Answered before the open comes: the open connects with it at once.
    h.connection.launchAhead('dev-vnc');
    await until(() => h.asked.length === 2, 'the ticket asked ahead');
    h.dialed[1]!.open();
    h.answer();
    await new Promise((resolve) => setTimeout(resolve, 5));
    assert.equal(h.dialed[1]!.sent.length, 0, 'nothing is sent before the open');
    h.connection.openDesktop('dev-vnc', 'v');
    await until(() => h.dialed[1]!.sent.length > 0, 'Hello once the open came');
    assert.equal(h.asked.length, 2);
    h.connection.close();

    // While a session is launched or open, nothing is asked ahead.
    await h.open();
    h.connection.launchAhead('dev-vnc');
    await new Promise((resolve) => setTimeout(resolve, 5));
    assert.equal(h.asked.length, 3);
    h.connection.close();
  } finally {
    h.connection.dispose();
  }
});

test('a ticket asked ahead is given up for another attachment, and at a close', async () => {
  const h = await aheadHarness(URL_);
  try {
    // Another target's open: the request is aborted, its connection closed, and that open launches.
    h.connection.launchAhead('dev-vnc');
    await until(() => h.asked.length === 1, 'the ticket asked ahead');
    h.connection.openDesktop('dev-rdp', 'v');
    await until(() => h.asked.length === 2, "the open's own launch");
    assert.equal(h.signals[0]!.aborted, true);
    assert.equal(h.dialed[0]!.aborted, true);
    assert.equal(h.asked[1]!.kind === 'open' && h.asked[1]!.target, 'dev-rdp');
    assert.equal(h.signals[1]!.aborted, false);
    h.connection.close();

    // A join: the same.
    h.connection.launchAhead('dev-vnc');
    await until(() => h.asked.length === 3, 'the ticket asked ahead');
    h.connection.join('s-1', 'v');
    await until(() => h.asked.length === 4, "the join's launch");
    assert.equal(h.signals[2]!.aborted, true);
    assert.equal(h.asked[3]!.kind, 'join');
    h.connection.close();

    // A close with no session: given up.
    h.connection.launchAhead('dev-vnc');
    await until(() => h.asked.length === 5, 'the ticket asked ahead');
    const dials = h.dialed.length;
    h.connection.close();
    assert.equal(h.signals[4]!.aborted, true);
    assert.equal(h.dialed[dials - 1]!.aborted, true);
    assert.deepEqual(h.dialed[dials - 1]!.sent, [], 'it sent nothing');
  } finally {
    h.connection.dispose();
  }
});

test('a ticket asked ahead that no open takes is given up after LAUNCH_AHEAD_MS', async (t) => {
  const h = await aheadHarness();
  try {
    // The key is read first (a promise), so the timers are mocked before the ask is made.
    t.mock.timers.enable({ apis: ['setTimeout'] });
    h.connection.launchAhead('dev-vnc');
    t.mock.timers.tick(LAUNCH_AHEAD_MS - 1);
    await Promise.resolve();
    t.mock.timers.tick(1);
    t.mock.timers.reset();
    await new Promise((resolve) => setTimeout(resolve, 5));
    // Given up before or after it was asked: either way the open that comes launches itself.
    const before = h.asked.length;
    assert.ok(before === 0 || h.signals[0]!.aborted, 'the request ahead was given up');
    h.connection.openDesktop('dev-vnc', 'v');
    await until(() => h.asked.length === before + 1, "the open's own launch");
    assert.equal(h.signals.at(-1)!.aborted, false);
  } finally {
    h.connection.dispose();
  }
});

test("a ticket asked ahead that fails is the open's failure", async () => {
  const sessions: SessionState[] = [];
  const noop = () => {};
  const events = { state: noop, session: (s: SessionState) => void sessions.push(s), diff: noop, modes: noop, notice: noop, clipboard: noop, desktopClipboard: noop, prompt: noop, rtt: noop, displayEdge: noop, display: noop, video: noop, cursor: noop, cursorPosition: noop, act: noop, pointerSent: noop, audio: noop } as unknown as ConnectionEvents;
  let asks = 0;
  const tickets: TicketSource = () => {
    asks += 1;
    return Promise.reject(new TicketError('unknown_target', 'no such target'));
  };
  const connection = new SwpConnection('test', await generatePopKey(), events, { tickets });
  try {
    connection.launchAhead('gone');
    await until(() => asks === 1, 'the ticket asked ahead');
    await new Promise((resolve) => setTimeout(resolve, 5));
    assert.equal(sessions.length, 0, 'nothing is said before the open');
    connection.openDesktop('gone', 'v');
    await until(() => sessions.some((s) => s.status === 'error'), 'the open fails');
    assert.equal(sessions.find((s) => s.status === 'error')?.error, 'unknown_target');
    assert.equal(asks, 1, 'not asked twice');
    // The failed request holds nothing back: the next one ahead is asked.
    connection.launchAhead('gone');
    await until(() => asks === 2, 'a ticket asked ahead again');
  } finally {
    connection.dispose();
  }
});

test('a connection dialed ahead carries the ticket that names its URL, and only that one', async () => {
  const h = await aheadHarness();
  try {
    // Nothing in flight: nothing dialed.
    h.connection.dialAhead(URL_);
    assert.equal(h.dialed.length, 0);

    // Dialed while the ticket is asked, and open before it comes: Hello goes on it, the one dial.
    await h.open();
    h.connection.dialAhead(URL_);
    h.connection.dialAhead(URL_);
    assert.deepEqual(h.dialed.map((d) => d.kind), ['wss'], 'one dial ahead');
    h.dialed[0]!.open();
    h.answer();
    await until(() => h.dialed[0]!.sent.length > 0, 'Hello on the connection dialed ahead');
    assert.equal(h.dialed[0]!.sent[0]?.type, 'Hello');
    assert.equal(h.dialed.length, 1, 'no second dial');
    assert.equal(h.dialed[0]!.aborted, false);
    h.connection.close();

    // Still connecting when the ticket comes: Hello goes once it opens.
    await h.open();
    h.connection.dialAhead(URL_);
    h.answer();
    await new Promise((resolve) => setTimeout(resolve, 20));
    assert.equal(h.dialed.length, 2);
    h.dialed[1]!.open();
    await until(() => h.dialed[1]!.sent.length > 0, 'Hello once it opened');
    h.connection.close();

    // A ticket that names another URL: the connection ahead is closed unused, and that URL dialed.
    await h.open();
    h.connection.dialAhead(URL_);
    h.dialed[2]!.open();
    h.answer({ url: 'wss://elsewhere.example/swp' });
    await until(() => h.dialed.length === 4, 'a dial of the ticket URL');
    assert.equal(h.dialed[2]!.aborted, true);
    assert.deepEqual(h.dialed[2]!.sent, [], 'it sent nothing');
    h.dialed[3]!.open();
    await until(() => h.dialed[3]!.sent.length > 0, 'Hello on the new dial');
    h.connection.close();

    // A ticket that offers WebTransport: the race runs as it does, and the connection ahead goes.
    await h.open();
    h.connection.dialAhead(URL_);
    h.answer({ webtransport: { certificate_hashes: ['ab'.repeat(32)] } });
    await until(() => h.dialed.length === 6, 'the race');
    assert.equal(h.dialed[4]!.aborted, true);
    assert.equal(h.dialed[5]!.kind, 'webtransport');
    h.connection.close();

    // Lost while it waits (the edge's deadline, the network): the ticket dials anew.
    await h.open();
    h.connection.dialAhead(URL_);
    h.dialed[6]!.open();
    await new Promise((resolve) => setTimeout(resolve, 0));
    h.dialed[6]!.link.onclose?.({ code: 4008, reason: '' });
    h.answer();
    await until(() => h.dialed.length === 8, 'a new dial');
    h.dialed[7]!.open();
    await until(() => h.dialed[7]!.sent.length > 0, 'Hello on the new dial');
    assert.deepEqual(h.dialed[6]!.sent, []);
    h.connection.close();

    // Given up with its launch: closed.
    await h.open();
    h.connection.dialAhead(URL_);
    h.connection.close();
    assert.equal(h.dialed[8]!.aborted, true);
    // A URL the connection may not dial: nothing.
    await h.open();
    h.connection.dialAhead('ws://salsa.example/swp');
    h.connection.dialAhead('not a url');
    assert.equal(h.dialed.length, 9);
  } finally {
    h.connection.dispose();
  }
});

test('a connection dialed ahead that waits too long for its ticket is closed unused', async (t) => {
  const h = await aheadHarness();
  try {
    await h.open();
    t.mock.timers.enable({ apis: ['setTimeout'] });
    h.connection.dialAhead(URL_);
    h.dialed[0]!.open();
    t.mock.timers.tick(DIAL_AHEAD_MS - 1);
    assert.equal(h.dialed[0]!.aborted, false);
    t.mock.timers.tick(1);
    assert.equal(h.dialed[0]!.aborted, true, 'closed before the edge closes it');
    t.mock.timers.reset();
    h.answer();
    await until(() => h.dialed.length === 2, 'the ticket dials anew');
  } finally {
    h.connection.dispose();
  }
});

test("a dialAhead with the certificate hashes the tickets will offer races WebTransport ahead, and only the ticket that offers them goes on it", async () => {
  const HASH_A = 'ab'.repeat(32);
  const HASH_B = 'cd'.repeat(32);
  const ahead: DialAhead = { url: URL_, webtransport: { certificate_hashes: [HASH_A] } };
  const h = await aheadHarness(ahead);
  try {
    // The race starts as the launch does: WebTransport first, as with a ticket.
    await h.open();
    assert.deepEqual(h.dialed.map((d) => d.kind), ['webtransport'], 'WebTransport dialed while the ticket is asked');
    h.dialed[0]!.open();
    await new Promise((resolve) => setTimeout(resolve, 5));
    assert.equal(h.dialed[0]!.sent.length, 0, 'nothing is sent before the ticket');
    // The ticket offers the same hashes: Hello goes on the connection made ahead, the one dial.
    h.answer({ webtransport: { certificate_hashes: [HASH_A] } });
    await until(() => h.dialed[0]!.sent.length > 0, 'Hello on the WebTransport made ahead');
    assert.equal(h.dialed[0]!.sent[0]?.type, 'Hello');
    assert.equal(h.dialed.length, 1);
    assert.equal(h.connection.state.transport, 'webtransport');
    h.connection.close();

    // The edge's certificate changed: the ticket offers other hashes. The connection made ahead
    // is closed, having sent nothing, and the ticket's own race is run.
    await h.open();
    assert.equal(h.dialed.length, 2);
    h.dialed[1]!.open();
    await new Promise((resolve) => setTimeout(resolve, 5));
    h.answer({ webtransport: { certificate_hashes: [HASH_B] } });
    await until(() => h.dialed.length === 3, 'the ticket dials anew');
    assert.equal(h.dialed[1]!.aborted, true, 'the one made ahead is closed');
    assert.equal(h.dialed[1]!.sent.length, 0, 'unused');
    assert.equal(h.dialed[2]!.kind, 'webtransport');
    h.connection.close();

    // A ticket that offers no WebTransport: WSS alone, not the race made ahead.
    await h.open();
    assert.equal(h.dialed.length, 4);
    h.answer({ webtransport: null });
    await until(() => h.dialed.length === 5, 'the ticket dials WSS');
    assert.equal(h.dialed[3]!.aborted, true);
    assert.equal(h.dialed[4]!.kind, 'wss');
    h.connection.close();

    // Hashes that aren't hashes, or a URL that may not be dialed: nothing ahead.
    await h.open();
    const before = h.dialed.length;
    h.connection.close();
    await h.open();
    assert.equal(h.dialed.length, before + 1);
  } finally {
    h.connection.dispose();
  }
  for (const bad of [{ url: URL_, webtransport: { certificate_hashes: ['xyz'] } }, { url: 'ws://salsa.example/swp' }, { url: 7 }] as unknown as DialAhead[]) {
    const none = await aheadHarness(bad);
    try {
      await none.open();
      assert.equal(none.dialed.length, 0, JSON.stringify(bad));
    } finally {
      none.connection.dispose();
    }
  }
});

test("an edge's Challenge that came ahead of Hello gets its Proof and the Open right behind Hello", async () => {
  const h = await aheadHarness(URL_);
  try {
    await h.open();
    // The transport keeps what came before the connection took it, and hands it over as
    // `onframes` is set (transport.ts): the Challenge is there before Hello goes.
    const link = h.dialed[0]!.link;
    let handler: Transport['onframes'] = null;
    Object.defineProperty(link, 'onframes', {
      get: () => handler,
      set: (next: Transport['onframes']) => {
        const first = handler === null;
        handler = next;
        if (first) next?.([{ channel: 0, flags: 0, payload: encodeControl({ type: 'Challenge', nonce: new Uint8Array(32).fill(7) }) }], false);
      },
    });
    // Each write on the transport, by the control messages it carried.
    const writes: string[][] = [];
    const send = link.send.bind(link);
    link.send = (bytes) => {
      writes.push(decodeFrames(bytes).filter((f) => f.channel === 0).map((f) => decodeControl(f.payload).type));
      send(bytes);
    };
    h.dialed[0]!.open();
    h.answer();
    await until(() => h.dialed[0]!.sent.some((m) => m.type === 'Open'), 'the Open');
    assert.deepEqual(h.dialed[0]!.sent.map((m) => m.type), ['Hello', 'Proof', 'Open'], "the handshake's order, with no word from the edge awaited");
    // One write: on a link that loses packets, each of three was one more to lose.
    assert.deepEqual(writes, [['Hello', 'Proof', 'Open']]);
  } finally {
    h.connection.dispose();
  }
});

test("the host's dialAhead is dialed at each launch, a resume's too", async () => {
  const h = await aheadHarness(URL_);
  try {
    await h.open();
    assert.deepEqual(h.dialed.map((d) => d.kind), ['wss'], 'dialed as the launch began');
    h.dialed[0]!.open();
    h.answer();
    await until(() => h.dialed[0]!.sent.length > 0, 'Hello on it');
    h.dialed[0]!.link.onframes?.([{ channel: 0, flags: 0, payload: encodeControl({ type: 'Challenge', nonce: new Uint8Array(32) }) }], false);
    await until(() => h.dialed[0]!.sent.some((m) => m.type === 'Open'), 'the Open');
    // A Challenge that follows Hello (an edge that sends none ahead): Hello went at once, alone.
    assert.deepEqual(h.dialed[0]!.sent.map((m) => m.type), ['Hello', 'Proof', 'Open']);
    h.dialed[0]!.link.onframes?.([{ channel: 0, flags: 0, payload: encodeControl({ type: 'Welcome', version: 1, connection_id: 'c-1', server_version: 't', heartbeat_ms: 1000 }) }], false);
    h.dialed[0]!.link.onframes?.([{ channel: 0, flags: 0, payload: encodeControl({ type: 'Opened', session_id: 's-1', channel: 16, viewer_id: 'v-1' }) }], false);
    // Dropped: the resume's launch dials ahead too, and its ticket goes on that connection.
    h.dialed[0]!.link.onclose?.({ code: 1006, reason: '' });
    await until(() => h.dialed.length === 2, 'a dial for the resume');
    h.dialed[1]!.open();
    await until(() => h.sessions.length > 0 && h.dialed.length === 2, 'still one');
    h.answer();
    await until(() => h.dialed[1]!.sent[0]?.type === 'Hello', 'Hello on the resume\'s connection');
    assert.equal(h.dialed.length, 2);
  } finally {
    h.connection.dispose();
  }
});

test("a ticket to the session's node's own URL connects there, and to the instance's when that one fails, and says which", async () => {
  // The ticket names the node's URL with its certificate, and the instance's beside it.
  const NODE = 'wss://n3.salsa.example/swp';
  const INSTANCE = 'wss://salsa.example/swp';
  for (const nodeAnswers of [true, false]) {
    const sent: { url: string; type: string }[] = [];
    const linkAt = (url: string, name: 'wss' | 'webtransport'): Transport => ({
      name,
      onframes: null,
      ondatagram: null,
      onfault: null,
      onerror: null,
      onclose: null,
      send: (bytes) => {
        for (const frame of decodeFrames(bytes)) {
          if (frame.channel === 0) sent.push({ url, type: decodeControl(frame.payload).type });
        }
      },
      sendDatagram: () => false,
      close: () => {},
    });
    const dialed: string[] = [];
    const never = new Promise<Transport>(() => {});
    const dialersAt = (url: string): Dialers => ({
      webtransport: () => {
        dialed.push(`webtransport ${url}`);
        const ready = url === NODE && nodeAnswers ? Promise.resolve(linkAt(url, 'webtransport')) : Promise.reject(new Error('no such name'));
        ready.catch(() => {});
        return { ready, abort: () => {} };
      },
      wss: () => {
        dialed.push(`wss ${url}`);
        if (url === INSTANCE) return { ready: Promise.resolve(linkAt(url, 'wss')), abort: () => {} };
        const ready = nodeAnswers ? never : Promise.reject(new Error('no such name'));
        ready.catch(() => {});
        return { ready, abort: () => {} };
      },
      setTimeout: () => undefined,
      clearTimeout: () => {},
    });
    const tickets: TicketSource = () =>
      Promise.resolve({ ticket: 't', url: NODE, fallback_url: INSTANCE, edge: 'e-1', webtransport: { certificate_hashes: ['cd'.repeat(32)] } });
    const states: NetState[] = [];
    const events: ConnectionEvents = {
      state: (state) => void states.push(state),
      session: () => {},
      diff: () => {},
      modes: () => {},
      notice: () => {},
    files: () => {},
      clipboard: () => {},
      desktopClipboard: () => {},
      prompt: () => {},
      rtt: () => {},
      displayEdge: () => {},
      display: () => {},
      video: () => {},
      cursor: () => {},
      cursorPosition: () => {},
      act: () => {},
      pointerSent: () => {},
      audio: () => {},
    };
    const connection = new SwpConnection('test', await generatePopKey(), events, { dialers: dialersAt, tickets });
    try {
      connection.join('s-1', 'v');
      await until(() => sent.length > 0, 'Hello');
      if (nodeAnswers) {
        assert.deepEqual(sent, [{ url: NODE, type: 'Hello' }]);
        assert.deepEqual(dialed, [`webtransport ${NODE}`]);
        assert.deepEqual([states.at(-1)?.transport, states.at(-1)?.path], ['webtransport', 'direct']);
      } else {
        assert.deepEqual(sent, [{ url: INSTANCE, type: 'Hello' }]);
        assert.deepEqual(dialed, [`webtransport ${NODE}`, `wss ${NODE}`, `wss ${INSTANCE}`]);
        assert.deepEqual([states.at(-1)?.transport, states.at(-1)?.path], ['wss', 'fallback']);
      }
    } finally {
      connection.dispose();
    }
  }
});

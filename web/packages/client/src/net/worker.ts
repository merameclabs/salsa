// The net worker: a module worker that owns the WebSocket, the ticket's use and the SWP codec. It
// asks the page's thread for each ticket, since only the page can call the
// host's ticket source. It posts the
// connection and session state, each viewer diff, the session's modes, notices and clipboard
// text, the target's keyboard-interactive prompts, and the smoothed round trip (for typeahead) to
// the main thread, and takes the session's keys, pastes, mouse and focus events, appearance,
// resizes, acks and prompt answers from it. Its messages go
// through the page's ring when it shared one (delivery.ts).

import type { FromNet, ToNet } from '../display/protocol.ts';
import { AudioPipe } from '../audio/pipe.ts';
import { SwpConnection } from './connection.ts';
import { Outbox } from './delivery.ts';
import type { FromWorker, ToWorker } from './protocol.ts';
import { type Ticket, TicketError, type TicketRequest } from './tickets.ts';
import type { VisibilityState } from '../swp/index.ts';

let connection: SwpConnection | undefined;
let outbox: Outbox | undefined;
/** The display worker: a desktop's display payloads go there, transferred. */
let display: MessagePort | undefined;
/** The desktop attachments begun, counted as the display worker counts them. */
let attachments = 0;
/** The page's visibility, kept for a connection made after it changed. */
let visibility: VisibilityState = 'visible';
let follow = false;
/** The sound: decoded here, played by the page's worklet. */
const audio = new AudioPipe({
  delay: (ms) => connection?.audioDelay(ms),
  stats: (stats, first) => post({ type: 'audio', stats, first }),
});

function toDisplay(message: FromNet, transfer: Transferable[] = []): void {
  // In order: the display messages that came before it go first.
  flushDisplay();
  if (message.type === 'begin') attachments += 1;
  display?.postMessage(message, transfer);
}

/** The display messages the connection has given since the last post. One read of the link
 * gives many (a full-screen update is hundreds of codec payloads), and the display worker gets
 * them as one message, in one task: a task each cost it more than some of them took to draw. */
let displayed: Uint8Array[] = [];

/** A display-channel message's payload, in its own buffer: posted once the read that gave it
 * has given the rest of its messages. */
function displayMessage(payload: Uint8Array): void {
  if (displayed.length === 0) queueMicrotask(flushDisplay);
  displayed.push(payload);
}

function flushDisplay(): void {
  if (displayed.length === 0) return;
  const payloads = displayed;
  displayed = [];
  const message: FromNet = { type: 'messages', payloads };
  display?.postMessage(message, payloads.map((p) => p.buffer));
}

function post(message: FromWorker, transfer: Transferable[] = []): void {
  outbox?.send(message, transfer);
}

/** The ticket requests the page hasn't answered yet, by id. */
const tickets = new Map<number, { resolve: (ticket: unknown) => void; reject: (e: Error) => void }>();
let ticketIds = 0;

/** The connection's ticket source: the page's, through the page's thread. An answer to a request
 * since aborted finds nothing here and is dropped. */
function askPage(request: TicketRequest, signal: AbortSignal): Promise<Ticket> {
  const id = ++ticketIds;
  return new Promise((resolve, reject) => {
    tickets.set(id, { resolve: resolve as (ticket: unknown) => void, reject });
    post({ type: 'ticketRequest', id, request });
    signal.addEventListener('abort', () => {
      if (!tickets.delete(id)) return;
      post({ type: 'ticketAbort', id });
      reject(new DOMException('the ticket request was replaced', 'AbortError'));
    });
  });
}

self.addEventListener('message', (e: MessageEvent<ToWorker>) => {
  const message = e.data;
  if (message.type === 'init') {
    if (connection !== undefined) return;
    outbox = new Outbox(message.ring, (posted, transfer) => self.postMessage(posted, { transfer }));
    connection = new SwpConnection(navigator.userAgent, message.keys, {
      state: (state) => post({ type: 'state', state }),
      session: (state) => post({ type: 'session', state }),
      // The decoder gives each diff's data its own buffer, so it can be transferred.
      diff: ({ type: _, ...diff }, held) => post(held.length === 0 ? { type: 'diff', diff } : { type: 'diff', diff, acks: held }, [diff.data.buffer]),
      echoAcks: (acks) => post({ type: 'echoAcks', acks }),
      modes: (modes) => post({ type: 'modes', modes }),
      notice: (notice) => post({ type: 'notice', notice }),
      files: (message) => post({ type: 'files', message }),
      clipboard: (text) => post({ type: 'clipboard', text }),
      // A copy's image is its own buffer (the decoder copies it), so it is transferred.
      desktopClipboard: (clip) => post({ type: 'desktopClipboard', clip }, clip.png === undefined ? [] : [clip.png.buffer as ArrayBuffer]),
      prompt: (prompt) => post({ type: 'prompt', prompt }),
      rtt: (srtt_ms) => {
        audio.srtt(srtt_ms);
        post({ type: 'rtt', srtt_ms });
      },
      displayEdge: (edge, continues, stills, passthrough) => {
        if (edge === 'begin') audio.begin(connection?.state.transport ?? null);
        else audio.end();
        toDisplay(
          edge === 'begin'
            ? { type: 'begin', continues: continues === true, stills: stills === true, passthrough: passthrough === true }
            : { type: 'end' },
        );
      },
      display: displayMessage,
      video: (payload) => toDisplay({ type: 'video', payload, at: performance.timeOrigin + performance.now() }, [payload.buffer]),
      cursor: (cursor) => post({ type: 'cursor', cursor }),
      cursorPosition: (x, y) => post({ type: 'cursorPosition', x, y }),
      act: (act) => post({ type: 'act', act }),
      pointerSent: (sent) => post({ type: 'pointerSent', sent }),
      audio: (frame, datagram, bytes) => audio.frame(frame, datagram, bytes),
    }, { mode: message.transport, tickets: askPage, dialAhead: message.dialAhead ?? null });
    connection.visibility(visibility);
    connection.followAlong(follow);
    return;
  }
  if (message.type === 'ticket') {
    const waiting = tickets.get(message.id);
    if (waiting === undefined) return;
    tickets.delete(message.id);
    if (message.error === null) waiting.resolve(message.ticket);
    else if (message.error.code === null) waiting.reject(new Error(message.error.message));
    else waiting.reject(new TicketError(message.error.code, message.error.message));
    return;
  }
  if (message.type === 'displayPort') {
    display = message.port;
    // The display worker's presents: `Presented` for this attachment's frames only.
    display.addEventListener('message', (e: MessageEvent<ToNet>) => {
      if (e.data.attachment !== attachments) return;
      if (e.data.type === 'presented') connection?.presented(e.data.frame);
      else connection?.videoLate(e.data.frame, e.data.ms);
    });
    display.start();
    return;
  }
  if (message.type === 'visibility') visibility = message.state;
  if (message.type === 'followAlong') follow = message.on;
  if (message.type === 'audioPort') {
    audio.port(message.port);
    return;
  }
  if (message.type === 'audioLatency') {
    audio.latency(message.ms);
    return;
  }
  if (connection === undefined) return;
  switch (message.type) {
    case 'launchAhead':
      connection.launchAhead(message.target);
      break;
    case 'open':
      connection.open(message.target, message.cols, message.rows);
      break;
    case 'openDesktop':
      // Its first frame is the target's whole screen, in its own codecs.
      if (message.egress === 'passthrough') toDisplay({ type: 'warm' });
      connection.openDesktop(
        message.target,
        message.egress,
        message.size,
        message.keyboard,
        message.audio,
        message.scale,
      );
      break;
    case 'audioAsk': {
      // A worker without WebCodecs' AudioDecoder can't decode: the page asks for no sound.
      const asked = message.asked && typeof AudioDecoder === 'function';
      connection.askAudio(asked, message.aac === true);
      post({ type: 'audioAsked', asked });
      break;
    }
    case 'dropAudioDatagrams':
      connection.dropAudioDatagrams(message.n);
      break;
    case 'pointer':
      connection.pointer(message.pointer);
      break;
    case 'keysym':
      connection.keysym(message.keysym, message.down, message.code);
      break;
    case 'scancode':
      connection.scancode(message.code, message.down);
      break;
    case 'sync':
      connection.sync(message.locks);
      break;
    case 'desktopResize':
      connection.desktopResize(message.width, message.height, message.scale);
      break;
    case 'clipboardText':
      connection.clipboardText(message.text);
      break;
    case 'clipboardRich':
      connection.clipboardRich(message.clip);
      break;
    case 'badDisplay':
      connection.badDisplay(message.reason);
      break;
    case 'join':
      connection.join(message.sessionId, message.egress);
      break;
    case 'videoAsk':
      connection.askVideo(message.codecs);
      break;
    case 'key':
      connection.key(message.key);
      break;
    case 'mouse':
      connection.mouse(message.mouse);
      break;
    case 'focus':
      connection.focus(message.focused);
      break;
    case 'appearance':
      connection.appearance(message.appearance);
      break;
    case 'paste':
      connection.paste(message.text, message.seq);
      break;
    case 'resize':
      connection.resize(message.cols, message.rows);
      break;
    case 'ack':
      connection.ack(message.seq);
      break;
    case 'close':
      connection.close();
      break;
    case 'answer':
      connection.answer(message.round, message.answers);
      break;
    case 'drop':
      if (message.fresh === true) connection.forgetDisplay();
      connection.drop();
      break;
    case 'visibility':
      connection.visibility(message.state);
      break;
    case 'lost':
      connection.lost();
      break;
    case 'followAlong':
      connection.followAlong(message.on);
      break;
    case 'resync':
      connection.resync();
      break;
  }
});

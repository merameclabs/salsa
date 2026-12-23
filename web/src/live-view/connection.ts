// The live view's connection: one WebSocket to the ticket's
// `/swp/live` URL. `Hello{client_mode: lite}` with the view ticket, a `Proof` by the view's own key
// over the PoP input (transport `wss`), then `Join{session_id: handle, egress}`: `v` where the
// browser has `VideoDecoder`, else `stills`. It answers every `Ping`. No worker and no WebAssembly:
// it runs on the iframe's main thread.

import { popInput, signPop } from '@salsa/client/internal/net/pop.ts';
import { ByteWriter } from '@salsa/client/internal/swp/bytes.ts';
import { decodeControl, encodeControl } from '@salsa/client/internal/swp/control.ts';
import type { ControlMessage, Egress, Joined, Lease, Marks } from '@salsa/client/internal/swp/control.ts';
import type { VideoCodec } from '@salsa/client/internal/swp/video.ts';
import { decodeCursor } from '@salsa/client/internal/swp/cursor.ts';
import type { CursorMessage } from '@salsa/client/internal/swp/cursor.ts';
import { DecodeError } from '@salsa/client/internal/swp/errors.ts';
import { Reassembler, decodeFrames, encodeMessageFrames } from '@salsa/client/internal/swp/frame.ts';
import { decodeVideo } from '@salsa/client/internal/swp/video.ts';
import type { VideoMessage } from '@salsa/client/internal/swp/video.ts';

/** SWP's versions this client speaks. */
const VERSIONS = [1];
const CONTROL = 0;
const CURSOR = 4;
const VIDEO = 17;

/** `live_view_ticket`'s answer: for a desktop, a ticket and where to use
 * it; for an ssh session, neither. `watch_url` is null for a session Salsa's page doesn't show. */
export interface LiveTicket {
  kind: string;
  ticket: string | null;
  url: string | null;
  edge: string | null;
  watch_url: string | null;
}

/** The hosts a `ws:` URL may name, as `URL.hostname` writes them. */
const LOOPBACK = new Set(['localhost', '127.0.0.1', '[::1]']);

/** `value` if it is a URL of `scheme` (`wss:`, `ws:` or `https:`), else null. With `loopback`,
 * only to `localhost`, `127.0.0.1` or `[::1]`: Salsa on plain `http://localhost` (the quick
 * start) gives `ws:` URLs there. */
function urlOf(value: unknown, scheme: string, loopback = false): string | null {
  if (typeof value !== 'string') return null;
  try {
    const url = new URL(value);
    return url.protocol === scheme && (!loopback || LOOPBACK.has(url.hostname)) ? value : null;
  } catch {
    return null;
  }
}

/** Salsa's page for a session, from a tool's result: an `https:` URL, or an `http:` one to a
 * loopback host, or null. The view opens nothing else, whatever a host put in the result. */
export function watchUrlOf(value: unknown): string | null {
  return urlOf(value, 'https:') ?? urlOf(value, 'http:', true);
}

/** Reads `live_view_ticket`'s `structuredContent`. The view connects only to a `wss:` URL, or a
 * `ws:` one to a loopback host: with a ticket and any other `url`, the answer is refused (null). */
export function readTicket(sc: Record<string, unknown>): LiveTicket | null {
  if (typeof sc.kind !== 'string') return null;
  const text = (v: unknown): string | null => (typeof v === 'string' ? v : null);
  const url = urlOf(sc.url, 'wss:') ?? urlOf(sc.url, 'ws:', true);
  if (sc.url !== null && sc.url !== undefined && url === null) return null;
  return {
    kind: sc.kind,
    ticket: text(sc.ticket),
    url,
    edge: text(sc.edge),
    watch_url: watchUrlOf(sc.watch_url),
  };
}

/** `v` where the browser can decode it on this thread, else `stills`. */
export function liveEgress(scope: { VideoDecoder?: unknown }): Egress {
  return typeof scope.VideoDecoder === 'function' ? 'v' : 'stills';
}

/** The codecs of the gateway's video that the browser's `VideoDecoder` takes, in the server's
 * order: the `Join`'s `video`. A view that decodes none the server makes is served stills. */
export async function liveCodecs(scope: {
  VideoDecoder?: { isConfigSupported?(config: object): Promise<{ supported?: boolean }> };
}): Promise<VideoCodec[]> {
  const probes: [VideoCodec, string][] = [
    ['av1', 'av01.0.08M.08'],
    ['vp9', 'vp09.00.40.08'],
    ['h264', 'avc1.42c028'],
  ];
  const codecs: VideoCodec[] = [];
  for (const [name, codec] of probes) {
    try {
      const config = { codec, codedWidth: 1920, codedHeight: 1080, optimizeForLatency: true };
      if ((await scope.VideoDecoder?.isConfigSupported?.(config))?.supported === true) codecs.push(name);
    } catch {
      // Not this one.
    }
  }
  return codecs;
}

/** What the connection needs of a WebSocket. */
export interface LiveSocket {
  binaryType: string;
  send(data: Uint8Array<ArrayBuffer>): void;
  close(code?: number, reason?: string): void;
  onopen: ((event: unknown) => void) | null;
  onmessage: ((event: { data: unknown }) => void) | null;
  onclose: ((event: { code?: number; reason?: string }) => void) | null;
  onerror: ((event: unknown) => void) | null;
}

export interface LiveEvents {
  joined(m: Joined): void;
  lease(m: Lease): void;
  /** The agent's marks over the desktop. */
  marks(m: Marks): void;
  video(m: VideoMessage): void;
  cursor(m: CursorMessage): void;
  /** `Error{code}` from the server. */
  error(code: string, message?: string): void;
  /** The session ended (`Closed`), or the socket did: `closed` true for the former. */
  ended(closed: boolean, why: string): void;
}

export interface LiveOptions {
  ticket: string;
  url: string;
  edge: string;
  handle: string;
  egress: Egress;
  /** The codecs the view decodes ([`liveCodecs`]), once known: the `Join`'s `video`. */
  video?: Promise<VideoCodec[]>;
  /** The view's private key, non-extractable: it signs the proof. */
  key: CryptoKey;
  userAgent?: string;
  socket(url: string): LiveSocket;
}

export class LiveConnection {
  readonly #opts: LiveOptions;
  readonly #events: LiveEvents;
  readonly #socket: LiveSocket;
  readonly #frames = new Reassembler();
  #ended = false;
  /** Messages are handled one at a time, in order: a proof's signing is async. */
  #queue: Promise<void> = Promise.resolve();

  constructor(opts: LiveOptions, events: LiveEvents) {
    this.#opts = opts;
    this.#events = events;
    const socket = opts.socket(opts.url);
    socket.binaryType = 'arraybuffer';
    socket.onopen = () => {
      this.#send({
        type: 'Hello',
        versions: VERSIONS,
        client_mode: 'lite',
        ...(opts.userAgent !== undefined ? { user_agent: opts.userAgent.slice(0, 256) } : {}),
        ticket: opts.ticket,
      });
    };
    socket.onmessage = (event) => {
      const data = event.data;
      if (!(data instanceof ArrayBuffer)) return;
      const bytes = new Uint8Array(data);
      this.#queue = this.#queue.then(() => this.#receive(bytes)).catch((e: unknown) => this.#fail(e));
    };
    socket.onclose = (event) => this.#end(false, event.reason || `closed ${event.code ?? ''}`.trim());
    socket.onerror = () => this.#end(false, 'the connection failed');
    this.#socket = socket;
  }

  /** Ends the view: `Close`, then the socket. */
  close(): void {
    if (this.#ended) return;
    this.#ended = true;
    try {
      this.#send({ type: 'Close' });
      this.#socket.close(1000, 'closed');
    } catch {
      // Already gone.
    }
  }

  #send(m: ControlMessage): void {
    this.#socket.send(encodeMessageFrames(CONTROL, encodeControl(m), new ByteWriter()));
  }

  async #receive(bytes: Uint8Array): Promise<void> {
    for (const frame of decodeFrames(bytes)) {
      // Closed, by the view or the session: what was still queued is nobody's.
      if (this.#ended) return;
      const payload = this.#frames.push(frame);
      if (payload === null) continue;
      if (frame.channel === CONTROL) await this.#control(payload);
      else if (frame.channel === CURSOR) this.#events.cursor(decodeCursor(payload));
      else if (frame.channel === VIDEO) this.#events.video(decodeVideo(payload));
      // Nothing else is a live view's: no display, terminal or sound.
    }
  }

  async #control(payload: Uint8Array): Promise<void> {
    let m: ControlMessage;
    try {
      m = decodeControl(payload);
    } catch (e) {
      if (e instanceof DecodeError && e.code === 'unknown_message_type') return;
      throw e;
    }
    switch (m.type) {
      case 'Challenge': {
        const input = await popInput(m.nonce, this.#opts.ticket, this.#opts.edge, 'wss');
        this.#send({ type: 'Proof', signature: await signPop(this.#opts.key, input) });
        break;
      }
      case 'Welcome': {
        const video = await this.#opts.video;
        this.#send({
          type: 'Join',
          session_id: this.#opts.handle,
          egress: this.#opts.egress,
          ...(video === undefined ? {} : { video }),
        });
        break;
      }
      case 'Ping':
        this.#send({ type: 'Pong', nonce: m.nonce });
        break;
      case 'Joined':
        this.#events.joined(m);
        break;
      case 'Lease':
        this.#events.lease(m);
        break;
      case 'Marks':
        this.#events.marks(m);
        break;
      case 'Error':
        this.#events.error(m.code, m.message);
        break;
      case 'Closed':
        this.#end(true, m.reason);
        break;
      default:
        break;
    }
  }

  #fail(e: unknown): void {
    this.#end(false, e instanceof Error ? e.message : String(e));
    try {
      this.#socket.close(4000, 'bad message');
    } catch {
      // Already gone.
    }
  }

  #end(closed: boolean, why: string): void {
    if (this.#ended) return;
    this.#ended = true;
    this.#events.ended(closed, why);
    if (closed) {
      try {
        this.#socket.close(1000, 'closed');
      } catch {
        // Already gone.
      }
    }
  }
}

// What carries an SWP connection: a WebSocket, or a WebTransport session
// (salsa-proto's README §3a), and the race that picks one.
//
// - **The race** (`auto`), for every connection: WebTransport starts first, and WSS 250 ms later
//   if WebTransport isn't ready by then, or at once if it failed. The first to be ready carries
//   the connection. The loser is closed without having sent a frame: `Hello`, with the ticket,
//   goes on the winner alone, so the single-use ticket is never spent twice. Nothing is
//   remembered from one connection to the next.
// - **`?transport=wss`** never opens a WebTransport, and **`?transport=webtransport`** never
//   falls back.
// - **In WebKit** (Safari, and every browser on iOS and iPadOS), `auto` is WSS alone:
//   Safari 27.2 on macOS 15.8 has a `WebTransport` that sends no
//   packet, and half the times Salsa dialed it, its networking process crashed, which cuts every
//   tab's connections. `?transport=webtransport` still tries it. A page can't tell the macOS
//   version (Safari's user agent says 10_15_7 on every one), so this holds for WebKit everywhere.
// - **WebTransport can be tried** when the ticket response offered a certificate hash and the
//   worker has a `WebTransport` constructor. The session is pinned to the hashes
//   (`serverCertificateHashes`): no other certificate check reaches it.
// - **Over WebTransport,** channels 0–15 ride the main stream (the first bidirectional stream the
//   page opens), both ways. Each channel from 16 up comes on a unidirectional stream of the
//   server's. Order holds within a stream and not between two, so frames from those streams are
//   marked `bulk`: the connection keeps them until the attachment and drops them after `Closed`.
//   Channel 17 has more streams than its own: a watcher's droppable access units come each on a
//   frame stream (README §3a), which the server resets when it falls behind. So each channel-17
//   stream's frames are handed over a whole message at a time, and a reset one's part is dropped.
// - **The edge's `Challenge` ahead of `Hello`** (README §7): the page's dialers ask for it
//   (`?challenge=early` on the connection's URL), and an edge that knows the parameter sends the
//   connection's nonce as soon as the connection stands: over WSS as its first message, over
//   WebTransport on a unidirectional stream of its own (one frame of channel 0). So the `Proof` goes
//   right behind `Hello`, not a round trip later. Frames that come before the connection has taken
//   the transport (one dialed ahead of its ticket) are kept for it, in order.
// - **Datagrams** (README §3a): each is one whole frame of at most 1,000
//   bytes. The page sends pointer motion on them and the server its sound (channel 7). The writer
//   is made once a session: `datagrams.createWritable()` where that exists (Safari, which has
//   nothing else), else `datagrams.writable` (Chromium). A WebSocket has none.

import {
  Channel,
  DatagramError,
  DecodeError,
  FIRST_DYNAMIC_CHANNEL,
  FLAG_MORE,
  type Frame,
  MAX_DATAGRAM,
  VIDEO_CHANNEL,
  decodeDatagram,
  decodeFrame,
  decodeFrames,
  fromHex,
} from '../swp/index.ts';

export type TransportName = 'wss' | 'webtransport';
/** `?transport=`: `auto` races; the others force one. */
export type TransportMode = 'auto' | TransportName;

/** How long WebTransport has before WSS starts too (transport.md §3). */
export const WSS_RACE_DELAY_MS = 250;
/** How long a connection to a session's node's own URL has before the
 * instance's (a ticket's `fallback_url`) is dialed too, over WSS. One that fails, as a name that
 * doesn't resolve does, falls back at once. */
export const FALLBACK_DELAY_MS = 3000;
/** The close code of a connection that ended with no close: a WebSocket's own. */
export const CLOSE_LOST = 1006;
/** The most of a channel-17 message a stream's reader holds until its last frame: the
 * connection's own limit for the channel. */
const VIDEO_STREAM_HOLD = 4 * 1024 * 1024;

/** `?transport=`'s value: anything but the two names means `auto`. */
export function transportMode(value: string | null): TransportMode {
  return value === 'wss' || value === 'webtransport' ? value : 'auto';
}

/** How a connection ended: the close code and reason, a WebSocket's or a session's. */
export interface Closing {
  code: number;
  reason: string;
}

/** A connected transport. Frames that arrive before the connection sets `onframes` are kept, and
 * handed over, in order, as it is set. */
export interface Transport {
  readonly name: TransportName;
  /** The server's next frames. `bulk`: they came on a unidirectional stream, so their order
   * against the main stream's isn't known. */
  onframes: ((frames: Frame[], bulk: boolean) => void) | null;
  /** The server broke the framing or the mapping: a protocol error (4000). */
  onfault: ((detail: string) => void) | null;
  /** The transport reported an error; a close follows. */
  onerror: (() => void) | null;
  /** The connection ended, after every frame that came before. Called once. */
  onclose: ((closing: Closing) => void) | null;
  /** A datagram's frame: channel 7's, the one channel the server sends on them. */
  ondatagram: ((frame: Frame) => void) | null;
  /** Sends whole frames of a channel below 16, in the order of the calls. */
  send(bytes: Uint8Array<ArrayBuffer>): void;
  /** Sends one datagram: false over WSS, or for bytes over the session's limit, which
   * the caller then sends on the main stream. */
  sendDatagram(bytes: Uint8Array<ArrayBuffer>): boolean;
  /** Closes: a WebSocket's close frame, or the session's close. `onclose` follows. */
  close(code?: number, reason?: string): void;
}

/** A transport that is connecting. */
export interface Dialing {
  /** Resolves once it can carry frames; rejects if it can't connect. */
  ready: Promise<Transport>;
  /** Gives up: closes it, whether it is ready or not. Its promises are caught, so the page logs
   * nothing for it. (Chromium still reports the timeout of a QUIC handshake that got no answer,
   * four seconds on, though the session was closed: the page can't stop that.) */
  abort(): void;
}

/** How each transport is dialed, and the clock: the page's own, or a test's. */
export interface Dialers {
  /** `null` where there is no `WebTransport` constructor. */
  webtransport: ((hashes: string[]) => Dialing) | null;
  /** Whether `auto` races WebTransport (not in WebKit); default true. A forced mode ignores it. */
  autoWebTransport?: boolean;
  wss: () => Dialing;
  setTimeout: (run: () => void, ms: number) => unknown;
  clearTimeout: (timer: unknown) => void;
}

/** A connection attempt: its winner, and a way to give up. */
export interface Race {
  ready: Promise<Transport>;
  /** Closes whatever was started. `ready` never resolves after it. */
  cancel(): void;
  /** Whether its fallback carries the connection (`withFallback`), once `ready` resolves. */
  readonly fellBack?: boolean;
}

/**
 * `first`, a race to a session's node's own URL, and the fallback race
 * `fallback` makes (WSS to the instance's URL) once `first` fails or isn't ready within
 * `FALLBACK_DELAY_MS`. The first ready carries the connection, and the other is closed having
 * sent nothing, so the single-use ticket is spent once; it fails when both do.
 */
export function withFallback(first: Race, fallback: () => Race, clock: Pick<Dialers, 'setTimeout' | 'clearTimeout'>): Race {
  let done = false;
  let second: Race | null = null;
  let firstFailed = false;
  let secondFailed = false;
  let fellBack = false;
  let timer: unknown;
  const ready = new Promise<Transport>((resolve, reject) => {
    const startFallback = () => {
      if (done || second !== null) return;
      const race = fallback();
      second = race;
      race.ready.then(
        (transport) => {
          if (done) {
            transport.close(1000);
            return;
          }
          done = true;
          fellBack = true;
          first.cancel();
          resolve(transport);
        },
        (e: unknown) => {
          secondFailed = true;
          if (done || !firstFailed) return;
          done = true;
          reject(e as Error);
        },
      );
    };
    first.ready.then(
      (transport) => {
        if (done) {
          transport.close(1000);
          return;
        }
        done = true;
        clock.clearTimeout(timer);
        second?.cancel();
        resolve(transport);
      },
      (e: unknown) => {
        firstFailed = true;
        if (done) return;
        clock.clearTimeout(timer);
        if (secondFailed) {
          done = true;
          reject(e as Error);
          return;
        }
        startFallback();
      },
    );
    timer = clock.setTimeout(startFallback, FALLBACK_DELAY_MS);
  });
  return {
    ready,
    cancel: () => {
      if (done) return;
      done = true;
      clock.clearTimeout(timer);
      first.cancel();
      second?.cancel();
    },
    get fellBack() {
      return fellBack;
    },
  };
}

/** Whether `connect` dials WSS alone for a ticket with these certificate `hashes`: `wss`, or
 * `auto` with no WebTransport to race (no hash to pin, no API, or WebKit). */
export function wssAlone(mode: TransportMode, hashes: string[], dialers: Dialers): boolean {
  // WebTransport can be tried with a hash to pin, and the API.
  const raced = hashes.length > 0 && dialers.webtransport !== null && dialers.autoWebTransport !== false;
  return mode === 'wss' || (mode === 'auto' && !raced);
}

/** Connects by `mode`'s rule, with the ticket response's certificate `hashes`. */
export function connect(mode: TransportMode, hashes: string[], dialers: Dialers): Race {
  if (wssAlone(mode, hashes, dialers)) return alone(dialers.wss());
  const webtransport = hashes.length > 0 ? dialers.webtransport : null;
  if (webtransport === null) {
    return { ready: Promise.reject(new Error('WebTransport is not available')), cancel: () => {} };
  }
  if (mode === 'webtransport') return alone(webtransport(hashes));
  return race(webtransport, hashes, dialers);
}

/** A race of one transport already being dialed: a WSS connection dialed ahead of its ticket. */
export function alone(dialing: Dialing): Race {
  let cancelled = false;
  const ready = new Promise<Transport>((resolve, reject) => {
    dialing.ready.then(
      (transport) => {
        if (!cancelled) resolve(transport);
      },
      (e: unknown) => {
        if (!cancelled) reject(e as Error);
      },
    );
  });
  return {
    ready,
    cancel: () => {
      cancelled = true;
      dialing.abort();
    },
  };
}

function race(webtransport: (hashes: string[]) => Dialing, hashes: string[], dialers: Dialers): Race {
  let done = false;
  let wss: Dialing | null = null;
  let timer: unknown;
  let webtransportFailed = false;
  let wssFailed = false;
  const first = webtransport(hashes);
  const ready = new Promise<Transport>((resolve, reject) => {
    const win = (winner: Transport, loser: Dialing | null) => {
      if (done) return false;
      done = true;
      dialers.clearTimeout(timer);
      // The loser is closed at once, and has sent nothing.
      loser?.abort();
      resolve(winner);
      return true;
    };
    // Both failed: the connection failed.
    const lose = (e: unknown) => {
      if (done || !webtransportFailed || !wssFailed) return;
      done = true;
      reject(e as Error);
    };
    const startWss = () => {
      if (done || wss !== null) return;
      const second = dialers.wss();
      wss = second;
      second.ready.then(
        (transport) => {
          if (!win(transport, webtransportFailed ? null : first)) second.abort();
        },
        (e: unknown) => {
          wssFailed = true;
          lose(e);
        },
      );
    };
    first.ready.then(
      (transport) => {
        if (!win(transport, wss)) first.abort();
      },
      (e: unknown) => {
        webtransportFailed = true;
        if (done) return;
        dialers.clearTimeout(timer);
        // If it failed before the 250 ms, WSS starts at once. If WSS has failed too, this is
        // the end.
        startWss();
        lose(e);
      },
    );
    timer = dialers.setTimeout(startWss, WSS_RACE_DELAY_MS);
  });
  return {
    ready,
    cancel: () => {
      if (done) return;
      done = true;
      dialers.clearTimeout(timer);
      first.abort();
      wss?.abort();
    },
  };
}

/** A transport's frames until its connection takes them: the edge's early `Challenge` reaches a
 * transport dialed ahead of its ticket before any connection listens. Bounded: an edge sends
 * nothing else before `Hello`, so more than `EARLY_FRAMES` is a fault. */
export const EARLY_FRAMES = 4;

class EarlyFrames {
  #handler: ((frames: Frame[], bulk: boolean) => void) | null = null;
  #kept: [Frame[], boolean][] = [];
  /** Told when more came than may be kept: each time. */
  onoverflow: (() => void) | null = null;

  get handler(): ((frames: Frame[], bulk: boolean) => void) | null {
    return this.#handler;
  }

  set handler(handler: ((frames: Frame[], bulk: boolean) => void) | null) {
    this.#handler = handler;
    if (handler === null) return;
    const kept = this.#kept;
    this.#kept = [];
    for (const [frames, bulk] of kept) handler(frames, bulk);
  }

  push(frames: Frame[], bulk: boolean): void {
    if (this.#handler !== null) {
      this.#handler(frames, bulk);
    } else if (this.#kept.length < EARLY_FRAMES) {
      this.#kept.push([frames, bulk]);
    } else {
      this.onoverflow?.();
    }
  }
}

/** `url` with `challenge=early` in its query: the edge's `Challenge` ahead of `Hello` (README §7).
 * An edge that doesn't know the parameter ignores it, and sends its `Challenge` after `Hello`. */
export function askEarlyChallenge(url: string): string {
  try {
    const parsed = new URL(url);
    if (!parsed.searchParams.has('challenge')) parsed.searchParams.append('challenge', 'early');
    return parsed.href;
  } catch {
    return url;
  }
}

/** Cuts a stream's bytes, which come in pieces of any size, into frames. Each byte is copied
 * into its buffer once, however small the pieces. */
export class StreamFrames {
  #buf = new Uint8Array(0);
  /** The bytes not yet decoded are `#buf[#start..#end]`. */
  #start = 0;
  #end = 0;

  /** The frames that `chunk` completes. A frame's own fault throws a `DecodeError`. */
  push(chunk: Uint8Array): Frame[] {
    const pending = this.#end - this.#start;
    if (this.#buf.length - this.#end < chunk.length) {
      // Make room: move what is pending to the front, of a larger buffer if it must be.
      const need = pending + chunk.length;
      const room = need > this.#buf.length ? new Uint8Array(Math.max(need, 2 * this.#buf.length, 4096)) : this.#buf;
      room.set(this.#buf.subarray(this.#start, this.#end));
      this.#buf = room;
      this.#start = 0;
      this.#end = pending;
    }
    this.#buf.set(chunk, this.#end);
    this.#end += chunk.length;
    const view = this.#buf.subarray(0, this.#end);
    const frames: Frame[] = [];
    while (this.#start < this.#end) {
      try {
        const [frame, next] = decodeFrame(view, this.#start);
        // `decodeFrame` copies the payload, so it outlives this buffer's next use.
        frames.push(frame);
        this.#start = next;
      } catch (e) {
        if (e instanceof DecodeError && e.code === 'truncated') break;
        throw e;
      }
    }
    if (this.#start === this.#end) this.#start = this.#end = 0;
    return frames;
  }

  /** Whether the stream stands between two frames: an end anywhere else is inside one. */
  get empty(): boolean {
    return this.#start === this.#end;
  }
}

/** A WebTransport session's datagrams: Chromium has `writable`, Safari 26.4 `createWritable()`
 * alone (browser-matrix.md). */
export interface DatagramsLike {
  readonly readable: ReadableStream<Uint8Array>;
  readonly writable?: WritableStream<Uint8Array>;
  createWritable?(): WritableStream<Uint8Array>;
  readonly maxDatagramSize?: number;
}

/** The parts of `WebTransport` this uses, so that a test can stand in for it. */
export interface WebTransportLike {
  readonly ready: Promise<unknown>;
  readonly datagrams: DatagramsLike;
  readonly closed: Promise<{ closeCode?: number; reason?: string }>;
  readonly incomingUnidirectionalStreams: ReadableStream<ReadableStream<Uint8Array>>;
  createBidirectionalStream(): Promise<{ readable: ReadableStream<Uint8Array>; writable: WritableStream<Uint8Array> }>;
  close(info?: { closeCode?: number; reason?: string }): void;
}

export type WebTransportConstructor = new (
  url: string,
  options: {
    requireUnreliable: boolean;
    allowPooling: boolean;
    serverCertificateHashes: { algorithm: string; value: Uint8Array }[];
  },
) => WebTransportLike;

/** Dials a WebTransport session at `url`, pinned to `hashes` (SHA-256, hex). It is ready when
 * `ready` resolves, the reliability check passes and the main stream is open. */
export function dialWebTransport(ctor: WebTransportConstructor, url: string, hashes: string[]): Dialing {
  let aborted = false;
  let session: WebTransportLike | null = null;
  const close = () => {
    try {
      session?.close();
    } catch {
      // Already closed.
    }
  };
  const ready = (async () => {
    // Safari falls back to HTTP/2 without `requireUnreliable`, which the edge doesn't serve, and
    // needs `allowPooling: false` for a pinned certificate.
    const wt = new ctor(url, {
      requireUnreliable: true,
      allowPooling: false,
      serverCertificateHashes: hashes.map((hash) => ({ algorithm: 'sha-256', value: fromHex(hash) })),
    });
    session = wt;
    // A session that fails, or is closed while it connects, rejects this too: it is the
    // dialer's to hear, not the console's.
    wt.closed.catch(() => {});
    await wt.ready;
    // Where the attribute exists, it must say HTTP/3. A browser without it has no HTTP/2
    // fallback (Chromium 156), so its absence passes.
    const reliability = (wt as { reliability?: unknown }).reliability;
    if (reliability !== undefined && reliability !== 'supports-unreliable') {
      close();
      throw new Error(`WebTransport reliability is ${String(reliability)}`);
    }
    const main = await wt.createBidirectionalStream();
    if (aborted) {
      close();
      throw new Error('aborted');
    }
    return new WebTransportLink(wt, main);
  })();
  ready.catch(() => {});
  return {
    ready,
    abort: () => {
      aborted = true;
      close();
    },
  };
}

/** An SWP connection's side of a WebTransport session. */
class WebTransportLink implements Transport {
  readonly name = 'webtransport';
  readonly #early = new EarlyFrames();
  ondatagram: ((frame: Frame) => void) | null = null;
  onfault: ((detail: string) => void) | null = null;
  onerror: (() => void) | null = null;
  onclose: ((closing: Closing) => void) | null = null;
  readonly #session: WebTransportLike;
  readonly #writer: WritableStreamDefaultWriter<Uint8Array>;
  /** The datagrams' writer, made once; null if the session has none. */
  readonly #datagrams: WritableStreamDefaultWriter<Uint8Array> | null;
  /** The channels that have a stream. */
  readonly #bulkChannels = new Set<number>();
  /** Whether the edge's early `Challenge` stream came: there is at most one. */
  #challenged = false;
  /** The close this side asked for, which the session's end reports. */
  #closing: Closing | null = null;
  #ended = false;

  get onframes(): ((frames: Frame[], bulk: boolean) => void) | null {
    return this.#early.handler;
  }

  set onframes(handler: ((frames: Frame[], bulk: boolean) => void) | null) {
    this.#early.handler = handler;
  }

  constructor(
    session: WebTransportLike,
    main: { readable: ReadableStream<Uint8Array>; writable: WritableStream<Uint8Array> },
  ) {
    this.#session = session;
    this.#writer = main.writable.getWriter();
    this.#writer.closed.catch(() => {});
    this.#datagrams = datagramWriter(session.datagrams);
    this.#datagrams?.closed.catch(() => {});
    this.#early.onoverflow = () => this.#fault('frames before Hello');
    void this.#readDatagrams();
    // The main stream is read continuously: a session's close errors its streams, and a stream
    // that errors drops what it hadn't handed over. The close is reported after its last frame.
    const mainDone = this.#read(main.readable, null);
    void this.#accept();
    const end = (closing: Closing) => {
      void mainDone.then(() => {
        if (this.#ended) return;
        this.#ended = true;
        this.onclose?.(this.#closing ?? closing);
      });
    };
    session.closed.then(
      (info) => end({ code: info.closeCode ?? 0, reason: info.reason ?? '' }),
      // A session that ends with no close is a lost connection, as a WebSocket that drops.
      () => end({ code: CLOSE_LOST, reason: '' }),
    );
  }

  send(bytes: Uint8Array<ArrayBuffer>): void {
    // The stream keeps the writes in order.
    this.#writer.write(bytes).catch(() => {});
  }

  sendDatagram(bytes: Uint8Array<ArrayBuffer>): boolean {
    if (this.#datagrams === null || bytes.length > datagramLimit(this.#session.datagrams)) return false;
    // A datagram the browser can't send is lost, as one the network drops.
    this.#datagrams.write(bytes).catch(() => {});
    return true;
  }

  /** The server's datagrams for the session's life: one whole frame of at
   * most 1,000 bytes on channel 7 each. Any other faults the connection. */
  async #readDatagrams(): Promise<void> {
    let reader: ReadableStreamDefaultReader<Uint8Array>;
    try {
      reader = this.#session.datagrams.readable.getReader();
    } catch {
      return;
    }
    try {
      for (;;) {
        const { value, done } = await reader.read();
        if (done) return;
        let frame: Frame;
        try {
          frame = decodeDatagram(value);
        } catch (e) {
          if (!(e instanceof DatagramError)) throw e;
          this.#fault(`bad datagram: ${e.message}`);
          return;
        }
        if (frame.channel !== Channel.audio) {
          this.#fault(`bad datagram: channel ${frame.channel}`);
          return;
        }
        this.ondatagram?.(frame);
      }
    } catch {
      // The session ended, which `closed` reports.
    }
  }

  close(code?: number, reason?: string): void {
    this.#closing ??= { code: code ?? CLOSE_LOST, reason: reason ?? '' };
    try {
      this.#session.close(code === undefined ? undefined : { closeCode: code, reason: reason ?? '' });
    } catch {
      // Already closed.
    }
  }

  /** Reads one stream to its end: the main stream (`bulk` null), or a unidirectional one, whose
   * channel its first frame names. A stream the server resets ends here, with what it hadn't
   * handed over: a frame stream's droppable access unit (README §3a). */
  async #read(readable: ReadableStream<Uint8Array>, bulk: { channel: number | null; early?: boolean } | null): Promise<void> {
    const frames = new StreamFrames();
    const reader = readable.getReader();
    // A channel-17 stream's frames of the message they begin, until its last frame: the frames
    // of two of the channel's streams never interleave in its reassembly.
    let held: Frame[] = [];
    let heldBytes = 0;
    try {
      for (;;) {
        const { value, done } = await reader.read();
        if (done) {
          if (!frames.empty || held.length > 0) this.#fault('a stream ended inside a frame');
          return;
        }
        const decoded = frames.push(value);
        if (decoded.length === 0) continue;
        for (const frame of decoded) {
          const fault = bulk === null ? this.#checkMain(frame) : this.#checkBulk(frame, bulk);
          if (fault !== null) {
            this.#fault(fault);
            return;
          }
        }
        if (bulk?.channel !== VIDEO_CHANNEL) {
          // The early `Challenge` is the main stream's first message, come by its own stream.
          this.#early.push(decoded, bulk !== null && bulk.early !== true);
          continue;
        }
        let whole: Frame[] = [];
        for (const frame of decoded) {
          held.push(frame);
          heldBytes += frame.payload.length;
          if (heldBytes > VIDEO_STREAM_HOLD) {
            this.#fault(`a channel-${VIDEO_CHANNEL} message over its limit`);
            return;
          }
          if ((frame.flags & FLAG_MORE) === 0) {
            whole = whole.concat(held);
            held = [];
            heldBytes = 0;
          }
        }
        if (whole.length > 0) this.#early.push(whole, true);
      }
    } catch (e) {
      if (e instanceof DecodeError) this.#fault(`bad SWP from the server: ${e.code}`);
      // Anything else is the session ending, which `closed` reports.
    }
  }

  #checkMain(frame: Frame): string | null {
    return frame.channel >= FIRST_DYNAMIC_CHANNEL ? `a frame of channel ${frame.channel} on the main stream` : null;
  }

  #checkBulk(frame: Frame, bulk: { channel: number | null; early?: boolean }): string | null {
    // The edge's `Challenge` ahead of `Hello` (README §7): one whole frame of channel 0, alone on
    // the one stream that may carry it.
    if (bulk.channel === null && frame.channel === Channel.control && (frame.flags & FLAG_MORE) === 0 && !this.#challenged) {
      this.#challenged = true;
      bulk.channel = Channel.control;
      bulk.early = true;
      return null;
    }
    if (frame.channel < FIRST_DYNAMIC_CHANNEL) return `a frame of channel ${frame.channel} on a unidirectional stream`;
    if (bulk.early === true) return 'a second frame on the early Challenge stream';
    if (bulk.channel === null) {
      // Channel 17's frame streams are the one exception.
      if (this.#bulkChannels.has(frame.channel) && frame.channel !== VIDEO_CHANNEL) {
        return `a second stream for channel ${frame.channel}`;
      }
      this.#bulkChannels.add(frame.channel);
      bulk.channel = frame.channel;
    } else if (bulk.channel !== frame.channel) {
      return `frames of channels ${bulk.channel} and ${frame.channel} on one stream`;
    }
    return null;
  }

  /** The server's unidirectional streams, each read as it arrives. The page reads no
   * bidirectional stream of the server's. */
  async #accept(): Promise<void> {
    const reader = this.#session.incomingUnidirectionalStreams.getReader();
    try {
      for (;;) {
        const { value, done } = await reader.read();
        if (done) return;
        void this.#read(value, { channel: null });
      }
    } catch {
      // The session ended.
    }
  }

  #fault(detail: string): void {
    if (!this.#ended) this.onfault?.(detail);
  }
}

/** The datagrams' writer: `createWritable()` where it exists, else
 * `writable`; null where there is neither. */
export function datagramWriter(datagrams: DatagramsLike | undefined): WritableStreamDefaultWriter<Uint8Array> | null {
  try {
    if (typeof datagrams?.createWritable === 'function') return datagrams.createWritable().getWriter();
    return datagrams?.writable?.getWriter() ?? null;
  } catch {
    return null;
  }
}

/** The largest datagram the page sends: 1,000 bytes, or the session's `maxDatagramSize` if that is
 * less. */
export function datagramLimit(datagrams: DatagramsLike): number {
  const max = datagrams.maxDatagramSize;
  return typeof max === 'number' && max > 0 ? Math.min(MAX_DATAGRAM, max) : MAX_DATAGRAM;
}

/** Dials a WebSocket at `url`. It is ready when `open` fires. */
export function dialWebSocket(url: string): Dialing {
  const ws = new WebSocket(url);
  ws.binaryType = 'arraybuffer';
  const link = new WebSocketLink(ws);
  const ready = new Promise<Transport>((resolve, reject) => {
    ws.addEventListener('open', () => resolve(link), { once: true });
    ws.addEventListener('close', () => reject(new Error('the WebSocket closed before it opened')), { once: true });
  });
  ready.catch(() => {});
  return { ready, abort: () => ws.close(1000) };
}

/** An SWP connection's side of a WebSocket: every frame in one order. */
class WebSocketLink implements Transport {
  readonly name = 'wss';
  readonly #early = new EarlyFrames();
  ondatagram: ((frame: Frame) => void) | null = null;
  onfault: ((detail: string) => void) | null = null;
  onerror: (() => void) | null = null;
  onclose: ((closing: Closing) => void) | null = null;
  readonly #ws: WebSocket;

  constructor(ws: WebSocket) {
    this.#ws = ws;
    ws.addEventListener('message', (e: MessageEvent<unknown>) => {
      if (!(e.data instanceof ArrayBuffer)) {
        this.onfault?.('the server sent a text message');
        return;
      }
      let frames: Frame[];
      try {
        frames = decodeFrames(new Uint8Array(e.data));
      } catch (error) {
        if (!(error instanceof DecodeError)) throw error;
        this.onfault?.(`bad SWP from the server: ${error.code}`);
        return;
      }
      this.#early.push(frames, false);
    });
    this.#early.onoverflow = () => this.onfault?.('frames before Hello');
    ws.addEventListener('error', () => this.onerror?.());
    ws.addEventListener('close', (e: CloseEvent) => this.onclose?.({ code: e.code, reason: e.reason }));
  }

  get onframes(): ((frames: Frame[], bulk: boolean) => void) | null {
    return this.#early.handler;
  }

  set onframes(handler: ((frames: Frame[], bulk: boolean) => void) | null) {
    this.#early.handler = handler;
  }

  send(bytes: Uint8Array<ArrayBuffer>): void {
    if (this.#ws.readyState === WebSocket.OPEN) this.#ws.send(bytes);
  }

  /** A WebSocket has no datagrams: everything rides it, reliable. */
  sendDatagram(): boolean {
    return false;
  }

  close(code?: number, reason?: string): void {
    this.#ws.close(code, reason);
  }
}

/** Whether a user agent is WebKit's: Safari, or any browser on iOS and iPadOS (Chrome there says
 * `CriOS`). Chromium's (Chrome, Edge, Opera…) say `AppleWebKit` too, and `Chrome/`. */
export function isWebKit(userAgent: string): boolean {
  return /AppleWebKit\//.test(userAgent) && !/(Chrome|Chromium)\//.test(userAgent);
}

/** The page's dialers: WSS at `wssUrl` (or WS, on plain `http://localhost`), and WebTransport at
 * the same host, port, path and query over `https://`, which the page's CSP allows
 * (`connect-src 'self'`). */
export function pageDialers(wssUrl: string): Dialers {
  const ctor = (globalThis as { WebTransport?: WebTransportConstructor }).WebTransport;
  // Both ask the edge for its `Challenge` ahead of `Hello`.
  const asked = askEarlyChallenge(wssUrl);
  const url = asked.replace(/^wss?:/, 'https:');
  return {
    webtransport: ctor === undefined ? null : (hashes) => dialWebTransport(ctor, url, hashes),
    autoWebTransport: !isWebKit(globalThis.navigator?.userAgent ?? ''),
    wss: () => dialWebSocket(asked),
    setTimeout: (run, ms) => setTimeout(run, ms),
    clearTimeout: (timer) => clearTimeout(timer as ReturnType<typeof setTimeout>),
  };
}

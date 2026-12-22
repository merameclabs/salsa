// When the page asks the host for another desktop: channel 1's `Resize`, once
// the desktop's box and ratio have held a new request for RESIZE_SETTLE_MS.
//
// - Each measurement (the box's ResizeObserver, a change of ratio, a `Resumed`, full screen) gives
//   a request (desktop-size.ts's `desktopRequest`). A request that differs from the one waiting
//   starts the wait again, so a drag sends one `Resize`, after it ends.
// - When the wait ends, it goes if the page owns the desktop's size (it opened the session, and the
//   attachment is open) and it differs from the last one asked: the `Open`'s, or the last `Resize`
//   sent. It then is the last one asked. A vnc session's Open asks for none, so its first
//   request goes once it is open.
// - Never for a joined session, or before the attachment's `Opened`: the page doesn't own the size
//   then.

import type { DesktopRequest } from './desktop-size.ts';
import { type Timers, realClock } from './pointer.ts';

/** How long a request must stand, with no newer one, before it goes. */
export const RESIZE_SETTLE_MS = 250;

/** A request as the wire carries it. */
export type Asked = Pick<DesktopRequest, 'width' | 'height' | 'scale'>;

function same(a: Asked | null, b: Asked | null): boolean {
  return a !== null && b !== null && a.width === b.width && a.height === b.height && a.scale === b.scale;
}

export class ResizeRequester {
  readonly #send: (asked: Asked) => void;
  /** The timers the requester waits with: the page's, or a test's. */
  readonly #timer: Timers;
  #owner = false;
  #last: Asked | null = null;
  #waiting: Asked | null = null;
  #handle: unknown = null;

  constructor(send: (asked: Asked) => void, timer: Timers = realClock) {
    this.#send = send;
    this.#timer = timer;
  }

  /** The `Open`'s request: the last one asked, for a new attachment. Nothing waits. */
  opened(asked: Asked | null): void {
    this.#last = asked === null ? null : { width: asked.width, height: asked.height, scale: asked.scale };
    this.#cancel();
  }

  /** Whether the page owns the desktop's size now. Losing it drops what waits. */
  owner(on: boolean): void {
    this.#owner = on;
    if (!on) this.#cancel();
  }

  get owns(): boolean {
    return this.#owner;
  }

  /** The last request asked: the `Open`'s or the last `Resize`'s. */
  get last(): Asked | null {
    return this.#last;
  }

  /** A measurement's request. */
  measured(request: Asked): void {
    if (!this.#owner) return;
    if (same(request, this.#waiting)) return;
    this.#cancel();
    this.#waiting = { width: request.width, height: request.height, scale: request.scale };
    this.#handle = this.#timer.setTimeout(() => this.#settled(), RESIZE_SETTLE_MS);
  }

  #settled(): void {
    const asked = this.#waiting;
    this.#waiting = null;
    this.#handle = null;
    if (asked === null || !this.#owner || same(asked, this.#last)) return;
    this.#last = asked;
    this.#send(asked);
  }

  #cancel(): void {
    if (this.#handle !== null) this.#timer.clearTimeout(this.#handle);
    this.#handle = null;
    this.#waiting = null;
  }
}

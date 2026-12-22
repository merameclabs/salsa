// Codec parts (README §6b, rule 9): a codec payload over one message's 1 MiB comes as `CodecPart`s
// of its first bytes, then its `Codec` with the rest. The display worker joins them as they come,
// before the rules, which see one `Codec` with the whole payload, of at most `MAX_JOINED` bytes.

import { type DisplayMessage, MAX_JOINED } from '../swp/index.ts';
import { DisplayError } from './model.ts';

/** One attachment's joining: the parts so far wait for their `Codec`. */
export class Joiner {
  #codec: number | null = null;
  #parts: Uint8Array[] = [];
  #size = 0;

  /** `m`, joined: `null` while it is a part; the `Codec` with every part's bytes before its own;
   * or the message as it came. Throws `DisplayError` (rule 9), after which the stream is broken. */
  join(m: DisplayMessage): DisplayMessage | null {
    if (m.type === 'CodecPart') {
      if (this.#codec !== null && m.codec !== this.#codec) throw this.#out(m.type);
      // The `Codec` that ends the parts has a byte at least.
      if (this.#size + m.payload.length >= MAX_JOINED) throw new DisplayError(9, `a codec payload over ${MAX_JOINED} bytes`);
      this.#codec = m.codec;
      this.#parts.push(m.payload);
      this.#size += m.payload.length;
      return null;
    }
    if (this.#codec === null) return m;
    if (m.type !== 'Codec' || m.codec !== this.#codec) throw this.#out(m.type);
    const size = this.#size + m.payload.length;
    if (size > MAX_JOINED) throw new DisplayError(9, `a codec payload over ${MAX_JOINED} bytes`);
    const payload = new Uint8Array(size);
    let at = 0;
    for (const part of [...this.#parts, m.payload]) {
      payload.set(part, at);
      at += part.length;
    }
    this.#codec = null;
    this.#parts = [];
    this.#size = 0;
    return { ...m, payload };
  }

  #out(type: string): DisplayError {
    return new DisplayError(9, `a ${type} after a CodecPart of codec ${this.#codec}, where a part or a Codec of its codec belongs`);
  }
}

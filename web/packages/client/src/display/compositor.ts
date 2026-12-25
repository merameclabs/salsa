// The WebGL2 compositor (display-and-media.md §8): a passthrough attachment's
// surfaces, its cache and its output, on the display worker's second canvas (`desktop-gl`).
//
// - **Textures:** each surface, cache slot and the output is an RGBA8 texture, opaque black when
//   made, with texture row y as surface row y. Two framebuffers, one to read and one to draw,
//   take whichever textures an operation needs.
// - **Operations:** codec pixels go in with `texSubImage2D` at their rect (Progressive's rect by
//   rect from their tiles); a fill is a scissored clear; copies, cache stores and pastes are
//   `blitFramebuffer`s of equal rects. A copy within a surface goes through a scratch texture,
//   since a blit between overlapping rects of one framebuffer is undefined.
// - **H.264**: a decoded `VideoFrame` goes into a video texture with `texImage2D`, its
//   colours as the frame is tagged (BT.709, full range), then each region rect is blitted to the
//   surface at the same place.
// - **Exactness:** no blending, `NEAREST` everywhere and whole-pixel copies only, so the output
//   equals salsa frame's, byte for byte. Every texel is opaque, so the canvas is too.
// - **Presenting:** at each `FrameEnd` the canvas is redrawn (black, then each placed surface in
//   placement order, clipped to the output), each surface blitted once, flipped, since the
//   default framebuffer's origin is its bottom left. The canvas's size changes only there. The
//   output texture is the composite the test hook reads, composed the same way when asked.
// - The context is made once per page. Its loss is handled: the loss is
//   prevented, so that a restore can come, and the display worker is told; at the restore every
//   GL resource is made again, empty.

import type { Rect } from './layout.ts';
import { TILE, type Tile } from './tiles.ts';

/** The context's attributes. The canvas is opaque without `alpha: false`: every
 * texel's alpha is 255 (surfaces are made opaque black, fills are opaque, the codecs give 255 and
 * the passthrough path makes zstd-raw's 255), and only whole texels are copied. `alpha: false` costs
 * a present twice the GPU time where the drawing buffer's RGB format is emulated (SwiftShader), and
 * `premultipliedAlpha: false` costs a pass over the pixels at each commit under software
 * compositing; with alpha 255 neither changes a pixel. */
export const CONTEXT_ATTRIBUTES: WebGLContextAttributes = {
  alpha: true,
  antialias: false,
  depth: false,
  stencil: false,
  premultipliedAlpha: true,
  preserveDrawingBuffer: false,
};

interface Texture {
  tex: WebGLTexture;
  width: number;
  height: number;
}

interface Placed extends Texture {
  /** Its top left on the output, and its placing's number: the one placed last shows on top. */
  place: [number, number, number] | null;
}

/** The output's pixels: RGBA, rows top to bottom. */
export interface Composite {
  width: number;
  height: number;
  pixels: Uint8Array;
}

/** What a compositor's context loss reaches. */
export interface ContextEvents {
  lost(): void;
  restored(): void;
}

/** What the display worker composes passthrough with: this compositor, or the 2D one
 * (compositor2d.ts) where WebGL is rendered in software. */
export type Presenter = Pick<
  Compositor,
  | 'reset'
  | 'output'
  | 'create'
  | 'delete'
  | 'place'
  | 'fill'
  | 'copy'
  | 'store'
  | 'paste'
  | 'evict'
  | 'upload'
  | 'uploadTiles'
  | 'drawVideo'
  | 'present'
  | 'composite'
  | 'renderer'
  | 'clear'
  | 'recover'
  | 'loseContext'
>;

export class Compositor {
  readonly #gl: WebGL2RenderingContext;
  readonly #canvas: OffscreenCanvas;
  #read: WebGLFramebuffer;
  #draw: WebGLFramebuffer;
  readonly renderer: string;
  /** `WEBGL_lose_context`, taken while the context is there, for the test hook. */
  readonly #lose: WEBGL_lose_context | null;
  readonly #events: ContextEvents;
  /** The context was lost, and its resources aren't made again yet. */
  #lost = false;
  #surfaces = new Map<number, Placed>();
  #cache = new Map<number, Texture>();
  #output: Texture | null = null;
  #scratch: Texture | null = null;
  /** The newest H.264 picture's texture, made again when the picture's size changes. */
  #video: Texture | null = null;
  #placed = 0;

  private constructor(canvas: OffscreenCanvas, gl: WebGL2RenderingContext, events: ContextEvents) {
    this.#canvas = canvas;
    this.#gl = gl;
    this.#read = gl.createFramebuffer();
    this.#draw = gl.createFramebuffer();
    const info = gl.getExtension('WEBGL_debug_renderer_info');
    this.renderer = String(gl.getParameter(info === null ? gl.RENDERER : info.UNMASKED_RENDERER_WEBGL));
    this.#lose = gl.getExtension('WEBGL_lose_context');
    this.#events = events;
    this.#setUp();
    canvas.addEventListener('webglcontextlost', (e) => {
      // Prevented, so that the browser may restore it.
      e.preventDefault();
      this.#lost = true;
      events.lost();
    });
    canvas.addEventListener('webglcontextrestored', () => this.recover());
  }

  /** Whether the context is usable: after a loss, once the browser has restored it. Chromium
   * may dispatch `webglcontextrestored` to an idle worker's canvas only at its next use, so a
   * layout epoch asks here first; the resources are made again once, whichever comes first. */
  recover(): boolean {
    if (!this.#lost) return true;
    if (this.#gl.isContextLost()) return false;
    this.#lost = false;
    this.#restore();
    this.#events.restored();
    return true;
  }

  /** A compositor on `canvas`, or null where WebGL2 isn't there; with `hardware`, also where the
   * browser would render it in software (`failIfMajorPerformanceCaveat`). A canvas that gave no
   * context can still give one of another kind. */
  static create(canvas: OffscreenCanvas, events: ContextEvents, hardware = false): Compositor | null {
    let gl: WebGL2RenderingContext | null = null;
    try {
      gl = canvas.getContext('webgl2', { ...CONTEXT_ATTRIBUTES, failIfMajorPerformanceCaveat: hardware });
    } catch {
      gl = null;
    }
    return gl === null ? null : new Compositor(canvas, gl, events);
  }

  /** The test hook's `loseGl`: the context lost, and restored 200 ms later, as a
   * GPU reset would do it. The loss and the restore go through the same handlers. */
  loseContext(): void {
    const lose = this.#lose;
    if (lose === null || this.#gl.isContextLost()) return;
    lose.loseContext();
    setTimeout(() => lose.restoreContext(), 200);
  }

  /** The GL state the compositor needs. */
  #setUp(): void {
    const gl = this.#gl;
    gl.disable(gl.BLEND);
    gl.disable(gl.DITHER);
    gl.disable(gl.SCISSOR_TEST);
    gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
    gl.pixelStorei(gl.PACK_ALIGNMENT, 1);
  }

  /** A restored context: every resource of the lost one is gone, so all of it is made again,
   * empty; the next `Epoch` builds on it. */
  #restore(): void {
    const gl = this.#gl;
    this.#surfaces.clear();
    this.#cache.clear();
    this.#output = null;
    this.#scratch = null;
    this.#video = null;
    this.#placed = 0;
    this.#read = gl.createFramebuffer();
    this.#draw = gl.createFramebuffer();
    this.#setUp();
  }

  /** An `Epoch`: every texture goes, and the GL state is as it was made. */
  reset(): void {
    const gl = this.#gl;
    for (const t of [...this.#surfaces.values(), ...this.#cache.values()]) gl.deleteTexture(t.tex);
    if (this.#output !== null) gl.deleteTexture(this.#output.tex);
    if (this.#scratch !== null) gl.deleteTexture(this.#scratch.tex);
    if (this.#video !== null) gl.deleteTexture(this.#video.tex);
    this.#surfaces.clear();
    this.#cache.clear();
    this.#output = null;
    this.#scratch = null;
    this.#video = null;
    this.#placed = 0;
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.bindTexture(gl.TEXTURE_2D, null);
    this.#resetUnpack();
  }

  /** The canvas, cleared to black at its size (the desktop player's `playBegin`). */
  clear(): void {
    const gl = this.#gl;
    if (gl.isContextLost()) return;
    gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER, null);
    gl.clearColor(0, 0, 0, 1);
    gl.clear(gl.COLOR_BUFFER_BIT);
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
  }

  /** The output's size (a `Layout`): made again, black. The surfaces and the cache stay. */
  output(width: number, height: number): void {
    if (this.#output !== null) this.#gl.deleteTexture(this.#output.tex);
    this.#output = this.#texture(width, height);
  }

  create(id: number, width: number, height: number): void {
    this.#surfaces.set(id, { ...this.#texture(width, height), place: null });
  }

  delete(id: number): void {
    const s = this.#surfaces.get(id);
    if (s === undefined) return;
    this.#gl.deleteTexture(s.tex);
    this.#surfaces.delete(id);
  }

  place(id: number, x: number, y: number): void {
    const s = this.#surfaces.get(id);
    if (s !== undefined) s.place = [x, y, ++this.#placed];
  }

  fill(id: number, [r, g, b]: [number, number, number], rects: Rect[]): void {
    const gl = this.#gl;
    const s = this.#surfaces.get(id);
    if (s === undefined) return;
    this.#bind(gl.DRAW_FRAMEBUFFER, this.#draw, s);
    gl.enable(gl.SCISSOR_TEST);
    gl.clearColor(r / 255, g / 255, b / 255, 1);
    for (const [x, y, w, h] of rects) {
      gl.scissor(x, y, w, h);
      gl.clear(gl.COLOR_BUFFER_BIT);
    }
    gl.disable(gl.SCISSOR_TEST);
  }

  /** `rect` of `source`, as it was before, to each point of `destination`. */
  copy(source: number, [sx, sy, w, h]: Rect, destination: number, points: [number, number][]): void {
    const src = this.#surfaces.get(source);
    const dst = this.#surfaces.get(destination);
    if (src === undefined || dst === undefined) return;
    let from: Texture = src;
    let at: [number, number] = [sx, sy];
    if (source === destination) {
      const scratch = this.#scratchOf(w, h);
      this.#blit(src, [sx, sy, w, h], scratch, [[0, 0]]);
      from = scratch;
      at = [0, 0];
    }
    this.#blit(from, [at[0], at[1], w, h], dst, points);
  }

  store(id: number, slot: number, [x, y, w, h]: Rect): void {
    const s = this.#surfaces.get(id);
    if (s === undefined) return;
    this.evict(slot);
    const bitmap = this.#texture(w, h);
    this.#blit(s, [x, y, w, h], bitmap, [[0, 0]]);
    this.#cache.set(slot, bitmap);
  }

  paste(slot: number, id: number, points: [number, number][]): void {
    const bitmap = this.#cache.get(slot);
    const s = this.#surfaces.get(id);
    if (bitmap === undefined || s === undefined) return;
    this.#blit(bitmap, [0, 0, bitmap.width, bitmap.height], s, points);
  }

  evict(slot: number): void {
    const bitmap = this.#cache.get(slot);
    if (bitmap === undefined) return;
    this.#gl.deleteTexture(bitmap.tex);
    this.#cache.delete(slot);
  }

  /** A codec's RGBA pixels for `rect` of surface `id`. */
  upload(id: number, [x, y, w, h]: Rect, pixels: Uint8Array): void {
    const gl = this.#gl;
    const s = this.#surfaces.get(id);
    if (s === undefined) return;
    gl.bindTexture(gl.TEXTURE_2D, s.tex);
    gl.texSubImage2D(gl.TEXTURE_2D, 0, x, y, w, h, gl.RGBA, gl.UNSIGNED_BYTE, pixels);
    gl.bindTexture(gl.TEXTURE_2D, null);
  }

  /** Progressive tiles for surface `id`: each rect from its tile's pixels, at the same place. */
  uploadTiles(id: number, tiles: Tile[]): void {
    const gl = this.#gl;
    const s = this.#surfaces.get(id);
    if (s === undefined || tiles.length === 0) return;
    gl.bindTexture(gl.TEXTURE_2D, s.tex);
    gl.pixelStorei(gl.UNPACK_ROW_LENGTH, TILE);
    for (const t of tiles) {
      const tx = t.x * TILE;
      const ty = t.y * TILE;
      for (const [x0, y0, x1, y1] of t.rects) {
        gl.pixelStorei(gl.UNPACK_SKIP_PIXELS, x0 - tx);
        gl.pixelStorei(gl.UNPACK_SKIP_ROWS, y0 - ty);
        gl.texSubImage2D(gl.TEXTURE_2D, 0, x0, y0, x1 - x0, y1 - y0, gl.RGBA, gl.UNSIGNED_BYTE, t.pixels);
      }
    }
    // They stay set between calls: reset, so nothing else inherits them.
    this.#resetUnpack();
    gl.bindTexture(gl.TEXTURE_2D, null);
  }

  /** An H.264 main view's picture for surface `id`: each region rect (left, top, right,
   * bottom) of the picture to the same place on the surface. The picture covers the surface
   * (rule 6), so every rect lies within both. The caller closes the frame. */
  drawVideo(id: number, frame: VideoFrame, rects: [number, number, number, number][]): void {
    const gl = this.#gl;
    const s = this.#surfaces.get(id);
    if (s === undefined || rects.length === 0) return;
    const [w, h] = [frame.displayWidth, frame.displayHeight];
    let video = this.#video;
    if (video === null || video.width !== w || video.height !== h) {
      if (video !== null) gl.deleteTexture(video.tex);
      const tex = gl.createTexture();
      gl.bindTexture(gl.TEXTURE_2D, tex);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
      video = { tex, width: w, height: h };
      this.#video = video;
    } else {
      gl.bindTexture(gl.TEXTURE_2D, video.tex);
    }
    // Row 0 of the picture is texture row 0, as every surface's is: no flip.
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, gl.RGBA, gl.UNSIGNED_BYTE, frame);
    gl.bindTexture(gl.TEXTURE_2D, null);
    this.#bind(gl.READ_FRAMEBUFFER, this.#read, video);
    this.#bind(gl.DRAW_FRAMEBUFFER, this.#draw, s);
    for (const [left, top, right, bottom] of rects) {
      const [x1, y1] = [Math.min(right, w, s.width), Math.min(bottom, h, s.height)];
      if (x1 <= left || y1 <= top) continue;
      gl.blitFramebuffer(left, top, x1, y1, left, top, x1, y1, gl.COLOR_BUFFER_BIT, gl.NEAREST);
    }
  }

  /** Presents the frame: the canvas takes the output's size (only here, since setting it clears
   * it), then black and each placed surface in placement order, clipped to it, flipped, since
   * the default framebuffer's origin is its bottom left. One blit a surface, straight to the
   * canvas: under SwiftShader every whole-output pass is CPU work.
   *
   * The black is always a `clear`, even under a surface that covers the output: after each
   * commit Chromium clears the drawing buffer lazily (`preserveDrawingBuffer: false`), at the
   * next draw or clear, and a blit isn't one, so a frame of blits alone was wiped before it
   * showed. Only a present that resized the canvas, and so had a new buffer, ever showed. */
  present(): void {
    const gl = this.#gl;
    const out = this.#output;
    if (out === null) return;
    if (this.#canvas.width !== out.width || this.#canvas.height !== out.height) {
      this.#canvas.width = out.width;
      this.#canvas.height = out.height;
    }
    gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER, null);
    this.#compose(out, true, (s, w, h, x, y) => {
      this.#bind(gl.READ_FRAMEBUFFER, this.#read, s);
      gl.blitFramebuffer(0, 0, w, h, x, out.height - y, x + w, out.height - y - h, gl.COLOR_BUFFER_BIT, gl.NEAREST);
    });
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
  }

  /** The output, composed as `present` draws it, onto the output texture and read back: what the
   * test hook hashes. Its caller takes it at a frame boundary. */
  composite(): Composite | null {
    const gl = this.#gl;
    const out = this.#output;
    if (out === null) return null;
    this.#bind(gl.DRAW_FRAMEBUFFER, this.#draw, out);
    this.#compose(out, false, (s, w, h, x, y) => this.#blit(s, [0, 0, w, h], out, [[x, y]]));
    const pixels = new Uint8Array(out.width * out.height * 4);
    this.#bind(gl.READ_FRAMEBUFFER, this.#read, out);
    gl.readPixels(0, 0, out.width, out.height, gl.RGBA, gl.UNSIGNED_BYTE, pixels);
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    return { width: out.width, height: out.height, pixels };
  }

  /** Composes the output onto the bound draw framebuffer: black, then each placed surface in
   * placement order, clipped to the output, each drawn by `draw(surface, w, h, x, y)`. Nothing
   * under the last surface that covers the whole output shows, as salsa frame composes it: not
   * the surfaces placed before it, and not the black, which is cleared only `always` then. */
  #compose(
    out: Texture,
    always: boolean,
    draw: (s: Placed, w: number, h: number, x: number, y: number) => void,
  ): void {
    const gl = this.#gl;
    const order = [...this.#surfaces.values()]
      .filter((s) => s.place !== null)
      .sort((a, b) => a.place![2] - b.place![2]);
    const covering = order.findLastIndex(
      (s) => s.place![0] === 0 && s.place![1] === 0 && s.width >= out.width && s.height >= out.height,
    );
    if (covering < 0 || always) {
      gl.clearColor(0, 0, 0, 1);
      gl.clear(gl.COLOR_BUFFER_BIT);
    }
    for (const s of order.slice(Math.max(0, covering))) {
      const [x, y] = s.place!;
      // Clipped to the output, so that no blit reaches outside a framebuffer.
      const w = Math.min(s.width, out.width - x);
      const h = Math.min(s.height, out.height - y);
      if (w > 0 && h > 0) draw(s, w, h, x, y);
    }
  }

  /** An RGBA8 texture, opaque black. */
  #texture(width: number, height: number): Texture {
    const gl = this.#gl;
    const tex = gl.createTexture();
    gl.bindTexture(gl.TEXTURE_2D, tex);
    gl.texStorage2D(gl.TEXTURE_2D, 1, gl.RGBA8, width, height);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    gl.bindTexture(gl.TEXTURE_2D, null);
    const t = { tex, width, height };
    this.#bind(gl.DRAW_FRAMEBUFFER, this.#draw, t);
    gl.clearColor(0, 0, 0, 1);
    gl.clear(gl.COLOR_BUFFER_BIT);
    return t;
  }

  /** The scratch texture, at least `w` × `h`. */
  #scratchOf(w: number, h: number): Texture {
    const s = this.#scratch;
    if (s !== null && s.width >= w && s.height >= h) return s;
    if (s !== null) this.#gl.deleteTexture(s.tex);
    this.#scratch = this.#texture(Math.max(w, s?.width ?? 0), Math.max(h, s?.height ?? 0));
    return this.#scratch;
  }

  #bind(target: GLenum, fb: WebGLFramebuffer, t: Texture): void {
    const gl = this.#gl;
    gl.bindFramebuffer(target, fb);
    gl.framebufferTexture2D(target, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, t.tex, 0);
  }

  /** `rect` of `from` to each (x, y) of `to`, pixel for pixel: the framebuffers bound once. */
  #blit(from: Texture, [sx, sy, w, h]: Rect, to: Texture, points: [number, number][]): void {
    const gl = this.#gl;
    this.#bind(gl.READ_FRAMEBUFFER, this.#read, from);
    this.#bind(gl.DRAW_FRAMEBUFFER, this.#draw, to);
    for (const [x, y] of points) {
      gl.blitFramebuffer(sx, sy, sx + w, sy + h, x, y, x + w, y + h, gl.COLOR_BUFFER_BIT, gl.NEAREST);
    }
  }

  /** The unpack state as made: no row length and nothing skipped. */
  #resetUnpack(): void {
    const gl = this.#gl;
    gl.pixelStorei(gl.UNPACK_ROW_LENGTH, 0);
    gl.pixelStorei(gl.UNPACK_SKIP_PIXELS, 0);
    gl.pixelStorei(gl.UNPACK_SKIP_ROWS, 0);
  }
}

// A terminal that draws only when its picture changes. ghostty-web 0.4's terminal calls its
// renderer every animation frame, and the renderer draws something each time: the cursor (its
// whole row, when the cursor blinks) and the scrollbar's strip. A canvas that is drawn on is
// composited and presented again, so a terminal nobody typed at cost a browser the work of a new
// frame sixty times a second, and a key's echo waited behind those frames.
//
// `installStillRender` wraps the renderer's `render` with a look at everything a frame is drawn
// from: the emulator's dirty state, the cursor's place and its blink phase, the place in the
// scrollback, the scrollbar's opacity, the canvas's size, and whether the selection, the link
// under the pointer or the renderer's own settings changed since the last draw. A call that would
// draw the picture already shown returns without drawing. A forced render (a resize, a new theme,
// a blinking text's phase) always draws.
//
// A terminal that is drawn only when a frame is asked for (terminal-session.ts takes ghostty-web's
// render loop over, emulator.ts's `ownRenderLoop`) gives `due`: it is called when ghostty-web's
// own state changes with no call of the session's (the selection, the link under the pointer, the
// cursor's blink, which the renderer's timer flips), so that the session asks for a frame. Such a
// terminal's cursor can be held steady too (`steady`): shown, and not blinking, while output
// comes, as a desktop's terminal holds its cursor while a person types.

import type { CanvasRenderer } from 'ghostty-web';

/** The emulator's screen, as the renderer reads it (ghostty-web's `IRenderable`, and the
 * `update()` of its WASM terminal, which says whether any row changed: 0 is none). */
export interface StillBuffer {
  getCursor(): { x: number; y: number; visible: boolean };
  update?(): number;
}

/** What a frame was drawn from, besides the emulator's rows. */
type Drawn = readonly [buffer: StillBuffer, x: number, y: number, visible: boolean, blink: boolean, scrolled: number, scrollbar: number, width: number, height: number];

/** What `installStillRender` reaches of ghostty-web's renderer. */
interface RendererInternals {
  render(buffer: StillBuffer, forceAll?: boolean, scrolled?: number, provider?: unknown, scrollbarOpacity?: number): void;
  cursorVisible: boolean;
  canvas: { width: number; height: number };
  selectionManager?: { requestRender(): void };
}

/** The renderer's methods that change how the same screen is drawn, as Salsa's builds have them
 * (they leave the font's and the cursor's setters out): the next render draws. */
const SETTERS = ['setTheme', 'resize', 'clear', 'setHoveredHyperlinkId', 'setHoveredLinkRange'] as const;

/**
 * Makes an opened terminal's `renderer` leave the canvas alone when a render would draw the
 * picture it already shows. Install it before `installTextBlink`, whose forced renders then pass
 * through it. `due` is called when ghostty-web's own state changed and a frame is due (above).
 * Returns the cursor's hold: called with `ms`, it shows the cursor now and keeps its blink from
 * hiding it for that long (nothing without `due`).
 */
export function installStillRender(renderer: CanvasRenderer, due?: () => void): (ms: number) => void {
  const r = renderer as unknown as RendererInternals & Record<(typeof SETTERS)[number], (...args: unknown[]) => unknown>;
  const selection = r.selectionManager;
  const gone = (what: string): never => {
    throw new Error(`ghostty-web: CanvasRenderer.${what} is gone`);
  };
  if (typeof r.render !== 'function' || typeof r.cursorVisible !== 'boolean' || typeof r.canvas !== 'object' || typeof selection?.requestRender !== 'function') {
    return gone('render, cursorVisible, canvas or selectionManager');
  }
  const render = r.render.bind(r);
  let last: Drawn | null = null;
  const stale = (): void => {
    last = null;
    due?.();
  };
  // ghostty-web's selection calls this, which does nothing, at each change of what is selected.
  selection.requestRender = stale;
  for (const name of SETTERS) {
    const set = r[name];
    if (typeof set !== 'function') gone(name);
    // The pointer's moves set the link under it again and again: only a new value is a change.
    let given: string | undefined;
    r[name] = (...args: unknown[]) => {
      const result = set.apply(r, args);
      const now = name.startsWith('setHovered') ? JSON.stringify(args) : undefined;
      if (now === undefined || now !== given) stale();
      given = now;
      return result;
    };
  }
  let steady = (_ms: number): void => {};
  if (due !== undefined) {
    // The cursor's blink is the renderer's own timer's, which writes the opposite of what it
    // reads: its flip asks for the frame that draws it, and one that would hide a cursor held
    // steady is left out, so the timer tries again at its next turn.
    let shown = r.cursorVisible;
    let steadyUntil = 0;
    const show = (next: boolean): void => {
      if (next === shown || (!next && performance.now() < steadyUntil)) return;
      shown = next;
      due();
    };
    Object.defineProperty(r, 'cursorVisible', { configurable: true, enumerable: true, get: () => shown, set: show });
    steady = (ms) => {
      steadyUntil = performance.now() + ms;
      show(true);
    };
  }
  r.render = (buffer, forceAll, scrolled = 0, provider, scrollbarOpacity = 1) => {
    // The emulator's rows first: `update()` also brings the cursor up to date.
    const dirty = buffer.update === undefined || buffer.update() !== 0;
    const cursor = buffer.getCursor();
    const now: Drawn = [buffer, cursor.x, cursor.y, Boolean(cursor.visible), r.cursorVisible, scrolled, scrollbarOpacity, r.canvas.width, r.canvas.height];
    const was = last;
    if (forceAll !== true && !dirty && was !== null && now.every((v, i) => v === was[i])) return;
    render(buffer, forceAll, scrolled, provider, scrollbarOpacity);
    // The render may have changed the canvas's size (the renderer's own `resize`, which is a
    // setter here: `last` is written after it).
    last = [buffer, now[1], now[2], now[3], now[4], scrolled, scrollbarOpacity, r.canvas.width, r.canvas.height];
  };
  return steady;
}

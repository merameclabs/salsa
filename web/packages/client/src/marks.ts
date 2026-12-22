// An agent's marks over a watched desktop: what `annotate` drew, from
// the newest `Marks`, over the shown canvas and never in its pixels.
//
// - The layer covers the canvas's box exactly (as the remote pointer's does) and clips to it, so a
//   mark is inside the desktop only, never over the page's own controls. Each mark is placed in
//   percent of the screen the server sent, so it follows any zoom or resize of the canvas.
// - Each is plainly the agent's: one style (the `--salsa-agent-mark` colour), an "Agent" badge,
//   and a note's text under "In the agent's words", set as text: nothing the agent wrote is markup.
// - A mark's card (badge, label, words, X) is placed beside it and always inside the layer, at any
//   shown scale (`cardAt`); one too tall for a small view scrolls.
// - The layer takes no pointer events; a mark's X does, and dismisses it on this view alone. A
//   dismissed mark stays dismissed while the server still sends its id. The layer comes before
//   the desktop's keyboard input, so Tab reaches the X's on the way to the desktop (the desktop's
//   own focusing goes past them, to its input: desktop.ts). The focus never drops to the page's
//   body: an X that had it keeps it through a redraw while its mark is shown, and once its mark is
//   gone (dismissed, cleared, its time ended) the view's `back` takes it.

import type { Marks } from './swp/index.ts';

/** The marks' style, adopted by the document or shadow root the layer is in: an embedder's
 * viewer draws them as Salsa's page does. */
const CSS = `.marks-layer{position:absolute;overflow:hidden;pointer-events:none;z-index:2;--m:var(--salsa-agent-mark,#7c3aed);font:13px/1.35 system-ui,sans-serif}
.mark{position:absolute;box-sizing:border-box}
.mark-box,.mark-circle{border:3px solid var(--m)}
.mark-circle{border-radius:50%}
.mark-point::before{content:"";position:absolute;left:-9px;top:-9px;width:12px;height:12px;border:3px solid var(--m);border-radius:50%}
.mark-card{position:absolute;box-sizing:border-box;display:flex;flex-wrap:wrap;align-items:center;gap:2px 6px;width:max-content;overflow:auto;padding:3px 4px 3px 6px;border-radius:6px;background:#2e1065;color:#fff;pointer-events:none}
.mark-badge{font-weight:600;padding:0 5px;border-radius:4px;background:var(--m)}
.mark-words-label{flex-basis:100%;order:1;font-size:11px;color:#ddd6fe}
.mark-text{flex-basis:100%;order:2;margin:0;white-space:pre-wrap;overflow-wrap:anywhere}
.mark-close{order:0;margin-left:auto;min-width:24px;min-height:24px;border:0;padding:0 5px;font:inherit;color:inherit;background:none;cursor:pointer;pointer-events:auto}`;
let sheet: CSSStyleSheet | null = null;

/** Adopts the marks' style in `node`'s document or shadow root, once. */
function adopt(node: Node): void {
  const root = node.getRootNode() as Document | ShadowRoot;
  if (!('adoptedStyleSheets' in root)) return;
  if (sheet === null) {
    sheet = new CSSStyleSheet();
    sheet.replaceSync(CSS);
  }
  if (!root.adoptedStyleSheets.includes(sheet)) root.adoptedStyleSheets = [...root.adoptedStyleSheets, sheet];
}

/** Where a mark's card goes, as its left and top in a layer of `w` × `h` CSS px, for a mark at
 * `rect` there (a point's and a note's 0 × 0) and a card of `cw` × `ch`: below and right of a
 * point (left of it, or above it, where that doesn't fit), above a box or a circle (else below
 * it), and always inside the layer, 4 px from its edges, as far as the card fits at all. */
export function cardAt(w: number, h: number, [x = 0, y = 0, rw = 0, rh = 0]: number[], cw: number, ch: number): [number, number] {
  const fit = (v: number, c: number, of: number) => Math.max(4, Math.min(v, of - 4 - c));
  if (rw === 0) return [fit(x + 10 + cw <= w - 4 ? x + 10 : x - 10 - cw, cw, w), fit(y + 10 + ch <= h - 4 ? y + 10 : y - 10 - ch, ch, h)];
  return [fit(x, cw, w), fit(y - 4 - ch >= 4 ? y - 4 - ch : y + rh + 4, ch, h)];
}

/** Text in a new element of `tag` with `cls`, in `parent`. */
function el(parent: HTMLElement, tag: string, cls: string, text?: string): HTMLElement {
  const e = document.createElement(tag);
  e.className = cls;
  if (text !== undefined) e.textContent = text;
  parent.append(e);
  return e;
}

export class MarksLayer {
  readonly #layer: HTMLDivElement;
  #marks: Marks | null = null;
  /** The marks drawn, as JSON: a session's state comes anew at each change of it, the same marks
   * too. */
  #drawn = 'null';
  /** The shown canvas the marks are over, and its box as last placed: the view places it at every
   * frame, and the cards are placed again only when it moved or the marks were drawn again. */
  #over: HTMLElement | null = null;
  #placed = '';
  /** The ids a person dismissed on this view. */
  readonly #dismissed = new Set<number>();

  /** Takes the focus from an X whose mark has gone: given the X now in its place (the next mark's,
   * else the last one's), or none. */
  readonly #back: (next: HTMLElement | null) => void;

  /** A layer in `root`, empty: first in it, ahead of the desktop's keyboard input. */
  constructor(root: HTMLElement, back: (next: HTMLElement | null) => void) {
    this.#back = back;
    this.#layer = document.createElement('div');
    this.#layer.className = 'marks-layer';
    this.#layer.dataset['testid'] = 'agent-marks';
    this.#layer.setAttribute('role', 'group');
    this.#layer.setAttribute('aria-label', "The agent's marks");
    this.#layer.hidden = true;
    root.prepend(this.#layer);
  }

  /** The newest `Marks`, or none: they are drawn over `over`, the shown canvas. */
  show(marks: Marks | null, over: HTMLElement): void {
    const json = JSON.stringify(marks);
    if (json === this.#drawn) return;
    this.#drawn = json;
    this.#marks = marks;
    adopt(this.#layer);
    // A dismissed id no longer sent won't come again: forget it.
    for (const id of this.#dismissed) if (!marks?.ids.includes(id)) this.#dismissed.delete(id);
    this.#over = over;
    this.#draw();
  }

  /** Covers `over`'s box, and places the cards in it: at a change of its size or place. */
  place(over: HTMLElement): void {
    this.#over = over;
    const [w, h] = [over.offsetWidth, over.offsetHeight];
    const box = [over.offsetLeft, over.offsetTop, w, h];
    if (box.join() === this.#placed) return;
    this.#placed = box.join();
    const [left, top] = box.map((v) => `${v}px`);
    Object.assign(this.#layer.style, { left, top, width: `${w}px`, height: `${h}px` });
    const m = this.#marks;
    if (m === null || this.#layer.hidden) return;
    const [sw = 1, sh = 1] = m.screen;
    for (const mark of this.#layer.children as HTMLCollectionOf<HTMLElement>) {
      const i = m.ids.indexOf(Number(mark.dataset['id']));
      const card = mark.lastElementChild as HTMLElement;
      card.style.maxWidth = `min(18rem, ${w - 8}px)`;
      card.style.maxHeight = `${h - 8}px`;
      const rect = m.rects.slice(4 * i, 4 * i + 4).map((v, j) => (v * (j % 2 === 0 ? w / sw : h / sh)));
      const [left, top] = cardAt(w, h, rect, card.offsetWidth, card.offsetHeight);
      // The card's place is in the mark's own box, inside its border.
      card.style.left = `${left - rect[0]! - mark.clientLeft}px`;
      card.style.top = `${top - rect[1]! - mark.clientTop}px`;
      // Only a card too tall for the view takes the pointer: to scroll it.
      card.style.pointerEvents = card.scrollHeight > card.clientHeight ? 'auto' : '';
    }
  }

  /** The id of the mark whose X has the focus, if one has. */
  #focused(): number | null {
    const active = (this.#layer.getRootNode() as Document | ShadowRoot).activeElement;
    if (active === null || !this.#layer.contains(active)) return null;
    return Number(active.closest<HTMLElement>('.mark')?.dataset['id']);
  }

  /** Draws the marks anew; the focus stays with the X of `focused` (the mark whose X had it), or
   * goes to `back` once that mark is gone. */
  #draw(focused = this.#focused()): void {
    const m = this.#marks;
    const at = focused === null ? -1 : [...this.#layer.children].findIndex((e) => (e as HTMLElement).dataset['id'] === String(focused));
    this.#placed = '';
    this.#layer.replaceChildren();
    const ids = m?.ids.filter((id) => !this.#dismissed.has(id)) ?? [];
    this.#layer.hidden = ids.length === 0;
    if (m !== null) this.#build(m);
    if (focused === null) return;
    const closes = [...this.#layer.querySelectorAll<HTMLElement>('.mark-close')];
    const kept = this.#layer.querySelector<HTMLElement>(`.mark[data-id="${focused}"] .mark-close`);
    if (kept !== null) kept.focus({ preventScroll: true });
    else this.#back(closes[Math.min(Math.max(at, 0), closes.length - 1)] ?? null);
  }

  #build(m: Marks): void {
    const [w = 1, h = 1] = m.screen;
    const pct = (v: number, of: number) => `${(100 * v) / of}%`;
    m.ids.forEach((id, i) => {
      if (this.#dismissed.has(id)) return;
      const kind = m.kinds[i]!;
      const [x = 0, y = 0, rw = 0, rh = 0] = m.rects.slice(4 * i, 4 * i + 4);
      const mark = el(this.#layer, 'div', `mark mark-${kind}`);
      mark.dataset['testid'] = 'agent-mark';
      mark.dataset['kind'] = kind;
      mark.dataset['id'] = String(id);
      mark.setAttribute('role', 'note');
      const st = mark.style;
      st.left = pct(x, w);
      st.top = pct(y, h);
      if (rw > 0) {
        st.width = pct(rw, w);
        st.height = pct(rh, h);
      }
      const card = el(mark, 'div', 'mark-card');
      el(card, 'span', 'mark-badge', 'Agent');
      const label = m.labels[i]!;
      if (label !== '') el(card, 'span', 'mark-label', label);
      const text = m.texts[i]!;
      if (text !== '') {
        el(card, 'span', 'mark-words-label', "In the agent's words");
        el(card, 'p', 'mark-text', text);
      }
      const close = el(card, 'button', 'mark-close', '×') as HTMLButtonElement;
      close.type = 'button';
      // Named for its mark: by its label, else its words' start.
      const name = label !== '' ? label : text.length > 40 ? `${text.slice(0, 40)}…` : text;
      close.setAttribute('aria-label', `Dismiss the agent's mark${name !== '' ? `: ${name}` : ''}`);
      close.addEventListener('click', () => {
        this.#dismissed.add(id);
        // The focus is the X's, even where a click doesn't focus a button (Safari).
        this.#draw(id);
      });
    });
    if (this.#over !== null) this.place(this.#over);
  }
}

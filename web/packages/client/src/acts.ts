// What a watched agent just did, from each `Act`, over the shown canvas as
// its pointer is, and never in its pixels.
//
// - A ripple where a click lands, saying its button and count; a press or a release; a drag's
//   path; a scroll's direction; and a chip at the foot for the keyboard: a key or a chord by its
//   name (`Ctrl+S`), typed text as how many characters (the agent's text is never sent), a secret
//   as "typed a secret". Each fades in about a second.
// - Follow along's target: a dashed ring where the agent's next pointer action will act, which
//   it shows ahead of the action (the view glides the agent's pointer there meanwhile).
// - The layer covers the canvas's box and clips to it, each point placed in percent of the
//   desktop, so it follows any zoom. It takes no pointer events, and is hidden from assistive
//   technology: the agent panel's steps say what the agent did, in words.

import type { Act } from './swp/index.ts';

const CSS = `.acts-layer{position:absolute;overflow:hidden;pointer-events:none;z-index:2;font:600 13px system-ui,sans-serif;--a:var(--salsa-agent-mark,#7c3aed)}
.act{position:absolute;animation:act-fade 1.2s forwards}
.act-ring{position:absolute;left:-18px;top:-18px;width:30px;height:30px;border:3px solid var(--a);border-radius:50%;animation:act-ripple 1.2s forwards}
.act-target .act-ring{border-style:dashed;animation:none}
.act-label{position:absolute;left:14px;top:16px;width:max-content;padding:2px 8px;border-radius:6px;background:#2e1065;color:#fff}
.act-keys{position:absolute;left:0;right:0;bottom:10px;display:flex;flex-direction:column;align-items:center;gap:4px}
.act-keys .act-label{position:static;animation:act-fade 1.2s forwards}
.act-path{position:absolute;inset:0;width:100%;height:100%;fill:none;stroke:var(--a);stroke-width:3;vector-effect:non-scaling-stroke}
@keyframes act-fade{60%{opacity:1}to{opacity:0}}
@keyframes act-ripple{0%{transform:scale(.4)}}`;
let sheet: CSSStyleSheet | null = null;

const BUTTON: Record<number, string> = { 2: 'Middle ', 4: 'Right ' };

/** What an act's label or chip says: null for one with none (a target). */
export function actWords(act: Act): string | null {
  const { kind, count = 1, dx, dy } = act;
  const n = (word: string) => `typed ${count} ${word}${count === 1 ? '' : 's'}`;
  switch (kind) {
    case 'click':
    case 'down':
    case 'up': {
      const what = kind === 'down' ? 'press' : kind === 'up' ? 'release' : (['click', 'double-click', 'triple-click'][count - 1] ?? `click ×${count}`);
      const words = (BUTTON[act.button ?? 1] ?? '') + what;
      return words[0]!.toUpperCase() + words.slice(1);
    }
    case 'drag':
      return 'Drag';
    case 'scroll':
      return `Scroll ${dy === undefined ? '' : dy < 0 ? '↑' : '↓'}${dx === undefined ? '' : dx < 0 ? '←' : '→'}`;
    case 'key':
      return act.keys ?? '';
    case 'key_down':
    case 'key_up':
      return `${act.keys} ${kind.slice(4)}`;
    case 'type':
      return n('character');
    case 'type_secret':
      return 'typed a secret';
    default:
      return null;
  }
}

/** A new element of `tag` with `cls` (and `text`), in `parent`. */
function el(parent: Element, cls: string, text?: string | null, tag = 'div'): Element {
  const e = tag === 'div' ? document.createElement(tag) : document.createElementNS('http://www.w3.org/2000/svg', tag);
  e.setAttribute('class', cls);
  if (text != null) e.textContent = text;
  parent.append(e);
  return e;
}

export class ActsLayer {
  readonly #layer: HTMLElement;
  readonly #keys: Element;

  /** A layer in `root`, empty. */
  constructor(root: HTMLElement) {
    this.#layer = el(root, 'acts-layer') as HTMLElement;
    this.#layer.dataset['testid'] = 'agent-acts';
    this.#layer.setAttribute('aria-hidden', 'true');
    this.#keys = el(this.#layer, 'act-keys');
  }

  /** Shows `act` over `over`, the shown canvas of a desktop of `surface`'s size, for a while. */
  show(act: Act, [w, h]: readonly [number, number], over: HTMLElement): void {
    const root = this.#layer.getRootNode() as Document | ShadowRoot;
    if ('adoptedStyleSheets' in root && !root.adoptedStyleSheets.includes((sheet ??= new CSSStyleSheet()))) {
      sheet.replaceSync(CSS);
      root.adoptedStyleSheets = [...root.adoptedStyleSheets, sheet];
    }
    Object.assign(this.#layer.style, { left: `${over.offsetLeft}px`, top: `${over.offsetTop}px`, width: `${over.offsetWidth}px`, height: `${over.offsetHeight}px` });
    const words = actWords(act);
    const { kind, path } = act;
    const [x, y] = path?.slice(-2) ?? [act.x, act.y];
    let shown: Element;
    if (x === undefined || y === undefined) {
      shown = el(this.#keys, 'act-label', words);
    } else {
      shown = el(this.#layer, `act act-${kind}`);
      (shown as HTMLElement).style.cssText = `left:${(100 * x) / w}%;top:${(100 * y) / h}%`;
      if (path === undefined) el(shown, 'act-ring');
      if (words !== null) el(shown, 'act-label', words);
      if (path !== undefined) {
        const svg = el(this.#layer, 'act act-path', null, 'svg');
        svg.setAttribute('viewBox', `0 0 ${w} ${h}`);
        svg.setAttribute('preserveAspectRatio', 'none');
        el(svg, '', null, 'polyline').setAttribute('points', path.join(' '));
        setTimeout(() => svg.remove(), 1200);
      }
    }
    shown.setAttribute('data-testid', 'agent-act');
    shown.setAttribute('data-kind', kind);
    setTimeout(() => shown.remove(), 1200);
  }
}

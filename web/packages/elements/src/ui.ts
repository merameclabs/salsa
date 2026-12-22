// What the elements with text and controls of their own share:
// `<salsa-targets>`, `<salsa-recordings>`, `<salsa-confirmations>` and `<salsa-agent>`.
//
// - **Their look** is the host's: their text inherits the page's font and colour, and the rest
//   (borders, buttons, muted text, spacing) reads Salsa's design tokens, the `--salsa-color-*`,
//   `--salsa-font-size-1`, `--salsa-space-*` and `--salsa-radius` custom properties, each with
//   Salsa's own value when the host sets none. The look is Salsa's: a raised
//   surface for buttons, cards and tables, a sunken one for fields, light lines between rows. The
//   two tokens that look added fall back to the ones a host may already set: a field's background
//   is `--salsa-color-sunken`, else `--salsa-color-bg`; a line `--salsa-color-border-subtle`, else
//   `--salsa-color-border`. The embedder's guide lists each
//   (`checks/embed/theme.py`). Their markup is in an open shadow root, its pieces named by `part`.
// - **Their words** are English by default, and each is a member of the element's `messages`,
//   which a host sets (all of them or some) to say them in its own words or language.
// - **Their data** comes from host functions (`source`, `decide`…), so that the host's backend stays
//   the only caller of Salsa's API: an element never calls Salsa itself. A function's rejection is
//   shown as its `message`, with Retry.
// - **Test ids:** each piece a host's tests look for has a `data-testid` beginning `salsa-`, as the
//   package's README lists.

/** A function's failure, in words: its `message`, else what it is. */
export function failureText(error: unknown): string {
  if (error instanceof Error && error.message !== '') return error.message;
  if (typeof error === 'string' && error !== '') return error;
  return 'It failed.';
}

/** A property that takes a function or null: any other `value` is the library's `TypeError`,
 * which names the property.
 * @internal */
export function callable(value: unknown, name: string): void {
  if (value !== null && typeof value !== 'function') throw new TypeError(`${name} is a function or null`);
}

/** The style the list elements' shadow roots adopt, made once. */
let sheet: CSSStyleSheet | null = null;
export function uiStyle(): CSSStyleSheet {
  if (sheet !== null) return sheet;
  sheet = new CSSStyleSheet();
  sheet.replaceSync(`
:host { display: block; --_line: var(--salsa-color-border-subtle, var(--salsa-color-border, #e2e2e6)); --_sunken: var(--salsa-color-sunken, var(--salsa-color-bg, #f0f0f2)); }
:host([hidden]) { display: none; }
* { box-sizing: border-box; }
[hidden] { display: none !important; }
:focus-visible { outline: 2px solid var(--salsa-color-focus, #1d4ed8); outline-offset: 2px; }
a { color: var(--salsa-color-accent, #b23c0b); text-decoration: none; text-underline-offset: 0.15em; }
a:hover, p a { text-decoration: underline; }
p { margin: 0 0 var(--salsa-space-4, 1rem); }
.muted { color: var(--salsa-color-text-muted, #52525b); }
.small { font-size: var(--salsa-font-size-1, 0.875rem); }
button, .button {
  display: inline-flex; align-items: center; justify-content: center; gap: var(--salsa-space-2, 0.5rem);
  min-height: 2.25rem; padding: var(--salsa-space-1, 0.25rem) var(--salsa-space-3, 0.75rem);
  border: 1px solid var(--salsa-color-border, #71717a); border-radius: var(--salsa-radius, 0.375rem);
  background: var(--salsa-color-surface, #ffffff); color: var(--salsa-color-text, #18181b);
  font: inherit; font-size: var(--salsa-font-size-1, 0.875rem); font-weight: 500; text-decoration: none; cursor: pointer;
}
button:hover, .button:hover { background: var(--_sunken); text-decoration: none; }
button.primary {
  border-color: var(--salsa-color-accent, #b23c0b); background: var(--salsa-color-accent, #b23c0b);
  color: var(--salsa-color-accent-text, #ffffff);
}
button:disabled, button[aria-disabled="true"] { cursor: not-allowed; opacity: 0.55; }
label { display: grid; gap: var(--salsa-space-1, 0.25rem); max-width: 32rem; font-size: var(--salsa-font-size-1, 0.875rem); font-weight: 600; }
input, select, textarea {
  min-height: 2.25rem; padding: var(--salsa-space-1, 0.25rem) var(--salsa-space-3, 0.75rem);
  border: 1px solid var(--salsa-color-border, #71717a); border-radius: var(--salsa-radius, 0.375rem);
  background: var(--_sunken); color: var(--salsa-color-text, #18181b); font: inherit; font-weight: normal;
}
textarea { padding-block: var(--salsa-space-2, 0.5rem); resize: vertical; }
[aria-invalid="true"] { border: 2px solid var(--salsa-color-danger, #b91c1c); }
.field-error { color: var(--salsa-color-danger, #b91c1c); font-size: var(--salsa-font-size-1, 0.875rem); font-weight: normal; }
.error {
  display: grid; justify-items: start; gap: var(--salsa-space-3, 0.75rem); margin-bottom: var(--salsa-space-4, 1rem);
  padding: var(--salsa-space-3, 0.75rem) var(--salsa-space-4, 1rem); border: 1px solid var(--salsa-color-danger, #b91c1c); border-radius: var(--salsa-radius, 0.375rem);
}
.error p { margin: 0; }
.search { margin-bottom: var(--salsa-space-4, 1rem); }
.row { display: flex; flex-wrap: wrap; align-items: center; gap: var(--salsa-space-2, 0.5rem); }
.table { max-width: 100%; overflow-x: auto; margin-bottom: var(--salsa-space-4, 1rem); border: 1px solid var(--_line);
  border-radius: var(--salsa-radius, 0.375rem); background: var(--salsa-color-surface, #ffffff); }
table { width: 100%; border-collapse: collapse; font-size: var(--salsa-font-size-1, 0.875rem); font-variant-numeric: tabular-nums; }
caption { padding: var(--salsa-space-3, 0.75rem) var(--salsa-space-4, 1rem); font-size: 1rem; font-weight: 600; text-align: start; }
th, td {
  padding: var(--salsa-space-2, 0.5rem) var(--salsa-space-4, 1rem); border-top: 1px solid var(--_line);
  text-align: start; vertical-align: middle; white-space: nowrap;
}
thead th { background: var(--_sunken); color: var(--salsa-color-text-muted, #52525b); font-weight: 600; }
tbody th { font-weight: 600; }
ul.cards, ol.cards { display: grid; gap: var(--salsa-space-3, 0.75rem); margin: 0 0 var(--salsa-space-4, 1rem); padding: 0; list-style: none; }
.card {
  display: grid; gap: var(--salsa-space-2, 0.5rem); padding: var(--salsa-space-3, 0.75rem) var(--salsa-space-4, 1rem);
  border: 1px solid var(--_line); border-radius: var(--salsa-radius, 0.375rem);
  background: var(--salsa-color-surface, #ffffff); overflow-wrap: anywhere;
}
.card p { margin: 0; }
.pill { display: inline-flex; align-items: center; gap: var(--salsa-space-2, 0.5rem); padding: 0.125rem var(--salsa-space-2, 0.5rem); border-radius: 999px;
  background: var(--_sunken); color: var(--salsa-color-text-muted, #52525b); font-size: 0.8125rem; font-weight: 500; line-height: 1.25; }
.pill::before { content: ""; width: 0.5rem; height: 0.5rem; border-radius: 50%; background: currentColor; }
[data-tone="success"] { background: var(--salsa-color-success-subtle, #dff5e6); color: var(--salsa-color-success, #126b34); }
[data-tone="warning"] { background: var(--salsa-color-warning-subtle, #fdf0cf); color: var(--salsa-color-warning, #9a5b00); }
[data-tone="danger"] { background: var(--salsa-color-danger-subtle, #fde8e8); color: var(--salsa-color-danger, #b91c1c); }
[data-tone="info"] { background: var(--salsa-color-info-subtle, #e2ebfd); color: var(--salsa-color-info, #1d4ed8); }
pre { margin: 0; white-space: pre-wrap; overflow-wrap: anywhere; font-family: var(--salsa-font-family-mono, ui-monospace, monospace); font-size: var(--salsa-font-size-1, 0.875rem); }
svg { flex: none; fill: none; stroke: currentColor; stroke-width: 2; stroke-linecap: round; stroke-linejoin: round; }
`);
  return sheet;
}

/** `tag` with `props` (its properties, `testid` as `data-testid`, `part` as `part`) and children. */
export function h<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  props: Partial<Omit<HTMLElementTagNameMap[K], 'part' | 'style'>> & { testid?: string; part?: string; [attr: `aria-${string}`]: string } = {},
  ...children: Array<Node | string | null | undefined | false>
): HTMLElementTagNameMap[K] {
  const element = document.createElement(tag);
  for (const [name, value] of Object.entries(props)) {
    if (value === undefined) continue;
    if (name === 'testid') element.dataset['testid'] = String(value);
    else if (name === 'part' || name.startsWith('aria-')) element.setAttribute(name, String(value));
    else (element as unknown as Record<string, unknown>)[name] = value;
  }
  for (const child of children) {
    if (child === null || child === undefined || child === false) continue;
    element.append(child);
  }
  return element;
}

const SVG = 'http://www.w3.org/2000/svg';

/** An icon (icons.ts: one path's `d`) as inline SVG, in the text's colour and at its size: it
 * stands beside a name, so a screen reader skips it. */
export function draw(d: string): SVGSVGElement {
  const svg = document.createElementNS(SVG, 'svg');
  svg.setAttribute('viewBox', '0 0 24 24');
  svg.setAttribute('aria-hidden', 'true');
  const path = document.createElementNS(SVG, 'path');
  path.setAttribute('d', d);
  svg.append(path);
  return svg;
}

/** A shadow root for a list element: open, with `delegatesFocus` (focusing the element focuses its
 * first control), and the shared style. */
export function uiRoot(host: HTMLElement): ShadowRoot {
  const root = host.attachShadow({ mode: 'open', delegatesFocus: true });
  root.adoptedStyleSheets = [uiStyle()];
  return root;
}

/** Makes `parent`'s children `nodes`, in order, those that are null left out, moving as few as it
 * can: a node that stays is moved only when the order changed around it, and never the one that has
 * the focus (or holds it), so that the focus stays where it is. A piece that doesn't show isn't in
 * the tree at all. (A node moved in the DOM loses the focus, as one removed does.) */
export function arrange(parent: Element | ShadowRoot, nodes: ReadonlyArray<Element | null | false>): void {
  const wanted = nodes.filter((n): n is Element => n !== null && n !== false);
  const place = new Map(wanted.map((node, i) => [node, i]));
  for (const child of [...parent.children]) if (!place.has(child)) child.remove();
  const current = [...parent.children];
  const root = parent.getRootNode() as Document | ShadowRoot;
  const active = root.activeElement;
  const pin = active === null ? -1 : current.findIndex((c) => c.contains(active));
  const stay = new Set(staying(current.map((c) => place.get(c)!), pin).map((k) => current[k]!));
  // From the end, each node goes just before the one after it, unless it stays.
  let next: Element | null = null;
  for (let i = wanted.length - 1; i >= 0; i -= 1) {
    const node = wanted[i]!;
    if (!stay.has(node) && (node.parentNode !== parent || node.nextElementSibling !== next)) parent.insertBefore(node, next);
    next = node;
  }
}

/** Which of `order`'s places (the places nodes are wanted at, in the order they are in) can stay
 * where they are: a longest increasing run of them, which has `pin` in it when `pin` isn't -1. */
export function staying(order: readonly number[], pin: number): number[] {
  if (pin < 0 || pin >= order.length) return longestIncreasing(order, order.map((_, k) => k));
  const at = order[pin]!;
  const before = order.map((_, k) => k).filter((k) => k < pin && order[k]! < at);
  const after = order.map((_, k) => k).filter((k) => k > pin && order[k]! > at);
  return [...longestIncreasing(order, before), pin, ...longestIncreasing(order, after)];
}

/** A longest run of `ks` (indexes into `order`, ascending) whose `order` values increase. */
function longestIncreasing(order: readonly number[], ks: readonly number[]): number[] {
  const tails: number[] = []; // tails[l]: the position in ks ending the best run of length l + 1
  const prev: number[] = [];
  ks.forEach((k, j) => {
    let lo = 0;
    let hi = tails.length;
    while (lo < hi) {
      const mid = (lo + hi) >> 1;
      if (order[ks[tails[mid]!]!]! < order[k]!) lo = mid + 1;
      else hi = mid;
    }
    prev[j] = lo > 0 ? tails[lo - 1]! : -1;
    tails[lo] = j;
  });
  const run: number[] = [];
  for (let j = tails.at(-1) ?? -1; j >= 0; j = prev[j]!) run.push(ks[j]!);
  return run.reverse();
}

/**
 * Makes `old` show what `fresh` (made anew from the same builder) shows, keeping `old` and as many of
 * its descendants as it can, so that the focus in it stays: an item read again whose words or links
 * changed (a recording that went from Live to Complete) is updated in place. Attributes are copied;
 * the children are matched by their tag, `part` and test id, in order, each one kept patched and the
 * rest placed by `arrange()`, which doesn't move the node with the focus. A child of `fresh` that
 * nothing matched is taken over with its listeners; so a builder binds its listeners to something
 * the old and fresh nodes share (the item's `Shown`). When the node that had the focus went (a
 * button became a link), the focus goes to the node of `fresh` with its test id.
 */
export function patch(old: Element, fresh: Element): void {
  const root = old.getRootNode() as Document | ShadowRoot;
  const active = root.activeElement;
  const had = active !== null && old.contains(active) ? active : null;
  patchNode(old, fresh);
  if (had === null || (had.isConnected && old.contains(had))) return;
  const id = had.getAttribute('data-testid');
  const again = id === null ? null : [old, ...old.querySelectorAll('[data-testid]')].find((e) => e.getAttribute('data-testid') === id);
  if (again instanceof HTMLElement) again.focus();
}

/** A child's key for `patch()`: which of the old children it may take the place of. */
function keyOf(e: Element): string {
  return `${e.localName}|${e.getAttribute('part') ?? ''}|${e.getAttribute('data-testid') ?? ''}`;
}

function patchNode(old: Element, fresh: Element): void {
  for (const a of [...old.attributes]) if (!fresh.hasAttribute(a.name)) old.removeAttribute(a.name);
  for (const a of [...fresh.attributes]) if (old.getAttribute(a.name) !== a.value) old.setAttribute(a.name, a.value);
  const text = (e: Element) => [...e.childNodes].some((n) => n.nodeType === Node.TEXT_NODE && n.textContent !== '');
  if (old.childElementCount === 0 && fresh.childElementCount === 0) {
    if (old.textContent !== fresh.textContent) old.textContent = fresh.textContent;
    return;
  }
  // Words beside elements: what is in it is put there again (no list element's control has both).
  if (text(old) || text(fresh)) {
    old.replaceChildren(...fresh.childNodes);
    return;
  }
  const pool = new Map<string, Element[]>();
  for (const child of old.children) {
    const key = keyOf(child);
    pool.set(key, [...(pool.get(key) ?? []), child]);
  }
  const nodes = [...fresh.children].map((f) => {
    const match = pool.get(keyOf(f))?.shift();
    if (match === undefined) return f;
    patchNode(match, f);
    return match;
  });
  arrange(old, nodes);
}

/**
 * Runs `draw` (a list element drawing what it read), and when the focus was in `root` and `draw` took
 * the node that had it away or hid it (its item went, or the list did), puts the focus on the first
 * of `fallback(at)` that shows: `at` is the place among `list`'s children of the one that held the
 * focus (-1 when none did). So a keyboard user's focus stays in the element, never on `<body>`.
 */
export function holdFocus(root: ShadowRoot, list: Element, draw: () => void, fallback: (at: number) => ReadonlyArray<Element | null | undefined>): void {
  const had = root.activeElement;
  const at = had === null ? -1 : [...list.children].findIndex((c) => c.contains(had));
  draw();
  if (had === null) return;
  const now = root.activeElement;
  if (now !== null && shows(now)) return;
  const next = fallback(at).find((e): e is HTMLElement => e instanceof HTMLElement && shows(e));
  next?.focus();
}

/** Whether `e` is in the tree and shown (not in a hidden ancestor). */
function shows(e: Element): boolean {
  if (!e.isConnected) return false;
  return typeof e.checkVisibility === 'function' ? e.checkVisibility() : true;
}

/** An item's element in a list element, kept while the item is listed (and patched when what it
 * shows changed), so that a read again keeps the focus on it. */
export interface Shown<Item, E extends Element = HTMLLIElement> {
  /** The item as last read, which its controls act on. */
  item: Item;
  /** What its element was drawn from: read again with something else, it is `patch()`ed. Set it to
   * `''` to have it drawn again (the words changed). */
  drawn: string;
  readonly li: E;
}

/**
 * The elements of `items`, each item's kept from the last read (`rows`, by `key`, which this
 * updates) and patched in place when what it is drawn from (`drawn`) changed, else made by `build`,
 * whose listeners act on `at.item` (the item as last read). A key listed twice (pages that overlap)
 * has an element of its own each time.
 */
export function keep<Item, E extends Element>(
  rows: Map<string, Shown<Item, E>>,
  items: readonly Item[],
  key: (item: Item) => string,
  drawn: (item: Item) => string,
  build: (item: Item, at: { readonly item: Item }) => E,
): Array<Shown<Item, E>> {
  const kept = new Map(rows);
  rows.clear();
  return items.map((item) => {
    const k = key(item);
    const d = drawn(item);
    const twice = rows.has(k);
    const old = twice ? undefined : kept.get(k);
    let row: Shown<Item, E>;
    if (old === undefined) {
      const at: { item: Item; drawn: string; li: E | null } = { item, drawn: d, li: null };
      at.li = build(item, at);
      row = at as Shown<Item, E>;
    } else {
      old.item = item;
      if (old.drawn !== d) {
        patch(old.li, build(item, old));
        old.drawn = d;
      }
      row = old;
    }
    if (!twice) rows.set(k, row);
    return row;
  });
}

/** Marks `button` busy, or not: busy, it keeps the focus, and its handler ignores a press. */
export function busy(button: HTMLButtonElement, on: boolean): void {
  if (on) {
    button.setAttribute('aria-busy', 'true');
    button.setAttribute('aria-disabled', 'true');
  } else {
    button.removeAttribute('aria-busy');
    button.removeAttribute('aria-disabled');
  }
}

/** Whether `button` is busy. */
export function isBusy(button: HTMLButtonElement): boolean {
  return button.getAttribute('aria-busy') === 'true';
}

/** Whether a click on a link should be left to the browser (a new tab, a download). */
export function modified(e: MouseEvent): boolean {
  return e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey;
}

/**
 * A paged list from a host's source: the newest ask wins (an older answer that comes later is
 * dropped, and its request aborted), and Show more keeps the query it was listed with.
 */
export class Pager<Query, Item> {
  state: 'idle' | 'loading' | 'error' | 'ready' = 'idle';
  error = '';
  items: readonly Item[] = [];
  next: string | null = null;
  /** Whether Show more's page is on its way. */
  more = false;
  /** Whether a first page is on its way (a `load()`): Show more waits for it, since its page would
   * follow the list being replaced. */
  reloading = false;
  #query: Query | null = null;
  /** Whether a first page answered: the query may itself be null (`<salsa-recordings>`'s is). */
  #listed = false;
  #ask = 0;
  #abort: AbortController | null = null;

  readonly read: (query: Query, cursor: string | null, signal: AbortSignal) => Promise<{ items: readonly Item[]; next_cursor: string | null }>;
  readonly changed: () => void;

  constructor(
    read: (query: Query, cursor: string | null, signal: AbortSignal) => Promise<{ items: readonly Item[]; next_cursor: string | null }>,
    changed: () => void,
  ) {
    this.read = read;
    this.changed = changed;
  }

  /** The query the shown list answers (null before the first answer). */
  get query(): Query | null {
    return this.#query;
  }

  /** Lists `query` from its first page. A list already shown stays until the answer comes. */
  load(query: Query): void {
    const ask = this.#begin();
    if (this.state !== 'ready') this.state = 'loading';
    this.more = false;
    this.reloading = true;
    this.changed();
    this.read(query, null, this.#abort!.signal).then(
      (page) => {
        if (ask !== this.#ask) return;
        this.reloading = false;
        this.state = 'ready';
        this.#query = query;
        this.#listed = true;
        this.items = page.items;
        this.next = page.next_cursor;
        this.changed();
      },
      (error: unknown) => this.#failed(ask, error),
    );
  }

  /** Adds the next page, of the query the list was made with. Nothing while a first page is on its
   * way (`reloading`): the newer read wins, and a list never mixes the pages of two reads. Returns
   * whether it asked. */
  showMore(): boolean {
    const query = this.#query as Query;
    if (this.state !== 'ready' || this.next === null || this.more || this.reloading || !this.#listed) return false;
    const ask = this.#begin();
    this.more = true;
    this.changed();
    this.read(query, this.next, this.#abort!.signal).then(
      (page) => {
        if (ask !== this.#ask) return;
        this.more = false;
        this.items = [...this.items, ...page.items];
        this.next = page.next_cursor;
        this.changed();
      },
      (error: unknown) => this.#failed(ask, error),
    );
    return true;
  }

  /** Drops what is on its way (the element left the page). */
  stop(): void {
    this.#begin();
    this.#abort = null;
    if (this.state === 'loading') this.state = 'idle';
    this.more = false;
    this.reloading = false;
  }

  #begin(): number {
    this.#abort?.abort();
    this.#abort = new AbortController();
    return ++this.#ask;
  }

  #failed(ask: number, error: unknown): void {
    if (ask !== this.#ask) return;
    this.more = false;
    this.reloading = false;
    this.state = 'error';
    this.error = failureText(error);
    this.changed();
  }
}

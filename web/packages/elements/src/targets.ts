// `<salsa-targets>`: the target picker. The targets a person may
// open, from the host's `source`, searched by name: each change of the search asks again, and an
// older answer that comes later is dropped. Show more follows the source's `next_cursor`, with the
// search it listed with. A live region says how many show. A target is a link when the host gives
// `link`, else a button; either way its activation is the cancelable `salsa-open` event, which the
// host answers (it opens the target in a `<salsa-terminal>` or `<salsa-desktop>`, say). Each shows its
// kind's icon beside its name, its kind and its host. With `tasks`, each has Give a task too, the `salsa-task`
// event, which the host answers with its own task box. Salsa's own app draws its home with it.

import { monitor, squareTerminal } from './icons.ts';
import { Pager, type Shown, arrange, busy, callable, draw, h, holdFocus, isBusy, keep, modified, uiRoot } from './ui.ts';

const piece = (part: string) => ({ part, testid: `salsa-targets-${part}` });

/** A target, as the API's `target_list` gives it. */
export interface TargetItem {
  /** Its name. */
  readonly name: string;
  /** `ssh`, a terminal; `vnc` or `rdp`, a desktop. */
  readonly kind: string;
  /** Its host, shown under its kind in muted text; none (absent or null) for one with no address. */
  readonly host?: string | null;
}

/** A page of targets, as `target_list` answers. */
export interface TargetPage {
  readonly items: readonly TargetItem[];
  /** The cursor of the next page, or null on the last. */
  readonly next_cursor: string | null;
}

/** What `<salsa-targets>` asks its source: the search (`''` for all) and the page's cursor (null for
 * the first). */
export interface TargetQuery {
  readonly q: string;
  readonly cursor: string | null;
}

/** The host's source of targets: its backend's `target_list`. A rejection is shown as its message,
 * with Retry. `signal` aborts an ask the element no longer needs. */
export type TargetSource = (query: TargetQuery, signal: AbortSignal) => Promise<TargetPage>;

/** `<salsa-targets>`'s words. */
export interface TargetsMessages {
  /** The search field's label. */
  readonly search: string;
  /** The list's accessible name. */
  readonly list: string;
  /** The live region's words for `count` targets shown. */
  readonly count: (count: number) => string;
  /** No target at all. */
  readonly empty: string;
  /** No target matches the search `q`. */
  readonly noneMatch: (q: string) => string;
  readonly more: string;
  readonly loading: string;
  readonly retry: string;
  /** A target's kind, in words. */
  readonly kind: (kind: string) => string;
  /** Give a task's words (with `tasks`). */
  readonly task: string;
  /** Give a task's accessible name, for the target `name`. */
  readonly taskLabel: (name: string) => string;
}

// Left out of a build that sets every word itself, Salsa's app's (build.d.ts).
export const TARGETS_MESSAGES: TargetsMessages = typeof __SALSA_ELEMENTS_WORDS__ === 'undefined' || __SALSA_ELEMENTS_WORDS__ ? {
  search: 'Search targets',
  list: 'Targets',
  count: (count) => `${count} ${count === 1 ? 'target' : 'targets'} shown`,
  empty: 'There are no targets to show.',
  noneMatch: (q) => `No target matches “${q}”.`,
  more: 'Show more',
  loading: 'Loading…',
  retry: 'Retry',
  kind: (kind) => kind.toUpperCase(),
  task: 'Give a task',
  taskLabel: (name) => `Give a task on ${name}`,
} : ({} as TargetsMessages);

/** `<salsa-targets>`'s events. */
export interface SalsaTargetsElementEventMap {
  /** A target was activated. Cancelable: `preventDefault()` keeps a link from being followed. */
  'salsa-open': CustomEvent<{ readonly target: TargetItem }>;
  /** The person changed the search (each change): a host may keep it in its URL. */
  'salsa-search': CustomEvent<{ readonly q: string }>;
  /** A target's Give a task was pressed (with `tasks`): the host gives the target to its task box. */
  'salsa-task': CustomEvent<{ readonly target: TargetItem }>;
}

/**
 * `<salsa-targets>`: the targets from `source`, searched. Attributes: `q` (the search; setting it
 * lists again), `no-search` (no search field) and `tasks` (each target has Give a task: the
 * `salsa-task` event). Properties: `source`, `link` and `messages`.
 * Slots: `above` (between the search and the list) and `heading` (the list's heading, beside its
 * count). Focusing the element focuses its search.
 */
export class SalsaTargetsElement extends HTMLElement {
  static get observedAttributes(): string[] {
    return ['q', 'no-search', 'tasks'];
  }

  #source: TargetSource | null = null;
  #link: ((target: TargetItem) => string) | null = null;
  #messages: TargetsMessages = TARGETS_MESSAGES;
  readonly #pager: Pager<string, TargetItem>;
  /** The search the person typed, so that its own attribute change doesn't list again. */
  #typed: string | null = null;
  readonly #label: HTMLSpanElement;
  readonly #search: HTMLInputElement;
  readonly #searchBox: HTMLDivElement;
  readonly #count: HTMLParagraphElement;
  readonly #loading: HTMLParagraphElement;
  readonly #error: HTMLDivElement;
  readonly #errorText: HTMLParagraphElement;
  readonly #retry: HTMLButtonElement;
  readonly #empty: HTMLParagraphElement;
  readonly #list: HTMLUListElement;
  readonly #more: HTMLButtonElement;
  readonly #moreBox: HTMLParagraphElement;
  /** What shows under the count: loading, the error, the list or why it is empty, Show more. */
  readonly #body: HTMLDivElement;
  /** The targets' elements, by name. */
  readonly #targets = new Map<string, Shown<TargetItem>>();
  /** How many showed when Show more was pressed last. */
  #before = 0;
  /** The words they were drawn with. */
  #drawnWith: TargetsMessages | null = null;

  constructor() {
    super();
    const root = uiRoot(this);
    this.#pager = new Pager((q, cursor, signal) => this.#read(q, cursor, signal), () => this.#render());
    this.#label = h('span');
    this.#search = h('input', { type: 'search', ...piece('search') });
    this.#searchBox = h('div', { role: 'search', className: 'search' }, h('label', { part: 'search-label' }, this.#label, this.#search));
    this.#search.addEventListener('input', () => {
      const q = this.#search.value;
      this.#typed = q;
      this.setAttribute('q', q);
      this.#typed = null;
      this.dispatchEvent(new CustomEvent('salsa-search', { detail: { q }, bubbles: true, composed: true }));
      this.#load(q);
    });
    // The count takes the focus when the focused target went and none is left (`#render`).
    this.#count = h('p', { role: 'status', className: 'muted', ...piece('count'), tabIndex: -1 });
    this.#loading = h('p', { role: 'status', className: 'muted', ...piece('loading') });
    this.#errorText = h('p');
    this.#retry = h('button', { type: 'button', testid: 'salsa-targets-retry' });
    this.#retry.addEventListener('click', () => this.refresh());
    this.#error = h('div', { role: 'alert', className: 'error', ...piece('error') }, this.#errorText, this.#retry);
    this.#empty = h('p', { part: 'empty' });
    this.#list = h('ul', { className: 'targets', ...piece('list') });
    this.#more = h('button', { type: 'button', ...piece('more') });
    this.#more.addEventListener('click', () => {
      if (isBusy(this.#more)) return;
      const before = this.#pager.items.length;
      if (this.#pager.showMore()) this.#before = before;
    });
    this.#moreBox = h('p', {}, this.#more);
    const style = new CSSStyleSheet();
    style.replaceSync(`
.targets { display: grid; grid-template-columns: repeat(auto-fill, minmax(14rem, 1fr)); gap: var(--salsa-space-3, 0.75rem);
  margin: 0 0 var(--salsa-space-4, 1rem); padding: 0; list-style: none; }
.item { display: flex; flex-direction: column; min-width: 0; border: 1px solid var(--_line); border-radius: var(--salsa-radius, 0.375rem);
  background: var(--salsa-color-surface, #ffffff); }
.item:hover { border-color: var(--salsa-color-accent, #b23c0b); }
.target { display: flex; align-items: center; gap: var(--salsa-space-3, 0.75rem); width: 100%;
  min-height: 0; padding: var(--salsa-space-3, 0.75rem) var(--salsa-space-4, 1rem); border: 0; border-radius: inherit;
  background: none; color: inherit; font: inherit; font-weight: 500; text-align: start; text-decoration: none; overflow-wrap: anywhere; cursor: pointer; }
.target:hover { background: none; text-decoration: none; }
.target svg { width: 1.25rem; height: 1.25rem; stroke: var(--salsa-color-text-muted, #52525b); }
.words { display: grid; min-width: 0; }
.kind { color: var(--salsa-color-text-muted, #52525b); font-size: var(--salsa-font-size-1, 0.875rem); font-weight: 400; }
.task { align-self: flex-start; min-height: 1.75rem; margin: calc(-1 * var(--salsa-space-1, 0.25rem)) var(--salsa-space-4, 1rem) var(--salsa-space-3, 0.75rem);
  padding: 0 var(--salsa-space-2, 0.5rem); font-size: 0.8125rem; }
.head { display: flex; flex-wrap: wrap; align-items: baseline; gap: var(--salsa-space-2, 0.5rem) var(--salsa-space-4, 1rem); }
.head p { margin-bottom: var(--salsa-space-4, 1rem); }
::slotted([slot="heading"]) { margin: 0; }
`);
    root.adoptedStyleSheets = [...root.adoptedStyleSheets, style];
    this.#body = h('div', { part: 'body' });
    // The host's own pieces: `above`, between the search and the list (Salsa's home puts the
    // targets opened last there), and `heading`, the list's heading beside its count.
    const above = h('slot');
    above.name = 'above';
    const heading = h('slot');
    heading.name = 'heading';
    root.append(this.#searchBox, above, h('div', { className: 'head', part: 'head' }, heading, this.#count), this.#body);
    this.#words();
  }

  /** The search: the attribute `q`, `''` by default. */
  get q(): string {
    return this.getAttribute('q') ?? '';
  }

  set q(value: string) {
    this.setAttribute('q', String(value));
  }

  /** The host's source of targets; setting it lists them (once the element is in a document). */
  get source(): TargetSource | null {
    return this.#source;
  }

  set source(value: TargetSource | null) {
    callable(value, 'source');
    this.#source = value;
    if (this.isConnected) this.refresh();
  }

  /** A target's link: with it, each target is a link to `link(target)`; without it (null), a button. */
  get link(): ((target: TargetItem) => string) | null {
    return this.#link;
  }

  set link(value: ((target: TargetItem) => string) | null) {
    callable(value, 'link');
    this.#link = value;
    this.#render();
  }

  /** Its words: set some or all of them; the rest stay the defaults (`TARGETS_MESSAGES`). */
  get messages(): TargetsMessages {
    return this.#messages;
  }

  set messages(value: Partial<TargetsMessages>) {
    this.#messages = { ...TARGETS_MESSAGES, ...value };
    this.#words();
    this.#render();
  }

  /** The targets shown. */
  get items(): readonly TargetItem[] {
    return this.#pager.items;
  }

  /** `loading`, `error` or `ready` (`idle` before the first list). */
  get state(): 'idle' | 'loading' | 'error' | 'ready' {
    return this.#pager.state;
  }

  /** Lists the targets again, from the first page, for the search `q`. */
  refresh(): void {
    this.#load(this.q);
  }

  /** @internal */
  connectedCallback(): void {
    if (this.#pager.state === 'idle' && this.#source !== null) this.refresh();
  }

  /** @internal */
  disconnectedCallback(): void {
    this.#pager.stop();
  }

  /** @internal */
  attributeChangedCallback(name: string, old: string | null, value: string | null): void {
    if (name === 'no-search') this.#searchBox.hidden = this.hasAttribute('no-search');
    if (name === 'tasks') this.#render();
    if (name === 'q' && this.#typed === null && old !== value) {
      if (this.#search.value !== this.q) this.#search.value = this.q;
      if (this.isConnected && this.#source !== null) this.refresh();
    }
  }

  #load(q: string): void {
    if (this.#source === null) return;
    this.#pager.load(q);
  }

  #read(q: string, cursor: string | null, signal: AbortSignal): Promise<TargetPage> {
    const source = this.#source;
    if (source === null) return Promise.reject(new TypeError('<salsa-targets> has no source'));
    return Promise.resolve().then(() => source({ q, cursor }, signal));
  }

  #words(): void {
    const m = this.#messages;
    this.#label.textContent = m.search;
    this.#list.setAttribute('aria-label', m.list);
    this.#loading.textContent = m.loading;
    this.#retry.textContent = m.retry;
    this.#more.textContent = m.more;
  }

  #open(e: MouseEvent, target: TargetItem): void {
    if (e.currentTarget instanceof HTMLAnchorElement && modified(e)) return;
    const open = new CustomEvent('salsa-open', { detail: { target }, bubbles: true, composed: true, cancelable: true });
    if (!this.dispatchEvent(open)) e.preventDefault();
  }

  /** A target's element: a link to `link`, or a button when it is null; with `tasks`, Give a task
   * beside it. */
  #target(target: TargetItem, link: string | null, at: { readonly item: TargetItem }): HTMLLIElement {
    const m = this.#messages;
    const words = [
      draw(target.kind === 'ssh' ? squareTerminal : monitor),
      h(
        'span',
        { className: 'words' },
        h('span', { part: 'target-name' }, target.name),
        h('span', { className: 'kind', part: 'target-kind' }, m.kind(target.kind)),
        target.host ? h('span', { className: 'kind', part: 'target-host' }, target.host) : null,
      ),
    ];
    const props = { className: 'target', part: 'target', testid: `salsa-target-${target.name}` };
    const control = link === null ? h('button', { ...props, type: 'button' }, ...words) : h('a', { ...props, href: link }, ...words);
    control.addEventListener('click', (e) => this.#open(e as MouseEvent, at.item));
    let task: HTMLButtonElement | null = null;
    if (this.hasAttribute('tasks')) {
      task = h('button', { type: 'button', className: 'task', part: 'task', testid: `salsa-task-${target.name}`, 'aria-label': m.taskLabel(target.name) }, m.task);
      task.addEventListener('click', () => this.dispatchEvent(new CustomEvent('salsa-task', { detail: { target: at.item }, bubbles: true, composed: true })));
    }
    return h('li', { className: 'item', part: 'item' }, control, task);
  }

  /** Draws what the pager has. When the focused target went (a read no longer lists it), the focus
   * goes to the target now in its place (or the last), else Retry or the count. */
  #render(): void {
    const root = this.shadowRoot;
    if (root === null) return;
    holdFocus(root, this.#list, () => this.#draw(), (at) => {
      const items = this.#list.children;
      const li = at < 0 ? null : (items[at] ?? items[items.length - 1]);
      return [li?.firstElementChild, this.#retry, this.#count];
    });
  }

  #draw(): void {
    const p = this.#pager;
    const m = this.#messages;
    const ready = p.state === 'ready';
    const q = p.query ?? '';
    this.#errorText.textContent = p.state === 'error' ? p.error : '';
    this.#count.textContent = ready ? m.count(p.items.length) : '';
    const none = ready && p.items.length === 0;
    this.#empty.textContent = none ? (q === '' ? m.empty : m.noneMatch(q)) : '';
    this.#empty.dataset['testid'] = q === '' ? 'salsa-targets-empty' : 'salsa-targets-none-match';
    // Each target keeps its element while it is listed, updated in place when what it shows changed,
    // so that the focus on it stays when a read again (a `refresh()`, Show more) answers.
    const href = this.#link;
    if (this.#drawnWith !== m) for (const row of this.#targets.values()) row.drawn = '';
    this.#drawnWith = m;
    const link = (target: TargetItem) => (href === null ? null : href(target));
    const rows = keep(
      this.#targets,
      ready ? p.items : [],
      (target) => target.name,
      (target) => JSON.stringify([target.kind, target.host ?? null, link(target), this.hasAttribute('tasks')]),
      (target, at) => this.#target(target, link(target), at),
    );
    arrange(
      this.#list,
      rows.map((row) => row.li),
    );
    const onMore = this.shadowRoot?.activeElement === this.#more;
    arrange(this.#body, [
      p.state === 'loading' && this.#loading,
      p.state === 'error' && this.#error,
      none && this.#empty,
      ready && p.items.length > 0 && this.#list,
      ready && p.next !== null && this.#moreBox,
    ]);
    // The last page shown, Show more goes: the focus goes to the first target it added (or the last).
    if (onMore && !this.#more.isConnected) {
      const li = this.#list.children[this.#before] ?? this.#list.lastElementChild;
      (li?.firstElementChild as HTMLElement | null | undefined)?.focus();
    }
    // Busy, it keeps the focus and ignores a press: while its page, or a new first page, is on its way.
    busy(this.#more, p.more || p.reloading);
  }
}

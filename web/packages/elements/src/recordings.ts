// `<salsa-recordings>`: the recordings list. The recordings the
// host's `source` gives, newest first as the API's `recording_list` lists them, in a table (when,
// target, who, kind, length, state) with Show more and a live count. What is listed is the host's:
// its filters, if any, are in its source, and `refresh()` lists again. A recording is a link when the
// host gives `link`, else a button; its activation is the cancelable `salsa-open` event, and, when
// the element's `player` names a `<salsa-player>`, the recording is loaded and played there. Salsa's
// own app draws its recordings with it.
//
// Its look is the app's tables': a recording's target beside its kind's icon, its
// state a pill (live, complete, incomplete, missing in their tones), and, with none listed, an empty state
// with an icon. Its pieces are parts (`caption`, `head`, `row`, `open`, `target`, `who`, `state`): a
// host that says "Recordings" over it hides the caption, and one on a phone lays a row out itself.

import { bot, film, monitor, squareTerminal } from './icons.ts';
import type { SalsaPlayerElement } from './index.ts';
import { Pager, type Shown, arrange, busy, callable, draw, h, holdFocus, isBusy, keep, modified, uiRoot } from './ui.ts';

const piece = (part: string) => ({ part, testid: `salsa-recordings-${part}` });

/** A recording, as the API's `recording_list` gives it (the members the list shows). */
export interface RecordingItem {
  /** Its id, which `<salsa-player>`'s `recording` takes. */
  readonly id: string;
  /** `terminal`, `agent` or `desktop`: `<salsa-player>`'s `kind`. */
  readonly kind: 'terminal' | 'agent' | 'desktop';
  readonly target: string;
  /** Who recorded it, in words; the column is left out when no item has it. */
  readonly who?: string;
  /** Who recorded it, by id. */
  readonly principal?: string;
  /** When it started (RFC 3339). */
  readonly started_at: string;
  readonly duration_ms: number;
  /** `live`, `complete`, `incomplete` or `missing`. */
  readonly state: string;
}

export interface RecordingPage {
  readonly items: readonly RecordingItem[];
  readonly next_cursor: string | null;
}

/** The host's source of recordings: its backend's `recording_list`, with the host's own filters.
 * `cursor` is null for the first page. */
export type RecordingListSource = (query: { readonly cursor: string | null }, signal: AbortSignal) => Promise<RecordingPage>;

/** `<salsa-recordings>`'s words. */
export interface RecordingsMessages {
  /** The table's caption. */
  readonly caption: string;
  readonly started: string;
  readonly target: string;
  readonly who: string;
  readonly kind: string;
  readonly length: string;
  readonly state: string;
  readonly kindName: (kind: string) => string;
  readonly stateName: (state: string) => string;
  /** When a recording started, as a person reads it. */
  readonly when: (iso: string) => string;
  /** A length in ms, as a person reads it. */
  readonly duration: (ms: number) => string;
  readonly count: (count: number) => string;
  readonly empty: string;
  readonly more: string;
  readonly loading: string;
  readonly retry: string;
}

// (Pure: a build that leaves the words out leaves this out with them.)
const WHEN = /* @__PURE__ */ new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' });

/** `M:SS`, or `H:MM:SS` from an hour. */
export function durationText(ms: number): string {
  const s = Math.max(0, Math.floor(ms / 1000));
  const hours = Math.floor(s / 3600);
  const minutes = Math.floor((s % 3600) / 60);
  const seconds = String(s % 60).padStart(2, '0');
  return hours > 0 ? `${hours}:${String(minutes).padStart(2, '0')}:${seconds}` : `${minutes}:${seconds}`;
}

/** A kind's icon: a terminal's, an agent's (its terminal, driven by a model) and a desktop's. */
const KIND_ICONS: Readonly<Record<string, string>> = { terminal: squareTerminal, agent: bot, desktop: monitor };

/** A name's text with a chance to break after each `@`, `.`, `_` and `/` in it (a hyphen is one
 * already), so that a long one wraps there before it breaks between two letters. */
function breakable(text: string): Array<string | HTMLElement> {
  return text.split(/(?<=[@._/])(?=.)/).flatMap((piece, k) => (k === 0 ? [piece] : [h('wbr'), piece]));
}

/** A state's pill's tone: live is at work, complete done, incomplete cut short; any other (missing:
 * gone from its node's spool) neutral. */
const STATE_TONES: Readonly<Record<string, string>> = { live: 'info', complete: 'success', incomplete: 'warning' };

const capital = (word: string) => `${word.slice(0, 1).toUpperCase()}${word.slice(1)}`;

// Left out of a build that sets every word itself, Salsa's app's (build.d.ts).
export const RECORDINGS_MESSAGES: RecordingsMessages = typeof __SALSA_ELEMENTS_WORDS__ === 'undefined' || __SALSA_ELEMENTS_WORDS__ ? {
  caption: 'Recordings',
  started: 'Started',
  target: 'Target',
  who: 'Who',
  kind: 'Kind',
  length: 'Length',
  state: 'State',
  kindName: capital,
  stateName: capital,
  when: (iso) => {
    const date = new Date(iso);
    return Number.isNaN(date.getTime()) ? iso : WHEN.format(date);
  },
  duration: durationText,
  count: (count) => `${count} ${count === 1 ? 'recording' : 'recordings'} shown`,
  empty: 'No recordings match.',
  more: 'Show more',
  loading: 'Loading…',
  retry: 'Retry',
} : ({} as RecordingsMessages);

export interface SalsaRecordingsElementEventMap {
  /** A recording was activated. Cancelable: `preventDefault()` keeps a link from being followed
   * and the `player` from playing it. */
  'salsa-open': CustomEvent<{ readonly recording: RecordingItem }>;
}

/**
 * `<salsa-recordings>`: the recordings from `source`. Attributes: `player` (the id of a
 * `<salsa-player>` in the element's document, which plays a recording opened). Properties: `source`,
 * `link`, `whoLink` (who recorded it, as a link) and `messages`.
 */
export class SalsaRecordingsElement extends HTMLElement {
  #source: RecordingListSource | null = null;
  #link: ((recording: RecordingItem) => string) | null = null;
  #whoLink: ((recording: RecordingItem) => string) | null = null;
  #messages: RecordingsMessages = RECORDINGS_MESSAGES;
  readonly #pager: Pager<null, RecordingItem>;
  readonly #count: HTMLParagraphElement;
  readonly #loading: HTMLParagraphElement;
  readonly #error: HTMLDivElement;
  readonly #errorText: HTMLParagraphElement;
  readonly #retry: HTMLButtonElement;
  readonly #empty: HTMLDivElement;
  readonly #emptyText: HTMLParagraphElement;
  readonly #region: HTMLDivElement;
  readonly #table: HTMLTableElement;
  readonly #more: HTMLButtonElement;
  readonly #moreBox: HTMLParagraphElement;
  readonly #body: HTMLDivElement;
  readonly #caption: HTMLTableCaptionElement;
  /** Made by the first `#draw`. */
  #head!: HTMLTableSectionElement;
  readonly #tbody: HTMLTableSectionElement;
  /** The recordings' rows, by id. */
  readonly #rows = new Map<string, Shown<RecordingItem, HTMLTableRowElement>>();
  /** The columns and the words the table was drawn with. */
  #heads = '';
  #drawnWith: RecordingsMessages | null = null;
  /** How many showed when Show more was pressed last. */
  #before = 0;

  constructor() {
    super();
    const root = uiRoot(this);
    this.#pager = new Pager((_, cursor, signal) => this.#read(cursor, signal), () => this.#render());
    // The count takes the focus when the focused recording went and none is left (`#render`).
    this.#count = h('p', { role: 'status', className: 'muted', ...piece('count'), tabIndex: -1 });
    this.#loading = h('p', { role: 'status', className: 'muted', ...piece('loading') });
    this.#errorText = h('p');
    this.#retry = h('button', { type: 'button', testid: 'salsa-recordings-retry' });
    this.#retry.addEventListener('click', () => this.refresh());
    this.#error = h('div', { role: 'alert', className: 'error', ...piece('error') }, this.#errorText, this.#retry);
    this.#emptyText = h('p');
    this.#empty = h('div', { className: 'empty', ...piece('empty') }, draw(film), this.#emptyText);
    this.#caption = h('caption', { id: 'salsa-recordings-caption', part: 'caption' });
    this.#tbody = h('tbody');
    this.#table = h('table', { ...piece('table') });
    // A table wider than the element scrolls sideways in its own region, which the keyboard reaches.
    this.#region = h('div', { className: 'table', role: 'region', tabIndex: 0, 'aria-labelledby': 'salsa-recordings-caption' }, this.#table);
    this.#more = h('button', { type: 'button', ...piece('more') });
    this.#more.addEventListener('click', () => {
      if (isBusy(this.#more)) return;
      const before = this.#pager.items.length;
      if (this.#pager.showMore()) this.#before = before;
    });
    const style = new CSSStyleSheet();
    style.replaceSync(`
a, .open { color: inherit; }
.open { min-height: 0; padding: 0; border: 0; background: none; text-decoration: underline; font-weight: inherit; }
svg { width: 1.125rem; height: 1.125rem; }
/* The table fits its element, a tablet's too: a name (a target's, who's) wraps, at a hyphen first and
   anywhere only when it must; where the table is narrow, its cells stand closer, and a time wraps
   between its date and its hour. */
.table { container-type: inline-size; }
td.name { min-width: 7rem; white-space: normal; overflow-wrap: anywhere; }
th.when { min-width: 7.5rem; }
@container (max-width: 48rem) { th, td { padding-inline: var(--salsa-space-2, 0.5rem); } th.when { white-space: normal; } }
.target { display: flex; align-items: flex-start; gap: var(--salsa-space-2, 0.5rem); }
.target svg { margin-block: 0.0625rem; color: var(--salsa-color-text-muted, #5d5d68); }
.empty { display: grid; justify-items: center; gap: var(--salsa-space-2, 0.5rem); margin-bottom: var(--salsa-space-4, 1rem);
  padding: calc(2 * var(--salsa-space-4, 1rem)) var(--salsa-space-4, 1rem); border: 1px dashed var(--_line); border-radius: var(--salsa-radius, 0.375rem); text-align: center; }
.empty svg { width: 2rem; height: 2rem; color: var(--salsa-color-text-muted, #5d5d68); }
.empty p { margin: 0; font-weight: 600; }
`);
    root.adoptedStyleSheets = [...root.adoptedStyleSheets, style];
    this.#moreBox = h('p', {}, this.#more);
    this.#body = h('div', { part: 'body' });
    root.append(this.#count, this.#body);
  }

  /** The host's source; setting it lists the recordings (once the element is in a document). */
  get source(): RecordingListSource | null {
    return this.#source;
  }

  set source(value: RecordingListSource | null) {
    callable(value, 'source');
    this.#source = value;
    if (this.isConnected) this.refresh();
  }

  /** A recording's link: with it, each recording's time is a link; without it, a button. */
  get link(): ((recording: RecordingItem) => string) | null {
    return this.#link;
  }

  set link(value: ((recording: RecordingItem) => string) | null) {
    callable(value, 'link');
    this.#link = value;
    this.#render();
  }

  /** Who recorded it, as a link (to that principal's recordings, say); without it, text. */
  get whoLink(): ((recording: RecordingItem) => string) | null {
    return this.#whoLink;
  }

  set whoLink(value: ((recording: RecordingItem) => string) | null) {
    callable(value, 'whoLink');
    this.#whoLink = value;
    this.#render();
  }

  /** The id of the `<salsa-player>` that plays a recording opened: the attribute `player`. */
  get player(): string {
    return this.getAttribute('player') ?? '';
  }

  set player(value: string) {
    this.setAttribute('player', String(value));
  }

  get messages(): RecordingsMessages {
    return this.#messages;
  }

  set messages(value: Partial<RecordingsMessages>) {
    this.#messages = { ...RECORDINGS_MESSAGES, ...value };
    this.#render();
  }

  get items(): readonly RecordingItem[] {
    return this.#pager.items;
  }

  get state(): 'idle' | 'loading' | 'error' | 'ready' {
    return this.#pager.state;
  }

  /** Lists the recordings again, from the first page. */
  refresh(): void {
    if (this.#source !== null) this.#pager.load(null);
  }

  /** @internal */
  connectedCallback(): void {
    if (this.#pager.state === 'idle') this.refresh();
  }

  /** @internal */
  disconnectedCallback(): void {
    this.#pager.stop();
  }

  #read(cursor: string | null, signal: AbortSignal): Promise<RecordingPage> {
    const source = this.#source;
    if (source === null) return Promise.reject(new TypeError('<salsa-recordings> has no source'));
    return Promise.resolve().then(() => source({ cursor }, signal));
  }

  #open(e: MouseEvent, recording: RecordingItem): void {
    if (e.currentTarget instanceof HTMLAnchorElement && modified(e)) return;
    const open = new CustomEvent('salsa-open', { detail: { recording }, bubbles: true, composed: true, cancelable: true });
    if (!this.dispatchEvent(open)) {
      e.preventDefault();
      return;
    }
    const id = this.player;
    if (id === '') return;
    const root = this.getRootNode() as Document | ShadowRoot;
    const player = root.getElementById(id);
    if (player === null || player.localName !== 'salsa-player') return;
    e.preventDefault();
    const p = player as SalsaPlayerElement;
    p.recording = recording.id;
    p.kind = recording.kind;
    p.load().then(
      () => p.play(),
      () => undefined, // the player's own state and error say what failed
    );
  }

  /** Draws what the pager has. When the focused recording went (a read no longer lists it), the focus
   * goes to the recording now in its place (or the last), else Retry or the count. */
  #render(): void {
    const root = this.shadowRoot;
    if (root === null) return;
    holdFocus(root, this.#tbody, () => this.#paint(), (at) => {
      const rows = this.#tbody.children;
      const tr = at < 0 ? null : (rows[at] ?? rows[rows.length - 1]);
      return [tr?.querySelector('[data-testid^="salsa-recording-"]'), this.#retry, this.#count];
    });
  }

  #paint(): void {
    const p = this.#pager;
    const m = this.#messages;
    const ready = p.state === 'ready';
    this.#loading.textContent = m.loading;
    this.#errorText.textContent = p.state === 'error' ? p.error : '';
    this.#retry.textContent = m.retry;
    this.#count.textContent = ready ? m.count(p.items.length) : '';
    this.#emptyText.textContent = m.empty;
    this.#more.textContent = m.more;
    // Busy, it keeps the focus and ignores a press: while its page, or a new first page, is on its way.
    busy(this.#more, p.more || p.reloading);
    this.#draw();
    const onMore = this.shadowRoot?.activeElement === this.#more;
    arrange(this.#body, [
      p.state === 'loading' && this.#loading,
      p.state === 'error' && this.#error,
      ready && p.items.length === 0 && this.#empty,
      ready && p.items.length > 0 && this.#region,
      ready && p.next !== null && this.#moreBox,
    ]);
    // The last page shown, Show more goes: the focus goes to the first recording it added (or the last).
    if (onMore && !this.#more.isConnected) {
      const tr = this.#tbody.children[this.#before] ?? this.#tbody.lastElementChild;
      (tr?.querySelector('[data-testid^="salsa-recording-"]') as HTMLElement | null)?.focus();
    }
  }

  /** Draws the table: each recording keeps its row while it is listed, updated in place when what it
   * shows changed, so that the focus in it stays when a read again (a `refresh()`, Show more)
   * answers. */
  #draw(): void {
    const p = this.#pager;
    const m = this.#messages;
    const who = p.items.some((r) => r.who !== undefined);
    const columns = [m.started, m.target, ...(who ? [m.who] : []), m.kind, m.length, m.state];
    const heads = JSON.stringify(columns);
    if (this.#heads !== heads || this.#drawnWith !== m) {
      this.#caption.textContent = m.caption;
      this.#head = h('thead', { part: 'head' }, h('tr', {}, ...columns.map((c) => h('th', { scope: 'col' }, c))));
    }
    // New words: each row is drawn again (in place).
    if (this.#drawnWith !== m) for (const row of this.#rows.values()) row.drawn = '';
    this.#heads = heads;
    this.#drawnWith = m;
    arrange(this.#table, [this.#caption, this.#head, this.#tbody]);
    const href = this.#link;
    const whoLink = this.#whoLink;
    const link = (r: RecordingItem) => (href === null ? null : href(r));
    const whoHref = (r: RecordingItem) => (r.who === undefined || whoLink === null ? null : whoLink(r));
    const rows = keep(
      this.#rows,
      p.items,
      (r) => r.id,
      (r) => JSON.stringify([who, r.kind, r.target, r.who, r.started_at, r.duration_ms, r.state, link(r), whoHref(r)]),
      (r, at) => this.#row(r, who, link(r), whoHref(r), at),
    );
    arrange(
      this.#tbody,
      rows.map((row) => row.li),
    );
  }

  /** A recording's row. */
  #row(r: RecordingItem, who: boolean, link: string | null, whoHref: string | null, at: { readonly item: RecordingItem }): HTMLTableRowElement {
    const m = this.#messages;
    const time = h('time', { dateTime: r.started_at }, m.when(r.started_at));
    const props = { testid: `salsa-recording-${r.id}`, part: 'open' };
    const open = link === null ? h('button', { ...props, type: 'button', className: 'open' }, time) : h('a', { ...props, href: link }, time);
    const whoCell =
      r.who === undefined
        ? ''
        : whoHref === null
          ? h('span', { ...piece('who') }, ...breakable(r.who))
          : h('a', { href: whoHref, ...piece('who') }, ...breakable(r.who));
    const target = h('span', { className: 'target', part: 'target' }, draw(KIND_ICONS[r.kind] ?? KIND_ICONS['terminal']!), h('span', {}, ...breakable(r.target)));
    const state = h('span', { className: 'pill', part: 'state' }, m.stateName(r.state));
    state.dataset['tone'] = STATE_TONES[r.state] ?? 'neutral';
    const cells = [target, ...(who ? [whoCell] : []), m.kindName(r.kind), m.duration(r.duration_ms), state];
    open.addEventListener('click', (e) => this.#open(e as MouseEvent, at.item));
    const names = who ? 2 : 1;
    return h('tr', { part: 'row' }, h('th', { scope: 'row', className: 'when' }, open), ...cells.map((c, k) => h('td', k < names ? { className: 'name' } : {}, c)));
  }
}

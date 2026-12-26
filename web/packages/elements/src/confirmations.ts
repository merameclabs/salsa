// `<salsa-confirmations>`: the confirmations inbox. The actions
// held for a person's decision, from the host's `source`, each with what it is, its target, its
// detail and when it expires, and Confirm and Decline, which call the host's `decide`. After a
// decision, and every `interval` seconds when the host sets one, it reads the source again. A
// decision is the `salsa-decided` event. Every text is the host's or the agent's, shown as text,
// never as markup.
// The source may list the runs that wait for the person's words too, as Salsa's app's Inbox does:
// a run that asks (`kind: 'asking'`, Reply) or sleeps
// in a wait (`'sleeping'`, Open), whose button calls the host's `open`, which shows the run where
// the person answers it (its `<salsa-agent>`). Such an item goes from the list once the run no
// longer waits, at a read again.

import { type Shown, arrange, busy, callable, failureText, h, holdFocus, isBusy, keep, uiRoot } from './ui.ts';

/** The list's and a card's. */
const piece = (part: string) => ({ part, testid: `salsa-confirmations-${part}` });
const cardPiece = (part: string) => ({ part, testid: `salsa-confirmation-${part}` });

/** What waits: an action held for a decision (the default), a run that asks and waits for the
 * person's reply (its state `asking`), or a run that sleeps in a wait for a change (`sleeping`). */
export type ConfirmationKind = 'confirmation' | 'asking' | 'sleeping';

/** A held action waiting for a decision, or a run waiting for the person's words. */
export interface ConfirmationItem {
  /** Its id: the one `decide` is given (an approval's `ap-…`, say); a run's (`ru-…`) for a run. */
  readonly id: string;
  /** What it is: `confirmation` when left out, with Confirm and Decline; `asking` or `sleeping`, a
   * run, with the button that calls the host's `open`. */
  readonly kind?: ConfirmationKind;
  /** What is held, in words (the run's `confirmation` event's text, say); for a run that asks,
   * what its model said (its `answer`), and for one that sleeps, what it waits for (its `wait`'s
   * `what`). */
  readonly what: string;
  /** The task of the run it is of, which tells two runs on one target apart. */
  readonly task?: string | null;
  /** The target it acts on. */
  readonly target?: string;
  /** Its detail (a command, a path), shown as it is, one line per line. */
  readonly detail?: string | null;
  /** When it expires (RFC 3339), if it does; for a run that sleeps, when its wait runs out (its
   * `wait`'s `until`). */
  readonly expires_at?: string | null;
}

export type Decision = 'confirm' | 'decline';

/** The host's source: what waits now. */
export type ConfirmationSource = (signal: AbortSignal) => Promise<{ readonly items: readonly ConfirmationItem[] }>;

/** The host's decision: its backend's `run_decide`. A rejection is shown on the item. */
export type ConfirmationDecide = (confirmation: ConfirmationItem, decision: Decision) => Promise<unknown>;

/** The host's action on a run that waits (`asking` or `sleeping`): it shows the run where the person
 * replies or wakes it (its `<salsa-agent>`, say). A rejection or a throw is shown on the item. */
export type ConfirmationOpen = (item: ConfirmationItem) => unknown;

export interface ConfirmationsMessages {
  /** The list's accessible name. */
  readonly list: string;
  readonly count: (count: number) => string;
  readonly empty: string;
  readonly confirm: string;
  readonly decline: string;
  /** What a run that asks is, over its words. */
  readonly asking: string;
  /** What a run that sleeps is, over its words. */
  readonly sleeping: string;
  /** The button that opens a run that asks. */
  readonly reply: string;
  /** The button that opens a run that sleeps. */
  readonly open: string;
  /** The task line of the run an item is of. */
  readonly task: (task: string) => string;
  /** The target line. */
  readonly target: (target: string) => string;
  /** When it expires, as a person reads it. */
  readonly expires: (iso: string) => string;
  /** When a sleeping run's wait runs out, as a person reads it. */
  readonly until: (iso: string) => string;
  readonly loading: string;
  readonly retry: string;
}

// (Pure: a build that leaves the element out leaves this out with it.)
const TIME = /* @__PURE__ */ new Intl.DateTimeFormat(undefined, { timeStyle: 'short' });

/** `iso`'s time of day, as a person reads it; the text itself when it isn't a time. */
function clock(iso: string): string {
  const date = new Date(iso);
  return Number.isNaN(date.getTime()) ? iso : TIME.format(date);
}

// Left out of a build that sets every word itself, Salsa's app's (build.d.ts).
export const CONFIRMATIONS_MESSAGES: ConfirmationsMessages = typeof __SALSA_ELEMENTS_WORDS__ === 'undefined' || __SALSA_ELEMENTS_WORDS__ ? {
  list: 'Waiting for you',
  count: (count) => (count === 0 ? 'Nothing waits for you.' : `${count} ${count === 1 ? 'thing waits' : 'things wait'} for you`),
  empty: 'Nothing waits for your decision or your reply.',
  confirm: 'Confirm',
  decline: 'Decline',
  asking: 'Waiting for your reply',
  sleeping: 'Waiting for a change',
  reply: 'Reply',
  open: 'Open',
  task: (task) => `Task: ${task}`,
  target: (target) => `On ${target}`,
  expires: (iso) => `Expires at ${clock(iso)}`,
  until: (iso) => `Until ${clock(iso)}`,
  loading: 'Loading…',
  retry: 'Retry',
} : ({} as ConfirmationsMessages);

export interface SalsaConfirmationsElementEventMap {
  /** A decision the host's `decide` took. */
  'salsa-decided': CustomEvent<{ readonly confirmation: ConfirmationItem; readonly decision: Decision }>;
}

/**
 * `<salsa-confirmations>`: what waits, from `source`, decided by `decide`; a run that waits for the
 * person's words opened by `open`. Attribute: `interval` (seconds between reads; none by default).
 * Properties: `source`, `decide`, `open`, `messages`.
 */
export class SalsaConfirmationsElement extends HTMLElement {
  static get observedAttributes(): string[] {
    return ['interval'];
  }

  #source: ConfirmationSource | null = null;
  #decide: ConfirmationDecide | null = null;
  #open: ConfirmationOpen | null = null;
  #messages: ConfirmationsMessages = CONFIRMATIONS_MESSAGES;
  #state: 'idle' | 'loading' | 'error' | 'ready' = 'idle';
  #items: readonly ConfirmationItem[] = [];
  /** A decision's failure, by item. */
  readonly #failed = new Map<string, string>();
  /** The items being decided. */
  readonly #deciding = new Set<string>();
  #error = '';
  #ask = 0;
  #abort: AbortController | null = null;
  #timer: ReturnType<typeof setTimeout> | null = null;
  readonly #count: HTMLParagraphElement;
  readonly #loading: HTMLParagraphElement;
  readonly #errorBox: HTMLDivElement;
  readonly #errorText: HTMLParagraphElement;
  readonly #retry: HTMLButtonElement;
  readonly #list: HTMLUListElement;
  /** Each waiting item's element, by id. */
  readonly #rows = new Map<string, Shown<ConfirmationItem>>();

  constructor() {
    super();
    const root = uiRoot(this);
    // The count takes the focus when the focused item went and none is left (`#render`).
    this.#count = h('p', { role: 'status', className: 'muted', ...piece('count'), tabIndex: -1 });
    this.#loading = h('p', { className: 'muted', ...piece('loading'), hidden: true });
    this.#errorText = h('p');
    this.#retry = h('button', { type: 'button', testid: 'salsa-confirmations-retry' });
    this.#retry.addEventListener('click', () => this.refresh());
    this.#errorBox = h('div', { role: 'alert', className: 'error', ...piece('error'), hidden: true }, this.#errorText, this.#retry);
    this.#list = h('ul', { className: 'cards', ...piece('list') });
    root.append(this.#count, this.#loading, this.#errorBox, this.#list);
    this.#render();
  }

  get source(): ConfirmationSource | null {
    return this.#source;
  }

  set source(value: ConfirmationSource | null) {
    callable(value, 'source');
    this.#source = value;
    if (this.isConnected) this.refresh();
  }

  get decide(): ConfirmationDecide | null {
    return this.#decide;
  }

  set decide(value: ConfirmationDecide | null) {
    callable(value, 'decide');
    this.#decide = value;
    this.#render();
  }

  /** The host's action on a run that waits (`asking` or `sleeping`); with none, its button is
   * disabled. */
  get open(): ConfirmationOpen | null {
    return this.#open;
  }

  set open(value: ConfirmationOpen | null) {
    callable(value, 'open');
    this.#open = value;
    this.#render();
  }

  /** Seconds between reads of the source: the attribute `interval`; 0 (the default) reads only at
   * `refresh()` and after a decision. */
  get interval(): number {
    const n = Number(this.getAttribute('interval') ?? '0');
    return Number.isFinite(n) && n > 0 ? n : 0;
  }

  set interval(value: number) {
    this.setAttribute('interval', String(value));
  }

  get messages(): ConfirmationsMessages {
    return this.#messages;
  }

  set messages(value: Partial<ConfirmationsMessages>) {
    this.#messages = { ...CONFIRMATIONS_MESSAGES, ...value };
    // Each item is drawn again in its new words, in place.
    for (const row of this.#rows.values()) row.drawn = '';
    this.#render();
  }

  /** What waits, as last read. */
  get items(): readonly ConfirmationItem[] {
    return this.#items;
  }

  get state(): 'idle' | 'loading' | 'error' | 'ready' {
    return this.#state;
  }

  /** Reads the source again. */
  refresh(): void {
    const source = this.#source;
    if (source === null) return;
    this.#clearTimer();
    this.#abort?.abort();
    const abort = new AbortController();
    this.#abort = abort;
    const ask = ++this.#ask;
    if (this.#state !== 'ready') this.#state = 'loading';
    this.#render();
    Promise.resolve()
      .then(() => source(abort.signal))
      .then(
        (answer) => {
          if (ask !== this.#ask) return;
          this.#state = 'ready';
          this.#items = answer.items;
          // A failure is shown while its item still waits.
          for (const id of this.#failed.keys()) if (!answer.items.some((c) => c.id === id)) this.#failed.delete(id);
          this.#render();
          this.#schedule();
        },
        (error: unknown) => {
          if (ask !== this.#ask) return;
          this.#state = 'error';
          this.#error = failureText(error);
          this.#render();
          this.#schedule();
        },
      );
  }

  /** @internal */
  connectedCallback(): void {
    if (this.#state === 'idle') this.refresh();
    else this.#schedule();
  }

  /** @internal */
  disconnectedCallback(): void {
    this.#clearTimer();
    this.#abort?.abort();
    this.#abort = null;
    this.#ask += 1;
    if (this.#state === 'loading') this.#state = 'idle';
  }

  /** @internal */
  attributeChangedCallback(): void {
    if (this.isConnected && this.#abort !== null) this.#schedule();
  }

  #clearTimer(): void {
    if (this.#timer !== null) clearTimeout(this.#timer);
    this.#timer = null;
  }

  #schedule(): void {
    this.#clearTimer();
    const seconds = this.interval;
    if (seconds > 0 && this.isConnected) this.#timer = setTimeout(() => this.refresh(), seconds * 1000);
  }

  #act(item: ConfirmationItem, decision: Decision, button: HTMLButtonElement): void {
    const decide = this.#decide;
    if (decide === null || isBusy(button) || this.#deciding.has(item.id)) return;
    this.#deciding.add(item.id);
    this.#failed.delete(item.id);
    this.#render();
    Promise.resolve()
      .then(() => decide(item, decision))
      .then(
        () => {
          this.#deciding.delete(item.id);
          this.#items = this.#items.filter((c) => c.id !== item.id);
          this.dispatchEvent(new CustomEvent('salsa-decided', { detail: { confirmation: item, decision }, bubbles: true, composed: true }));
          this.#render(); // the focus on the button that went stays in the inbox
          this.refresh();
        },
        (error: unknown) => {
          this.#deciding.delete(item.id);
          this.#failed.set(item.id, failureText(error));
          this.#render();
        },
      );
  }

  /** Calls the host's `open` on a run that waits: the item stays while the run waits, and its
   * failure is shown on it. */
  #opening(item: ConfirmationItem): void {
    const open = this.#open;
    if (open === null) return;
    this.#failed.delete(item.id);
    this.#render();
    Promise.resolve()
      .then(() => open(item))
      .then(undefined, (error: unknown) => {
        this.#failed.set(item.id, failureText(error));
        this.#render();
      });
  }

  /** Draws what was read. When the focused item went (decided here or elsewhere), the focus goes to the
   * list, else (none is left, or the list is hidden) Retry or the count: never to another item's
   * button, where a second Enter would decide an action the person hasn't read. */
  #render(): void {
    const root = this.shadowRoot;
    if (root === null) return;
    holdFocus(root, this.#list, () => this.#draw(), () => [this.#list, this.#retry, this.#count]);
  }

  #draw(): void {
    const m = this.#messages;
    const ready = this.#state === 'ready';
    this.#list.setAttribute('aria-label', m.list);
    this.#list.tabIndex = -1;
    this.#loading.textContent = m.loading;
    this.#loading.hidden = this.#state !== 'loading';
    this.#errorBox.hidden = this.#state !== 'error';
    this.#errorText.textContent = this.#error;
    this.#retry.textContent = m.retry;
    this.#count.textContent = ready ? (this.#items.length === 0 ? m.empty : m.count(this.#items.length)) : '';
    this.#list.hidden = !ready || this.#items.length === 0;
    // Each item keeps its element while it waits, updated in place when its words change, so that a
    // read again keeps the focus where it is.
    const rows = keep(
      this.#rows,
      this.#items,
      (c) => c.id,
      drawnFrom,
      (c, at) => this.#row(c, at),
    );
    for (const row of rows) {
      const c = row.item;
      const deciding = this.#deciding.has(c.id);
      const inRow = <E extends Element>(testid: string) => row.li.querySelector<E>(`[data-testid="${testid}"]`)!;
      const kind = kindOf(c);
      if (kind === 'confirmation') {
        const confirm = inRow<HTMLButtonElement>('salsa-confirmation-confirm');
        const decline = inRow<HTMLButtonElement>('salsa-confirmation-decline');
        for (const b of [confirm, decline]) {
          b.disabled = this.#decide === null;
          busy(b, deciding);
        }
        confirm.textContent = m.confirm;
        decline.textContent = m.decline;
      } else {
        const open = inRow<HTMLButtonElement>('salsa-confirmation-open');
        open.disabled = this.#open === null;
        open.textContent = kind === 'asking' ? m.reply : m.open;
      }
      const failed = this.#failed.get(c.id);
      const error = inRow<HTMLParagraphElement>('salsa-confirmation-error');
      error.hidden = failed === undefined;
      error.textContent = failed ?? '';
    }
    arrange(
      this.#list,
      rows.map((row) => row.li),
    );
  }

  /** An item's element: its words and its buttons, which decide `at.item` (a held action) or open
   * it (a run that waits). */
  #row(c: ConfirmationItem, at: { readonly item: ConfirmationItem }): HTMLLIElement {
    const m = this.#messages;
    const kind = kindOf(c);
    const button = (decision: Decision, primary: boolean) => {
      const b = h('button', { type: 'button', className: primary ? 'primary' : '', testid: `salsa-confirmation-${decision}`, part: decision });
      b.addEventListener('click', () => this.#act(at.item, decision, b));
      return b;
    };
    let buttons: HTMLButtonElement[];
    if (kind === 'confirmation') buttons = [button('confirm', true), button('decline', false)];
    else {
      const b = h('button', { type: 'button', className: kind === 'asking' ? 'primary' : '', ...cardPiece('open') });
      b.addEventListener('click', () => this.#opening(at.item));
      buttons = [b];
    }
    const when = c.expires_at === undefined || c.expires_at === null ? null : kind === 'sleeping' ? m.until(c.expires_at) : m.expires(c.expires_at);
    return h(
      'li',
      { className: 'card', part: 'item', testid: `salsa-confirmation-${c.id}` },
      kind === 'confirmation' ? null : h('p', { className: 'muted small', ...cardPiece('kind') }, kind === 'asking' ? m.asking : m.sleeping),
      c.task === undefined || c.task === null ? null : h('p', { className: 'small', ...cardPiece('task') }, m.task(c.task)),
      h('p', { ...cardPiece('what') }, c.what),
      c.target === undefined ? null : h('p', { className: 'muted small', part: 'target' }, m.target(c.target)),
      c.detail === undefined || c.detail === null ? null : h('pre', { part: 'detail' }, c.detail),
      when === null ? null : h('p', { className: 'muted small', part: kind === 'sleeping' ? 'until' : 'expires' }, when),
      h('p', { role: 'alert', className: 'field-error', testid: 'salsa-confirmation-error', hidden: true }),
      h('div', { className: 'row' }, ...buttons),
    );
  }
}

/** An item's kind: a held action unless it says it is a run that waits. */
function kindOf(c: ConfirmationItem): ConfirmationKind {
  return c.kind === 'asking' || c.kind === 'sleeping' ? c.kind : 'confirmation';
}

/** What an item's words are drawn from: an item read again with the same keeps its element. */
function drawnFrom(c: ConfirmationItem): string {
  return JSON.stringify([kindOf(c), c.task, c.what, c.target, c.detail, c.expires_at]);
}

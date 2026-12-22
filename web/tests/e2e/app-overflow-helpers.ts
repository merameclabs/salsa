// What scrolls sideways or overflows, on every route of the app, at a width (the harness's
// `browser overflow`, and app-overflow.spec.ts, which runs it before every change to the app lands).
//
// It imports nothing but the app's router, and has only erasable TypeScript, so that the harness's
// browser (plain Node, which strips the types) and the e2e suite share it: the routes are the
// router's `VIEWS`, each one's URL its `href`. What is kept here by hand is only what a route needs
// to be shown: its parameters, the test id that says it is shown, and who sees it. The type checker
// fails for a view left out of `visits`, and both callers fail for one at run time.
//
// What counts (`counts`):
// - `page`: the page scrolls sideways (no route does). The elements that reach past the
//   window's right edge are named with it.
// - `clips`: a box that hides its overflow (`overflow-x: hidden` or `clip`) is narrower than what
//   it holds, which is cut off with no ellipsis and no way to scroll to it.
// - `past`: an element reaches past the window's right edge, with no box between that scrolls or
//   clips: cut off by the window, or the cause of `page`.
// - `scrolls`: a box that scrolls sideways (`overflow-x: auto` or `scroll`, a table's region) is
//   narrower than what it holds. A table may scroll inside its own region when it is wider than the
//   page, so this counts only on a desktop's window (1280 px and up, where
//   the app's tests hold a table to no sideways scroll); narrower, it is listed.
// - `scrollbar`: a box that scrolls only when what it holds is more than its room (`overflow: auto`)
//   resizes something outside it as its scrollbar comes and goes: the page moves when the list
//   starts or stops scrolling (the bar's tab list grew by its
//   scrollbar, and the remote desktop under it was resized). It is found where a scrollbar takes
//   room, as in Chromium on Linux and Windows: the harness's Chromium and app-overflow.spec.ts's
//   draw them; Playwright's headless default (`--hide-scrollbars`) never shows one. Each such box is
//   measured with its scrollbar and without, whether it scrolls now or not, every other one held as
//   it is, so the list doesn't have to be made to scroll first. It counts at every width.
// - `truncates`: a text cut with an ellipsis, by design. It is listed, and never counts.
//
// A box in `SCROLLS_BY_DESIGN` that scrolls sideways is listed, and doesn't count: it is made to.

import { auditFilterOf } from '../../app/src/audit.ts';
import { filterOf } from '../../app/src/recordings.ts';
import { type Route, BASE, VIEWS, href, match } from '../../app/src/routes.ts';

/** Who sees a view: an admin (the `--dev` server's browser, or `just dev-login`'s frank); an admin
 * on a server with sign-in (a person's own pages and the people's: a `--dev` server's browser is no
 * person, and says so); or anyone signed out, on a server with sign-in. */
export type Who = 'admin' | 'login' | 'signed-out';

/** How a view is visited: its URL under the server, the test ids of which one shows once it is shown
 * (`a|b`), and who sees it. */
export interface Visit {
  readonly path: string;
  readonly ready: string;
  readonly who: Who;
}

/** What a route's parameters are: a terminal target an admin can open, the signed-in user's id, and
 * a live session of that target's to join (null: none, and the join view shows a failed one). The
 * session is opened at the widest width of the run: a viewer's terminal is the size its
 * controller's window gave it, so at the narrower widths it is wider than the viewer's box, which
 * scrolls to show all of it and must cut nothing off. */
export interface Samples {
  readonly target: string;
  readonly user: string;
  readonly session: string | null;
}

// For the harness, which imports this module alone.
export { BASE, href };

const NO_ID = '000000000000000000000000';

/** Each view's visit. A view whose route has an id is visited with one that is no such thing where
 * there is none to take (a confirmation, a recording): its page says so, a state a person meets. */
export function visits(s: Samples): Record<Route['view'], Visit> {
  const at = (route: Route, ready: string, who: Who = 'admin'): Visit => ({ path: href(route), ready, who });
  return {
    home: at({ view: 'home', q: '' }, 'salsa-targets-list|salsa-targets-empty'),
    'sign-in': at({ view: 'sign-in', returnTo: null, loginError: null }, 'app-sign-in-oidc', 'signed-out'),
    session: at({ view: 'session', target: s.target }, 'app-session-terminal'),
    join: at({ view: 'join', session: s.session ?? `s-${NO_ID}`, kind: 'terminal' }, 'app-session-terminal'),
    preferences: at({ view: 'preferences' }, 'app-prefs-form'),
    mine: at({ view: 'mine' }, 'app-mine-tokens-empty|app-mine-tokens-table', 'login'),
    consent: at({ view: 'consent', id: `ar-${NO_ID}` }, 'app-consent-gone|app-consent-refused|app-consent-error|app-consent-request', 'login'),
    inbox: at({ view: 'inbox' }, 'app-inbox-confirms'),
    runs: at({ view: 'runs' }, 'app-runs-needs|app-runs-empty'),
    skills: at({ view: 'skills' }, 'app-skills-list|app-skills-empty'),
    confirm: at({ view: 'confirm', id: `ap-${NO_ID}` }, 'app-confirm-gone'),
    gallery: at({ view: 'gallery' }, 'app-gallery'),
    'admin-targets': at({ view: 'admin-targets', q: '' }, 'app-admin-table'),
    'admin-new': at({ view: 'admin-new', from: null }, 'app-admin-save'),
    'admin-target': at({ view: 'admin-target', name: s.target }, 'app-admin-read-only|app-admin-save'),
    'admin-keys': at({ view: 'admin-keys' }, 'app-keys-table|app-keys-empty'),
    'admin-users': at({ view: 'admin-users', q: '' }, 'app-admin-users-table', 'login'),
    'admin-user': at({ view: 'admin-user', id: s.user }, 'app-admin-user-form', 'login'),
    'admin-roles': at({ view: 'admin-roles' }, 'app-admin-roles-table|app-admin-roles-empty'),
    'admin-agents': at({ view: 'admin-agents' }, 'app-agents-count'),
    'admin-agent-new': at({ view: 'admin-agent-new' }, 'app-agents-new-save'),
    'admin-policy': at({ view: 'admin-policy' }, 'app-policy-text'),
    'admin-clients': at({ view: 'admin-clients' }, 'app-clients-count'),
    'admin-providers': at({ view: 'admin-providers' }, 'app-providers-table|app-providers-empty'),
    'admin-tokens': at({ view: 'admin-tokens' }, 'app-tokens-count'),
    'admin-settings': at({ view: 'admin-settings' }, 'app-settings-budgets'),
    'admin-nodes': at({ view: 'admin-nodes' }, 'app-nodes-count'),
    'admin-operations': at({ view: 'admin-operations' }, 'app-ops-cert'),
    'first-run': at({ view: 'first-run' }, 'app-first-run-done', 'signed-out'),
    invite: at({ view: 'invite' }, 'app-invite-refused', 'signed-out'),
    recordings: at({ view: 'recordings', filter: filterOf(new URLSearchParams()) }, 'salsa-recordings-count'),
    recording: at({ view: 'recording', id: `s-${NO_ID}` }, 'app-recording-missing'),
    live: at({ view: 'live' }, 'app-live-grid|app-live-table|app-live-empty'),
    audit: at({ view: 'audit', filter: auditFilterOf(new URLSearchParams()) }, 'app-audit-table'),
    // `href` of not-found is home (nothing links to it): a path that is no route's.
    'not-found': { path: `${BASE}nothing/here`, ready: 'app-not-found', who: 'admin' },
  };
}

/** Every view of the router, with its visit: throws for one `visits` doesn't have. */
export function routeVisits(s: Samples): { readonly view: Route['view']; readonly visit: Visit }[] {
  const all = visits(s);
  const missing = VIEWS.filter((v) => all[v] === undefined);
  if (missing.length > 0) throw new Error(`app-overflow-helpers.ts has no visit for the view(s) ${missing.join(', ')} of routes.ts`);
  return VIEWS.map((view) => ({ view, visit: all[view] }));
}

/** The view the router gives a URL (where a visit's page ended up). */
export function viewAt(url: string): Route['view'] {
  const u = new URL(url);
  return match(u.pathname, u.search).view;
}

/**
 * Whether the page shows its view (passed to `page.evaluate` with a visit's `ready` split at `|`,
 * so it is self-contained): `shown` once one of `names` shows with nothing loading (no
 * `app-loading`, no list element of Salsa's loading, its `state`, and no session element still
 * connecting, its `status`: a terminal fits itself to its box once it is open); `app-not-found`
 * when the page says there is no such thing, or that this person may not use it; else null. Test
 * ids are looked for through open shadow roots, as Playwright's `getByTestId` does.
 */
export function settled(names: readonly string[]): 'shown' | 'app-not-found' | null {
  const seen = (el: Element) => el.getClientRects().length > 0 && getComputedStyle(el).visibility !== 'hidden';
  const found: string[] = [];
  const walk = (root: Document | ShadowRoot) => {
    for (const el of root.querySelectorAll('*')) {
      const id = el.getAttribute('data-testid');
      if (id !== null && seen(el)) found.push(id);
      const own = el as Element & { state?: unknown; status?: { status?: unknown } };
      if (el.tagName.startsWith('SALSA-') && (/^(idle|loading)$/.test(String(own.state)) || /^(idle|connecting|reconnecting)$/.test(String(own.status?.status)))) {
        found.push('app-loading');
      }
      if (el.shadowRoot) walk(el.shadowRoot);
    }
  };
  walk(document);
  if (found.includes('app-not-found') && !names.includes('app-not-found')) return 'app-not-found';
  return !found.includes('app-loading') && names.some((n) => found.includes(n)) ? 'shown' : null;
}

/** Waits for the page's next frame but one, once its fonts have loaded (passed to `page.evaluate`):
 * what a load or a width changed is laid out by then. */
export function laidOut(): Promise<void> {
  return document.fonts.ready.then(() => new Promise<void>((r) => requestAnimationFrame(() => requestAnimationFrame(() => r()))));
}

export type Kind = 'page' | 'clips' | 'past' | 'scrolls' | 'scrollbar' | 'truncates';

/** One thing found: what it is, the element (its test id, or its tag in the nearest test id), and by
 * how many CSS px it overflows; for a box, the widest thing in it; for a scrollbar, the outermost
 * thing outside its box that it resizes, and by `by` px. */
export interface Found {
  readonly kind: Kind;
  readonly what: string;
  readonly by: number;
  readonly widest?: string;
  readonly resizes?: string;
}

/** What the page at its window's width holds: the window's width, and what was found. */
export interface Measure {
  readonly width: number;
  readonly found: readonly Found[];
}

/** The window width from which every table, tab strip and toolbar fits without scrolling sideways
 * in its box: a desktop's, which the app's tests hold tables to (app-runs.spec.ts). */
export const FITS_FROM = 1280;

/** The boxes made to scroll sideways at any width, by their test ids: what they hold may be more
 * than a window's width, and they keep the part a person is at in view. `app-tabs`: the tabs above
 * a session's screen, one per session open in the page, which scroll with the selected one in view.
 * Their scrollbar still counts (`scrollbar`). */
const SCROLLS_BY_DESIGN: readonly string[] = ['app-tabs'];

/** Whether `f`, found at `width`, is an overflow (not one by design). */
export function counts(f: Found, width: number): boolean {
  if (f.kind === 'truncates') return false;
  if (f.kind === 'scrolls') return width >= FITS_FROM && !SCROLLS_BY_DESIGN.includes(f.what);
  return true;
}

/** `m`'s finds, each on a line, those that count marked `✗`, the rest `·`. */
export function describe(m: Measure): string[] {
  return m.found.map(
    (f) =>
      `${counts(f, m.width) ? '✗' : '·'} ${f.kind} ${f.what} by ${f.by} px${f.widest ? ` (widest inside: ${f.widest})` : ''}${f.resizes ? ` (it resizes ${f.resizes})` : ''}`,
  );
}

/**
 * Measures the page as it is (passed to `page.evaluate`, so it is self-contained). Walks the
 * document and the open shadow roots; skips what isn't drawn and what is a pixel or less (a
 * visually hidden label).
 */
export function measure(): Measure {
  const W = document.documentElement.clientWidth;
  const found: Found[] = [];
  const els: Element[] = [];
  const walk = (root: Document | ShadowRoot) => {
    for (const el of root.querySelectorAll('*')) {
      els.push(el);
      if (el.shadowRoot) walk(el.shadowRoot);
    }
  };
  walk(document);
  const parentOf = (el: Element): Element | null => el.parentElement ?? ((el.getRootNode() as ShadowRoot).host || null);
  const name = (el: Element): string => {
    const own = el.getAttribute('data-testid');
    if (own) return own;
    const tag = el.tagName.toLowerCase() + (el.classList[0] ? `.${el.classList[0]}` : '');
    for (let p = parentOf(el); p; p = parentOf(p)) {
      const id = p.getAttribute('data-testid');
      if (id) return `${tag} in ${id}`;
    }
    return tag;
  };
  const style = new Map<Element, CSSStyleDeclaration>();
  const css = (el: Element) => {
    let s = style.get(el);
    if (!s) style.set(el, (s = getComputedStyle(el)));
    return s;
  };
  const drawn = (el: Element, r: DOMRect) => r.width > 1 && r.height > 1 && css(el).visibility !== 'hidden' && css(el).display !== 'contents';
  const boxes = (ox: string) => ox !== 'visible';
  /** The widest element inside `box` that reaches past its right edge. */
  const widest = (box: Element, right: number): string | undefined => {
    let best: Element | null = null;
    let most = right + 1;
    for (const el of box.querySelectorAll('*')) {
      const r = el.getBoundingClientRect();
      if (r.right > most && drawn(el, r)) {
        most = r.right;
        best = el;
      }
    }
    return best ? `${name(best)}, ${Math.round(best.getBoundingClientRect().width)} px wide` : undefined;
  };
  const root = document.documentElement;
  const pastEdge: Element[] = [];
  for (const el of els) {
    if (el === root || el === document.body) continue;
    const r = el.getBoundingClientRect();
    if (!drawn(el, r)) continue;
    const s = css(el);
    const over = el.scrollWidth - el.clientWidth;
    if (el.clientWidth > 0 && over > 1 && boxes(s.overflowX)) {
      const kind: Kind = s.overflowX === 'auto' || s.overflowX === 'scroll' ? 'scrolls' : s.textOverflow === 'ellipsis' ? 'truncates' : 'clips';
      const w = kind === 'truncates' ? undefined : widest(el, r.right);
      found.push({ kind, what: name(el), by: over, ...(w && { widest: w }) });
    }
    if (r.right > W + 1 && r.left < W) {
      let inBox = false;
      for (let p = parentOf(el); p && p !== root && p !== document.body; p = parentOf(p)) {
        if (boxes(css(p).overflowX)) {
          inBox = true;
          break;
        }
      }
      // Fixed things are the window's, not the page's: they don't scroll it.
      if (!inBox && s.position !== 'fixed') pastEdge.push(el);
    }
  }
  // An element past the edge whose parent is too is one thing: the outermost names it.
  const past = new Set(pastEdge);
  for (const el of pastEdge) {
    const p = parentOf(el);
    if (p && past.has(p)) continue;
    found.push({ kind: 'past', what: name(el), by: Math.round(el.getBoundingClientRect().right - W) });
  }
  found.push(...scrollbars());
  const scroll = root.scrollWidth - root.clientWidth;
  if (scroll > 0) found.unshift({ kind: 'page', what: 'the page', by: scroll });
  return { width: W, found };

  /**
   * `scrollbar`: each box with an axis that scrolls only when it must (`overflow-x` or `-y: auto`),
   * measured with that axis's scrollbar (`scroll`) and without (`hidden`), every other such axis
   * (the page's too) held as it is now, so that only this scrollbar comes and goes. A box whose
   * scrollbar takes no room (hidden, overlaid, `scrollbar-width: none`, a stable gutter) changes
   * nothing. What changes size is looked for outside the box: its own children reflow by design,
   * and its ancestors grow with it, as the page grows with what it holds. All of it happens in one
   * task, and each box is put back as it was: the page never draws a frame of it, and its resize
   * observers see nothing.
   */
  function scrollbars(): Found[] {
    type Axis = 'overflow-x' | 'overflow-y';
    const shown = els.filter((el) => el !== root && drawn(el, el.getBoundingClientRect())) as HTMLElement[];
    const px = (v: string) => parseFloat(v) || 0;
    /** The room `el`'s scrollbar of `axis` takes now: none when it shows none. */
    const bar = (el: HTMLElement, axis: Axis): number => {
      if (el === root) return axis === 'overflow-x' ? innerHeight - root.clientHeight : innerWidth - root.clientWidth;
      const s = css(el);
      return axis === 'overflow-x'
        ? el.offsetHeight - el.clientHeight - Math.round(px(s.borderTopWidth) + px(s.borderBottomWidth))
        : el.offsetWidth - el.clientWidth - Math.round(px(s.borderLeftWidth) + px(s.borderRightWidth));
    };
    /** Whether `el` is inside `box`, across shadow roots. */
    const inside = (el: Element, box: Element): boolean => {
      for (let p = parentOf(el); p; p = parentOf(p)) if (p === box) return true;
      return false;
    };
    // Each axis that scrolls only when it must, and the page's (`visible` on the root is the
    // window's `auto`), with what it is set to now and what holds it as it is.
    const axes: { el: HTMLElement; axis: Axis; was: string; priority: string; now: string }[] = [];
    for (const el of [root, ...shown]) {
      for (const axis of ['overflow-x', 'overflow-y'] as const) {
        const v = css(el).getPropertyValue(axis);
        if (v !== 'auto' && !(el === root && v === 'visible')) continue;
        axes.push({ el, axis, was: el.style.getPropertyValue(axis), priority: el.style.getPropertyPriority(axis), now: bar(el, axis) > 0 ? 'scroll' : 'hidden' });
      }
    }
    const offsets = axes.map((a) => [a.el.scrollLeft, a.el.scrollTop] as const);
    const out: Found[] = [];
    try {
      for (const a of axes) a.el.style.setProperty(a.axis, a.now, 'important');
      for (const a of axes) {
        if (a.el === root) continue;
        const outside = shown.filter((el) => el !== a.el && !inside(el, a.el) && !inside(a.el, el));
        const sizes = (v: string): DOMRect[] => {
          a.el.style.setProperty(a.axis, v, 'important');
          return outside.map((el) => el.getBoundingClientRect());
        };
        const without = sizes('hidden');
        const withBar = sizes('scroll');
        a.el.style.setProperty(a.axis, a.now, 'important');
        const resized = new Map<Element, number>();
        outside.forEach((el, k) => {
          const d = Math.max(Math.abs(withBar[k]!.width - without[k]!.width), Math.abs(withBar[k]!.height - without[k]!.height));
          if (d > 0.5) resized.set(el, d);
        });
        if (resized.size === 0) continue;
        // Named by the outermost thing it resizes, by the most anything outside it changed.
        const outer = [...resized.keys()].find((el) => {
          const p = parentOf(el);
          return !(p && resized.has(p));
        })!;
        const what = a.axis === 'overflow-x' ? name(a.el) : `${name(a.el)} (up and down)`;
        out.push({ kind: 'scrollbar', what, by: Math.round(Math.max(...resized.values())), resizes: name(outer) });
      }
    } finally {
      for (const a of axes) {
        if (a.was) a.el.style.setProperty(a.axis, a.was, a.priority);
        else a.el.style.removeProperty(a.axis);
      }
      axes.forEach((a, k) => {
        a.el.scrollLeft = offsets[k]![0];
        a.el.scrollTop = offsets[k]![1];
      });
    }
    return out;
  }
}

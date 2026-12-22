// The side navigation's shape, with no DOM at import: which form the window's width
// gives it, and whether it is collapsed to its icons.
//
// - `wide` (1024 px and up): a column beside the page, whole (icons and names) or collapsed to its
//   icons, by its button. The choice is kept on the device, as the theme is (theme.ts): in
//   localStorage, read before the first render. There are two choices, one for the pages
//   (`salsa.nav`) and one for a session (`salsa.nav.session`), each `collapsed` or `expanded` (no
//   key: the default). The pages' default is whole, a session's collapsed, so that its screen has
//   the room; what a person chooses in a session is for sessions, and elsewhere for the pages.
// - `narrow` (640 px to 1023): always the icons, beside the page. Its button opens the whole
//   navigation over the page for now, and nothing is kept.
// - `phone` (under 640 px): a bar across the top, whose menu button opens the navigation over the
//   page.

export type Layout = 'phone' | 'narrow' | 'wide';

/** Where a choice holds: a session (the workspace), or every other page. */
export type Where = 'pages' | 'session';

export const NAV_KEYS = { pages: 'salsa.nav', session: 'salsa.nav.session' } as const;

/** The widths (CSS px) from which the navigation is beside the page, and whole. */
export const NARROW_FROM = 640;
export const WIDE_FROM = 1024;
const from = (width: number) => matchMedia(`(min-width: ${width}px)`);

/** Whether the navigation shows as its icons alone, beside the page: `choice` is what the person
 * chose for `where` (null: nothing yet). Only a wide window has a choice. */
export function collapsedIn(layout: Layout, where: Where, choice: boolean | null): boolean {
  if (layout !== 'wide') return true;
  return choice ?? where === 'session';
}

/** The choice kept for `where`: collapsed (true), expanded (false), or none (null). */
export function storedNav(where: Where): boolean | null {
  let value: string | null = null;
  try {
    value = localStorage.getItem(NAV_KEYS[where]);
  } catch {
    // Storage refused (a sandboxed frame, say): the default.
  }
  return value === 'collapsed' ? true : value === 'expanded' ? false : null;
}

/** Keeps the choice for `where`. */
export function setNav(where: Where, collapsed: boolean): void {
  try {
    localStorage.setItem(NAV_KEYS[where], collapsed ? 'collapsed' : 'expanded');
  } catch {
    // Not kept, but shown.
  }
}

/** The form the window's width gives the navigation now. */
export function currentLayout(): Layout {
  return from(WIDE_FROM).matches ? 'wide' : from(NARROW_FROM).matches ? 'narrow' : 'phone';
}

/** Calls `listener` when the window's width changes the layout; the returned function stops it. */
export function onLayout(listener: (layout: Layout) => void): () => void {
  const queries = [from(WIDE_FROM), from(NARROW_FROM)];
  const changed = () => listener(currentLayout());
  for (const query of queries) query.addEventListener('change', changed);
  return () => {
    for (const query of queries) query.removeEventListener('change', changed);
  };
}

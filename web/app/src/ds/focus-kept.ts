// The focus in a list whose items come and go on their own (the inbox's confirmations and agents'
// sessions, a confirmation's own page): when the element that has the focus goes with its item
// (decided here or elsewhere, expired, ended), the focus goes to the same kind of control in the
// item now at its place, else in the last item, else to `fallback`, so that a person on the
// keyboard keeps their place instead of being dropped on the page's body. A focused control of the
// list's own, in no item (a Show more, a Retry), that goes goes to `fallback`: it isn't the first
// item's (Show more's last press sent the focus to the top). Removing a focused
// element moves the focus to the body with no event, so the check runs after each render that
// `deps` names. Where the focus is comes from `focusin`, listened to from the first render on: a
// listener added after paint (useEffect) missed a Tab pressed at once, as a test does.

import { useLayoutEffect, useRef } from 'preact/hooks';

export interface FocusKept {
  /** The list's element (its section), once rendered. */
  readonly root: () => HTMLElement | null;
  /** Selects the list's items inside `root`. */
  readonly item: string;
  /** Selects, inside an item, the control the focus goes to. */
  readonly control: string;
  /** The id of the element the focus goes to when no item has such a control (the list's
   * heading, which has tabIndex -1), or that element. */
  readonly fallback: string | (() => HTMLElement | null);
}

export function useFocusKept({ root, item, control, fallback }: FocusKept, deps: readonly unknown[]): void {
  // The focused element inside the list, and its item's place (-1: in none), as of the last focus
  // or render.
  const last = useRef<{ readonly el: Element; readonly at: number } | null>(null);
  const note = () => {
    const box = root();
    const active = document.activeElement;
    if (box === null || active === null || !box.contains(active)) {
      last.current = null;
      return;
    }
    const at = Array.from(box.querySelectorAll(item)).findIndex((i) => i.contains(active));
    last.current = { el: active, at };
  };
  useLayoutEffect(() => {
    document.addEventListener('focusin', note);
    return () => document.removeEventListener('focusin', note);
  }, []);
  useLayoutEffect(() => {
    const was = last.current;
    const box = root();
    const lost = document.activeElement === null || document.activeElement === document.body;
    if (was !== null && box !== null && lost && !was.el.isConnected) {
      const items = box.querySelectorAll(item);
      const kept = was.at < 0 ? null : items[Math.min(was.at, items.length - 1)]?.querySelector<HTMLElement>(control);
      const next = kept ?? (typeof fallback === 'string' ? document.getElementById(fallback) : fallback());
      next?.focus();
    }
    note();
  }, deps);
}

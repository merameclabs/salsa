// The menu: the WAI-ARIA APG menu button. The button has
// aria-haspopup="menu", aria-expanded and aria-controls; the menu's items are menuitem,
// menuitemradio or menuitemcheckbox, with a roving tabindex. Choosing a checkbox item
// toggles it (its `onSelect`) and closes the menu, the focus back on the button.
//
// - Enter, Space or ArrowDown opens the menu on its first item, ArrowUp on its last. A click opens
//   it on the first.
// - ArrowDown and ArrowUp move, wrapping; Home and End go to the ends.
// - Enter or Space activates an item and closes the menu, the focus back on the button.
// - Escape closes it, the focus back on the button. Tab (or Shift+Tab) closes it and moves on, as
//   does a click outside.
//
// The list is always rendered (hidden while closed), so that the key handler that opens it can
// focus an item at once: focusing from an effect raced fast keys (the stack's spike).
//
// The open list sits under its button, aligned to the button's start edge, unless that would put
// it past either edge of the window: then it is aligned to the button's end edge (a button near
// the window's end). A list that would run past the window's foot sits above its button instead,
// when it fits there (the user's menu, at the foot of the side navigation).
//
// The open list is a popover (the top layer), placed in the window from its button's box and
// kept there while anything scrolls: a box that scrolls or clips around the button (a table's
// region: a one-row table's row menu) never cuts it off.

import { type ComponentChildren, Fragment } from 'preact';
import { useEffect, useRef, useState } from 'preact/hooks';

import { Icon } from './icon.tsx';
import { chevronDown } from './icons.ts';

export interface MenuItem {
  readonly id: string;
  readonly text: string;
  readonly kind?: 'item' | 'radio' | 'checkbox';
  /** A menuitemradio's or a menuitemcheckbox's state. */
  readonly checked?: boolean;
  /** The label of the group a radio item opens (the first of its group says it). */
  readonly group?: string;
  /** A separator before this item. */
  readonly separated?: boolean;
  readonly testId?: string;
  readonly onSelect: () => void;
}

export interface MenuProps {
  /** The button's content, which is its accessible name. */
  readonly button: ComponentChildren;
  readonly items: readonly MenuItem[];
  /** The button's test id, its `id` unless named here; its wrapper's is `${testId}-wrap`. */
  readonly testId?: string;
  readonly listTestId?: string;
  /** The ids of the button and the menu. */
  readonly id: string;
  /** The button's tooltip, when its content may be cut short or is an icon alone. */
  readonly tip?: string | undefined;
  /** The button's classes after `ds-button`: `secondary` by default (an icon
   * button's). */
  readonly className?: string;
  /** The chevron after the button's content: false for an icon button, whose icon says it. */
  readonly chevron?: boolean;
  /** A line under the items, which describes the menu (the escape chord's hint).
   * It isn't an item: hidden from the accessibility tree inside the menu, it is the menu's
   * description, and the caller may point others' `aria-describedby` at its id. */
  readonly note?: { readonly id: string; readonly text: string; readonly testId?: string };
}

/** The space between the button and its list, in pixels (`--salsa-space-1`). */
const GAP = 4;

/** Places the open `list` in the window by its `button`: aligned to the button's start edge, or to
 * its end edge if the start's runs out of the window; under the button, or above it if under runs
 * out of the window's foot and above doesn't run out of its head. */
function place(list: HTMLElement, button: HTMLElement): void {
  list.style.left = '0';
  list.style.top = '0';
  const at = button.getBoundingClientRect();
  const width = document.documentElement.clientWidth;
  const height = document.documentElement.clientHeight;
  const box = list.getBoundingClientRect();
  let left = at.left;
  if (left < 0 || left + box.width > width) {
    left = at.right - box.width;
  }
  let top = at.bottom + GAP;
  if (top + box.height > height && at.top - GAP - box.height >= 0) {
    top = at.top - GAP - box.height;
  }
  list.style.left = `${Math.max(0, Math.min(left, width - box.width))}px`;
  list.style.top = `${top}px`;
}

/** Shows `list` in the top layer, where the browser has popovers (all that Salsa supports). */
function show(list: HTMLElement): void {
  list.hidden = false;
  if (typeof list.showPopover === 'function' && !list.matches(':popover-open')) list.showPopover();
}

function hide(list: HTMLElement): void {
  if (typeof list.hidePopover === 'function' && list.matches(':popover-open')) list.hidePopover();
  list.hidden = true;
}

export function Menu({ button, items, id, testId = id, listTestId, tip, className, chevron = true, note }: MenuProps) {
  const [open, setOpen] = useState(false);
  const [active, setActive] = useState(0);
  const root = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const listId = `${id}-menu`;

  const itemAt = (i: number) => list.current?.querySelectorAll<HTMLElement>('[role^="menuitem"]')[i] ?? null;

  /** Opens on item `i`, focused now. */
  const move = (i: number) => {
    const at = (i + items.length) % items.length;
    setActive(at);
    itemAt(at)?.focus();
  };
  const openAt = (i: number) => {
    if (list.current) {
      show(list.current);
      if (trigger.current) place(list.current, trigger.current);
    }
    setOpen(true);
    move(i);
  };
  const close = (refocus: boolean) => {
    if (list.current) hide(list.current);
    setOpen(false);
    if (refocus) trigger.current?.focus();
  };
  const choose = (i: number) => {
    const item = items[i];
    close(true);
    item?.onSelect();
  };

  // A click outside closes it.
  useEffect(() => {
    if (!open) return undefined;
    const outside = (e: PointerEvent) => {
      if (root.current && !root.current.contains(e.target as Node)) close(false);
    };
    // It stays by its button while the page or a box around it scrolls, or the window resizes.
    const follow = () => {
      if (list.current && trigger.current) place(list.current, trigger.current);
    };
    document.addEventListener('pointerdown', outside, true);
    document.addEventListener('scroll', follow, true);
    window.addEventListener('resize', follow);
    return () => {
      document.removeEventListener('pointerdown', outside, true);
      document.removeEventListener('scroll', follow, true);
      window.removeEventListener('resize', follow);
    };
  }, [open]);

  const onButtonKey = (e: KeyboardEvent) => {
    if (e.key === 'Enter' || e.key === ' ' || e.key === 'ArrowDown') {
      e.preventDefault();
      openAt(0);
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      openAt(items.length - 1);
    }
  };

  const onItemKey = (e: KeyboardEvent, i: number) => {
    switch (e.key) {
      case 'ArrowDown':
        e.preventDefault();
        move(i + 1);
        break;
      case 'ArrowUp':
        e.preventDefault();
        move(i - 1);
        break;
      case 'Home':
        e.preventDefault();
        move(0);
        break;
      case 'End':
        e.preventDefault();
        move(items.length - 1);
        break;
      case 'Enter':
      case ' ':
        e.preventDefault();
        choose(i);
        break;
      case 'Escape':
        e.preventDefault();
        close(true);
        break;
      default:
        break;
    }
  };

  // The focus leaving the menu (Tab, Shift+Tab, or anywhere else) closes it.
  const onFocusOut = (e: FocusEvent) => {
    if (!open) return;
    const to = e.relatedTarget as Node | null;
    if (to === null || !list.current?.contains(to)) close(false);
  };

  return (
    <div class="ds-menu" ref={root} data-testid={`${testId}-wrap`}>
      <button
        type="button"
        ref={trigger}
        id={id}
        class={`ds-button ${className ?? 'secondary'}`}
        aria-haspopup="menu"
        aria-expanded={open ? 'true' : 'false'}
        aria-controls={listId}
        data-testid={testId}
        title={tip}
        onKeyDown={onButtonKey}
        onClick={() => (open ? close(true) : openAt(0))}
      >
        {button}
        {chevron && <Icon icon={chevronDown} />}
      </button>
      <div
        role="menu"
        id={listId}
        aria-labelledby={id}
        aria-describedby={note?.id}
        hidden={!open}
        {...{ popover: 'manual' }}
        ref={list}
        data-testid={listTestId}
        onFocusOut={onFocusOut}
      >
        {items.map((item, i) => (
          <Fragment key={item.id}>
            {item.separated === true && <div role="separator" />}
            {item.group !== undefined && (
              <div class="ds-group-label" aria-hidden="true">
                {item.group}
              </div>
            )}
            <div
              role={item.kind === 'radio' ? 'menuitemradio' : item.kind === 'checkbox' ? 'menuitemcheckbox' : 'menuitem'}
              aria-checked={item.kind === 'radio' || item.kind === 'checkbox' ? (item.checked === true ? 'true' : 'false') : undefined}
              tabIndex={i === active ? 0 : -1}
              data-testid={item.testId}
              onKeyDown={(e) => onItemKey(e, i)}
              onClick={() => choose(i)}
            >
              {item.text}
            </div>
          </Fragment>
        ))}
        {note !== undefined && (
          <p class="ds-menu-note" id={note.id} aria-hidden="true" data-testid={note.testId}>
            {note.text}
          </p>
        )}
      </div>
    </div>
  );
}

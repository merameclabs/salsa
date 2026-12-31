// Tabs: the WAI-ARIA APG tabs pattern, horizontal, with automatic
// activation.
//
// - The list is `role="tablist"` with its `aria-label`; each tab a `<button role="tab">` with
//   `aria-selected` and `aria-controls`, and a roving tabindex (0 on the selected tab); each panel
//   (`TabPanel`) is `role="tabpanel"`, labelled by its tab, and `hidden` unless selected.
// - ArrowLeft and ArrowRight move and select, wrapping; Home and End go to the ends. Delete closes
//   the focused tab when the caller gives `onClose`, and the newly selected tab takes the focus.
//   Enter and Space call `onEnter` when the caller gives it.
// - The caller keeps the selection. A tab's label is the caller's, with an optional status word
//   read with it: shown when it is `urgent` (a session that waits for the person), else read alone, and its state shown by
//   a dot (`dataStatus`) and the label cut short with its whole in the tooltip.
// - A tab may have an icon (its kind), and with `onClose` a close button beside it, for the
//   mouse: `aria-hidden` and out of the Tab order, because a tablist holds tabs alone, and Delete on
//   the tab closes it from the keyboard (its `aria-keyshortcuts`). A press on it doesn't take the
//   focus (which would fall to `<body>` as the tab goes): the focus stays where it was, and if it
//   was nowhere, it goes to the selected tab.
// - The selected tab is scrolled into the list's view when the list scrolls (a list that keeps its
//   tabs' names whole, wider than its room: the workspace's bar), and the wheel scrolls the list.

import type { ComponentChildren } from 'preact';
import { useLayoutEffect, useRef } from 'preact/hooks';

import { Icon } from './icon.tsx';
import { type Path, x } from './icons.ts';

export interface Tab {
  readonly key: string;
  readonly label: string;
  /** A word shown after the label and read with it ("reconnecting"); none when undefined. */
  readonly status?: string;
  /** The status word shows (rather than being read alone). */
  readonly urgent?: boolean;
  /** `data-status` on the tab, for a caller's styles and tests; with it, the tab has a dot. */
  readonly dataStatus?: string;
  /** The tab's kind, as an icon before its label. */
  readonly icon?: Path;
  readonly testId?: string;
  /** The close button's tooltip ("Close web-1") and test id, when the list has `onClose`. */
  readonly closeLabel?: string;
  readonly closeTestId?: string;
}

export interface TabsProps {
  /** The ids' prefix: a tab is `ID-tab-KEY`, its panel `ID-panel-KEY`. */
  readonly id: string;
  readonly label: string;
  readonly tabs: readonly Tab[];
  readonly selected: string | null;
  readonly onSelect: (key: string) => void;
  readonly onClose?: (key: string) => void;
  readonly onEnter?: (key: string) => void;
  readonly testId?: string;
}

/** A key as an id's part: what an id can't hold becomes `_`. */
export function safeId(key: string): string {
  return key.replace(/[^A-Za-z0-9_-]/g, '_');
}

/** A tab's id and its panel's, from the list's id and the tab's key. */
export function tabId(id: string, key: string): string {
  return `${id}-tab-${safeId(key)}`;
}

export function panelId(id: string, key: string): string {
  return `${id}-panel-${safeId(key)}`;
}

export function Tabs({ id, label, tabs, selected, onSelect, onClose, onEnter, testId }: TabsProps) {
  /** The key of the tab Delete closed: the selected one takes the focus once the caller's render
   * has removed it. A layout effect, at that render's commit: a passive one waits for a frame, and
   * Preact runs an earlier render's pending passive effect first, which would see the closed tab
   * still selected and spend the refocus on it. */
  const refocus = useRef<string | null>(null);
  /** The key of the tab its close button closed: the selected one takes the focus then only if the
   * focus is nowhere. */
  const clicked = useRef<string | null>(null);
  const list = useRef<HTMLDivElement>(null);

  useLayoutEffect(() => {
    const closed = refocus.current;
    if (closed === null || selected === closed || tabs.some((tab) => tab.key === closed)) return;
    refocus.current = null;
    if (selected !== null) document.getElementById(tabId(id, selected))?.focus();
  });

  useLayoutEffect(() => {
    const closed = clicked.current;
    if (closed === null || tabs.some((tab) => tab.key === closed)) return;
    clicked.current = null;
    const at = document.activeElement;
    if (selected !== null && (at === null || at === document.body)) document.getElementById(tabId(id, selected))?.focus();
  });

  // The selected tab, whole in the list's view: when the selection changes, a tab opens or the
  // list's room changes (the window's width, the agent panel). Not when another tab closes, which
  // would take the list from where the person scrolled it.
  const reveal = () => {
    const box = list.current;
    const tab = selected === null ? null : document.getElementById(tabId(id, selected))?.parentElement;
    if (box === null || tab == null || box.scrollWidth <= box.clientWidth) return;
    const rect = tab.getBoundingClientRect();
    const start = rect.left - box.getBoundingClientRect().left - box.clientLeft + box.scrollLeft;
    const end = start + rect.width;
    if (start < box.scrollLeft) box.scrollLeft = start;
    else if (end > box.scrollLeft + box.clientWidth) box.scrollLeft = end - box.clientWidth;
  };
  const revealRef = useRef(reveal);
  revealRef.current = reveal;
  /** The tabs' count, and how many times it grew. */
  const count = useRef({ tabs: tabs.length, opened: 0 });
  if (tabs.length > count.current.tabs) count.current.opened += 1;
  count.current.tabs = tabs.length;
  useLayoutEffect(reveal, [selected, count.current.opened]);
  useLayoutEffect(() => {
    const box = list.current;
    if (box === null || typeof ResizeObserver === 'undefined') return undefined;
    let width = box.clientWidth;
    const watch = new ResizeObserver(() => {
      if (box.clientWidth === width) return;
      width = box.clientWidth;
      revealRef.current();
    });
    watch.observe(box);
    return () => watch.disconnect();
  }, []);

  // The wheel scrolls a list wider than its room sideways (it has no scrollbar to drag: one would
  // take the bar's height as the tabs start to scroll, and resize the screen under it).
  const onWheel = (e: WheelEvent) => {
    const box = list.current;
    if (box === null || box.scrollWidth <= box.clientWidth || Math.abs(e.deltaY) <= Math.abs(e.deltaX)) return;
    e.preventDefault();
    box.scrollLeft += e.deltaMode === 1 ? e.deltaY * 16 : e.deltaY;
  };

  const go = (i: number) => {
    const at = (i + tabs.length) % tabs.length;
    const tab = tabs[at];
    if (tab === undefined) return;
    onSelect(tab.key);
    document.getElementById(tabId(id, tab.key))?.focus();
  };

  const onKey = (e: KeyboardEvent, i: number) => {
    const tab = tabs[i];
    if (tab === undefined) return;
    switch (e.key) {
      case 'ArrowRight':
        e.preventDefault();
        go(i + 1);
        break;
      case 'ArrowLeft':
        e.preventDefault();
        go(i - 1);
        break;
      case 'Home':
        e.preventDefault();
        go(0);
        break;
      case 'End':
        e.preventDefault();
        go(tabs.length - 1);
        break;
      case 'Delete':
        if (onClose === undefined) return;
        e.preventDefault();
        refocus.current = tab.key;
        onClose(tab.key);
        break;
      case 'Enter':
      case ' ':
        if (onEnter === undefined) return;
        e.preventDefault();
        onEnter(tab.key);
        break;
      default:
        break;
    }
  };

  return (
    <div class="ds-tabs" role="tablist" aria-label={label} data-testid={testId} ref={list} onWheel={onWheel}>
      {tabs.map((tab, i) => {
        const on = tab.key === selected;
        return (
          <div class="ds-tab" key={tab.key} data-selected={on ? '' : undefined}>
            <button
              type="button"
              role="tab"
              id={tabId(id, tab.key)}
              aria-selected={on ? 'true' : 'false'}
              aria-controls={panelId(id, tab.key)}
              aria-label={tab.status === undefined ? undefined : `${tab.label}, ${tab.status}`}
              aria-keyshortcuts={onClose === undefined ? undefined : 'Delete'}
              tabIndex={on || (selected === null && i === 0) ? 0 : -1}
              title={tab.label}
              data-testid={tab.testId}
              data-status={tab.dataStatus}
              onKeyDown={(e) => onKey(e, i)}
              onClick={() => onSelect(tab.key)}
            >
              {tab.icon !== undefined && <Icon icon={tab.icon} />}
              {/* The name and the status word are read as one ("web-1, reconnecting"): the tab's label. */}
              <span class="ds-tab-text">
                <span class="ds-tab-label">{tab.label}</span>
                {tab.status !== undefined && (
                  <span class={`ds-tab-status${tab.urgent === true ? '' : ' visually-hidden'}`} aria-hidden="true">{`, ${tab.status}`}</span>
                )}
              </span>
              {tab.dataStatus !== undefined && <span class="ds-tab-dot" aria-hidden="true" />}
            </button>
            {onClose !== undefined && (
              <button
                type="button"
                class="ds-tab-close"
                tabIndex={-1}
                aria-hidden="true"
                title={tab.closeLabel}
                data-testid={tab.closeTestId}
                onMouseDown={(e) => e.preventDefault()}
                onClick={() => {
                  clicked.current = tab.key;
                  onClose(tab.key);
                }}
              >
                <Icon icon={x} />
              </button>
            )}
          </div>
        );
      })}
    </div>
  );
}

export interface TabPanelProps {
  readonly id: string;
  readonly tabKey: string;
  readonly selected: boolean;
  readonly testId?: string;
  /** In the Tab order itself (a panel with nothing focusable in it, as the APG says); otherwise
   * Tab from the list goes to the panel's first control. */
  readonly focusable?: boolean;
  readonly children?: ComponentChildren;
}

/** A tab's panel: labelled by its tab, and hidden unless selected. */
export function TabPanel({ id, tabKey, selected, testId, focusable, children }: TabPanelProps) {
  return (
    <div
      class="ds-tabpanel"
      role="tabpanel"
      id={panelId(id, tabKey)}
      aria-labelledby={tabId(id, tabKey)}
      hidden={!selected}
      tabIndex={focusable === true ? 0 : -1}
      data-testid={testId}
    >
      {children}
    </div>
  );
}

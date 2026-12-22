// What the Agents pages' tables share.
//
// - An agent's state: a pill, Active or Killed, and under a kill when it was made (and by whom,
//   where the row's list says). The test id is the cell's, whose text reads "Active" or "Killed
//   WHEN by WHO". Elements, not a component, so that a wrapping Table breaks the email in it as it
//   breaks its cells' text (Table's `breakable` doesn't look into a component).
// - A row's menu (⋯), as Connections' is: its actions beside the one that is the row's button.
// - A time in a table: whole where the column has room, and broken only between its day and its
//   hour where it hasn't (a tablet's width).
// - The focus after an action, on the row's button that took the used one's place, or on the row's
//   menu where the table is narrow and the button goes (`ds-table-spare`).

import { Icon } from '../ds/icon.tsx';
import { ellipsis } from '../ds/icons.ts';
import { Menu, type MenuItem } from '../ds/menu.tsx';
import { StatusPill } from '../ds/pill.tsx';
import { t } from '../messages/index.ts';
import { whenParts } from '../when.ts';

export function killState(killed: { readonly at: string; readonly by_who?: string } | null, testId: string) {
  return (
    <span class="agents-state" data-testid={testId}>
      {killed === null ? (
        <StatusPill tone="success">{t('admin-agents.state.active')}</StatusPill>
      ) : (
        <>
          <StatusPill tone="danger">{t('admin-agents.state.killed')}</StatusPill>{' '}
          <span class="agents-state-when">
            {timeOf(killed.at)}
            {killed.by_who !== undefined && ` ${t('admin-agents.state.killed.by', { who: killed.by_who })}`}
          </span>
        </>
      )}
    </span>
  );
}

/** A row's ⋯ menu, named "More actions for NAME"; its id and test id are `id`. */
export function RowMenu({ id, name, items }: { readonly id: string; readonly name: string; readonly items: readonly MenuItem[] }) {
  return (
    <Menu
      id={id}
      button={
        <>
          <Icon icon={ellipsis} />
          <span class="visually-hidden">{t('admin.actions.label', { name })}</span>
        </>
      }
      tip={t('admin.actions.label', { name })}
      className="quiet small icon"
      chevron={false}
      items={items}
    />
  );
}

/** A time in a table's cell: its day and its hour, each whole. */
export function timeOf(at: string) {
  const [day = '', hour] = whenParts(at);
  return (
    <time class="agents-when" dateTime={at}>
      {hour === undefined ? (
        day
      ) : (
        <>
          <span>{day.trimEnd()}</span> <span>{hour}</span>
        </>
      )}
    </time>
  );
}

/** A focusable element by its test id, once it is in the page. */
function byTestId(id: string): HTMLElement | null {
  return document.querySelector<HTMLElement>(`[data-testid="${CSS.escape(id)}"]`);
}

/** The element of test id `id`, or where it isn't shown (a spare button, gone at a tablet's width),
 * the row's menu of test id `menu`; null while `id` isn't in the page. */
export function shownOr(id: string, menu: string): HTMLElement | null {
  const next = byTestId(id);
  return next !== null && next.getClientRects().length === 0 ? (byTestId(menu) ?? next) : next;
}

/** Focuses `shownOr(id, menu)`: true when it was there to take the focus. */
export function focusShown(id: string, menu: string): boolean {
  const next = shownOr(id, menu);
  next?.focus();
  return next !== null;
}

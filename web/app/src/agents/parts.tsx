// What the Agents pages' tables share.
//
// - What a page of them does (`useRows`): it reads its lists whole, and again after each action; says
//   what the last one did, or why it failed, in its status line; kills an agent and lifts a kill;
//   and puts the focus, after an action, on the row's button that took the used one's place, or on
//   the row's menu where the table is narrow and the button goes (`ds-table-spare`).
// - A row's actions (`RowActions`): its buttons, and its menu (⋯), as Connections' is, which has
//   them all: beside the buttons when it has more than they do, else only where the table is narrow.
// - An agent's state: a pill, Active or Killed, and under a kill when it was made (and by whom,
//   where the row's list says). The test id is the cell's, whose text reads "Active" or "Killed
//   WHEN by WHO". Elements, not a component, so that a wrapping Table breaks the email in it as it
//   breaks its cells' text (Table's `breakable` doesn't look into a component).
// - A time in a table: whole where the column has room, and broken only between its day and its
//   hour where it hasn't (a tablet's width).

import type { AdminKill, AgentKillState } from '@salsa/api';
import { useEffect, useLayoutEffect, useState } from 'preact/hooks';

import { useRead } from '../admin/pages.ts';
import { api, isCode, notFound, refusalOf } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { Icon } from '../ds/icon.tsx';
import { ellipsis } from '../ds/icons.ts';
import { Menu, type MenuItem } from '../ds/menu.tsx';
import { StatusPill } from '../ds/pill.tsx';
import { t } from '../messages/index.ts';
import { killedText as killedOf, withUnreached } from '../mine/model.ts';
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

/** A test id's part for an id: its letters, digits and hyphens. */
export function part(id: string): string {
  return id.replace(/[^A-Za-z0-9-]/g, '_');
}

/** A row's ⋯ menu, named `label`; its id and test id are `id`. */
export function RowMenu({ id, label, items }: { readonly id: string; readonly label: string; readonly items: readonly MenuItem[] }) {
  return (
    <Menu
      id={id}
      button={
        <>
          <Icon icon={ellipsis} />
          <span class="visually-hidden">{label}</span>
        </>
      }
      tip={label}
      className="quiet small icon"
      chevron={false}
      items={items}
    />
  );
}

/** One of a row's actions: `id` names it in the test ids, `PAGE-ID-ROW`. With no `label` (its button's
 * name) it is in the menu alone. */
export interface RowAction {
  readonly id: string;
  readonly text: string;
  readonly label?: string;
  readonly busy?: boolean;
  /** The row's part of its test ids, when not the row's own ('' for none). */
  readonly row?: string;
  readonly separated?: boolean;
  readonly onSelect: () => void;
}

export function RowActions({ page, row, name, items }: { readonly page: string; readonly row: string; readonly name: string; readonly items: readonly RowAction[] }) {
  const testId = (id: string, own = row) => `${page}-${id}${own === '' ? '' : `-${own}`}`;
  const buttons = items.filter((item) => item.label !== undefined);
  const menu = (
    <RowMenu
      id={`${page}-actions-${row}`}
      label={t('admin.actions.label', { name })}
      items={items.map(({ id, text, label, row: own, separated = false, onSelect }) => ({ id, text, separated, onSelect, testId: testId(label === undefined ? id : `menu-${id}`, own) }))}
    />
  );
  return (
    <>
      <span class="ds-table-spare ds-table-group">
        {buttons.map(({ id, text, label = '', busy = false, row: own, onSelect }) => (
          <Button key={id} variant="quiet" size="small" testId={testId(id, own)} busy={busy} label={label} onClick={onSelect}>
            {text}
          </Button>
        ))}
      </span>
      {buttons.length === items.length ? <span class="ds-table-narrow">{menu}</span> : menu}
    </>
  );
}

/** The status line after a kill, with the targets it didn't reach. */
export function killedText(name: string, kill: AdminKill): string {
  return withUnreached(killedOf(name, kill.sessions ?? 0, kill.jobs ?? 0), kill.unreached);
}

/**
 * A page of rows that agents are behind: `page` is its test ids' head, `read` its lists, `missed` the
 * words for a row that was changed or removed meanwhile, `mark` its lists with an agent killed or not.
 */
export function useRows<T extends object>({ page, read, missed, said = () => '', mark, kill = api.adminAgentKill, lift = api.adminAgentLift }: {
  readonly page: string;
  readonly read: () => Promise<T>;
  readonly missed: (how: 'gone' | 'stale', name: string) => string;
  readonly said?: () => string;
  readonly mark?: (lists: T, agent: string, killed: AgentKillState | null) => T;
  /** Who kills and lifts: an admin, or a person their own agents. */
  readonly kill?: typeof api.agentKill;
  readonly lift?: typeof api.agentLift;
}) {
  const [lists, setLists, load] = useRead(read);
  const [status, setStatus] = useState(said);
  const [busy, setBusy] = useState<string | null>(null);
  // The control that takes the place of the one used, and its row's menu, once they are drawn.
  const [focus, setFocus] = useState<readonly [string, string] | null>(null);
  useEffect(load, []);
  useLayoutEffect(() => {
    if (focus !== null && focusShown(...focus)) setFocus(null);
  }, [focus, lists]);

  const change = (how: (now: T) => T) => setLists((now) => (now.state === 'ready' ? { ...now, ...how(now) } : now));
  /** Says `words`, moves the focus to the row's `action` (or to nothing's), and reads the lists again. */
  const done = (words: string, action?: string, row?: string) => {
    setStatus(words);
    if (action !== undefined) setFocus(row === undefined ? [`${page}-${action}`, ''] : [`${page}-${action}-${row}`, `${page}-actions-${row}`]);
    load();
  };
  const failed = (name: string, e: unknown) => done(notFound(e) ? missed('gone', name) : isCode(e, 412) ? missed('stale', name) : refusalOf(e));

  /** Kills `agent`, or lifts its kill, as `killed` says it is not; the focus goes to the other. */
  const turn = (agent: string, name: string, killed: boolean) => {
    setStatus('');
    setBusy(agent);
    const shown = (kill: AgentKillState | null, words: string) => {
      if (mark !== undefined) change((now) => mark(now, agent, kill));
      done(words, killed ? 'kill' : 'lift', part(agent));
    };
    const sent = killed
      ? lift(agent).then(() => shown(null, t('admin-agents.lifted', { name })))
      : kill(agent, {}).then((k) => shown({ ...k, liftable: true }, killedText(name, k)));
    void sent.catch((e: unknown) => failed(name, e)).then(() => setBusy(null));
  };
  /** A row's Kill, or Lift. */
  const killOrLift = (agent: string, name: string, killed: unknown): RowAction => ({
    ...(killed === null
      ? { id: 'kill', text: t('admin-agents.kill'), label: t('admin-agents.kill.label', { name }) }
      : { id: 'lift', text: t('admin-agents.lift'), label: t('admin-agents.lift.label', { name }) }),
    busy: busy === agent,
    onSelect: () => turn(agent, name, killed !== null),
  });
  return { lists, ready: lists.state === 'ready' ? lists : null, change, load, status, setStatus, done, failed, killOrLift };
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

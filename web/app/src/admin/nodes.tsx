// The instance's nodes: each `salsa serve`, its state (serving; draining, and what
// still holds it; drained, when it can be stopped; gone), address, version, what it holds, its
// room and when it was last seen (`admin_node_list`, read again every 2 s while the page is open,
// as `salsa node list` reads it); Drain (`admin_node_drain`) and Undrain (`admin_node_undrain`).
// Draining the last node serving asks first (a dialog, Cancel focused), as the server does
// (409 `precondition_failed`). The status line says what the last action did, or why it was refused.
//
// Focus: Drain and Undrain are one button whose words change, busy (focusable) while it acts, so
// the focus stays on it, after a refusal too; the last node's dialog gives it back to that button. A
// node's row gone (removed, or found gone by a refusal) with the focus in it: the focus goes to the
// table.

import type { AdminNode } from '@salsa/api';
import { useContext, useEffect, useLayoutEffect, useState } from 'preact/hooks';

import { allPages, api, isCode, messageOf, notFound, signedOut } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { ConfirmDialog } from '../ds/dialog.tsx';
import { Table } from '../ds/table.tsx';
import { t } from '../messages/index.ts';
import { ErrorState, Loading } from '../views/states.tsx';
import { User } from '../views/user.ts';
import { useRead } from './pages.ts';

/** How often the page reads the nodes again. */
const EVERY_MS = 2000;

/** A node's state for people. Each key is a `t()` literal of its own, so the build numbers it
 * (catalogue-split.ts: a key named by a template's prefix ships whole, as its siblings do). */
function stateOf(n: AdminNode): string {
  if (n.state === 'serving') return t('nodes.serving');
  if (n.state === 'drained') return t('nodes.drained');
  if (n.state === 'gone') return t('nodes.gone');
  return n.holding.length > 0 ? t('nodes.draining.what', { what: n.holding.join(', ') }) : t('nodes.draining');
}

/** What a node holds: its sessions, runs and client links. */
function holdsOf(n: AdminNode): string {
  return [t('nodes.sessions', { count: n.sessions }), t('nodes.runs', { count: n.runs }), t('nodes.links', { count: n.client_links })].join(', ');
}

export function NodesView() {
  const { signedOut: onSignedOut } = useContext(User);
  const [lists, setLists, load] = useRead(() => allPages((cursor) => api.adminNodeList(cursor === undefined ? { limit: 200 } : { limit: 200, cursor })).then((nodes) => ({ nodes })));
  const [status, setStatus] = useState('');
  const [busy, setBusy] = useState<string | null>(null);
  const [last, setLast] = useState<string | null>(null);
  const [focusNext, setFocusNext] = useState<string | null>(null);
  useEffect(() => {
    load();
    const every = setInterval(load, EVERY_MS);
    return () => clearInterval(every);
  }, []);

  // Whether the focus is in the table as this render starts, before its rows change: when the row
  // that had it goes (its node removed, or found gone by a refusal), the focus goes to the table,
  // never to the page's body.
  const table = () => document.querySelector<HTMLElement>('[data-testid="app-nodes-table-region"]');
  const inTable = table()?.contains(document.activeElement) ?? false;

  useLayoutEffect(() => {
    if (inTable && document.activeElement === document.body) table()?.focus();
    if (focusNext === null) return;
    // The node's Drain or Undrain; a node gone meanwhile, its table.
    (document.querySelector<HTMLElement>(`[data-testid="app-nodes-drain-${focusNext}"],[data-testid="app-nodes-undrain-${focusNext}"]`) ?? table())?.focus();
    setFocusNext(null);
  }, [focusNext, lists]);

  const act = (name: string, drain: boolean, lastToo = false) => {
    setStatus('');
    setBusy(name);
    const done = drain ? api.adminNodeDrain(name, { last: lastToo }) : api.adminNodeUndrain(name);
    done.then(
      (node) => {
        setBusy(null);
        setLists((shown) => (shown.state !== 'ready' ? shown : { ...shown, nodes: shown.nodes.map((n) => (n.name === name ? node : n)) }));
        // The last node drained goes on opening new sessions itself, as its dialog said: the
        // status says the same, never that it takes nothing new.
        setStatus(lastToo ? t('nodes.last.message', { name }) : drain ? t('nodes.done.drain', { name }) : t('nodes.done.undrain', { name }));
        load();
      },
      (e: unknown) => {
        setBusy(null);
        if (signedOut(e)) onSignedOut();
        else if (isCode(e, 409, 'precondition_failed')) setLast(name);
        else setStatus(notFound(e) ? t('nodes.no-such', { name }) : messageOf(e));
        load();
      },
    );
  };

  /** Drain `n`; the last node serving asks first. */
  const drain = (n: AdminNode, nodes: readonly AdminNode[]) => {
    if (n.state === 'serving' && !nodes.some((o) => o.name !== n.name && o.state === 'serving')) setLast(n.name);
    else act(n.name, true);
  };

  const ready = lists.state === 'ready' ? lists : null;
  return (
    <>
      <p role="status" data-testid="app-nodes-status" class="admin-status">
        {status}
      </p>
      <p role="status" data-testid="app-nodes-count" class="view-text">
        {ready !== null ? t('nodes.count', { count: ready.nodes.length }) : ''}
      </p>
      {lists.state === 'loading' && <Loading />}
      {lists.state === 'error' && <ErrorState message={lists.message} onRetry={load} />}
      {ready !== null && (
        <Table
          id="app-nodes-table"
          wraps
          caption={t('nodes.title')}
          columns={[t('admin.table.name'), t('nodes.state'), t('admin.table.address'), t('nodes.version'), t('nodes.holds'), t('nodes.room'), t('nodes.seen')]}
          actions={t('admin.table.actions')}
          rows={ready.nodes.map((n) => ({
            key: n.name,
            header: <span data-testid={`app-nodes-node-${n.name}`}>{n.name}</span>,
            cells: [
              <span key="state" data-testid={`app-nodes-state-${n.name}`}>
                {stateOf(n)}
              </span>,
              n.address,
              t('nodes.of-store', { version: n.version, schema: n.schema_version }),
              holdsOf(n),
              t('nodes.desktops', { count: n.room.desktops }),
              t('nodes.ago', { s: Math.floor(n.seen_ago_ms / 1000) }),
            ],
            // Undrain where Drain was, and back: one button, its words and its act changed.
            actions: (
              <Button
                variant="quiet"
                size="small"
                testId={`app-nodes-${n.draining ? 'undrain' : 'drain'}-${n.name}`}
                busy={busy === n.name}
                label={n.draining ? t('nodes.undrain.label', { name: n.name }) : t('nodes.drain.label', { name: n.name })}
                onClick={() => (n.draining ? act(n.name, false) : drain(n, ready.nodes))}
              >
                {n.draining ? t('nodes.undrain') : t('nodes.drain')}
              </Button>
            ),
          }))}
        />
      )}
      {/* "Drain NAME, the last node serving?" */}
      <ConfirmDialog
        id="app-nodes-last"
        item={last}
        title={(name) => t('nodes.last.title', { name })}
        message={(name) => t('nodes.last.message', { name })}
        confirm={t('nodes.last.confirm')}
        onCancel={() => {
          setFocusNext(last);
          setLast(null);
        }}
        onConfirm={(name) => {
          act(name, true, true);
          setFocusNext(name);
          setLast(null);
        }}
      />
    </>
  );
}

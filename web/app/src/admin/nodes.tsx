// The instance's nodes: each `salsa serve`, its state (serving; draining, and what
// still holds it; drained, when it can be stopped; gone), address, version, what it holds, its
// room and, once it has been quiet for half a minute, when it was last seen (`admin_node_list`, read again every 2 s while the page is open,
// as `salsa node list` reads it); Drain (`admin_node_drain`) and Undrain (`admin_node_undrain`).
// Draining the last node serving asks first (a dialog, Cancel focused), as the server does
// (409 `precondition_failed`). The status line says what the last action did, or why it was refused.
//
// Focus: Drain and Undrain are one button whose words change, busy (focusable) while it acts, so
// the focus stays on it, after a refusal too; the last node's dialog gives it back to that button. A
// node's row gone (removed, or found gone by a refusal) with the focus in it: the focus goes to the
// table.

import type { AdminNode } from '@salsa/api';
import { useEffect, useLayoutEffect, useState } from 'preact/hooks';

import { allPages, api, isCode, messageOf, notFound } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { ConfirmDialog } from '../ds/dialog.tsx';
import { StatusPill, type Tone } from '../ds/pill.tsx';
import { Table } from '../ds/table.tsx';
import { t } from '../messages/index.ts';
import { Unread } from '../views/states.tsx';
import { useRead } from './pages.ts';

/** How often the page reads the nodes again. */
const EVERY_MS = 2000;

/** A node's state as a dot and a word, and under it what the word leaves out: what a draining node
 * still waits for, and that a drained one can be stopped. Each key is a `t()` literal of its own, so
 * the build numbers it (catalogue-split.ts: a key named by a template's prefix ships whole, as its
 * siblings do). */
function stateOf(n: AdminNode): readonly [Tone, string, string | null] {
  if (n.state === 'serving') return ['success', t('nodes.serving'), null];
  if (n.state === 'drained') return ['neutral', t('nodes.drained'), t('nodes.drained.line')];
  if (n.state === 'gone') return ['danger', t('nodes.gone'), null];
  return ['warning', t('nodes.draining'), n.holding.length > 0 ? t('nodes.draining.what', { what: n.holding.join(', ') }) : null];
}

/** What a node holds: its sessions, runs and client links, those it has none of left out. */
function holdsOf(n: AdminNode): string {
  const held = [
    n.sessions > 0 && t('nodes.sessions', { count: n.sessions }),
    n.runs > 0 && t('nodes.runs', { count: n.runs }),
    n.client_links > 0 && t('nodes.links', { count: n.client_links }),
  ].filter((part) => part !== false);
  return held.length === 0 ? t('nodes.holds.nothing') : held.join(', ');
}

/** When a node was last seen, once that is worth saying: a node that beats says nothing, so its
 * row stands still; one that has been quiet for half a minute, or is gone, says how long. */
function seenOf(n: AdminNode): string | null {
  const s = Math.floor(n.seen_ago_ms / 1000);
  if (s < 30) return null;
  return s < 120 ? t('nodes.ago', { s }) : t('nodes.ago.min', { count: Math.floor(s / 60) });
}

export function NodesView() {
  const [lists, setLists, load] = useRead(() => allPages((page) => api.adminNodeList(page)).then((nodes) => ({ nodes })));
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
        if (isCode(e, 409, 'precondition_failed')) setLast(name);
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
      <Unread read={lists} onRetry={load} />
      {ready !== null && (
        <Table
          id="app-nodes-table"
          wraps
          caption={t('nodes.title')}
          captionHidden
          columns={[t('admin.table.name'), t('nodes.state'), t('nodes.holds'), t('nodes.version')]}
          actions={t('admin.table.actions')}
          rows={ready.nodes.map((n) => {
            const [tone, word, line] = stateOf(n);
            const seen = seenOf(n);
            return {
            key: n.name,
            header: (
              <span class="admin-two">
                <span data-testid={`app-nodes-node-${n.name}`}>{n.name}</span>
                <span class="admin-two-more">{n.address}</span>
                <span class="admin-two-more nodes-narrow">{t('nodes.version.of', { version: n.version, schema: n.schema_version })}</span>
              </span>
            ),
            cells: [
              <span key="state" class="admin-two">
                <span class="admin-standing" data-testid={`app-nodes-state-${n.name}`}>
                  <StatusPill tone={tone}>{word}</StatusPill>
                  {line !== null && (
                    <>
                      {' '}
                      <span class="admin-standing-line">{line}</span>
                    </>
                  )}
                </span>
                {seen !== null && (
                  <span class="admin-two-more" data-testid={`app-nodes-seen-${n.name}`}>
                    {seen}
                  </span>
                )}
              </span>,
              <span class="admin-two">
                <span>{holdsOf(n)}</span>
                <span class="admin-two-more">{t('nodes.desktops', { count: n.room.desktops })}</span>
              </span>,
              <span class="admin-two nodes-wide">
                <span>{n.version}</span>
                <span class="admin-two-more">{t('nodes.of-store', { schema: n.schema_version })}</span>
              </span>,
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
            };
          })}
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

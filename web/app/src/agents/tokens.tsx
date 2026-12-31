// Every person's connector tokens: each unexpired token, never the
// token itself, with its person, tools, targets, expiry, load and state
// (`admin_connector_token_list`); Kill (`admin_agent_kill`, answered once enforced) or Lift the kill
// (`admin_agent_lift`), and Revoke (a dialog, Cancel focused: `admin_connector_token_revoke` by the
// tag the list read). The status line says what the last action did. The page header's New
// connector token is the admin's own, made on their Your agents page (views/shell.tsx).
//
// Focus: a kill puts Lift where Kill was, and a lift Kill where Lift was, and the focus goes there;
// a revoked row goes with its dialog, which gives the focus to the view's heading.

import type { AdminConnectorToken } from '@salsa/api';
import { useState } from 'preact/hooks';

import { allPages, api } from '../api.ts';
import { ConfirmDialog } from '../ds/dialog.tsx';
import { EmptyState } from '../ds/empty-state.tsx';
import { keyRound } from '../ds/icons.ts';
import { Table } from '../ds/table.tsx';
import { t } from '../messages/index.ts';
import { loadText } from '../mine/model.ts';
import { Unread } from '../views/states.tsx';
import { AgentsNav } from './nav.tsx';
import { RowActions, killState, part, timeOf, useRows } from './parts.tsx';

/** A token's name for people: NAME of WHO. */
function nameOf(k: AdminConnectorToken): string {
  return t('tokens.agent', { name: k.name, who: k.who });
}

export function TokensView() {
  const { lists, ready, change, load, status, done, failed, killOrLift } = useRows({
    page: 'app-tokens',
    read: () => allPages((page) => api.adminConnectorTokenList(page)).then((tokens) => ({ tokens })),
    missed: (how, name) => t(how === 'gone' ? 'tokens.gone' : 'tokens.stale', { name }),
    mark: ({ tokens }, agent, killed) => ({ tokens: tokens.map((k) => (k.agent === agent ? { ...k, killed } : k)) }),
  });
  const [revoking, setRevoking] = useState<AdminConnectorToken | null>(null);
  return (
    <>
      <AgentsNav current="tokens" />
      <p role="status" data-testid="app-tokens-status" class="admin-status">
        {status}
      </p>
      <p role="status" data-testid="app-tokens-count" class="view-text">
        {ready !== null ? t('tokens.count', { count: ready.tokens.length }) : ''}
      </p>
      <Unread read={lists} onRetry={load} />
      {ready?.tokens.length === 0 && <EmptyState icon={keyRound} text={t('tokens.empty')} hint={t('tokens.empty.hint')} />}
      {ready !== null && ready.tokens.length > 0 && (
        <Table
          id="app-tokens-table"
          wraps
          caption={t('tokens.caption')}
          captionHidden
          columns={[t('tokens.name'), t('tokens.person'), t('tokens.tools'), t('tokens.targets'), t('tokens.expires'), t('admin-agents.load'), t('admin-agents.state')]}
          actions={t('tokens.actions')}
          rows={ready.tokens.map((k) => {
            const name = nameOf(k);
            return {
              key: k.id,
              header: <span data-testid={`app-tokens-token-${k.id}`}>{k.name}</span>,
              cells: [
                k.who,
                k.tools.join(', '),
                k.targets.join(', '),
                timeOf(k.expires_at),
                loadText(k.sessions, k.jobs),
                killState(k.killed, `app-tokens-state-${part(k.agent)}`),
              ],
              actions: (
                <RowActions
                  page="app-tokens"
                  row={part(k.agent)}
                  name={name}
                  items={[
                    killOrLift(k.agent, name, k.killed),
                    { id: 'revoke', text: t('tokens.revoke'), label: t('tokens.revoke.label', { name }), row: k.id, separated: true, onSelect: () => setRevoking(k) },
                  ]}
                />
              ),
            };
          })}
        />
      )}
      <ConfirmDialog
        id="app-tokens-revoke"
        item={revoking}
        title={(k) => t('tokens.revoke.title', { name: nameOf(k) })}
        message={() => t('tokens.revoke.message')}
        confirm={t('tokens.revoke')}
        onCancel={() => setRevoking(null)}
        onConfirm={(k) =>
          api.adminConnectorTokenRevoke(k.id, { ifMatch: k.etag }).then(
            () => {
              setRevoking(null);
              change(({ tokens }) => ({ tokens: tokens.filter((x) => x.id !== k.id) }));
              done(t('tokens.revoked', { name: nameOf(k) }));
            },
            (e: unknown) => {
              setRevoking(null);
              failed(nameOf(k), e);
            },
          )
        }
      />
    </>
  );
}

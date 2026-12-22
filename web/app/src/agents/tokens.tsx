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
import { useContext, useEffect, useLayoutEffect, useState } from 'preact/hooks';

import { useRead } from '../admin/pages.ts';
import { allPages, api, isCode, messageOf, notFound, signedOut } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { ConfirmDialog } from '../ds/dialog.tsx';
import { EmptyState } from '../ds/empty-state.tsx';
import { keyRound } from '../ds/icons.ts';
import { Table } from '../ds/table.tsx';
import { t } from '../messages/index.ts';
import { loadText } from '../mine/model.ts';
import { ErrorState, Loading } from '../views/states.tsx';
import { User } from '../views/user.ts';
import { killedText, part } from './clients.tsx';
import { AgentsNav } from './nav.tsx';
import { RowMenu, focusShown, killState, timeOf } from './parts.tsx';

/** A token's name for people: NAME of WHO. */
function nameOf(k: AdminConnectorToken): string {
  return t('tokens.agent', { name: k.name, who: k.who });
}

export function TokensView() {
  const { signedOut: onSignedOut } = useContext(User);
  const [lists, setLists, load] = useRead(() => allPages((cursor) => api.adminConnectorTokenList(cursor === undefined ? { limit: 200 } : { limit: 200, cursor })).then((tokens) => ({ tokens })));
  const [status, setStatus] = useState('');
  const [revoking, setRevoking] = useState<AdminConnectorToken | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [focusNext, setFocusNext] = useState<string | null>(null);
  useEffect(load, []);

  useLayoutEffect(() => {
    // Kill's or Lift's row: its menu where the table is narrow and the button goes.
    if (focusNext !== null && focusShown(focusNext, focusNext.replace(/^app-tokens-(kill|lift)-/, 'app-tokens-actions-'))) setFocusNext(null);
  }, [focusNext, lists]);

  const failed = (name: string, e: unknown) => {
    if (signedOut(e)) onSignedOut();
    else if (notFound(e)) setStatus(t('tokens.gone', { name }));
    else if (isCode(e, 412)) setStatus(t('tokens.stale', { name }));
    else setStatus(messageOf(e));
    load();
  };

  const mark = (agent: string, killed: AdminConnectorToken['killed']) => {
    setLists((shown) => (shown.state !== 'ready' ? shown : { ...shown, tokens: shown.tokens.map((k) => (k.agent === agent ? { ...k, killed } : k)) }));
  };

  const kill = (k: AdminConnectorToken) => {
    const name = nameOf(k);
    setStatus('');
    setBusy(k.agent);
    api.adminAgentKill(k.agent, {}).then(
      (kill) => {
        setBusy(null);
        mark(k.agent, { kill: kill.kill, at: kill.at, by: kill.by, by_who: kill.by_who, reason: kill.reason, liftable: true });
        setStatus(killedText(name, kill));
        setFocusNext(`app-tokens-lift-${part(k.agent)}`);
        load();
      },
      (e: unknown) => {
        setBusy(null);
        failed(name, e);
      },
    );
  };

  const lift = (k: AdminConnectorToken) => {
    const name = nameOf(k);
    setStatus('');
    setBusy(k.agent);
    api.adminAgentLift(k.agent).then(
      () => {
        setBusy(null);
        mark(k.agent, null);
        setStatus(t('admin-agents.lifted', { name }));
        setFocusNext(`app-tokens-kill-${part(k.agent)}`);
        load();
      },
      (e: unknown) => {
        setBusy(null);
        failed(name, e);
      },
    );
  };

  const ready = lists.state === 'ready' ? lists : null;
  return (
    <>
      <AgentsNav current="tokens" />
      <p role="status" data-testid="app-tokens-status" class="admin-status">
        {status}
      </p>
      <p role="status" data-testid="app-tokens-count" class="view-text">
        {ready !== null ? t('tokens.count', { count: ready.tokens.length }) : ''}
      </p>
      {lists.state === 'loading' && <Loading />}
      {lists.state === 'error' && <ErrorState message={lists.message} onRetry={load} />}
      {ready !== null && ready.tokens.length === 0 && <EmptyState icon={keyRound} text={t('tokens.empty')} hint={t('tokens.empty.hint')} testId="app-tokens-empty" />}
      {ready !== null && ready.tokens.length > 0 && (
        <Table
          id="app-tokens-table"
          wraps
          caption={t('tokens.caption')}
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
              // Kill or Lift, and Revoke; where the table is narrow, its menu has them.
              actions: (
                <>
                  <span class="ds-table-spare ds-table-group">
                    {k.killed === null ? (
                      <Button variant="quiet" size="small" testId={`app-tokens-kill-${part(k.agent)}`} busy={busy === k.agent} label={t('admin-agents.kill.label', { name })} onClick={() => kill(k)}>
                        {t('admin-agents.kill')}
                      </Button>
                    ) : (
                      <Button variant="quiet" size="small" testId={`app-tokens-lift-${part(k.agent)}`} busy={busy === k.agent} label={t('admin-agents.lift.label', { name })} onClick={() => lift(k)}>
                        {t('admin-agents.lift')}
                      </Button>
                    )}
                    <Button variant="quiet" size="small" testId={`app-tokens-revoke-${k.id}`} label={t('tokens.revoke.label', { name })} onClick={() => setRevoking(k)}>
                      {t('tokens.revoke')}
                    </Button>
                  </span>
                  <span class="ds-table-narrow">
                    <RowMenu
                      id={`app-tokens-actions-${part(k.agent)}`}
                      name={name}
                      items={[
                        k.killed === null
                          ? { id: 'kill', text: t('admin-agents.kill'), testId: `app-tokens-menu-kill-${part(k.agent)}`, onSelect: () => kill(k) }
                          : { id: 'lift', text: t('admin-agents.lift'), testId: `app-tokens-menu-lift-${part(k.agent)}`, onSelect: () => lift(k) },
                        { id: 'revoke', text: t('tokens.revoke'), testId: `app-tokens-menu-revoke-${k.id}`, separated: true, onSelect: () => setRevoking(k) },
                      ]}
                    />
                  </span>
                </>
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
              setLists((shown) => (shown.state !== 'ready' ? shown : { ...shown, tokens: shown.tokens.filter((x) => x.id !== k.id) }));
              setStatus(t('tokens.revoked', { name: nameOf(k) }));
              load();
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

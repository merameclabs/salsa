// Hosted clients: every hosted MCP client, registered or CIMD, with how
// many people allowed each (`admin_client_list`); Pre-register a client (the page header's action,
// which asks this view for its dialog: its client ID, name and redirect
// URIs, `admin_client_put` with `If-None-Match: *`); Remove (a dialog, Cancel
// focused: `admin_client_delete` by the tag the list read, every person's consent with it). Under
// it, every person's agent of a client, each with its load and state, and Kill (`admin_agent_kill`,
// answered once enforced) or Lift the kill (`admin_agent_lift`). The status line says what the last
// action did.
//
// Focus: a kill puts Lift where Kill was, and a lift Kill where Lift was, and the focus goes there;
// a removed row goes with its dialog, which gives the focus to the view's heading.

import type { AdminClient, AdminKill } from '@salsa/api';
import { useContext, useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks';

import { useAsked } from '../admin/ask.ts';
import { useRead } from '../admin/pages.ts';
import { allPages, api, fieldErrors, isCode, messageOf, notFound, signedOut } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { ConfirmDialog, Dialog } from '../ds/dialog.tsx';
import { EmptyState } from '../ds/empty-state.tsx';
import { Field } from '../ds/field.tsx';
import { plug, plus, users } from '../ds/icons.ts';
import { Table } from '../ds/table.tsx';
import { t } from '../messages/index.ts';
import { loadText, withUnreached } from '../mine/model.ts';
import { ErrorState, Loading } from '../views/states.tsx';
import { User } from '../views/user.ts';
import { CLIENT_ID, MAX_REDIRECT_URIS, grantRows, urisOf } from './admin-views.ts';
import { AgentsNav } from './nav.tsx';
import { RowMenu, focusShown, killState, timeOf } from './parts.tsx';

/** A test id's part for an id: its letters, digits and hyphens. */
export function part(id: string): string {
  return id.replace(/[^A-Za-z0-9-]/g, '_');
}

/** The status line after a kill. */
export function killedText(name: string, kill: AdminKill): string {
  const killed = t('admin-agents.killed', {
    name,
    sessions: t('mine.sessions', { count: kill.sessions ?? 0 }),
    jobs: t('mine.jobs', { count: kill.jobs ?? 0 }),
  });
  return withUnreached(killed, kill.unreached);
}

export function ClientsView() {
  const { signedOut: onSignedOut } = useContext(User);
  const [lists, setLists, load] = useRead(() => allPages((cursor) => api.adminClientList(cursor === undefined ? { limit: 200 } : { limit: 200, cursor })).then((clients) => ({ clients })));
  const [status, setStatus] = useState('');
  const [removing, setRemoving] = useState<AdminClient | null>(null);
  const [adding, setAdding] = useState(false);
  const [busy, setBusy] = useState<string | null>(null);
  const [focusNext, setFocusNext] = useState<string | null>(null);
  // The page header's Pre-register a client.
  useAsked('client', () => setAdding(true));
  useEffect(load, []);

  useLayoutEffect(() => {
    // Kill's or Lift's row: its menu where the table is narrow and the button goes.
    if (focusNext !== null && focusShown(focusNext, focusNext.replace(/^app-clients-(kill|lift)-/, 'app-clients-actions-'))) setFocusNext(null);
  }, [focusNext, lists]);

  const failed = (name: string, e: unknown) => {
    if (signedOut(e)) onSignedOut();
    else if (notFound(e)) setStatus(t('clients.gone', { name }));
    else if (isCode(e, 412)) setStatus(t('clients.stale', { name }));
    else setStatus(messageOf(e));
    load();
  };

  /** Shows the grant of `agent` with `killed` at once, until the list is read again. */
  const mark = (agent: string, killed: AdminClient['grants'][number]['killed']) => {
    setLists((shown) =>
      shown.state !== 'ready'
        ? shown
        : { ...shown, clients: shown.clients.map((c) => ({ ...c, grants: c.grants.map((g) => (g.agent === agent ? { ...g, killed } : g)) })) },
    );
  };

  const kill = (agent: string, name: string) => {
    setStatus('');
    setBusy(agent);
    api.adminAgentKill(agent, {}).then(
      (k) => {
        setBusy(null);
        mark(agent, { kill: k.kill, at: k.at, by: k.by, by_who: k.by_who, reason: k.reason, liftable: true });
        setStatus(killedText(name, k));
        setFocusNext(`app-clients-lift-${part(agent)}`);
        load();
      },
      (e: unknown) => {
        setBusy(null);
        failed(name, e);
      },
    );
  };

  const lift = (agent: string, name: string) => {
    setStatus('');
    setBusy(agent);
    api.adminAgentLift(agent).then(
      () => {
        setBusy(null);
        mark(agent, null);
        setStatus(t('admin-agents.lifted', { name }));
        setFocusNext(`app-clients-kill-${part(agent)}`);
        load();
      },
      (e: unknown) => {
        setBusy(null);
        failed(name, e);
      },
    );
  };

  const ready = lists.state === 'ready' ? lists : null;
  const grants = ready === null ? [] : grantRows(ready.clients);
  return (
    <>
      <AgentsNav current="clients" />
      <p role="status" data-testid="app-clients-status" class="admin-status">
        {status}
      </p>
      <p role="status" data-testid="app-clients-count" class="view-text">
        {ready !== null ? t('clients.count', { count: ready.clients.length }) : ''}
      </p>
      {lists.state === 'loading' && <Loading />}
      {lists.state === 'error' && <ErrorState message={lists.message} onRetry={load} />}
      {ready !== null && ready.clients.length === 0 && (
        <EmptyState
          icon={plug}
          text={t('clients.empty')}
          hint={t('clients.empty.hint')}
          testId="app-clients-empty"
          action={
            <Button icon={plus} testId="app-clients-empty-add" onClick={() => setAdding(true)}>
              {t('clients.add')}
            </Button>
          }
        />
      )}
      {ready !== null && ready.clients.length > 0 && (
        <Table
          id="app-clients-table"
          wraps
          caption={t('clients.caption')}
          columns={[t('clients.client'), t('clients.kind'), t('clients.name'), t('clients.people'), t('clients.added')]}
          actions={t('clients.actions')}
          rows={ready.clients.map((c) => ({
            key: c.client_id,
            header: (
              <code data-testid={`app-clients-client-${part(c.client_id)}`}>
                {c.client_id}
              </code>
            ),
            cells: [
              t(c.kind === 'cimd' ? 'clients.kind.cimd' : 'clients.kind.registered'),
              c.settings.name,
              <span key="people" data-testid={`app-clients-people-${part(c.client_id)}`}>
                {t('clients.people.count', { count: c.grants.length })}
              </span>,
              timeOf(c.created_at),
            ],
            actions: (
              <Button variant="quiet" size="small" testId={`app-clients-remove-${part(c.client_id)}`} label={t('clients.remove.label', { name: c.settings.name })} onClick={() => setRemoving(c)}>
                {t('clients.remove')}
              </Button>
            ),
          }))}
        />
      )}
      {ready !== null && (
        <section data-testid="app-clients-grants" aria-labelledby="app-clients-grants-heading">
          <h2 id="app-clients-grants-heading" tabIndex={-1}>
            {t('clients.grants.title')}
          </h2>
          <p class="view-text">{t('clients.grants.text')}</p>
          {grants.length === 0 ? (
            <EmptyState icon={users} text={t('clients.grants.empty')} testId="app-clients-grants-empty" />
          ) : (
            <Table
              id="app-clients-grants-table"
              wraps
              caption={t('clients.grants.caption')}
              columns={[t('clients.grants.client'), t('clients.grants.person'), t('clients.grants.since'), t('clients.grants.used'), t('clients.grants.targets'), t('admin-agents.load'), t('admin-agents.state')]}
              actions={t('clients.actions')}
              rows={grants.map(({ client, grant }) => {
                const name = t('clients.grants.agent', { client: client.settings.name, who: grant.who });
                return {
                  key: grant.id,
                  header: <span data-testid={`app-clients-grant-${part(grant.agent)}`}>{client.settings.name}</span>,
                  cells: [
                    grant.who,
                    timeOf(grant.created_at),
                    grant.last_used_at === null ? t('admin-agents.never') : timeOf(grant.last_used_at),
                    grant.targets === null ? t('clients.grants.targets.all') : grant.targets.join(', '),
                    loadText(grant.sessions, grant.jobs),
                    killState(grant.killed, `app-clients-state-${part(grant.agent)}`),
                  ],
                  // Kill or Lift; where the table is narrow, its menu has it.
                  actions: (
                    <>
                      <span class="ds-table-spare ds-table-group">
                        {grant.killed === null ? (
                          <Button variant="quiet" size="small" testId={`app-clients-kill-${part(grant.agent)}`} busy={busy === grant.agent} label={t('admin-agents.kill.label', { name })} onClick={() => kill(grant.agent, name)}>
                            {t('admin-agents.kill')}
                          </Button>
                        ) : (
                          <Button variant="quiet" size="small" testId={`app-clients-lift-${part(grant.agent)}`} busy={busy === grant.agent} label={t('admin-agents.lift.label', { name })} onClick={() => lift(grant.agent, name)}>
                            {t('admin-agents.lift')}
                          </Button>
                        )}
                      </span>
                      <span class="ds-table-narrow">
                        <RowMenu
                          id={`app-clients-actions-${part(grant.agent)}`}
                          name={name}
                          items={[
                            grant.killed === null
                              ? { id: 'kill', text: t('admin-agents.kill'), testId: `app-clients-menu-kill-${part(grant.agent)}`, onSelect: () => kill(grant.agent, name) }
                              : { id: 'lift', text: t('admin-agents.lift'), testId: `app-clients-menu-lift-${part(grant.agent)}`, onSelect: () => lift(grant.agent, name) },
                          ]}
                        />
                      </span>
                    </>
                  ),
                };
              })}
            />
          )}
        </section>
      )}
      <ConfirmDialog
        id="app-clients-remove"
        item={removing}
        title={(c) => t('clients.remove.title', { name: c.settings.name })}
        message={() => t('clients.remove.message')}
        confirm={t('clients.remove')}
        onCancel={() => setRemoving(null)}
        onConfirm={(c) =>
          api.adminClientDelete(c.client_id, { ifMatch: c.etag }).then(
            () => {
              setRemoving(null);
              setLists((shown) => (shown.state !== 'ready' ? shown : { ...shown, clients: shown.clients.filter((x) => x.client_id !== c.client_id) }));
              setStatus(t('clients.removed', { name: c.settings.name, count: c.grants.length }));
              load();
            },
            (e: unknown) => {
              setRemoving(null);
              failed(c.settings.name, e);
            },
          )
        }
      />
      <AddDialog
        open={adding}
        onClose={() => setAdding(false)}
        onAdded={(c) => {
          setAdding(false);
          setStatus(t('clients.added.status', { name: c.settings.name }));
          setFocusNext(`app-clients-remove-${part(c.client_id)}`);
          load();
        }}
        onSignedOut={onSignedOut}
      />
    </>
  );
}

/** Pre-register a client: its client ID, name and redirect URIs; the client ID has the focus. */
function AddDialog({ open, onClose, onAdded, onSignedOut }: {
  readonly open: boolean;
  readonly onClose: () => void;
  readonly onAdded: (c: AdminClient) => void;
  readonly onSignedOut: () => void;
}) {
  const first = useRef<HTMLInputElement>(null);
  const [clientId, setClientId] = useState('');
  const [name, setName] = useState('');
  const [uris, setUris] = useState('');
  const [errors, setErrors] = useState<Partial<Record<'client' | 'name' | 'uris', string>>>({});
  const [busy, setBusy] = useState(false);
  useLayoutEffect(() => {
    setClientId('');
    setName('');
    setUris('');
    setErrors({});
    setBusy(false);
  }, [open]);

  const save = () => {
    const id = clientId.trim();
    const redirects = urisOf(uris);
    const found: Partial<Record<'client' | 'name' | 'uris', string>> = {};
    if (!CLIENT_ID.test(id)) found.client = t('clients.new.client-invalid');
    if (redirects.length === 0 || redirects.length > MAX_REDIRECT_URIS) found.uris = t('clients.new.uris-required');
    setErrors(found);
    if (Object.keys(found).length > 0) return;
    setBusy(true);
    api.adminClientPut(id, { name: name.trim() === '' ? id : name.trim(), redirect_uris: redirects }, { ifNoneMatch: '*' }).then(onAdded, (e: unknown) => {
      setBusy(false);
      if (signedOut(e)) {
        onSignedOut();
        return;
      }
      if (isCode(e, 412)) {
        setErrors({ client: t('clients.new.exists', { name: id }) });
        return;
      }
      const at: Partial<Record<'client' | 'name' | 'uris', string>> = {};
      for (const f of fieldErrors(e)) {
        if (f.name === 'name') at.client ??= t('clients.new.client-invalid');
        else if (f.name === '/name') at.name ??= f.detail;
        else if (f.name.startsWith('/redirect_uris')) at.uris ??= f.detail;
      }
      setErrors(Object.keys(at).length > 0 ? at : { client: messageOf(e) });
    });
  };

  return (
    <Dialog
      id="app-clients-add-dialog"
      open={open}
      title={t('clients.new.title')}
      message={<p>{t('clients.new.text')}</p>}
      onClose={onClose}
      initialFocus={first}
      buttons={
        <>
          <Button variant="primary" busy={busy} testId="app-clients-add-save" onClick={save}>
            {t('clients.new.create')}
          </Button>
          <Button busy={busy} testId="app-clients-add-cancel" onClick={onClose}>
            {t('clients.new.cancel')}
          </Button>
        </>
      }
    >
      <Field
        id="app-clients-add-client"
        label={t('clients.new.client')}
        description={t('clients.new.client.help')}
        value={clientId}
        onInput={setClientId}
        inputRef={first}
        error={errors.client}
        errorAlert
      />
      <Field
        id="app-clients-add-name"
        label={t('clients.new.name')}
        description={t('clients.new.name.help')}
        value={name}
        onInput={setName}
        error={errors.name}
        errorAlert
      />
      <Field
        id="app-clients-add-uris"
        label={t('clients.new.uris')}
        description={t('clients.new.uris.help')}
        value={uris}
        onInput={setUris}
        error={errors.uris}
        errorAlert
      />
    </Dialog>
  );
}

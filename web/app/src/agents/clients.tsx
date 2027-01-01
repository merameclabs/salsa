// Apps: every hosted MCP client, registered or CIMD, with how
// many people allowed each (`admin_client_list`); Pre-register an app (the page header's action,
// which asks this view for its dialog: its client ID, name and redirect
// URIs, `admin_client_put` with `If-None-Match: *`); Remove (a dialog, Cancel
// focused: `admin_client_delete` by the tag the list read, every person's consent with it). Under
// it, every person's agent of a client, each with its load and state, and Kill (`admin_agent_kill`,
// answered once enforced) or Lift the kill (`admin_agent_lift`). The status line says what the last
// action did.
//
// Focus: a kill puts Lift where Kill was, and a lift Kill where Lift was, and the focus goes there;
// a removed row goes with its dialog, which gives the focus to the view's heading.

import type { AdminClient } from '@salsa/api';
import { useState } from 'preact/hooks';

import { useAsked } from '../admin/ask.ts';
import { FormDialog, useForm } from '../admin/form.tsx';
import { allPages, api, isCode } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { ConfirmDialog } from '../ds/dialog.tsx';
import { EmptyState } from '../ds/empty-state.tsx';
import { plug, plus } from '../ds/icons.ts';
import { Table } from '../ds/table.tsx';
import { t } from '../messages/index.ts';
import { NAME, splitOnce } from '../names.ts';
import { loadText } from '../mine/model.ts';
import { Unread } from '../views/states.tsx';
import { MAX_REDIRECT_URIS, grantRows } from './admin-views.ts';
import { AgentsNav } from './nav.tsx';
import { RowActions, killState, part, timeOf, useRows } from './parts.tsx';

export function ClientsView() {
  const { lists, ready, change, load, status, done, failed, killOrLift } = useRows({
    page: 'app-clients',
    read: () => allPages((page) => api.adminClientList(page)).then((clients) => ({ clients })),
    missed: (how, name) => t(how === 'gone' ? 'clients.gone' : 'clients.stale', { name }),
    mark: ({ clients }, agent, killed) => ({ clients: clients.map((c) => ({ ...c, grants: c.grants.map((g) => (g.agent === agent ? { ...g, killed } : g)) })) }),
  });
  const [removing, setRemoving] = useState<AdminClient | null>(null);
  const [adding, setAdding] = useState(false);
  // The page header's Pre-register an app.
  useAsked('client', () => setAdding(true));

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
      <Unread read={lists} onRetry={load} />
      {ready?.clients.length === 0 && (
        <EmptyState
          icon={plug}
          text={t('clients.empty')}
          hint={t('clients.empty.hint')}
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
          captionHidden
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
        <section class="agents-section" aria-labelledby="app-clients-grants-heading">
          <h2 id="app-clients-grants-heading" tabIndex={-1}>
            {t('clients.grants.title')}
          </h2>
          <p class="view-text">{t('clients.grants.text')}</p>
          {grants.length === 0 ? (
            <p class="view-text" data-testid="app-clients-grants-none">
              {t('clients.grants.empty')}
            </p>
          ) : (
            <Table
              id="app-clients-grants-table"
              wraps
              caption={t('clients.grants.caption')}
          captionHidden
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
                  actions: <RowActions page="app-clients" row={part(grant.agent)} name={name} items={[killOrLift(grant.agent, name, grant.killed)]} />,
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
              change(({ clients }) => ({ clients: clients.filter((x) => x.client_id !== c.client_id) }));
              done(t('clients.removed', { name: c.settings.name, count: c.grants.length }));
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
          done(t('clients.added.status', { name: c.settings.name }), `remove-${part(c.client_id)}`);
        }}
      />
    </>
  );
}

/** Pre-register an app: its client ID, name and redirect URIs; the client ID has the focus. */
function AddDialog({ open, onClose, onAdded }: {
  readonly open: boolean;
  readonly onClose: () => void;
  readonly onAdded: (c: AdminClient) => void;
}) {
  const form = useForm('app-clients-add', { client: '', name: '', uris: '' }, open);

  const save = () => {
    const { client, name, uris } = form.values;
    const id = client.trim();
    const redirects = splitOnce(uris);
    const right = form.check({
      ...(NAME.test(id) ? {} : { client: t('clients.new.client-invalid') }),
      ...(redirects.length === 0 || redirects.length > MAX_REDIRECT_URIS ? { uris: t('clients.new.uris-required') } : {}),
    });
    if (!right) return;
    form.setBusy(true);
    api.adminClientPut(id, { name: name.trim() === '' ? id : name.trim(), redirect_uris: redirects }, { ifNoneMatch: '*' }).then(onAdded, (e: unknown) => {
      if (isCode(e, 412)) form.fail(['client', t('clients.new.exists', { name: id })]);
      else form.refused(e, (error) => (error.in === 'path' ? ['client', t('clients.new.client-invalid')] : error.name.startsWith('/redirect_uris') ? 'uris' : undefined));
    });
  };

  return (
    <FormDialog form={form} open={open} title={t('clients.new.title')} message={<p>{t('clients.new.text')}</p>} onClose={onClose} onSubmit={save} submit={t('clients.new.create')} send="save">
      {form.field('client', t('clients.new.client'), { description: t('clients.new.client.help'), first: true })}
      {form.field('name', t('clients.new.name'), { description: t('clients.new.name.help') })}
      {form.field('uris', t('clients.new.uris'), { description: t('clients.new.uris.help') })}
    </FormDialog>
  );
}

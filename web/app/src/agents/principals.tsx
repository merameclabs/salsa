// Agents, the service principals: every agent that signs in with a key of its own, in a table with
// its roles, its key's thumbprint, when it was added and whether it is killed; and, while any is, the
// agents killed now, of every kind. An admin adds one (its own page, from the page header's action), changes its
// roles (a dialog, by its tag), asks what it still needs to work on a target (needs.tsx), kills it with an optional reason (a dialog: the answer comes once
// the kill is enforced), lifts a kill, and removes one (a dialog, by its tag). A row's Kill or Lift
// is its button, and its menu has it, What it needs, Change roles and Remove; at a tablet's width the button goes.
// The status line says what the last action did.
//
// Focus: a removed row goes with its dialog, so the dialog gives the focus to the heading; a kill
// puts Lift where Kill was, and a lift Kill where Lift was, and the focus goes there (to the row's
// menu where the button goes); a lift from the kills' table, whose row goes, focuses that table's
// heading.
//
// While the server has no model provider, which a new server needs before any person can give an
// agent a task, the page says so at its top, with Set up a provider (Model providers' dialog, there)
// as the page's one main action: the header's Add an agent is plain until a provider exists
// (provider-known.ts). It reads the providers again when its tab comes back. The agents killed now
// show while any is.

import type { AdminKill, AdminPrincipal } from '@salsa/api';
import { useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks';

import { roleInvalid } from '../agents.ts';
import { FormDialog, useForm } from '../admin/form.tsx';
import { allPages, api, fieldErrors } from '../api.ts';
import { askOnClick } from '../admin/ask.ts';
import { takeFlash } from '../admin/common.ts';
import { Card } from '../ds/card.tsx';
import { ConfirmDialog, useShown } from '../ds/dialog.tsx';
import { EmptyState } from '../ds/empty-state.tsx';
import { Field } from '../ds/field.tsx';
import { Icon } from '../ds/icon.tsx';
import { bot, plus } from '../ds/icons.ts';
import { Table } from '../ds/table.tsx';
import { t } from '../messages/index.ts';
import { splitOnce } from '../names.ts';
import { href } from '../routes.ts';
import { Unread } from '../views/states.tsx';
import { AgentsNav } from './nav.tsx';
import { NeedsDialog } from './needs.tsx';
import { providerKnown } from './provider-known.ts';
import { RowActions, killState, killedText, part, shownOr, timeOf, useRows } from './parts.tsx';

/** What a dialog is open for. */
type Asking =
  | { readonly kind: 'kill'; readonly p: AdminPrincipal }
  | { readonly kind: 'remove'; readonly p: AdminPrincipal }
  // `add`: a role to put in the field; `target`: What it needs asked, and checks it again after.
  | { readonly kind: 'roles'; readonly p: AdminPrincipal; readonly add?: string; readonly target?: string }
  | { readonly kind: 'needs'; readonly p: AdminPrincipal; readonly target: string };

export function Principals() {
  const { lists, ready, change, load, status, setStatus, done, failed } = useRows({
    page: 'app-agents',
    read: () => Promise.all([allPages((page) => api.adminPrincipalList(page)), allPages((page) => api.adminKillList(page))]).then(([principals, kills]) => ({ principals, kills })),
    missed: (how, name) => t(how === 'gone' ? 'agents.gone' : 'agents.stale', { name }),
    said: takeFlash,
  });
  const [asking, setAsking] = useState<Asking | null>(null);
  // Whether the server has no LLM provider: null until read, or when it can't be.
  const [noProvider, setNoProvider] = useState<boolean | null>(null);
  const providersAsked = useRef(0);

  const readProviders = () => {
    const seq = ++providersAsked.current;
    api.adminProviderList().then(
      (list) => {
        if (seq !== providersAsked.current) return;
        setNoProvider(list.items.length === 0);
        providerKnown(list.items.length > 0);
      },
      () => {
        if (seq !== providersAsked.current) return;
        setNoProvider(null);
        providerKnown(null);
      },
    );
  };
  useEffect(() => {
    readProviders();
    const back = () => {
      if (document.visibilityState === 'visible') readProviders();
    };
    document.addEventListener('visibilitychange', back);
    return () => document.removeEventListener('visibilitychange', back);
  }, []);

  /** Shows the row of `name` as `now` says, or without it (null), until the lists are read again. */
  const update = (name: string, now: (p: AdminPrincipal) => AdminPrincipal | null) =>
    change(({ principals, kills }) => ({ principals: principals.flatMap((p) => (p.name === name ? (now(p) ?? []) : p)), kills }));

  const lift = (agent: string, name: string, from: 'principal' | 'kills', gone = false) => {
    setStatus('');
    api.adminAgentLift(agent).then(
      () => {
        change(({ principals, kills }) => ({ principals: principals.map((p) => (p.id === agent ? { ...p, killed: null } : p)), kills: kills.filter((k) => k.agent !== agent) }));
        const principal = from === 'principal' ? ready?.principals.find((p) => p.id === agent) : undefined;
        const words = t(gone ? 'agents.lifted.gone' : 'admin-agents.lifted', { name });
        // From the kills' table, whose row goes, the focus goes to its heading.
        if (principal !== undefined) done(words, 'kill', principal.name);
        else if (ready?.kills.some((k) => k.agent !== agent) === true) done(words, 'kills-heading');
        else {
          // The last one: the table goes with it, and the focus goes to the page's heading.
          done(words);
          document.querySelector<HTMLElement>('main h1')?.focus();
        }
      },
      (e: unknown) => failed(name, e),
    );
  };

  return (
    <>
      <AgentsNav current="principals" />
      {noProvider === true && (
        <Card needs testId="app-agents-no-provider">
          <div class="agents-no-provider">
            <p>{t('agents.no-provider')}</p>
            <a
              href={href({ view: 'admin-providers' })}
              class="ds-button primary"
              data-testid="app-agents-provider-add"
              onClick={askOnClick('provider')}
            >
              <Icon icon={plus} />
              {t('providers.add')}
            </a>
          </div>
        </Card>
      )}
      <p role="status" data-testid="app-agents-status" class="admin-status">
        {status}
      </p>
      <p role="status" data-testid="app-agents-count" class="view-text">
        {ready !== null ? t('agents.count', { count: ready.principals.length }) : ''}
      </p>
      <Unread read={lists} onRetry={load} />
      {ready?.principals.length === 0 && (
        <EmptyState
          icon={bot}
          text={t('agents.empty')}
          hint={t('agents.empty.hint')}
          action={
            <a href={href({ view: 'admin-agent-new' })} class="ds-button secondary" data-testid="app-agents-empty-add">
              <Icon icon={plus} />
              {t('agents.add')}
            </a>
          }
        />
      )}
      {ready !== null && ready.principals.length > 0 && (
        <Table
          id="app-agents-table"
          wraps
          caption={t('agents.table.caption')}
            captionHidden
          columns={[t('agents.table.name'), t('agents.table.roles'), t('agents.table.key'), t('agents.table.added'), t('agents.table.state')]}
          actions={t('agents.table.actions')}
          rows={ready.principals.map((p) => ({
            key: p.name,
            header: (
              <span class="agents-name" data-testid={`app-agents-principal-${p.name}`}>
                {p.name}
              </span>
            ),
            cells: [
              p.settings.roles.length === 0 ? t('agents.roles.none') : p.settings.roles.join(', '),
              <code key="key" class="agents-key">
                {p.jkt.slice(0, 12)}
              </code>,
              timeOf(p.created_at),
              killState(p.killed, `app-agents-state-${p.name}`),
            ],
            actions: (
              <RowActions
                page="app-agents"
                row={p.name}
                name={p.name}
                items={[
                  p.killed === null
                    ? { id: 'kill', text: t('admin-agents.kill'), label: t('admin-agents.kill.label', { name: p.name }), onSelect: () => setAsking({ kind: 'kill', p }) }
                    : { id: 'lift', text: t('admin-agents.lift'), label: t('admin-agents.lift.label', { name: p.name }), onSelect: () => lift(p.id, p.name, 'principal') },
                  { id: 'needs', text: t('agents.needs'), onSelect: () => setAsking({ kind: 'needs', p, target: '' }) },
                  { id: 'roles', text: t('agents.roles'), onSelect: () => setAsking({ kind: 'roles', p }) },
                  { id: 'remove', text: t('agents.remove'), separated: true, onSelect: () => setAsking({ kind: 'remove', p }) },
                ]}
              />
            ),
          }))}
        />
      )}
      {ready !== null && ready.kills.length > 0 && (
        <div class="agents-section">
          <h2 id="app-agents-kills-heading" data-testid="app-agents-kills-heading" tabIndex={-1}>
            {t('agents.kills.title')}
          </h2>
          <p class="view-text">{t('agents.kills.text')}</p>
          <Table
            id="app-agents-kills-table"
            wraps
            caption={t('agents.kills.caption')}
            captionHidden
            columns={[t('agents.kills.agent'), t('agents.kills.kind'), t('agents.kills.at'), t('agents.kills.by'), t('agents.kills.reason')]}
            actions={t('agents.kills.actions')}
            rows={ready.kills.map((k) => {
              const name = k.name ?? k.agent;
              return {
                key: k.agent,
                header: (
                  <span class="agents-name" data-testid={`app-agents-killed-${k.agent}`}>
                    {name}
                  </span>
                ),
                cells: [
                  t(`agents.kind.${k.kind}`),
                  timeOf(k.at),
                  <span key="by" class="agents-name">
                    {k.by_who}
                  </span>,
                  <span key="reason" class="agents-kill-reason" data-testid="app-agents-kills-reason">
                    {k.reason === '' ? t('agents.kills.reason.none') : k.reason}
                  </span>,
                ],
                actions: (
                  <RowActions
                    page="app-agents-kills"
                    row={part(k.agent)}
                    name={name}
                    items={[{ id: 'lift', text: t('admin-agents.lift'), label: t('admin-agents.lift.label', { name }), row: '', onSelect: () => lift(k.agent, name, 'kills', k.name === null) }]}
                  />
                ),
              };
            })}
          />
        </div>
      )}
      <KillDialog
        p={asking?.kind === 'kill' ? asking.p : null}
        onCancel={() => setAsking(null)}
        onKilled={(p, kill) => {
          update(p.name, (row) => ({ ...row, killed: { kill: kill.kill, at: kill.at, by: kill.by, reason: kill.reason } }));
          setAsking(null);
          done(killedText(p.name, kill));
        }}
        onFailed={(p, e) => {
          setAsking(null);
          failed(p.name, e);
        }}
      />
      <ConfirmDialog
        id="app-agents-remove"
        item={asking?.kind === 'remove' ? asking.p : null}
        title={(p) => t('agents.remove.title', { name: p.name })}
        message={() => t('agents.remove.message')}
        confirm={t('agents.remove.confirm')}
        onCancel={() => setAsking(null)}
        onConfirm={(p) =>
          api.adminPrincipalDelete(p.name, { ifMatch: p.etag }).then(
            () => {
              // The row goes with the dialog, so the focus goes to the heading.
              update(p.name, () => null);
              setAsking(null);
              done(t('agents.removed', { name: p.name }));
            },
            (e: unknown) => {
              setAsking(null);
              failed(p.name, e);
            },
          )
        }
      />
      <NeedsDialog asked={asking?.kind === 'needs' ? asking : null} onClose={() => setAsking(null)} onGrant={(p, add, target) => setAsking({ kind: 'roles', p, add, target })} />
      <RolesDialog
        p={asking?.kind === 'roles' ? asking.p : null}
        add={asking?.kind === 'roles' ? asking.add : undefined}
        onCancel={() => setAsking(null)}
        onSaved={(p) => {
          const target = asking?.kind === 'roles' ? asking.target : undefined;
          update(p.name, () => p);
          setAsking(target === undefined ? null : { kind: 'needs', p, target });
          done(t('agents.roles.saved', { name: p.name }));
        }}
        onFailed={(p, e) => {
          setAsking(null);
          failed(p.name, e);
        }}
      />
    </>
  );
}

/** "Kill NAME?", with an optional reason; Cancel has the focus. */
function KillDialog({ p, onCancel, onKilled, onFailed }: {
  readonly p: AdminPrincipal | null;
  readonly onCancel: () => void;
  readonly onKilled: (p: AdminPrincipal, kill: AdminKill) => void;
  readonly onFailed: (p: AdminPrincipal, e: unknown) => void;
}) {
  const [reason, setReason] = useState('');
  const [error, setError] = useState<string | undefined>(undefined);
  const name = useShown(p)?.name ?? '';
  useLayoutEffect(() => {
    setReason('');
    setError(undefined);
  }, [p?.name]);

  return (
    <ConfirmDialog
      id="app-agents-kill"
      item={p}
      title={() => t('agents.kill.title', { name })}
      message={() => t('agents.kill.message')}
      confirm={t('agents.kill.confirm')}
      onCancel={onCancel}
      onConfirm={(p) => {
        setError(undefined);
        return api.adminAgentKill(p.id, reason.trim() === '' ? {} : { reason }).then(
          (kill) => onKilled(p, kill),
          (e: unknown) => {
            const at = fieldErrors(e).find((f) => f.name === '/reason');
            if (at !== undefined) setError(at.detail);
            else onFailed(p, e);
          },
        );
      }}
      // Killed, the row's Kill is Lift now: the focus goes there (else back to Kill).
      returnFocus={() => shownOr(`app-agents-lift-${name}`, `app-agents-actions-${name}`)}
    >
      <Field
        id="app-agents-kill-reason"
        label={t('agents.kill.reason')}
        description={t('agents.kill.reason.help')}
        value={reason}
        onInput={setReason}
        error={error}
        errorAlert
      />
    </ConfirmDialog>
  );
}

/** A principal's roles, saved by the tag the list read; the field has the focus. */
function RolesDialog({ p, add, onCancel, onSaved, onFailed }: {
  readonly p: AdminPrincipal | null;
  readonly add: string | undefined;
  readonly onCancel: () => void;
  readonly onSaved: (p: AdminPrincipal) => void;
  readonly onFailed: (p: AdminPrincipal, e: unknown) => void;
}) {
  const name = useShown(p)?.name ?? '';
  const form = useForm('app-agents-roles', { field: p === null ? '' : [...p.settings.roles, ...(add === undefined ? [] : [add])].join(' ') }, p?.name);

  const save = () => {
    if (p === null) return;
    form.setBusy(true);
    api.adminPrincipalPut(p.name, { jwk: p.settings.jwk, roles: splitOnce(form.values.field) }, { ifMatch: p.etag }).then(onSaved, (e: unknown) => {
      const at = fieldErrors(e).find((f) => f.name.startsWith('/roles'));
      if (at === undefined) onFailed(p, e);
      else form.fail(['field', roleInvalid(at.name) ? t('agents.role-invalid') : at.detail]);
    });
  };

  return (
    <FormDialog form={form} open={p !== null} title={t('agents.roles.title', { name })} message={<p>{t('agents.roles.message')}</p>} onClose={onCancel} onSubmit={save} submit={t('agents.roles.save')} send="save">
      {form.field('field', t('agents.roles.field'), { description: t('agents.roles.help'), first: true })}
    </FormDialog>
  );
}

// Service principals (Agents' access): every agent that signs in with a key of its own, in a table with
// its roles, its key's thumbprint, when it was added and whether it is killed; and the agents killed
// now, of every kind. An admin adds one (its own page, from the page header's action), changes its
// roles (a dialog, by its tag), kills it with an optional reason (a dialog: the answer comes once
// the kill is enforced), lifts a kill, and removes one (a dialog, by its tag). A row's Kill or Lift
// is its button, and its menu has it, Change roles and Remove; at a tablet's width the button goes.
// The status line says what the last action did.
//
// Focus: a removed row goes with its dialog, so the dialog gives the focus to the heading; a kill
// puts Lift where Kill was, and a lift Kill where Lift was, and the focus goes there (to the row's
// menu where the button goes); a lift from the kills' table, whose row goes, focuses that table's
// heading.
//
// While the server has no LLM provider, which a new server needs before any person can give an
// agent a task, the page says so at its top, with Set up a provider: LLM providers' dialog, there.
// It reads the providers again when its tab comes back.

import type { AdminKill, AdminPrincipal } from '@salsa/api';
import { useContext, useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks';

import { roleInvalid, rolesOf } from '../agents.ts';
import { allPages, api, fieldErrors, isCode, messageOf, notFound, refusalOf, signedOut } from '../api.ts';
import { askOnClick } from '../admin/ask.ts';
import { takeFlash } from '../admin/common.ts';
import { Button } from '../ds/button.tsx';
import { Card } from '../ds/card.tsx';
import { ConfirmDialog, Dialog, useShown } from '../ds/dialog.tsx';
import { EmptyState } from '../ds/empty-state.tsx';
import { Field } from '../ds/field.tsx';
import { Icon } from '../ds/icon.tsx';
import { bot, circleCheck, plus } from '../ds/icons.ts';
import { Table } from '../ds/table.tsx';
import { t } from '../messages/index.ts';
import { withUnreached } from '../mine/model.ts';
import { href } from '../routes.ts';
import { ErrorState, Loading } from '../views/states.tsx';
import { User } from '../views/user.ts';
import { AgentsNav } from './nav.tsx';
import { part } from './clients.tsx';
import { RowMenu, focusShown, killState, shownOr, timeOf } from './parts.tsx';

type Lists =
  | { readonly state: 'loading' }
  | { readonly state: 'error'; readonly message: string }
  | { readonly state: 'ready'; readonly principals: readonly AdminPrincipal[]; readonly kills: readonly AdminKill[] };

/** What a dialog is open for. */
type Asking =
  | { readonly kind: 'kill'; readonly p: AdminPrincipal }
  | { readonly kind: 'remove'; readonly p: AdminPrincipal }
  | { readonly kind: 'roles'; readonly p: AdminPrincipal };

/** The kill's words for the status line. */
function killedText(name: string, kill: AdminKill): string {
  const killed = t('agents.killed', {
    name,
    sessions: t('agents.killed.sessions', { count: kill.sessions ?? 0 }),
    jobs: t('agents.killed.jobs', { count: kill.jobs ?? 0 }),
  });
  return withUnreached(killed, kill.unreached);
}

export function Principals() {
  const { signedOut: onSignedOut } = useContext(User);
  const [lists, setLists] = useState<Lists>({ state: 'loading' });
  const [status, setStatus] = useState(takeFlash);
  const [asking, setAsking] = useState<Asking | null>(null);
  const [focusNext, setFocusNext] = useState<string | null>(null);
  const asked = useRef(0);
  const killsHeading = useRef<HTMLHeadingElement>(null);
  // Whether the server has no LLM provider: null until read, or when it can't be.
  const [noProvider, setNoProvider] = useState<boolean | null>(null);
  const providersAsked = useRef(0);

  const readProviders = () => {
    const seq = ++providersAsked.current;
    api.adminProviderList().then(
      (list) => {
        if (seq === providersAsked.current) setNoProvider(list.items.length === 0);
      },
      () => {
        if (seq === providersAsked.current) setNoProvider(null);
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

  const load = () => {
    const seq = ++asked.current;
    Promise.all([
      allPages((cursor) => api.adminPrincipalList(cursor === undefined ? { limit: 200 } : { limit: 200, cursor })),
      allPages((cursor) => api.adminKillList(cursor === undefined ? { limit: 200 } : { limit: 200, cursor })),
    ]).then(
      ([principals, kills]) => {
        if (seq === asked.current) setLists({ state: 'ready', principals, kills });
      },
      (e: unknown) => {
        if (seq !== asked.current) return;
        if (signedOut(e)) onSignedOut();
        else setLists({ state: 'error', message: messageOf(e) });
      },
    );
  };
  useEffect(load, []);

  // The focus goes to the control that took the place of the one used, once it is drawn.
  useLayoutEffect(() => {
    // A row's Kill or Lift goes where the table is narrow (its menu has it): there its menu takes it.
    if (focusNext === null) return;
    if (focusNext === 'kills-heading') {
      if (killsHeading.current === null) return;
      killsHeading.current.focus();
      setFocusNext(null);
    } else if (focusShown(focusNext, focusNext.replace(/^app-agents-(kill|lift)-/, 'app-agents-actions-'))) setFocusNext(null);
  }, [focusNext, lists]);

  /** Shows `p` as it is now (its row) at once, then reads both lists again. */
  const update = (name: string, change: (p: AdminPrincipal) => AdminPrincipal | null) => {
    setLists((shown) => {
      if (shown.state !== 'ready') return shown;
      const principals = shown.principals.flatMap((p) => {
        if (p.name !== name) return [p];
        const next = change(p);
        return next === null ? [] : [next];
      });
      return { ...shown, principals };
    });
  };

  const failed = (name: string, e: unknown) => {
    if (signedOut(e)) onSignedOut();
    else if (isCode(e, 412)) setStatus(t('agents.stale', { name }));
    else if (notFound(e)) setStatus(t('agents.gone', { name }));
    // A sysadmin's change of an agent's role that makes a kind of admin: the server's words.
    else setStatus(refusalOf(e));
    load();
  };

  const lift = (agent: string, name: string, from: 'principal' | 'kills', gone = false) => {
    setStatus('');
    api.adminAgentLift(agent).then(
      () => {
        setStatus(t(gone ? 'agents.lifted.gone' : 'agents.lifted', { name }));
        setLists((shown) =>
          shown.state !== 'ready'
            ? shown
            : {
                ...shown,
                principals: shown.principals.map((p) => (p.id === agent ? { ...p, killed: null } : p)),
                kills: shown.kills.filter((k) => k.agent !== agent),
              },
        );
        const principal = lists.state === 'ready' ? lists.principals.find((p) => p.id === agent) : undefined;
        setFocusNext(from === 'principal' && principal !== undefined ? `app-agents-kill-${principal.name}` : 'kills-heading');
        load();
      },
      (e: unknown) => failed(name, e),
    );
  };

  const ready = lists.state === 'ready' ? lists : null;
  return (
    <>
      <AgentsNav current="principals" />
      {noProvider === true && (
        <Card needs testId="app-agents-no-provider">
          <div class="agents-no-provider">
            <p>{t('agents.no-provider')}</p>
            <a
              href={href({ view: 'admin-providers' })}
              class="ds-button secondary"
              onClick={askOnClick('provider')}
              data-testid="app-agents-no-provider-add"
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
      {lists.state === 'loading' && <Loading />}
      {lists.state === 'error' && <ErrorState message={lists.message} onRetry={load} />}
      {ready !== null && ready.principals.length === 0 && (
        <EmptyState
          icon={bot}
          text={t('agents.empty')}
          hint={t('agents.empty.hint')}
          testId="app-agents-empty"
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
            // Kill (or Lift) is the row's button, and its menu has it, its roles and Remove; where the
            // table is narrow, the button goes.
            actions: (
              <>
                <span class="ds-table-spare ds-table-group">
                  {p.killed === null ? (
                    <Button variant="quiet" size="small" testId={`app-agents-kill-${p.name}`} label={t('agents.kill.label', { name: p.name })} onClick={() => setAsking({ kind: 'kill', p })}>
                      {t('agents.kill')}
                    </Button>
                  ) : (
                    <Button variant="quiet" size="small" testId={`app-agents-lift-${p.name}`} label={t('agents.lift.label', { name: p.name })} onClick={() => lift(p.id, p.name, 'principal')}>
                      {t('agents.lift')}
                    </Button>
                  )}
                </span>
                <RowMenu
                  id={`app-agents-actions-${p.name}`}
                  name={p.name}
                  items={[
                    p.killed === null
                      ? { id: 'kill', text: t('agents.kill'), testId: `app-agents-menu-kill-${p.name}`, onSelect: () => setAsking({ kind: 'kill', p }) }
                      : { id: 'lift', text: t('agents.lift'), testId: `app-agents-menu-lift-${p.name}`, onSelect: () => lift(p.id, p.name, 'principal') },
                    { id: 'roles', text: t('agents.roles'), testId: `app-agents-roles-${p.name}`, onSelect: () => setAsking({ kind: 'roles', p }) },
                    { id: 'remove', text: t('agents.remove'), testId: `app-agents-remove-${p.name}`, separated: true, onSelect: () => setAsking({ kind: 'remove', p }) },
                  ]}
                />
              </>
            ),
          }))}
        />
      )}
      {ready !== null && (
        <div data-testid="app-agents-kills">
          <h2 id="app-agents-kills-heading" tabIndex={-1} ref={killsHeading}>
            {t('agents.kills.title')}
          </h2>
          <p class="view-text">{t('agents.kills.text')}</p>
          {ready.kills.length === 0 ? (
            <EmptyState icon={circleCheck} text={t('agents.kills.empty')} testId="app-agents-kills-empty" />
          ) : (
            <Table
              id="app-agents-kills-table"
              wraps
              caption={t('agents.kills.caption')}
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
                  // Lift; where the table is narrow, its menu has it.
                  actions: (
                    <>
                      <span class="ds-table-spare ds-table-group">
                        <Button variant="quiet" size="small" testId="app-agents-kills-lift" label={t('agents.lift.label', { name })} onClick={() => lift(k.agent, name, 'kills', k.name === null)}>
                          {t('agents.lift')}
                        </Button>
                      </span>
                      <span class="ds-table-narrow">
                        <RowMenu
                          id={`app-agents-kills-actions-${part(k.agent)}`}
                          name={name}
                          items={[{ id: 'lift', text: t('agents.lift'), testId: 'app-agents-kills-menu-lift', onSelect: () => lift(k.agent, name, 'kills', k.name === null) }]}
                        />
                      </span>
                    </>
                  ),
                };
              })}
            />
          )}
        </div>
      )}
      <KillDialog
        p={asking?.kind === 'kill' ? asking.p : null}
        onCancel={() => setAsking(null)}
        onKilled={(p, kill) => {
          update(p.name, (row) => ({ ...row, killed: { kill: kill.kill, at: kill.at, by: kill.by, reason: kill.reason } }));
          setAsking(null);
          setStatus(killedText(p.name, kill));
          load();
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
              setStatus(t('agents.removed', { name: p.name }));
              load();
            },
            (e: unknown) => {
              setAsking(null);
              failed(p.name, e);
            },
          )
        }
      />
      <RolesDialog
        p={asking?.kind === 'roles' ? asking.p : null}
        onCancel={() => setAsking(null)}
        onSaved={(p) => {
          update(p.name, () => p);
          setAsking(null);
          setStatus(t('agents.roles.saved', { name: p.name }));
          load();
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
function RolesDialog({ p, onCancel, onSaved, onFailed }: {
  readonly p: AdminPrincipal | null;
  readonly onCancel: () => void;
  readonly onSaved: (p: AdminPrincipal) => void;
  readonly onFailed: (p: AdminPrincipal, e: unknown) => void;
}) {
  const field = useRef<HTMLInputElement>(null);
  const [roles, setRoles] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | undefined>(undefined);
  const name = useShown(p)?.name ?? '';
  useLayoutEffect(() => {
    setRoles(p === null ? '' : p.settings.roles.join(' '));
    setBusy(false);
    setError(undefined);
  }, [p?.name]);

  const save = () => {
    if (p === null) return;
    setBusy(true);
    setError(undefined);
    api.adminPrincipalPut(p.name, { jwk: p.settings.jwk, roles: rolesOf(roles) }, { ifMatch: p.etag }).then(
      (saved) => onSaved(saved),
      (e: unknown) => {
        setBusy(false);
        const at = fieldErrors(e).find((f) => f.name.startsWith('/roles'));
        if (at !== undefined) setError(roleInvalid(at.name) ? t('agents.role-invalid') : at.detail);
        else onFailed(p, e);
      },
    );
  };

  return (
    <Dialog
      id="app-agents-roles-dialog"
      open={p !== null}
      title={t('agents.roles.title', { name })}
      message={<p>{t('agents.roles.message')}</p>}
      onClose={onCancel}
      initialFocus={field}
      buttons={
        <>
          <Button variant="primary" busy={busy} testId="app-agents-roles-save" onClick={save}>
            {t('agents.roles.save')}
          </Button>
          <Button busy={busy} testId="app-agents-roles-cancel" onClick={onCancel}>
            {t('agents.roles.cancel')}
          </Button>
        </>
      }
    >
      <Field
        id="app-agents-roles-field"
        label={t('agents.roles.field')}
        description={t('agents.roles.help')}
        value={roles}
        onInput={setRoles}
        inputRef={field}
        error={error}
        errorAlert
      />
    </Dialog>
  );
}

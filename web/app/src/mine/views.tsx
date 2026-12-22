// Your agents: what acts for the signed-in person, `/app/me/agents`, from the
// user's menu. Two tables: their connected apps (`app_list`: the hosted MCP clients they consented
// to) and their connector tokens (`connector_token_list`), each row with its agent's load and kill,
// and Kill (`agent_kill`: the answer comes once the kill is enforced), Lift the kill (`agent_lift`;
// a kill an admin made shows who, and no Lift) and Revoke (a dialog, Cancel focused:
// `app_revoke`, `connector_token_revoke`). New connector token opens a dialog: a name, the tools,
// the targets (the person's: a target picker that searches `target_list` as they type, with the
// first page of them and their recent ones offered) and a lifetime; Make the token
// (`connector_token_create`) shows it once, read-only, with Copy. Done or Escape forgets it: it is
// never in a URL, storage or the console.
//
// The lists are read at once, after each change, and every 5 s while the page is visible, so an
// app allowed in another tab shows, and a row's load follows its sessions. Focus: a kill puts Lift
// where Kill was and a lift Kill where Lift was, and the focus goes there; a revoked row goes with
// its dialog, whose focus goes to its table's heading.

import type { AdminKill, ConnectedApp, ConnectorToken, ConnectorTokenCreated, TargetList } from '@salsa/api';
import { useContext, useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks';

import { useAsked } from '../admin/ask.ts';
import { allPages, api, fieldErrors, isCode, messageOf, notFound, signedOut } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { CheckboxGroup } from '../ds/checkbox-group.tsx';
import { ConfirmDialog, Dialog } from '../ds/dialog.tsx';
import { Field } from '../ds/field.tsx';
import { Select } from '../ds/select.tsx';
import { Table } from '../ds/table.tsx';
import { t } from '../messages/index.ts';
import { TargetsPicker } from '../runs/target-picker.tsx';
import { ErrorState, Loading } from '../views/states.tsx';
import { User } from '../views/user.ts';
import { when } from '../when.ts';
import { TOOLS, TTLS, type TokenDraft, draftErrors, killedText, loadText, stateText, toolsOf, withUnreached } from './model.ts';

/** How often the lists are read again while the page is visible. */
export const POLL_MS = 5000;

type Lists =
  | { readonly state: 'loading' }
  | { readonly state: 'error'; readonly message: string }
  | { readonly state: 'ready'; readonly apps: readonly ConnectedApp[]; readonly tokens: readonly ConnectorToken[] };

/** A row of either table, as Kill, Lift and Revoke see it. */
interface Row {
  readonly kind: 'app' | 'token';
  readonly id: string;
  readonly agent: string;
  readonly name: string;
  /** The tag a revoke sends, as the list read it. */
  readonly etag: string;
}

/** A focusable element by its test id, once it is in the page. */
function byTestId(id: string): HTMLElement | null {
  return document.querySelector<HTMLElement>(`[data-testid="${CSS.escape(id)}"]`);
}

/** A test id's part for an id: its letters and digits. */
function part(id: string): string {
  return id.replace(/[^A-Za-z0-9-]/g, '_');
}

export function MineView() {
  const { signedOut: onSignedOut } = useContext(User);
  const [lists, setLists] = useState<Lists>({ state: 'loading' });
  const [status, setStatus] = useState('');
  const [revoking, setRevoking] = useState<Row | null>(null);
  // The heading of the table whose row was revoked: the row goes, so the focus goes there.
  const revokedFrom = useRef<string | null>(null);
  const [making, setMaking] = useState(false);
  // Connector tokens' New connector token (an admin's page) opens this page's dialog.
  useAsked('token', () => setMaking(true));
  const [busy, setBusy] = useState<string | null>(null);
  const [focusNext, setFocusNext] = useState<string | null>(null);
  const asked = useRef(0);

  const load = () => {
    const seq = ++asked.current;
    Promise.all([
      allPages((cursor) => api.appList(cursor === undefined ? { limit: 200 } : { limit: 200, cursor })),
      allPages((cursor) => api.connectorTokenList(cursor === undefined ? { limit: 200 } : { limit: 200, cursor })),
    ]).then(
      ([apps, tokens]) => {
        if (seq === asked.current) setLists({ state: 'ready', apps, tokens });
      },
      (e: unknown) => {
        if (seq !== asked.current) return;
        if (signedOut(e)) onSignedOut();
        else setLists((shown) => (shown.state === 'ready' ? shown : { state: 'error', message: messageOf(e) }));
      },
    );
  };
  useEffect(() => {
    load();
    const timer = window.setInterval(() => {
      if (document.visibilityState === 'visible') load();
    }, POLL_MS);
    return () => window.clearInterval(timer);
  }, []);

  useLayoutEffect(() => {
    if (focusNext === null) return;
    const next = byTestId(focusNext);
    if (next !== null) {
      next.focus();
      setFocusNext(null);
    }
  }, [focusNext, lists]);

  /** Shows the row of `agent` with `killed` at once, until the lists are read again. */
  const mark = (agent: string, killed: ConnectedApp['killed']) => {
    setLists((shown) =>
      shown.state !== 'ready'
        ? shown
        : {
            ...shown,
            apps: shown.apps.map((a) => (a.agent === agent ? { ...a, killed } : a)),
            tokens: shown.tokens.map((k) => (k.agent === agent ? { ...k, killed } : k)),
          },
    );
  };

  const failed = (row: Row, e: unknown) => {
    if (signedOut(e)) onSignedOut();
    else if (notFound(e)) setStatus(t('mine.gone', { name: row.name }));
    else if (isCode(e, 412)) setStatus(t('mine.stale', { name: row.name }));
    else if (isCode(e, 403, 'forbidden')) setStatus(t('mine.admin-kill', { name: row.name }));
    else setStatus(messageOf(e));
    load();
  };

  const kill = (row: Row) => {
    setStatus('');
    setBusy(row.agent);
    api.agentKill(row.agent, {}).then(
      (k: AdminKill) => {
        setBusy(null);
        mark(row.agent, { kill: k.kill, at: k.at, by: k.by, by_who: k.by_who, reason: k.reason, liftable: true });
        setStatus(withUnreached(killedText(row.name, k.sessions ?? 0, k.jobs ?? 0), k.unreached));
        setFocusNext(`app-mine-lift-${part(row.agent)}`);
        load();
      },
      (e: unknown) => {
        setBusy(null);
        failed(row, e);
      },
    );
  };

  const lift = (row: Row) => {
    setStatus('');
    setBusy(row.agent);
    api.agentLift(row.agent).then(
      () => {
        setBusy(null);
        mark(row.agent, null);
        setStatus(t('mine.lifted', { name: row.name }));
        setFocusNext(`app-mine-kill-${part(row.agent)}`);
        load();
      },
      (e: unknown) => {
        setBusy(null);
        failed(row, e);
      },
    );
  };

  /** Kill, or Lift the kill when the person made it; nothing when an admin did. */
  const killOrLift = (row: Row, killed: ConnectedApp['killed']) => {
    if (killed === null) {
      return (
        <Button testId={`app-mine-kill-${part(row.agent)}`} busy={busy === row.agent} label={t('mine.kill.label', { name: row.name })} onClick={() => kill(row)}>
          {t('mine.kill')}
        </Button>
      );
    }
    if (!killed.liftable) return null;
    return (
      <Button testId={`app-mine-lift-${part(row.agent)}`} busy={busy === row.agent} label={t('mine.lift.label', { name: row.name })} onClick={() => lift(row)}>
        {t('mine.lift')}
      </Button>
    );
  };

  const stateCell = (row: Row, killed: ConnectedApp['killed']) => (
    <span key="state" data-testid={`app-mine-state-${part(row.agent)}`}>
      {stateText(killed, when)}
    </span>
  );

  const ready = lists.state === 'ready' ? lists : null;
  return (
    <>
      <p class="view-text">{t('mine.text')}</p>
      <p role="status" data-testid="app-mine-status" class="admin-status">
        {status}
      </p>
      {lists.state === 'loading' && <Loading />}
      {lists.state === 'error' && <ErrorState message={lists.message} onRetry={load} />}
      {ready !== null && (
        <section data-testid="app-mine-apps" aria-labelledby="app-mine-apps-heading">
          <h2 id="app-mine-apps-heading" tabIndex={-1}>
            {t('mine.apps.title')}
          </h2>
          <p class="view-text">{t('mine.apps.text')}</p>
          {ready.apps.length === 0 ? (
            <p data-testid="app-mine-apps-empty">{t('mine.apps.empty')}</p>
          ) : (
            <Table
              id="app-mine-apps-table"
              caption={t('mine.apps.caption')}
              columns={[t('mine.apps.name'), t('mine.apps.client'), t('mine.apps.since'), t('mine.apps.used'), t('mine.apps.targets'), t('mine.apps.load'), t('mine.apps.state')]}
              actions={t('mine.apps.actions')}
              rows={ready.apps.map((a) => {
                const row: Row = { kind: 'app', id: a.id, agent: a.agent, name: a.name, etag: a.etag };
                return {
                  key: a.id,
                  header: <span data-testid={`app-mine-app-${a.id}`}>{a.name}</span>,
                  cells: [
                    <code key="client" class="agents-command">
                      {a.client_id}
                    </code>,
                    <time key="since" dateTime={a.created_at}>
                      {when(a.created_at)}
                    </time>,
                    a.last_used_at === null ? t('mine.never') : when(a.last_used_at),
                    a.targets === null ? t('mine.apps.targets.all') : a.targets.join(', '),
                    <span key="load" data-testid={`app-mine-load-${part(a.agent)}`}>
                      {loadText(a.sessions, a.jobs)}
                    </span>,
                    stateCell(row, a.killed),
                  ],
                  actions: (
                    <>
                      {killOrLift(row, a.killed)}
                      <Button testId={`app-mine-revoke-${a.id}`} label={t('mine.apps.revoke.label', { name: a.name })} onClick={() => setRevoking(row)}>
                        {t('mine.revoke')}
                      </Button>
                    </>
                  ),
                };
              })}
            />
          )}
        </section>
      )}
      {ready !== null && (
        <section data-testid="app-mine-tokens" aria-labelledby="app-mine-tokens-heading">
          <h2 id="app-mine-tokens-heading" tabIndex={-1}>
            {t('mine.tokens.title')}
          </h2>
          <p class="view-text">{t('mine.tokens.text')}</p>
          <div class="admin-top">
            <Button variant="primary" testId="app-mine-token-new" onClick={() => setMaking(true)}>
              {t('mine.tokens.new')}
            </Button>
          </div>
          {ready.tokens.length === 0 ? (
            <p data-testid="app-mine-tokens-empty">{t('mine.tokens.empty')}</p>
          ) : (
            <Table
              id="app-mine-tokens-table"
              caption={t('mine.tokens.caption')}
              columns={[t('mine.tokens.name'), t('mine.tokens.tools'), t('mine.tokens.targets'), t('mine.tokens.expires'), t('mine.apps.used'), t('mine.apps.load'), t('mine.apps.state')]}
              actions={t('mine.apps.actions')}
              rows={ready.tokens.map((k) => {
                const row: Row = { kind: 'token', id: k.id, agent: k.agent, name: k.name, etag: k.etag };
                return {
                  key: k.id,
                  header: <span data-testid={`app-mine-token-${k.id}`}>{k.name}</span>,
                  cells: [
                    k.tools.join(', '),
                    k.targets.join(', '),
                    <time key="expires" dateTime={k.expires_at}>
                      {when(k.expires_at)}
                    </time>,
                    k.last_used_at === null ? t('mine.never') : when(k.last_used_at),
                    <span key="load" data-testid={`app-mine-load-${part(k.agent)}`}>
                      {loadText(k.sessions, k.jobs)}
                    </span>,
                    stateCell(row, k.killed),
                  ],
                  actions: (
                    <>
                      {killOrLift(row, k.killed)}
                      <Button testId={`app-mine-revoke-${k.id}`} label={t('mine.tokens.revoke.label', { name: k.name })} onClick={() => setRevoking(row)}>
                        {t('mine.revoke')}
                      </Button>
                    </>
                  ),
                };
              })}
            />
          )}
        </section>
      )}
      <ConfirmDialog
        id="app-mine-revoke"
        item={revoking}
        title={(row) => t(row.kind === 'app' ? 'mine.apps.revoke.title' : 'mine.tokens.revoke.title', { name: row.name })}
        message={(row) => t(row.kind === 'app' ? 'mine.apps.revoke.message' : 'mine.tokens.revoke.message')}
        confirm={t('mine.revoke')}
        variant="primary"
        onCancel={() => setRevoking(null)}
        onConfirm={(row) => {
          const tag = { ifMatch: row.etag };
          return (row.kind === 'app' ? api.appRevoke(row.id, tag) : api.connectorTokenRevoke(row.id, tag)).then(
            () => {
              revokedFrom.current = row.kind === 'app' ? 'app-mine-apps-heading' : 'app-mine-tokens-heading';
              setRevoking(null);
              setLists((shown) =>
                shown.state !== 'ready'
                  ? shown
                  : { ...shown, apps: shown.apps.filter((a) => a.id !== row.id), tokens: shown.tokens.filter((k) => k.id !== row.id) },
              );
              setStatus(t(row.kind === 'app' ? 'mine.apps.revoked' : 'mine.tokens.revoked', { name: row.name }));
              load();
            },
            (e: unknown) => {
              setRevoking(null);
              failed(row, e);
            },
          );
        }}
        returnFocus={() => {
          const heading = revokedFrom.current;
          revokedFrom.current = null;
          return heading === null ? null : document.getElementById(heading);
        }}
      />
      <NewTokenDialog
        open={making}
        onClose={() => setMaking(false)}
        onMade={(made) => {
          setStatus(t('mine.made', { name: made.name }));
          load();
        }}
        onSignedOut={onSignedOut}
      />
    </>
  );
}

const EMPTY_DRAFT: TokenDraft = { name: '', tools: [], targets: [], ttl: '3600' };

/** New connector token: the form, then the token shown once. */
function NewTokenDialog({ open, onClose, onMade, onSignedOut }: {
  readonly open: boolean;
  readonly onClose: () => void;
  readonly onMade: (made: ConnectorTokenCreated) => void;
  readonly onSignedOut: () => void;
}) {
  const nameField = useRef<HTMLInputElement>(null);
  const tokenField = useRef<HTMLInputElement>(null);
  const [draft, setDraft] = useState<TokenDraft>(EMPTY_DRAFT);
  // The first page of the person's targets.
  const [targets, setTargets] = useState<TargetList | null>(null);
  const [errors, setErrors] = useState<Partial<Record<keyof TokenDraft | 'form', string>>>({});
  // A name left in Targets' field, not added: Make refuses it there rather than go without it.
  const [targetsTyped, setTargetsTyped] = useState('');
  const [busy, setBusy] = useState(false);
  const [made, setMade] = useState<ConnectorTokenCreated | null>(null);
  const [copied, setCopied] = useState<'no' | 'yes' | 'failed'>('no');

  // Each opening starts empty, with the person's targets read now; closing forgets the token.
  useLayoutEffect(() => {
    setDraft(EMPTY_DRAFT);
    setErrors({});
    setBusy(false);
    setMade(null);
    setCopied('no');
    setTargets(null);
    if (!open) return;
    api.targetList({}).then(setTargets, (e: unknown) => {
      if (signedOut(e)) onSignedOut();
      else setErrors({ form: t('mine.new.targets-failed') });
      setTargets({ items: [], next_cursor: null });
    });
  }, [open]);

  useLayoutEffect(() => {
    if (made !== null) {
      tokenField.current?.focus();
      tokenField.current?.select();
    }
  }, [made]);

  const create = () => {
    const found = { ...draftErrors(draft), ...(targetsTyped === '' ? {} : { targets: t('picker.unadded', { typed: targetsTyped }) }) };
    setErrors(found);
    if (Object.keys(found).length > 0) return;
    setBusy(true);
    api.connectorTokenCreate({ name: draft.name, tools: toolsOf(draft.tools), targets: [...draft.targets], ttl_s: Number(draft.ttl) }).then(
      (answer) => {
        setBusy(false);
        setMade(answer);
        onMade(answer);
      },
      (e: unknown) => {
        setBusy(false);
        if (signedOut(e)) {
          onSignedOut();
          return;
        }
        const byField: Partial<Record<keyof TokenDraft | 'form', string>> = {};
        for (const f of fieldErrors(e)) {
          const key = f.name === '/name' ? 'name' : f.name === '/tools' ? 'tools' : f.name === '/targets' ? 'targets' : f.name === '/ttl_s' ? 'ttl' : 'form';
          byField[key] = f.detail;
        }
        setErrors(Object.keys(byField).length > 0 ? byField : { form: messageOf(e) });
      },
    );
  };

  const copy = () => {
    if (made === null) return;
    navigator.clipboard.writeText(made.token).then(
      () => setCopied('yes'),
      () => setCopied('failed'),
    );
  };

  const url = `${window.location.origin}/mcp`;
  return (
    <Dialog
      id="app-mine-new-dialog"
      open={open}
      title={t(made === null ? 'mine.new.title' : 'mine.made.title')}
      onClose={onClose}
      initialFocus={made === null ? nameField : tokenField}
      buttons={
        made === null ? (
          <>
            <Button variant="primary" busy={busy} testId="app-mine-new-create" onClick={create}>
              {t('mine.new.create')}
            </Button>
            <Button busy={busy} testId="app-mine-new-cancel" onClick={onClose}>
              {t('mine.new.cancel')}
            </Button>
          </>
        ) : (
          <Button variant="primary" testId="app-mine-made-done" onClick={onClose}>
            {t('mine.made.done')}
          </Button>
        )
      }
    >
      {made === null ? (
        <form
          id="app-mine-new-form"
          class="ds-form"
          noValidate
          onSubmit={(e) => {
            e.preventDefault();
            if (!busy) create();
          }}
        >
          {errors.form !== undefined && (
            <p role="alert" class="state-error" data-testid="app-mine-new-error">
              {errors.form}
            </p>
          )}
          <Field
            id="app-mine-new-name"
            label={t('mine.new.name')}
            description={t('mine.new.name.help')}
            value={draft.name}
            onInput={(name) => setDraft({ ...draft, name })}
            inputRef={nameField}
            error={errors.name}
            required
          />
          <CheckboxGroup
            id="app-mine-new-tools"
            choiceTestId="app-mine-new-tool"
            legend={t('mine.new.tools')}
            description={t('mine.new.tools.help')}
            choices={TOOLS.map((tool) => ({ value: tool, label: tool }))}
            values={draft.tools}
            onChange={(tools) => setDraft({ ...draft, tools })}
            error={errors.tools}
          />
          {targets === null ? (
            <Loading />
          ) : targets.items.length === 0 ? (
            <>
              <p data-testid="app-mine-new-no-targets">{t('mine.new.targets.none')}</p>
              {/* Make the token says why it makes none (it did nothing without a word). */}
              {errors.targets !== undefined && (
                <p role="alert" class="state-error" data-testid="app-mine-new-targets-error">
                  {t('mine.new.targets.none-error')}
                </p>
              )}
            </>
          ) : (
            <TargetsPicker
              id="app-mine-new-targets"
              testId="app-mine-new-targets"
              legend={t('mine.new.targets')}
              first={targets.items}
              more={targets.next_cursor !== null}
              values={draft.targets}
              onChange={(chosen) => {
                setDraft({ ...draft, targets: chosen });
                // What was said of Targets isn't about the list as it is now.
                setErrors(({ targets: _, ...rest }) => rest);
              }}
              onTyped={setTargetsTyped}
              error={errors.targets}
            />
          )}
          <Select
            id="app-mine-new-ttl"
            label={t('mine.new.ttl')}
            value={draft.ttl}
            choices={TTLS.map(([value, key]) => ({ value, label: t(key) }))}
            onChange={(ttl) => setDraft({ ...draft, ttl })}
            error={errors.ttl}
          />
          {/* Enter in the name submits. */}
          <button type="submit" hidden tabIndex={-1} />
        </form>
      ) : (
        <div data-testid="app-mine-made">
          <p>{t('mine.made.text', { url })}</p>
          <Field id="app-mine-made-token" label={t('mine.made.token')} value={made.token} readOnly inputRef={tokenField} />
          <p>
            <Button testId="app-mine-made-copy" onClick={copy}>
              {copied === 'yes' ? t('mine.made.copied') : copied === 'failed' ? t('mine.made.copy-failed') : t('mine.made.copy')}
            </Button>
          </p>
        </div>
      )}
    </Dialog>
  );
}

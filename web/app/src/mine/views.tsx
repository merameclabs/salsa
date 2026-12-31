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
// its dialog, and the focus goes to its table's heading.

import type { ConnectedApp, ConnectorTokenCreated, TargetList } from '@salsa/api';
import { useEffect, useLayoutEffect, useState } from 'preact/hooks';

import { useAsked } from '../admin/ask.ts';
import { FormDialog, Once, useForm } from '../admin/form.tsx';
import { RowActions, part, timeOf, useRows } from '../agents/parts.tsx';
import { allPages, api } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { CheckboxGroup } from '../ds/checkbox-group.tsx';
import { ConfirmDialog } from '../ds/dialog.tsx';
import { StatusPill } from '../ds/pill.tsx';
import { plus } from '../ds/icons.ts';
import { Table } from '../ds/table.tsx';
import { t } from '../messages/index.ts';
import { TargetsPicker } from '../runs/target-picker.tsx';
import { namesOf } from '../skills/model.ts';
import { Loading, Unread } from '../views/states.tsx';
import { when } from '../when.ts';
import { TOOLS, TTLS, draftErrors, loadText, stateText, toolsOf } from './model.ts';

/** How often the lists are read again while the page is visible. */
export const POLL_MS = 5000;

/** A row of either table, as Kill, Lift and Revoke see it. */
interface Row {
  readonly kind: 'apps' | 'tokens';
  readonly id: string;
  readonly agent: string;
  readonly name: string;
  /** The tag a revoke sends, as the list read it. */
  readonly etag: string;
}

export function MineView() {
  const { lists, ready, change, load, status, done, failed, killOrLift } = useRows({
    page: 'app-mine',
    read: () =>
      Promise.all([allPages((page) => api.appList(page)), allPages((page) => api.connectorTokenList(page))]).then(([apps, tokens]) => ({ apps, tokens })),
    missed: (how, name) => t(how === 'gone' ? 'mine.gone' : 'mine.stale', { name }),
    mark: ({ apps, tokens }, agent, killed) => ({
      apps: apps.map((a) => (a.agent === agent ? { ...a, killed } : a)),
      tokens: tokens.map((k) => (k.agent === agent ? { ...k, killed } : k)),
    }),
    kill: api.agentKill,
    lift: api.agentLift,
  });
  const [revoking, setRevoking] = useState<Row | null>(null);
  const [making, setMaking] = useState(false);
  // Connector tokens' New connector token (an admin's page) opens this page's dialog.
  useAsked('token', () => setMaking(true));
  useEffect(() => {
    const timer = window.setInterval(() => {
      if (document.visibilityState === 'visible') load();
    }, POLL_MS);
    return () => window.clearInterval(timer);
  }, []);

  /** Kill, or Lift the kill when the person made it (neither when an admin did), and Revoke. */
  const actionsOf = (row: Row, killed: ConnectedApp['killed'], label: string) => (
    <RowActions
      page="app-mine"
      row={part(row.agent)}
      name={row.name}
      items={[
        ...(killed === null || killed.liftable ? [killOrLift(row.agent, row.name, killed)] : []),
        { id: 'revoke', text: t('mine.revoke'), label, row: row.id, separated: true, onSelect: () => setRevoking(row) },
      ]}
    />
  );

  /** Active, or Killed and under it when (and by whom, when an admin did): the Agents pages' pill. */
  const stateCell = (row: Row, killed: ConnectedApp['killed']) => {
    const [word, ...rest] = stateText(killed, when).split(' ');
    return (
      <span key="state" class="agents-state" data-testid={`app-mine-state-${part(row.agent)}`}>
        <StatusPill tone={killed === null ? 'success' : 'danger'}>{word}</StatusPill>
        {rest.length > 0 && <> <span class="agents-state-when">{rest.join(' ')}</span></>}
      </span>
    );
  };

  return (
    <>
      <p class="view-text">{t('mine.text')}</p>
      <p role="status" data-testid="app-mine-status" class="admin-status">
        {status}
      </p>
      <Unread read={lists} onRetry={load} />
      {ready !== null && (
        <section class="mine-section" data-testid="app-mine-apps" aria-labelledby="app-mine-apps-heading">
          <div>
            <h2 id="app-mine-apps-heading" data-testid="app-mine-apps-heading" tabIndex={-1}>
              {t('mine.apps.title')}
            </h2>
            <p class="view-text">{t('mine.apps.text')}</p>
          </div>
          {ready.apps.length === 0 ? (
            <p data-testid="app-mine-apps-empty">{t('mine.apps.empty')}</p>
          ) : (
            <Table
              id="app-mine-apps-table"
              caption={t('mine.apps.caption')}
              captionHidden
              wraps
              stacks
              columns={[t('mine.apps.name'), t('mine.apps.targets'), t('mine.apps.used'), t('mine.apps.load'), t('mine.apps.state')]}
              actions={t('mine.apps.actions')}
              rows={ready.apps.map((a) => {
                const row: Row = { kind: 'apps', id: a.id, agent: a.agent, name: a.name, etag: a.etag };
                return {
                  key: a.id,
                  // The app's name, and under it the ID it gave when it asked (the consent page's App ID).
                  header: (
                    <span class="admin-two">
                      <span data-testid={`app-mine-app-${a.id}`}>{a.name}</span>
                      <code class="agents-command admin-two-more" title={t('mine.apps.client')}>
                        {a.client_id}
                      </code>
                    </span>
                  ),
                  cells: [
                    a.targets === null ? t('mine.apps.targets.all') : a.targets.join(', '),
                    a.last_used_at === null ? t('mine.never') : timeOf(a.last_used_at),
                    <span key="load" data-testid={`app-mine-load-${part(a.agent)}`}>
                      {loadText(a.sessions, a.jobs)}
                    </span>,
                    stateCell(row, a.killed),
                  ],
                  actions: actionsOf(row, a.killed, t('mine.apps.revoke.label', { name: a.name })),
                };
              })}
            />
          )}
          {/* The one command that connects one, with this server's own address: open while there
              is no app, and folded once one is connected. */}
          <details class="providers-more" open={ready.apps.length === 0}>
            <summary data-testid="app-mine-connect-show">{t('mine.connect')}</summary>
            <div class="providers-more-fields">
              <p class="view-text">{t('mine.connect.command')}</p>
              <p class="agents-command" data-testid="app-mine-connect">
                {t('mine.connect.run', { url: `${window.location.origin}/mcp` })}
              </p>
              <p class="view-text">{t('mine.connect.next')}</p>
              <p class="view-text">{t('mine.connect.other')}</p>
            </div>
          </details>
        </section>
      )}
      {ready !== null && (
        <section class="mine-section" data-testid="app-mine-tokens" aria-labelledby="app-mine-tokens-heading">
          <div class="ds-page-header">
            <div class="ds-page-header-words">
              <h2 id="app-mine-tokens-heading" data-testid="app-mine-tokens-heading" tabIndex={-1}>
                {t('mine.tokens.title')}
              </h2>
              <p>{t('mine.tokens.text')}</p>
            </div>
            <div class="ds-page-header-action">
              <Button variant="primary" icon={plus} testId="app-mine-token-new" onClick={() => setMaking(true)}>
                {t('mine.tokens.new')}
              </Button>
            </div>
          </div>
          {ready.tokens.length === 0 ? (
            <p data-testid="app-mine-tokens-empty">{t('mine.tokens.empty')}</p>
          ) : (
            <Table
              id="app-mine-tokens-table"
              caption={t('mine.tokens.caption')}
              captionHidden
              wraps
              stacks
              columns={[t('mine.tokens.name'), t('mine.tokens.tools'), t('mine.tokens.targets'), t('mine.tokens.expires'), t('mine.apps.load'), t('mine.apps.state')]}
              actions={t('mine.apps.actions')}
              rows={ready.tokens.map((k) => {
                const row: Row = { kind: 'tokens', id: k.id, agent: k.agent, name: k.name, etag: k.etag };
                return {
                  key: k.id,
                  header: <span data-testid={`app-mine-token-${k.id}`}>{k.name}</span>,
                  cells: [
                    k.tools.join(', '),
                    k.targets.join(', '),
                    timeOf(k.expires_at),
                    <span key="load" data-testid={`app-mine-load-${part(k.agent)}`}>
                      {loadText(k.sessions, k.jobs)}
                    </span>,
                    stateCell(row, k.killed),
                  ],
                  actions: actionsOf(row, k.killed, t('mine.tokens.revoke.label', { name: k.name })),
                };
              })}
            />
          )}
        </section>
      )}
      <ConfirmDialog
        id="app-mine-revoke"
        item={revoking}
        title={(row) => t(row.kind === 'apps' ? 'mine.apps.revoke.title' : 'mine.tokens.revoke.title', { name: row.name })}
        message={(row) => t(row.kind === 'apps' ? 'mine.apps.revoke.message' : 'mine.tokens.revoke.message')}
        confirm={t('mine.revoke')}
        variant="primary"
        onCancel={() => setRevoking(null)}
        onConfirm={(row) => {
          const tag = { ifMatch: row.etag };
          return (row.kind === 'apps' ? api.appRevoke(row.id, tag) : api.connectorTokenRevoke(row.id, tag)).then(
            () => {
              setRevoking(null);
              change(({ apps, tokens }) => ({ apps: apps.filter((a) => a.id !== row.id), tokens: tokens.filter((k) => k.id !== row.id) }));
              done(t(row.kind === 'apps' ? 'mine.apps.revoked' : 'mine.tokens.revoked', { name: row.name }), `${row.kind}-heading`);
            },
            (e: unknown) => {
              setRevoking(null);
              failed(row.name, e);
            },
          );
        }}
      />
      <NewTokenDialog open={making} onClose={() => setMaking(false)} onMade={(made) => done(t('mine.made', { name: made.name }))} />
    </>
  );
}

/** New connector token: the form, then the token shown once. */
function NewTokenDialog({ open, onClose, onMade }: {
  readonly open: boolean;
  readonly onClose: () => void;
  readonly onMade: (made: ConnectorTokenCreated) => void;
}) {
  // Its tools and targets are names with spaces between them.
  const form = useForm('app-mine-new', { name: '', tools: '', targets: '', ttl: '3600' }, open, true);
  // The first page of the person's targets.
  const [targets, setTargets] = useState<TargetList | null>(null);
  // A name left in Targets' field, not added: Make refuses it there rather than go without it.
  const [targetsTyped, setTargetsTyped] = useState('');
  const [made, setMade] = useState<ConnectorTokenCreated | null>(null);

  // Each opening has the person's targets as they are now; closing forgets the token.
  useLayoutEffect(() => {
    setMade(null);
    setTargets(null);
    if (!open) return;
    api.targetList({}).then(setTargets, () => {
      form.fail([null, t('mine.new.targets-failed')]);
      setTargets({ items: [], next_cursor: null });
    });
  }, [open]);

  const { name, ttl } = form.values;
  const draft = { name, tools: namesOf(form.values.tools), targets: namesOf(form.values.targets), ttl };
  const create = () => {
    if (!form.check({ ...draftErrors(draft), ...(targetsTyped === '' ? {} : { targets: t('picker.unadded', { typed: targetsTyped }) }) })) return;
    form.setBusy(true);
    api.connectorTokenCreate({ name, tools: toolsOf(draft.tools), targets: draft.targets, ttl_s: Number(ttl) }).then((answer) => {
      form.setBusy(false);
      setMade(answer);
      onMade(answer);
    }, form.refused);
  };

  return (
    <FormDialog
      form={form}
      buttons={made === null ? form.id : 'app-mine-made'}
      open={open}
      title={t(made === null ? 'mine.new.title' : 'mine.made.title')}
      onClose={onClose}
      onSubmit={create}
      submit={t('mine.new.create')}
      send="create"
      done={t('mine.made.done')}
      made={
        made && (
          <>
            <p>{t('mine.made.text', { url: `${window.location.origin}/mcp` })}</p>
            <Once id="app-mine-made-token" label={t('mine.made.token')} value={made.token} />
          </>
        )
      }
    >
      {form.field('name', t('mine.new.name'), { description: t('mine.new.name.help'), required: true, first: true })}
      <CheckboxGroup
        id="app-mine-new-tools"
        choiceTestId="app-mine-new-tool"
        legend={t('mine.new.tools')}
        description={t('mine.new.tools.help')}
        choices={TOOLS.map((tool) => ({ value: tool, label: tool }))}
        values={draft.tools}
        onChange={(tools) => form.set({ tools: tools.join(' ') })}
        error={form.at('tools')}
      />
      {targets === null ? (
        <Loading />
      ) : targets.items.length === 0 ? (
        <>
          <p data-testid="app-mine-new-no-targets">{t('mine.new.targets.none')}</p>
          {/* Make the token says why it makes none (it did nothing without a word). */}
          {form.at('targets') !== undefined && (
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
          onChange={(chosen) => form.set({ targets: chosen.join(' ') })}
          onTyped={setTargetsTyped}
          error={form.at('targets')}
        />
      )}
      {form.select('ttl', t('mine.new.ttl'), TTLS.map(([value, key]) => ({ value, label: t(key) })))}
    </FormDialog>
  );
}

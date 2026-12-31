// LLM providers (Agents in the app): the providers an admin set up so that Salsa starts agents itself
// (`admin_provider_list`), each with its model, base URL, roles, a run's token budget and whether its
// key is set; Set up a provider (a dialog: its name, model, base URL, roles, budget and key,
// `admin_provider_put` with `If-None-Match: *`); Change (the same dialog, by the tag the list read:
// an empty key keeps the key, but a new base URL needs it again, which the dialog says before it
// sends); Remove (a dialog, Cancel focused: `admin_provider_delete`). The key is a password field:
// it is sent, and never read back. A new provider needs only it: its name, model and base URL start
// as its API's, and its roles as the admin's own. Once set up or changed, and from its row's menu
// (Test), the provider is asked for a short answer (`admin_provider_test`), and a line says whether
// it came, or why not. The dialog's fields are a form: Enter in one saves, as its
// button does. Set up a provider is the page header's, which asks this
// view for the dialog. The table wraps what was typed, so that a row's buttons are on the page at a
// laptop's width; a provider with no role says "No one yet" in a pill under Who can use it, and a
// line under the table says what to do (but not in `--dev`, whose one user may use every provider:
// "You (dev mode)"); its key's state is a pill. A row's Change is its button, and its menu has
// Change, Test and Remove, as Connections' rows have Duplicate and their menu; where the table is narrow
// (a tablet's width), the button goes (`ds-table-spare`), and the menu is the row's. Under the
// table, Speech to text (speech.tsx): the provider that transcribes what people say aloud.

import type { AdminProvider } from '@salsa/api';
import { useContext, useEffect, useLayoutEffect, useState } from 'preact/hooks';

import { useAsked } from '../admin/ask.ts';
import { FormDialog, useForm } from '../admin/form.tsx';
import { rolesOf } from '../agents.ts';
import { api, isCode, notFound } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { ConfirmDialog } from '../ds/dialog.tsx';
import { EmptyState } from '../ds/empty-state.tsx';
import { bot, plus } from '../ds/icons.ts';
import { StatusPill } from '../ds/pill.tsx';
import { Table } from '../ds/table.tsx';
import { t } from '../messages/index.ts';
import { href } from '../routes.ts';
import { Unread } from '../views/states.tsx';
import { User } from '../views/user.ts';
import { AgentsNav } from './nav.tsx';
import { RowActions, part, timeOf, useRows } from './parts.tsx';
import { SpeechSetting } from './speech.tsx';

type Kind = AdminProvider['settings']['kind'];

/** Each kind's own API, and the name and model a new provider of it starts with: the first is a new
 *  provider's. A change of kind moves the three to the new kind's while they are still the old
 *  kind's. */
const KINDS: readonly { readonly kind: Kind; readonly name: string; readonly url: string; readonly model: string }[] = [
  { kind: 'anthropic', name: 'claude', url: 'https://api.anthropic.com', model: 'claude-opus-5-5' },
  { kind: 'openai', name: 'openai', url: 'https://api.openai.com/v1', model: 'gpt-6.2-sol' },
  { kind: 'gemini', name: 'gemini', url: 'https://generativelanguage.googleapis.com', model: 'gemini-3.8-flash' },
];
const kindLabel = (kind: Kind) => t(`providers.kind.${kind}`);
const NAME = /^[a-z0-9][a-z0-9-]{0,62}$/;
/** The longest model's name kept on one line: `claude-opus-5-5`, `gpt-6.2-sol`, `gemini-3.8-flash`
 *  and their kind. */
const WHOLE_MODEL = 24;

/** The provider whose Change the next visit opens: What it needs sends an admin to it. */
let changing: string | null = null;
export const changeNext = (name: string) => {
  changing = name;
};

export function ProvidersView() {
  const { lists, ready, change, load, status, done, failed } = useRows({
    page: 'app-providers',
    read: () => api.adminProviderList().then((list) => ({ providers: list.items })),
    missed: (how, name) => t(how === 'gone' ? 'providers.gone' : 'providers.stale', { name }),
  });
  // `--dev`'s one user, who may use every provider: a provider's roles limit no one there.
  const { user } = useContext(User);
  const dev = user.state === 'ready' && user.me.kind === 'dev';
  // The last test: its provider, and what came of it (null while it is asked).
  const [tested, setTested] = useState<{ readonly name: string; readonly said: { readonly ok: boolean; readonly message: string } | null } | null>(null);
  // The provider this visit added: once it answers, a line leads back to giving an agent a task.
  const [added, setAdded] = useState<string | null>(null);
  const [removing, setRemoving] = useState<AdminProvider | null>(null);
  // The dialog: a new provider (null), or one to change.
  const [editing, setEditing] = useState<{ readonly provider: AdminProvider | null } | null>(null);
  // The page header's Set up a provider.
  useAsked('provider', () => setEditing({ provider: null }));
  useEffect(() => {
    if (ready === null || changing === null) return;
    const provider = ready.providers.find((p) => p.name === changing);
    changing = null;
    if (provider !== undefined) setEditing({ provider });
  }, [ready !== null]);

  const test = (name: string) => {
    const asked = { name, said: null };
    setTested(asked);
    api.adminProviderTest(name).then(
      (said) => setTested((now) => (now === asked ? { name, said } : now)),
      (e: unknown) => {
        setTested((now) => (now === asked ? null : now));
        failed(name, e);
      },
    );
  };

  return (
    <>
      <AgentsNav current="providers" />
      <div class="agents-buttons">
        <p role="status" data-testid="app-providers-status" class="admin-status">
          {status}
        </p>
        <p role="status" data-testid="app-providers-tested" class={tested?.said?.ok === false ? 'state-error' : 'admin-status'}>
          {tested !== null && (tested.said === null ? t('providers.testing', { name: tested.name }) : tested.said.ok ? t('providers.answers', { name: tested.name }) : tested.said.message)}
        </p>
        {added !== null && tested?.name === added && tested.said?.ok === true && (
          <p data-testid="app-providers-next">
            <a href={href({ view: 'home', q: '' })} data-testid="app-providers-next-task">
              {t('providers.next.task')}
            </a>
          </p>
        )}
      </div>
      <Unread read={lists} onRetry={load} />
      {ready?.providers.length === 0 && (
        <EmptyState
          icon={bot}
          text={t('providers.empty')}
          hint={t('providers.empty.hint')}
          testId="app-providers-empty"
          action={
            <Button icon={plus} testId="app-providers-empty-add" onClick={() => setEditing({ provider: null })}>
              {t('providers.add')}
            </Button>
          }
        />
      )}
      {ready !== null && ready.providers.length > 0 && (
        <Table
          id="app-providers-table"
          wraps
          caption={t('providers.caption')}
          captionHidden
          columns={[t('providers.name'), t('providers.model'), t('providers.base-url'), t('providers.who'), t('providers.budget'), t('providers.key')]}
          actions={t('providers.actions')}
          rows={ready.providers.map((p) => ({
            key: p.name,
            header: <span data-testid={`app-providers-name-${part(p.name)}`}>{p.name}</span>,
            cells: [
              // The model, and under it the API it is on. A model's name of a word's length is whole
              // (a table short of room would break it at its hyphens); a longer one breaks as Table's do.
              <span key="model" class="agents-state">
                <code class={p.settings.model.length <= WHOLE_MODEL ? 'agents-whole' : undefined} data-testid={`app-providers-model-${part(p.name)}`}>
                  {p.settings.model}
                </code>
                <span class="agents-state-when" data-testid={`app-providers-kind-${part(p.name)}`}>
                  {kindLabel(p.settings.kind)}
                </span>
              </span>,
              <code key="url" data-testid={`app-providers-url-${part(p.name)}`}>
                {p.settings.base_url}
              </code>,
              // Who can use it: the people of its roles. With no role, no one, which its pill says (and
              // the line under the table); but `--dev`'s one user may use every provider, roles or none.
              p.settings.roles.length === 0 && !dev ? (
                <StatusPill key="roles" tone="warning" testId={`app-providers-roles-${part(p.name)}`}>
                  {t('providers.roles.none')}
                </StatusPill>
              ) : (
                <span key="roles" data-testid={`app-providers-roles-${part(p.name)}`}>
                  {p.settings.roles.length === 0 ? t('providers.roles.dev') : p.settings.roles.join(', ')}
                </span>
              ),
              // At least 1,000: never one.
              t('providers.budget.tokens', { tokens: p.settings.run_tokens.toLocaleString('en') }),
              // Its key's state as a pill, and when it was set beside it.
              <span key="key" class="agents-state" data-testid={`app-providers-key-${part(p.name)}`}>
                {p.key.set && p.key.updated_at !== null ? (
                  <>
                    <StatusPill tone="success">{t('providers.key.set')}</StatusPill>{' '}
                    <span class="agents-state-when">{timeOf(p.key.updated_at)}</span>
                  </>
                ) : (
                  <StatusPill tone="danger">{t('providers.key.none')}</StatusPill>
                )}
              </span>,
            ],
            actions: (
              <RowActions
                page="app-providers"
                row={part(p.name)}
                name={p.name}
                items={[
                  { id: 'change', text: t('providers.change'), label: t('providers.change.label', { name: p.name }), onSelect: () => setEditing({ provider: p }) },
                  { id: 'test', text: t('providers.test'), onSelect: () => test(p.name) },
                  { id: 'remove', text: t('providers.remove'), separated: true, onSelect: () => setRemoving(p) },
                ]}
              />
            ),
          }))}
        />
      )}
      {!dev && ready?.providers.some((p) => p.settings.roles.length === 0) === true && (
        <p class="view-text" data-testid="app-providers-roles-hint">
          {t('providers.roles.hint')}
        </p>
      )}
      {ready !== null && ready.providers.length > 0 && <SpeechSetting providers={ready.providers} />}
      <ConfirmDialog
        id="app-providers-remove"
        item={removing}
        title={(p) => t('providers.remove.title', { name: p.name })}
        message={() => t('providers.remove.message')}
        confirm={t('providers.remove')}
        onCancel={() => setRemoving(null)}
        onConfirm={(p) =>
          api.adminProviderDelete(p.name, { ifMatch: p.etag }).then(
            () => {
              setRemoving(null);
              change(({ providers }) => ({ providers: providers.filter((x) => x.name !== p.name) }));
              setTested(null);
              done(t('providers.removed', { name: p.name }), 'add');
            },
            (e: unknown) => {
              setRemoving(null);
              failed(p.name, e);
            },
          )
        }
      />
      <EditDialog
        editing={editing}
        onClose={() => setEditing(null)}
        onSaved={(p, created) => {
          setEditing(null);
          setAdded((was) => (created || was === p.name ? p.name : null));
          test(p.name);
          done(t(created ? 'providers.added' : 'providers.changed', { name: p.name }), 'change', part(p.name));
        }}
        onFailed={(name, e) => {
          setEditing(null);
          failed(name, e);
        }}
      />
    </>
  );
}

/** A PEM certificate's first line: what CA certificates hold at least once. */
const PEM = /-----BEGIN CERTIFICATE-----/;
/** The most bytes of CA certificates the server takes (`providers::MAX_CA`). */
const MAX_CA = 65_536;
/** The most bytes of a model's name (`providers::MAX_MODEL`). */
const MAX_MODEL = 128;

/** More options' fields: what a new provider starts with as its API's, and what few change. */
const FOLDED = ['name', 'model', 'url', 'roles', 'budget', 'ca'] as const;

/** Add a provider, its key's field focused, or change one, its model's. A new provider shows its
 *  API and key; a change, its model too. The rest is under More options, which opens by itself
 *  when one of its fields is refused. */
function EditDialog({ editing, onClose, onSaved, onFailed }: {
  readonly editing: { readonly provider: AdminProvider | null } | null;
  readonly onClose: () => void;
  readonly onSaved: (p: AdminProvider, created: boolean) => void;
  readonly onFailed: (name: string, e: unknown) => void;
}) {
  const current = editing?.provider ?? null;
  const now = current?.settings;
  const { user } = useContext(User);
  const mine = user.state === 'ready' ? user.me.roles.join(' ') : '';
  const start = KINDS[0]!;
  const form = useForm(
    'app-providers-edit',
    {
      kind: now?.kind ?? start.kind,
      key: '',
      name: current?.name ?? start.name,
      model: now?.model ?? start.model,
      url: now?.base_url ?? start.url,
      roles: now?.roles.join(' ') ?? mine,
      budget: String(now?.run_tokens ?? 2_000_000),
      ca: now?.ca_certificates ?? '',
    },
    editing,
    true,
  );
  const { values } = form;
  // More options: closed as a new provider's dialog opens and open as a change's does, and opened
  // whenever one of its fields is refused.
  const [more, setMore] = useState(false);
  useLayoutEffect(() => setMore(current !== null), [editing]);
  useLayoutEffect(() => {
    if (FOLDED.some((name) => (current === null || name !== 'model') && form.at(name) !== undefined)) setMore(true);
  }, [form.seq]);
  const open = more;

  const changeKind = (kind: string) => {
    const was = KINDS.find((k) => k.kind === values.kind);
    const next = KINDS.find((k) => k.kind === kind);
    if (was === undefined || next === undefined) return;
    const moved = (name: 'name' | 'model' | 'url') => (values[name].trim() === was[name] ? next[name] : values[name]);
    form.set({ kind, name: moved('name'), model: moved('model'), url: moved('url') });
  };

  const save = () => {
    const { key } = values;
    const found: Parameters<typeof form.check>[0] = {};
    const name = values.name.trim();
    const model = values.model.trim();
    const url = values.url.trim();
    if (current === null && !NAME.test(name)) found.name = t('providers.new.name-invalid');
    if (model === '') found.model = t('providers.new.required');
    // As the server's `check_model`: at most 128 bytes, no spaces or control characters.
    else if (new TextEncoder().encode(model).length > MAX_MODEL || /[\s\p{Cc}]/u.test(model)) found.model = t('providers.new.model-invalid');
    if (url === '') found.url = t('providers.new.required');
    const tokens = Number(values.budget);
    if (!Number.isInteger(tokens) || tokens < 1000) found.budget = t('providers.new.budget-invalid');
    // PEM blocks: the server checks what is in them.
    const pem = values.ca.trim() === '' ? '' : values.ca;
    if (pem !== '' && !PEM.test(pem)) found.ca = t('providers.new.ca-invalid');
    else if (new TextEncoder().encode(pem).length > MAX_CA) found.ca = t('providers.new.ca-large');
    if (current === null && key === '') found.key = t('providers.new.key-required');
    // A kept key is never sent to a new address, or through a new trust: the server refuses it too.
    else if (now !== undefined && key === '' && (url !== now.base_url || pem !== now.ca_certificates)) found.key = t('providers.change.key-required');
    if (!form.check(found)) return;
    form.setBusy(true);
    const body = {
      kind: values.kind as Kind,
      model,
      base_url: url,
      roles: rolesOf(values.roles),
      run_tokens: tokens,
      ca_certificates: pem,
      ...(key === '' ? {} : { key }),
    };
    const target = current?.name ?? name;
    api.adminProviderPut(target, body, current === null ? { ifNoneMatch: '*' } : { ifMatch: current.etag }).then(
      (p) => onSaved(p, current === null),
      (e: unknown) => {
        if (current === null && isCode(e, 412)) form.fail(['name', t('providers.new.exists', { name: target })]);
        else if (current !== null && (isCode(e, 412) || notFound(e))) onFailed(target, e);
        else
          form.refused(e, (error) => {
            if (error.in === 'path') return ['name', t('providers.new.name-invalid')];
            // A change with no key is refused for one reason: its base URL or CA certificates are
            // new to the server.
            if (error.name === '/key' && current !== null && key === '') return ['key', t('providers.change.key-required')];
            return ({ '/base_url': 'url', '/run_tokens': 'budget', '/ca_certificates': 'ca' } as const)[error.name];
          });
      },
    );
  };

  return (
    <FormDialog
      form={form}
      buttons="app-providers"
      open={editing !== null}
      title={current === null ? t('providers.new.title') : t('providers.change.title', { name: current.name })}
      message={current === null ? <p>{t('providers.new.text')}</p> : undefined}
      onClose={onClose}
      onSubmit={save}
      submit={current === null ? t('providers.new.create') : t('providers.change.save')}
      send="save"
    >
      {form.select('kind', t('providers.kind'), KINDS.map((k) => ({ value: k.kind, label: kindLabel(k.kind) })), {
        description: current === null && !open ? t('providers.new.kind.model', { model: values.model }) : t('providers.new.kind.help'),
        onChange: changeKind,
      })}
      {form.field('key', t('providers.key'), {
        description: current === null ? t('providers.new.key.help') : t('providers.change.key.help'),
        type: 'password',
        required: current === null,
        first: current === null,
      })}
      {current !== null && form.field('model', t('providers.model'), { description: t('providers.new.model.help'), required: true, first: true })}
      <details class="providers-more" data-testid="app-providers-edit-more" open={open} onToggle={(e) => setMore((e.currentTarget as HTMLDetailsElement).open)}>
        <summary data-testid="app-providers-edit-more-summary">{t('providers.new.more')}</summary>
        <div class="ds-form">
          {current === null && form.field('name', t('providers.name'), { description: t('providers.new.name.help'), required: true })}
          {current === null && form.field('model', t('providers.model'), { description: t('providers.new.model.help'), required: true })}
          {form.field('url', t('providers.base-url'), { description: t('providers.new.url.help'), required: true })}
          {form.field('roles', t('providers.roles'), { description: t('providers.new.roles.help') })}
          {form.field('budget', t('providers.budget'), { description: t('providers.new.budget.help'), type: 'number', required: true })}
          {form.field('ca', t('providers.ca'), { description: t('providers.new.ca.help'), rows: 4 })}
        </div>
      </details>
    </FormDialog>
  );
}

// LLM providers (Agents in the app): the providers an admin set up so that Salsa starts agents itself
// (`admin_provider_list`), each with its model, base URL, roles, a run's token budget and whether its
// key is set; Set up a provider (a dialog: its name, model, base URL, roles, budget and key,
// `admin_provider_put` with `If-None-Match: *`); Change (the same dialog, by the tag the list read:
// an empty key keeps the key, but a new base URL needs it again, which the dialog says before it
// sends); Remove (a dialog, Cancel focused: `admin_provider_delete`). The key is a password field:
// it is sent, and never read back. The dialog's fields are a form: Enter in one saves, as its
// button does. Set up a provider is the page header's, which asks this
// view for the dialog. The table wraps what was typed, so that a row's buttons are on the page at a
// laptop's width; a provider with no role says "None yet" in a pill, and a line under the table
// says what to do; its key's state is a pill. A row's Change is its button, and its menu has
// Change and Remove, as Connections' rows have Duplicate and their menu; where the table is narrow
// (a tablet's width), the button goes (`ds-table-spare`), and the menu is the row's. Under the
// table, Speech to text (speech.tsx): the provider that transcribes what people say aloud.

import type { AdminProvider } from '@salsa/api';
import { useContext, useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks';

import { useAsked } from '../admin/ask.ts';
import { useRead } from '../admin/pages.ts';
import { api, fieldErrors, isCode, messageOf, notFound, signedOut } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { ConfirmDialog, Dialog } from '../ds/dialog.tsx';
import { EmptyState } from '../ds/empty-state.tsx';
import { Field, TextArea } from '../ds/field.tsx';
import { bot, plus } from '../ds/icons.ts';
import { StatusPill } from '../ds/pill.tsx';
import { Select } from '../ds/select.tsx';
import { Table } from '../ds/table.tsx';
import { t } from '../messages/index.ts';
import { ErrorState, Loading } from '../views/states.tsx';
import { User } from '../views/user.ts';
import { part } from './clients.tsx';
import { AgentsNav } from './nav.tsx';
import { RowMenu, focusShown, timeOf } from './parts.tsx';
import { SpeechSetting } from './speech.tsx';

type Kind = AdminProvider['settings']['kind'];

/** Each kind's own API and the model a new provider of it starts with: the first is a new
 *  provider's. A change of kind moves the model and the base URL to the new kind's while they are
 *  still the old kind's. */
const KINDS: readonly { readonly kind: Kind; readonly url: string; readonly model: string }[] = [
  { kind: 'anthropic', url: 'https://api.anthropic.com', model: 'claude-opus-5-5' },
  { kind: 'openai', url: 'https://api.openai.com/v1', model: 'gpt-6.2-sol' },
  { kind: 'gemini', url: 'https://generativelanguage.googleapis.com', model: 'gemini-3.8-flash' },
];
const kindLabel = (kind: Kind) => t(`providers.kind.${kind}`);
const NAME = /^[a-z0-9][a-z0-9-]{0,62}$/;
/** The longest model's name kept on one line: `claude-opus-5-5`, `gpt-6.2-sol`, `gemini-3.8-flash`
 *  and their kind. */
const WHOLE_MODEL = 24;

/** Roles typed with spaces or commas between them, once each. */
export function rolesOf(text: string): string[] {
  return [...new Set(text.split(/[\s,]+/).filter((r) => r !== ''))];
}

export function ProvidersView() {
  const { signedOut: onSignedOut } = useContext(User);
  const [lists, setLists, load] = useRead(() => api.adminProviderList().then((list) => ({ providers: list.items })));
  const [status, setStatus] = useState('');
  const [removing, setRemoving] = useState<AdminProvider | null>(null);
  // The dialog: a new provider (null), or one to change.
  const [editing, setEditing] = useState<{ readonly provider: AdminProvider | null } | null>(null);
  const [focusNext, setFocusNext] = useState<string | null>(null);
  // The page header's Set up a provider.
  useAsked('provider', () => setEditing({ provider: null }));
  useEffect(load, []);

  useLayoutEffect(() => {
    // A row's Change goes where the table is narrow (its menu has it): there its menu takes the focus.
    if (focusNext !== null && focusShown(focusNext, focusNext.replace('app-providers-change-', 'app-providers-actions-'))) setFocusNext(null);
  }, [focusNext, lists]);

  const failed = (name: string, e: unknown) => {
    if (signedOut(e)) onSignedOut();
    else if (notFound(e)) setStatus(t('providers.gone', { name }));
    else if (isCode(e, 412)) setStatus(t('providers.stale', { name }));
    else setStatus(messageOf(e));
    load();
  };

  const ready = lists.state === 'ready' ? lists : null;
  return (
    <>
      <AgentsNav current="providers" />
      <p role="status" data-testid="app-providers-status" class="admin-status">
        {status}
      </p>
      {lists.state === 'loading' && <Loading />}
      {lists.state === 'error' && <ErrorState message={lists.message} onRetry={load} />}
      {ready !== null && ready.providers.length === 0 && (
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
          columns={[t('providers.name'), t('providers.model'), t('providers.base-url'), t('providers.roles'), t('providers.budget'), t('providers.key')]}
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
              // No role: no one may use it, which its pill says (and the line under the table).
              p.settings.roles.length === 0 ? (
                <StatusPill key="roles" tone="warning" testId={`app-providers-roles-${part(p.name)}`}>
                  {t('providers.roles.none')}
                </StatusPill>
              ) : (
                <span key="roles" data-testid={`app-providers-roles-${part(p.name)}`}>
                  {p.settings.roles.join(', ')}
                </span>
              ),
              t('providers.budget.tokens', { count: p.settings.run_tokens }),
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
              <>
                <span class="ds-table-spare ds-table-group">
                  <Button variant="quiet" size="small" testId={`app-providers-change-${part(p.name)}`} label={t('providers.change.label', { name: p.name })} onClick={() => setEditing({ provider: p })}>
                    {t('providers.change')}
                  </Button>
                </span>
                <RowMenu
                  id={`app-providers-actions-${part(p.name)}`}
                  name={p.name}
                  items={[
                    { id: 'change', text: t('providers.change'), testId: `app-providers-menu-change-${part(p.name)}`, onSelect: () => setEditing({ provider: p }) },
                    { id: 'remove', text: t('providers.remove'), testId: `app-providers-remove-${part(p.name)}`, separated: true, onSelect: () => setRemoving(p) },
                  ]}
                />
              </>
            ),
          }))}
        />
      )}
      {ready?.providers.some((p) => p.settings.roles.length === 0) === true && (
        <p class="view-text" data-testid="app-providers-roles-hint">
          {t('providers.roles.hint')}
        </p>
      )}
      {ready !== null && <SpeechSetting providers={ready.providers} />}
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
              setLists((shown) => (shown.state !== 'ready' ? shown : { ...shown, providers: shown.providers.filter((x) => x.name !== p.name) }));
              setStatus(t('providers.removed', { name: p.name }));
              setFocusNext('app-providers-add');
              load();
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
          setStatus(t(created ? 'providers.added' : 'providers.changed', { name: p.name }));
          setFocusNext(`app-providers-change-${part(p.name)}`);
          load();
        }}
        onFailed={(name, e) => {
          setEditing(null);
          failed(name, e);
        }}
        onSignedOut={onSignedOut}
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

/** Each field's error, and `form`: a refusal of none of them, said under the fields. */
type Errors = Partial<Record<'name' | 'model' | 'url' | 'roles' | 'budget' | 'ca' | 'key' | 'form', string>>;

/** Set up a provider, or change one: the first field has the focus. */
function EditDialog({ editing, onClose, onSaved, onFailed, onSignedOut }: {
  readonly editing: { readonly provider: AdminProvider | null } | null;
  readonly onClose: () => void;
  readonly onSaved: (p: AdminProvider, created: boolean) => void;
  readonly onFailed: (name: string, e: unknown) => void;
  readonly onSignedOut: () => void;
}) {
  const first = useRef<HTMLInputElement>(null);
  const current = editing?.provider ?? null;
  const [name, setName] = useState('');
  const [kind, setKind] = useState<Kind>('anthropic');
  const [model, setModel] = useState('');
  const [url, setUrl] = useState('');
  const [roles, setRoles] = useState('');
  const [budget, setBudget] = useState('');
  const [ca, setCa] = useState('');
  const [key, setKey] = useState('');
  const [errors, setErrors] = useState<Errors>({});
  const [busy, setBusy] = useState(false);
  useLayoutEffect(() => {
    setName(current?.name ?? '');
    setKind(current?.settings.kind ?? KINDS[0]!.kind);
    setModel(current?.settings.model ?? KINDS[0]!.model);
    setUrl(current?.settings.base_url ?? KINDS[0]!.url);
    setRoles(current?.settings.roles.join(' ') ?? '');
    setBudget(String(current?.settings.run_tokens ?? 2_000_000));
    setCa(current?.settings.ca_certificates ?? '');
    setKey('');
    setErrors({});
    setBusy(false);
  }, [editing]);

  const changeKind = (next: string) => {
    const was = KINDS.find((k) => k.kind === kind);
    const now = KINDS.find((k) => k.kind === next);
    if (now === undefined) return;
    setKind(now.kind);
    if (was === undefined) return;
    if (model.trim() === was.model) setModel(now.model);
    if (url.trim() === was.url) setUrl(now.url);
  };

  const save = () => {
    const found: Errors = {};
    const named = name.trim();
    if (current === null && !NAME.test(named)) found.name = t('providers.new.name-invalid');
    if (model.trim() === '') found.model = t('providers.new.required');
    // As the server's `check_model`: at most 128 bytes, no spaces or control characters.
    else if (new TextEncoder().encode(model.trim()).length > MAX_MODEL || /[\s\p{Cc}]/u.test(model.trim())) {
      found.model = t('providers.new.model-invalid');
    }
    if (url.trim() === '') found.url = t('providers.new.required');
    const tokens = Number(budget);
    if (!Number.isInteger(tokens) || tokens < 1000) found.budget = t('providers.new.budget-invalid');
    // PEM blocks: the server checks what is in them.
    const pem = ca.trim() === '' ? '' : ca;
    if (pem !== '' && !PEM.test(pem)) found.ca = t('providers.new.ca-invalid');
    else if (new TextEncoder().encode(pem).length > MAX_CA) found.ca = t('providers.new.ca-large');
    if (current === null && key === '') found.key = t('providers.new.key-required');
    // A kept key is never sent to a new address, or through a new trust: the server refuses it too.
    else if (current !== null && key === '' && (url.trim() !== current.settings.base_url || pem !== current.settings.ca_certificates)) {
      found.key = t('providers.change.key-required');
    }
    setErrors(found);
    if (Object.keys(found).length > 0) return;
    setBusy(true);
    const body = {
      kind,
      model: model.trim(),
      base_url: url.trim(),
      roles: rolesOf(roles),
      run_tokens: tokens,
      ca_certificates: pem,
      ...(key === '' ? {} : { key }),
    };
    const target = current?.name ?? named;
    api.adminProviderPut(target, body, current === null ? { ifNoneMatch: '*' } : { ifMatch: current.etag }).then(
      (p) => onSaved(p, current === null),
      (e: unknown) => {
        setBusy(false);
        if (signedOut(e)) {
          onSignedOut();
          return;
        }
        if (current === null && isCode(e, 412)) {
          setErrors({ name: t('providers.new.exists', { name: target }) });
          return;
        }
        if (current !== null && (isCode(e, 412) || notFound(e))) {
          onFailed(target, e);
          return;
        }
        const at: Errors = {};
        for (const f of fieldErrors(e)) {
          if (f.name === 'name') at.name ??= t('providers.new.name-invalid');
          else if (f.name === '/model') at.model ??= f.detail;
          else if (f.name === '/base_url') at.url ??= f.detail;
          else if (f.name.startsWith('/roles')) at.roles ??= f.detail;
          else if (f.name === '/run_tokens') at.budget ??= f.detail;
          else if (f.name === '/ca_certificates') at.ca ??= f.detail;
          // A change with no key is refused for one reason: its base URL or CA certificates are
          // new to the server.
          else if (f.name === '/key') at.key ??= current !== null && key === '' ? t('providers.change.key-required') : f.detail;
          // A refusal of no field (a body over the server's most): said under the fields.
          else at.form ??= f.detail;
        }
        setErrors(Object.keys(at).length > 0 ? at : { form: messageOf(e) });
      },
    );
  };

  return (
    <Dialog
      id="app-providers-edit-dialog"
      open={editing !== null}
      title={current === null ? t('providers.new.title') : t('providers.change.title', { name: current.name })}
      message={<p>{t('providers.new.text')}</p>}
      onClose={onClose}
      initialFocus={first}
      buttons={
        <>
          <Button variant="primary" type="submit" form="app-providers-edit-form" busy={busy} testId="app-providers-save">
            {current === null ? t('providers.new.create') : t('providers.change.save')}
          </Button>
          <Button busy={busy} testId="app-providers-cancel" onClick={onClose}>
            {t('providers.cancel')}
          </Button>
        </>
      }
    >
      <form
        id="app-providers-edit-form"
        noValidate
        onSubmit={(e) => {
          e.preventDefault();
          if (!busy) save();
        }}
      >
        {current === null && (
          <Field
            id="app-providers-edit-name"
            label={t('providers.name')}
            description={t('providers.new.name.help')}
            value={name}
            onInput={setName}
            inputRef={first}
            error={errors.name}
            errorAlert
            required
          />
        )}
        <Select
          id="app-providers-edit-kind"
          label={t('providers.kind')}
          description={t('providers.new.kind.help')}
          value={kind}
          choices={KINDS.map((k) => ({ value: k.kind, label: kindLabel(k.kind) }))}
          onChange={changeKind}
        />
        <Field
          id="app-providers-edit-model"
          label={t('providers.model')}
          description={t('providers.new.model.help')}
          value={model}
          onInput={setModel}
          {...(current === null ? {} : { inputRef: first })}
          error={errors.model}
          errorAlert
          required
        />
        <Field
          id="app-providers-edit-url"
          label={t('providers.base-url')}
          description={t('providers.new.url.help')}
          value={url}
          onInput={setUrl}
          error={errors.url}
          errorAlert
          required
        />
        <Field
          id="app-providers-edit-roles"
          label={t('providers.roles')}
          description={t('providers.new.roles.help')}
          value={roles}
          onInput={setRoles}
          error={errors.roles}
          errorAlert
        />
        <Field
          id="app-providers-edit-budget"
          label={t('providers.budget')}
          description={t('providers.new.budget.help')}
          type="number"
          value={budget}
          onInput={setBudget}
          error={errors.budget}
          errorAlert
          required
        />
        <TextArea
          id="app-providers-edit-ca"
          label={t('providers.ca')}
          description={t('providers.new.ca.help')}
          value={ca}
          onInput={setCa}
          rows={4}
          error={errors.ca}
          errorAlert
        />
        <Field
          id="app-providers-edit-key"
          label={t('providers.key')}
          description={current === null ? t('providers.new.key.help') : t('providers.change.key.help')}
          type="password"
          value={key}
          onInput={setKey}
          error={errors.key}
          errorAlert
          required={current === null}
        />
        {errors.form !== undefined && (
          <p role="alert" data-testid="app-providers-edit-error" class="state-error">
            {errors.form}
          </p>
        )}
      </form>
    </Dialog>
  );
}

// The editor: a new target, a copy of one (`?from=`), or one target's
// settings, in the form schema-form.tsx builds from TargetSettingsSchema.
//
// - Saving sends admin_target_put with `If-None-Match: *` (new) or `If-Match` with the tag it
//   loaded (edit), then goes to the list with its status line.
// - 400: each field error at its field (fieldFor) and in the summary; 412 `exists`: at the name;
//   412 `stale`: an alert with Reload, which loads the current settings and drops the edits; the
//   focus then goes to the name's field, the form's first, or to the heading if the target is gone,
//   or to Retry if the load failed (views/focus-reloaded.ts).
// - On edit, the name is read-only. A config target's form is a disabled fieldset, with a note
//   and no Save or Delete.
// - A secret reference has the vault's names bound to the target as suggestions, New secret,
//   Replace value (for a listed secret), and a note when the secret named isn't bound to the
//   target or doesn't exist.
// - The form is in three sections: what it reaches (the kind, the
//   address, and how its host is trusted), how Salsa signs in, and its policy (what a session may
//   do, and the roles that may open it). A member the schema gains goes in the last.
// - A secret under 8 bytes is taken only for a stored vnc or rdp target (a Mac account's password
//   may be short). When the form is one that isn't stored as one yet, the secret dialog saves the
//   form first (targetFirst), then the secret; a new target then opens as saved, naming the secret
//   the dialog saved.
// - Its folder is a field of its own after the settings' (not a member of
//   TargetSettings, nor of its tag): Save checks its path, saves the settings, then puts the target
//   in the folder when it changed (admin_target_group_set, which makes the folder). A copy starts
//   in its original's folder.
// - A stored desktop target's page lists its field templates after the form, with Remove
//   (templates.tsx).
// - A stored target's Rename, beside Delete, asks its new name in a dialog; renamed,
//   its page opens by the new name with the status line. A client target's has none: its computer's
//   client knows it by its name.

import { type AdminTarget, type Secret, TargetSettingsSchema, type TargetSettings } from '@salsa/api';
import { useContext, useEffect, useState } from 'preact/hooks';

import { allPages, api, fieldErrors, isCode, messageOf, notFound, signedOut } from '../api.ts';
import { pathOf as folderPath, pathProblem } from '../folders.ts';
import { Button } from '../ds/button.tsx';
import { Field, TextArea } from '../ds/field.tsx';
import { Form, type FormError } from '../ds/form.tsx';
import { t } from '../messages/index.ts';
import { go } from '../navigate.ts';
import { href } from '../routes.ts';
import { useFocusReloaded } from '../views/focus-reloaded.ts';
import { ErrorState, Loading } from '../views/states.tsx';
import { User } from '../views/user.ts';
import { ClientEnrol } from './client-enrol.tsx';
import { consoleFields, setFlash, takeFlash } from './common.ts';
import { HostFetch } from './host-fetch.tsx';
import { SshHostSetup } from './ssh-host-setup.tsx';
import { TargetTest } from './target-test.tsx';
import { FieldTemplates } from './templates.tsx';
import { ClientLeaveDialog, DeleteDialog, type DeleteResult, RenameDialog, type RenameResult, SecretDialog, type SecretRequest, type TargetFirst, isDesktop } from './dialogs.tsx';
import { type Json, type Values, build, fieldFor, fieldId, fields, fromDocument, idPath, initial, pathOf, toDocument } from './schema-form.ts';
import { type FormSection, SchemaForm, type SecretFieldProps, label } from './schema-form.tsx';

const tree = build(TargetSettingsSchema as unknown as Record<string, unknown>);
/** A new target's values: each field's default. */
const DEFAULTS = initial(tree);
const NAME = '/name';
const KIND = '/kind';
const USER = '/user';
/** The pins "Fetch from the host" fills: an ssh target's host key's, an rdp
 * target's certificate's. */
const SSH_PIN = '/host_trust/sha256';
const RDP_PIN = '/cert_sha256';
/** The folder's field's id. */
const GROUP = 'app-admin-group';

/** The form's sections, by the settings' members (of every kind). */
function sections(): readonly FormSection[] {
  return [
    {
      id: 'app-admin-section-reach',
      title: t('admin.section.reach'),
      text: t('admin.section.reach.text'),
      members: ['name', 'kind', 'address', 'host_trust', 'cert_sha256', 'cert_ca', 'session_hosts'],
    },
    {
      id: 'app-admin-section-sign-in',
      title: t('admin.section.sign-in'),
      text: t('admin.section.sign-in.text'),
      members: ['user', 'password_ref', 'login', 'sudo_path'],
    },
    {
      id: 'app-admin-section-policy',
      title: t('admin.section.policy'),
      text: t('admin.section.policy.text'),
      members: ['clipboard', 'audio', 'osc52', 'osc8_schemes', 'files', 'max_sessions', 'roles', 'tags'],
    },
  ];
}

/** What Test connection says a certificate is checked by (`TargetTest`'s `hostTrust`): an ssh
 * target's `host_trust` type, `ca` for a vnc target whose CA checks its VNC server's certificate. */
function hostTrustOf(settings: TargetSettings): string | null {
  if (settings.kind === 'ssh') return settings.host_trust.type;
  return settings.kind === 'vnc' && settings.cert_ca !== null ? 'ca' : null;
}

export type EditorMode = { readonly kind: 'new'; readonly from: string | null } | { readonly kind: 'edit'; readonly name: string };

type Loaded =
  | { readonly state: 'loading' }
  | { readonly state: 'error'; readonly message: string }
  | { readonly state: 'not-found'; readonly name: string }
  | { readonly state: 'ready'; readonly target: AdminTarget | null };

interface Errors {
  readonly list: readonly FormError[];
  readonly at: ReadonlyMap<string, string>;
  readonly seq: number;
}

export function Editor({ mode }: { readonly mode: EditorMode }) {
  const { signedOut: onSignedOut } = useContext(User);
  const [loaded, setLoaded] = useState<Loaded>({ state: 'loading' });
  const [values, setValues] = useState<Values>(() => initial(tree));
  const [errors, setErrors] = useState<Errors>({ list: [], at: new Map(), seq: 0 });
  const [busy, setBusy] = useState(false);
  const [stale, setStale] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const [renaming, setRenaming] = useState(false);
  // Asking before a save that takes a client target from its client.
  const [leaving, setLeaving] = useState(false);
  const [secrets, setSecrets] = useState<readonly Secret[] | null>(null);
  const [secretRequest, setSecretRequest] = useState<SecretRequest | null>(null);
  const [savedSecret, setSavedSecret] = useState<string | null>(null);
  // A new target saved by the secret dialog, before its short secret: edited from then on.
  const [savedFirst, setSavedFirst] = useState(false);
  // What a save left: a target the secret dialog saved first, before its secret.
  const [status, setStatus] = useState(takeFlash);
  // The folder's path as typed, and what is wrong with it.
  const [group, setGroup] = useState('');
  const [groupError, setGroupError] = useState<string | undefined>(undefined);

  const editing = mode.kind === 'edit' || savedFirst;
  const source = mode.kind === 'edit' ? mode.name : mode.from;
  const target = loaded.state === 'ready' ? loaded.target : null;
  const readOnlyTarget = target?.source === 'config' && editing;

  const failed = (e: unknown) => {
    if (signedOut(e)) onSignedOut();
    else if (notFound(e) && source !== null) setLoaded({ state: 'not-found', name: source });
    else setLoaded({ state: 'error', message: messageOf(e) });
  };

  const load = () => {
    setStale(false);
    setErrors((old) => ({ list: [], at: new Map(), seq: old.seq }));
    setGroupError(undefined);
    if (source === null) {
      setValues(initial(tree));
      setGroup('');
      setLoaded({ state: 'ready', target: null });
      return;
    }
    setLoaded({ state: 'loading' });
    api.adminTargetGet(source).then((answer) => {
      const shown = fromDocument(tree, answer.settings as unknown as Json);
      setGroup(answer.group ?? '');
      // A copy starts with no name.
      setValues(editing ? shown : { ...shown, [NAME]: '' });
      setLoaded({ state: 'ready', target: answer });
    }, failed);
  };
  useEffect(load, []);

  const loadSecrets = () => {
    allPages((cursor) => api.adminSecretList(cursor === undefined ? { limit: 200 } : { limit: 200, cursor })).then(setSecrets, (e: unknown) => {
      if (signedOut(e)) onSignedOut();
      // Without the list, a secret field has no suggestions and no note; it still works.
      else setSecrets(null);
    });
  };
  useEffect(loadSecrets, []);

  const fail = (list: FormError[], at: Map<string, string>) => setErrors((old) => ({ list, at, seq: old.seq + 1 }));
  /** One error, at the name's field. */
  const failName = (detail: string) =>
    fail([{ field: fieldId(NAME), text: t('admin.form.error', { label: label('name'), detail }) }], new Map([[NAME, detail]]));

  /**
   * Saves `vals` as the target: its AdminTarget, or the reasons it wasn't saved, which are also
   * shown at the form's fields (or as the stale alert).
   */
  const put = (vals: Values): Promise<{ readonly saved: AdminTarget } | { readonly refused: readonly string[] }> => {
    const name = vals[NAME] ?? '';
    if (name === '') {
      // The path needs a name: the server can't be asked without one.
      failName(t('admin.name-required'));
      return Promise.resolve({ refused: [t('admin.form.error', { label: label('name'), detail: t('admin.name-required') })] });
    }
    setBusy(true);
    const document = toDocument(tree, { ...vals, ...consoleFields(vals, DEFAULTS) }) as unknown as TargetSettings;
    const headers = editing && target !== null ? { ifMatch: target.etag } : { ifNoneMatch: '*' as const };
    return api.adminTargetPut(name, document, headers).then(
      (saved) => {
        setBusy(false);
        return { saved };
      },
      (e: unknown) => {
        setBusy(false);
        if (signedOut(e)) {
          onSignedOut();
          return { refused: [] };
        }
        if (isCode(e, 412, 'exists')) {
          failName(t('admin.exists', { name }));
          return { refused: [t('admin.form.error', { label: label('name'), detail: t('admin.exists', { name }) })] };
        }
        if (isCode(e, 412)) {
          setErrors((old) => ({ list: [], at: new Map(), seq: old.seq }));
          setStale(true);
          return { refused: [t('admin.stale')] };
        }
        const shown = new Set(fields(tree, vals).map((f) => f.pointer));
        const at = new Map<string, string>();
        const list: FormError[] = [];
        for (const error of fieldErrors(e)) {
          const pointer = error.in === 'path' && error.name === 'name' ? NAME : error.in === 'body' ? fieldFor(tree, error.name) : null;
          const field = pointer !== null && shown.has(pointer) ? pointer : null;
          if (field === null) {
            list.push({ field: null, text: error.detail });
            continue;
          }
          if (!at.has(field)) at.set(field, error.detail);
          list.push({ field: fieldId(field), text: t('admin.form.error', { label: label(pathOf(field)), detail: error.detail }) });
        }
        if (list.length === 0) list.push({ field: null, text: messageOf(e) });
        fail(list, at);
        return { refused: list.map((l) => l.text) };
      },
    );
  };

  /** The folder typed, as it is sent ('' for none), or null when it is no folder's path: then said
   * at its field. */
  const checkedGroup = (): string | null => {
    const problem = group.trim() === '' ? null : pathProblem(group);
    setGroupError(problem === null ? undefined : t(problem));
    if (problem === null) return folderPath(group);
    const detail = t(problem);
    fail([{ field: GROUP, text: t('admin.form.error', { label: t('admin.group'), detail }) }], new Map());
    return null;
  };

  const write = () => {
    setLeaving(false);
    const wanted = checkedGroup();
    if (wanted === null) return;
    void put(values).then((answer) => {
      if (!('saved' in answer)) return;
      if (wanted === (answer.saved.group ?? '')) {
        finish(answer.saved);
        return;
      }
      // Its folder changed: the settings are saved; then the folder.
      const name = answer.saved.settings.name;
      setBusy(true);
      api.adminTargetGroupSet(name, { group: wanted === '' ? null : wanted }).then(finish, (e: unknown) => {
        setBusy(false);
        if (signedOut(e)) {
          onSignedOut();
          return;
        }
        // The target is saved, in its old folder: it shows as saved, saying why.
        const text = t('admin.saved.group-failed', { name, error: fieldErrors(e)[0]?.detail ?? messageOf(e) });
        if (mode.kind === 'edit') {
          setStatus(text);
          load();
          return;
        }
        setFlash(text);
        go(href({ view: 'admin-target', name }), { replace: true });
      });
    });
  };

  /** After a save: to the list, with its status line (a new client target opens as saved). */
  const finish = (saved: AdminTarget) => {
    setBusy(false);
    // A new client target opens as saved, where its computer is enrolled.
    if (!editing && saved.client !== null) {
      setFlash(t('admin.saved.client', { name: saved.settings.name }));
      go(href({ view: 'admin-target', name: saved.settings.name }), { replace: true });
      return;
    }
    setFlash(t('admin.saved', { name: saved.settings.name }));
    go(href({ view: 'admin-targets', q: '' }));
  };

  // A stored client target saved with an address (another Connect over, or another kind) is no
  // longer its client's: its open sessions end and its client stops, so Save asks first.
  const storedClient = editing && target !== null && target.client !== null && !readOnlyTarget;
  const leavesClient = storedClient && !(values[KIND] === 'vnc' && values['/address/type'] === 'client');
  const save = () => {
    if (!leavesClient || target === null) {
      write();
      return;
    }
    if (target.client?.hostname != null) {
      setLeaving(true);
      return;
    }
    // The page saw no computer enrolled, but one may have enrolled since with a code made
    // elsewhere (the CLI, another tab, another admin): the enrolment isn't in the etag, so the
    // put would be taken and stop it unasked. Read it again first.
    setBusy(true);
    api.adminTargetGet(target.settings.name).then(
      (answer) => {
        setBusy(false);
        const client = answer.client;
        if (client?.hostname == null) {
          // Still none: there is no client to stop, and the panel says what saving does.
          write();
          return;
        }
        setLoaded((old) => (old.state === 'ready' && old.target !== null ? { state: 'ready', target: { ...old.target, client } } : old));
        setLeaving(true);
      },
      (e: unknown) => {
        setBusy(false);
        if (signedOut(e)) onSignedOut();
        // Deleted or changed meanwhile: the put's etag refuses it, and says so.
        else write();
      },
    );
  };

  const deleted = (name: string, result: DeleteResult) => {
    setDeleting(false);
    if (result === 'stale') {
      setStale(true);
      return;
    }
    setFlash(t(result === 'deleted' ? 'admin.deleted' : 'admin.delete.gone', { name }));
    go(href({ view: 'admin-targets', q: '' }));
  };

  const renamed = (name: string, result: RenameResult) => {
    setRenaming(false);
    if (result.kind === 'gone') {
      setFlash(t('admin.delete.gone', { name }));
      go(href({ view: 'admin-targets', q: '' }));
      return;
    }
    const to = result.target.settings.name;
    setFlash(t('admin.renamed', { from: name, to }));
    go(href({ view: 'admin-target', name: to }), { replace: true });
  };

  const formName = values[NAME] ?? '';
  // A short secret needs its target stored as a vnc or rdp target: the dialog saves the form's
  // first when the form is one that isn't stored as one yet.
  const targetFirst: TargetFirst | null =
    isDesktop(values[KIND]) && !readOnlyTarget
      ? {
          stored: editing && target !== null && isDesktop(target.settings.kind),
          save: (pointer, secret) => {
            const next = { ...values, [pointer]: secret };
            setValues(next);
            return put(next).then((answer) => {
              if (!('saved' in answer)) return answer.refused;
              setLoaded({ state: 'ready', target: answer.saved });
              setSavedFirst(true);
              return null;
            });
          },
          exists: (secret) => (secrets ?? []).some((s) => s.name === secret),
        }
      : null;
  /** After the dialog, a target it saved first says so: a new one opens as saved, and an edited
   * one stays, with the status line. */
  const announceFirst = (text: string) => {
    if (mode.kind === 'new') {
      setFlash(text);
      go(href({ view: 'admin-target', name: formName }), { replace: true });
      return;
    }
    setStatus(text);
    setSavedFirst(false);
  };
  const openSecret = (request: SecretRequest) => {
    setSavedSecret(null);
    setSecretRequest(request);
  };
  /** A secret reference's field: called by SchemaForm, not a component of its own. */
  const secretField = (props: SecretFieldProps) => {
        const path = idPath(props.pointer);
        const listId = `${props.id}-list`;
        const bound = (secrets ?? []).filter((s) => formName !== '' && s.targets.includes(formName));
        const named = (secrets ?? []).find((s) => s.name === props.value);
        const note =
          secrets === null || props.value === ''
            ? ''
            : named === undefined
              ? t('admin.secret.missing', { name: props.value })
              : formName !== '' && !named.targets.includes(formName)
                ? t('admin.secret.unbound', { name: props.value })
                : '';
        return (
          <div class="admin-secret">
            <Field
              id={props.id}
              label={props.label}
              value={props.value}
              onInput={props.onInput}
              description={props.description}
              error={props.error}
              required={props.required}
              disabled={props.disabled}
              list={listId}
            />
            <datalist id={listId}>
              {bound.map((s) => (
                <option key={s.name} value={s.name} />
              ))}
            </datalist>
            {!props.disabled && (
              <div class="admin-secret-buttons">
                <Button
                  testId={`admin-secret-new-${path}`}
                  label={t('admin.secret.new.label', { field: props.label })}
                  onClick={() => openSecret({ kind: 'new', pointer: props.pointer, target: formName })}
                >
                  {t('admin.secret.new')}
                </Button>
                {named !== undefined && (
                  <Button
                    testId={`admin-secret-replace-${path}`}
                    label={t('admin.secret.replace.label', { field: props.label })}
                    onClick={() => openSecret({ kind: 'replace', pointer: props.pointer, target: formName, secret: named })}
                  >
                    {t('admin.secret.replace')}
                  </Button>
                )}
              </div>
            )}
            <p role="status" class="admin-secret-note" data-testid={`admin-secret-note-${path}`}>
              {note}
            </p>
          </div>
        );
  };

  /** After a pin's field, its Fetch, for a target reached at a host and port; after an ssh
   * target's user, how its host's sshd takes Salsa's certificates; after the roles, its folder,
   * whose roles may open it too. */
  const fetchAfter = (pointer: string) => {
    // A host's sshd signs it in, but through a Salsa client or to a Proxmox
    // console's terminal (no host trust), which have no sshd.
    if (pointer === USER) {
      const sshd = values[KIND] === 'ssh' && values['/address/type'] !== 'client' && values['/host_trust/type'] !== 'none';
      return sshd ? <SshHostSetup name={formName} user={values[USER] ?? ''} /> : null;
    }
    if (pointer === '/roles') {
      return (
        // Two lines that wrap, not an <input>: a path may be 511 characters with no space.
        // Enter saves, as in the form's other fields; a path has no line break.
        <TextArea
          id={GROUP}
          label={t('admin.group')}
          description={t('admin.group.text')}
          rows={2}
          value={group}
          onInput={(text) => {
            setGroup(text.replace(/[\r\n]/g, ''));
            setGroupError(undefined);
          }}
          onKeyDown={(e) => {
            if (e.key !== 'Enter' || e.isComposing) return;
            e.preventDefault();
            (e.currentTarget as HTMLTextAreaElement).form?.requestSubmit();
          }}
          error={groupError}
        />
      );
    }
    // An rdp target's address has no type: it is always a host and a port. An ssh target through
    // a Salsa client has neither: its pin is read on the computer.
    if (readOnlyTarget || values['/address/type'] === 'websocket' || values['/address/type'] === 'client') return null;
    const kind = pointer === SSH_PIN && values[KIND] === 'ssh' ? 'ssh' : pointer === RDP_PIN && values[KIND] === 'rdp' ? 'rdp' : null;
    if (kind === null) return null;
    return (
      <HostFetch
        kind={kind}
        host={values['/address/host'] ?? ''}
        port={values['/address/port'] ?? ''}
        pinned={values[pointer] ?? ''}
        onPin={(pin) => setValues((old) => ({ ...old, [pointer]: pin }))}
      />
    );
  };

  const reloading = useFocusReloaded(loaded, loaded.state, () => document.getElementById(fieldId(NAME)));

  if (loaded.state === 'loading') return <Loading />;
  if (loaded.state === 'error') return <ErrorState message={loaded.message} onRetry={load} />;
  if (loaded.state === 'not-found') {
    return (
      <div data-testid="app-not-found" class="view">
        <p>{t('admin.not-found', { name: loaded.name })}</p>
        <p>
          <a href={href({ view: 'admin-targets', q: '' })} data-testid="app-not-found-home">
            {t('admin.title')}
          </a>
        </p>
      </div>
    );
  }

  return (
    <>
      {mode.kind === 'new' && mode.from !== null && (
        <p class="view-text" data-testid="app-admin-copy-of">
          {t('admin.copy-of', { name: mode.from })}
        </p>
      )}
      <p role="status" data-testid="app-admin-status" class="admin-status">
        {status}
      </p>
      {readOnlyTarget && (
        <p class="admin-note" data-testid="app-admin-read-only">
          {t('admin.read-only', { name: target?.settings.name ?? '' })}
        </p>
      )}
      {storedClient && target.client !== null && (
        <ClientEnrol
          name={target.settings.name}
          client={target.client}
          leaving={leavesClient}
          onClient={(client) => setLoaded((old) => (old.state === 'ready' && old.target !== null ? { state: 'ready', target: { ...old.target, client } } : old))}
        />
      )}
      {editing && target !== null && (
        <TargetTest name={target.settings.name} hostTrust={hostTrustOf(target.settings)} />
      )}
      {stale && (
        <div role="alert" class="state-error" data-testid="app-admin-stale">
          <p>{t('admin.stale')}</p>
          <Button
            testId="app-admin-reload"
            onClick={() => {
              reloading();
              load();
            }}
          >
            {t('admin.reload')}
          </Button>
        </div>
      )}
      <Form
        id="app-admin-form"
        testId="app-admin-form"
        errors={errors.list}
        errorsSeq={errors.seq}
        onSubmit={save}
        submit={t('admin.save')}
        busy={busy}
        noSubmit={readOnlyTarget}
        submitTestId="app-admin-save"
        summaryTestId="app-admin-errors"
        actions={
          <>
            <a href={href({ view: 'admin-targets', q: '' })} class="ds-button secondary" data-testid="app-admin-cancel">
              {t('admin.cancel')}
            </a>
            {editing && !readOnlyTarget && target !== null && target.client === null && (
              <Button testId="app-admin-rename" label={t('admin.rename.label', { name: target.settings.name })} onClick={() => setRenaming(true)}>
                {t('admin.rename')}
              </Button>
            )}
            {editing && !readOnlyTarget && (
              <Button variant="danger" testId="app-admin-delete" label={t('admin.delete.label', { name: target?.settings.name ?? formName })} onClick={() => setDeleting(true)}>
                {t('admin.delete')}
              </Button>
            )}
          </>
        }
      >
        <fieldset class="ds-plain" disabled={readOnlyTarget}>
          <SchemaForm
            tree={tree}
            values={values}
            onChange={setValues}
            errors={errors.at}
            readOnly={editing ? new Set([NAME]) : new Set()}
            disabled={readOnlyTarget}
            secretField={secretField}
            after={fetchAfter}
            sections={sections()}
            hidden={new Set(Object.keys(consoleFields(values, DEFAULTS) ?? {}))}
          />
        </fieldset>
      </Form>
      {editing && target !== null && isDesktop(target.settings.kind) && <FieldTemplates target={target.settings.name} />}
      <ClientLeaveDialog name={target?.settings.name ?? formName} open={leaving} onConfirm={write} onCancel={() => setLeaving(false)} />
      <RenameDialog
        target={
          renaming && target !== null
            ? { name: target.settings.name, ...(target.settings.kind === 'ssh' && target.settings.user != null ? { sshUser: target.settings.user } : {}) }
            : null
        }
        onDone={renamed}
        onCancel={() => setRenaming(false)}
      />
      <DeleteDialog
        target={deleting && target !== null ? { name: target.settings.name, etag: target.etag, client: target.client !== null } : null}
        onDone={deleted}
        onCancel={() => setDeleting(false)}
      />
      <SecretDialog
        request={secretRequest}
        returnFocus={() => (savedSecret === null ? null : document.getElementById(fieldId(savedSecret)))}
        targetFirst={targetFirst}
        onCancel={() => {
          setSavedSecret(null);
          setSecretRequest(null);
          if (savedFirst) announceFirst(t('admin.saved', { name: formName }));
        }}
        onSaved={(pointer, name, savedTargetFirst) => {
          setValues((old) => ({ ...old, [pointer]: name }));
          setSavedSecret(pointer);
          setSecretRequest(null);
          loadSecrets();
          // This closure may predate the target's save: the dialog says whether it saved it.
          if (savedTargetFirst || savedFirst) announceFirst(t('admin.saved.with-secret', { name: formName, secret: name }));
        }}
      />
    </>
  );
}

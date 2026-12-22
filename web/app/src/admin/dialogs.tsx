// The admin's dialogs: deleting a target, renaming one, and a secret's new
// value.

import type { AdminTarget, Secret } from '@salsa/api';
import { useContext, useLayoutEffect, useRef, useState } from 'preact/hooks';

import { allPages, api, fieldErrors, isCode, messageOf, notFound, signedOut } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { ConfirmDialog, Dialog, useShown } from '../ds/dialog.tsx';
import { Field } from '../ds/field.tsx';
import { Form, type FormError } from '../ds/form.tsx';
import { t } from '../messages/index.ts';
import { User } from '../views/user.ts';
import { splitList } from './schema-form.ts';

/** How a delete ended: done, refused as stale (the target changed), or the target was gone. */
export type DeleteResult = 'deleted' | 'stale' | 'gone';

/** The secrets bound to the target a dialog deletes, as listed when it opened: `null` while they
 * load, or the error's words. */
type BoundSecrets = { readonly name: string; readonly list: readonly Secret[] | null; readonly error: string | null };

/** "Delete NAME?", with the tag the caller read: Cancel has the focus. A client target's
 * sessions end with it, and its computer's client stops: the text says so.
 * Its vault secrets are unbound with it, so that a new
 * target of its name gets none: the dialog lists them as it opens, each removed (bound to it
 * alone) or kept for its other targets. */
export function DeleteDialog({ target, onDone, onCancel }: {
  readonly target: { readonly name: string; readonly etag: string; readonly client?: boolean } | null;
  readonly onDone: (name: string, result: DeleteResult) => void;
  readonly onCancel: () => void;
}) {
  const { signedOut: onSignedOut } = useContext(User);
  const name = useShown(target)?.name ?? '';
  const [bound, setBound] = useState<BoundSecrets | null>(null);
  // Listed as the dialog opens, before anyone presses a button: a plain effect may wait for a frame.
  useLayoutEffect(() => {
    if (target === null) return;
    const listed = target.name;
    let current = true;
    setBound({ name: listed, list: null, error: null });
    allPages((cursor) => api.adminSecretList(cursor === undefined ? { target: listed, limit: 200 } : { target: listed, limit: 200, cursor })).then(
      (list) => {
        if (current) setBound({ name: listed, list, error: null });
      },
      (e: unknown) => {
        if (!current) return;
        if (signedOut(e)) onSignedOut();
        else setBound({ name: listed, list: null, error: messageOf(e) });
      },
    );
    return () => {
      current = false;
    };
  }, [target?.name, target?.etag]);

  return (
    <ConfirmDialog
      id="app-admin-delete"
      item={target}
      title={(target) => t('admin.delete.title', { name: target.name })}
      message={(target) => t(target.client === true ? 'admin.delete.message.client' : 'admin.delete.message')}
      confirm={t('admin.delete.confirm')}
      onCancel={onCancel}
      onConfirm={(target, fail) =>
        api.adminTargetDelete(target.name, { ifMatch: target.etag }).then(
          () => onDone(target.name, 'deleted'),
          (e: unknown) => {
            if (signedOut(e)) onSignedOut();
            else if (isCode(e, 412)) onDone(target.name, 'stale');
            else if (notFound(e)) onDone(target.name, 'gone');
            else fail(messageOf(e));
          },
        )
      }
    >
      {bound !== null && bound.name === name && <BoundSecretsText name={name} bound={bound} />}
    </ConfirmDialog>
  );
}

/** How a rename ended: done (the target by its new name), or the target was gone. */
export type RenameResult = { readonly kind: 'renamed'; readonly target: AdminTarget } | { readonly kind: 'gone' };

/** A target's name's rule, as the API checks it: what is wrong with `name`, or null. */
function nameProblem(name: string): string | null {
  if (name === '') return t('admin.name-required');
  if (!/^[a-z0-9][a-z0-9-]{0,62}$/.test(name)) return t('admin.rename.rule');
  if (name.startsWith('sbx-')) return t('admin.rename.sandbox');
  return null;
}

/** "Rename NAME": its new name, checked as it is sent; the server's refusals (a
 * name in use, its rule) at the field. What goes with it and that its open sessions end are said
 * before Rename is pressed; for an ssh target, that its host must accept the new name's
 * certificate principal, `NEW/USER`, which Salsa's certificates carry. */
export function RenameDialog({ target, onDone, onCancel }: {
  /** `sshUser`: an ssh target's user, whose principal is `NAME/USER`. */
  readonly target: { readonly name: string; readonly sshUser?: string } | null;
  readonly onDone: (name: string, result: RenameResult) => void;
  readonly onCancel: () => void;
}) {
  const { signedOut: onSignedOut } = useContext(User);
  const field = useRef<HTMLInputElement>(null);
  const [value, setValue] = useState('');
  const [busy, setBusy] = useState(false);
  const [errors, setErrors] = useState<{ readonly list: readonly FormError[]; readonly at: string | undefined; readonly seq: number }>({ list: [], at: undefined, seq: 0 });
  const shown = useShown(target);
  const name = shown?.name ?? '';
  const id = 'app-admin-rename-field';
  const label = t('admin.rename.field');

  useLayoutEffect(() => {
    setBusy(false);
    setErrors((old) => ({ list: [], at: undefined, seq: old.seq }));
    if (target !== null) setValue(target.name);
  }, [target?.name]);

  const fail = (detail: string) => setErrors((old) => ({ list: [{ field: id, text: t('admin.form.error', { label, detail }) }], at: detail, seq: old.seq + 1 }));

  const save = () => {
    if (target === null) return;
    const to = value.trim();
    const problem = to === target.name ? t('admin.rename.same', { name: to }) : nameProblem(to);
    if (problem !== null) return fail(problem);
    setBusy(true);
    api.adminTargetRename(target.name, { name: to }).then(
      (renamed) => onDone(target.name, { kind: 'renamed', target: renamed }),
      (e: unknown) => {
        setBusy(false);
        if (signedOut(e)) onSignedOut();
        else if (isCode(e, 412, 'exists')) fail(t('admin.exists', { name: to }));
        else if (notFound(e)) onDone(target.name, { kind: 'gone' });
        else fail(fieldErrors(e)[0]?.detail ?? messageOf(e));
      },
    );
  };

  return (
    <Dialog id="app-admin-rename-dialog" open={target !== null} title={t('admin.rename.title', { name })} onClose={onCancel} initialFocus={field}>
      <Form
        id="app-admin-rename-form"
        errors={errors.list}
        errorsSeq={errors.seq}
        onSubmit={save}
        submit={t('admin.rename.save')}
        busy={busy}
        submitTestId="app-admin-rename-save"
        summaryTestId="app-admin-rename-errors"
        actions={
          <Button testId="app-admin-rename-cancel" onClick={onCancel}>
            {t('admin.cancel')}
          </Button>
        }
      >
        <Field id={id} label={label} value={value} onInput={setValue} description={t('admin.rename.text')} error={errors.at} inputRef={field} />
        {shown?.sshUser !== undefined && (
          <p class="admin-note" data-testid="app-admin-rename-principal">
            {t('admin.rename.principal', { principal: `${value.trim() === '' ? name : value.trim()}/${shown.sshUser}` })}
          </p>
        )}
      </Form>
    </Dialog>
  );
}

/** What deleting the target `name` does to its secrets: none bound, or each one's fate. */
function BoundSecretsText({ name, bound }: { readonly name: string; readonly bound: BoundSecrets }) {
  if (bound.error !== null) {
    return <p data-testid="app-admin-delete-secrets">{t('admin.delete.secrets.failed', { error: bound.error })}</p>;
  }
  if (bound.list === null) {
    return <p data-testid="app-admin-delete-secrets">{t('admin.delete.secrets.loading')}</p>;
  }
  if (bound.list.length === 0) {
    return <p data-testid="app-admin-delete-secrets">{t('admin.delete.secrets.none')}</p>;
  }
  return (
    <div data-testid="app-admin-delete-secrets">
      <p>{t('admin.delete.secrets')}</p>
      <ul>
        {bound.list.map((secret) => {
          const others = secret.targets.filter((other) => other !== name);
          return (
            <li key={secret.name} data-testid="app-admin-delete-secret">
              {others.length === 0
                ? t('admin.delete.secret.removed', { secret: secret.name })
                : t('admin.delete.secret.kept', { secret: secret.name, targets: others.join(', ') })}
            </li>
          );
        })}
      </ul>
    </div>
  );
}

/** "Stop NAME's client?": saving a client target with an address in place of
 * its Salsa client (another Connect over, or another kind) ends its open sessions and stops its
 * computer's client, as deleting it does, so the editor asks first. Cancel has the focus. */
export function ClientLeaveDialog({ name, open, onConfirm, onCancel }: {
  readonly name: string;
  readonly open: boolean;
  readonly onConfirm: () => void;
  readonly onCancel: () => void;
}) {
  return (
    <ConfirmDialog
      id="app-admin-client-leave"
      item={open ? name : null}
      title={(name) => t('admin.client.leave.title', { name })}
      message={(name) => t('admin.client.leave.message', { name })}
      confirm={t('admin.client.leave.confirm')}
      onCancel={onCancel}
      onConfirm={onConfirm}
    />
  );
}

/** The fewest bytes of a secret that an ssh target's agent sessions can mask (the server's rule). */
const MASKED_SECRET_MIN = 8;

/** `text`'s length in UTF-8 bytes, as the server counts it. */
function utf8Length(text: string): number {
  return new TextEncoder().encode(text).length;
}

/** What the secret dialog writes: a new secret for a field, or a new value for a listed one. */
export type SecretRequest =
  | { readonly kind: 'new'; readonly pointer: string; readonly target: string }
  | { readonly kind: 'replace'; readonly pointer: string; readonly target: string; readonly secret: Secret };

/** The secret dialog's fields, by where an error is: its DOM id and its label. */
const PLACES = {
  name: { id: 'app-admin-secret-name', label: () => t('admin.secret.name') },
  value: { id: 'app-admin-secret-value', label: () => t('admin.secret.value') },
  targets: { id: 'app-admin-secret-targets', label: () => t('admin.secret.targets') },
} as const;

/**
 * The secret dialog: a name (new: `<target>-password`; replacing: the secret's, read-only), a
 * value, and the targets it may be sent to (new: the target; replacing: the secret's and the
 * target). It writes with `If-None-Match: *` (new) or the list's `If-Match` (replace), and shows
 * the server's 400s and 412s at their fields. On success the caller gets the name, and the value
 * is dropped from the page's state.
 *
 * The server takes a value under [MASKED_SECRET_MIN] bytes only when each target it is bound to is
 * a stored vnc or rdp target (a Mac account's password may be short). So when the form behind is
 * a vnc or rdp target, the caller passes `targetFirst`. When that target isn't stored as one yet
 * (new, a copy, or another kind switched), a short value bound to it saves the form's target
 * first, with the field naming this secret, then the secret. What the dialog can foresee the
 * server refusing (a name the vault has, another target that isn't a stored desktop) it doesn't
 * save the target for. Once it has saved the target, the target names the secret it saves: a
 * write refused after the target's save and then made under another name saves the target again.
 */
export interface TargetFirst {
  /** Whether the form's target is stored as a vnc or rdp target. */
  readonly stored: boolean;
  /** Saves the form's target with the field at `pointer` naming `secret`: null when it was saved,
   * or the reasons it wasn't, which the dialog lists. */
  readonly save: (pointer: string, secret: string) => Promise<readonly string[] | null>;
  /** Whether the vault has a secret of this name, as the page last listed it. */
  readonly exists: (secret: string) => boolean;
}

/** Whether `kind` is a desktop's, whose sessions mask nothing, so its secrets may be short. */
export function isDesktop(kind: string | undefined): boolean {
  return kind === 'vnc' || kind === 'rdp';
}

export function SecretDialog({ request, onSaved, onCancel, returnFocus, targetFirst = null }: {
  readonly request: SecretRequest | null;
  readonly onSaved: (pointer: string, name: string, savedTargetFirst: boolean) => void;
  readonly onCancel: () => void;
  readonly returnFocus: () => HTMLElement | null;
  readonly targetFirst?: TargetFirst | null;
}) {
  const { signedOut: onSignedOut } = useContext(User);
  const nameRef = useRef<HTMLInputElement>(null);
  const valueRef = useRef<HTMLInputElement>(null);
  const [name, setName] = useState('');
  const [value, setValue] = useState('');
  const [targets, setTargets] = useState('');
  const [busy, setBusy] = useState(false);
  // The secret's name the dialog saved the form's target with, before a write it then refused.
  const [firstAs, setFirstAs] = useState<string | null>(null);
  const [errors, setErrors] = useState<{ readonly list: readonly FormError[]; readonly seq: number; readonly at: ReadonlyMap<string, string> }>({
    list: [],
    seq: 0,
    at: new Map(),
  });
  const replacing = request?.kind === 'replace';

  // The fields as the dialog opens, before anyone types: a plain effect may wait for a frame.
  useLayoutEffect(() => {
    setValue('');
    setBusy(false);
    setFirstAs(null);
    setErrors((old) => ({ list: [], seq: old.seq, at: new Map() }));
    if (request === null) return;
    if (request.kind === 'new') {
      setName(request.target === '' ? '' : `${request.target}-password`);
      setTargets(request.target);
    } else {
      setName(request.secret.name);
      const all = request.target === '' || request.secret.targets.includes(request.target) ? request.secret.targets : [...request.secret.targets, request.target];
      setTargets(all.join(' '));
    }
  }, [request]);

  const fail = (list: FormError[], at: Map<string, string>) => setErrors((old) => ({ list, seq: old.seq + 1, at }));
  /** One error, at the name's field. */
  const failName = (detail: string) =>
    fail([{ field: PLACES.name.id, text: t('admin.form.error', { label: PLACES.name.label(), detail }) }], new Map([['name', detail]]));

  const save = () => {
    if (request === null) return;
    if (name === '') {
      // The path needs a name: the server can't be asked without one.
      failName(t('admin.name-required'));
      return;
    }
    const bound = splitList(targets);
    const first =
      firstAs === null &&
      targetFirst !== null &&
      !targetFirst.stored &&
      request.target !== '' &&
      bound.includes(request.target) &&
      utf8Length(value) < MASKED_SECRET_MIN;
    if (!first) {
      setBusy(true);
      putSecret(request, bound, firstAs);
      return;
    }
    // Refusals foreseen before the target is saved, so that a refused secret leaves nothing stored.
    if (request.kind === 'new' && targetFirst.exists(name)) {
      failName(t('admin.secret.exists', { name }));
      return;
    }
    setBusy(true);
    const others = bound.filter((other) => other !== request.target);
    void Promise.all(others.map((other) => api.adminTargetGet(other).then((answer) => isDesktop(answer.settings.kind), () => false))).then((desktops) => {
      // Another target the value can't go to: the server refuses the value, and says why.
      if (!desktops.every(Boolean)) {
        putSecret(request, bound, null);
        return;
      }
      void targetFirst.save(request.pointer, name).then((refused) => {
        if (refused === null) {
          setFirstAs(name);
          putSecret(request, bound, name);
          return;
        }
        setBusy(false);
        const list: FormError[] = [{ field: null, text: t('admin.secret.first-failed', { name: request.target }) }, ...refused.map((text) => ({ field: null, text }))];
        fail(list, new Map());
      });
    });
  };

  /** Writes the secret. `savedAs` is the secret's name the dialog saved the target with first, if
   * it did: a target saved naming another one is saved again, naming this one. */
  const putSecret = (request: SecretRequest, bound: string[], savedAs: string | null) => {
    const headers = request.kind === 'new' ? { ifNoneMatch: '*' as const } : { ifMatch: request.secret.etag };
    const done = () => {
      setBusy(false);
      setValue('');
      onSaved(request.pointer, name, savedAs !== null);
    };
    api.adminSecretPut(name, { value, targets: bound }, headers).then(
      () => {
        if (savedAs === null || savedAs === name || targetFirst === null) {
          done();
          return;
        }
        void targetFirst.save(request.pointer, name).then((refused) => {
          if (refused === null) {
            done();
            return;
          }
          setBusy(false);
          const list: FormError[] = [
            { field: null, text: t('admin.secret.renamed-failed', { name: request.target, secret: name, old: savedAs }) },
            ...refused.map((text) => ({ field: null, text })),
          ];
          fail(list, new Map());
        });
      },
      (e: unknown) => {
        setBusy(false);
        if (signedOut(e)) {
          onSignedOut();
          return;
        }
        if (isCode(e, 412, 'exists')) {
          failName(t('admin.secret.exists', { name }));
          return;
        }
        if (isCode(e, 412)) {
          fail([{ field: null, text: t('admin.secret.stale') }], new Map());
          return;
        }
        const at = new Map<string, string>();
        const list: FormError[] = [];
        for (const error of fieldErrors(e)) {
          // The body's members are /value and /targets (and their items); the path's is the name.
          const where = error.in === 'path' ? 'name' : error.name.startsWith('/value') ? 'value' : error.name.startsWith('/targets') ? 'targets' : null;
          if (where === null) {
            list.push({ field: null, text: error.detail });
            continue;
          }
          if (!at.has(where)) at.set(where, error.detail);
          list.push({ field: PLACES[where].id, text: t('admin.form.error', { label: PLACES[where].label(), detail: error.detail }) });
        }
        if (list.length === 0) list.push({ field: null, text: messageOf(e) });
        fail(list, at);
      },
    );
  };

  const close = () => {
    setValue('');
    onCancel();
  };

  return (
    <Dialog
      id="app-admin-secret-dialog"
      open={request !== null}
      title={replacing ? t('admin.secret.title.replace', { name }) : t('admin.secret.title.new')}
      message={<p>{t('admin.secret.message')}</p>}
      onClose={close}
      initialFocus={replacing ? valueRef : nameRef}
      returnFocus={returnFocus}
    >
      <Form
        id="app-admin-secret-form"
        errors={errors.list}
        errorsSeq={errors.seq}
        onSubmit={save}
        submit={t('admin.secret.save')}
        busy={busy}
        submitTestId="app-admin-secret-save"
        summaryTestId="app-admin-secret-errors"
        actions={
          <Button testId="app-admin-secret-cancel" onClick={close}>
            {t('admin.secret.cancel')}
          </Button>
        }
      >
        <Field
          id="app-admin-secret-name"
          label={t('admin.secret.name')}
          value={name}
          onInput={setName}
          readOnly={replacing}
          required
          inputRef={nameRef}
          error={errors.at.get('name')}
        />
        <Field
          id="app-admin-secret-value"
          type="password"
          label={t('admin.secret.value')}
          description={
            targetFirst !== null && !targetFirst.stored && request !== null && request.target !== ''
              ? t('admin.secret.value.help.first', { name: request.target })
              : t('admin.secret.value.help')
          }
          value={value}
          onInput={setValue}
          required
          inputRef={valueRef}
          error={errors.at.get('value')}
        />
        <Field
          id="app-admin-secret-targets"
          label={t('admin.secret.targets')}
          description={t('admin.secret.targets.help')}
          value={targets}
          onInput={setTargets}
          required
          error={errors.at.get('targets')}
        />
      </Form>
    </Dialog>
  );
}

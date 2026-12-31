// The admin's dialogs: deleting a target, renaming one, and a secret's new
// value.

import type { AdminTarget, Secret } from '@salsa/api';
import { useLayoutEffect, useState } from 'preact/hooks';

import { allPages, api, fieldErrors, isCode, messageOf, notFound } from '../api.ts';
import { ConfirmDialog, useShown } from '../ds/dialog.tsx';
import { t } from '../messages/index.ts';
import { FormDialog, useForm } from './form.tsx';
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
  const name = useShown(target)?.name ?? '';
  const [bound, setBound] = useState<BoundSecrets | null>(null);
  // Listed as the dialog opens, before anyone presses a button: a plain effect may wait for a frame.
  useLayoutEffect(() => {
    if (target === null) return;
    const listed = target.name;
    let current = true;
    setBound({ name: listed, list: null, error: null });
    allPages((page) => api.adminSecretList({ ...page, target: listed })).then(
      (list) => {
        if (current) setBound({ name: listed, list, error: null });
      },
      (e: unknown) => {
        if (!current) return;
        setBound({ name: listed, list: null, error: messageOf(e) });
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
            if (isCode(e, 412)) onDone(target.name, 'stale');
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
export function nameProblem(name: string): string | null {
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
  const shown = useShown(target);
  const name = shown?.name ?? '';
  const form = useForm('app-admin-rename', { field: name }, target?.name);
  const value = form.values.field.trim();

  const save = () => {
    if (target === null) return;
    const problem = value === target.name ? t('admin.rename.same', { name: value }) : nameProblem(value);
    if (problem !== null) return form.fail(['field', problem]);
    form.setBusy(true);
    api.adminTargetRename(target.name, { name: value }).then(
      (renamed) => onDone(target.name, { kind: 'renamed', target: renamed }),
      (e: unknown) => {
        if (isCode(e, 412, 'exists')) form.fail(['field', t('admin.exists', { name: value })]);
        else if (notFound(e)) onDone(target.name, { kind: 'gone' });
        else form.fail(['field', fieldErrors(e)[0]?.detail ?? messageOf(e)]);
      },
    );
  };

  return (
    <FormDialog form={form} open={target !== null} title={t('admin.rename.title', { name })} onClose={onCancel} onSubmit={save} submit={t('admin.rename.save')} send="save">
      {form.field('field', t('admin.rename.field'), { description: t('admin.rename.text'), first: true })}
      {shown?.sshUser !== undefined && (
        <p class="admin-note" data-testid="app-admin-rename-principal">
          {t('admin.rename.principal', { principal: `${value === '' ? name : value}/${shown.sshUser}` })}
        </p>
      )}
    </FormDialog>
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

/** The dialog's fields as it opens for `request`. */
function fieldsOf(request: SecretRequest | null) {
  if (request === null) return { name: '', value: '', targets: '' };
  const { target } = request;
  if (request.kind === 'new') return { name: target === '' ? '' : `${target}-password`, value: '', targets: target };
  const { name, targets } = request.secret;
  return { name, value: '', targets: [...targets, ...(target === '' || targets.includes(target) ? [] : [target])].join(' ') };
}

export function SecretDialog({ request, onSaved, onCancel, returnFocus, targetFirst = null }: {
  readonly request: SecretRequest | null;
  readonly onSaved: (pointer: string, name: string, savedTargetFirst: boolean) => void;
  readonly onCancel: () => void;
  readonly returnFocus: () => HTMLElement | null;
  readonly targetFirst?: TargetFirst | null;
}) {
  const replacing = request?.kind === 'replace';
  const form = useForm('app-admin-secret', fieldsOf(request), request);
  const { name, value } = form.values;
  // The secret's name the dialog saved the form's target with, before a write it then refused.
  const [firstAs, setFirstAs] = useState<string | null>(null);
  useLayoutEffect(() => setFirstAs(null), [request]);

  const save = () => {
    if (request === null) return;
    // The path needs a name: the server can't be asked without one.
    if (name === '') return form.fail(['name', t('admin.name-required')]);
    const bound = splitList(form.values.targets);
    const first =
      firstAs === null &&
      targetFirst !== null &&
      !targetFirst.stored &&
      request.target !== '' &&
      bound.includes(request.target) &&
      utf8Length(value) < MASKED_SECRET_MIN;
    if (!first) {
      form.setBusy(true);
      putSecret(request, bound, firstAs);
      return;
    }
    // Refusals foreseen before the target is saved, so that a refused secret leaves nothing stored.
    if (request.kind === 'new' && targetFirst.exists(name)) return form.fail(['name', t('admin.secret.exists', { name })]);
    form.setBusy(true);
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
        form.fail(...[t('admin.secret.first-failed', { name: request.target }), ...refused].map((text) => [null, text] as const));
      });
    });
  };

  /** Writes the secret. `savedAs` is the secret's name the dialog saved the target with first, if
   * it did: a target saved naming another one is saved again, naming this one. */
  const putSecret = (request: SecretRequest, bound: string[], savedAs: string | null) => {
    const headers = request.kind === 'new' ? { ifNoneMatch: '*' as const } : { ifMatch: request.secret.etag };
    const done = () => {
      form.setBusy(false);
      form.set({ value: '' });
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
          form.fail(...[t('admin.secret.renamed-failed', { name: request.target, secret: name, old: savedAs }), ...refused].map((text) => [null, text] as const));
        });
      },
      (e: unknown) => {
        if (isCode(e, 412, 'exists')) form.fail(['name', t('admin.secret.exists', { name })]);
        else if (isCode(e, 412)) form.fail([null, t('admin.secret.stale')]);
        else form.refused(e, (error) => (error.in === 'path' ? 'name' : undefined));
      },
    );
  };

  const close = () => {
    form.set({ value: '' });
    onCancel();
  };

  return (
    <FormDialog
      form={form}
      open={request !== null}
      title={replacing ? t('admin.secret.title.replace', { name }) : t('admin.secret.title.new')}
      message={<p>{t('admin.secret.message')}</p>}
      onClose={close}
      returnFocus={returnFocus}
      onSubmit={save}
      submit={t('admin.secret.save')}
      send="save"
    >
      {form.field('name', t('admin.secret.name'), { readOnly: replacing, required: true, first: !replacing })}
      {form.field('value', t('admin.secret.value'), {
        type: 'password',
        description:
          targetFirst !== null && !targetFirst.stored && request !== null && request.target !== ''
            ? t('admin.secret.value.help.first', { name: request.target })
            : t('admin.secret.value.help'),
        required: true,
        first: replacing,
      })}
      {form.field('targets', t('admin.secret.targets'), { description: t('admin.secret.targets.help'), required: true })}
    </FormDialog>
  );
}

// Connections' folders: the folders in the one browsed, each with its roles and
// what it holds, and its row menu of Roles, Rename, Move and Remove, each a dialog; and New folder's
// dialog, which makes one in the folder browsed (a path makes the folders between too).
//
// - A dialog's field is checked as it is sent, by the API's rule for a path (folders.ts), and the
//   server's refusals go to the field: a folder that exists, a move into itself or too deep.
// - Remove asks first. A folder that holds connections or folders, at any depth, is refused by the
//   server with what it holds: the dialog then says it, and what removing it does (its folders go,
//   its connections go to its parent), and only a second press removes it (`contents=true`).
// - After each, the status line says what was done and the lists are read again; the focus goes
//   back to the row's menu, or to the folder's new row when it is still in this folder (New
//   folder, Rename), or to the page's heading when the row went (Move, Remove), as a deleted
//   connection's does.

import type { AdminTargetGroup } from '@salsa/api';
import { useContext, useLayoutEffect, useRef, useState } from 'preact/hooks';

import { api, fieldErrors, isCode, messageOf, notFound, signedOut } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { ConfirmDialog, Dialog, useShown } from '../ds/dialog.tsx';
import { Field } from '../ds/field.tsx';
import { Form, type FormError } from '../ds/form.tsx';
import { Icon } from '../ds/icon.tsx';
import { ellipsis, folder as folderIcon } from '../ds/icons.ts';
import { Menu } from '../ds/menu.tsx';
import { Table } from '../ds/table.tsx';
import { holdsOf, joined, nameOf, parentOf, pathOf, pathProblem } from '../folders.ts';
import { t } from '../messages/index.ts';
import { toFolder } from '../views/folders.tsx';
import { User } from '../views/user.ts';
import { splitList } from './schema-form.ts';

/** What a folder's dialog does: make one in `parent`, or change `folder`. */
export type FolderAct =
  | { readonly kind: 'new'; readonly parent: string }
  | { readonly kind: 'rename' | 'move' | 'roles'; readonly folder: AdminTargetGroup };

/** A folder's path, in words: the top's for `''`. */
function where(path: string): string {
  return path === '' ? t('admin.folder.top') : path;
}

/** The folder's row's link's test id, which the focus goes back to. */
export function folderLinkId(path: string): string {
  return `app-admin-folder-${path}`;
}

/** The dialog of New folder, Rename, Move and Roles: one field. `onDone` has the status line's
 * words and the folder as it is now. */
export function FolderDialog({ act, onDone, onCancel, returnFocus }: {
  readonly act: FolderAct | null;
  readonly onDone: (text: string, folder: AdminTargetGroup) => void;
  readonly onCancel: () => void;
  /** Where the focus goes as it closes, if not back to its opener. */
  readonly returnFocus: () => HTMLElement | null;
}) {
  const { signedOut: onSignedOut } = useContext(User);
  const field = useRef<HTMLInputElement>(null);
  const [value, setValue] = useState('');
  const [busy, setBusy] = useState(false);
  const [errors, setErrors] = useState<{ readonly list: readonly FormError[]; readonly at: string | undefined; readonly seq: number }>({ list: [], at: undefined, seq: 0 });
  // The last act shown, so that the closing dialog keeps its words.
  const shown = useRef(act);
  if (act !== null) shown.current = act;
  const now = shown.current;
  const kind = now?.kind ?? 'new';
  const id = 'app-admin-folder-field';

  useLayoutEffect(() => {
    setBusy(false);
    setErrors((old) => ({ list: [], at: undefined, seq: old.seq }));
    if (act === null) return;
    setValue(act.kind === 'new' ? '' : act.kind === 'rename' ? act.folder.name : act.kind === 'move' ? (act.folder.parent ?? '') : act.folder.roles.join(' '));
  }, [act]);

  const label = t(`admin.folder.${kind}.field`);
  const fail = (detail: string) => setErrors((old) => ({ list: [{ field: id, text: t('admin.form.error', { label, detail }) }], at: detail, seq: old.seq + 1 }));

  const refused = (e: unknown, path: string) => {
    setBusy(false);
    if (signedOut(e)) onSignedOut();
    else if (isCode(e, 412, 'exists')) fail(t('admin.folder.exists', { path }));
    else if (isCode(e, 412)) fail(t('admin.folder.stale'));
    else if (notFound(e)) fail(t('admin.folder.gone', { path: now?.kind === 'new' ? path : (now?.folder.path ?? path) }));
    else fail(fieldErrors(e)[0]?.detail ?? messageOf(e));
  };

  const save = () => {
    if (act === null) return;
    if (act.kind === 'roles') {
      setBusy(true);
      const folder = act.folder;
      api.adminTargetGroupPut(folder.path, { roles: splitList(value) }, { ifMatch: folder.etag }).then(
        (saved) => onDone(t('admin.folder.roles.done', { path: saved.path, roles: saved.roles.length === 0 ? t('admin.roles.none') : saved.roles.join(', ') }), saved),
        (e: unknown) => refused(e, folder.path),
      );
      return;
    }
    // A rename is a name, in the same folder; a move is the folder it goes into ('' the top).
    const text = act.kind === 'move' ? pathOf(value) : value.trim();
    if (act.kind === 'rename' && text.includes('/')) return fail(t('admin.folder.rename.slash'));
    const problem = act.kind === 'move' && text === '' ? null : pathProblem(text);
    if (problem !== null) return fail(t(problem));
    const path = act.kind === 'new' ? joined(act.parent, pathOf(text)) : act.kind === 'rename' ? joined(parentOf(act.folder.path), text) : joined(text, act.folder.name);
    const deep = pathProblem(path);
    if (deep !== null) return fail(t(deep));
    if (act.kind !== 'new' && path === act.folder.path) return onCancel();
    setBusy(true);
    if (act.kind === 'new') {
      api.adminTargetGroupPut(path, { roles: [] }, { ifNoneMatch: '*' }).then(
        (made) => onDone(t('admin.folder.new.done', { path: made.path }), made),
        (e: unknown) => refused(e, path),
      );
      return;
    }
    const from = act.folder.path;
    api.adminTargetGroupMove(from, { to: path }).then(
      (moved) => onDone(t(act.kind === 'rename' ? 'admin.folder.rename.done' : 'admin.folder.move.done', { from, path: moved.path }), moved),
      (e: unknown) => refused(e, path),
    );
  };

  const title =
    now === null
      ? ''
      : now.kind === 'new'
        ? t('admin.folder.new.title', { where: where(now.parent) })
        : t(`admin.folder.${now.kind}.title`, { path: now.folder.path });
  return (
    <Dialog id="app-admin-folder-dialog" open={act !== null} title={title} onClose={onCancel} initialFocus={field} returnFocus={returnFocus}>
      <Form
        id="app-admin-folder-form"
        errors={errors.list}
        errorsSeq={errors.seq}
        onSubmit={save}
        submit={t(`admin.folder.${kind}.save`)}
        busy={busy}
        submitTestId="app-admin-folder-save"
        summaryTestId="app-admin-folder-errors"
        actions={
          <Button testId="app-admin-folder-cancel" onClick={onCancel}>
            {t('admin.cancel')}
          </Button>
        }
      >
        <Field
          id={id}
          label={label}
          value={value}
          onInput={setValue}
          description={t(`admin.folder.${kind}.text`, { where: where(now?.kind === 'new' ? now.parent : now?.kind === 'move' ? '' : (now?.folder.path ?? '')) })}
          error={errors.at}
          inputRef={field}
        />
      </Form>
    </Dialog>
  );
}

/** How a removal ended: done, or the folder was gone already. */
export type RemoveResult = 'removed' | 'gone';

/** "Remove folder P?", Cancel with the focus. A folder that holds something is refused by the
 * server with what it holds: the dialog says it, with what removing it does, and Remove then
 * removes it with what it holds. */
export function FolderRemoveDialog({ folder, onDone, onCancel }: {
  readonly folder: AdminTargetGroup | null;
  readonly onDone: (path: string, result: RemoveResult) => void;
  readonly onCancel: () => void;
}) {
  const { signedOut: onSignedOut } = useContext(User);
  // What the server said it holds, at any depth: the next Remove removes it all the same.
  const [holds, setHolds] = useState<{ readonly targets: number; readonly groups: number } | null>(null);
  const path = useShown(folder)?.path ?? '';
  useLayoutEffect(() => setHolds(null), [folder?.path, folder?.etag]);

  const parent = parentOf(path);
  return (
    <ConfirmDialog
      id="app-admin-folder-remove"
      item={folder}
      title={(folder) => t('admin.folder.remove.title', { path: folder.path })}
      message={() => t('admin.folder.remove.message')}
      confirm={holds === null ? t('admin.folder.remove.confirm') : t('admin.folder.remove.all')}
      onCancel={onCancel}
      onConfirm={(folder, fail) =>
        api.adminTargetGroupDelete(folder.path, holds === null ? {} : { contents: true }, { ifMatch: folder.etag }).then(
          () => onDone(folder.path, 'removed'),
          (e: unknown) => {
            if (signedOut(e)) onSignedOut();
            else if (notFound(e)) onDone(folder.path, 'gone');
            else if (isCode(e, 409, 'precondition_failed') && holdsOf(e.detail) !== null) setHolds(holdsOf(e.detail));
            else fail(isCode(e, 412) ? t('admin.folder.stale') : messageOf(e));
          },
        )
      }
    >
      {holds !== null && (
        <p role="alert" data-testid="app-admin-folder-remove-holds">
          {t('admin.folder.remove.holds', {
            path,
            targets: t('admin.folder.connections', { count: holds.targets }),
            groups: t('admin.folder.folders', { count: holds.groups }),
            parent: parent === '' ? t('admin.folder.remove.none') : parent,
          })}
        </p>
      )}
    </ConfirmDialog>
  );
}

/** The folders in `path`, a table: each a link to `link(its path)`, its roles, what it holds, and
 * its menu. */
export function FolderTable({ items, link, onAct, onRemove }: {
  readonly items: readonly AdminTargetGroup[];
  readonly link: (path: string) => string;
  readonly onAct: (act: FolderAct) => void;
  readonly onRemove: (folder: AdminTargetGroup) => void;
}) {
  return (
    <Table
      id="app-admin-folders"
      wraps
      caption={t('admin.folders.caption')}
      columns={[t('admin.table.name'), t('admin.table.roles'), t('admin.folders.holds')]}
      actions={t('admin.table.actions')}
      rows={items.map((folder) => {
        const path = folder.path;
        return {
          key: path,
          header: (
            <a href={link(path)} class="admin-folder" data-testid={folderLinkId(path)} onClick={(e) => toFolder(e, link(path))}>
              <Icon icon={folderIcon} />
              <span>{nameOf(path)}</span>
            </a>
          ),
          cells: [
            folder.roles.length === 0 ? t('admin.roles.none') : folder.roles.join(', '),
            t('admin.folders.held', { targets: t('admin.folder.connections', { count: folder.targets }), groups: t('admin.folder.folders', { count: folder.groups }) }),
          ],
          actions: (
            <Menu
              id={`app-admin-folder-actions-${path}`}
              button={
                <>
                  <Icon icon={ellipsis} />
                  <span class="visually-hidden">{t('admin.folder.actions.label', { path })}</span>
                </>
              }
              tip={t('admin.folder.actions.label', { path })}
              className="quiet small icon"
              chevron={false}
              items={[
                { id: 'roles', text: t('admin.folder.roles'), testId: `app-admin-folder-roles-${path}`, onSelect: () => onAct({ kind: 'roles', folder }) },
                { id: 'rename', text: t('admin.folder.rename'), testId: `app-admin-folder-rename-${path}`, onSelect: () => onAct({ kind: 'rename', folder }) },
                { id: 'move', text: t('admin.folder.move'), testId: `app-admin-folder-move-${path}`, onSelect: () => onAct({ kind: 'move', folder }) },
                { id: 'remove', text: t('admin.folder.remove'), testId: `app-admin-folder-remove-${path}`, separated: true, onSelect: () => onRemove(folder) },
              ]}
            />
          ),
        };
      })}
    />
  );
}

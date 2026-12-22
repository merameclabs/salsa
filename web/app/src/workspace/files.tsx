// A terminal session's file transfers (files.ts): the dialog the session
// menu's Upload a file… and Download a file… open, and the list of the tab's transfers over the
// screen's corner, each with its progress and Cancel while it waits or goes, and what came of it, with
// Dismiss, once it has ended. The dialog's fields are the target's paths; on its submit the focus
// goes back to the terminal, as it does when a row's button goes.

import type { RefObject } from 'preact';
import { useLayoutEffect, useRef, useState } from 'preact/hooks';

import { Button } from '../ds/button.tsx';
import { Dialog } from '../ds/dialog.tsx';
import { x } from '../ds/icons.ts';
import { t } from '../messages/index.ts';
import { type Transfer, percent } from './files.ts';

export type FilesAsk = 'upload' | 'download';

export function FilesDialog({ id, ask, target, folder, onFolder, onClose, onUpload, onDownload, returnFocus }: {
  readonly id: string;
  readonly ask: FilesAsk | null;
  readonly target: string;
  /** The upload's folder: the tab's, which a drop uses too. */
  readonly folder: string;
  readonly onFolder: (folder: string) => void;
  readonly onClose: () => void;
  readonly onUpload: (file: File, folder: string) => void;
  readonly onDownload: (path: string) => void;
  readonly returnFocus: () => HTMLElement | null;
}) {
  const [file, setFile] = useState<File | null>(null);
  const [path, setPath] = useState('');
  const [missing, setMissing] = useState(false);
  const first = useRef<HTMLInputElement>(null);
  // A new ask starts empty but for the folder, which the tab keeps.
  useLayoutEffect(() => {
    if (ask === null) return;
    setFile(null);
    setPath('');
    setMissing(false);
  }, [ask]);
  const upload = ask === 'upload';
  const submit = () => {
    if (upload) {
      if (file === null) {
        setMissing(true);
        first.current?.focus();
        return;
      }
      onUpload(file, folder);
    } else {
      if (path.trim() === '') {
        setMissing(true);
        first.current?.focus();
        return;
      }
      onDownload(path.trim());
    }
  };
  const error = missing ? t(upload ? 'files.file.missing' : 'files.path.missing') : null;
  return (
    <Dialog
      id={`${id}-files`}
      open={ask !== null}
      title={t(upload ? 'files.upload.title' : 'files.download.title', { target })}
      onClose={onClose}
      initialFocus={first as RefObject<HTMLElement>}
      returnFocus={returnFocus}
      testId="app-files"
      titleTestId="app-files-title"
      buttons={
        <>
          <Button variant="primary" testId="app-files-submit" onClick={submit}>
            {t(upload ? 'files.upload' : 'files.download')}
          </Button>
          <Button testId="app-files-cancel" onClick={onClose}>
            {t('files.cancel')}
          </Button>
        </>
      }
    >
      <form
        onSubmit={(e) => {
          e.preventDefault();
          submit();
        }}
      >
        {upload ? (
          <>
            <div class="ds-field">
              <label for={`${id}-files-file`}>{t('files.file')}</label>
              <input
                id={`${id}-files-file`}
                ref={first}
                type="file"
                data-testid="app-files-file"
                aria-invalid={missing ? 'true' : undefined}
                aria-describedby={missing ? `${id}-files-error` : undefined}
                onChange={(e) => {
                  setFile(e.currentTarget.files?.[0] ?? null);
                  setMissing(false);
                }}
              />
            </div>
            <div class="ds-field">
              <label for={`${id}-files-folder`}>{t('files.folder', { target })}</label>
              <input
                id={`${id}-files-folder`}
                type="text"
                autocomplete="off"
                autocapitalize="off"
                spellcheck={false}
                value={folder}
                data-testid="app-files-folder"
                aria-describedby={`${id}-files-folder-hint`}
                onInput={(e) => onFolder(e.currentTarget.value)}
              />
              <p id={`${id}-files-folder-hint`} class="ds-description">
                {t('files.folder.hint')}
              </p>
            </div>
          </>
        ) : (
          <div class="ds-field">
            <label for={`${id}-files-path`}>{t('files.path', { target })}</label>
            <input
              id={`${id}-files-path`}
              ref={first}
              type="text"
              autocomplete="off"
              autocapitalize="off"
              spellcheck={false}
              value={path}
              data-testid="app-files-path"
              aria-invalid={missing ? 'true' : undefined}
              aria-describedby={missing ? `${id}-files-path-hint ${id}-files-error` : `${id}-files-path-hint`}
              onInput={(e) => {
                setPath(e.currentTarget.value);
                setMissing(false);
              }}
            />
            <p id={`${id}-files-path-hint`} class="ds-description">
              {t('files.path.hint')}
            </p>
          </div>
        )}
        <p id={`${id}-files-error`} role="alert" class="ds-error" data-testid="app-files-error" hidden={error === null}>
          {error ?? ''}
        </p>
      </form>
    </Dialog>
  );
}

/** A row's words: what it is doing, or what came of it. */
function rowText(transfer: Transfer): string {
  const { name, state, direction } = transfer;
  switch (state.kind) {
    case 'waiting':
      return t(direction === 'upload' ? 'files.waiting.upload' : 'files.waiting.download', { name });
    case 'going':
      return t(direction === 'upload' ? 'files.going.upload' : 'files.going.download', { name });
    case 'done':
      return direction === 'upload' ? t('files.done.upload', { name, path: state.path }) : t('files.done.download', { name });
    case 'failed':
      return t(direction === 'upload' ? 'files.failed.upload' : 'files.failed.download', { name, message: state.message });
    case 'cancelled':
      return t(direction === 'upload' ? 'files.cancelled.upload' : 'files.cancelled.download', { name });
  }
}

export function Transfers({ transfers, onCancel, onDismiss }: {
  readonly transfers: readonly Transfer[];
  readonly onCancel: (id: number) => void;
  readonly onDismiss: (id: number) => void;
}) {
  if (transfers.length === 0) return null;
  return (
    <section class="session-transfers" aria-label={t('files.transfers')} data-testid="app-transfers">
      <ul aria-live="polite">
        {transfers.map((each) => {
          const going = each.state.kind === 'going' ? each.state : null;
          const running = going !== null || each.state.kind === 'waiting';
          return (
            <li key={each.id} class="session-transfer" data-testid="app-transfer" data-state={each.state.kind}>
              <span class="session-transfer-text" data-testid="app-transfer-text">
                {rowText(each)}
              </span>
              {going !== null && (
                <progress
                  class="session-transfer-progress"
                  data-testid="app-transfer-progress"
                  max={100}
                  value={percent(going.done, going.total)}
                  aria-label={t('files.progress', { name: each.name })}
                />
              )}
              {running ? (
                <Button size="small" testId="app-transfer-cancel" label={t('files.cancel.label', { name: each.name })} onClick={() => onCancel(each.id)}>
                  {t('files.cancel')}
                </Button>
              ) : (
                <Button variant="quiet" size="small" icon={x} iconOnly label={t('files.dismiss', { name: each.name })} testId="app-transfer-dismiss" onClick={() => onDismiss(each.id)} />
              )}
            </li>
          );
        })}
      </ul>
    </section>
  );
}

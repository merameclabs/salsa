// The dialog: a native <dialog> opened with showModal(), labelled by its
// heading and described by its message.
//
// - On open the focus goes to its first field, or to Cancel in a destructive dialog
//   (`initialFocus`); on close it returns to the control that had it when the dialog opened, or
//   where `returnFocus` says (a field the dialog filled), or to the view's heading when the opener
//   has gone (a deleted row's button).
// - Escape closes it, as Cancel does (`onClose`). A click outside doesn't, so a typed value isn't
//   lost.
// - The caller keeps `open`; its buttons are the caller's, busy while its action runs.
// - `ConfirmDialog` is the question before a change ("Remove NAME?"): the change's button and
//   Cancel, which has the focus, each view's with its own words.

import type { ComponentChildren, RefObject } from 'preact';
import { useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks';

import { t } from '../messages/index.ts';
import { Button, type ButtonProps } from './button.tsx';

export interface DialogProps {
  readonly id: string;
  readonly open: boolean;
  readonly title: string;
  readonly message?: ComponentChildren;
  readonly onClose: () => void;
  /** What has the focus on open; else the dialog's first focusable control. */
  readonly initialFocus?: RefObject<HTMLElement | null>;
  /** Where the focus goes on close, if not back to the opener. */
  readonly returnFocus?: (() => HTMLElement | null) | undefined;
  /** Its test id: its `id` unless named here. */
  readonly testId?: string;
  /** A class of its own, beside `ds-dialog`. */
  readonly class?: string;
  /** The heading's test id. */
  readonly titleTestId?: string;
  /** Fields, between the message and the buttons. */
  readonly children?: ComponentChildren;
  readonly buttons?: ComponentChildren;
}

export function Dialog({ id, open, title, message, onClose, initialFocus, returnFocus, testId = id, class: own, titleTestId, children, buttons }: DialogProps) {
  const dialog = useRef<HTMLDialogElement>(null);
  const opener = useRef<HTMLElement | null>(null);
  const isOpen = useRef(open);
  isOpen.current = open;
  // Whether the focus is still to go back since the last open.
  const owed = useRef(false);
  // The focus goes back at once, in the same task as the close: the close event comes a task
  // later, by when a person (or a test) may already have focused and typed into another control.
  const giveBack = () => {
    if (!owed.current) return;
    owed.current = false;
    const opened = opener.current;
    opener.current = null;
    const back = returnFocus?.() ?? (opened?.isConnected === true ? opened : document.querySelector<HTMLElement>('main h1'));
    back?.focus();
  };
  // In a layout effect, right after the render (a plain effect waits for an animation frame, which
  // a busy or hidden page may hold back), and after every render: the element follows `open`.
  useLayoutEffect(() => {
    const element = dialog.current;
    if (element === null) return;
    if (open && !element.open) {
      opener.current = document.activeElement instanceof HTMLElement ? document.activeElement : null;
      owed.current = true;
      element.showModal();
      initialFocus?.current?.focus();
    } else if (!open && element.open) {
      element.close();
      giveBack();
    }
  });
  // Closed while open (the view going away): the modal state goes with the element.
  useEffect(() => () => dialog.current?.close(), []);
  return (
    <dialog
      ref={dialog}
      id={id}
      class={own === undefined ? 'ds-dialog' : `ds-dialog ${own}`}
      aria-labelledby={`${id}-title`}
      aria-describedby={message === undefined ? undefined : `${id}-message`}
      data-testid={testId}
      onCancel={() => {
        // Escape: the caller hears of it now, in the key's own task. The close event comes a task
        // later, after the browser has already put the focus back, so a quick key could reopen
        // the dialog before it.
        if (isOpen.current) {
          isOpen.current = false;
          onClose();
        }
      }}
      onClose={() => {
        // A close event comes a task after its close(): if the dialog has opened again since, it
        // is stale.
        if (dialog.current?.open === true) return;
        // Closed by the browser without a cancel (the caller's own close gave the focus back
        // already): the focus goes back now, and the caller hears of it.
        giveBack();
        if (isOpen.current) onClose();
      }}
    >
      <h2 id={`${id}-title`} data-testid={titleTestId}>
        {title}
      </h2>
      {message !== undefined && (
        <div id={`${id}-message`} class="ds-dialog-message">
          {message}
        </div>
      )}
      {children}
      {buttons !== undefined && <div class="ds-dialog-buttons">{buttons}</div>}
    </dialog>
  );
}

/** `item` while it isn't null, and the last one after: a closing dialog keeps its words. */
export function useShown<T>(item: T | null): T | null {
  const shown = useRef(item);
  if (item !== null) shown.current = item;
  return shown.current;
}

/**
 * "Remove NAME?": the change's button (`confirm`, danger unless `variant` says) and Cancel, which
 * has the focus. It is open while `item` isn't null, and says the last item while it closes.
 * `id` names its parts: the dialog is `${id}-dialog` (its id and its test id), its buttons
 * `${id}-confirm` and `${id}-cancel`, and the error it shows `${id}-error`.
 *
 * `onConfirm` makes the change: while the promise it returns runs, both buttons are busy, and a
 * refusal it says in the dialog (`fail`) is shown under the message as an alert, until the next
 * press. A change made at once returns nothing. The error and the busy buttons are cleared as it
 * opens and closes.
 */
export function ConfirmDialog<T>({ id, item, title, message, confirm, variant = 'danger', onConfirm, onCancel, returnFocus, children }: {
  readonly id: string;
  readonly item: T | null;
  readonly title: (item: T) => string;
  readonly message: (item: T) => string;
  readonly confirm: string;
  readonly variant?: ButtonProps['variant'];
  readonly onConfirm: (item: T, fail: (words: string) => void) => Promise<unknown> | void;
  readonly onCancel: () => void;
  readonly returnFocus?: (() => HTMLElement | null) | undefined;
  /** What it says between the message and the buttons, before the error. */
  readonly children?: ComponentChildren;
}) {
  const cancel = useRef<HTMLButtonElement>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const shown = useShown(item);
  const open = item !== null;
  // Before anyone presses a button: a plain effect may wait for a frame.
  useLayoutEffect(() => {
    setBusy(false);
    setError(null);
  }, [open]);
  const run = () => {
    if (item === null) return;
    setError(null);
    const change = onConfirm(item, setError);
    if (change === undefined) return;
    setBusy(true);
    void change.then(() => setBusy(false));
  };
  return (
    <Dialog
      id={`${id}-dialog`}
      open={open}
      title={shown === null ? '' : title(shown)}
      message={<p>{shown === null ? '' : message(shown)}</p>}
      onClose={onCancel}
      initialFocus={cancel}
      returnFocus={returnFocus}
      buttons={
        <>
          <Button variant={variant} busy={busy} testId={`${id}-confirm`} onClick={run}>
            {confirm}
          </Button>
          <Button buttonRef={cancel} busy={busy} testId={`${id}-cancel`} onClick={onCancel}>
            {t('dialog.cancel')}
          </Button>
        </>
      }
    >
      {children}
      {error !== null && (
        <p role="alert" class="ds-error" data-testid={`${id}-error`}>
          {error}
        </p>
      )}
    </Dialog>
  );
}

// Toasts: a region (`role="region"` with its `aria-label`) holding a
// `role="status"` list, so that each toast is announced as it comes.
//
// - Each toast has its text, an optional action button, and Dismiss: an icon, named "Dismiss".
// - A toast without an action hides after 5 s, but not while the pointer is over it or the focus
//   is in it. A toast with an action stays until it is acted on or dismissed.
// - At most three show: `addToast` drops the oldest for a fourth.
// - A toast never takes the focus.
// - `still` (the gallery) shows them with no timer.
//
// The caller keeps the list (its state), so that a panel's toasts come and go with it.

import { useEffect, useRef, useState } from 'preact/hooks';

import { t } from '../messages/index.ts';
import { Button } from './button.tsx';
import { x } from './icons.ts';

export interface ToastItem {
  readonly id: number;
  readonly text: string;
  /** `data-kind`, for a caller's tests. */
  readonly kind: string;
  readonly action?: { readonly text: string; readonly run: () => void };
}

/** How long a toast without an action shows. */
export const TOAST_MS = 5000;
/** The most that show at once. */
export const MAX_TOASTS = 3;

let nextId = 1;

/** `list` with a new toast at its end, the oldest dropped beyond `MAX_TOASTS`. */
export function addToast(list: readonly ToastItem[], toast: Omit<ToastItem, 'id'>): ToastItem[] {
  return [...list, { ...toast, id: nextId++ }].slice(-MAX_TOASTS);
}

export interface ToastsProps {
  readonly label: string;
  readonly toasts: readonly ToastItem[];
  readonly onDismiss: (id: number) => void;
  /** No timers: the gallery's still toasts. */
  readonly still?: boolean;
  readonly testId?: string;
  readonly toastTestId?: string;
  readonly actionTestId?: string;
  readonly dismissTestId?: string;
}

function Toast({
  toast,
  onDismiss,
  still,
  testId,
  actionTestId,
  dismissTestId,
}: {
  toast: ToastItem;
  onDismiss: (id: number) => void;
  still: boolean;
  testId: string | undefined;
  actionTestId: string | undefined;
  dismissTestId: string | undefined;
}) {
  const [held, setHeld] = useState({ pointer: false, focus: false });
  const root = useRef<HTMLDivElement>(null);
  const timed = !still && toast.action === undefined;
  useEffect(() => {
    if (!timed || held.pointer || held.focus) return undefined;
    const timer = setTimeout(() => onDismiss(toast.id), TOAST_MS);
    return () => clearTimeout(timer);
  }, [timed, held.pointer, held.focus, toast.id]);
  return (
    <div
      class="ds-toast"
      ref={root}
      data-testid={testId}
      data-kind={toast.kind}
      onPointerEnter={() => setHeld((h) => ({ ...h, pointer: true }))}
      onPointerLeave={() => setHeld((h) => ({ ...h, pointer: false }))}
      onFocusIn={() => setHeld((h) => ({ ...h, focus: true }))}
      onFocusOut={(e) => {
        const to = e.relatedTarget as Node | null;
        if (to === null || !root.current?.contains(to)) setHeld((h) => ({ ...h, focus: false }));
      }}
    >
      <span class="ds-toast-text">{toast.text}</span>
      {toast.action !== undefined && (
        <button
          type="button"
          class="ds-button primary"
          data-testid={actionTestId}
          onClick={() => {
            toast.action?.run();
            onDismiss(toast.id);
          }}
        >
          {toast.action.text}
        </button>
      )}
      <Button variant="quiet" size="small" icon={x} iconOnly label={t('toast.dismiss')} testId={dismissTestId} onClick={() => onDismiss(toast.id)} />
    </div>
  );
}

export function Toasts({ label, toasts, onDismiss, still, testId, toastTestId, actionTestId, dismissTestId }: ToastsProps) {
  return (
    <div class="ds-toasts" role="region" aria-label={label} data-testid={testId}>
      <div role="status">
        {toasts.map((toast) => (
          <Toast
            key={toast.id}
            toast={toast}
            onDismiss={onDismiss}
            still={still === true}
            testId={toastTestId}
            actionTestId={actionTestId}
            dismissTestId={dismissTestId}
          />
        ))}
      </div>
    </div>
  );
}

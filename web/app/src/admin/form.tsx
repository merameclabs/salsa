// The admin pages' forms: what each field holds, what is wrong with it, and the dialog around them.
//
// `useForm(id, first, opened)` keeps a form's values by its fields' names, starts afresh each time
// `opened` changes, and draws each field (`form.field`, `form.select`): a field NAME is the element
// `ID-NAME`, with its value, its error and its label in the summary's words. Errors come from the
// page (`form.fail`, `form.check`) or from the server's refusal (`form.refused`), each at its field,
// and one of no field in the summary, or under the fields in a form with no summary (`alert`).
//
// `FormDialog` is a dialog with such a form, Cancel beside its submit, and, for what is made and
// shown once (a key, a link), that in the form's place with Done: it is selected, ready to copy
// (`Once`, with Copy).

import type { ComponentChildren } from 'preact';
import { useLayoutEffect, useRef, useState } from 'preact/hooks';

import { fieldErrors, refusalOf } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { Dialog, type DialogProps } from '../ds/dialog.tsx';
import { Field, type FieldProps, TextArea } from '../ds/field.tsx';
import { Form } from '../ds/form.tsx';
import { type Choice, Select } from '../ds/select.tsx';
import { type MessageKey, t } from '../messages/index.ts';

type Refusal = ReturnType<typeof fieldErrors>[number];
/** What is wrong: the field, or null for none of them, and why. */
type Problem<K> = readonly [K | null, string];

interface Errors<K> {
  readonly found: readonly Problem<K>[];
  readonly seq: number;
}

/** A field's props beyond its name, label, value and error; `first` has the focus as the form opens,
 * and `rows` makes it a text area. */
type Extra = Partial<Pick<FieldProps, 'type' | 'description' | 'required' | 'readOnly' | 'onInput' | 'list'>> & { readonly first?: boolean; readonly rows?: number };

export type FormState<K extends string> = ReturnType<typeof useForm<K>>;

export function useForm<K extends string>(id: string, first: Readonly<Record<K, string>>, opened: unknown = null, alert = false) {
  const [values, setValues] = useState(first);
  const [busy, setBusy] = useState(false);
  const [errors, setErrors] = useState<Errors<K>>({ found: [], seq: 0 });
  const labels = useRef<Partial<Record<K, string>>>({}).current;
  const focus = useRef<HTMLInputElement>(null);
  const clear = () => setErrors((old) => ({ found: [], seq: old.seq }));
  // A field with no summary over it no longer says what was wrong once it is changed.
  const set = (some: Partial<Record<K, string>>) => {
    setValues((old) => ({ ...old, ...some }));
    if (alert) setErrors((old) => ({ ...old, found: old.found.filter(([where]) => where === null || !(where in some)) }));
  };
  // Before anyone types: a plain effect may wait for a frame.
  useLayoutEffect(() => {
    setValues(first);
    setBusy(false);
    clear();
  }, [opened]);

  const fail = (...found: Problem<K>[]) => {
    setBusy(false);
    setErrors((old) => ({ found, seq: old.seq + 1 }));
  };
  const at = (name: K | null) => errors.found.find(([where]) => where === name)?.[1];
  const control = (name: K, label: string) => {
    labels[name] = label;
    return { id: `${id}-${name}`, label, value: values[name], error: at(name) };
  };
  const typed = (name: K, heard?: (value: string) => void) => (value: string) => {
    heard?.(value);
    set({ [name]: value } as Record<K, string>);
  };
  return {
    id,
    values,
    set,
    busy,
    setBusy,
    focus,
    fail,
    /** Whether nothing is wrong: what is, by field, is shown. */
    check(found: Partial<Record<K, string | undefined>>): boolean {
      const problems = (Object.entries(found) as [K, string | undefined][]).filter((problem): problem is [K, string] => problem[1] !== undefined);
      if (problems.length === 0) clear();
      else fail(...problems);
      return problems.length === 0;
    },
    /** Shows a refusal: each error at the field `where` says, with its own words for it or the
     * server's (else at the body's member of the field's name), or the refusal as a whole. */
    refused(e: unknown, where: (error: Refusal) => K | Problem<K> | null | undefined = () => undefined): void {
      const found = fieldErrors(e).map((error): Problem<K> => {
        const own = where(error);
        if (typeof own === 'object' && own !== null) return own;
        const member = own ?? (error.in === 'body' ? /^\/([a-z_]+)/.exec(error.name)?.[1]?.replaceAll('_', '-') : undefined);
        return [member !== undefined && member in first ? (member as K) : null, error.detail];
      });
      fail(...(found.length === 0 ? [[null, refusalOf(e)] as const] : found));
    },
    field(name: K, label: string, { first: focused = false, rows, onInput, ...extra }: Extra = {}) {
      const props = { ...control(name, label), ...extra, errorAlert: alert, onInput: typed(name, onInput) };
      return rows === undefined ? <Field {...props} inputRef={focused ? focus : null} /> : <TextArea {...props} rows={rows} />;
    },
    select(name: K, label: string, choices: readonly Choice[], extra: { readonly description?: string | undefined; readonly disabled?: boolean; readonly onChange?: (value: string) => void } = {}) {
      return <Select {...control(name, label)} onChange={typed(name)} choices={choices} {...extra} />;
    },
    /** What is wrong with a field drawn elsewhere, or (null) the refusal of no field, where the form
     * has no summary. */
    at,
    /** The summary's lines. */
    summary: () => errors.found.map(([name, detail]) => (name === null ? { field: null, text: detail } : { field: `${id}-${name}`, text: t('admin.form.error', { label: labels[name] ?? '', detail }) })),
    seq: errors.seq,
    alert,
  };
}

export function FormDialog<K extends string>({ form, buttons = form.id, onSubmit, submit, send = 'submit', made = null, done, children, onClose, ...dialog }: Omit<DialogProps, 'id' | 'buttons' | 'initialFocus'> & {
  readonly form: FormState<K>;
  /** Its buttons' test ids' head, when not the fields'. */
  readonly buttons?: string;
  readonly onSubmit: () => void;
  readonly submit: string;
  /** The submit's test id's last part. */
  readonly send?: 'submit' | 'save' | 'create';
  /** What it made, shown once in the form's place, and the words of the button that ends that. */
  readonly made?: ComponentChildren;
  readonly done?: string;
}) {
  const shown = useRef<HTMLDivElement>(null);
  const isMade = made !== null;
  // With no summary to take the focus, the first field that is wrong has it.
  useLayoutEffect(() => {
    if (form.alert) document.querySelector<HTMLElement>(`#${form.id}-form [aria-invalid=true]`)?.focus();
  }, [form.seq]);
  useLayoutEffect(() => {
    const input = shown.current?.querySelector('input');
    input?.focus();
    input?.select();
  }, [isMade]);
  return (
    <Dialog
      {...dialog}
      id={`${form.id}-dialog`}
      onClose={onClose}
      initialFocus={form.focus}
      buttons={
        isMade ? (
          <Button variant="primary" testId={`${buttons}-done`} onClick={onClose}>
            {done}
          </Button>
        ) : undefined
      }
    >
      {isMade ? (
        <div ref={shown}>{made}</div>
      ) : (
        <Form
          id={`${form.id}-form`}
          errors={form.alert ? [] : form.summary()}
          errorsSeq={form.seq}
          onSubmit={onSubmit}
          submit={submit}
          busy={form.busy}
          submitTestId={`${buttons}-${send}`}
          summaryTestId={`${form.id}-errors`}
          actions={
            <Button testId={`${buttons}-cancel`} onClick={onClose}>
              {t('dialog.cancel')}
            </Button>
          }
        >
          {children}
          {form.alert && form.at(null) !== undefined && (
            <p role="alert" data-testid={`${form.id}-error`} class="state-error">
              {form.at(null)}
            </p>
          )}
        </Form>
      )}
    </Dialog>
  );
}

/** Puts `text` on the clipboard: whether it went. */
export function copyText(text: string): Promise<boolean> {
  return navigator.clipboard.writeText(text).then(
    () => true,
    () => false,
  );
}

/** Copy, which takes `text` and says in its own words whether it copied. */
export function CopyButton({ testId, text }: { readonly testId: string; readonly text: string }) {
  const [copied, setCopied] = useState<MessageKey>('form.once.copy');
  return (
    <Button testId={testId} onClick={() => void copyText(text).then((ok) => setCopied(ok ? 'form.once.copied' : 'form.once.copy-failed'))}>
      {t(copied)}
    </Button>
  );
}

/** What is made and shown once: read-only, with Copy. */
export function Once({ id, label, value }: { readonly id: string; readonly label: string; readonly value: string }) {
  return (
    <>
      <Field id={id} label={label} value={value} readOnly />
      <p>
        <CopyButton testId={`${id}-copy`} text={value} />
      </p>
    </>
  );
}

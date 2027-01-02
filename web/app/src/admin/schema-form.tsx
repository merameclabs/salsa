// The schema-driven form's rendering: schema-form.ts's tree
// as the design system's components, with no code for one member.
//
// - A variant is a segmented RadioGroup of its choices, where its discriminator is among the
//   members; an object is a <fieldset>, with a <legend> when it is nested.
// - The caller may group the root's members in sections: each a
//   card with its heading and a line, the members it names in the schema's order. A member no
//   section names goes in the last, so a member the schema gains is never dropped.
// - A section may be folded (`more`): what few people change, under its heading as a disclosure
//   (`<details>`), closed until it is opened, unless the caller starts it open (`open`). It opens
//   by itself when one of its fields is refused, so that an error is never out of sight.
// - A string with `enum` is a Select (a nullable one has one more choice, for null), an integer a
//   number Field, a `format: "pem"` string (certificates, which take lines) a TextArea, any other
//   string a text Field; a string list is a text Field, its values separated by spaces. A
//   `format: "secret-ref"` string is the caller's (`secretField`), and a string the caller has
//   choices for (`choices`: another connection's name) is a Select.
// - An object list is a fieldset per item with a Remove button, and an Add button after them.
// - Labels are `target.field.<path>`, a choice's `target.field.<path>.<value>`, help
//   `target.field.<path>.help` where the catalogue has one (`….help.<kind>` first, for the kind
//   the form is of). Test ids and DOM ids are
//   `admin-field-` and the pointer (`fieldId`).
// - A field left says under it at once what the caller's `check` finds wrong with it, before Save;
//   a field the server refused stops saying so once it is changed. The server still checks
//   everything at Save.
// - The caller may name fields that share a line (`rows`: a host and its port), and what it draws
//   before or after a field (`before`, `after`).
// - A pin (`isPin`) is monospaced and as wide as the longest (`.admin-pin`); in a disabled form, a
//   pin with a value is shown as its text, which wraps.

import type { ComponentChildren } from 'preact';
import { useEffect, useState } from 'preact/hooks';

import { Button } from '../ds/button.tsx';
import { Field, Notes, TextArea, describedBy } from '../ds/field.tsx';
import { RadioGroup } from '../ds/radio-group.tsx';
import { type Choice, Select } from '../ds/select.tsx';
import { has, type MessageKey, t } from '../messages/index.ts';
import {
  type Node,
  type ObjectListNode,
  type Values,
  type VariantNode,
  addItem,
  chosen,
  countAt,
  fieldId,
  fields,
  isPin,
  removeItem,
  switchVariant,
} from './schema-form.ts';

/** The catalogue's label for a label path. */
export function label(path: string, params: Readonly<Record<string, string | number>> = {}): string {
  return t(`target.field.${path}` as MessageKey, params);
}

/** The catalogue's help for a label path, if it has one: the one for the form's kind (the root
 * variant's choice, `target.field.<path>.help.<kind>`) where there is one, so that a form says
 * only what applies to it. */
function helpOf(path: string, kind: string | undefined): string | undefined {
  const own = `target.field.${path}.help.${kind ?? ''}`;
  if (kind !== undefined && has(own)) return t(own);
  const key = `target.field.${path}.help`;
  return has(key) ? t(key) : undefined;
}

/** What the caller renders for a secret reference. */
export interface SecretFieldProps {
  readonly pointer: string;
  readonly id: string;
  readonly label: string;
  readonly value: string;
  readonly onInput: (value: string) => void;
  readonly error: string | undefined;
  readonly description: string | undefined;
  readonly required: boolean;
  readonly disabled: boolean;
}

/** A section of the root's members. */
export interface FormSection {
  readonly id: string;
  readonly title: string;
  readonly text?: string;
  /** The root's members it holds, by key. */
  readonly members: readonly string[];
  /** Folded under its heading: the settings few people change. */
  readonly more?: boolean;
  /** A folded section that starts open (one with a setting that was changed). */
  readonly open?: boolean;
}

/** A folded section: its heading is the disclosure's button. `errors` counts its fields that were
 * refused: it opens each time some are. */
function Folded({ section, errors, errorsSeq, children }: { readonly section: FormSection; readonly errors: number; readonly errorsSeq: unknown; readonly children: ComponentChildren }) {
  const [open, setOpen] = useState(section.open === true || errors > 0);
  useEffect(() => {
    if (errors > 0) setOpen(true);
  }, [errors, errorsSeq]);
  const heading = `${section.id}-title`;
  return (
    <details
      id={section.id}
      class="admin-section admin-more"
      data-testid={section.id}
      open={open}
      onToggle={(e) => setOpen((e.currentTarget as HTMLDetailsElement).open)}
    >
      <summary data-testid={`${section.id}-toggle`}>
        <span class="admin-section-head">
          <h2 id={heading}>{section.title}</h2>
          {section.text !== undefined && <span class="admin-secret-note">{section.text}</span>}
        </span>
      </summary>
      <div class="admin-more-fields" role="group" aria-labelledby={heading}>
        {children}
      </div>
    </details>
  );
}

export interface SchemaFormProps {
  readonly tree: Node;
  readonly values: Values;
  readonly onChange: (values: Values) => void;
  /** Each field's error, by its pointer. */
  readonly errors: ReadonlyMap<string, string>;
  /** Fields shown but not edited (`name` on edit). */
  readonly readOnly?: ReadonlySet<string>;
  readonly disabled?: boolean;
  readonly secretField: (props: SecretFieldProps) => ComponentChildren;
  /** What the caller renders after a text field, by its pointer (the host pins' Fetch). */
  readonly after?: (pointer: string) => ComponentChildren;
  /** The root's members in sections; with none, the members one after another. */
  readonly sections?: readonly FormSection[];
  /** What the caller renders before a text field, by its pointer (a pin's Fetch, while a new
   * form has no pin). */
  readonly before?: (pointer: string) => ComponentChildren;
  /** Fields that share a line where there is room, by their pointers in the form's order (a host
   * and its port): a number's field is the narrow one. */
  readonly rows?: readonly (readonly string[])[];
  /** What is plainly wrong with a field's text, if anything: said under the field once it is left,
   * before Save. */
  readonly check?: (pointer: string, value: string) => string | undefined;
  /** What a string field is picked from, by its pointer, where the schema can't say (the names of
   * other connections). */
  readonly choices?: ReadonlyMap<string, readonly Choice[]>;
  /** Fields not drawn, by their pointers: the caller sends their values (a section left with none
   * isn't drawn either). */
  readonly hidden?: ReadonlySet<string>;
}

export function SchemaForm({ tree, values, onChange, errors: refused, readOnly = new Set(), disabled = false, secretField, before, after, sections = [], rows = [], check, choices = new Map(), hidden = new Set() }: SchemaFormProps) {
  const kind = tree.kind === 'variant' ? chosen(tree, '', values).value : undefined;
  const help = (path: string) => helpOf(path, kind);
  // The fields left since the last Save, and those changed since: a field left says what `check`
  // finds wrong with it, and a changed one no longer says what the server refused.
  // Both are kept with the Save's answer they are since, and count only while it is the form's: an
  // effect that emptied them when a new answer came ran a moment after the answer showed, and
  // wiped a change made in between, so that the refusal of a field put right stayed.
  const [since, setSince] = useState<{ readonly answer: typeof refused; readonly left: ReadonlySet<string>; readonly changed: ReadonlySet<string> }>({ answer: refused, left: new Set(), changed: new Set() });
  const none: ReadonlySet<string> = new Set();
  const left = since.answer === refused ? since.left : none;
  const changed = since.answer === refused ? since.changed : none;
  // Each adds to what is kept now, not to what this render saw: a field changed and then left
  // before the next render (a fill, then the focus moving) keeps both.
  const add = (which: 'left' | 'changed', pointers: readonly string[]) =>
    setSince((old) => {
      const kept = old.answer === refused ? old : { answer: refused, left: none, changed: none };
      return { ...kept, [which]: new Set([...kept[which], ...pointers]) };
    });
  const shown = fields(tree, values);
  const errors = new Map<string, string>();
  for (const { pointer } of shown) {
    const said = changed.has(pointer) ? undefined : refused.get(pointer);
    if (said !== undefined) {
      errors.set(pointer, said);
      continue;
    }
    const wrong = left.has(pointer) && !readOnly.has(pointer) ? check?.(pointer, values[pointer] ?? '') : undefined;
    if (wrong !== undefined) errors.set(pointer, wrong);
  }
  /** The field whose control lost the focus: left. */
  const leave = (e: FocusEvent) => {
    const id = (e.target as HTMLElement | null)?.id ?? '';
    const field = shown.find(({ pointer }) => fieldId(pointer) === id);
    if (field !== undefined && !left.has(field.pointer)) add('left', [field.pointer]);
  };
  const edited = (next: Values) => {
    const now = shown.filter(({ pointer }) => next[pointer] !== values[pointer] && refused.has(pointer) && !changed.has(pointer)).map(({ pointer }) => pointer);
    if (now.length > 0) add('changed', now);
    onChange(next);
  };
  /** The root's members, each drawn, in their sections. */
  const inSections = (members: readonly { readonly key: string; readonly drawn: ComponentChildren }[]): ComponentChildren => {
    const last = sections.length - 1;
    const at = (key: string) => {
      const found = sections.findIndex((section) => section.members.includes(key));
      return found === -1 ? last : found;
    };
    return sections.map((section, k) => {
      const drawn = members.filter((member) => at(member.key) === k && member.drawn !== null);
      if (drawn.length === 0) return null;
      if (section.more === true) {
        const keys = new Set(drawn.map((member) => member.key));
        const wrong = [...refused.keys()].filter((pointer) => keys.has(pointer.split('/')[1] ?? '')).length;
        return (
          <Folded key={section.id} section={section} errors={wrong} errorsSeq={refused}>
            {drawn.map((member) => member.drawn)}
          </Folded>
        );
      }
      const heading = `${section.id}-title`;
      return (
        <section key={section.id} id={section.id} class="admin-section" aria-labelledby={heading} data-testid={section.id}>
          <div class="admin-section-head">
            <h2 id={heading}>{section.title}</h2>
            {section.text !== undefined && <p>{section.text}</p>}
          </div>
          {drawn.map((member) => member.drawn)}
        </section>
      );
    });
  };

  /** A group's members as drawn, those of a row (`rows`) together in one line. */
  const inRows = (members: readonly { readonly pointer: string; readonly drawn: ComponentChildren }[]): ComponentChildren[] => {
    const out: ComponentChildren[] = [];
    const placed = new Set<string>();
    for (const member of members) {
      if (placed.has(member.pointer)) continue;
      const row = rows.find((r) => r.includes(member.pointer));
      const together = row === undefined ? [] : members.filter((m) => row.includes(m.pointer) && m.drawn !== null);
      if (together.length < 2) {
        out.push(member.drawn);
        continue;
      }
      for (const m of together) placed.add(m.pointer);
      out.push(
        <div key={`row ${member.pointer}`} class="admin-row">
          {together.map((m) => m.drawn)}
        </div>,
      );
    }
    return out;
  };

  const set = (pointer: string) => (value: string) => edited({ ...values, [pointer]: value });

  const variantGroup = (node: VariantNode, pointer: string) => {
    const at = `${pointer}/${node.discriminator}`;
    const path = node.path === '' ? node.discriminator : `${node.path}.${node.discriminator}`;
    return (
      <RadioGroup
        key={at}
        id={fieldId(at)}
        name={fieldId(at)}
        legend={label(path)}
        value={chosen(node, pointer, values).value}
        choices={node.alternatives.map((alt) => ({ value: alt.value, label: label(`${path}.${alt.value}`) }))}
        onChange={(choice) => onChange(switchVariant(tree, values, at, choice))}
        description={help(path)}
        error={errors.get(at)}
        disabled={disabled || readOnly.has(at)}
        testId={`${fieldId(at)}-group`}
        choiceTestId={fieldId(at)}
        segmented
      />
    );
  };

  const objectList = (node: ObjectListNode, pointer: string) => {
    const count = countAt(values, pointer);
    const id = fieldId(pointer);
    const error = errors.get(pointer);
    const description = help(node.path);
    return (
      <fieldset
        key={pointer}
        id={id}
        tabIndex={-1}
        data-testid={id}
        aria-describedby={describedBy(id, description, error)}
        aria-invalid={error !== undefined ? 'true' : undefined}
      >
        <legend>{label(node.path)}</legend>
        <Notes id={id} description={description} error={error} />
        {Array.from({ length: count }, (_, k) => {
          const item = `${pointer}/${k}`;
          const name = label(`${node.path}.item`, { number: k + 1 });
          return (
            <fieldset key={item} data-testid={fieldId(item)}>
              <legend>{name}</legend>
              {render(node.item, item, false)}
              <div>
                <Button
                  testId={`${fieldId(item)}-remove`}
                  label={t('admin.form.remove.label', { item: name })}
                  disabled={disabled}
                  onClick={() => onChange(removeItem(tree, values, pointer, k))}
                >
                  {t('admin.form.remove')}
                </Button>
              </div>
            </fieldset>
          );
        })}
        <div>
          <Button
            testId={`${id}-add`}
            label={t('admin.form.add.label', { list: label(node.path) })}
            disabled={disabled || (node.maxItems !== null && count >= node.maxItems)}
            onClick={() => onChange(addItem(tree, values, pointer))}
          >
            {t('admin.form.add')}
          </Button>
        </div>
      </fieldset>
    );
  };

  const render = (node: Node, pointer: string, nested: boolean): ComponentChildren => {
    if (hidden.has(pointer)) return null;
    switch (node.kind) {
      case 'object': {
        if (pointer === '' && sections.length > 0) {
          return inSections(node.members.map(({ key, node: member }) => ({ key, drawn: render(member, `/${key}`, true) })));
        }
        const members = inRows(node.members.map(({ key, node: member }) => ({ pointer: `${pointer}/${key}`, drawn: render(member, `${pointer}/${key}`, true) })));
        return nested && node.path !== '' ? (
          <fieldset key={pointer}>
            <legend>{label(node.path)}</legend>
            {members}
          </fieldset>
        ) : (
          members
        );
      }
      case 'variant': {
        if (pointer === '' && sections.length > 0) {
          return inSections(
            chosen(node, pointer, values).node.members.map(({ key, node: member }) => ({
              key,
              drawn: key === node.discriminator ? variantGroup(node, pointer) : render(member, `/${key}`, true),
            })),
          );
        }
        const members = inRows(
          chosen(node, pointer, values).node.members.map(({ key, node: member }) => ({
            pointer: `${pointer}/${key}`,
            drawn: key === node.discriminator ? variantGroup(node, pointer) : render(member, `${pointer}/${key}`, true),
          })),
        );
        return nested && node.path !== '' ? (
          <fieldset key={pointer}>
            <legend>{label(node.path)}</legend>
            {members}
          </fieldset>
        ) : (
          members
        );
      }
      case 'const':
        return null;
      case 'objects':
        return objectList(node, pointer);
      default:
        break;
    }
    const id = fieldId(pointer);
    const common = {
      id,
      label: label(node.path),
      value: values[pointer] ?? '',
      description: help(node.path),
      error: errors.get(pointer),
      disabled,
      testId: id,
    };
    const required = node.kind === 'integer' || (node.kind === 'string' && !node.nullable && node.choices === null);
    if (node.kind === 'string' && node.choices !== null) {
      return (
        <Select
          key={pointer}
          {...common}
          disabled={disabled || readOnly.has(pointer)}
          choices={node.choices.map((choice) => ({ value: choice ?? '', label: label(`${node.path}.${choice ?? 'null'}`) }))}
          onChange={set(pointer)}
        />
      );
    }
    const picked = choices.get(pointer);
    if (picked !== undefined) {
      return (
        <div key={pointer} class="admin-secret">
          <Select {...common} choices={picked} onChange={set(pointer)} />
          {after?.(pointer)}
        </div>
      );
    }
    // A single-line <input> drops a pasted certificate's line breaks, which PEM needs.
    if (node.kind === 'string' && node.format === 'pem') {
      return <TextArea key={pointer} {...common} rows={6} onInput={set(pointer)} />;
    }
    if (node.kind === 'string' && node.format === 'secret-ref') {
      return <div key={pointer}>{secretField({ ...common, pointer, onInput: set(pointer), required })}</div>;
    }
    // A read-only form's pin is its text, monospaced and wrapping (`.admin-pin-shown`): a disabled
    // <input> neither scrolls nor wraps, so a narrow view cut off the end of the pin a person is
    // trusting, and its text couldn't be selected to compare.
    if (disabled && isPin(pointer) && common.value !== '') {
      return (
        <div key={pointer} class="ds-field admin-pin-shown">
          <span class="admin-pin-label">
            {common.label}
          </span>
          <code id={id} data-testid={id}>
            {common.value}
          </code>
          <Notes id={id} description={common.description} />
        </div>
      );
    }
    const field = (
      <Field
        key={pointer}
        {...common}
        type={node.kind === 'integer' ? 'number' : 'text'}
        required={required}
        readOnly={readOnly.has(pointer)}
        onInput={set(pointer)}
      />
    );
    const first = before?.(pointer) ?? null;
    const extra = after?.(pointer) ?? null;
    // A pin is shown monospaced and whole (`.admin-pin`), with its Fetch when it has one. A host
    // key's fits the fields' own width; a certificate's 64 digits need more (`.admin-wide`).
    const pin = isPin(pointer);
    return first === null && extra === null && !pin ? (
      field
    ) : (
      <div key={pointer} class={`admin-secret${pin ? ' admin-pin' : ''}${pin && pointer.endsWith('cert_sha256') ? ' admin-wide' : ''}`}>
        {first}
        {field}
        {extra}
      </div>
    );
  };

  return (
    <div class="admin-fields" onFocusOut={leave}>
      {render(tree, '', false)}
    </div>
  );
}

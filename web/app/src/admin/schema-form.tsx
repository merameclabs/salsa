// The schema-driven form's rendering: schema-form.ts's tree
// as the design system's components, with no code for one member.
//
// - A variant is a segmented RadioGroup of its choices, where its discriminator is among the
//   members; an object is a <fieldset>, with a <legend> when it is nested.
// - The caller may group the root's members in sections: each a
//   card with its heading and a line, the members it names in the schema's order. A member no
//   section names goes in the last, so a member the schema gains is never dropped.
// - A string with `enum` is a Select (a nullable one has one more choice, for null), an integer a
//   number Field, a `format: "pem"` string (certificates, which take lines) a TextArea, any other
//   string a text Field; a string list is a text Field, its values separated by spaces. A
//   `format: "secret-ref"` string is the caller's (`secretField`).
// - An object list is a fieldset per item with a Remove button, and an Add button after them.
// - Labels are `target.field.<path>`, a choice's `target.field.<path>.<value>`, help
//   `target.field.<path>.help` where the catalogue has one. Test ids and DOM ids are
//   `admin-field-` and the pointer (`fieldId`).
// - A pin (`isPin`) is monospaced and as wide as the longest (`.admin-pin`); in a disabled form, a
//   pin with a value is shown as its text, which wraps.

import type { ComponentChildren } from 'preact';

import { Button } from '../ds/button.tsx';
import { Field, Notes, TextArea, describedBy } from '../ds/field.tsx';
import { RadioGroup } from '../ds/radio-group.tsx';
import { Select } from '../ds/select.tsx';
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
  isPin,
  removeItem,
  switchVariant,
} from './schema-form.ts';

/** The catalogue's label for a label path. */
export function label(path: string, params: Readonly<Record<string, string | number>> = {}): string {
  return t(`target.field.${path}` as MessageKey, params);
}

/** The catalogue's help for a label path, if it has one. */
function help(path: string): string | undefined {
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
  /** Fields not drawn, by their pointers: the caller sends their values (a section left with none
   * isn't drawn either). */
  readonly hidden?: ReadonlySet<string>;
}

export function SchemaForm({ tree, values, onChange, errors, readOnly = new Set(), disabled = false, secretField, after, sections = [], hidden = new Set() }: SchemaFormProps) {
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

  const set = (pointer: string) => (value: string) => onChange({ ...values, [pointer]: value });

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
        const members = node.members.map(({ key, node: member }) => render(member, `${pointer}/${key}`, true));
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
        const members = chosen(node, pointer, values).node.members.map(({ key, node: member }) =>
          key === node.discriminator ? variantGroup(node, pointer) : render(member, `${pointer}/${key}`, true),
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
    const extra = after?.(pointer);
    // A pin is shown monospaced and whole (`.admin-pin`), with its Fetch when it has one.
    const pin = isPin(pointer);
    return (extra === undefined || extra === null) && !pin ? (
      field
    ) : (
      <div key={pointer} class={`admin-secret${pin ? ' admin-pin' : ''}`}>
        {field}
        {extra}
      </div>
    );
  };

  return <>{render(tree, '', false)}</>;
}

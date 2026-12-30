// The schema-driven form's model, with no DOM: a tree of nodes
// built from a JSON Schema (`TargetSettingsSchema`, written by the generator from
// api/openapi.json), the form's values, and the document they make. schema-form.tsx renders the
// tree; nothing here or there knows one member of the settings by name.
//
// - The tree has objects, variants (a `oneOf` whose alternatives each have a `const` in one common
//   member, the discriminator), constants, strings (with `enum`: choices; nullable or not),
//   integers, string lists and object lists. An unknown keyword or shape throws at build: the
//   form never quietly drops a rule the server has.
// - The values are flat, by JSON Pointer: a string's, an integer's or a string list's text; a
//   variant's choice at its discriminator's pointer; an object list's length at its own.
// - A field is a control: a string, an integer, a string list, an object list, or a variant's
//   discriminator. Its label is the catalogue's `<prefix>.<path>`, the path its pointer's members
//   joined by `.` with list indices left out.

/** A JSON value, as the API carries it. */
export type Json = null | boolean | number | string | readonly Json[] | { readonly [key: string]: Json };

type Schema = { readonly [keyword: string]: unknown };

interface Common {
  /** The label's path: `address.headers.name`. */
  readonly path: string;
}

export interface Member {
  readonly key: string;
  readonly node: Node;
}

export interface ObjectNode extends Common {
  readonly kind: 'object';
  readonly members: readonly Member[];
}

export interface Alternative {
  readonly value: string;
  readonly node: ObjectNode;
}

export interface VariantNode extends Common {
  readonly kind: 'variant';
  /** The member whose `const` names the alternative. */
  readonly discriminator: string;
  readonly alternatives: readonly Alternative[];
}

export interface ConstNode extends Common {
  readonly kind: 'const';
  readonly value: string;
}

export interface StringNode extends Common {
  readonly kind: 'string';
  readonly nullable: boolean;
  /** An `enum`'s values (null among them for a nullable one), or null for free text. */
  readonly choices: readonly (string | null)[] | null;
  readonly format: string | null;
  readonly fallback: string | null;
}

export interface IntegerNode extends Common {
  readonly kind: 'integer';
  readonly fallback: number | null;
}

export interface ListNode extends Common {
  readonly kind: 'list';
  readonly fallback: readonly string[];
}

export interface ObjectListNode extends Common {
  readonly kind: 'objects';
  readonly item: ObjectNode;
  readonly maxItems: number | null;
}

export type Node = ObjectNode | VariantNode | ConstNode | StringNode | IntegerNode | ListNode | ObjectListNode;

/** The form's values, by JSON Pointer. */
export type Values = Readonly<Record<string, string>>;

/** How many items the object list at `pointer` holds: its value, a count (0 if none). */
export function countAt(values: Values, pointer: string): number {
  return Number.parseInt(values[pointer] ?? '0', 10) || 0;
}

// The keywords the model knows, by the shape that may carry them; any other throws.
const META = ['$schema', '$id', '$defs'];
const ANNOTATIONS = ['description', 'default'];
const STRING_KEYWORDS = new Set(['type', 'enum', 'format', 'pattern', 'minLength', 'maxLength', 'not', 'writeOnly', ...ANNOTATIONS]);
const INTEGER_KEYWORDS = new Set(['type', 'minimum', 'maximum', ...ANNOTATIONS]);
const ARRAY_KEYWORDS = new Set(['type', 'items', 'minItems', 'maxItems', 'uniqueItems', ...ANNOTATIONS]);
const OBJECT_KEYWORDS = new Set(['type', 'properties', 'required', 'additionalProperties', ...ANNOTATIONS]);
const ONEOF_KEYWORDS = new Set(['oneOf', ...ANNOTATIONS]);
const CONST_KEYWORDS = new Set(['const', ...ANNOTATIONS]);
const REF_KEYWORDS = new Set(['$ref', ...ANNOTATIONS]);

function isSchema(value: unknown): value is Schema {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function known(schema: Schema, keywords: Set<string>, where: string): void {
  for (const keyword of Object.keys(schema)) {
    if (!keywords.has(keyword)) throw new Error(`schema-form: ${where || '/'} has the keyword ${keyword}, which the form doesn't know`);
  }
}

/** Whether the build checked `TargetSettingsSchema` with this model (`build`, run on the whole
 * schema by scripts/schema-descriptions.ts) and then left out the two keywords the model only
 * checks, `required` and `additionalProperties`. The app's build defines it `true`
 * (vite.app.config.ts); undefined, as under the tests, the build's own check and `vite dev`, the
 * schema is whole and the model checks them as it builds. Declared here, not with the app's other
 * constants (env.d.ts): the build's scripts load this module too. */
declare const __SALSA_SCHEMA_CHECKED__: boolean | undefined;

/** Whether the build made those checks already. */
const CHECKED = typeof __SALSA_SCHEMA_CHECKED__ !== 'undefined' && __SALSA_SCHEMA_CHECKED__;

/** The tree of the JSON Schema `schema` (its `$defs` hold what its `$ref`s name). `checked`: the
 * schema is one whose objects were found closed, with every member required, and comes without
 * those two keywords (the app's bundle's). */
export function build(schema: Schema, checked: boolean = CHECKED): Node {
  const defs = isSchema(schema.$defs) ? schema.$defs : {};
  const root: Schema = Object.fromEntries(Object.entries(schema).filter(([k]) => !META.includes(k)));

  const resolve = (s: Schema, where: string): Schema => {
    if (typeof s.$ref !== 'string') return s;
    known(s, REF_KEYWORDS, where);
    const match = /^#\/\$defs\/([A-Za-z0-9_]+)$/.exec(s.$ref);
    const target = match?.[1] === undefined ? undefined : (defs as Schema)[match[1]];
    if (!isSchema(target)) throw new Error(`schema-form: ${where || '/'} names ${s.$ref}, which isn't in $defs`);
    return resolve(target, where);
  };

  const node = (raw: Schema, where: string, path: string[]): Node => {
    const s = resolve(raw, where);
    const common = { path: path.join('.') };
    if (Array.isArray(s.oneOf)) {
      known(s, ONEOF_KEYWORDS, where);
      const alternatives = s.oneOf.map((alt, k) => {
        if (!isSchema(alt)) throw new Error(`schema-form: ${where}'s alternative ${k} isn't a schema`);
        const built = node(alt, where, path);
        if (built.kind !== 'object') throw new Error(`schema-form: ${where}'s alternative ${k} isn't an object`);
        return built;
      });
      const first = alternatives[0];
      if (first === undefined) throw new Error(`schema-form: ${where}'s oneOf is empty`);
      const discriminator = first.members.find(({ key }) =>
        alternatives.every((alt) => alt.members.some((m) => m.key === key && m.node.kind === 'const')),
      )?.key;
      if (discriminator === undefined) throw new Error(`schema-form: ${where}'s alternatives share no const member`);
      const values = alternatives.map((alt) => (alt.members.find((m) => m.key === discriminator)?.node as ConstNode).value);
      if (new Set(values).size !== values.length) throw new Error(`schema-form: ${where}'s alternatives repeat a ${discriminator}`);
      return {
        kind: 'variant',
        ...common,
        discriminator,
        alternatives: alternatives.map((alt, k) => ({ value: values[k] ?? '', node: alt })),
      };
    }
    if ('const' in s) {
      known(s, CONST_KEYWORDS, where);
      if (typeof s.const !== 'string') throw new Error(`schema-form: ${where}'s const isn't a string`);
      return { kind: 'const', ...common, value: s.const };
    }
    const type = s.type;
    if (type === 'object') {
      known(s, OBJECT_KEYWORDS, where);
      if (!checked && s.additionalProperties !== false) throw new Error(`schema-form: ${where} takes additional properties`);
      const properties = isSchema(s.properties) ? s.properties : {};
      const required = Array.isArray(s.required) ? s.required : [];
      const members = Object.entries(properties).map(([key, member]) => {
        if (!isSchema(member)) throw new Error(`schema-form: ${where}/${key} isn't a schema`);
        if (!checked && !required.includes(key)) throw new Error(`schema-form: ${where}/${key} isn't required: every member is on the wire`);
        return { key, node: node(member, `${where}/${key}`, [...path, key]) };
      });
      return { kind: 'object', ...common, members };
    }
    if (type === 'string' || (Array.isArray(type) && type.length === 2 && type.includes('string') && type.includes('null'))) {
      known(s, STRING_KEYWORDS, where);
      const nullable = type !== 'string';
      let choices: (string | null)[] | null = null;
      if (s.enum !== undefined) {
        if (!Array.isArray(s.enum) || !s.enum.every((v) => typeof v === 'string' || (nullable && v === null))) {
          throw new Error(`schema-form: ${where}'s enum isn't of strings`);
        }
        choices = s.enum as (string | null)[];
      }
      const fallback = s.default === undefined || s.default === null ? null : String(s.default);
      return { kind: 'string', ...common, nullable, choices, format: typeof s.format === 'string' ? s.format : null, fallback };
    }
    if (type === 'integer') {
      known(s, INTEGER_KEYWORDS, where);
      return { kind: 'integer', ...common, fallback: typeof s.default === 'number' ? s.default : null };
    }
    if (type === 'array') {
      known(s, ARRAY_KEYWORDS, where);
      if (!isSchema(s.items)) throw new Error(`schema-form: ${where}'s items isn't a schema`);
      const items = resolve(s.items, `${where}/0`);
      const maxItems = typeof s.maxItems === 'number' ? s.maxItems : null;
      if (items.type === 'string') {
        const item = node(items, `${where}/0`, path);
        if (item.kind !== 'string' || item.nullable || item.choices !== null) throw new Error(`schema-form: ${where}'s items aren't plain strings`);
        const fallback = Array.isArray(s.default) ? s.default.map(String) : [];
        return { kind: 'list', ...common, fallback };
      }
      const item = node(items, `${where}/0`, path);
      if (item.kind !== 'object') throw new Error(`schema-form: ${where}'s items are neither strings nor objects`);
      if (s.default !== undefined && !(Array.isArray(s.default) && s.default.length === 0)) {
        throw new Error(`schema-form: ${where}'s default isn't an empty list`);
      }
      return { kind: 'objects', ...common, item, maxItems };
    }
    throw new Error(`schema-form: ${where || '/'} has a shape the form doesn't know`);
  };

  return node(root, '', []);
}

/** The chosen alternative of `variant` at `pointer`, by the values. */
export function chosen(variant: VariantNode, pointer: string, values: Values): Alternative {
  const choice = values[`${pointer}/${variant.discriminator}`];
  return variant.alternatives.find((alt) => alt.value === choice) ?? (variant.alternatives[0] as Alternative);
}

/** The values of `node` at `pointer`: `old`'s where it has the pointer (and a variant's choice is
 * one of its alternatives), else the schema's `default`s and each variant's first alternative. */
function fill(node: Node, pointer: string, old: Values, out: Record<string, string>): void {
  switch (node.kind) {
    case 'object':
      for (const { key, node: member } of node.members) fill(member, `${pointer}/${key}`, old, out);
      return;
    case 'variant': {
      const at = `${pointer}/${node.discriminator}`;
      const alt = chosen(node, pointer, old);
      out[at] = alt.value;
      fill(alt.node, pointer, old, out);
      return;
    }
    case 'const':
      return;
    case 'string':
      out[pointer] = old[pointer] ?? node.fallback ?? '';
      return;
    case 'integer':
      out[pointer] = old[pointer] ?? (node.fallback === null ? '' : String(node.fallback));
      return;
    case 'list':
      out[pointer] = old[pointer] ?? node.fallback.join(' ');
      return;
    case 'objects': {
      const count = countAt(old, pointer);
      out[pointer] = String(count);
      for (let k = 0; k < count; k += 1) fill(node.item, `${pointer}/${k}`, old, out);
      return;
    }
  }
}

/** A new form's values: each member's `default`, each variant's first alternative; then
 * `overrides` (a variant's choice among them picks its alternative). */
export function initial(tree: Node, overrides: Values = {}): Values {
  const out: Record<string, string> = {};
  fill(tree, '', overrides, out);
  return out;
}

/** The values that show `doc` (a document the server answered). */
export function fromDocument(tree: Node, doc: Json): Values {
  const out: Record<string, string> = {};
  const walk = (node: Node, pointer: string, value: Json | undefined): void => {
    const object = typeof value === 'object' && value !== null && !Array.isArray(value) ? (value as { readonly [key: string]: Json }) : {};
    switch (node.kind) {
      case 'object':
        for (const { key, node: member } of node.members) walk(member, `${pointer}/${key}`, object[key]);
        return;
      case 'variant': {
        const choice = object[node.discriminator];
        const alt = node.alternatives.find((a) => a.value === choice) ?? (node.alternatives[0] as Alternative);
        out[`${pointer}/${node.discriminator}`] = alt.value;
        walk(alt.node, pointer, value);
        return;
      }
      case 'const':
        return;
      case 'string':
      case 'integer':
        out[pointer] = value === null || value === undefined ? '' : String(value);
        return;
      case 'list':
        out[pointer] = Array.isArray(value) ? value.map(String).join(' ') : '';
        return;
      case 'objects': {
        const items = Array.isArray(value) ? value : [];
        out[pointer] = String(items.length);
        items.forEach((item, k) => walk(node.item, `${pointer}/${k}`, item));
        return;
      }
    }
  };
  walk(tree, '', doc);
  return out;
}

/** A string list's text as its items: separated by white space or commas. */
export function splitList(text: string): string[] {
  return text.split(/[\s,]+/).filter((item) => item !== '');
}

/** The document the values make, every member present in the schema's order. An empty nullable
 * string is null; an integer's text that isn't one is sent as it is, for the server to refuse at
 * its pointer. */
export function toDocument(tree: Node, values: Values): Json {
  const walk = (node: Node, pointer: string): Json => {
    switch (node.kind) {
      case 'object': {
        const out: Record<string, Json> = {};
        for (const { key, node: member } of node.members) out[key] = walk(member, `${pointer}/${key}`);
        return out;
      }
      case 'variant':
        return walk(chosen(node, pointer, values).node, pointer);
      case 'const':
        return node.value;
      case 'string': {
        const text = values[pointer] ?? '';
        return node.nullable && text === '' ? null : text;
      }
      case 'integer': {
        const text = (values[pointer] ?? '').trim();
        return /^[+-]?\d{1,15}$/.test(text) ? Number(text) : text;
      }
      case 'list':
        return splitList(values[pointer] ?? '');
      case 'objects': {
        const count = countAt(values, pointer);
        return Array.from({ length: count }, (_, k) => walk(node.item, `${pointer}/${k}`));
      }
    }
  };
  return walk(tree, '');
}

/** The values after the variant whose discriminator is at `pointer` chooses `choice`: members
 * whose pointer the new alternative also has keep their values, the rest take its initial ones. */
export function switchVariant(tree: Node, values: Values, pointer: string, choice: string): Values {
  const out: Record<string, string> = {};
  fill(tree, '', { ...values, [pointer]: choice }, out);
  return out;
}

/** The values with the object list at `pointer` one item longer (at the end, initial). */
export function addItem(tree: Node, values: Values, pointer: string): Values {
  const count = countAt(values, pointer);
  const out: Record<string, string> = {};
  fill(tree, '', { ...values, [pointer]: String(count + 1) }, out);
  return out;
}

/** The values with item `index` of the object list at `pointer` removed, the later ones moved up. */
export function removeItem(tree: Node, values: Values, pointer: string, index: number): Values {
  const count = countAt(values, pointer);
  const moved: Record<string, string> = {};
  const prefix = `${pointer}/`;
  for (const [key, value] of Object.entries(values)) {
    if (!key.startsWith(prefix)) {
      moved[key] = value;
      continue;
    }
    const rest = key.slice(prefix.length);
    const slash = rest.indexOf('/');
    const k = Number.parseInt(slash < 0 ? rest : rest.slice(0, slash), 10);
    if (k === index) continue;
    moved[k > index ? `${prefix}${k - 1}${slash < 0 ? '' : rest.slice(slash)}` : key] = value;
  }
  moved[pointer] = String(Math.max(0, count - 1));
  const out: Record<string, string> = {};
  fill(tree, '', moved, out);
  return out;
}

/** A field: a control's pointer and its node (a variant's is its discriminator's). */
export interface Field {
  readonly pointer: string;
  readonly node: StringNode | IntegerNode | ListNode | ObjectListNode | VariantNode;
}

/** The fields the values show now, in the form's order. */
export function fields(tree: Node, values: Values): Field[] {
  const out: Field[] = [];
  const walk = (node: Node, pointer: string): void => {
    switch (node.kind) {
      case 'object':
        for (const { key, node: member } of node.members) walk(member, `${pointer}/${key}`);
        return;
      case 'variant':
        // The discriminator is the variant's field, where its const is among the members.
        for (const { key, node: member } of chosen(node, pointer, values).node.members) {
          if (key === node.discriminator) out.push({ pointer: `${pointer}/${key}`, node });
          else walk(member, `${pointer}/${key}`);
        }
        return;
      case 'const':
        return;
      case 'objects': {
        out.push({ pointer, node });
        const count = countAt(values, pointer);
        for (let k = 0; k < count; k += 1) walk(node.item, `${pointer}/${k}`);
        return;
      }
      default:
        out.push({ pointer, node });
    }
  };
  walk(tree, '');
  return out;
}

/** Whether `pointer` names a field of the tree, in any alternative and at any list index. */
function isField(tree: Node, pointer: string): boolean {
  if (pointer === '') return false;
  const segments = pointer.slice(1).split('/');
  const at = (node: Node, k: number): boolean => {
    const segment = segments[k];
    if (segment === undefined) return node.kind !== 'object' && node.kind !== 'const' && node.kind !== 'variant';
    switch (node.kind) {
      case 'object': {
        const member = node.members.find((m) => m.key === segment);
        return member !== undefined && at(member.node, k + 1);
      }
      case 'variant':
        if (segment === node.discriminator) return k + 1 === segments.length;
        return node.alternatives.some((alt) => at(alt.node, k));
      case 'objects':
        return /^(?:0|[1-9]\d*)$/.test(segment) && at(node.item, k + 1);
      default:
        return false;
    }
  };
  if (!pointer.startsWith('/')) return false;
  return at(tree, 0);
}

/** The field whose pointer equals `pointer`, else its nearest ancestor that is one, else null:
 * where a server's error about `pointer` shows. */
export function fieldFor(tree: Node, pointer: string): string | null {
  for (let p = pointer; p !== ''; p = p.slice(0, p.lastIndexOf('/'))) {
    if (isField(tree, p)) return p;
    if (!p.includes('/')) break;
  }
  return null;
}

/** A pointer's label path: its members joined by `.`, list indices left out. */
export function pathOf(pointer: string): string {
  return pointer
    .split('/')
    .filter((segment) => segment !== '' && !/^\d+$/.test(segment))
    .join('.');
}

/** An error's words shown beside the label of the field they are about: without the field's
 * `pointer` in front, which the server gives a caller of the API. */
export function withoutPointer(detail: string, pointer: string): string {
  return pointer !== '' && detail.startsWith(`${pointer} `) ? detail.slice(pointer.length + 1) : detail;
}

/** A pointer as its fields' ids show it: without its leading `/`, `/` as `.`. */
export function idPath(pointer: string): string {
  return pointer.slice(1).replaceAll('/', '.');
}

/** The test id and the DOM id of the field at `pointer`: `admin-field-` and its `idPath`. */
export function fieldId(pointer: string): string {
  return `admin-field-${idPath(pointer)}`;
}

/** Whether the field at `pointer` holds a pin (`…sha256`: a host key's, a certificate's): a code
 * its field shows monospaced and whole (`.admin-pin`). */
export function isPin(pointer: string): boolean {
  return /sha256$/.test(pointer);
}

/** Every label path the tree's rendering asks the catalogue for: each field and nested object, a
 * variant's choices (`path.value`), an enum's (`path.value`, `path.null`), an object list's item
 * (`path.item`). */
export function labelPaths(tree: Node): string[] {
  const out = new Set<string>();
  const walk = (node: Node, nested: boolean): void => {
    switch (node.kind) {
      case 'object':
        if (nested && node.path !== '') out.add(node.path);
        for (const { node: member } of node.members) walk(member, true);
        return;
      case 'variant': {
        const at = node.path === '' ? node.discriminator : `${node.path}.${node.discriminator}`;
        if (node.path !== '') out.add(node.path);
        out.add(at);
        for (const alt of node.alternatives) {
          out.add(`${at}.${alt.value}`);
          for (const { key, node: member } of alt.node.members) if (key !== node.discriminator) walk(member, true);
        }
        return;
      }
      case 'const':
        return;
      case 'string':
        out.add(node.path);
        for (const choice of node.choices ?? []) out.add(`${node.path}.${choice ?? 'null'}`);
        return;
      case 'objects':
        out.add(node.path);
        out.add(`${node.path}.item`);
        walk(node.item, false);
        return;
      default:
        out.add(node.path);
    }
  };
  walk(tree, false);
  return [...out];
}

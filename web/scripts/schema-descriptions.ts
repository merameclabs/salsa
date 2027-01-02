// @salsa/api's schema constants (`TargetSettingsSchema`, `PreferencesSchema`: api.ts, generated)
// carry every member's `description`, which is the API reference's text. The app reads the
// schemas' rules (a type, an enum, a pattern, a default: the settings form of
// app/src/admin/schema-form.ts, the preferences' defaults) and shows none of the descriptions: a
// field's help is the catalogue's (`target.field.<path>.help`). They were 12 kB of the entry's
// chunk, 3.7 kB gzipped, so the app's build leaves them out. The package
// itself keeps them, for an embedder's forms and tools: this is the app's bundle only.
//
// `TargetSettingsSchema` also carries the rules of each value that only the server applies: a
// string's `pattern` and lengths, a number's range, a list's `minItems` and `uniqueItems`, `not`,
// `writeOnly`. The settings form, the constant's one reader, takes each as a keyword it knows and
// reads none of them (schema-form.ts builds its tree from the types, the members, the enums, the
// defaults and `maxItems`), and what the server refuses it says in its own words. They go too
// (`FORM_SKIPS`): 0.3 kB of app_js_kb, gzipped. `PreferencesSchema` keeps its rules: the app
// reads a pattern of it (workspace/chord.ts).
//
// Two more of its keywords the form only checks: every object is closed (`additionalProperties:
// false`) and every member is `required` or has a default, or the form refuses the schema. The build
// checks that itself, with the form's own model on the whole schema (`checked`, which
// vite.app.config.ts gives as schema-form.ts's `build`), and then leaves both out; the bundle's
// model, told so (`__SALSA_SCHEMA_CHECKED__`), doesn't look for them. 0.2 kB more.

import path from 'node:path';
import type { Plugin } from 'vite';

/** The keywords whose value is a schema, a list of schemas, or schemas by name. */
const ONE = new Set(['items', 'not', 'additionalProperties', 'contains', 'propertyNames', 'if', 'then', 'else']);
const LIST = new Set(['oneOf', 'anyOf', 'allOf', 'prefixItems']);
const NAMED = new Set(['properties', '$defs', 'patternProperties', 'dependentSchemas']);

function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

/** The keywords of `TargetSettingsSchema` that its form knows and doesn't read. */
export const FORM_SKIPS: ReadonlySet<string> = new Set(['pattern', 'minLength', 'maxLength', 'minimum', 'maximum', 'minItems', 'uniqueItems', 'not', 'writeOnly']);

/** The JSON Schema `schema` without the keywords `goes` names, and its subschemas without
 * theirs. Only a schema's own keyword goes: a property of that name stays, and so does anything
 * inside a value (`default`, `const`, `enum`) or under a keyword that isn't listed above. */
function without(schema: unknown, goes: (keyword: string, value: unknown) => boolean): unknown {
  if (!isObject(schema)) return schema;
  const out: Record<string, unknown> = {};
  for (const [keyword, value] of Object.entries(schema)) {
    if (goes(keyword, value)) continue;
    if (ONE.has(keyword)) out[keyword] = without(value, goes);
    else if (LIST.has(keyword) && Array.isArray(value)) out[keyword] = value.map((s) => without(s, goes));
    else if (NAMED.has(keyword) && isObject(value)) {
      out[keyword] = Object.fromEntries(Object.entries(value).map(([name, s]) => [name, without(s, goes)]));
    } else out[keyword] = value;
  }
  return out;
}

/**
 * The JSON Schema `schema` without its `description` annotations, and its subschemas'. Only a
 * schema's own keyword goes: a property named `description` stays, and so does anything inside a
 * value (`default`, `const`, `enum`) or under a keyword that isn't listed above.
 */
export function withoutDescriptions(schema: unknown): unknown {
  return without(schema, (keyword, value) => keyword === 'description' && typeof value === 'string');
}

/** The JSON Schema `schema` without the rules its form doesn't read (`FORM_SKIPS`), and its
 * subschemas without theirs. */
export function withoutFormSkips(schema: unknown): unknown {
  return without(schema, (keyword) => FORM_SKIPS.has(keyword));
}

/** The JSON Schema `schema` without what its form only checks: `required`, and an
 * `additionalProperties` that closes an object. For a schema the form's model has built. */
export function withoutFormChecks(schema: unknown): unknown {
  return without(schema, (keyword, value) => (keyword === 'required' && Array.isArray(value)) || (keyword === 'additionalProperties' && value === false));
}

const CONSTANT = /^export const (\w+Schema) = (.+) as const;$/gm;

/**
 * api.ts with each schema constant (`export const NameSchema = {…} as const;`, one line, JSON)
 * written again without its descriptions (and `TargetSettingsSchema` without the rules its form
 * doesn't read; with `checked`, which throws on a settings schema the form can't draw, without
 * what the form only checks too). Throws when the module has no such line, or one that
 * isn't JSON: a generator that writes them differently must be looked at, not bundled whole again.
 */
export function apiWithoutDescriptions(code: string, checked: ((settings: Record<string, unknown>) => void) | null = null): string {
  let found = 0;
  const out = code.replace(CONSTANT, (_line, name: string, json: string) => {
    found += 1;
    let schema: unknown;
    try {
      schema = JSON.parse(json);
    } catch (e) {
      throw new Error(`@salsa/api's ${name} isn't JSON on one line (web/scripts/schema-descriptions.ts): ${String(e)}`);
    }
    const plain = withoutDescriptions(schema);
    if (name !== 'TargetSettingsSchema') return `export const ${name} = ${JSON.stringify(plain)} as const;`;
    // Checked whole, as the form's model checks it, before what it only checks goes.
    checked?.(plain as Record<string, unknown>);
    const read = withoutFormSkips(plain);
    return `export const ${name} = ${JSON.stringify(checked === null ? read : withoutFormChecks(read))} as const;`;
  });
  if (found === 0) throw new Error("@salsa/api's api.ts holds no schema constant (web/scripts/schema-descriptions.ts)");
  return out;
}

/** The Vite plugin: applies `apiWithoutDescriptions` to @salsa/api's generated module. A build
 * that never loaded that module fails: the app's entry imports it, so it has moved, and the
 * descriptions would be back in the bundle with nothing said. */
export function apiSchemasWithoutDescriptions(checked: ((settings: Record<string, unknown>) => void) | null = null): Plugin {
  let applied = false;
  return {
    name: 'salsa-api-schemas-without-descriptions',
    enforce: 'pre',
    buildStart() {
      applied = false;
    },
    transform(code, id) {
      if (!id.split('?')[0]!.endsWith(`${path.sep}packages${path.sep}api${path.sep}src${path.sep}api.ts`)) return null;
      applied = true;
      return { code: apiWithoutDescriptions(code, checked), map: null };
    },
    generateBundle() {
      if (!applied) this.error("the build loaded no packages/api/src/api.ts: where are @salsa/api's schema constants now? (web/scripts/schema-descriptions.ts)");
    },
  };
}

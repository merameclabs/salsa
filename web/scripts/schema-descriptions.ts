// @salsa/api's schema constants (`TargetSettingsSchema`, `PreferencesSchema`: api.ts, generated)
// carry every member's `description`, which is the API reference's text. The app reads the
// schemas' rules (a type, an enum, a pattern, a default: the settings form of
// app/src/admin/schema-form.ts, the preferences' defaults) and shows none of the descriptions: a
// field's help is the catalogue's (`target.field.<path>.help`). They were 12 kB of the entry's
// chunk, 3.7 kB gzipped, so the app's build leaves them out. The package
// itself keeps them, for an embedder's forms and tools: this is the app's bundle only.

import path from 'node:path';
import type { Plugin } from 'vite';

/** The keywords whose value is a schema, a list of schemas, or schemas by name. */
const ONE = new Set(['items', 'not', 'additionalProperties', 'contains', 'propertyNames', 'if', 'then', 'else']);
const LIST = new Set(['oneOf', 'anyOf', 'allOf', 'prefixItems']);
const NAMED = new Set(['properties', '$defs', 'patternProperties', 'dependentSchemas']);

function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

/**
 * The JSON Schema `schema` without its `description` annotations, and its subschemas'. Only a
 * schema's own keyword goes: a property named `description` stays, and so does anything inside a
 * value (`default`, `const`, `enum`) or under a keyword that isn't listed above.
 */
export function withoutDescriptions(schema: unknown): unknown {
  if (!isObject(schema)) return schema;
  const out: Record<string, unknown> = {};
  for (const [keyword, value] of Object.entries(schema)) {
    if (keyword === 'description' && typeof value === 'string') continue;
    if (ONE.has(keyword)) out[keyword] = withoutDescriptions(value);
    else if (LIST.has(keyword) && Array.isArray(value)) out[keyword] = value.map(withoutDescriptions);
    else if (NAMED.has(keyword) && isObject(value)) {
      out[keyword] = Object.fromEntries(Object.entries(value).map(([name, s]) => [name, withoutDescriptions(s)]));
    } else out[keyword] = value;
  }
  return out;
}

const CONSTANT = /^export const (\w+Schema) = (.+) as const;$/gm;

/**
 * api.ts with each schema constant (`export const NameSchema = {…} as const;`, one line, JSON)
 * written again without its descriptions. Throws when the module has no such line, or one that
 * isn't JSON: a generator that writes them differently must be looked at, not bundled whole again.
 */
export function apiWithoutDescriptions(code: string): string {
  let found = 0;
  const out = code.replace(CONSTANT, (_line, name: string, json: string) => {
    found += 1;
    let schema: unknown;
    try {
      schema = JSON.parse(json);
    } catch (e) {
      throw new Error(`@salsa/api's ${name} isn't JSON on one line (web/scripts/schema-descriptions.ts): ${String(e)}`);
    }
    return `export const ${name} = ${JSON.stringify(withoutDescriptions(schema))} as const;`;
  });
  if (found === 0) throw new Error("@salsa/api's api.ts holds no schema constant (web/scripts/schema-descriptions.ts)");
  return out;
}

/** The Vite plugin: applies `apiWithoutDescriptions` to @salsa/api's generated module. A build
 * that never loaded that module fails: the app's entry imports it, so it has moved, and the
 * descriptions would be back in the bundle with nothing said. */
export function apiSchemasWithoutDescriptions(): Plugin {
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
      return { code: apiWithoutDescriptions(code), map: null };
    },
    generateBundle() {
      if (!applied) this.error("the build loaded no packages/api/src/api.ts: where are @salsa/api's schema constants now? (web/scripts/schema-descriptions.ts)");
    },
  };
}

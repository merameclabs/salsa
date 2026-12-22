// The app's build of @salsa/api's schema constants (schema-descriptions.ts).

import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { test } from 'node:test';

import { build } from '../app/src/admin/schema-form.ts';
import { PreferencesSchema, TargetSettingsSchema } from '../packages/api/src/api.ts';
import { apiSchemasWithoutDescriptions, apiWithoutDescriptions, withoutDescriptions } from './schema-descriptions.ts';

test('a schema loses its descriptions, and its subschemas theirs, wherever a schema can be', () => {
  const schema = {
    $id: 'urn:x',
    type: 'object',
    description: 'The whole.',
    properties: {
      name: { type: 'string', description: 'Its name.' },
      list: { type: 'array', description: 'A list.', items: { type: 'string', description: 'One.' } },
      either: { description: 'Either.', oneOf: [{ const: 'a', description: 'A.' }, { $ref: '#/$defs/B', description: 'B here.' }] },
      open: { type: 'object', additionalProperties: { type: 'integer', description: 'Any.' } },
    },
    $defs: { B: { type: 'string', description: 'B.', not: { const: '', description: 'Not empty.' } } },
  };
  assert.deepEqual(withoutDescriptions(schema), {
    $id: 'urn:x',
    type: 'object',
    properties: {
      name: { type: 'string' },
      list: { type: 'array', items: { type: 'string' } },
      either: { oneOf: [{ const: 'a' }, { $ref: '#/$defs/B' }] },
      open: { type: 'object', additionalProperties: { type: 'integer' } },
    },
    $defs: { B: { type: 'string', not: { const: '' } } },
  });
});

test('a property named description stays, and so does a value that holds one', () => {
  const schema = {
    type: 'object',
    required: ['description'],
    properties: { description: { type: 'string', description: 'What it does.', maxLength: 280 } },
    default: { description: 'a value, not a schema' },
    enum: [{ description: 'nor this' }],
    additionalProperties: false,
  };
  assert.deepEqual(withoutDescriptions(schema), {
    type: 'object',
    required: ['description'],
    properties: { description: { type: 'string', maxLength: 280 } },
    default: { description: 'a value, not a schema' },
    enum: [{ description: 'nor this' }],
    additionalProperties: false,
  });
});

test("the module's schema constants are written again, and nothing else is touched", () => {
  const code = [
    '/** A thing. */',
    'export interface Thing { readonly description: string }',
    'export const ThingSchema = {"type": "object", "description": "A thing.", "properties": {"a": {"type": "string", "description": "As it is: `x`, \\"y\\" and ${z}."}}} as const;',
    'export const OPERATIONS = { thing: { description: "kept" } } as const;',
  ].join('\n');
  assert.equal(
    apiWithoutDescriptions(code),
    [
      '/** A thing. */',
      'export interface Thing { readonly description: string }',
      'export const ThingSchema = {"type":"object","properties":{"a":{"type":"string"}}} as const;',
      'export const OPERATIONS = { thing: { description: "kept" } } as const;',
    ].join('\n'),
  );
});

test('a module with no schema constant, or one that is not JSON, is refused', () => {
  assert.throws(() => apiWithoutDescriptions('export const OPERATIONS = {} as const;'), /holds no schema constant/);
  assert.throws(() => apiWithoutDescriptions("export const ThingSchema = {type: 'object'} as const;"), /ThingSchema isn't JSON on one line/);
});

test("@salsa/api's own module: every constant is found, none keeps a description, and each is otherwise the same", () => {
  const file = path.join(import.meta.dirname, '..', 'packages', 'api', 'src', 'api.ts');
  const code = readFileSync(file, 'utf8');
  const out = apiWithoutDescriptions(code);
  const constants = (text: string) => new Map([...text.matchAll(/^export const (\w+Schema) = (.+) as const;$/gm)].map((m) => [m[1]!, JSON.parse(m[2]!) as unknown]));
  const before = constants(code);
  const after = constants(out);
  assert.equal(before.size, [...code.matchAll(/^export const \w+Schema\b/gm)].length);
  assert.ok(before.has('TargetSettingsSchema') && before.has('PreferencesSchema'));
  assert.deepEqual([...after.keys()], [...before.keys()]);
  const described = (value: unknown, inProperties = false): boolean =>
    typeof value === 'object' && value !== null
      && Object.entries(value).some(([k, v]) => (!inProperties && k === 'description' && typeof v === 'string') || described(v, !Array.isArray(value) && !inProperties && k === 'properties'));
  assert.equal(described(before.get('TargetSettingsSchema')), true);
  for (const [name, schema] of after) {
    assert.equal(described(schema), false, `${name} keeps a description`);
    assert.deepEqual(schema, withoutDescriptions(before.get(name)), name);
  }
  // What the app reads of them is as it was: the form's tree (a node carries no description: a
  // field's help is the catalogue's), and the preferences' rules.
  assert.deepEqual(build(after.get('TargetSettingsSchema') as Parameters<typeof build>[0]), build(TargetSettingsSchema));
  const prefs = after.get('PreferencesSchema') as typeof PreferencesSchema;
  for (const member of ['escape_chord', 'keyboard_layout', 'cmd_as_ctrl', 'muted', 'screen_reader', 'recent_targets', 'notify', 'palette_key', 'input_takes_over'] as const) {
    const { description: _, ...rules } = PreferencesSchema.properties[member] as Record<string, unknown>;
    assert.deepEqual(prefs.properties[member], rules, member);
  }
  // Outside the constants' lines the module is untouched.
  const rest = (text: string) => text.replace(/^export const \w+Schema = .+ as const;$/gm, '');
  assert.equal(rest(out), rest(code));
});

test("the plugin writes @salsa/api's module alone, and fails a build that never loaded it", () => {
  type Hooks = {
    buildStart(): void;
    transform(code: string, id: string): { code: string } | null;
    generateBundle(this: { error(message: string): never }): void;
  };
  const plugin = apiSchemasWithoutDescriptions() as unknown as Hooks;
  const build = { error: (message: string): never => { throw new Error(message); } };
  const code = 'export const ThingSchema = {"type": "string", "description": "A thing."} as const;';
  plugin.buildStart();
  assert.equal(plugin.transform(code, '/repo/web/app/src/api.ts'), null);
  assert.equal(plugin.transform(code, '/repo/web/packages/api/src/api.test.ts'), null);
  assert.throws(() => plugin.generateBundle.call(build), /loaded no packages\/api\/src\/api\.ts/);
  assert.deepEqual(plugin.transform(code, '/repo/web/packages/api/src/api.ts?v=1'), { code: 'export const ThingSchema = {"type":"string"} as const;', map: null });
  plugin.generateBundle.call(build);
  // The next build of the same plugin starts again.
  plugin.buildStart();
  assert.throws(() => plugin.generateBundle.call(build), /loaded no/);
});

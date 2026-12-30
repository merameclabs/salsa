// `t(key, params)`: a message of the catalogue, with its placeholders
// filled. A plural takes `count` and chooses its form by `Intl.PluralRules('en')`. A placeholder
// without its param throws outside a production build (in tests), and shows as `{name}` in one.
//
// The app's build splits the catalogue (web/scripts/catalogue-split.ts): `en` holds the entry's
// words, and each lazily loaded view's are added to it as its chunk loads, before any of its
// modules runs. A key not there yet is a fault of the split: it throws outside a production
// build, and shows as the key, with an error on the console, in one. In the build most keys are
// numbers, `t(12)`, and most of those take their params by position, one as itself (`t(12, name)`
// for `Removed {0}.`) and several as a list: catalogue-split.ts says which.

import { en } from './en.ts';

export type Catalogue = typeof en;
export type MessageKey = keyof Catalogue;
export type Params = Readonly<Record<string, string | number>>;

const plurals = new Intl.PluralRules('en');
/** A placeholder: a param's name, or in the app's build its place among a call's (`{0}`). */
const PLACEHOLDER = /\{([a-z][a-z0-9_]*|\d+)\}/g;

/** Whether a missing param throws: everywhere but a production build. */
const strict = !(import.meta.env?.PROD ?? false);

/** Whether `key` names a message: for codes from the server, which may be new. */
export function has(key: string): key is MessageKey {
  return Object.hasOwn(en, key);
}

/** The catalogue's words for a code from the server, `PREFIX.CODE`, else `PREFIX.other` with
 * `{code}`: a code may be new to the catalogue. */
export function codeText(prefix: 'error' | 'sign-in.error' | 'agent.failure', code: string): string {
  const key = `${prefix}.${code}`;
  return has(key) ? t(key) : t(`${prefix}.other` as const, { code });
}

export function t(key: MessageKey, params: Params = {}): string {
  // By name, as the source gives them, or by position, as the build may: a list, or the one alone.
  const given: Readonly<Record<string, string | number | undefined>> = typeof params === 'object' ? params : ([params] as never);
  const value: string | { readonly one: string; readonly other: string } | undefined = en[key];
  let text: string;
  if (value === undefined) {
    if (strict) throw new Error(`the message ${key} isn't loaded`);
    console.error(`the message ${key} isn't loaded`);
    return key;
  } else if (typeof value === 'string') {
    text = value;
  } else {
    const count = given['count'] ?? given[0];
    if (typeof count !== 'number') {
      if (strict) throw new Error(`the message ${key} is a plural: it needs a count`);
      text = value.other;
    } else {
      text = plurals.select(count) === 'one' ? value.one : value.other;
    }
  }
  return text.replace(PLACEHOLDER, (whole, name: string) => {
    const param = given[name];
    if (param === undefined) {
      if (strict) throw new Error(`the message ${key} needs the param ${name}`);
      return whole;
    }
    return String(param);
  });
}

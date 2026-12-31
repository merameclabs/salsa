// The checklist on home, with no DOM: which of its three items
// are done, from the server's answers to `admin_target_list?limit=1`, `admin_provider_list` and
// `admin_role_list`, and whether it shows. It is the app's, and needs no operation of its own.

import type { Me, Role } from '@salsa/api';

/** The checklist's items, in order: the first two end with an agent at work. */
export const ITEMS = ['target', 'provider', 'people'] as const;
export type Item = (typeof ITEMS)[number];

/** The browser's key that hides the checklist (`1`). */
export const HIDDEN_KEY = 'salsa.checklist.hidden';

/** What the checklist reads. */
export interface Answers {
  readonly targets: { readonly items: readonly unknown[] };
  readonly providers: { readonly items: readonly unknown[] };
  readonly roles: { readonly items: readonly Role[] };
}

/** Each item, done or not: a target exists; a model provider is set up; and some role that
 * isn't an admin's is granted to an email and admits a target. */
export function itemsDone(answers: Answers): Readonly<Record<Item, boolean>> {
  return {
    target: answers.targets.items.length > 0,
    provider: answers.providers.items.length > 0,
    people: answers.roles.items.some((role) => !role.admin && role.emails.length > 0 && role.targets.length > 0),
  };
}

/** Whether the checklist is for `me` at all: an admin who signed in, on a browser that didn't hide it. */
export function forMe(me: Pick<Me, 'admin' | 'kind'>, hidden: string | null): boolean {
  return me.admin && me.kind === 'user' && hidden !== '1';
}

/** Whether it shows, once read: while an item is open. */
export function open(done: Readonly<Record<Item, boolean>>): boolean {
  return ITEMS.some((item) => !done[item]);
}

// The app's API client: every call the app makes goes through it, to
// `/api/v1` on the page's origin with the sign-in cookie. Every page of a list, and an error's
// words, for people.

import { type Api, ApiError, createApi, type FieldError } from '@salsa/api';

import type { ApiLeftOut } from './api-left-out.ts';
import { codeText, t } from './messages/index.ts';
import { withStepUp } from './step-up.ts';

/** The API, less the methods the app's build leaves out (api-left-out.ts), as it is: a call the
 * server refuses for a step-up fails, and its caller asks for the step-up itself, or doesn't
 * (step-up.ts); one that says the browser is signed out tells no one but its caller. */
export const apiUnasked: Omit<Api, ApiLeftOut> = createApi();

let signedOutThen: () => void = () => {};

/** The shell's answer to a call that finds the browser signed out: sign-in, in place of the page. */
export function onSignedOut(then: () => void): void {
  signedOutThen = then;
}

/** The API: an admin's risky change, and their seeing someone else's screen, asks for a step-up
 * when the server wants one (step-up.ts), and a call that finds the browser signed out tells the
 * shell, so that no view has to (its caller has the failure too, on a page that goes). */
export const api: Omit<Api, ApiLeftOut> = withStepUp(apiUnasked, (e) => {
  if (signedOut(e)) signedOutThen();
});

/** Which page of a list to read: up to 200 of it, after `cursor`. */
type PageQuery = { readonly limit: number; readonly cursor?: string };

/** Every page of a list, following `next_cursor`. */
export async function allPages<T>(page: (query: PageQuery) => Promise<{ readonly items: readonly T[]; readonly next_cursor: string | null }>): Promise<T[]> {
  const items: T[] = [];
  let query: PageQuery = { limit: 200 };
  for (;;) {
    const answer = await page(query);
    items.push(...answer.items);
    if (answer.next_cursor === null) return items;
    query = { limit: 200, cursor: answer.next_cursor };
  }
}

/** Whether `e` says the browser is signed out. */
export function signedOut(e: unknown): boolean {
  return e instanceof ApiError && e.status === 401;
}

/** Whether `e` says there is no such thing (or none the caller may use). */
export function notFound(e: unknown): boolean {
  return e instanceof ApiError && e.status === 404;
}

/** Whether `e` is the API's answer with `status` and `code`. */
export function isCode(e: unknown, status: number, code?: string): e is ApiError {
  return e instanceof ApiError && e.status === status && (code === undefined || e.code === code);
}

/** A failed call's field errors, if it has any. */
export function fieldErrors(e: unknown): readonly FieldError[] {
  return e instanceof ApiError && e.errors !== null ? e.errors : [];
}

/** What a failed call says to a person: the catalogue's words for its code. */
export function messageOf(e: unknown): string {
  if (!(e instanceof ApiError)) return t('error.network');
  return codeText('error', e.code);
}

/** What a refused change says to a person: the server's own words when it is about who asks (403
 * `forbidden`: a sysadmin's change of a role that makes a kind of admin, which they name), else
 * `messageOf`'s. */
export function refusalOf(e: unknown): string {
  return isCode(e, 403, 'forbidden') ? e.detail : messageOf(e);
}

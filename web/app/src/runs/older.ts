// A page of a person's older ended runs, for the Runs view. A cursor that the server refuses (one
// from before an update: it had them in another order) is no fault of the person's: the list is
// read again from its start, once, as far as the first run the page hasn't.

import { ApiError, type Run } from '@salsa/api';

export interface Page {
  readonly items: readonly Run[];
  readonly next_cursor: string | null;
}
export type List = (query: { ended: true; cursor?: string; limit?: number }) => Promise<Page>;

/** The most runs the server gives in one page. */
const WHOLE = 200;

const cursorRefused = (e: unknown): boolean => e instanceof ApiError && e.status === 400 && (e.errors ?? []).some((f) => f.name === 'cursor');

/** The page of older runs after `cursor`, `had` being the ids the view has. */
export async function olderPage(list: List, cursor: string, had: ReadonlySet<string>): Promise<Page> {
  try {
    return await list({ ended: true, cursor });
  } catch (e) {
    if (!cursorRefused(e)) throw e;
  }
  const items: Run[] = [];
  let next: string | null = null;
  do {
    const page: Page = await list({ ended: true, limit: WHOLE, ...(next === null ? {} : { cursor: next }) });
    items.push(...page.items);
    next = page.next_cursor;
  } while (next !== null && items.every((r) => had.has(r.id)));
  return { items, next_cursor: next };
}

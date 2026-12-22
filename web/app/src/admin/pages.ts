// What the admin's pages read: a list a page at a time, its first page
// for a query and then Show more's page after the last shown, with no read of the whole list
// (`usePages`: Users, Roles, Connections, the audit log), or what a page reads whole (`useRead`).

import { useContext, useRef, useState } from 'preact/hooks';

import { messageOf, signedOut } from '../api.ts';
import { User } from '../views/user.ts';

/** What a page reads whole (its lists, a node's operations): `T`'s fields once read. */
export type Read<T> = { readonly state: 'loading' } | { readonly state: 'error'; readonly message: string } | ({ readonly state: 'ready' } & T);

/** What a page reads whole through `read`: `load()` reads it (again). A read that a later one
 * overtook is dropped; a failed one signs out, or is the page's error while nothing shows (when it
 * shows, it stays as it was). */
export function useRead<T extends object>(read: () => Promise<T>) {
  const { signedOut: onSignedOut } = useContext(User);
  const [shown, set] = useState<Read<T>>({ state: 'loading' });
  const asked = useRef(0);
  const load = () => {
    const seq = ++asked.current;
    read().then(
      (value) => {
        if (seq === asked.current) set({ state: 'ready', ...value });
      },
      (e: unknown) => {
        if (seq !== asked.current) return;
        if (signedOut(e)) onSignedOut();
        else set((now) => (now.state === 'ready' ? now : { state: 'error', message: messageOf(e) }));
      },
    );
  };
  return [shown, set, load] as const;
}

export type Pages<T, Q> =
  | { readonly state: 'loading' }
  | { readonly state: 'error'; readonly message: string }
  | { readonly state: 'ready'; readonly q: Q; readonly items: readonly T[]; readonly next: string | null };

/** `list`, read through `read` (for the query `q`, the page after `after`'s cursor, or the first): `load(q)`
 * reads the first page for `q`, and `more()` the next page, `busy` meanwhile. A read that a later
 * `load` overtook is dropped; a failed one signs out, or is the list's error, as `failed` makes any
 * other failure on the list's page. A page that reads the list its own way too (Connections, as
 * far as it shows) counts its read in `asked`, passes `failed(seq)` its failure, and `set`s it. */
export function usePages<T, Q = string>(read: (q: Q, after: { readonly cursor?: string }) => Promise<{ readonly items: readonly T[]; readonly next_cursor: string | null }>) {
  const { signedOut: onSignedOut } = useContext(User);
  const [list, setList] = useState<Pages<T, Q>>({ state: 'loading' });
  const [busy, setBusy] = useState(false);
  const asked = useRef(0);
  const failed = (seq: number) => (e: unknown) => {
    if (seq !== asked.current) return;
    if (signedOut(e)) onSignedOut();
    else setList({ state: 'error', message: messageOf(e) });
  };
  const load = (q: Q) => {
    const seq = ++asked.current;
    read(q, {}).then((page) => {
      if (seq === asked.current) setList({ state: 'ready', q, items: page.items, next: page.next_cursor });
    }, failed(seq));
  };
  const more = () => {
    if (list.state !== 'ready' || list.next === null) return;
    const seq = asked.current;
    const shown = list;
    setBusy(true);
    read(shown.q, { cursor: list.next }).then(
      (page) => {
        setBusy(false);
        if (seq === asked.current) setList({ ...shown, items: [...shown.items, ...page.items], next: page.next_cursor });
      },
      (e: unknown) => {
        setBusy(false);
        failed(seq)(e);
      },
    );
  };
  return { list, set: setList, busy, load, more, failed, asked };
}

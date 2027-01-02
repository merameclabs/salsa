// A view's module in a chunk of its own, imported on first use (`lazy`), and drawn once it is there
// (`Chunk`): Loading while it loads, and the error with Retry when the import failed. The shell's
// views use it, and home its task box.
//
// A module already there is drawn in the first render, with no Loading between; one not yet there
// is asked for as the view is placed, not a frame later.

import { ApiError } from '@salsa/api';
import type { ComponentChildren } from 'preact';
import { useCallback, useLayoutEffect, useRef, useState } from 'preact/hooks';

import { apiUnasked } from '../api.ts';
import { keepAcross } from '../kept.ts';
import { t } from '../messages/index.ts';
import { ErrorState, Loading } from './states.tsx';

/** A view's module, imported on first use: `get()` imports it once, and again after a failure. */
export interface Lazy<M> {
  get(): Promise<M>;
  /** The import under way or done, if any. */
  readonly current: Promise<M> | null;
  /** The module, once imported. */
  readonly value: M | undefined;
}

export function lazy<M>(load: () => Promise<M>): Lazy<M> {
  let loading: Promise<M> | null = null;
  let value: M | undefined;
  return {
    get() {
      loading ??= load().then(
        (module) => {
          value = module;
          return module;
        },
        (e: unknown) => {
          loading = null;
          throw e;
        },
      );
      return loading;
    },
    get current() {
      return loading;
    },
    get value() {
      return value;
    },
  };
}

/** `chunk`'s module once loaded, the error to retry with, or null while it loads; and `load`,
 * which (re)starts it. A server that answers and has no such chunk is another version than this
 * page's (Salsa was updated under it): the error says so, and `load` then loads the page again. */
export function useLazy<M>(chunk: Lazy<M>): [{ readonly module: M } | { readonly error: string } | null, () => void] {
  const [loaded, setLoaded] = useState<{ readonly module: M } | { readonly error: string } | null>(() =>
    chunk.value === undefined ? null : { module: chunk.value },
  );
  const stale = useRef(false);
  const load = useCallback(() => {
    if (stale.current) {
      keepAcross();
      location.reload();
    }
    setLoaded(null);
    chunk.get().then(
      (module) => setLoaded({ module }),
      async () => {
        stale.current = await apiUnasked.me().then(
          () => true,
          (e: unknown) => e instanceof ApiError,
        );
        setLoaded({ error: t(stale.current ? 'error.updated' : 'error.network') });
      },
    );
  }, [chunk]);
  return [loaded, load];
}

/** A view's body from `chunk`, loaded once: loading, then the body, or the error with a Retry. */
export function Chunk<M>({ chunk, render }: { readonly chunk: Lazy<M>; readonly render: (module: M) => ComponentChildren }) {
  const [views, load] = useLazy(chunk);
  const module = chunk.value;
  useLayoutEffect(() => {
    if (chunk.value === undefined) load();
  }, [load]);
  if (module !== undefined) return <>{render(module)}</>;
  if (views !== null && 'error' in views) return <ErrorState message={views.error} onRetry={load} />;
  return <Loading />;
}

// The views' two chunks. Each chunk costs app_js_kb its
// imports and the context gzip starts again without, so the views are in as few as their audiences
// allow: what every person uses, the workspace too (person-views.ts), and what an admin or an
// auditor does with the gallery (admin/views.tsx).
export const personViews = lazy(() => import('../person-views.ts'));
export const adminViews = lazy(() => import('../admin/views.tsx'));
/** The Files panel of a session that moves files, and its cards: loaded once one is open. */
export const filesViews = lazy(() => import('../workspace/files.tsx'));
/** What the workspace uses of the session's client (@salsa/client and @salsa/elements, 78 kB
 * gzipped), in the client's chunk: the shell draws the workspace once it is there (its
 * `workspaceModule`), so the workspace reads it as `sessionClient.value`. */
export const sessionClient = lazy(() => import('../workspace/client.ts'));

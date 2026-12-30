// Folders of targets, with no DOM: a folder is its path (`floor-3/east`),
// folder names joined by `/`, at most 8 deep (the API's `TargetGroupChoice`). Home and
// Connections browse them by the URL's `folder`; the editor puts a target in one.

import type { MessageKey } from './messages/index.ts';

/** A folder's name: as a target's. */
const NAME = /^[a-z0-9][a-z0-9-]{0,62}$/;

/** The deepest a folder may be. */
export const MAX_DEPTH = 8;

/** The folder a path is in: `''` for a top folder (and for `''`). */
export function parentOf(path: string): string {
  const at = path.lastIndexOf('/');
  return at < 0 ? '' : path.slice(0, at);
}

/** A folder's own name, its path's last. */
export function nameOf(path: string): string {
  return path.slice(path.lastIndexOf('/') + 1);
}

/** Each folder from the top down to `path`, by its path and its name: none for `''`. */
export function crumbs(path: string): { readonly path: string; readonly name: string }[] {
  if (path === '') return [];
  const names = path.split('/');
  return names.map((name, i) => ({ path: names.slice(0, i + 1).join('/'), name }));
}

/** `path` joined below `parent` (`''`: the top). */
export function joined(parent: string, name: string): string {
  return parent === '' ? name : `${parent}/${name}`;
}

/** What is wrong with `text` as a folder's path, in the person's words' key, or null when it is one
 * (trimmed, `/`s at its ends dropped: `pathOf`). */
export function pathProblem(text: string): Extract<MessageKey, `folder.path.${string}`> | null {
  const path = pathOf(text);
  if (path === '') return 'folder.path.empty';
  const names = path.split('/');
  if (names.length > MAX_DEPTH) return 'folder.path.deep';
  return names.every((name) => NAME.test(name)) ? null : 'folder.path.name';
}

/** A path as typed, as it is sent: trimmed, with no `/` at either end. */
export function pathOf(text: string): string {
  return text.trim().replace(/^\/+|\/+$/g, '');
}

/** What a folder the server refused to remove holds, at any depth, from its refusal's words
 * (`folder P holds N targets and M folders: …`, salsa-control's `Holds`); null when they say
 * otherwise. */
export function holdsOf(message: string): { readonly targets: number; readonly groups: number } | null {
  const found = / holds (\d+) targets? and (\d+) folders?/.exec(message);
  return found === null ? null : { targets: Number(found[1]), groups: Number(found[2]) };
}

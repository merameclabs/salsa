// Folders of targets on home and in Connections.
//
// - `FolderPath`: where the list is, a breadcrumb from All targets down to the folder browsed, each
//   folder above it a link; the folder itself is the current page's crumb, which takes the focus
//   when the person goes to a folder (`useFolderFocus`), so that a screen reader says where they are.
// - `HomeFolders`: home's folders, in the picker's slot `above`: the breadcrumb and the folders
//   directly in the one browsed that hold a target the person may use (`target_group_list`), a page
//   at a time with Show more folders. A person with no folder at all sees none of it: home looks
//   as it did before folders. While a search is typed the folders below aren't listed (the search
//   looks in them: home's source asks with `deep`).

import type { TargetGroup } from '@salsa/api';
import { useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks';

import { api, messageOf } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { Icon } from '../ds/icon.tsx';
import { folder as folderIcon } from '../ds/icons.ts';
import { crumbs, nameOf } from '../folders.ts';
import { t } from '../messages/index.ts';
import { go } from '../navigate.ts';

/** The id of the current folder's crumb, which takes the focus at a move to a folder. */
const HERE = 'app-folder-here';

/** Whether the next folder shown is one the person moved to from the page (a crumb, a folder's
 * link), whose crumb then takes the focus. Back and Forward focus the heading, as any route does. */
let moved = false;

/** Goes to `url`, a folder of the list, by a click on `e`'s link: the focus then goes to its crumb. A
 * click that opens a tab of its own is the browser's. */
export function toFolder(e: MouseEvent, url: string): void {
  if (e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
  e.preventDefault();
  moved = true;
  go(url, { focus: 'keep' });
}

/** Moves the focus to the folder's crumb once it is drawn after a `toFolder` (at the top, the crumbs
 * wait for the folders' first page: a person with none has none), or to the page's heading when
 * `ready` and none is drawn. */
export function useFolderFocus(ready: boolean): void {
  useLayoutEffect(() => {
    if (!moved) return;
    const here = document.getElementById(HERE);
    if (here === null && !ready) return;
    moved = false;
    (here ?? document.querySelector<HTMLElement>('main h1'))?.focus();
  });
}

/** Whether the folders show at `path`: in a folder, always; at the top, once its page lists one,
 * and while it is read when they showed already (a move up keeps the crumbs, and the focus on the
 * top's), so that a person with no folder never sees them. */
export function useFoldersShown(path: string, folders: { readonly state: string; readonly parent: string; readonly items?: readonly unknown[] }): boolean {
  const shown = useRef(false);
  const now = path !== '' || folders.state === 'error' || (folders.state === 'ready' && folders.parent === path ? (folders.items?.length ?? 0) > 0 : shown.current);
  shown.current = now;
  return now;
}

/** Show more's focus: `pressed(button, shown)` as it is pressed, with how many rows show; once the
 * last page is drawn (`last`: the button gone), the focus goes from it, when it had it, to the first
 * row it added, the rows' links being `links` (a selector). */
export function useMoreFocus(links: string, last: boolean, drawn: unknown): (button: string, shown: number) => void {
  const before = useRef<number | null>(null);
  useLayoutEffect(() => {
    if (before.current === null || !last) return;
    const all = document.querySelectorAll<HTMLElement>(links);
    (all[before.current] ?? all[all.length - 1])?.focus();
    before.current = null;
  }, [drawn]);
  return (button, shown) => {
    before.current = document.activeElement?.getAttribute('data-testid') === button ? shown : null;
  };
}

/** The breadcrumb to the folder `path` (`''`: the top), each folder above it a link to `link(path)`. */
export function FolderPath({ path, top, link, testId }: {
  readonly path: string;
  /** The top's words: All targets, or (the admin's) All connections. */
  readonly top: string;
  readonly link: (path: string) => string;
  readonly testId: string;
}) {
  const all = [{ path: '', name: top }, ...crumbs(path)];
  return (
    <nav class="folder-path" aria-label={t('folder.path.label')} data-testid={testId}>
      <ol>
        {all.map((crumb, i) =>
          i === all.length - 1 ? (
            <li key={crumb.path}>
              <span id={HERE} tabIndex={-1} aria-current="page" data-testid={`${testId}-here`}>
                {crumb.name}
              </span>
            </li>
          ) : (
            <li key={crumb.path}>
              <a href={link(crumb.path)} data-testid={`${testId}-${crumb.path === '' ? 'top' : crumb.path}`} onClick={(e) => toFolder(e, link(crumb.path))}>
                {crumb.name}
              </a>
            </li>
          ),
        )}
      </ol>
    </nav>
  );
}

type Folders =
  | { readonly state: 'loading'; readonly parent: string }
  | { readonly state: 'error'; readonly parent: string; readonly message: string }
  | { readonly state: 'ready'; readonly parent: string; readonly items: readonly TargetGroup[]; readonly next: string | null };

/** Home's folders: the breadcrumb to `path` and the folders in it, each a link to `link(path)`. */
export function HomeFolders({ path, searching, link, headed = false }: {
  readonly path: string;
  readonly searching: boolean;
  readonly link: (path: string) => string;
  /** The list under them has a heading of its own that says All targets (home's, while Recent
   * shows): at the top the breadcrumb, which says only that, is then a screen reader's alone. */
  readonly headed?: boolean;
}) {
  const [folders, setFolders] = useState<Folders>({ state: 'loading', parent: path });
  const [more, setMore] = useState(false);
  const asked = useRef(0);
  const failed = (seq: number) => (e: unknown) => {
    if (seq !== asked.current) return;
    setFolders({ state: 'error', parent: path, message: messageOf(e) });
  };
  const load = () => {
    const seq = ++asked.current;
    setMore(false);
    setFolders({ state: 'loading', parent: path });
    api.targetGroupList(path === '' ? {} : { parent: path }).then((page) => {
      if (seq === asked.current) setFolders({ state: 'ready', parent: path, items: page.items, next: page.next_cursor });
    }, failed(seq));
  };
  useEffect(load, [path]);
  useFolderFocus(folders.state !== 'loading' && folders.parent === path);
  const shown = useFoldersShown(path, folders);
  const pressed = useMoreFocus('[data-testid="app-folders-list"] a', folders.state === 'ready' && folders.next === null, folders);

  const showMore = () => {
    if (folders.state !== 'ready' || folders.next === null) return;
    const seq = asked.current;
    const was = folders;
    pressed('app-folders-more', was.items.length);
    setMore(true);
    api.targetGroupList({ ...(path === '' ? {} : { parent: path }), cursor: folders.next }).then(
      (page) => {
        setMore(false);
        if (seq === asked.current) setFolders({ ...was, items: [...was.items, ...page.items], next: page.next_cursor });
      },
      (e: unknown) => {
        setMore(false);
        failed(seq)(e);
      },
    );
  };

  // At the top, a person with no folder sees nothing of them (nor while that is first asked).
  if (!shown) return null;
  const ready = folders.state === 'ready' && folders.parent === path ? folders : null;
  return (
    <div class="folders" data-testid="app-folders">
      <div class={headed && path === '' ? 'visually-hidden' : undefined}>
        <FolderPath path={path} top={t('folder.top')} link={link} testId="app-folder-path" />
      </div>
      {folders.state === 'error' && (
        <p role="alert" class="ds-error" data-testid="app-folders-error">
          {t('folder.failed', { error: folders.message })}{' '}
          <Button size="small" testId="app-folders-retry" onClick={load}>
            {t('state.retry')}
          </Button>
        </p>
      )}
      {!searching && ready !== null && ready.items.length > 0 && (
        <ul class="folder-list" aria-label={path === '' ? t('folder.list.top') : t('folder.list.in', { folder: nameOf(path) })} data-testid="app-folders-list">
          {ready.items.map((item) => (
            <li key={item.path}>
              <a href={link(item.path)} data-testid={`app-folder-${item.path}`} onClick={(e) => toFolder(e, link(item.path))}>
                <Icon icon={folderIcon} />
                <span>{item.name}</span>
              </a>
            </li>
          ))}
        </ul>
      )}
      {!searching && ready !== null && ready.next !== null && (
        <p>
          <Button size="small" testId="app-folders-more" busy={more} onClick={showMore}>
            {t('folder.more')}
          </Button>
        </p>
      )}
    </div>
  );
}

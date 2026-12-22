// Connections: every target of the inventory but agents' sandboxes, in a
// table, searched by name as home is (the URL's `q`), with Show more, a live count, the status line
// a save or a delete leaves, Duplicate, and Delete (not for a config target) through the delete
// dialog with the list item's `etag`.
//
// Add a connection is the page header's (the shell's). A row is its
// name (a link to its editor), its kind as an icon and a word, its address in mono, how its host is
// trusted as a status pill, its roles and its source; then Duplicate, the commonest action, and a
// row menu of Edit, Duplicate and Delete. Long values wrap: the table never scrolls sideways. With
// no connection, an empty state says what one is, with Add a connection.
//
// A Salsa client's pill follows its client while the page is open: the list is read again, as far
// as its last row shown, every CLIENT_POLL_MS while the page is visible and shows a client target, and each row is taken
// from them as it is now (a target changed elsewhere shows its new settings, one deleted elsewhere
// says Deleted), with no row moved, added or dropped under the person (`refreshed`).
//
// Folders: the URL's `folder` is the folder browsed, and the list is its
// connections and those of the folders below it (`deep`), searched there too. Above the list, the
// breadcrumb to it and the folders in it (admin/folders.tsx: each one's roles, what it holds, and
// its menu of Roles, Rename, Move and Remove), and New folder beside the search; each connection
// says its folder. An instance with no folder shows neither the breadcrumb nor the column.
//
// Enrolment keys: Enrolment keys, beside New folder, opens their page
// (admin/keys.tsx). A computer a key with admission enrolled waits for an admin: its pill says so,
// its row's button is Admit (`admin_client_admit`: into its key's folder, the row as it is then)
// and its menu has Admit and Refuse (a dialog, Cancel focused: `admin_client_refuse` removes its
// connections, and its client stops). After Admit the focus goes to the row's Duplicate (or its
// menu, where narrow); after Refuse, the row goes, as a delete's does, and the focus to the heading.
// One admitted or refused elsewhere meanwhile is said in the status line, and the list read again.
//
// The Salsa clients' updates: a client target's row says its client's version
// and build under its pill, as its link last said them; above the list, the fleet's builds by count
// and whether updates are on (`admin_client_updates_get`, read with the list and at each poll), and
// a build no computer is offered because one couldn't take it, with which computer and why.

import type { AdminTarget, AdminTargetGroup, ClientUpdates } from '@salsa/api';
import { useContext, useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks';

import { api, messageOf, notFound, signedOut } from '../api.ts';
import { focusShown } from '../agents/parts.tsx';
import { ConfirmDialog } from '../ds/dialog.tsx';
import { Button } from '../ds/button.tsx';
import { EmptyState } from '../ds/empty-state.tsx';
import { Field } from '../ds/field.tsx';
import { Icon } from '../ds/icon.tsx';
import { ellipsis, folder as folderIcon, keyRound, monitor, plug, plus, squareTerminal } from '../ds/icons.ts';
import { Menu, type MenuItem } from '../ds/menu.tsx';
import { StatusPill, type Tone } from '../ds/pill.tsx';
import { Table } from '../ds/table.tsx';
import { parentOf } from '../folders.ts';
import { t } from '../messages/index.ts';
import { go } from '../navigate.ts';
import { href } from '../routes.ts';
import { FolderPath, useFolderFocus, useFoldersShown, useMoreFocus } from '../views/folders.tsx';
import { ErrorState, Loading } from '../views/states.tsx';
import { User } from '../views/user.ts';
import { type Shown, addressOf, readUntil, refreshed, takeFlash } from './common.ts';
import { DeleteDialog, type DeleteResult } from './dialogs.tsx';
import { type FolderAct, FolderDialog, FolderRemoveDialog, FolderTable, type RemoveResult, folderLinkId } from './folders.tsx';
import { usePages } from './pages.ts';

type Folders =
  | { readonly state: 'loading' | 'error'; readonly parent: string }
  | { readonly state: 'ready'; readonly parent: string; readonly items: readonly AdminTargetGroup[]; readonly next: string | null };

/** How often the list shown is read again for its Salsa clients' state. */
const CLIENT_POLL_MS = 5000;

/** Whether a target's address is a Salsa client, whose pill says whether it is connected. */
function isClient(target: Shown): boolean {
  return target.gone !== true && target.settings.kind === 'vnc' && target.settings.address.type === 'client';
}

/** The list's query: the search, in the folder browsed and those below it. */
function search(q: string, folder: string): { q?: string; group?: string; deep?: boolean } {
  return { ...(q === '' ? {} : { q }), ...(folder === '' ? {} : { group: folder, deep: true }) };
}

/** Whether a target is a computer that waits for an admin (a key's admission). */
function waits(target: Shown): boolean {
  return isClient(target) && target.client?.waiting === true;
}

/** How a target's host is trusted, as its pill says it: pinned (its key or its certificate), a host CA,
 * a VNC server's CA (as Host CA), the web's CAs (a WebSocket VNC target with no pin, or a VNC server's
 * `cert_ca` `webpki`), or not at all (VNC over TCP). */
function trustOf(target: Shown): { readonly tone: Tone; readonly text: string } {
  // Deleted elsewhere while the list is open: the row stays where it was until the list loads again.
  if (target.gone === true) return { tone: 'neutral', text: t('admin.trust.gone') };
  const settings = target.settings;
  switch (settings.kind) {
    case 'ssh':
      // A Proxmox console's terminal has no SSH host: what is verified is its address's certificate.
      if (settings.host_trust.type === 'none') {
        return settings.address.type === 'websocket' && settings.address.cert_sha256 === null
          ? { tone: 'info', text: t('admin.trust.web') }
          : { tone: 'success', text: t('admin.trust.pinned') };
      }
      return settings.host_trust.type === 'ca' ? { tone: 'success', text: t('admin.trust.ca') } : { tone: 'success', text: t('admin.trust.pinned') };
    case 'rdp':
      return { tone: 'success', text: t('admin.trust.pinned') };
    case 'vnc':
      // A tcp address is verified only when its VNC server's certificate is pinned, or its CA named
      // (VeNCrypt).
      if (settings.address.type === 'tcp') {
        if (settings.cert_ca !== null) return { tone: 'success', text: t(settings.cert_ca === 'webpki' ? 'admin.trust.web' : 'admin.trust.ca') };
        return settings.cert_sha256 === null ? { tone: 'warning', text: t('admin.trust.none') } : { tone: 'success', text: t('admin.trust.pinned') };
      }
      // Its client dials out with the token it was enrolled with, so what
      // counts is whether a computer enrolled, and whether its client is connected now.
      if (settings.address.type === 'client') {
        const client = target.client;
        if (client === null || client.hostname === null) return { tone: 'warning', text: t('admin.trust.client.none') };
        // Enrolled by a key with admission, it opens for nobody until admitted.
        if (client.waiting) return { tone: 'info', text: t('admin.trust.client.waiting') };
        return client.connected ? { tone: 'success', text: t('admin.trust.client.connected') } : { tone: 'warning', text: t('admin.trust.client.offline') };
      }
      return settings.address.cert_sha256 === null ? { tone: 'info', text: t('admin.trust.web') } : { tone: 'success', text: t('admin.trust.pinned') };
  }
}

/** A build's short name: its SHA-256's first 12 hex digits, as `salsa target updates show` prints it whole. */
function short(build: string) {
  return build.slice(0, 12);
}

/** The fleet's builds and the clients' updates, above the list: nothing until a client said its build. */
function Fleet({ updates }: { readonly updates: ClientUpdates | null }) {
  if (updates === null || (updates.fleet.length === 0 && updates.halted === null)) return null;
  const builds = updates.fleet.map((b) => t('admin.fleet.build', { count: b.count, version: b.version, build: short(b.build), platform: b.platform })).join(', ');
  return (
    <>
      {updates.fleet.length > 0 && (
        <p class="view-text" data-testid="app-admin-fleet">
          {t('admin.fleet', { builds, mode: t(updates.mode === 'off' ? 'admin.fleet.off' : updates.mode === 'on' ? 'admin.fleet.on' : 'admin.fleet.share', { share: updates.mode }) })}
        </p>
      )}
      {updates.halted !== null && (
        <p role="alert" class="ds-error" data-testid="app-admin-fleet-halted">
          {t('admin.fleet.halted', { build: short(updates.halted.build), name: updates.halted.target, why: updates.halted.message })}
        </p>
      )}
    </>
  );
}

/** An address with a chance to wrap after each `:` and `/`, so a narrow column breaks it between
 * its host and its port rather than inside either. */
function breakable(address: string) {
  return address.split(/(?<=[:/])/).map((part, k) => (k === 0 ? part : [<wbr key={k} />, part]));
}

/** A kind's icon and word, in one piece that doesn't wrap. */
function Kind({ kind }: { readonly kind: AdminTarget['settings']['kind'] }) {
  return (
    <span class="admin-kind">
      <Icon icon={kind === 'ssh' ? squareTerminal : monitor} />
      {t(`kind.${kind}`)}
    </span>
  );
}

export function Connections({ q: initial, folder }: { readonly q: string; readonly folder: string }) {
  const { signedOut: onSignedOut } = useContext(User);
  const [q, setQ] = useState(initial);
  // The folder browsed, for the reads that answer later (the poll, Show more).
  const browsed = useRef(folder);
  browsed.current = folder;
  const { list, set: setList, busy: more, load, more: showMore, failed, asked } = usePages<Shown>((text, after) => api.adminTargetList({ ...search(text, browsed.current), ...after }));
  const [status, setStatus] = useState(takeFlash);
  const [deleting, setDeleting] = useState<AdminTarget | null>(null);
  const [folders, setFolders] = useState<Folders>({ state: 'loading', parent: folder });
  const [foldersMore, setFoldersMore] = useState(false);
  const [act, setAct] = useState<FolderAct | null>(null);
  const [removing, setRemoving] = useState<AdminTargetGroup | null>(null);
  // The waiting computer whose refusal is asked, an Admit under way, and where
  // the focus goes once the list shows an admitted row.
  const [refusing, setRefusing] = useState<string | null>(null);
  const [admitting, setAdmitting] = useState<string | null>(null);
  const [focusNext, setFocusNext] = useState<string | null>(null);
  // The folder a dialog's change left in this folder, whose row the focus goes back to.
  const [backTo, setBackTo] = useState<string | null>(null);
  const foldersAsked = useRef(0);
  // The fleet's builds and the clients' updates, read with the list.
  const [updates, setUpdates] = useState<ClientUpdates | null>(null);
  const readUpdates = () =>
    api.adminClientUpdatesGet().then(setUpdates, (e: unknown) => {
      if (signedOut(e)) onSignedOut();
      // Anything else is read again at the next poll; what was shown stays.
    });

  /** The folders' first page, or (`kept`) as far as the last one shown, so that the pages shown stay. */
  const loadFolders = (kept = false) => {
    const seq = ++foldersAsked.current;
    const parent = browsed.current;
    const now = foldersNow.current;
    setFoldersMore(false);
    readUntil(
      (cursor) => api.adminTargetGroupList({ ...(parent === '' ? {} : { parent }), ...(cursor === undefined ? {} : { cursor }) }),
      !kept || now.state !== 'ready' || now.parent !== parent ? '' : now.next === null ? null : (now.items.at(-1)?.path ?? ''),
      (item) => item.path,
    ).then(
      (page) => {
        if (seq !== foldersAsked.current) return;
        held.current = document.activeElement;
        setFolders({ state: 'ready', parent, items: page.items, next: page.next });
      },
      (e: unknown) => {
        if (seq !== foldersAsked.current) return;
        if (signedOut(e)) onSignedOut();
        else setFolders({ state: 'error', parent });
      },
    );
  };
  // At each folder: its list and its folders.
  useEffect(() => {
    setFolders({ state: 'loading', parent: folder });
    loadFolders();
    if (list.state !== 'loading') setList({ state: 'loading' });
    load(q);
    readUpdates();
  }, [folder]);
  useFolderFocus(folders.state !== 'loading' && folders.parent === folder);
  const foldersNow = useRef(folders);
  foldersNow.current = folders;
  // What had the focus as the folders were read again: when its row went (a folder removed or moved
  // elsewhere meanwhile), the focus goes to the heading.
  const held = useRef<Element | null>(null);
  useLayoutEffect(() => {
    if (held.current?.isConnected === false) document.querySelector<HTMLElement>('main h1')?.focus();
    held.current = null;
  }, [folders]);

  // The list as shown, for the poll below.
  const latest = useRef(list);
  latest.current = list;
  useEffect(() => {
    let reading = false;
    const timer = window.setInterval(() => {
      const now = latest.current;
      if (reading || document.visibilityState !== 'visible' || now.state !== 'ready' || !now.items.some(isClient)) return;
      const until = now.items.at(-1)?.settings.name ?? '';
      const at = browsed.current;
      reading = true;
      readUpdates();
      readUntil((cursor) => api.adminTargetList(cursor === undefined ? search(now.q, at) : { ...search(now.q, at), cursor }), until).then(
        (fresh) => {
          reading = false;
          setList((current) =>
            current.state === 'ready' && current.q === now.q && browsed.current === at ? { ...current, items: refreshed(current.items, fresh.items, fresh.complete) } : current,
          );
        },
        (e: unknown) => {
          reading = false;
          if (signedOut(e)) onSignedOut();
          // Anything else is tried again at the next read; the pills stay as they were.
        },
      );
    }, CLIENT_POLL_MS);
    return () => window.clearInterval(timer);
  }, []);

  /** The list read again as far as its last row shown, so that the pages shown stay. */
  const reload = () => {
    const now = latest.current;
    if (now.state !== 'ready') return load(q);
    const seq = ++asked.current;
    const at = browsed.current;
    readUntil((cursor) => api.adminTargetList(cursor === undefined ? search(now.q, at) : { ...search(now.q, at), cursor }), now.next === null ? null : (now.items.at(-1)?.settings.name ?? '')).then(
      (page) => {
        if (seq === asked.current) setList({ state: 'ready', q: now.q, items: page.items, next: page.next });
      },
      failed(seq),
    );
  };

  useLayoutEffect(() => {
    if (focusNext !== null && focusShown(`app-admin-duplicate-${focusNext}`, `app-admin-actions-${focusNext}`)) setFocusNext(null);
  }, [focusNext, list]);

  /** A waiting computer no longer waits (admitted, refused or deleted elsewhere): said, and read again. */
  const noLongerWaits = (name: string) => {
    setStatus(t('admin.waits.gone', { name }));
    reload();
  };

  const admit = (name: string) => {
    setAdmitting(name);
    api.adminClientAdmit(name).then(
      (now) => {
        setAdmitting(null);
        setList((current) => (current.state === 'ready' ? { ...current, items: current.items.map((item) => (item.settings.name === name ? now : item)) } : current));
        setStatus(now.group === null ? t('admin.admitted.none', { name }) : t('admin.admitted', { name, folder: now.group }));
        setFocusNext(name);
        loadFolders(true);
        reload();
      },
      (e: unknown) => {
        setAdmitting(null);
        if (signedOut(e)) onSignedOut();
        else if (notFound(e)) noLongerWaits(name);
        else setStatus(messageOf(e));
      },
    );
  };

  const onSearch = (text: string) => {
    setQ(text);
    history.replaceState(null, '', href({ view: 'admin-targets', q: text, folder }));
    load(text);
  };

  const deleted = (name: string, result: DeleteResult) => {
    // The row goes with the dialog, so the focus goes to the heading; then the list loads again.
    if (list.state === 'ready' && result !== 'stale') setList({ ...list, items: list.items.filter((item) => item.settings.name !== name) });
    setDeleting(null);
    setStatus(t(result === 'deleted' ? 'admin.deleted' : result === 'stale' ? 'admin.delete.stale' : 'admin.delete.gone', { name }));
    reload();
  };

  const showMoreFolders = () => {
    if (folders.state !== 'ready' || folders.next === null) return;
    const seq = foldersAsked.current;
    const shown = folders;
    pressedFolders('app-admin-folders-more', shown.items.length);
    setFoldersMore(true);
    api.adminTargetGroupList({ ...(shown.parent === '' ? {} : { parent: shown.parent }), cursor: shown.next! }).then(
      (page) => {
        setFoldersMore(false);
        if (seq === foldersAsked.current) setFolders({ ...shown, items: [...shown.items, ...page.items], next: page.next_cursor });
      },
      () => setFoldersMore(false),
    );
  };

  /** After a folder's dialog: the status line, the folder's row kept where it is now (or gone from
   * this folder, or from the pages shown), and both lists read again as far as they show. */
  const folderDone = (text: string, now: AdminTargetGroup) => {
    const was = act;
    const here = parentOf(now.path) === folder && folders.state === 'ready' && (folders.next === null || now.path <= (folders.items.at(-1)?.path ?? ''));
    if (folders.state === 'ready') {
      const kept = folders.items.filter((item) => was === null || was.kind === 'new' || item.path !== was.folder.path);
      setFolders({ ...folders, items: here ? [...kept.filter((item) => item.path !== now.path), now].sort((a, b) => (a.path < b.path ? -1 : 1)) : kept });
    }
    setBackTo(here && (was?.kind === 'new' || was?.kind === 'rename') ? now.path : null);
    setAct(null);
    setStatus(text);
    loadFolders(true);
    reload();
  };
  const removed = (path: string, result: RemoveResult) => {
    if (folders.state === 'ready') setFolders({ ...folders, items: folders.items.filter((item) => item.path !== path) });
    setRemoving(null);
    setStatus(t(result === 'removed' ? 'admin.folder.removed' : 'admin.folder.gone', { path }));
    loadFolders(true);
    reload();
  };

  // Show more's focus, the folders' and the list's.
  const pressedFolders = useMoreFocus('#app-admin-folders>tbody>tr>th>a', folders.state === 'ready' && folders.next === null, folders);
  const pressedList = useMoreFocus('#app-admin-table>tbody>tr>th>a', list.state === 'ready' && list.next === null, list);

  // Folders show once there is one, or in one.
  const foldered = useFoldersShown(folder, folders);
  const folderLink = (path: string) => href({ view: 'admin-targets', q, folder: path });

  return (
    <>
      <div class="admin-top">
        <div role="search">
          <Field
            id="app-admin-search"
            type="search"
            label={folder === '' ? t('admin.search.label') : t('admin.search.folder')}
            value={q}
            onInput={onSearch}
          />
        </div>
        <div class="admin-top-buttons">
          <a href={href({ view: 'admin-keys' })} class="ds-button secondary" data-testid="app-admin-keys">
            <Icon icon={keyRound} />
            {t('admin.keys')}
          </a>
          <Button icon={folderIcon} testId="app-admin-folder-new" onClick={() => setAct({ kind: 'new', parent: folder })}>
            {t('admin.folder.new')}
          </Button>
        </div>
      </div>
      {foldered && (
        <div class="folders" data-testid="app-admin-folders-box">
          <FolderPath path={folder} top={t('admin.folder.top')} link={folderLink} testId="app-admin-folder-path" />
          {folders.state === 'error' && (
            <p role="alert" class="ds-error" data-testid="app-admin-folders-error">
              {t('admin.folders.failed')}{' '}
              <Button size="small" testId="app-admin-folders-retry" onClick={() => loadFolders()}>
                {t('state.retry')}
              </Button>
            </p>
          )}
          {folders.state === 'ready' && folders.parent === folder && folders.items.length > 0 && (
            <FolderTable items={folders.items} link={folderLink} onAct={setAct} onRemove={setRemoving} />
          )}
          {folders.state === 'ready' && folders.parent === folder && folders.next !== null && (
            <p>
              <Button size="small" testId="app-admin-folders-more" busy={foldersMore} onClick={showMoreFolders}>
                {t('admin.folders.more')}
              </Button>
            </p>
          )}
        </div>
      )}
      <p role="status" data-testid="app-admin-status" class="admin-status">
        {status}
      </p>
      <Fleet updates={updates} />
      <p role="status" data-testid="app-admin-count" class="view-text">
        {list.state === 'ready' ? t('admin.count', { count: list.items.length }) : ''}
      </p>
      {list.state === 'loading' && <Loading />}
      {list.state === 'error' && <ErrorState message={list.message} onRetry={() => load(q)} />}
      {list.state === 'ready' && (
        <>
          {list.items.length === 0 && list.q === '' && folder !== '' && <p data-testid="app-admin-empty">{t('admin.folder.empty')}</p>}
          {list.items.length === 0 && list.q === '' && folder === '' && (
            <EmptyState
              icon={plug}
              text={t('admin.empty')}
              hint={t('admin.empty.hint')}
              testId="app-admin-empty"
              action={
                <a href={href({ view: 'admin-new', from: null })} class="ds-button secondary" data-testid="app-admin-empty-add">
                  <Icon icon={plus} />
                  {t('admin.add')}
                </a>
              }
            />
          )}
          {list.items.length === 0 && list.q !== '' && <p data-testid="app-admin-empty">{t('admin.none-match', { q: list.q })}</p>}
          {list.items.length > 0 && (
            <Table
              id="app-admin-table"
              wraps
              caption={t('admin.table.caption')}
              columns={[
                t('admin.table.name'),
                t('admin.table.kind'),
                t('admin.table.address'),
                t('admin.table.trust'),
                t('admin.table.roles'),
                t('admin.table.source'),
                ...(foldered ? [t('admin.table.folder')] : []),
              ]}
              actions={t('admin.table.actions')}
              rows={list.items.map((target) => {
                const name = target.settings.name;
                const trust = trustOf(target);
                const waiting = waits(target);
                const items: MenuItem[] = [
                  ...(waiting
                    ? [
                        { id: 'admit', text: t('admin.admit'), testId: `app-admin-admit-menu-${name}`, onSelect: () => admit(name) },
                        {
                          id: 'refuse',
                          text: t('admin.refuse'),
                          testId: `app-admin-refuse-${name}`,
                          onSelect: () => setRefusing(name),
                        },
                      ]
                    : []),
                  { id: 'edit', text: t('admin.edit'), testId: `app-admin-edit-${name}`, separated: waiting, onSelect: () => go(href({ view: 'admin-target', name })) },
                  { id: 'duplicate', text: t('admin.duplicate'), testId: `app-admin-copy-${name}`, onSelect: () => go(href({ view: 'admin-new', from: name })) },
                ];
                if (target.source !== 'config') {
                  items.push({ id: 'delete', text: t('admin.delete'), testId: `app-admin-delete-${name}`, separated: true, onSelect: () => setDeleting(target) });
                }
                return {
                  key: name,
                  header: (
                    <a href={href({ view: 'admin-target', name })} data-testid={`app-admin-target-${name}`}>
                      {name}
                    </a>
                  ),
                  cells: [
                    <Kind kind={target.settings.kind} />,
                    <code class="admin-address" data-testid={`app-admin-address-${name}`}>
                      {breakable(addressOf(target))}
                    </code>,
                    <>
                      <StatusPill tone={trust.tone} testId={`app-admin-trust-${name}`}>
                        {trust.text}
                      </StatusPill>
                      {target.client?.build != null && (
                        <span class="admin-client-build" data-testid={`app-admin-build-${name}`}>
                          {t('admin.client.build', { version: target.client.version ?? '', build: short(target.client.build) })}
                        </span>
                      )}
                    </>,
                    target.settings.roles.length === 0 ? t('admin.roles.none') : target.settings.roles.join(', '),
                    t(`admin.source.${target.source}`),
                    ...(foldered ? [target.group ?? t('admin.folder.none')] : []),
                  ],
                  actions: (
                    <>
                      {waiting ? (
                        <span class="ds-table-spare ds-table-group">
                          <Button
                            variant="quiet"
                            size="small"
                            busy={admitting === name}
                            testId={`app-admin-admit-${name}`}
                            label={t('admin.admit.label', { name })}
                            onClick={() => admit(name)}
                          >
                            {t('admin.admit')}
                          </Button>
                        </span>
                      ) : (
                        <a
                          href={href({ view: 'admin-new', from: name })}
                          class="ds-button quiet small ds-table-spare"
                          data-testid={`app-admin-duplicate-${name}`}
                          aria-label={t('admin.duplicate.label', { name })}
                        >
                          {t('admin.duplicate')}
                        </a>
                      )}
                      <Menu
                        id={`app-admin-actions-${name}`}
                        button={
                          <>
                            <Icon icon={ellipsis} />
                            <span class="visually-hidden">{t('admin.actions.label', { name })}</span>
                          </>
                        }
                        tip={t('admin.actions.label', { name })}
                        className="quiet small icon"
                        chevron={false}
                        items={items}
                      />
                    </>
                  ),
                };
              })}
            />
          )}
          {list.next !== null && (
            <p>
              <Button
                testId="app-admin-more"
                busy={more}
                onClick={() => {
                  pressedList('app-admin-more', list.items.length);
                  showMore();
                }}
              >
                {t('admin.more')}
              </Button>
            </p>
          )}
        </>
      )}
      <DeleteDialog
        target={deleting === null ? null : { name: deleting.settings.name, etag: deleting.etag, client: deleting.client !== null }}
        onDone={deleted}
        onCancel={() => setDeleting(null)}
      />
      <ConfirmDialog
        id="app-admin-refuse"
        item={refusing}
        title={(name) => t('admin.refuse.title', { name })}
        message={() => t('admin.refuse.message')}
        confirm={t('admin.refuse.confirm')}
        onCancel={() => setRefusing(null)}
        onConfirm={(name, fail) =>
          api.adminClientRefuse(name).then(
            () => {
              // The row goes with the dialog, so the focus goes to the heading; then the list loads again.
              setList((current) => (current.state === 'ready' ? { ...current, items: current.items.filter((item) => item.settings.name !== name && item.settings.name !== `${name}-shell`) } : current));
              setRefusing(null);
              setStatus(t('admin.refused', { name }));
              loadFolders(true);
              reload();
            },
            (e: unknown) => {
              if (signedOut(e)) onSignedOut();
              else if (notFound(e)) {
                setRefusing(null);
                noLongerWaits(name);
              } else fail(messageOf(e));
            },
          )
        }
      />
      <FolderDialog
        act={act}
        onDone={folderDone}
        onCancel={() => {
          // Read again, as a refusal (changed or gone meanwhile) asks the list as it is now.
          setBackTo(null);
          setAct(null);
          loadFolders(true);
        }}
        returnFocus={() => (backTo === null ? null : document.querySelector<HTMLElement>(`[data-testid="${folderLinkId(backTo)}"]`))}
      />
      <FolderRemoveDialog
        folder={removing}
        onDone={removed}
        onCancel={() => {
          setRemoving(null);
          loadFolders(true);
        }}
      />
    </>
  );
}

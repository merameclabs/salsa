// The Files panel beside a session, and the cards over the session's corner while the panel is
// hidden: two views of the session's `FilesHub` (files-hub.ts), in a chunk of their own.
//
// **The panel** leads with the one thing to do first on this target:
// - its folders, where it has them (the folder way): the folder's path to go back by, its files,
//   Upload files, and a file's name to download it. A drop goes to the folder shown;
// - its clipboard (an RDP desktop): send files and press Ctrl+V there, copy files there and
//   download them here; with its Salsa drive, for Open and Save windows, a word below;
// - a link to open on the remote computer, where it has neither;
// - when none can be used now, why, and who can change that.
// Under it are what the remote computer has to download, and the transfers.
//
// **The cards** show those same two lists while they have something: an ended transfer's goes by
// itself after a while, or with its button, and stays in the panel.
//
// **The keyboard:** the panel comes before the session in the page's order, as the agent's does.
// Opening it puts the focus on its heading; a folder opened puts it on the list. A control that
// goes with the focus gives it to the heading, or on the cards to the session.

import type { FileMove, FolderEntry, FolderListing, Picked } from '@salsa/client';
import { useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks';

import { Button } from '../ds/button.tsx';
import { useFocusKept } from '../ds/focus-kept.ts';
import { Icon } from '../ds/icon.tsx';
import { download as downloadIcon, ellipsis, file as fileIcon, folder as folderIcon, rotateCw, upload as uploadIcon, x } from '../ds/icons.ts';
import { Menu } from '../ds/menu.tsx';
import { has, t } from '../messages/index.ts';
import { href } from '../routes.ts';
import { sessionClient } from '../views/chunk.tsx';
import { hour, when } from '../when.ts';
import { type FilesHub, type Row, settled } from './files-hub.ts';
import { clash, copiedText, crumbs, errorText, inside, nameText, type Offered, sizeText, stateText, waits, wayOf, whyNone } from './files-model.ts';

export { FilesHub } from './files-hub.ts';

/** Draws again at each change of the hub. */
function useHub(hub: FilesHub): void {
  const [, draw] = useState(0);
  useLayoutEffect(() => {
    const changed = () => draw((n) => n + 1);
    changed();
    hub.addEventListener('change', changed);
    return () => hub.removeEventListener('change', changed);
  }, [hub]);
}

/** Opens the browser's file picker, or its folder picker, and gives what was chosen. To be called
 * in the click itself. */
export function pick(what: 'files' | 'file' | 'folder', chosen: (picked: Picked) => void): void {
  const input = document.createElement('input');
  input.type = 'file';
  input.multiple = what === 'files';
  input.webkitdirectory = what === 'folder';
  input.hidden = true;
  input.dataset['testid'] = 'app-files-input';
  const done = () => input.remove();
  input.addEventListener('change', () => {
    done();
    chosen(sessionClient.value!.pickedFiles(input.files ?? []));
  });
  input.addEventListener('cancel', done);
  // In the page while it is open: some browsers forget one that isn't.
  document.body.append(input);
  input.click();
}

/** What the panel and the cards ask of the session. */
export interface SessionActs {
  /** Gives the keyboard to the session. */
  readonly focus: () => void;
  /** Presses Ctrl+V there. */
  readonly paste: () => void;
  /** Types `text` there; null where it would land in a shell. */
  readonly type: ((text: string) => void) | null;
}

// -- A transfer --------------------------------------------------------------------------------------

function Transfer({ row, hub, acts, dismiss }: { readonly row: Row; readonly hub: FilesHub; readonly acts: SessionActs; readonly dismiss: () => void }) {
  const { move, moves } = row;
  const [wrong, setWrong] = useState(false);
  const { id, state, direction } = move;
  const folder = move.direction === 'upload' && move.count > 1 && isFolder(hub, move);
  const name = nameText(move, folder);
  const live = state !== 'done' && state !== 'failed' && state !== 'cancelled';
  const up = direction === 'upload';
  const conflict = clash(move);
  const gone = !up && (move.error?.code === 'source_gone' || (move.offer !== null && move.error?.code === 'not_found'));
  const broke = state === 'failed' || (state === 'done' && move.failed.length > 0);
  const small = (key: 'pause' | 'resume' | 'retry' | 'give' | 'replace' | 'keep-both' | 'cancel', onClick: () => void) => (
    <Button size="small" testId={`app-transfer-${key}`} label={t(`files.do.${key}.label`, { name: move.name })} onClick={onClick}>
      {t(`files.do.${key}`)}
    </Button>
  );
  return (
    <li class="session-transfer" data-testid="app-transfer" data-state={state} data-direction={direction}>
      <Icon icon={up ? uploadIcon : downloadIcon} />
      <div class="session-transfer-body">
        <p class="session-transfer-name" data-testid="app-transfer-name" title={move.name}>
          {name}
        </p>
        <p class="session-transfer-text" data-error={broke && !conflict ? 'true' : undefined} data-testid="app-transfer-text">
          {wrong ? t('files.give.other', { name: move.name }) : stateText(move, hub.target)}
        </p>
        {(state === 'going' || state === 'retrying' || state === 'paused') && (
          <progress
            class="session-transfer-progress"
            data-testid="app-transfer-progress"
            max={1}
            // (With no size yet, the bar only says that it goes.)
            {...(move.total === null ? {} : { value: move.total === 0 ? 1 : Math.min(1, move.done / move.total) })}
            aria-label={t('files.progress', { name: move.name })}
          />
        )}
        {(live || broke) && (
          <div class="files-buttons">
            {up && move.way === 'clipboard' && state === 'waiting' && (
              <Button size="small" testId="app-transfer-paste" onClick={acts.paste}>
                {t('files.paste')}
              </Button>
            )}
            {up && move.way === 'folder' && (state === 'going' || state === 'retrying') && small('pause', () => moves.pause(id))}
            {up && state === 'paused' && small('resume', () => moves.resume(id))}
            {state === 'stranded' &&
              small('give', () => pick(move.count > 1 ? (folder ? 'folder' : 'files') : 'file', (picked) => setWrong(picked.files.length > 0 && !moves.give(id, picked))))}
            {conflict && small('replace', () => moves.resume(id, 'replace'))}
            {conflict && small('keep-both', () => moves.resume(id, 'keep_both'))}
            {hub.faster(row) && (
              <Button size="small" testId="app-transfer-to-folder" onClick={() => hub.toFolder(row)}>
                {t('files.to-folder')}
              </Button>
            )}
            {broke && !conflict && !gone && move.error?.code !== 'changed_here' && move.error?.code !== 'ended' && small('retry', () => moves.resume(id))}
            {live && small('cancel', () => moves.cancel(id))}
          </div>
        )}
      </div>
      {!live && <Button variant="quiet" size="small" icon={x} iconOnly label={t('files.dismiss', { name: move.name })} testId="app-transfer-dismiss" onClick={dismiss} />}
    </li>
  );
}

/** Whether an upload of several files is one folder's, which the row is then called by. */
function isFolder(hub: FilesHub, move: FileMove): boolean {
  return hub.folders.has(move.name);
}

/** What the remote computer has for the person. */
function Copied({ copied, hub, dismiss }: { readonly copied: Offered; readonly hub: FilesHub; readonly dismiss?: () => void }) {
  const what = copiedText(copied, hub.target);
  return (
    <li class="session-transfer" data-testid="app-copied">
      <Icon icon={fileIcon} />
      <div class="session-transfer-body">
        <p class="session-transfer-name" data-testid="app-copied-text">
          {what}
        </p>
        <p class="session-transfer-text">{copied.names.join(', ') + (copied.count > copied.names.length ? '…' : '')}</p>
        {waits(copied) && <p class="session-transfer-text">{t('files.copied.waits', { target: hub.target })}</p>}
      </div>
      <Button size="small" testId="app-copied-download" label={t('files.copied.download.label', { what })} onClick={() => hub.take(copied)}>
        {t('files.copied.download')}
      </Button>
      {dismiss !== undefined && <Button variant="quiet" size="small" icon={x} iconOnly label={t('files.copied.dismiss', { what })} testId="app-copied-dismiss" onClick={dismiss} />}
    </li>
  );
}

/** The address to open on the remote computer, until it is open there; then who has it. */
function Address({ hub, acts }: { readonly hub: FilesHub; readonly acts: SessionActs }) {
  const { link, offered } = hub.moves;
  const { target } = hub;
  const opened = offered?.link?.opened ?? null;
  const root = useRef<HTMLDivElement>(null);
  // (In a small window it is under what the panel shows.)
  useEffect(() => root.current?.scrollIntoView({ block: 'nearest' }), [link]);
  // (One this page can't tell, a script's or an earlier page's, is replaced by a new one.)
  if (offered?.link == null || (opened === null && link === null)) {
    return (
      <div class="files-buttons">
        <Button size="small" testId="app-files-get-link" onClick={() => hub.openLink()}>
          {t('files.get.link.make')}
        </Button>
      </div>
    );
  }
  return (
    <div ref={root} class="files-way" data-testid="app-files-link" data-opened={opened !== null ? 'true' : undefined}>
      {opened !== null ? (
        <p>{t('files.link.opened', { address: opened.address })}</p>
      ) : (
        <>
          <p>{t(acts.type !== null ? 'files.link.open' : 'files.link.open.copy', { target, time: hour(link!.expires_at) })}</p>
          <code data-testid="app-files-link-url">{link!.url}</code>
          {link!.certificate === 'self_signed' && (
            <p class="files-note">
              {t('files.link.warns')} <code>{link!.certificate_sha256}</code>
            </p>
          )}
        </>
      )}
      <div class="files-buttons">
        {opened === null && acts.type !== null && (
          <Button size="small" variant="primary" testId="app-files-link-type" onClick={() => acts.type!(link!.url)}>
            {t('files.link.type')}
          </Button>
        )}
        {opened === null && (
          <Button size="small" testId="app-files-link-copy" onClick={() => void navigator.clipboard.writeText(link!.url).catch(() => {})}>
            {t('files.link.copy')}
          </Button>
        )}
        <Button size="small" variant="quiet" testId="app-files-link-close" onClick={() => void hub.moves.closeLink().catch(() => {})}>
          {t('files.link.close')}
        </Button>
      </div>
    </div>
  );
}

// -- The cards over the session ----------------------------------------------------------------------

/** How long an ended transfer's card stays. */
const CARD_MS = 8000;

export function FilesCards({ hub, acts, shown }: { readonly hub: FilesHub; readonly acts: SessionActs; readonly shown: boolean }) {
  useHub(hub);
  const root = useRef<HTMLElement>(null);
  const [held, setHeld] = useState(false);
  const { rows, copied } = hub.cards;
  const over = rows.filter((r) => settled(r.move)).map((r) => r.key);
  // (Time has its way only while the card is in view and nobody is on it.)
  useEffect(() => {
    if (over.length === 0 || held || !shown) return undefined;
    const timer = setTimeout(() => {
      if (root.current?.contains(document.activeElement) !== true) hub.putAway(...over);
    }, CARD_MS);
    return () => clearTimeout(timer);
  }, [over.join(), held, shown]);
  useFocusKept({ root: () => root.current, item: '.session-transfer', control: '.ds-button', fallback: () => (acts.focus(), null) }, [rows.length, copied.length, rows.map((r) => r.move.state).join()]);
  const some = shown && rows.length + copied.length > 0;
  return (
    <>
      <p role="status" class="visually-hidden" data-testid="app-files-said">
        {hub.said}
      </p>
      <section
        ref={root}
        class="session-transfers"
        aria-label={t('files.transfers')}
        data-testid="app-transfers"
        hidden={!some}
        onPointerEnter={() => setHeld(true)}
        onPointerLeave={() => setHeld(false)}
      >
        {some && (
          <ul>
            {rows.some((r) => r.move.way === 'link' && r.move.state === 'waiting') && hub.moves.offered?.link?.opened === null && (
              <li class="session-transfer">
                <Address hub={hub} acts={acts} />
              </li>
            )}
            {copied.map((c) => (
              <Copied key={c.offer} copied={c} hub={hub} dismiss={() => hub.decline(c)} />
            ))}
            {rows.toReversed().map((row) => (
              <Transfer key={row.key} row={row} hub={hub} acts={acts} dismiss={() => (settled(row.move) ? hub.putAway(row.key) : hub.dismiss(row))} />
            ))}
          </ul>
        )}
      </section>
    </>
  );
}

// -- The panel --------------------------------------------------------------------------------------

export interface FilesPanelProps {
  readonly id: string;
  readonly hub: FilesHub;
  readonly acts: SessionActs;
  readonly shown: boolean;
  /** How many times the person opened it: each time the focus goes into it. */
  readonly opened: number;
  /** An admin reads where to set files up. */
  readonly admin: boolean;
  readonly onClose: () => void;
}

export function FilesPanel({ id, hub, acts, shown, opened, admin, onClose }: FilesPanelProps) {
  useHub(hub);
  const root = useRef<HTMLElement>(null);
  const title = useRef<HTMLHeadingElement>(null);
  const [over, setOver] = useState(false);
  const { target } = hub;
  const { offered } = hub.moves;
  const rows = hub.rows.toReversed();
  useLayoutEffect(() => {
    if (opened > 0 && shown) title.current?.focus();
  }, [opened]);
  const states = rows.map((r) => r.move.state).join();
  useFocusKept({ root: () => root.current, item: '.files-lists .session-transfer', control: '.ds-button', fallback: () => title.current }, [rows.length, hub.copied.length, states]);
  const folder = wayOf(offered, 'folder');
  const clipboard = wayOf(offered, 'clipboard');
  const drive = wayOf(offered, 'drive');
  const link = wayOf(offered, 'link');
  const why = offered === null ? 'connecting' : whyNone(offered);
  /** Chosen for the desktop: the keyboard goes to it, for the Ctrl+V. */
  const choose = (what: 'files' | 'folder') =>
    pick(what, (picked) => {
      hub.send(picked);
      acts.focus();
    });
  const takes = folder !== null ? folder.upload : hub.dropsTo !== null;
  // (The clipboard takes none while files come from it.)
  const sends = wayOf(offered, 'clipboard', 'upload') ?? drive ?? link;
  const sendText = sends?.way === 'clipboard' ? (matchMedia('(any-pointer: fine)').matches ? 'files.send.drop' : 'files.send.touch') : sends === drive ? 'files.send.drive' : 'files.send.link';
  const getText = clipboard !== null ? 'files.get.clipboard' : drive !== null ? 'files.get.drive' : 'files.get.link';
  const other = clipboard ?? drive ?? link;
  // An address waits to be opened there: that is what to do next.
  const typing = other === link && hub.moves.link !== null && offered?.link?.opened === null;
  return (
    <section
      id={`${id}-files`}
      ref={root}
      class="agent-panel files-panel"
      aria-labelledby={`${id}-files-title`}
      data-testid="app-files"
      hidden={!shown}
      data-dragging={over ? 'true' : undefined}
      onDragOver={(e) => {
        if (!(e.dataTransfer?.types.includes('Files') ?? false)) return;
        e.preventDefault();
        e.dataTransfer!.dropEffect = takes ? 'copy' : 'none';
        setOver(takes);
      }}
      onDragLeave={(e) => {
        if (!(e.currentTarget as HTMLElement).contains(e.relatedTarget as Node | null)) setOver(false);
      }}
      onDrop={(e) => {
        e.preventDefault();
        setOver(false);
        if (!takes || e.dataTransfer === null) return;
        const into = folder !== null ? hub.folder : undefined;
        void sessionClient.value!.droppedFiles(e.dataTransfer).then((picked) => hub.send(picked, into));
      }}
    >
      <header class="files-head">
        <h2 id={`${id}-files-title`} ref={title} tabIndex={-1} data-testid="app-files-title">
          {t('files.title', { target })}
        </h2>
        <Button variant="quiet" size="small" icon={x} iconOnly label={t('files.close')} testId="app-files-close" onClick={onClose} />
      </header>
      {why !== null ? (
        <div class="files-way" data-testid="app-files-why" data-why={why}>
          <p>{t(has(`files.why.${why}`) ? (`files.why.${why}` as 'files.why.off') : 'files.why.target_unavailable', { target })}</p>
          <div class="files-buttons">
            {admin && SET_UP.has(why) && (
              <a class="ds-button" href={href({ view: 'admin-target', name: target })} data-testid="app-files-set-up">
                {t('files.why.set-up')}
              </a>
            )}
            {/* (Asking for the folder is what has the server try the sign-in again.) */}
            {why !== 'connecting' && (why === 'login_refused' || !SET_UP.has(why)) && (
              <Button testId="app-files-again" onClick={() => void hub.moves.folder().catch(() => {}).then(() => hub.moves.offer()).catch(() => {})}>
                {t('files.why.again')}
              </Button>
            )}
          </div>
        </div>
      ) : folder !== null ? (
        <>
          <Folder id={id} hub={hub} shown={shown} upload={folder.upload} download={folder.download} />
          {clipboard?.upload === true && <p class="files-note">{t('files.desktop.paste')}</p>}
        </>
      ) : (
        other !== null && (
          <>
            {sends?.upload === true && (
              <section class="files-way" data-testid="app-files-send">
                <h3>{t('files.send.title', { target })}</h3>
                <p class="files-note">{t(sendText, { target })}</p>
                <div class="files-buttons">
                  <Button variant={typing ? 'secondary' : 'primary'} icon={uploadIcon} testId="app-files-upload" onClick={() => choose('files')}>
                    {t('files.choose')}
                  </Button>
                  <Button testId="app-files-upload-folder" onClick={() => choose('folder')}>
                    {t('files.choose.folder')}
                  </Button>
                </div>
              </section>
            )}
            {other.download && (
              <section class="files-way" data-testid="app-files-get">
                <h3>{t('files.get.title', { target })}</h3>
                <p class="files-note">{t(getText, { target })}</p>
              </section>
            )}
            {other === link && <Address hub={hub} acts={acts} />}
          </>
        )
      )}
      {hub.busy && <p class="files-note">{t(hub.dropsTo === 'folder' ? 'files.busy.folder' : drive?.upload === true ? 'files.busy.drive' : 'files.busy', { target })}</p>}
      {clipboard !== null && drive !== null && (
        <details class="files-note">
          <summary>{t('files.drive.title')}</summary>
          <p>{t('files.drive.text')}</p>
        </details>
      )}
      {rows.length + hub.copied.length > 0 && (
        <section class="files-lists" aria-labelledby={`${id}-files-transfers`}>
          <header class="files-head">
            <h3 id={`${id}-files-transfers`}>{t('files.transfers')}</h3>
            {rows.some((r) => settled(r.move)) && (
              <Button variant="quiet" size="small" testId="app-files-clear" onClick={() => hub.clear()}>
                {t('files.transfers.clear')}
              </Button>
            )}
          </header>
          <ul>
            {hub.copied.map((c) => (
              <Copied key={c.offer} copied={c} hub={hub} />
            ))}
            {rows.map((row) => (
              <Transfer key={row.key} row={row} hub={hub} acts={acts} dismiss={() => hub.dismiss(row)} />
            ))}
          </ul>
        </section>
      )}
    </section>
  );
}

/** Those an admin changes in the connection's settings; the others may pass, or change there. */
const SET_UP: ReadonlySet<string> = new Set(['off', 'needs_setup', 'host_refuses', 'via_off', 'login_refused']);

// -- The target's folders ---------------------------------------------------------------------------

/** How many entries a folder's list draws at first, and more at each Show more. */
const DRAWN = 200;
/** From how many entries on a folder can be searched. */
const MANY = 20;
/** How many parts of a path show: the rest of a deep one's are in a menu. */
const PARTS = 3;

function Folder({ id, hub, shown, upload, download }: { readonly id: string; readonly hub: FilesHub; readonly shown: boolean; readonly upload: boolean; readonly download: boolean }) {
  const { target } = hub;
  const [listing, setListing] = useState<FolderListing | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [reading, setReading] = useState(false);
  const [filter, setFilter] = useState('');
  const [drawn, setDrawn] = useState(DRAWN);
  const [selected, setSelected] = useState<ReadonlySet<string>>(new Set());
  /** The field open over the list: a path to go to, or a new folder's name. */
  const [field, setField] = useState<'path' | 'new' | null>(null);
  const [typed, setTyped] = useState('');
  const [fieldError, setFieldError] = useState<string | null>(null);
  const input = useRef<HTMLInputElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const going = useRef<AbortController | null>(null);

  /** Reads the folder `path`; `focus`: the person went there, and the keyboard goes on in it. */
  const go = async (path: string, focus = true): Promise<boolean> => {
    going.current?.abort();
    const abort = new AbortController();
    going.current = abort;
    setReading(true);
    try {
      const got = await hub.moves.folder(path, abort.signal);
      if (abort.signal.aborted) return false;
      if (got.path !== listing?.path) {
        setSelected(new Set());
        setFilter('');
        setDrawn(DRAWN);
      }
      hub.folder = got.path;
      // (A home folder begins with its settings' files, whose names begin with a dot: last.)
      setListing({ ...got, entries: got.entries.toSorted((a, b) => Number(a.name[0] === '.') - Number(b.name[0] === '.')) });
      setError(null);
      if (focus) list.current?.focus();
      return true;
    } catch (e) {
      if (abort.signal.aborted) return false;
      const { code = '', message = '' } = e as { code?: string; message?: string };
      const why = code === 'not_found' || code === 'permission_denied' ? t(`files.folder.${code}`) : errorText({ code, message }, 'download');
      // (A folder that can't be opened leaves the one shown.)
      if (focus && field === 'path') setFieldError(why);
      else setError(why);
      return false;
    } finally {
      if (!abort.signal.aborted) setReading(false);
    }
  };
  // Read when the panel first shows, and again when files have gone into the folder.
  useEffect(() => {
    if (shown && listing === null && !reading) void go(hub.folder, false);
  }, [shown]);
  useEffect(() => () => going.current?.abort(), []);
  const landed = hub.rows.filter((r) => r.move.direction === 'upload' && r.move.way === 'folder' && r.move.state === 'done').length;
  useEffect(() => {
    if (landed > 0 && listing !== null) void go(listing.path, false);
  }, [landed]);
  useLayoutEffect(() => input.current?.focus(), [field]);

  const close = () => {
    setField(null);
    setTyped('');
    setFieldError(null);
    list.current?.focus();
  };
  const submit = async () => {
    const value = typed.trim();
    if (value === '') return;
    if (field === 'path') {
      if (await go(value)) close();
      return;
    }
    if (value.includes('/')) {
      setFieldError(t('files.new-folder.slash'));
      return;
    }
    try {
      const path = await hub.moves.makeFolder(inside(listing!.path, value));
      if (await go(path)) close();
    } catch (e) {
      const { code = '', message = '' } = e as { code?: string; message?: string };
      setFieldError(errorText({ code, message }, 'upload'));
    }
  };
  const path = listing?.path ?? '';
  const choose = (what: 'files' | 'folder') => pick(what, (picked) => hub.send(picked, path));
  const needle = filter.trim().toLowerCase();
  const found = (listing?.entries ?? []).filter((e) => needle === '' || e.name.toLowerCase().includes(needle));
  const chosen = (listing?.entries ?? []).filter((e) => selected.has(e.name));
  const zip = chosen.length > 1 || chosen[0]?.kind === 'folder';
  const bytes = chosen.every((e) => e.kind === 'file' && e.size !== null) ? chosen.reduce((sum, e) => sum + e.size!, 0) : null;
  const all = crumbs(path);
  const hidden = all.slice(1, Math.max(1, all.length - PARTS + 1));
  const part = (c: { readonly name: string; readonly path: string }, last: boolean) => (
    <li key={c.path}>
      {last ? (
        <span aria-current="location" title={c.path}>
          {c.path === '/' ? target : c.name}
        </span>
      ) : (
        <button type="button" class="files-crumb" title={c.path} onClick={() => void go(c.path)}>
          {c.path === '/' ? target : c.name}
        </button>
      )}
    </li>
  );
  const row = (e: FolderEntry) => {
    const isDir = e.kind === 'folder';
    const acts = e.usable && (isDir || (download && e.kind === 'file'));
    const about = [e.kind === 'file' && e.size !== null ? sizeText(e.size) : null, e.modified_at === null ? null : when(e.modified_at)].filter((s) => s !== null).join(' · ');
    return (
      <li key={e.name} class="files-entry" data-testid="app-files-entry" data-kind={e.kind}>
        {download && (
          <input
            type="checkbox"
            aria-label={t('files.entry.select', { name: e.name })}
            disabled={!e.usable || e.kind === 'other'}
            checked={selected.has(e.name)}
            onChange={() => {
              const next = new Set(selected);
              if (!next.delete(e.name)) next.add(e.name);
              setSelected(next);
            }}
          />
        )}
        <button
          type="button"
          class="files-open"
          disabled={!acts}
          aria-label={acts ? t(isDir ? 'files.entry.open' : 'files.entry.download', { name: e.name }) : undefined}
          title={e.name}
          onClick={() => (isDir ? void go(inside(path, e.name)) : hub.download([inside(path, e.name)], e.name))}
        >
          <Icon icon={isDir ? folderIcon : fileIcon} />
          <span class="files-entry-words">
            <span class="files-entry-name">{e.name}</span>
            {(about !== '' || !e.usable) && <span class="files-note">{e.usable ? about : t('files.entry.unusable')}</span>}
          </span>
          {acts && !isDir && <Icon icon={downloadIcon} />}
        </button>
      </li>
    );
  };
  return (
    <>
      <div class="files-buttons">
        {upload && (
          <Button variant="primary" icon={uploadIcon} disabled={listing === null} testId="app-files-upload" onClick={() => choose('files')}>
            {t('files.upload')}
          </Button>
        )}
        <Menu
          id={`${id}-files-more`}
          testId="app-files-more"
          className="quiet icon"
          chevron={false}
          tip={t('files.more')}
          button={
            <>
              <Icon icon={ellipsis} />
              <span class="visually-hidden">{t('files.more')}</span>
            </>
          }
          items={[
            ...(upload && listing !== null
              ? [
                  { id: 'folder', text: t('files.upload.folder'), testId: 'app-files-upload-folder', onSelect: () => choose('folder') },
                  { id: 'new', text: t('files.new-folder'), testId: 'app-files-new-folder', onSelect: () => setField('new') },
                ]
              : []),
            { id: 'go', text: t('files.path.go-to'), testId: 'app-files-go-to', onSelect: () => setField('path') },
          ]}
        />
        <Button variant="quiet" icon={rotateCw} iconOnly busy={reading} label={t('files.refresh')} testId="app-files-refresh" onClick={() => void go(path, false)} />
      </div>
      {field !== null && (
        <form
          class="files-way"
          onSubmit={(e) => {
            e.preventDefault();
            void submit();
          }}
          onKeyDown={(e) => {
            if (e.key !== 'Escape') return;
            e.preventDefault();
            close();
          }}
        >
          <div class="ds-field">
            <label for={`${id}-files-field`}>{field === 'path' ? t('files.path', { target }) : t('files.new-folder.name')}</label>
            <input
              id={`${id}-files-field`}
              ref={input}
              type="text"
              autocomplete="off"
              autocapitalize="off"
              spellcheck={false}
              value={typed}
              placeholder={field === 'path' ? path : undefined}
              data-testid="app-files-field"
              aria-invalid={fieldError === null ? undefined : 'true'}
              aria-describedby={fieldError === null ? undefined : `${id}-files-field-error`}
              onInput={(e) => {
                setTyped(e.currentTarget.value);
                setFieldError(null);
              }}
            />
            <p id={`${id}-files-field-error`} role="alert" class="ds-error" data-testid="app-files-field-error" hidden={fieldError === null}>
              {fieldError ?? ''}
            </p>
          </div>
          <div class="files-buttons">
            <Button type="submit" testId="app-files-field-submit">
              {t(field === 'path' ? 'files.path.go' : 'files.new-folder.make')}
            </Button>
            <Button variant="quiet" onClick={close}>
              {t('files.do.cancel')}
            </Button>
          </div>
        </form>
      )}
      {listing !== null && (
        <nav class="folder-path" aria-label={t('files.path.label')} data-testid="app-files-path" data-path={path}>
          <ol>
            {part(all[0]!, all.length === 1)}
            {hidden.length > 0 && (
              <li>
                <Menu
                  id={`${id}-files-between`}
                  className="quiet small icon"
                  chevron={false}
                  tip={t('files.path.between')}
                  button={
                    <>
                      <Icon icon={ellipsis} />
                      <span class="visually-hidden">{t('files.path.between')}</span>
                    </>
                  }
                  items={hidden.toReversed().map((c) => ({ id: c.path, text: c.name, onSelect: () => void go(c.path) }))}
                />
              </li>
            )}
            {all.slice(Math.max(1, hidden.length + 1)).map((c, i, shownParts) => part(c, i === shownParts.length - 1))}
          </ol>
        </nav>
      )}
      <p role="alert" class="ds-error" data-testid="app-files-error" hidden={error === null}>
        {error ?? ''}
      </p>
      {(listing?.entries.length ?? 0) > MANY && (
        <div class="ds-field">
          <input
            type="search"
            aria-label={t('files.filter')}
            placeholder={t('files.filter')}
            value={filter}
            data-testid="app-files-filter"
            onInput={(e) => {
              setFilter(e.currentTarget.value);
              setDrawn(DRAWN);
            }}
          />
        </div>
      )}
      <div class="files-list" ref={list} tabIndex={-1} role="group" aria-label={t('files.list', { path })} aria-busy={reading ? 'true' : undefined} data-testid="app-files-list">
        {listing === null ? (
          error === null && <p class="files-note">{t('files.loading')}</p>
        ) : found.length === 0 ? (
          <p class="files-note">{t(needle !== '' ? 'files.filter.none' : upload ? 'files.empty.upload' : 'files.empty')}</p>
        ) : (
          <ul>{found.slice(0, drawn).map(row)}</ul>
        )}
        {found.length > drawn && (
          <Button size="small" testId="app-files-more-entries" onClick={() => setDrawn(drawn + DRAWN)}>
            {t('files.entry.more')}
          </Button>
        )}
        {listing?.more === true && found.length <= drawn && <p class="files-note">{t('files.cut')}</p>}
      </div>
      {chosen.length > 0 && (
        <div class="files-buttons" role="group" aria-label={t('files.selected', { count: chosen.length })} data-testid="app-files-selected">
          <span>{t('files.selected', { count: chosen.length }) + (bytes === null ? '' : ` · ${sizeText(bytes)}`)}</span>
          <Button
            variant="primary"
            size="small"
            testId="app-files-download"
            onClick={() => {
              hub.download(
                chosen.map((e) => inside(path, e.name)),
                chosen[0]!.name,
              );
              setSelected(new Set());
              list.current?.focus();
            }}
          >
            {t(zip ? 'files.selected.zip' : 'files.copied.download')}
          </Button>
          <Button
            variant="quiet"
            size="small"
            onClick={() => {
              setSelected(new Set());
              list.current?.focus();
            }}
          >
            {t('files.selected.clear')}
          </Button>
        </div>
      )}
    </>
  );
}

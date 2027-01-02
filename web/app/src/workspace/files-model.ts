// The Files panel's words and paths: a size, a speed and a time as a person reads them, what a
// transfer is doing or what came of it, why it failed with what to do next, and a folder's path in
// its parts. files.tsx draws them, files-hub.ts holds what they are about.

import type { FileMove, FilesCopied, FilesOffer, FileWay, FileWayOffer } from '@salsa/client';

import { has, t } from '../messages/index.ts';

const UNITS = ['files.size.kb', 'files.size.mb', 'files.size.gb', 'files.size.tb'] as const;

/** `bytes` as a person reads it: "812 bytes", "4.2 MB" (a thousand of each to the next). */
export function sizeText(bytes: number): string {
  if (bytes < 1000) return t('files.size.bytes', { count: Math.round(bytes) });
  let n = bytes;
  let unit = -1;
  // (999,950 bytes round to 1 MB, not to 1000 kB.)
  while (unit < UNITS.length - 1 && (unit < 0 || n >= 999.5)) {
    n /= 1000;
    unit++;
  }
  return t(UNITS[unit]!, { n: n < 9.95 ? String(Math.round(n * 10) / 10) : String(Math.round(n)) });
}

/** The time `seconds` take, roughly: what is left of a transfer. */
export function leftText(seconds: number): string {
  if (seconds < 55) return t('files.left.seconds', { n: Math.max(5, Math.ceil(seconds / 5) * 5) });
  const minutes = Math.round(seconds / 60);
  if (minutes < 60) return t('files.left.minutes', { n: minutes });
  return t('files.left.hours', { h: Math.floor(minutes / 60), m: minutes % 60 });
}

/** What a transfer is called: its file, its folder with how many files, or its first file and how
 * many more. */
export function nameText(move: Pick<FileMove, 'name' | 'count' | 'direction'>, folder = false): string {
  // (Several files come down as one ZIP.)
  if (move.count <= 1 || move.direction === 'download') return move.name;
  return folder ? t('files.name.folder', { name: move.name, count: move.count }) : t('files.name.more', { name: move.name, count: move.count - 1 });
}

/** What is offered to download together: a copy, or the files saved in one folder of the drive,
 * where each is an offer of its own. */
export interface Offered extends FilesCopied {
  readonly offers: readonly string[];
}

/** A computer's program that saves more than this on the drive may wait for it to be taken. */
const WAITS_BYTES = 4 * 1024 * 1024;

/** The folder of the drive a file was saved in, the one at its top; null for any other offer. */
export function savedIn(copied: FilesCopied): string | null {
  const name = copied.way === 'drive' ? (copied.names[0] ?? '') : '';
  return name.includes('/') ? name.split('/')[0]! : null;
}

/** Whether a program there is held up until the files are taken: what is saved on the drive, or sent
 * from the session's address, is not kept there, and a file of no size yet is still being written. */
export const waits = (copied: FilesCopied): boolean => copied.way === 'link' || (copied.way === 'drive' && (copied.bytes === null || copied.bytes > WAITS_BYTES));

/** `copied` as it is offered, the newest first. */
export function offeredOf(copied: readonly FilesCopied[]): Offered[] {
  const out = new Map<string, Offered>();
  for (const each of copied) {
    const folder = savedIn(each);
    const key = folder === null ? each.offer : `/${folder}`;
    const was = out.get(key);
    out.delete(key);
    out.set(key, {
      ...each,
      offers: [...(was?.offers ?? []), each.offer],
      count: each.count + (was?.count ?? 0),
      names: [...(was?.names ?? []), ...each.names].slice(0, 3),
      bytes: each.bytes === null || was?.bytes === null ? null : each.bytes + (was?.bytes ?? 0),
    });
  }
  return [...out.values()].toReversed();
}

/** What the remote computer has to download: "3 files copied on fin-01 · 2.1 GB". */
export function copiedText(copied: FilesCopied, target: string): string {
  const what = t(copied.way === 'clipboard' ? 'files.copied' : copied.way === 'drive' ? 'files.copied.drive' : 'files.copied.link', { count: copied.count, target });
  return copied.bytes === null ? what : `${what} · ${sizeText(copied.bytes)}`;
}

/** How far a transfer is: "1.2 GB of 4 GB · 45 MB/s · 1 min left". */
function progressText({ done, total, rate, left }: FileMove): string {
  // (Slower than this it has hardly moved yet: what is left of it is no guess to show.)
  const moves = rate !== null && rate >= 1000;
  return [
    total === null ? sizeText(done) : t('files.progress.of', { done: sizeText(done), total: sizeText(total) }),
    ...(moves ? [t('files.progress.rate', { size: sizeText(rate) })] : []),
    ...(!moves || left === null ? [] : [leftText(left)]),
  ].join(' · ');
}

/** Why a file didn't go, and what to do next: the catalogue's words for the codes a person can do
 * something about, else the server's own. */
export function errorText(error: { readonly code: string; readonly message: string }, direction: 'upload' | 'download'): string {
  const { code, message } = error;
  // (The computer's own words may say what to do there: that nobody is signed in, that it is locked.)
  if (code === 'target_unavailable' && message !== '') return t('files.error.unreachable', { why: message.replace(/\.$/, '') });
  for (const key of [`files.error.${code}.${direction}`, `files.error.${code}`]) if (has(key)) return t(key);
  if (message === '') return t('files.error.other');
  return sentence(message);
}

/** The server's words as a sentence of their own, after the name of the file they are about. */
export const noticeText = (name: string | null, text: string): string => (name === null ? sentence(text) : t('files.notice', { name, text: sentence(text) }));

function sentence(text: string): string {
  const said = text.charAt(0).toUpperCase() + text.slice(1);
  return /[.!?]$/.test(said) ? said : `${said}.`;
}

/** The bytes an RDP desktop's own ways take minutes for: a few MB a second, whatever the line. */
const LARGE_BYTES = 500_000_000;

/** Whether `move` waits for a desktop to read more than it does quickly. */
export const slow = (move: FileMove): boolean => move.direction === 'upload' && (move.way === 'clipboard' || move.way === 'drive') && (move.total ?? 0) >= LARGE_BYTES;

/** `move`, with what its failure comes to where the files it was of are no longer there to copy. */
export function goneText(move: FileMove, copied: readonly FilesCopied[]): FileMove {
  if (move.state !== 'failed' || move.offer === null || ['policy_refused', 'ended'].includes(move.error?.code ?? '') || copied.some((c) => c.offer === move.offer)) return move;
  return { ...move, error: { code: move.way === 'clipboard' ? 'source_gone' : 'not_found', message: '' } };
}

/** A row's second line: what the transfer is doing, or what came of it. */
export function stateText(move: FileMove, target: string): string {
  const { state, direction, way, failed } = move;
  const up = direction === 'upload';
  switch (state) {
    case 'queued':
      return t('files.state.queued');
    case 'waiting':
      if (!up) return t('files.state.starting');
      if (slow(move) && way === 'clipboard') return t('files.state.paste.slow', { target });
      return way === 'clipboard' ? t('files.state.paste', { target }) : way === 'drive' ? t('files.state.drive', { target }) : t('files.state.link', { target });
    case 'going':
      return progressText(move);
    case 'retrying':
      return t('files.state.retrying');
    case 'paused':
      return up ? t('files.state.paused', { progress: progressText({ ...move, rate: null, left: null }) }) : t('files.state.paused.download');
    case 'stranded':
      return t('files.state.stranded', { count: move.count, done: sizeText(move.done) });
    case 'cancelled':
      return t('files.state.cancelled');
    case 'failed':
      return failed.length > 1 && clash(move) ? failedText(move) : errorText(move.error ?? { code: '', message: '' }, direction);
    case 'done':
      if (failed.length > 0) return failedText(move);
      if (!up) return t('files.state.saved');
      return way !== 'folder' || move.path === null ? t('files.state.sent', { target }) : t('files.state.sent.to', { path: move.path });
  }
}

/** Whether what stopped a transfer is only that the files are there already: the person says what
 * to do with them. */
export function clash(move: FileMove): boolean {
  if (move.direction !== 'upload') return false;
  const { state, failed, error } = move;
  return (state === 'failed' ? error?.code === 'exists' : state === 'done' && failed.length > 0) && failed.every((f) => f.code === 'exists');
}

/** The files of a transfer that didn't go, whether the others did or there were none. */
function failedText(move: FileMove): string {
  const { failed, direction } = move;
  const [first] = failed;
  if (clash(move)) {
    const names = failed.slice(0, 3).map((f) => f.name).join(', ') + (failed.length > 3 ? '…' : '');
    return t(move.state === 'done' ? 'files.state.exist' : 'files.state.exist.all', { count: failed.length, names });
  }
  return t('files.state.part', { count: failed.length, name: first!.name, why: errorText(first!, direction) });
}

/** What a transfer's end says aloud: its name, then its second line. */
export function endText(move: FileMove, target: string, folder = false): string {
  return t('files.said', { name: nameText(move, folder), state: stateText(move, target) });
}

/** The way `way` of `offer`, if it goes in `direction` (either, by default) and can be used now. */
export function wayOf(offer: FilesOffer | null, way: FileWay, direction?: 'upload' | 'download'): FileWayOffer | null {
  const found = offer?.ways.find((w) => w.way === way && w.ready);
  return found === undefined || (direction !== undefined && !found[direction]) ? null : found;
}

/** Whether the target's setting lets files move in `direction` (either, by default), now or once
 * something is set up. */
export function allows(offer: FilesOffer | null, direction?: 'upload' | 'download'): boolean {
  return offer !== null && offer.ways.some((w) => w.why_not !== 'off' && (direction === undefined ? w.upload || w.download : w[direction]));
}

/** Why no way can be used now: the code of the one nearest to it, or null when one can. */
export function whyNone(offer: FilesOffer): string | null {
  if (offer.ways.some((w) => w.ready)) return null;
  const whys = offer.ways.map((w) => w.why_not).filter((w) => w != null);
  return whys.find((w) => w === 'connecting') ?? whys.find((w) => w !== 'off' && w !== 'host_refuses') ?? whys[0] ?? 'off';
}

/** A folder's path as the parts a person goes back by: the top first, each with its own path. */
export function crumbs(path: string): { readonly name: string; readonly path: string }[] {
  const out = [{ name: '/', path: '/' }];
  let at = '';
  for (const name of path.split('/').filter((p) => p !== '')) {
    at += `/${name}`;
    out.push({ name, path: at });
  }
  return out;
}

/** `name` in the folder `path`. */
export function inside(path: string, name: string): string {
  return path.endsWith('/') ? path + name : `${path}/${name}`;
}

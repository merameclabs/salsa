// The control channel's messages about files (types 21–26), all server → client and for the
// person in control alone: what there is to move, and where a transfer stands. The bytes go over
// HTTPS.

import { DecodeError } from './errors.ts';
import { type MessageWriter, collect, positive, required, string, strings, uint, utf8Length } from './message.ts';

export const FilesMsgType = {
  FilesCopied: 21,
  FilesGone: 22,
  FilesWanted: 23,
  TransferChanged: 24,
  FilesChanged: 25,
  FileNotice: 26,
} as const;

/** The longest transfer's or offer's id, way, state or code, in bytes. */
const MAX_WORD = 64;
/** The most names a FilesCopied gives. */
const MAX_NAMES = 3;
/** The longest name or notice, in bytes. */
const MAX_TEXT = 1024;

/** Files copied on the target, or written to the session's drive, to download. */
export interface FilesCopied {
  type: 'FilesCopied';
  offer: string;
  /** `clipboard` or `drive`. */
  way: string;
  /** How many there are. */
  count: number;
  /** The first ones' names, 1–3. */
  names: string[];
  /** Their sizes in all, when the host says them. */
  bytes?: number;
}

/** `offer` can no longer be downloaded. */
export interface FilesGone {
  type: 'FilesGone';
  offer: string;
}

/** The remote reads this file of an upload: send its bytes from `offset` up to `until`, and drop
 * what was being sent of it from elsewhere. */
export interface FilesWanted {
  type: 'FilesWanted';
  transfer: string;
  file: number;
  offset: number;
  until: number;
}

/** Where a transfer stands. */
export interface TransferChanged {
  type: 'TransferChanged';
  transfer: string;
  state: string;
  bytes: number;
  size?: number;
  /** Why it failed. */
  code?: string;
}

/** What `GET files` answers changed: ask again. */
export interface FilesChanged {
  type: 'FilesChanged';
}

/** What the target's side of a way refused or put off, in words. */
export interface FileNotice {
  type: 'FileNotice';
  /** The file it is about, if it is about one. */
  name?: string;
  text: string;
}

export type FilesMessage = FilesCopied | FilesGone | FilesWanted | TransferChanged | FilesChanged | FileNotice;

const bounded = (max: number) => (raw: Uint8Array): string => {
  if (raw.length === 0 || raw.length > max) throw new DecodeError('invalid_value');
  return string(raw);
};
const word = bounded(MAX_WORD);
const text = bounded(MAX_TEXT);

function names(raw: Uint8Array): string[] {
  const v = strings(raw);
  if (v.length < 1 || v.length > MAX_NAMES || v.some((n) => n.length === 0 || utf8Length(n) > MAX_TEXT)) {
    throw new DecodeError('invalid_value');
  }
  return v;
}

export function writeFilesMessage(w: MessageWriter, m: FilesMessage): void {
  switch (m.type) {
    case 'FilesCopied':
      w.string(1, m.offer).string(2, m.way).uint(3, m.count).strings(4, m.names);
      if (m.bytes !== undefined) w.uint(5, m.bytes);
      break;
    case 'FilesGone':
      w.string(1, m.offer);
      break;
    case 'FilesWanted':
      w.string(1, m.transfer).uint(2, m.file).uint(3, m.offset).uint(4, m.until);
      break;
    case 'TransferChanged':
      w.string(1, m.transfer).string(2, m.state).uint(3, m.bytes);
      if (m.size !== undefined) w.uint(4, m.size);
      if (m.code !== undefined) w.string(5, m.code);
      break;
    case 'FilesChanged':
      break;
    case 'FileNotice':
      if (m.name !== undefined) w.string(1, m.name);
      w.string(2, m.text);
      break;
  }
}

/** The message of `type`, or null when it isn't one of these. */
export function readFilesMessage(type: number, fields: Parameters<typeof collect>[0]): FilesMessage | null {
  switch (type) {
    case FilesMsgType.FilesCopied: {
      const f = collect(fields, { 1: word, 2: word, 3: positive, 4: names, 5: uint });
      const m: FilesCopied = {
        type: 'FilesCopied',
        offer: required(f.get(1) as string | undefined),
        way: required(f.get(2) as string | undefined),
        count: required(f.get(3) as number | undefined),
        names: required(f.get(4) as string[] | undefined),
      };
      const size = f.get(5) as number | undefined;
      if (size !== undefined) m.bytes = size;
      return m;
    }
    case FilesMsgType.FilesGone: {
      const f = collect(fields, { 1: word });
      return { type: 'FilesGone', offer: required(f.get(1) as string | undefined) };
    }
    case FilesMsgType.FilesWanted: {
      const f = collect(fields, { 1: word, 2: uint, 3: uint, 4: uint });
      return {
        type: 'FilesWanted',
        transfer: required(f.get(1) as string | undefined),
        file: required(f.get(2) as number | undefined),
        offset: required(f.get(3) as number | undefined),
        until: required(f.get(4) as number | undefined),
      };
    }
    case FilesMsgType.TransferChanged: {
      const f = collect(fields, { 1: word, 2: word, 3: uint, 4: uint, 5: word });
      const m: TransferChanged = {
        type: 'TransferChanged',
        transfer: required(f.get(1) as string | undefined),
        state: required(f.get(2) as string | undefined),
        bytes: required(f.get(3) as number | undefined),
      };
      const size = f.get(4) as number | undefined;
      if (size !== undefined) m.size = size;
      const code = f.get(5) as string | undefined;
      if (code !== undefined) m.code = code;
      return m;
    }
    case FilesMsgType.FilesChanged:
      collect(fields, {});
      return { type: 'FilesChanged' };
    case FilesMsgType.FileNotice: {
      const f = collect(fields, { 1: text, 2: text });
      const m: FileNotice = { type: 'FileNotice', text: required(f.get(2) as string | undefined) };
      const name = f.get(1) as string | undefined;
      if (name !== undefined) m.name = name;
      return m;
    }
    default:
      return null;
  }
}

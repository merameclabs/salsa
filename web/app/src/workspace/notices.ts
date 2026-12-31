// Notices' words, with no DOM: a `NoticeDetail` (the library's `notice`
// event, or the workspace's own for the Session menu's Paste and Full screen) to its message in the
// catalogue. Null for those that make no toast: a clipboard write that was allowed (the
// `salsa-clipboard` event decides), and a blocked `recording`, a `locking` freeze and a paused
// `picture`, each of which the bar's line says while it lasts.

import type { MessageKey, Params } from '../messages/index.ts';

/** What `noticeMessage` reads: the library's `NoticeDetail`, or the workspace's own `failed`. */
export interface Notice {
  readonly kind: string;
  readonly action: 'allowed' | 'blocked' | 'failed';
  readonly detail: string | null;
}

export interface NoticeMessage {
  readonly key: MessageKey;
  readonly params?: Params;
}

/** The reasons a desktop gives for a refused paste, and for a refused copy out: the reason alone
 * for the text, and `REASON:html` or `REASON:image` for the format it names (the rich
 * clipboard: that format was left out, or was all there was). */
const TO_REMOTE: Readonly<Record<string, MessageKey>> = {
  policy: 'notice.clipboard_to_remote.policy',
  'policy:html': 'notice.clipboard_to_remote.policy.html',
  'policy:image': 'notice.clipboard_to_remote.policy.image',
  size: 'notice.clipboard_to_remote.size',
  'size:html': 'notice.clipboard_to_remote.size.html',
  'size:image': 'notice.clipboard_to_remote.size.image',
  unsupported: 'notice.clipboard_to_remote.unsupported',
  'unsupported:html': 'notice.clipboard_to_remote.unsupported.html',
  'unsupported:image': 'notice.clipboard_to_remote.unsupported.image',
  read: 'notice.clipboard_to_remote.read',
  empty: 'notice.clipboard_to_remote.empty',
  // The installation's DLP webhook refuses a whole paste, whatever its formats.
  dlp: 'notice.clipboard_to_remote.dlp',
  'dlp:html': 'notice.clipboard_to_remote.dlp',
  'dlp:image': 'notice.clipboard_to_remote.dlp',
};
const FROM_REMOTE: Readonly<Record<string, MessageKey>> = {
  policy: 'notice.clipboard_from_remote.policy',
  'policy:html': 'notice.clipboard_from_remote.policy.html',
  'policy:image': 'notice.clipboard_from_remote.policy.image',
  size: 'notice.clipboard_from_remote.size',
  'size:html': 'notice.clipboard_from_remote.size.html',
  'size:image': 'notice.clipboard_from_remote.size.image',
  'unsupported:html': 'notice.clipboard_from_remote.unsupported.html',
  'unsupported:image': 'notice.clipboard_from_remote.unsupported.image',
  rate: 'notice.clipboard_from_remote.rate',
  dlp: 'notice.clipboard_from_remote.dlp',
  'dlp:html': 'notice.clipboard_from_remote.dlp',
  'dlp:image': 'notice.clipboard_from_remote.dlp',
};

/** A notice's message, or null when it makes no toast. */
export function noticeMessage(notice: Notice): NoticeMessage | null {
  const d = notice.detail ?? '';
  switch (`${notice.kind}/${notice.action}`) {
    case 'clipboard_write/blocked':
      return { key: 'notice.clipboard_write.blocked' };
    case 'clipboard_write/allowed':
      return null;
    case 'clipboard_read/blocked':
      return { key: 'notice.clipboard_read.blocked' };
    case 'hyperlink/blocked':
      return { key: 'notice.hyperlink.blocked', params: { detail: d } };
    case 'file_transfer/blocked':
      return { key: 'notice.file_transfer.blocked', params: { detail: d } };
    case 'graphics/blocked':
      return { key: 'notice.graphics.blocked', params: { detail: d } };
    case 'recording/blocked':
      return null;
    case 'recording/allowed':
      return { key: 'notice.recording.allowed' };
    // The outage model's freeze: the session's bar says it while it lasts.
    case 'locking/blocked':
      return null;
    case 'locking/allowed':
      return { key: 'notice.locking.allowed' };
    // A desktop's paused picture (D6): the session's bar says it while it lasts.
    case 'picture/blocked':
    case 'picture/allowed':
      return null;
    case 'clipboard_to_remote/blocked': {
      const key = TO_REMOTE[d];
      return key === undefined ? { key: 'notice.clipboard_to_remote.other', params: { detail: d } } : { key };
    }
    case 'clipboard_from_remote/blocked': {
      const key = FROM_REMOTE[d];
      return key === undefined ? { key: 'notice.clipboard_from_remote.other', params: { detail: d } } : { key };
    }
    case 'fullscreen/failed':
      return { key: 'notice.fullscreen.failed' };
    default: {
      const kind = notice.kind.replaceAll('_', ' ');
      const allowed = notice.action === 'allowed';
      if (d === '') return { key: allowed ? 'notice.allowed' : 'notice.blocked', params: { kind } };
      return { key: allowed ? 'notice.allowed.detail' : 'notice.blocked.detail', params: { kind, detail: d } };
    }
  }
}

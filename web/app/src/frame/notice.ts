// The iframe page's one line: what it says of a session that isn't open (connecting, ended, never
// opened), in the middle of the frame, with at most one thing to do about it. The host's page
// hears the same state by message (`salsa:status`) and may say more around the frame; the line is
// for the person who looks at the frame alone.

import type { SessionStatus } from '@salsa/client';

import { type FrameMessageKey, t, why } from './messages/en.ts';

/** What the line says, and the one action beside it (its label's key), or none. */
export interface Line {
  readonly text: string;
  readonly action: FrameMessageKey | null;
  /** Something is under way: the line has the waiting dot. */
  readonly busy: boolean;
  /** The session's last picture is behind the line, dimmed: it was open. Otherwise there is
   * nothing to see yet, and the line stands on the box's plain colour. */
  readonly over: boolean;
}

/** The line for a session element's `status`, or null while the session itself is what the
 * person sees (open, or asking for something). `opened`: the session was open before; an end
 * after that is a plain end, whatever ended it, and one that never opened says why (`error`, the
 * status's code, in `says`'s words). `again`: the frame can open it again. */
export function lineFor(status: SessionStatus, error: string | null, opened: boolean, again: boolean, says: (code: string) => string = why): Line | null {
  switch (status) {
    case 'open':
    case 'prompt':
      return null;
    case 'idle':
    case 'connecting':
      return { text: t('frame.connecting'), action: null, busy: true, over: false };
    case 'reconnecting':
      return { text: t('frame.reconnecting'), action: null, busy: true, over: true };
    case 'closed':
    case 'error':
      if (!opened && error !== null) return { text: t('frame.failed', { why: says(error) }), action: again ? 'frame.retry' : null, busy: false, over: false };
      return { text: t('frame.ended'), action: again ? 'frame.reconnect' : null, busy: false, over: opened };
  }
}

/** The line's element: its words (a status, so a screen reader says each change) and its button,
 * which `act` answers. */
export function noticeElement(line: Line, act: () => void): HTMLElement {
  const box = document.createElement('div');
  box.className = 'frame-notice';
  box.classList.toggle('frame-notice-over', line.over);
  box.dataset['testid'] = 'frame-notice';
  const card = document.createElement('div');
  card.className = 'frame-notice-card';
  const text = document.createElement('p');
  text.setAttribute('role', 'status');
  text.dataset['testid'] = 'frame-notice-text';
  if (line.busy) text.className = 'frame-notice-busy';
  text.textContent = line.text;
  card.append(text);
  if (line.action !== null) {
    const button = document.createElement('button');
    button.type = 'button';
    button.dataset['testid'] = 'frame-notice-action';
    button.textContent = t(line.action);
    button.addEventListener('click', act);
    card.append(button);
  }
  box.append(card);
  return box;
}

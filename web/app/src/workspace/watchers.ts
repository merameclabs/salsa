// The watchers' line a session shows: who else is attached to it, the one in
// control and you marked. With no DOM, so that a unit test reads it (the old
// page's test of its line is here).

import type { WatchersDetail } from '@salsa/client';

import { t } from '../messages/index.ts';

/** "Watching (COUNT): NAME (in control), NAME (you)…", and " and N more" when the server lists
 * fewer than are attached; `null` (no line) while it is alone, or before the first list. A name is
 * text, never markup. */
export function watchersText(w: WatchersDetail | null): string | null {
  if (w === null || w.count < 2) return null;
  const names = w.participants
    .map((p) => {
      const control = p.role === 'controller';
      if (control && p.you) return t('session.watchers.both', { name: p.name });
      if (control) return t('session.watchers.controller', { name: p.name });
      return p.you ? t('session.watchers.you', { name: p.name }) : p.name;
    })
    .join(', ');
  const more = w.count - w.participants.length;
  return more > 0 ? t('session.watchers.more', { count: w.count, names, more }) : t('session.watchers', { count: w.count, names });
}

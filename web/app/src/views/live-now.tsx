// What is live now: how many sessions are running, read once (one session's page and the count),
// with a link to the live sessions. On an admin's home, and in their Inbox when no agent that acts
// for them has a session. Nothing shows for anyone else, or when the read fails; nor on home
// (`quiet`) while no session is live: the navigation has Live sessions, and a line that says none
// is one more to read before the targets.

import { useContext, useLayoutEffect, useState } from 'preact/hooks';

import { api } from '../api.ts';
import { t } from '../messages/index.ts';
import { href } from '../routes.ts';
import { User } from './user.ts';

export function LiveNow({ quiet = false }: { readonly quiet?: boolean }) {
  const { user } = useContext(User);
  const admin = user.state === 'ready' && user.me.admin;
  const [count, setCount] = useState<number | null>(null);
  // Asked as home is placed, not after its first frame.
  useLayoutEffect(() => {
    if (!admin) return;
    let alive = true;
    api.liveSessionList({ limit: 1 }).then(
      (page) => {
        if (alive) setCount(page.total);
      },
      () => {},
    );
    return () => {
      alive = false;
    };
  }, [admin]);
  if (!admin || count === null || (quiet && count === 0)) return null;
  return (
    <p class="view-text">
      <span data-testid="app-live-now-count">{t('live.home', { count })}</span>{' '}
      <a href={href({ view: 'live' })} data-testid="app-live-now-link">
        {t('live.home.link')}
      </a>
    </p>
  );
}

// What is live now: on an admin's home, how many sessions are running, read once (one
// session's page and the count), with a link to the live sessions. Nothing
// shows for anyone else, or when the read fails.

import { useContext, useLayoutEffect, useState } from 'preact/hooks';

import { api } from '../api.ts';
import { t } from '../messages/index.ts';
import { href } from '../routes.ts';
import { User } from './user.ts';

export function LiveNow() {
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
  if (!admin || count === null) return null;
  return (
    <p data-testid="app-live-now" class="view-text">
      <span data-testid="app-live-now-count">{t('live.home', { count })}</span>{' '}
      <a href={href({ view: 'live' })} data-testid="app-live-now-link">
        {t('live.home.link')}
      </a>
    </p>
  );
}

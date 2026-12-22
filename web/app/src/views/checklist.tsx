// The checklist on home: "Set up this server", for an admin who
// signed in, while one of its items is open and this browser hasn't hidden it. It reads
// `GET /auth/methods`, `admin_target_list?limit=1` and `admin_role_list` (its first page: enough to
// find a role with an email and a target), and `checklist.ts` decides each item. A failed read shows
// nothing: the checklist is a help, not a view.
//
// Its progress, in words and as a bar, and each item's state by an icon beside
// its word.

import { useContext, useLayoutEffect, useState } from 'preact/hooks';

import { api } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { Icon } from '../ds/icon.tsx';
import { circle, circleCheck } from '../ds/icons.ts';
import { forMe, HIDDEN_KEY, type Item, ITEMS, itemsDone, open } from '../checklist.ts';
import { t } from '../messages/index.ts';
import { href } from '../routes.ts';
import { signInMethods } from '../sign-in.ts';
import { User } from './user.ts';

function hidden(): string | null {
  try {
    return localStorage.getItem(HIDDEN_KEY);
  } catch {
    return null;
  }
}

const WORDS = {
  idp: 'checklist.idp',
  target: 'checklist.target',
  people: 'checklist.people',
} as const;

const LINKS: Readonly<Record<Item, string | null>> = {
  idp: null,
  target: href({ view: 'admin-new', from: null }),
  people: href({ view: 'admin-users', q: '' }),
};

export function Checklist() {
  const { user } = useContext(User);
  const wanted = user.state === 'ready' && forMe(user.me, hidden());
  const [done, setDone] = useState<Readonly<Record<Item, boolean>> | null>(null);
  const [gone, setGone] = useState(false);

  // Asked as home is placed, not after its first frame.
  useLayoutEffect(() => {
    if (!wanted) return undefined;
    let live = true;
    Promise.all([signInMethods(), api.adminTargetList({ limit: 1 }), api.adminRoleList()]).then(
      ([methods, targets, roles]) => live && setDone(itemsDone({ methods, targets, roles })),
      () => {},
    );
    return () => {
      live = false;
    };
  }, [wanted]);

  if (!wanted || gone || done === null || !open(done)) return null;

  const hide = () => {
    try {
      localStorage.setItem(HIDDEN_KEY, '1');
    } catch {
      // A browser that keeps nothing hides it for this page alone.
    }
    setGone(true);
    document.querySelector<HTMLElement>('salsa-targets')?.focus();
  };

  const finished = ITEMS.filter((item) => done[item]).length;
  return (
    <section class="checklist" data-testid="app-checklist" aria-labelledby="app-checklist-title">
      <div class="checklist-head">
        <h2 id="app-checklist-title">{t('checklist.title')}</h2>
        <span class="checklist-progress" data-testid="app-checklist-progress">
          {t('checklist.progress', { done: finished, all: ITEMS.length })}
        </span>
      </div>
      <progress class="checklist-bar" value={finished} max={ITEMS.length} aria-labelledby="app-checklist-title" />
      <ul>
        {ITEMS.map((item) => {
          const link = LINKS[item];
          return (
            <li key={item} data-testid={`app-checklist-${item}`} data-done={done[item] ? 'true' : 'false'}>
              <span class="checklist-status">
                <Icon icon={done[item] ? circleCheck : circle} />
                <span class="checklist-status-word">{t(done[item] ? 'checklist.done' : 'checklist.open')}</span>
              </span>{' '}
              {!done[item] && link !== null ? (
                <a href={link} data-testid={`app-checklist-${item}-link`}>
                  {t(WORDS[item])}
                </a>
              ) : (
                <span>{t(WORDS[item])}</span>
              )}
              {!done[item] && item === 'idp' && <p class="view-text">{t('checklist.idp.text')}</p>}
            </li>
          );
        })}
      </ul>
      <p>
        <Button testId="app-checklist-hide" onClick={hide}>
          {t('checklist.hide')}
        </Button>
      </p>
    </section>
  );
}

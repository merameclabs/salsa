// The checklist on home: "Set up this server", for an admin who
// signed in, while one of its items is open and this browser hasn't hidden it. It reads
// `admin_target_list?limit=1`, `admin_provider_list` and `admin_role_list` (its first page: enough to
// find a role with an email and a target), and `checklist.ts` decides each item. A failed read shows
// nothing: the checklist is a help, not a view.
//
// Its progress, in words and as a bar. Each item is its state (an icon, with its word for a screen
// reader), what to do (a link while it is open) and what it is for; a done one is quiet. Hide, at
// the head's end, puts the list away on this browser.

import { useContext, useLayoutEffect, useState } from 'preact/hooks';

import { askOnClick } from '../admin/ask.ts';
import { api } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { Icon } from '../ds/icon.tsx';
import { circle, circleCheck } from '../ds/icons.ts';
import { forMe, HIDDEN_KEY, type Item, ITEMS, itemsDone, open } from '../checklist.ts';
import { type MessageKey, t } from '../messages/index.ts';
import { href } from '../routes.ts';
import { User } from './user.ts';

function hidden(): string | null {
  try {
    return localStorage.getItem(HIDDEN_KEY);
  } catch {
    return null;
  }
}

const WORDS = {
  target: 'checklist.target',
  provider: 'checklist.provider',
  people: 'checklist.people',
} as const satisfies Record<string, MessageKey>;

/** What each item is for, after its words. */
const WHY = {
  target: 'checklist.target.why',
  provider: 'checklist.provider.why',
  people: 'checklist.people.why',
} as const satisfies Record<string, MessageKey>;

const LINKS: Readonly<Record<Item, string>> = {
  target: href({ view: 'admin-new', from: null }),
  provider: href({ view: 'admin-providers' }),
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
    Promise.all([api.adminTargetList({ limit: 1 }), api.adminProviderList(), api.adminRoleList()]).then(
      ([targets, providers, roles]) => live && setDone(itemsDone({ targets, providers, roles })),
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
        <Button variant="quiet" size="small" testId="app-checklist-hide" label={t('checklist.hide.label')} onClick={hide}>
          {t('checklist.hide')}
        </Button>
      </div>
      <progress class="checklist-bar" value={finished} max={ITEMS.length} aria-labelledby="app-checklist-title" />
      <ul>
        {ITEMS.map((item) => (
          <li key={item} data-testid={`app-checklist-${item}`} data-done={done[item] ? 'true' : 'false'}>
            <span class="checklist-status">
              <Icon icon={done[item] ? circleCheck : circle} />
              <span class="visually-hidden">{t(done[item] ? 'checklist.done' : 'checklist.open')}</span>
            </span>
            <span class="checklist-item">
              {done[item] ? (
                <span class="checklist-what">{t(WORDS[item])}</span>
              ) : (
                <a class="checklist-what" href={LINKS[item]} data-testid={`app-checklist-${item}-link`} {...(item === 'provider' ? { onClick: askOnClick('provider') } : {})}>
                  {t(WORDS[item])}
                </a>
              )}
              <span class="checklist-why">{t(WHY[item])}</span>
            </span>
          </li>
        ))}
      </ul>
    </section>
  );
}

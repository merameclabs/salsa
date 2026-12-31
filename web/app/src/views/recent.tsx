// Recent targets on home, as Guacamole's Recent Connections: the targets the
// person opened last, newest first, from the server's own record of their sessions
// (`recent_target_list`: the audit log's `session.opened`), so they follow the person to another
// browser. `useRecentTargets` reads them once, when the preferences have been read and
// `recent_targets` is on (the default), and gives what home shows: nothing (null) while it loads,
// when the person has opened nothing they may still use, when the preference is off, when the read
// fails (the list of every target is below it), or while home's search has text (`hidden`): the
// search's matches are what home shows then. Home heads its full list "All targets" while Recent
// shows, so the one doesn't run on into the other. Each is drawn as the list's cards are:
// its kind's icon, its name, its kind and its host on one muted line, the word Open (the card's
// link drawn as its action: a press anywhere on the card opens) and Give a task, which chooses it
// in home's task box.

import type { RecentTarget } from '@salsa/api';
import { useContext, useLayoutEffect, useState } from 'preact/hooks';

import { api } from '../api.ts';
import { t } from '../messages/index.ts';
import { Icon } from '../ds/icon.tsx';
import { monitor, squareTerminal } from '../ds/icons.ts';
import { Prefs } from '../preferences.ts';
import { noteTargets } from '../known-targets.ts';
import { href } from '../routes.ts';

/** The recent targets home shows, or null when it shows none. */
export function useRecentTargets(hidden: boolean): readonly RecentTarget[] | null {
  const { preferences, read } = useContext(Prefs);
  const shown = read && preferences.recent_targets;
  const [items, setItems] = useState<readonly RecentTarget[] | null>(null);
  // Asked as home is placed, not after its first frame.
  useLayoutEffect(() => {
    if (!shown) {
      setItems(null);
      return undefined;
    }
    let alive = true;
    api.recentTargetList().then(
      (list) => {
        noteTargets(list.items);
        if (alive) setItems(list.items);
      },
      () => {},
    );
    return () => {
      alive = false;
    };
  }, [shown]);
  if (!shown || hidden || items === null || items.length === 0) return null;
  return items;
}

/** The targets opened last; with `onTask`, each has Give a task. */
export function RecentTargets({ items, onTask }: { readonly items: readonly RecentTarget[]; readonly onTask?: (target: string) => void }) {
  return (
    <section class="recent" data-testid="app-recent" aria-labelledby="app-recent-title">
      <h2 id="app-recent-title">{t('home.recent.title')}</h2>
      <ul class="targets" data-testid="app-recent-list">
        {items.map((target) => (
          <li key={target.name}>
            <a href={href({ view: 'session', target: target.name })} data-testid={`app-recent-target-${target.name}`}>
              <Icon icon={target.kind === 'ssh' ? squareTerminal : monitor} />
              <span class="target-words">
                <span>{target.name}</span>
                <span class="target-meta">
                  <span>{t(`kind.${target.kind}`)}</span>
                  {target.host ? <span>{target.host}</span> : null}
                </span>
              </span>
            </a>
            <div class="target-actions">
              {/* Not in the accessibility tree: the link is named by its target, and is what opens. */}
              <span class="ds-button small target-open" aria-hidden="true">
                {t('home.open')}
              </span>
              {onTask !== undefined && (
                <button type="button" class="ds-button small quiet target-task" data-testid={`app-recent-task-${target.name}`} aria-label={t('home.task.give.label', { target: target.name })} onClick={() => onTask(target.name)}>
                  {t('home.task.give')}
                </button>
              )}
            </div>
          </li>
        ))}
      </ul>
    </section>
  );
}

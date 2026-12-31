// The agents' sub-navigation (Agents' access): Agents (those with a key of their own), Providers,
// Clients, Tokens, Policy and Settings, the current one marked, as People's is. Its words are short:
// each page's own title says the rest (LLM providers, Hosted clients, Connector tokens).

import { useLayoutEffect, useRef } from 'preact/hooks';

import type { MessageKey } from '../messages/index.ts';
import { t } from '../messages/index.ts';
import { type Route, href } from '../routes.ts';

type Current = 'principals' | 'providers' | 'clients' | 'tokens' | 'policy' | 'settings';

const ITEMS: readonly (readonly [Current, Route, MessageKey])[] = [
  ['principals', { view: 'admin-agents' }, 'agents.nav.principals'],
  ['providers', { view: 'admin-providers' }, 'agents.tab.providers'],
  ['clients', { view: 'admin-clients' }, 'agents.tab.clients'],
  ['tokens', { view: 'admin-tokens' }, 'agents.tab.tokens'],
  ['policy', { view: 'admin-policy' }, 'agents.nav.policy'],
  ['settings', { view: 'admin-settings' }, 'agents.nav.settings'],
];

export function AgentsNav({ current }: { readonly current: Current }) {
  // Where the row scrolls (a phone's width), the current page's link is in sight: from the page's
  // first picture, not a moment after it.
  const nav = useRef<HTMLElement>(null);
  useLayoutEffect(() => {
    nav.current?.querySelector('[aria-current]')?.scrollIntoView({ block: 'nearest', inline: 'nearest' });
  }, [current]);
  return (
    <nav class="people-nav" aria-label={t('agents.nav')} ref={nav}>
      <ul>
        {ITEMS.map(([id, route, label]) => (
          <li key={id}>
            <a href={href(route)} data-testid={`app-agents-nav-${id}`} aria-current={current === id ? 'page' : undefined}>
              {t(label)}
            </a>
          </li>
        ))}
      </ul>
    </nav>
  );
}

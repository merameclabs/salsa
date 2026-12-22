// The agents' sub-navigation (Agents' access): Service principals, LLM providers (Agents in the app), Hosted
// clients, Connector tokens, Policy and Settings, the current one marked, as People's is.

import type { MessageKey } from '../messages/index.ts';
import { t } from '../messages/index.ts';
import { type Route, href } from '../routes.ts';

type Current = 'principals' | 'providers' | 'clients' | 'tokens' | 'policy' | 'settings';

const ITEMS: readonly (readonly [Current, Route, MessageKey])[] = [
  ['principals', { view: 'admin-agents' }, 'agents.nav.principals'],
  ['providers', { view: 'admin-providers' }, 'agents.nav.providers'],
  ['clients', { view: 'admin-clients' }, 'agents.nav.clients'],
  ['tokens', { view: 'admin-tokens' }, 'agents.nav.tokens'],
  ['policy', { view: 'admin-policy' }, 'agents.nav.policy'],
  ['settings', { view: 'admin-settings' }, 'agents.nav.settings'],
];

export function AgentsNav({ current }: { readonly current: Current }) {
  return (
    <nav class="people-nav" aria-label={t('agents.nav')} data-testid="app-agents-nav">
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

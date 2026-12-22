// What the people's views share: the sub-navigation between Users and
// Roles.

import { t } from '../messages/index.ts';
import { href } from '../routes.ts';

/** "People": Users and Roles, the current one marked. */
export function PeopleNav({ current }: { readonly current: 'users' | 'roles' }) {
  return (
    <nav class="people-nav" aria-label={t('people.nav')} data-testid="app-admin-people-nav">
      <ul>
        <li>
          <a href={href({ view: 'admin-users', q: '' })} data-testid="app-admin-people-users" aria-current={current === 'users' ? 'page' : undefined}>
            {t('people.users')}
          </a>
        </li>
        <li>
          <a href={href({ view: 'admin-roles' })} data-testid="app-admin-people-roles" aria-current={current === 'roles' ? 'page' : undefined}>
            {t('people.roles')}
          </a>
        </li>
      </ul>
    </nav>
  );
}

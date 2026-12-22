// Users: the people who have signed in, in a table, searched by email or name
// (the URL's `q`, as Connections' search is), with Show more and a live count. Each name links to the
// user's page. Invite a person, and the invitations not yet used below the users
// (admin/invitations.tsx). Invite a person is the page header's (the
// shell's, through admin/ask.ts); a user's status is a pill, and long values wrap.

import type { AdminUser } from '@salsa/api';
import { useEffect, useState } from 'preact/hooks';

import { api } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { EmptyState } from '../ds/empty-state.tsx';
import { Field } from '../ds/field.tsx';
import { users as usersIcon } from '../ds/icons.ts';
import { StatusPill } from '../ds/pill.tsx';
import { Table } from '../ds/table.tsx';
import { t } from '../messages/index.ts';
import { useWanted } from '../intent.ts';
import { href } from '../routes.ts';
import { ErrorState, Loading } from '../views/states.tsx';
import { when } from '../when.ts';
import { useAsked } from './ask.ts';
import { takeFlash } from './common.ts';
import { InviteDialog, Invitations } from './invitations.tsx';
import { usePages } from './pages.ts';
import { PeopleNav } from './people.tsx';

function search(q: string): { q?: string } {
  return q === '' ? {} : { q };
}

/** How a user is named: their name, else their email, else their id. */
export function nameOf(user: AdminUser): string {
  return user.name ?? user.email ?? user.id;
}

export function Users({ q: initial }: { readonly q: string }) {
  const [q, setQ] = useState(initial);
  const { list, busy, load, more } = usePages<AdminUser>((text, after) => api.adminUserList({ ...search(text), ...after }));
  const [inviting, setInviting] = useState(false);
  // The palette's Invite a person: the dialog opens here.
  useWanted('invite', true, () => setInviting(true));
  const [invited, setInvited] = useState(0);
  // A person's page says here that it removed them (admin roles).
  const [status, setStatus] = useState(takeFlash);
  useAsked('invite', () => {
    setStatus('');
    setInviting(true);
  });
  useEffect(() => load(q), []);

  const onSearch = (text: string) => {
    setQ(text);
    history.replaceState(null, '', href({ view: 'admin-users', q: text }));
    load(text);
  };

  return (
    <>
      <PeopleNav current="users" />
      <div class="admin-top">
        <div role="search">
          <Field id="app-admin-users-search" type="search" label={t('users.search.label')} value={q} onInput={onSearch} />
        </div>
      </div>
      <p role="status" data-testid="app-admin-users-status" class="admin-status">
        {status}
      </p>
      <p role="status" data-testid="app-admin-users-count" class="view-text">
        {list.state === 'ready' ? t('users.count', { count: list.items.length }) : ''}
      </p>
      {list.state === 'loading' && <Loading />}
      {list.state === 'error' && <ErrorState message={list.message} onRetry={() => load(q)} />}
      {list.state === 'ready' && (
        <>
          {list.items.length === 0 && list.q === '' && <EmptyState icon={usersIcon} text={t('users.empty')} hint={t('users.empty.hint')} testId="app-admin-users-empty" />}
          {list.items.length === 0 && list.q !== '' && <p data-testid="app-admin-users-empty">{t('users.none-match', { q: list.q })}</p>}
          {list.items.length > 0 && (
            <Table
              id="app-admin-users-table"
              wraps
              caption={t('users.table.caption')}
              columns={[
                t('users.table.name'),
                t('users.table.email'),
                t('users.table.sign-in'),
                t('users.table.roles'),
                t('users.table.last'),
                t('users.table.status'),
              ]}
              rows={list.items.map((user) => ({
                key: user.id,
                header: (
                  <a href={href({ view: 'admin-user', id: user.id })} data-testid={`app-admin-user-${user.id}`}>
                    {nameOf(user)}
                  </a>
                ),
                cells: [
                  user.email ?? '',
                  t(user.kind === 'local' ? 'users.sign-in.local' : 'users.sign-in.oidc'),
                  user.settings.roles.length === 0 ? t('users.roles.none') : user.settings.roles.join(', '),
                  when(user.last_login_at),
                  <StatusPill tone={user.settings.disabled ? 'neutral' : 'success'} testId={`app-admin-user-${user.id}-status`}>
                    {t(user.settings.disabled ? 'users.status.off' : 'users.status.active')}
                  </StatusPill>,
                ],
              }))}
            />
          )}
          {list.next !== null && (
            <p>
              <Button testId="app-admin-users-more" busy={busy} onClick={more}>
                {t('users.more')}
              </Button>
            </p>
          )}
        </>
      )}
      <Invitations version={invited} onStatus={setStatus} />
      <InviteDialog
        open={inviting}
        onClose={() => setInviting(false)}
        onMade={(made) => {
          setStatus(t('users.invitations.made', { email: made.invitation.email }));
          setInvited((n) => n + 1);
        }}
      />
    </>
  );
}

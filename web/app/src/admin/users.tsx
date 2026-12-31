// Users: the people who have signed in, in a table, searched by email or name
// (the URL's `q`, as Connections' search is), with Show more and a live count beside the search.
// A row is who (their name, a link to their page, with their email under it), their roles, when
// they last signed in and their status, a pill; long values wrap. Invite a person, and the
// invitations not yet used below the users (admin/invitations.tsx). Invite a person is the page
// header's (the shell's, through admin/ask.ts), and the empty list's.

import type { AdminUser } from '@salsa/api';
import { useEffect, useState } from 'preact/hooks';

import { api } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { EmptyState } from '../ds/empty-state.tsx';
import { Field } from '../ds/field.tsx';
import { plus, users as usersIcon } from '../ds/icons.ts';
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
          <Field id="app-admin-users-search" type="search" label={t('users.search.label')} value={q} onInput={onSearch} compact />
        </div>
        <p role="status" data-testid="app-admin-users-count" class="admin-count">
          {list.state === 'ready' && (list.items.length > 0 || list.q !== '') ? t('users.count', { count: list.items.length }) : ''}
        </p>
      </div>
      <p role="status" data-testid="app-admin-users-status" class="admin-status">
        {status}
      </p>
      {list.state === 'loading' && <Loading />}
      {list.state === 'error' && <ErrorState message={list.message} onRetry={() => load(q)} />}
      {list.state === 'ready' && (
        <>
          {list.items.length === 0 && list.q === '' && (
            <EmptyState
              icon={usersIcon}
              text={t('users.empty')}
              hint={t('users.empty.hint')}
              testId="app-admin-users-empty"
              action={
                <Button icon={plus} testId="app-admin-users-empty-invite" onClick={() => setInviting(true)}>
                  {t('users.invite')}
                </Button>
              }
            />
          )}
          {list.items.length === 0 && list.q !== '' && <p data-testid="app-admin-users-empty">{t('users.none-match', { q: list.q })}</p>}
          {list.items.length > 0 && (
            <Table
              id="app-admin-users-table"
              wraps
              caption={t('users.table.caption')}
              captionHidden
              columns={[t('users.table.name'), t('users.table.roles'), t('users.table.last'), t('users.table.status')]}
              rows={list.items.map((user) => ({
                key: user.id,
                header: (
                  <span class="admin-two">
                    <a href={href({ view: 'admin-user', id: user.id })} data-testid={`app-admin-user-${user.id}`}>
                      {nameOf(user)}
                    </a>
                    {user.email !== null && user.email !== nameOf(user) && <span class="admin-two-more">{user.email}</span>}
                  </span>
                ),
                cells: [
                  user.settings.roles.length === 0 ? <span class="admin-none">{t('users.roles.none')}</span> : user.settings.roles.join(', '),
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
              <Button busy={busy} onClick={more} testId="app-users-more">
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

// Roles: every role a grant, a service principal or a
// target holds (under its name, the kind of admin it makes, if any), with who and what holds it,
// and a link to each target's editor (on a phone, without the agents' column). A role exists while
// something holds it: an admin gives one to a user on their page, and to a target in Connections.
// Grant a role to an email, whether or not anyone has signed in with it
// (admin/invitations.tsx); the list is read again after it. The line on
// what a role is and Grant a role to an email are the page header's (the shell's, through
// admin/ask.ts). Each kind of holder is its first ten names and how many
// there are; a role's connections past those are read a page at a time with Show more.

import type { Role } from '@salsa/api';
import type { ComponentChildren } from 'preact';
import { useEffect, useState } from 'preact/hooks';

import { api } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { EmptyState } from '../ds/empty-state.tsx';
import { users } from '../ds/icons.ts';
import { Table } from '../ds/table.tsx';
import { t } from '../messages/index.ts';
import { href } from '../routes.ts';
import { useMoreFocus } from '../views/folders.tsx';
import { ErrorState, Loading } from '../views/states.tsx';
import { useAsked } from './ask.ts';
import { GrantDialog } from './invitations.tsx';
import { usePages } from './pages.ts';
import { PeopleNav } from './people.tsx';

function names(items: readonly string[], count: number): ComponentChildren {
  if (items.length === 0) return <span class="admin-none">{t('roles.none')}</span>;
  const shown = items.join(', ');
  return count > items.length ? t('roles.and-more', { names: shown, count: count - items.length }) : shown;
}

/** A role's connections, as links: the first ten of the role's entry, then a page at a time of the
 * admin's list of connections for the role, from its first, while there are more. */
function RoleTargets({ role, onFailed }: { readonly role: Role; readonly onFailed: (e: unknown) => void }) {
  // `next` is the cursor of the list's next page: '' before its first page is read.
  const [shown, setShown] = useState({ items: role.targets, next: role.target_count > role.targets.length ? '' : null });
  const [busy, setBusy] = useState(false);
  const id = `app-admin-role-${role.role}-targets`;
  const pressed = useMoreFocus(`[data-testid="${id}"] a`, shown.next === null, shown);
  if (shown.items.length === 0) return <span class="admin-none">{t('roles.none')}</span>;
  const more = () => {
    pressed(`${id}-more`, shown.items.length);
    setBusy(true);
    api.adminTargetList({ role: role.role, limit: 50, ...(shown.next ? { cursor: shown.next } : {}) }).then(
      (page) => {
        setBusy(false);
        const names = page.items.map((target) => target.settings.name);
        setShown({ items: shown.next ? [...shown.items, ...names] : names, next: page.next_cursor });
      },
      (e: unknown) => {
        setBusy(false);
        onFailed(e);
      },
    );
  };
  return (
    <>
      <ul class="roles-targets" data-testid={id}>
        {shown.items.map((name) => (
          <li key={name}>
            <a href={href({ view: 'admin-target', name })} data-testid={`app-admin-role-${role.role}-target-${name}`}>
              {name}
            </a>
          </li>
        ))}
      </ul>
      {shown.next !== null && (
        <Button size="small" testId={`${id}-more`} busy={busy} onClick={more}>
          {t('roles.targets.more', { count: role.target_count })}
        </Button>
      )}
    </>
  );
}

export function Roles() {
  const { list, busy, load, more, failed, asked } = usePages<Role>((_, after) => api.adminRoleList(after));
  const [granting, setGranting] = useState(false);
  const [status, setStatus] = useState('');
  useAsked('grant', () => {
    setStatus('');
    setGranting(true);
  });
  useEffect(() => load(''), []);

  return (
    <>
      <PeopleNav current="roles" />
      <p role="status" data-testid="app-admin-roles-status" class="admin-status">
        {status}
      </p>
      <p role="status" class="admin-count">
        {list.state === 'ready' && list.items.length > 0 ? t('roles.count', { count: list.items.length }) : ''}
      </p>
      {list.state === 'loading' && <Loading />}
      {list.state === 'error' && <ErrorState message={list.message} onRetry={() => load('')} />}
      {list.state === 'ready' && (
        <>
          {list.items.length === 0 && <EmptyState icon={users} text={t('roles.empty')} testId="app-admin-roles-empty" />}
          {list.items.length > 0 && (
            <Table
              id="app-admin-roles-table"
              wraps
              caption={t('roles.table.caption')}
              captionHidden
              columns={[t('roles.table.role'), t('roles.table.people'), t('roles.table.agents'), t('roles.table.targets')]}
              rows={list.items.map((role) => ({
                key: role.role,
                header: (
                  <span class="admin-two">
                    <span data-testid={`app-admin-role-${role.role}`}>{role.role}</span>
                    {role.kind !== null && (
                      <span class="admin-two-more" data-testid={`app-admin-role-${role.role}-kind`}>
                        {t(`roles.kind.${role.kind}`)}
                      </span>
                    )}
                  </span>
                ),
                cells: [
                  <span data-testid={`app-admin-role-${role.role}-people`}>{names(role.emails, role.email_count)}</span>,
                  <span data-testid={`app-admin-role-${role.role}-agents`}>{names(role.principals, role.principal_count)}</span>,
                  // Keyed by the read's object: a reload (after Grant, or Retry) shows its connections
                  // anew, while Show more of the roles keeps those already shown, and theirs.
                  <RoleTargets key={role} role={role} onFailed={failed(asked.current)} />,
                ],
              }))}
            />
          )}
          {list.next !== null && (
            <p>
              <Button busy={busy} onClick={more} testId="app-roles-more">
                {t('roles.more')}
              </Button>
            </p>
          )}
        </>
      )}
      <GrantDialog
        open={granting}
        onClose={() => setGranting(false)}
        onGranted={(email, roles) => {
          setGranting(false);
          setStatus(t('roles.grant.done', { email, roles: roles.join(', ') }));
          load('');
        }}
      />
    </>
  );
}

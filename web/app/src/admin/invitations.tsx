// People before their first sign-in: in Users, Invite a person and the
// invitations not yet used; in Roles, Grant a role to an email.
//
// - **Invite a person** opens a dialog: an email, a name and roles (names separated by spaces). Make
//   the link (`admin_invitation_create`) shows the link once, read-only and selected, with Copy;
//   Done or Escape forgets it. It is never in a URL, storage or the console.
// - **Invitations**, below the users, lists the invitations not yet used (`admin_invitation_list`),
//   an expired one too, with who made each and whether its link works: expired, or blocked (its
//   email has an account now, or who made it is no longer an admin). Each has Withdraw: a dialog,
//   Cancel focused, then `admin_invitation_withdraw` with the tag the list read. The list is read
//   again after each change; the focus then goes to the next row's Withdraw (else the last row's,
//   else the view's heading), and the status says what happened, a withdrawal that lost a race
//   with another tab too.
// - **Grant a role to an email** opens a dialog: an email and roles, granted with
//   `admin_email_grant` whether or not anyone has signed in with it.
//
// A server's 400s are shown at their fields and in the form's summary.
//
// Invitations is always shown, an empty state when none waits; whether a
// link works is a status pill (pending until its date, expired, or can't be used and why); Withdraw,
// its one action, is the row's button, and its dialog's is the danger button.

import type { Invitation, InvitationCreated } from '@salsa/api';
import { useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks';

import { allPages, api, isCode, messageOf, notFound } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { ConfirmDialog } from '../ds/dialog.tsx';
import { EmptyState } from '../ds/empty-state.tsx';
import { circleUser } from '../ds/icons.ts';
import { StatusPill, type Tone } from '../ds/pill.tsx';
import { Table } from '../ds/table.tsx';
import { t } from '../messages/index.ts';
import { Unread } from '../views/states.tsx';
import { when } from '../when.ts';
import { FormDialog, Once, useForm } from './form.tsx';
import { useRead } from './pages.ts';
import { splitList } from './schema-form.ts';

/** Invite a person: the form, then the link shown once. */
export function InviteDialog({ open, onClose, onMade }: {
  readonly open: boolean;
  readonly onClose: () => void;
  readonly onMade: (made: InvitationCreated) => void;
}) {
  const form = useForm('app-admin-invite', { email: '', name: '', roles: '' }, open);
  const [made, setMade] = useState<InvitationCreated | null>(null);
  // Closing forgets the link.
  useLayoutEffect(() => setMade(null), [open]);

  const create = () => {
    const { email, name, roles } = form.values;
    form.setBusy(true);
    api.adminInvitationCreate({ email, name, roles: splitList(roles) }).then((answer) => {
      form.setBusy(false);
      setMade(answer);
      onMade(answer);
    }, form.refused);
  };

  return (
    <FormDialog
      form={form}
      open={open}
      title={t(made === null ? 'users.invite.title' : 'users.invite.made.title')}
      message={made === null ? <p>{t('users.invite.message')}</p> : undefined}
      onClose={onClose}
      onSubmit={create}
      submit={t('users.invite.submit')}
      done={t('users.invite.made.done')}
      made={
        made && (
          <>
            <p>{t('users.invite.made.text', { email: made.invitation.email })}</p>
            <Once id="app-admin-invite-link" label={t('users.invite.made.link')} value={made.link} />
          </>
        )
      }
    >
      {form.field('email', t('users.invite.email'), { required: true, first: true })}
      {form.field('name', t('users.invite.name'), { required: true })}
      {form.field('roles', t('users.invite.roles'), { description: t('users.invite.roles.help') })}
    </FormDialog>
  );
}

/** The invitations not yet used, each with Withdraw; read again when `version` changes. Says what
 * it withdrew through `onStatus`. */
export function Invitations({ version, onStatus }: { readonly version: number; readonly onStatus: (text: string) => void }) {
  const [list, , load] = useRead(() => allPages((page) => api.adminInvitationList(page)).then((items) => ({ items })));
  const [asked, setAsked] = useState<Invitation | null>(null);
  const table = useRef<HTMLDivElement>(null);
  // The row whose Withdraw had the focus, while the list is read again after a withdrawal: its
  // button is gone then, and the focus goes to the row now in its place.
  const refocus = useRef<number | null>(null);

  useLayoutEffect(() => {
    const row = refocus.current;
    if (row === null || list.state === 'loading') return;
    refocus.current = null;
    const buttons = table.current?.querySelectorAll<HTMLElement>('button[data-testid$="-withdraw"]') ?? [];
    const next = buttons.length === 0 ? document.querySelector<HTMLElement>('main h1') : buttons[Math.min(row, buttons.length - 1)];
    next?.focus();
  }, [list]);

  useEffect(load, [version]);

  return (
    <section aria-labelledby="app-admin-invitations-title" class="admin-invitations">
      <h2 id="app-admin-invitations-title">{t('users.invitations.title')}</h2>
      <Unread read={list} onRetry={load} />
      {list.state === 'ready' && list.items.length === 0 && (
        <EmptyState icon={circleUser} text={t('users.invitations.empty')} hint={t('users.invitations.empty.hint')} />
      )}
      {list.state === 'ready' && list.items.length > 0 && (
      <div ref={table}>
      <Table
        id="app-admin-invitations-table"
        wraps
        caption={t('users.invitations.caption')}
        columns={[t('users.invitations.email'), t('users.invitations.name'), t('users.invitations.roles'), t('users.invitations.by'), t('users.invitations.expires')]}
        actions={t('users.invitations.withdraw')}
        rows={list.items.map((invitation) => ({
          key: invitation.id,
          header: <span data-testid={`app-admin-invitation-${invitation.email}`}>{invitation.email}</span>,
          cells: [
            invitation.name,
            invitation.roles.length === 0 ? t('users.roles.none') : invitation.roles.join(', '),
            invitation.created_by_name ?? t('users.invitations.by.unknown'),
            <Standing invitation={invitation} />,
          ],
          actions: (
            <Button
              size="small"
              testId={`app-admin-invitation-${invitation.email}-withdraw`}
              label={t('users.invitations.withdraw.label', { email: invitation.email, when: when(invitation.created_at) })}
              onClick={() => setAsked(invitation)}
            >
              {t('users.invitations.withdraw')}
            </Button>
          ),
        }))}
      />
      </div>
      )}
      <ConfirmDialog
        id="app-admin-withdraw"
        item={asked}
        title={(invitation) => t('users.invitations.withdraw.title', { email: invitation.email })}
        message={() => t('users.invitations.withdraw.message')}
        confirm={t('users.invitations.withdraw.confirm')}
        onCancel={() => setAsked(null)}
        onConfirm={(invitation, fail) => {
          const row = list.state === 'ready' ? list.items.findIndex((i) => i.id === invitation.id) : -1;
          const reread = (status: string) => {
            setAsked(null);
            onStatus(status);
            refocus.current = Math.max(row, 0);
            load();
          };
          return api.adminInvitationWithdraw(invitation.id, { ifMatch: invitation.etag }).then(
            () => reread(t('users.invitations.withdrawn', { email: invitation.email })),
            (e: unknown) => {
              // Used or withdrawn meanwhile (another tab, another admin): the list says how it stands now.
              if (notFound(e)) reread(t('users.invitations.gone', { email: invitation.email }));
              else if (isCode(e, 412)) reread(t('users.invitations.stale', { email: invitation.email }));
              else fail(messageOf(e));
            },
          );
        }}
      />
    </section>
  );
}

/** Whether an invitation's link works, as a pill: pending until when, expired, or can't be used
 * and why. */
function Standing({ invitation }: { readonly invitation: Invitation }) {
  const [tone, word, line]: readonly [Tone, string, string | null] = invitation.expired
    ? ['neutral', t('users.invitations.expired'), null]
    : invitation.blocked === 'taken'
      ? ['danger', t('users.invitations.blocked'), t('users.invitations.taken')]
      : invitation.blocked === 'inviter'
        ? ['danger', t('users.invitations.blocked'), t('users.invitations.inviter')]
        : ['info', t('users.invitations.pending'), t('users.invitations.until', { when: when(invitation.expires_at) })];
  return (
    <span class="admin-standing" data-testid={`app-admin-invitation-${invitation.email}-standing`}>
      <StatusPill tone={tone}>{word}</StatusPill>
      {line !== null && (
        <>
          {' '}
          <span class="admin-standing-line">{line}</span>
        </>
      )}
    </span>
  );
}

/** Grant a role to an email: the email's roles, granted. `onGranted` hears what was granted. */
export function GrantDialog({ open, onClose, onGranted }: {
  readonly open: boolean;
  readonly onClose: () => void;
  readonly onGranted: (email: string, roles: readonly string[]) => void;
}) {
  const form = useForm('app-admin-grant', { email: '', roles: '' }, open);
  const grant = () => {
    const roles = splitList(form.values.roles);
    form.setBusy(true);
    api.adminEmailGrant({ email: form.values.email, roles }).then((answer) => {
      form.setBusy(false);
      onGranted(answer.email, roles);
    }, form.refused);
  };
  return (
    <FormDialog form={form} open={open} title={t('roles.grant.title')} message={<p>{t('roles.grant.message')}</p>} onClose={onClose} onSubmit={grant} submit={t('roles.grant.submit')}>
      {form.field('email', t('roles.grant.email'), { required: true, first: true })}
      {form.field('roles', t('roles.grant.roles'), { description: t('roles.grant.roles.help'), required: true })}
    </FormDialog>
  );
}

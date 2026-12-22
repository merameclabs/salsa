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
import { useContext, useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks';

import { allPages, api, fieldErrors, isCode, messageOf, notFound, refusalOf, signedOut } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { ConfirmDialog, Dialog } from '../ds/dialog.tsx';
import { EmptyState } from '../ds/empty-state.tsx';
import { Field } from '../ds/field.tsx';
import { Form, type FormError } from '../ds/form.tsx';
import { circleUser } from '../ds/icons.ts';
import { StatusPill, type Tone } from '../ds/pill.tsx';
import { Table } from '../ds/table.tsx';
import { t } from '../messages/index.ts';
import { ErrorState, Loading } from '../views/states.tsx';
import { User } from '../views/user.ts';
import { when } from '../when.ts';
import { splitList } from './schema-form.ts';

export interface Errors {
  readonly list: readonly FormError[];
  readonly at: ReadonlyMap<string, string>;
  readonly seq: number;
}

export const NO_ERRORS: Errors = { list: [], at: new Map(), seq: 0 };

/** A refusal's errors, each body member's at its field (`fields`: the member's name to its field's
 * id and label); one with no field in the server's words when it is about who asks (a sysadmin's
 * grant of a role that makes a kind of admin). */
export function errorsOf(e: unknown, fields: Readonly<Record<string, { readonly id: string; readonly label: string }>>, seq: number): Errors {
  const at = new Map<string, string>();
  const list: FormError[] = [];
  for (const error of fieldErrors(e)) {
    const member = error.in === 'body' ? (/^\/([a-z_]+)/.exec(error.name)?.[1] ?? null) : null;
    const field = member === null ? undefined : fields[member];
    if (field === undefined) {
      list.push({ field: null, text: error.detail });
      continue;
    }
    if (!at.has(field.id)) at.set(field.id, error.detail);
    list.push({ field: field.id, text: t('admin.form.error', { label: field.label, detail: error.detail }) });
  }
  if (list.length === 0) list.push({ field: null, text: refusalOf(e) });
  return { list, at, seq: seq + 1 };
}

const INVITE = { email: 'app-admin-invite-email', name: 'app-admin-invite-name', roles: 'app-admin-invite-roles' } as const;

/** Invite a person: the form, then the link shown once. */
export function InviteDialog({ open, onClose, onMade }: {
  readonly open: boolean;
  readonly onClose: () => void;
  readonly onMade: (made: InvitationCreated) => void;
}) {
  const { signedOut: onSignedOut } = useContext(User);
  const emailField = useRef<HTMLInputElement>(null);
  const linkField = useRef<HTMLInputElement>(null);
  const [email, setEmail] = useState('');
  const [name, setName] = useState('');
  const [roles, setRoles] = useState('');
  const [busy, setBusy] = useState(false);
  const [errors, setErrors] = useState<Errors>(NO_ERRORS);
  const [made, setMade] = useState<InvitationCreated | null>(null);
  const [copied, setCopied] = useState<'no' | 'yes' | 'failed'>('no');

  // Each opening starts empty; closing forgets the link.
  useLayoutEffect(() => {
    setEmail('');
    setName('');
    setRoles('');
    setBusy(false);
    setErrors((old) => ({ ...NO_ERRORS, seq: old.seq }));
    setMade(null);
    setCopied('no');
  }, [open]);

  useLayoutEffect(() => {
    if (made !== null) {
      linkField.current?.focus();
      linkField.current?.select();
    }
  }, [made]);

  const create = () => {
    setBusy(true);
    api.adminInvitationCreate({ email, name, roles: splitList(roles) }).then(
      (answer) => {
        setBusy(false);
        setMade(answer);
        onMade(answer);
      },
      (e: unknown) => {
        setBusy(false);
        if (signedOut(e)) {
          onSignedOut();
          return;
        }
        const fields = {
          email: { id: INVITE.email, label: t('users.invite.email') },
          name: { id: INVITE.name, label: t('users.invite.name') },
          roles: { id: INVITE.roles, label: t('users.invite.roles') },
        };
        setErrors((old) => errorsOf(e, fields, old.seq));
      },
    );
  };

  const copy = () => {
    if (made === null) return;
    navigator.clipboard.writeText(made.link).then(
      () => setCopied('yes'),
      () => setCopied('failed'),
    );
  };

  return (
    <Dialog
      id="app-admin-invite-dialog"
      open={open}
      title={t(made === null ? 'users.invite.title' : 'users.invite.made.title')}
      message={made === null ? <p>{t('users.invite.message')}</p> : undefined}
      onClose={onClose}
      initialFocus={made === null ? emailField : linkField}
      buttons={
        made === null ? undefined : (
          <Button variant="primary" testId="app-admin-invite-done" onClick={onClose}>
            {t('users.invite.made.done')}
          </Button>
        )
      }
    >
      {made === null ? (
        <Form
          id="app-admin-invite-form"
          errors={errors.list}
          errorsSeq={errors.seq}
          onSubmit={create}
          submit={t('users.invite.submit')}
          busy={busy}
          submitTestId="app-admin-invite-submit"
          summaryTestId="app-admin-invite-errors"
          actions={
            <Button testId="app-admin-invite-cancel" onClick={onClose}>
              {t('users.invite.cancel')}
            </Button>
          }
        >
          <Field id={INVITE.email} label={t('users.invite.email')} value={email} onInput={setEmail} inputRef={emailField} error={errors.at.get(INVITE.email)} required />
          <Field id={INVITE.name} label={t('users.invite.name')} value={name} onInput={setName} error={errors.at.get(INVITE.name)} required />
          <Field
            id={INVITE.roles}
            label={t('users.invite.roles')}
            description={t('users.invite.roles.help')}
            value={roles}
            onInput={setRoles}
            error={errors.at.get(INVITE.roles)}
          />
        </Form>
      ) : (
        <div data-testid="app-admin-invite-made">
          <p>{t('users.invite.made.text', { email: made.invitation.email })}</p>
          <Field id="app-admin-invite-link" label={t('users.invite.made.link')} value={made.link} readOnly inputRef={linkField} />
          <p>
            <Button testId="app-admin-invite-copy" onClick={copy}>
              {copied === 'yes' ? t('users.invite.made.copied') : copied === 'failed' ? t('users.invite.made.copy-failed') : t('users.invite.made.copy')}
            </Button>
          </p>
        </div>
      )}
    </Dialog>
  );
}

type List =
  | { readonly state: 'loading' }
  | { readonly state: 'error'; readonly message: string }
  | { readonly state: 'ready'; readonly items: readonly Invitation[] };

/** The invitations not yet used, each with Withdraw; read again when `version` changes. Says what
 * it withdrew through `onStatus`. */
export function Invitations({ version, onStatus }: { readonly version: number; readonly onStatus: (text: string) => void }) {
  const { signedOut: onSignedOut } = useContext(User);
  const [list, setList] = useState<List>({ state: 'loading' });
  const [withdrawn, setWithdrawn] = useState(0);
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

  useEffect(() => {
    let live = true;
    allPages((cursor) => api.adminInvitationList(cursor === undefined ? { limit: 200 } : { limit: 200, cursor })).then(
      (items) => live && setList({ state: 'ready', items }),
      (e: unknown) => {
        if (!live) return;
        if (signedOut(e)) onSignedOut();
        else setList({ state: 'error', message: messageOf(e) });
      },
    );
    return () => {
      live = false;
    };
  }, [version, withdrawn]);

  return (
    <section aria-labelledby="app-admin-invitations-title" data-testid="app-admin-invitations" class="admin-invitations">
      <h2 id="app-admin-invitations-title">{t('users.invitations.title')}</h2>
      {list.state === 'loading' && <Loading />}
      {list.state === 'error' && <ErrorState message={list.message} onRetry={() => setWithdrawn((n) => n + 1)} />}
      {list.state === 'ready' && list.items.length === 0 && (
        <EmptyState icon={circleUser} text={t('users.invitations.empty')} hint={t('users.invitations.empty.hint')} testId="app-admin-invitations-empty" />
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
            setWithdrawn((n) => n + 1);
          };
          return api.adminInvitationWithdraw(invitation.id, { ifMatch: invitation.etag }).then(
            () => reread(t('users.invitations.withdrawn', { email: invitation.email })),
            (e: unknown) => {
              if (signedOut(e)) onSignedOut();
              // Used or withdrawn meanwhile (another tab, another admin): the list says how it stands now.
              else if (notFound(e)) reread(t('users.invitations.gone', { email: invitation.email }));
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

const GRANT = { email: 'app-admin-grant-email', roles: 'app-admin-grant-roles' } as const;

/** Grant a role to an email: the email's roles, granted. `onGranted` hears what was granted. */
export function GrantDialog({ open, onClose, onGranted }: {
  readonly open: boolean;
  readonly onClose: () => void;
  readonly onGranted: (email: string, roles: readonly string[]) => void;
}) {
  const { signedOut: onSignedOut } = useContext(User);
  const emailField = useRef<HTMLInputElement>(null);
  const [email, setEmail] = useState('');
  const [roles, setRoles] = useState('');
  const [busy, setBusy] = useState(false);
  const [errors, setErrors] = useState<Errors>(NO_ERRORS);

  useLayoutEffect(() => {
    setEmail('');
    setRoles('');
    setBusy(false);
    setErrors((old) => ({ ...NO_ERRORS, seq: old.seq }));
  }, [open]);

  const grant = () => {
    const wanted = splitList(roles);
    setBusy(true);
    api.adminEmailGrant({ email, roles: wanted }).then(
      (answer) => {
        setBusy(false);
        onGranted(answer.email, wanted);
      },
      (e: unknown) => {
        setBusy(false);
        if (signedOut(e)) {
          onSignedOut();
          return;
        }
        const fields = {
          email: { id: GRANT.email, label: t('roles.grant.email') },
          roles: { id: GRANT.roles, label: t('roles.grant.roles') },
        };
        setErrors((old) => errorsOf(e, fields, old.seq));
      },
    );
  };

  return (
    <Dialog
      id="app-admin-grant-dialog"
      open={open}
      title={t('roles.grant.title')}
      message={<p>{t('roles.grant.message')}</p>}
      onClose={onClose}
      initialFocus={emailField}
    >
      <Form
        id="app-admin-grant-form"
        errors={errors.list}
        errorsSeq={errors.seq}
        onSubmit={grant}
        submit={t('roles.grant.submit')}
        busy={busy}
        submitTestId="app-admin-grant-submit"
        summaryTestId="app-admin-grant-errors"
        actions={
          <Button testId="app-admin-grant-cancel" onClick={onClose}>
            {t('roles.grant.cancel')}
          </Button>
        }
      >
        <Field id={GRANT.email} label={t('roles.grant.email')} value={email} onInput={setEmail} inputRef={emailField} error={errors.at.get(GRANT.email)} required />
        <Field
          id={GRANT.roles}
          label={t('roles.grant.roles')}
          description={t('roles.grant.roles.help')}
          value={roles}
          onInput={setRoles}
          error={errors.at.get(GRANT.roles)}
          required
        />
      </Form>
    </Dialog>
  );
}

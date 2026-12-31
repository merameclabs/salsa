// A user: their details, and the form an admin
// changes their roles and turns them off or on with. The roles are a text field of names separated by
// spaces (read-only, with a note, when the user has no verified email: roles go to an email), and the
// account a radio group. Save sends `admin_user_put` with `If-Match` and the tag the page loaded:
// - 200: "Saved", and the details and the tag are the answer's; when the save turned them off, what
//   that ended, and the targets where their agents' jobs couldn't be stopped (`unreached`), so the
//   admin stops them there;
// - 400: each field's error and the summary;
// - 403 (the self rule): an alert with the server's words;
// - 412 `stale`: an alert with Reload, which loads the user again and drops the edits; the focus
//   then goes to the roles' field, or to the heading if the user is gone, or to Retry if the load
//   failed (views/focus-reloaded.ts).
// The details are a card, their status a pill; the form is a section,
// Access, its account a segmented choice.
// Between them, what they can open and why: each role they hold with the connections that admit it
// (the roles' list: a role's first ten, and how many more, which Roles shows), a role that makes a
// kind of admin with what it lets them do; nothing while they are turned off, or hold no role.
// Choosing Turned off for a user who is on says, before Save, that it signs them out and ends their
// sessions at once: `end_everything_of` does, on the
// server. The API gives no count of those sessions, so the words give none. On the admin's own page
// the server refuses that save (the self rule), so there the words say so instead.
// Admin roles: Remove (not on the admin's own page, where the self rule refuses it) asks first, in a
// dialog that says what goes with the account (and, of one that signs in through the identity
// provider, that they can join again as a new person), and sends `admin_user_delete` with the tag the page
// loaded: 200 (or 404: gone meanwhile) goes to Users, which says so, and names the targets where
// their agents' jobs couldn't be stopped, as Save does; 412 closes the dialog on the
// stale alert; a refusal (a sysadmin's, of a person who holds a role that makes a kind of admin)
// shows the server's words in the dialog.
// A sysadmin's page reads which roles make a kind of admin (the roles' list): for a person who
// holds one it has a note in place of Remove, which says what only an admin does (takes the role
// away, turns the account off or on, removes them), before the server refuses it.

import type { AdminUser, Role, UserRemoved } from '@salsa/api';
import { useContext, useEffect, useState } from 'preact/hooks';

import { allPages, api, isCode, messageOf, notFound, refusalOf } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { ConfirmDialog, useShown } from '../ds/dialog.tsx';
import { Form } from '../ds/form.tsx';
import { StatusPill } from '../ds/pill.tsx';
import { RadioGroup } from '../ds/radio-group.tsx';
import { t } from '../messages/index.ts';
import { go } from '../navigate.ts';
import { href } from '../routes.ts';
import { useFocusReloaded } from '../views/focus-reloaded.ts';
import { Heading } from '../views/heading.ts';
import { ErrorState, Loading, NotFound } from '../views/states.tsx';
import { User } from '../views/user.ts';
import { when } from '../when.ts';
import { setFlash } from './common.ts';
import { useForm } from './form.tsx';
import { splitList } from './schema-form.ts';
import { nameOf } from './users.tsx';

type Loaded =
  | { readonly state: 'loading' }
  | { readonly state: 'error'; readonly message: string }
  | { readonly state: 'not-found' }
  | { readonly state: 'ready'; readonly user: AdminUser };

const ROLES = 'app-admin-user-roles';
const ACCOUNT = 'app-admin-user-account';

export function UserPage({ id }: { readonly id: string }) {
  const { user: me } = useContext(User);
  const setHeading = useContext(Heading);
  const [loaded, setLoaded] = useState<Loaded>({ state: 'loading' });
  const [attempt, setAttempt] = useState(0);
  const [saved, setSaved] = useState<'no' | 'saved' | 'turned-off'>('no');
  const [stale, setStale] = useState(false);
  const [refused, setRefused] = useState<string | null>(null);
  const read = loaded.state === 'ready' ? loaded.user : null;
  const form = useForm('app-admin-user', { roles: read?.settings.roles.join(' ') ?? '', account: read?.settings.disabled === true ? 'off' : 'active' }, read);
  const { roles } = form.values;
  const disabled = form.values.account === 'off';
  const [removing, setRemoving] = useState(false);
  // The roles' list, read again when the user's settings change: what each of their roles opens,
  // and (admin roles) the roles that make a kind of admin, which a sysadmin gives and takes away
  // none of.
  const sysadmin = me.state === 'ready' && me.me.sysadmin;
  const [known, setKnown] = useState<ReadonlyMap<string, Role> | null>(null);
  const etag = read?.etag;
  useEffect(() => {
    if (etag === undefined) return undefined;
    let live = true;
    allPages((page) => api.adminRoleList(page)).then(
      (all) => {
        if (live) setKnown(new Map(all.map((role) => [role.role, role])));
      },
      // Unread, the page says what they hold and warns of nothing, and the server refuses in its
      // own words.
      () => undefined,
    );
    return () => {
      live = false;
    };
  }, [etag]);

  const took = (user: AdminUser) => {
    setLoaded({ state: 'ready', user });
    setHeading(nameOf(user));
  };

  useEffect(() => {
    let live = true;
    setLoaded({ state: 'loading' });
    api.adminUserGet(id).then(
      (user) => {
        if (!live) return;
        setStale(false);
        setRefused(null);
        took(user);
      },
      (e: unknown) => {
        if (!live) return;
        if (notFound(e)) setLoaded({ state: 'not-found' });
        else setLoaded({ state: 'error', message: messageOf(e) });
      },
    );
    return () => {
      live = false;
    };
  }, [id, attempt]);
  const reloading = useFocusReloaded(loaded, loaded.state, () => document.getElementById(ROLES));

  if (loaded.state === 'loading') return <Loading />;
  if (loaded.state === 'error') return <ErrorState message={loaded.message} onRetry={() => setAttempt((n) => n + 1)} />;
  if (loaded.state === 'not-found') return <NotFound text={t('users.user.not-found', { id })} />;
  const { user } = loaded;
  const verified = user.email !== null && user.email_verified;
  const self = me.state === 'ready' && me.me.id === user.id;
  // Roles taken away end the sessions only they allowed, theirs and their agents': said before Save.
  const typed = splitList(roles);
  const taken = user.settings.roles.filter((r) => !typed.includes(r));
  const takesRoles = verified && !disabled && taken.length > 0;
  const held = sysadmin ? user.settings.roles.filter((r) => (known?.get(r)?.kind ?? null) !== null) : [];

  const save = () => {
    setSaved('no');
    setRefused(null);
    form.setBusy(true);
    const body = { roles: verified ? splitList(roles) : [...user.settings.roles], disabled };
    api.adminUserPut(user.id, body, { ifMatch: user.etag }).then(
      (answer) => {
        form.setBusy(false);
        setStale(false);
        took(answer);
        setSaved(!user.settings.disabled && answer.settings.disabled ? 'turned-off' : 'saved');
      },
      (e: unknown) => {
        form.setBusy(false);
        if (isCode(e, 412)) {
          setStale(true);
          return;
        }
        // Removed meanwhile (admin roles): the page shows that they are gone, the focus at its
        // heading, as after a Reload that finds them gone.
        if (notFound(e)) {
          reloading();
          setLoaded({ state: 'not-found' });
          return;
        }
        if (isCode(e, 403)) {
          setRefused(e.detail);
          return;
        }
        form.refused(e, (error) => (error.name === '/disabled' ? 'account' : undefined));
      },
    );
  };

  return (
    <>
      {stale && (
        <div role="alert" class="state-error" data-testid="app-admin-user-stale">
          <p>{t('users.user.stale')}</p>
          <Button
            testId="app-admin-user-reload"
            onClick={() => {
              reloading();
              setAttempt((n) => n + 1);
            }}
          >
            {t('users.user.reload')}
          </Button>
        </div>
      )}
      {refused !== null && (
        <p role="alert" class="state-error" data-testid="app-admin-user-refused">
          {refused}
        </p>
      )}
      <dl class="user-details ds-card" data-testid="app-admin-user-details" aria-label={t('users.user.details')}>
        <dt>{t('users.user.email')}</dt>
        <dd>
          {user.email === null ? t('users.user.none') : t(user.email_verified ? 'users.user.verified' : 'users.user.unverified', { email: user.email })}
        </dd>
        <dt>{t('users.user.sign-in')}</dt>
        <dd>{user.issuer ?? t('users.sign-in.local')}</dd>
        <dt>{t('users.user.passkeys')}</dt>
        <dd>{user.passkeys}</dd>
        <dt>{t('users.user.created')}</dt>
        <dd>{when(user.created_at)}</dd>
        <dt>{t('users.user.last')}</dt>
        <dd>{when(user.last_login_at)}</dd>
        <dt>{t('users.user.status')}</dt>
        <dd data-testid="app-admin-user-state">
          <StatusPill tone={user.disabled_at === null ? 'success' : 'neutral'}>
            {user.disabled_at === null ? t('users.status.active') : t('users.user.status.off', { when: when(user.disabled_at) })}
          </StatusPill>
        </dd>
      </dl>
      <Opens user={user} known={known} />
      <Form
        id="app-admin-user-form"
        errors={form.summary()}
        errorsSeq={form.seq}
        onSubmit={save}
        submit={t('users.user.save')}
        busy={form.busy}
        testId="app-admin-user-form"
        submitTestId="app-admin-user-save"
        summaryTestId="app-admin-user-errors"
        actions={
          <>
            <Button testId="app-admin-user-cancel" onClick={() => go(href({ view: 'admin-users', q: '' }))}>
              {t('users.user.cancel')}
            </Button>
            {!self && held.length === 0 && (
              <span class="user-remove">
                <Button variant="danger" testId="app-admin-user-remove" label={t('users.user.remove.label', { name: nameOf(user) })} onClick={() => setRemoving(true)}>
                  {t('users.user.remove')}
                </Button>
              </span>
            )}
          </>
        }
      >
        <section class="admin-section" aria-labelledby="app-admin-user-access">
        <div class="admin-section-head">
          <h2 id="app-admin-user-access">{t('users.user.access')}</h2>
        </div>
        <div>
        {form.field('roles', t('users.user.roles'), { description: t('users.user.roles.help'), readOnly: !verified, onInput: () => setSaved('no') })}
        <p class="admin-warning" aria-live="polite" data-testid="app-admin-user-roles-warning">
          {takesRoles ? t('users.user.roles.warning', { name: nameOf(user), roles: taken.join(', ') }) : ''}
        </p>
        {held.length > 0 && (
          <p class="view-text" data-testid="app-admin-user-held">
            {t('users.user.roles.held', { name: nameOf(user), roles: held.join(', ') })}
          </p>
        )}
        </div>
        {!verified && (
          <p class="view-text">
            {t('users.user.no-email')}
          </p>
        )}
        <div>
        <RadioGroup
          id={ACCOUNT}
          name={ACCOUNT}
          legend={t('users.user.account')}
          value={disabled ? 'off' : 'active'}
          choices={[
            { value: 'active', label: t('users.status.active') },
            { value: 'off', label: t('users.status.off') },
          ]}
          onChange={(value) => {
            setSaved('no');
            form.set({ account: value });
          }}
          error={form.at('account')}
          choiceTestId={ACCOUNT}
          segmented
        />
        <p class="admin-warning" aria-live="polite" data-testid="app-admin-user-off-warning">
          {!disabled || user.settings.disabled ? '' : self ? t('users.user.off.self') : t('users.user.off.warning', { name: nameOf(user) })}
        </p>
        </div>
        </section>
      </Form>
      <p role="status" data-testid="app-admin-user-status" class="admin-status">
        {saved === 'turned-off'
          ? withUnstopped(t('users.user.saved.off', { name: nameOf(user) }), user.unreached)
          : saved === 'saved'
            ? t('users.user.saved')
            : ''}
      </p>
      <RemoveDialog
        user={removing ? user : null}
        onCancel={() => setRemoving(false)}
        onDone={(result) => {
          setRemoving(false);
          if (result === 'stale') {
            setStale(true);
            return;
          }
          const name = nameOf(user);
          setFlash(result === 'gone' ? t('users.user.remove.gone', { name }) : withUnstopped(t('users.user.removed', { name }), result.unreached));
          go(href({ view: 'admin-users', q: '' }));
        }}
      />
    </>
  );
}

/** What `user` can open, and why: each role they hold, with the connections that admit it. */
function Opens({ user, known }: { readonly user: AdminUser; readonly known: ReadonlyMap<string, Role> | null }) {
  const roles = user.settings.roles;
  return (
    <section class="admin-section" aria-labelledby="app-admin-user-opens-title" data-testid="app-admin-user-opens">
      <div class="admin-section-head">
        <h2 id="app-admin-user-opens-title">{t('users.user.opens')}</h2>
      </div>
      {user.settings.disabled ? (
        <p class="view-text">{t('users.user.opens.off')}</p>
      ) : roles.length === 0 ? (
        <p class="view-text">{t('users.user.opens.none')}</p>
      ) : (
        <dl class="user-opens">
          {roles.map((name) => {
            const role = known?.get(name);
            return (
              <div key={name} data-testid={`app-admin-user-opens-${name}`}>
                <dt>{t('users.user.opens.role', { role: name })}</dt>
                <dd>
                  {role != null && role.kind !== null && <span class="user-opens-kind">{t(`roles.kind.${role.kind}`)}</span>}
                  {role != null && role.targets.length > 0 && (
                    <ul class="roles-targets">
                      {role.targets.map((target) => (
                        <li key={target}>
                          <a href={href({ view: 'admin-target', name: target })}>{target}</a>
                        </li>
                      ))}
                      {role.target_count > role.targets.length && (
                        <li>
                          <a href={href({ view: 'admin-roles' })}>{t('users.user.opens.more', { count: role.target_count - role.targets.length })}</a>
                        </li>
                      )}
                    </ul>
                  )}
                  {known !== null && (role == null || (role.targets.length === 0 && role.kind === null)) && <span class="admin-none">{t('users.user.opens.no-targets')}</span>}
                </dd>
              </div>
            );
          })}
        </dl>
      )}
    </section>
  );
}

/** `done`, then the targets where the person's agents' jobs couldn't be stopped, when there are
 * any: those jobs run on until the admin stops them there, as a kill's status line says
 * (`withUnreached`). */
function withUnstopped(done: string, unreached: readonly string[]): string {
  return unreached.length === 0 ? done : t('users.user.unreached', { done, targets: unreached.join(', ') });
}

/** "Remove NAME?", with the tag the page loaded: what goes with the account, and that turning it
 * off keeps it. Cancel has the focus. */
function RemoveDialog({ user, onDone, onCancel }: {
  readonly user: AdminUser | null;
  readonly onDone: (result: UserRemoved | 'stale' | 'gone') => void;
  readonly onCancel: () => void;
}) {
  const shown = useShown(user);
  const email = shown?.email_verified === true ? shown.email : null;
  return (
    <ConfirmDialog
      id="app-admin-user-remove"
      item={user}
      title={(user) => t('users.user.remove.title', { name: nameOf(user) })}
      message={() => t('users.user.remove.message')}
      confirm={t('users.user.remove.confirm')}
      onCancel={onCancel}
      onConfirm={(user, fail) =>
        api.adminUserDelete(user.id, { ifMatch: user.etag }).then(
          onDone,
          (e: unknown) => {
            if (isCode(e, 412)) onDone('stale');
            else if (notFound(e)) onDone('gone');
            else fail(refusalOf(e));
          },
        )
      }
    >
      {email !== null && <p data-testid="app-admin-user-remove-roles">{t('users.user.remove.roles', { email })}</p>}
      {shown?.issuer != null && <p data-testid="app-admin-user-remove-again">{t('users.user.remove.again')}</p>}
      <p>{t('users.user.remove.kept')}</p>
    </ConfirmDialog>
  );
}

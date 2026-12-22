// Enrolment keys, beside Connections: one key enrols many computers' Salsa
// clients, each as a connection of its own in the key's folder, with the same command on each.
//
// - **The list** (`admin_client_key_list`): each key's id, its folder, what its computers offer,
//   how many it has enrolled of its cap, whether it still enrols (a pill: until when, or revoked,
//   ended or full), and who made it and when. A revoked key stays listed.
// - **Make a key** (the page header's, and the empty state's) opens a dialog: the folder, what each
//   computer offers, the shell's user (with a shell), the cap, the rate, how long it lasts and
//   whether each computer waits for an admin. `admin_client_key_make` answers with the key, shown
//   this once in the dialog, read-only and selected, with Copy, and the command for each computer:
//   Linux's, and Windows' when the server offers the Windows build; Done or Escape forgets it.
// - **Revoke** (a live key's row): a dialog, Cancel focused, then `admin_client_key_revoke`. The
//   row says Revoked at once and the list is read again; the focus goes to the next live row's
//   Revoke, else the last one's, else the view's heading.
//
// A computer a key with admission enrolled waits in Connections (its pill), with Admit and Refuse.

import type { AdminClientKey, ClientKeyMade } from '@salsa/api';
import { useContext, useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks';

import { useAsked } from './ask.ts';
import { allPages, api, messageOf, notFound, signedOut } from '../api.ts';
import { timeOf } from '../agents/parts.tsx';
import { Button } from '../ds/button.tsx';
import { ConfirmDialog, Dialog } from '../ds/dialog.tsx';
import { EmptyState } from '../ds/empty-state.tsx';
import { Field } from '../ds/field.tsx';
import { Form } from '../ds/form.tsx';
import { keyRound, plus } from '../ds/icons.ts';
import { StatusPill, type Tone } from '../ds/pill.tsx';
import { Select } from '../ds/select.tsx';
import { Table } from '../ds/table.tsx';
import { t } from '../messages/index.ts';
import { ErrorState, Loading } from '../views/states.tsx';
import { User } from '../views/user.ts';
import { when } from '../when.ts';
import { EnrolSteps, windowsDownload } from './client-enrol.tsx';
import { type Errors, NO_ERRORS, errorsOf } from './invitations.tsx';

type List =
  | { readonly state: 'loading' }
  | { readonly state: 'error'; readonly message: string }
  | { readonly state: 'ready'; readonly items: readonly AdminClientKey[] };

/** How long a new key lasts: the dialog's choices, in seconds. */
const LASTS = [
  ['3600', 'keys.lasts.hour'],
  ['86400', 'keys.lasts.day'],
  ['604800', 'keys.lasts.week'],
  ['2592000', 'keys.lasts.month'],
  ['31536000', 'keys.lasts.year'],
] as const;

/** A key's standing, as its pill says it. */
function standing(key: AdminClientKey): { readonly tone: Tone; readonly text: string } {
  switch (key.state) {
    case 'live':
      return { tone: 'success', text: t('keys.state.live', { when: when(key.expires_at) }) };
    case 'revoked':
      return { tone: 'neutral', text: t('keys.state.revoked') };
    case 'ended':
      return { tone: 'neutral', text: t('keys.state.ended') };
    case 'full':
      return { tone: 'warning', text: t('keys.state.full') };
  }
}

/** The command that enrols a computer with the key just made: on Linux, or on Windows with the
 * Windows build's file name. A key with a shell writes the shell's principal on Linux; on Windows,
 * a key that offers the desktop enrols it alone (`--ssh off`), as the operator's guide says. */
function keyCommand(made: ClientKeyMade, windows: string | null = null): string {
  const args = { url: made.url, key: made.key };
  const pin = made.pin === null ? '' : t('keys.flag.pin', { pin: made.pin });
  if (windows !== null) {
    const off = made.client_key.offers === 'shell' ? '' : t('keys.flag.ssh-off');
    return t('keys.command.windows', { ...args, file: windows, rest: pin + off });
  }
  const user = made.client_key.shell_user;
  const principals = user === null ? '' : t('keys.flag.principals', { user });
  return t('keys.command', { ...args, rest: pin + principals });
}

const FIELDS = {
  folder: 'app-keys-folder',
  offers: 'app-keys-offers',
  shell_user: 'app-keys-shell-user',
  admit: 'app-keys-admit',
  cap: 'app-keys-cap',
  per_minute: 'app-keys-per-minute',
  ttl_s: 'app-keys-lasts',
} as const;

type Member = keyof typeof FIELDS;

/** Make a key: the form, then the key shown once with the command for each computer. */
function MakeKeyDialog({ open, onClose, onMade }: {
  readonly open: boolean;
  readonly onClose: () => void;
  readonly onMade: (made: ClientKeyMade) => void;
}) {
  const { signedOut: onSignedOut } = useContext(User);
  const folderField = useRef<HTMLInputElement>(null);
  const keyField = useRef<HTMLInputElement>(null);
  const [folder, setFolder] = useState('');
  const [offers, setOffers] = useState<'desktop' | 'shell' | 'both'>('desktop');
  const [shellUser, setShellUser] = useState('');
  const [admit, setAdmit] = useState('no');
  const [cap, setCap] = useState('100');
  const [perMinute, setPerMinute] = useState('60');
  const [lasts, setLasts] = useState('604800');
  const [busy, setBusy] = useState(false);
  const [errors, setErrors] = useState<Errors>(NO_ERRORS);
  const [made, setMade] = useState<ClientKeyMade | null>(null);

  // Each opening starts afresh; closing forgets the key.
  useLayoutEffect(() => {
    setFolder('');
    setOffers('desktop');
    setShellUser('');
    setAdmit('no');
    setCap('100');
    setPerMinute('60');
    setLasts('604800');
    setBusy(false);
    setErrors((old) => ({ ...NO_ERRORS, seq: old.seq }));
    setMade(null);
  }, [open]);

  useLayoutEffect(() => {
    if (made !== null) {
      keyField.current?.focus();
      keyField.current?.select();
    }
  }, [made]);

  const labels: Record<Member, string> = {
    folder: t('keys.folder'),
    offers: t('keys.offers'),
    shell_user: t('keys.shell-user'),
    admit: t('keys.admit'),
    cap: t('keys.cap'),
    per_minute: t('keys.per-minute'),
    ttl_s: t('keys.lasts'),
  };

  const make = () => {
    const shell = offers !== 'desktop';
    setBusy(true);
    api
      .adminClientKeyMake({
        folder: folder.trim(),
        offers,
        shell_user: shell && shellUser.trim() !== '' ? shellUser.trim() : null,
        admit: admit === 'yes',
        cap: Number(cap),
        per_minute: Number(perMinute),
        ttl_s: Number(lasts),
      })
      .then(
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
          const fields = Object.fromEntries(Object.entries(FIELDS).map(([member, id]) => [member, { id, label: labels[member as Member] }]));
          setErrors((old) => errorsOf(e, fields, old.seq));
        },
      );
  };

  const windows = made === null ? null : windowsDownload(made.downloads);
  return (
    <Dialog
      id="app-keys-dialog"
      class="keys-dialog"
      open={open}
      title={t(made === null ? 'keys.make.title' : 'keys.made.title')}
      message={made === null ? <p>{t('keys.make.message')}</p> : undefined}
      onClose={onClose}
      initialFocus={made === null ? folderField : keyField}
      buttons={
        made === null ? undefined : (
          <Button variant="primary" testId="app-keys-done" onClick={onClose}>
            {t('keys.made.done')}
          </Button>
        )
      }
    >
      {made === null ? (
        <Form
          id="app-keys-form"
          errors={errors.list}
          errorsSeq={errors.seq}
          onSubmit={make}
          submit={t('keys.make.submit')}
          busy={busy}
          submitTestId="app-keys-submit"
          summaryTestId="app-keys-errors"
          actions={
            <Button testId="app-keys-cancel" onClick={onClose}>
              {t('keys.make.cancel')}
            </Button>
          }
        >
          <Field
            id={FIELDS.folder}
            label={labels.folder}
            description={t('keys.folder.help')}
            value={folder}
            onInput={setFolder}
            inputRef={folderField}
            error={errors.at.get(FIELDS.folder)}
            required
          />
          <Select
            id={FIELDS.offers}
            label={labels.offers}
            value={offers}
            choices={[
              { value: 'desktop', label: t('keys.offers.desktop') },
              { value: 'shell', label: t('keys.offers.shell') },
              { value: 'both', label: t('keys.offers.both') },
            ]}
            onChange={(value) => setOffers(value as typeof offers)}
            error={errors.at.get(FIELDS.offers)}
          />
          {offers !== 'desktop' && (
            <Field
              id={FIELDS.shell_user}
              label={labels.shell_user}
              description={t('keys.shell-user.help')}
              value={shellUser}
              onInput={setShellUser}
              error={errors.at.get(FIELDS.shell_user)}
              required
            />
          )}
          <Select
            id={FIELDS.admit}
            label={labels.admit}
            value={admit}
            choices={[
              { value: 'no', label: t('keys.admit.no') },
              { value: 'yes', label: t('keys.admit.yes') },
            ]}
            onChange={setAdmit}
            error={errors.at.get(FIELDS.admit)}
          />
          <Field id={FIELDS.cap} type="number" label={labels.cap} description={t('keys.cap.help')} value={cap} onInput={setCap} error={errors.at.get(FIELDS.cap)} required />
          <Field
            id={FIELDS.per_minute}
            type="number"
            label={labels.per_minute}
            description={t('keys.per-minute.help')}
            value={perMinute}
            onInput={setPerMinute}
            error={errors.at.get(FIELDS.per_minute)}
            required
          />
          <Select
            id={FIELDS.ttl_s}
            label={labels.ttl_s}
            value={lasts}
            choices={LASTS.map(([value, key]) => ({ value, label: t(key) }))}
            onChange={setLasts}
            error={errors.at.get(FIELDS.ttl_s)}
          />
        </Form>
      ) : (
        <div data-testid="app-keys-made" class="admin-client-code">
          <p>{t('keys.made.text', { id: made.client_key.id, folder: made.client_key.folder, when: when(made.client_key.expires_at) })}</p>
          <Field id="app-keys-key" label={t('keys.made.key')} value={made.key} readOnly inputRef={keyField} />
          <EnrolSteps
            id="app-keys"
            downloads={made.downloads}
            linux={keyCommand(made)}
            windows={windows === null ? null : keyCommand(made, windows)}
            run={t('keys.made.step.run')}
          />
          {made.client_key.shell_user !== null && <p class="admin-secret-note">{t('keys.made.on.linux.shell')}</p>}
          {made.client_key.admit && <p class="admin-secret-note">{t('keys.made.admit')}</p>}
          <p class="admin-secret-note">{t('keys.made.once')}</p>
        </div>
      )}
    </Dialog>
  );
}

export function KeysView() {
  const { signedOut: onSignedOut } = useContext(User);
  const [list, setList] = useState<List>({ state: 'loading' });
  const [read, setRead] = useState(0);
  const [status, setStatus] = useState('');
  const [making, setMaking] = useState(false);
  const [revoking, setRevoking] = useState<AdminClientKey | null>(null);
  const table = useRef<HTMLDivElement>(null);
  // The revoked row's place, for the focus after it (the next live row's Revoke), once a revoke
  // closed the dialog; else the focus goes back to the row's Revoke.
  const revokedAt = useRef(0);
  const revoked = useRef(false);
  useAsked('key', () => setMaking(true));

  useEffect(() => {
    let live = true;
    allPages((cursor) => api.adminClientKeyList(cursor === undefined ? { limit: 200 } : { limit: 200, cursor })).then(
      (items) => live && setList({ state: 'ready', items }),
      (e: unknown) => {
        if (!live) return;
        if (signedOut(e)) onSignedOut();
        else setList((now) => (now.state === 'ready' ? now : { state: 'error', message: messageOf(e) }));
      },
    );
    return () => {
      live = false;
    };
  }, [read]);

  /** Where the focus goes once a key is revoked: the Revoke of the first live row after it, else
   * of the last live row before it, else the heading. */
  const afterRevoke = (): HTMLElement | null => {
    const buttons = [...(table.current?.querySelectorAll<HTMLElement>('button[data-testid^="app-keys-revoke-"]') ?? [])];
    const rows = [...(table.current?.querySelectorAll<HTMLElement>('tbody>tr') ?? [])];
    const later = buttons.find((b) => rows.findIndex((r) => r.contains(b)) >= revokedAt.current);
    return later ?? buttons.at(-1) ?? document.querySelector<HTMLElement>('main h1');
  };

  return (
    <>
      <p role="status" data-testid="app-keys-status" class="admin-status">
        {status}
      </p>
      {list.state === 'loading' && <Loading />}
      {list.state === 'error' && <ErrorState message={list.message} onRetry={() => setRead((n) => n + 1)} />}
      {list.state === 'ready' && list.items.length === 0 && (
        <EmptyState
          icon={keyRound}
          text={t('keys.empty')}
          hint={t('keys.empty.hint')}
          testId="app-keys-empty"
          action={
            <Button icon={plus} testId="app-keys-empty-make" onClick={() => setMaking(true)}>
              {t('keys.make')}
            </Button>
          }
        />
      )}
      {list.state === 'ready' && list.items.length > 0 && (
        <div ref={table}>
          <Table
            id="app-keys-table"
            wraps
            caption={t('keys.caption')}
            columns={[t('keys.key'), t('keys.folder'), t('keys.offers'), t('keys.enrolled'), t('keys.state'), t('keys.made-by')]}
            actions={t('keys.actions')}
            rows={list.items.map((key) => {
              const pill = standing(key);
              return {
                key: key.id,
                header: (
                  <code class="admin-client-code-value" data-testid={`app-keys-id-${key.id}`}>
                    {key.id}
                  </code>
                ),
                cells: [
                  <span data-testid={`app-keys-folder-${key.id}`}>{key.folder}</span>,
                  <span class="agents-state">
                    <span>{t(`keys.offers.${key.offers}`)}</span>
                    {key.admit && <span class="agents-state-when">{t('keys.admit.short')}</span>}
                  </span>,
                  <span data-testid={`app-keys-enrolled-${key.id}`}>{t('keys.enrolled.count', { count: key.enrolled, cap: key.cap })}</span>,
                  <StatusPill tone={pill.tone} testId={`app-keys-state-${key.id}`}>
                    {pill.text}
                  </StatusPill>,
                  <span class="agents-state" data-testid={`app-keys-by-${key.id}`}>
                    <span>{key.who}</span>
                    <span class="agents-state-when">{timeOf(key.made_at)}</span>
                  </span>,
                ],
                actions:
                  key.state === 'revoked' ? null : (
                    <Button
                      size="small"
                      testId={`app-keys-revoke-${key.id}`}
                      label={t('keys.revoke.label', { id: key.id })}
                      onClick={() => {
                        revoked.current = false;
                        setRevoking(key);
                      }}
                    >
                      {t('keys.revoke')}
                    </Button>
                  ),
              };
            })}
          />
        </div>
      )}
      <MakeKeyDialog
        open={making}
        onClose={() => setMaking(false)}
        onMade={(made) => {
          setStatus(t('keys.made', { id: made.client_key.id, folder: made.client_key.folder }));
          setRead((n) => n + 1);
        }}
      />
      <ConfirmDialog
        id="app-keys-revoke"
        item={revoking}
        title={(key) => t('keys.revoke.title', { id: key.id })}
        message={(key) => t('keys.revoke.message', { count: key.enrolled })}
        confirm={t('keys.revoke.confirm')}
        onCancel={() => setRevoking(null)}
        onConfirm={(key, fail) => {
          revokedAt.current = list.state === 'ready' ? list.items.findIndex((k) => k.id === key.id) : 0;
          return api.adminClientKeyRevoke(key.id).then(
            (now) => {
              revoked.current = true;
              setList((shownList) => (shownList.state === 'ready' ? { ...shownList, items: shownList.items.map((k) => (k.id === now.id ? now : k)) } : shownList));
              setRevoking(null);
              setStatus(t('keys.revoked', { id: key.id, count: key.enrolled }));
              setRead((n) => n + 1);
            },
            (e: unknown) => {
              if (signedOut(e)) {
                onSignedOut();
                return;
              }
              if (notFound(e)) {
                // Its folder was removed meanwhile, and the key with it: the list says how it stands now.
                revoked.current = true;
                setRevoking(null);
                setStatus(t('keys.gone', { id: key.id }));
                setRead((n) => n + 1);
                return;
              }
              fail(messageOf(e));
            },
          );
        }}
        returnFocus={() => (revoked.current ? afterRevoke() : null)}
      />
    </>
  );
}

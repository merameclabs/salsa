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
import { useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks';

import { useAsked } from './ask.ts';
import { allPages, api, messageOf, notFound } from '../api.ts';
import { timeOf } from '../agents/parts.tsx';
import { Button } from '../ds/button.tsx';
import { ConfirmDialog } from '../ds/dialog.tsx';
import { EmptyState } from '../ds/empty-state.tsx';
import { Field } from '../ds/field.tsx';
import { keyRound, plus } from '../ds/icons.ts';
import { StatusPill, type Tone } from '../ds/pill.tsx';
import { Table } from '../ds/table.tsx';
import { type MessageKey, t } from '../messages/index.ts';
import { Unread } from '../views/states.tsx';
import { when } from '../when.ts';
import { EnrolSteps, windowsDownload } from './client-enrol.tsx';
import { FormDialog, useForm } from './form.tsx';
import { useRead } from './pages.ts';

/** How long a new key lasts: the dialog's choices, in seconds. */
const LASTS: readonly (readonly [string, MessageKey])[] = [
  ['3600', 'keys.lasts.hour'],
  ['86400', 'keys.lasts.day'],
  ['604800', 'keys.lasts.week'],
  ['2592000', 'keys.lasts.month'],
  ['31536000', 'keys.lasts.year'],
];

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

/** Make a key: the form, then the key shown once with the command for each computer. */
function MakeKeyDialog({ open, onClose, onMade }: {
  readonly open: boolean;
  readonly onClose: () => void;
  readonly onMade: (made: ClientKeyMade) => void;
}) {
  const form = useForm('app-keys', { folder: '', offers: 'desktop', 'shell-user': '', admit: 'no', cap: '100', 'per-minute': '60', lasts: '604800' }, open);
  const [made, setMade] = useState<ClientKeyMade | null>(null);
  // Closing forgets the key.
  useLayoutEffect(() => setMade(null), [open]);
  // More options (the cap and the rate, which few change): closed as the dialog opens, and opened
  // when the server refuses one of them. It looks as a provider's More options does (its classes).
  const [more, setMore] = useState(false);
  useLayoutEffect(() => setMore(false), [open]);
  useLayoutEffect(() => {
    if (form.at('cap') !== undefined || form.at('per-minute') !== undefined) setMore(true);
  }, [form.seq]);

  const make = () => {
    const { folder, offers, 'shell-user': shellUser, admit, cap, 'per-minute': perMinute, lasts } = form.values;
    form.setBusy(true);
    api
      .adminClientKeyMake({
        folder: folder.trim(),
        offers: offers as AdminClientKey['offers'],
        shell_user: offers !== 'desktop' && shellUser.trim() !== '' ? shellUser.trim() : null,
        admit: admit === 'yes',
        cap: Number(cap),
        per_minute: Number(perMinute),
        ttl_s: Number(lasts),
      })
      .then(
        (answer) => {
          form.setBusy(false);
          setMade(answer);
          onMade(answer);
        },
        (e: unknown) => form.refused(e, (error) => (error.name === '/ttl_s' ? 'lasts' : undefined)),
      );
  };

  const windows = made === null ? null : windowsDownload(made.downloads);
  return (
    <FormDialog
      form={form}
      class="keys-dialog"
      open={open}
      title={t(made === null ? 'keys.make.title' : 'keys.made.title')}
      message={made === null ? <p>{t('keys.make.message')}</p> : undefined}
      onClose={onClose}
      onSubmit={make}
      submit={t('keys.make.submit')}
      done={t('keys.made.done')}
      made={
        made && (
          <div class="admin-client-code">
            <p>{t('keys.made.text', { id: made.client_key.id, folder: made.client_key.folder, when: when(made.client_key.expires_at) })}</p>
            <Field id="app-keys-key" label={t('keys.made.key')} value={made.key} description={t('keys.made.once')} readOnly />
            <EnrolSteps
              id="app-keys"
              downloads={made.downloads}
              linux={keyCommand(made)}
              windows={windows === null ? null : keyCommand(made, windows)}
              run={t('keys.made.step.run')}
            />
            {made.client_key.shell_user !== null && <p class="admin-secret-note">{t('keys.made.on.linux.shell')}</p>}
            {made.client_key.admit && <p class="admin-secret-note">{t('keys.made.admit')}</p>}
          </div>
        )
      }
    >
      {form.field('folder', t('keys.folder'), { description: t('keys.folder.help'), required: true, first: true })}
      {form.select('offers', t('keys.offers'), [
        { value: 'desktop', label: t('keys.offers.desktop') },
        { value: 'shell', label: t('keys.offers.shell') },
        { value: 'both', label: t('keys.offers.both') },
      ])}
      {form.values.offers !== 'desktop' && form.field('shell-user', t('keys.shell-user'), { description: t('keys.shell-user.help'), required: true })}
      {form.select('admit', t('keys.admit'), [
        { value: 'no', label: t('keys.admit.no') },
        { value: 'yes', label: t('keys.admit.yes') },
      ])}
      {form.select('lasts', t('keys.lasts'), LASTS.map(([value, key]) => ({ value, label: t(key) })))}
      <details class="providers-more" data-testid="app-keys-more" open={more} onToggle={(e) => setMore((e.currentTarget as HTMLDetailsElement).open)}>
        <summary data-testid="app-keys-more-summary">{t('keys.more')}</summary>
        <div class="providers-more-fields">
          {form.field('cap', t('keys.cap'), { type: 'number', description: t('keys.cap.help'), required: true })}
          {form.field('per-minute', t('keys.per-minute'), { type: 'number', description: t('keys.per-minute.help'), required: true })}
        </div>
      </details>
    </FormDialog>
  );
}

export function KeysView() {
  const [list, setList, load] = useRead(() => allPages((page) => api.adminClientKeyList(page)).then((items) => ({ items })));
  const [status, setStatus] = useState('');
  const [making, setMaking] = useState(false);
  const [revoking, setRevoking] = useState<AdminClientKey | null>(null);
  const table = useRef<HTMLDivElement>(null);
  // The revoked row's place, for the focus after it (the next live row's Revoke), once a revoke
  // closed the dialog; else the focus goes back to the row's Revoke.
  const revokedAt = useRef(0);
  const revoked = useRef(false);
  useAsked('key', () => setMaking(true));

  useEffect(load, []);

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
      <Unread read={list} onRetry={load} />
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
            captionHidden
            columns={[t('keys.key'), t('keys.folder'), t('keys.offers.short'), t('keys.enrolled'), t('keys.state')]}
            actions={t('keys.actions')}
            rows={list.items.map((key) => {
              const pill = standing(key);
              return {
                key: key.id,
                header: (
                  <span class="admin-two">
                    <code class="admin-client-code-value" data-testid={`app-keys-id-${key.id}`}>
                      {key.id}
                    </code>
                    <span class="admin-two-more" data-testid={`app-keys-by-${key.id}`}>
                      {t('keys.by', { who: key.who })} {timeOf(key.made_at)}
                    </span>
                  </span>
                ),
                cells: [
                  <span data-testid={`app-keys-folder-${key.id}`}>{key.folder}</span>,
                  <span class="admin-two">
                    <span>{t(`keys.offers.${key.offers}`)}</span>
                    {key.admit && <span class="admin-two-more">{t('keys.admit.short')}</span>}
                  </span>,
                  <span data-testid={`app-keys-enrolled-${key.id}`}>{t('keys.enrolled.count', { count: key.enrolled, cap: key.cap })}</span>,
                  <StatusPill tone={pill.tone} testId={`app-keys-state-${key.id}`}>
                    {pill.text}
                  </StatusPill>,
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
          load();
        }}
      />
      <ConfirmDialog
        id="app-keys-revoke"
        item={revoking}
        title={(key) => t('keys.revoke.title', { id: key.id })}
        message={(key) => (key.enrolled === 0 ? t('keys.revoke.message.none') : t('keys.revoke.message', { count: key.enrolled }))}
        confirm={t('keys.revoke.confirm')}
        onCancel={() => setRevoking(null)}
        onConfirm={(key, fail) => {
          revokedAt.current = list.state === 'ready' ? list.items.findIndex((k) => k.id === key.id) : 0;
          return api.adminClientKeyRevoke(key.id).then(
            (now) => {
              revoked.current = true;
              setList((shownList) => (shownList.state === 'ready' ? { ...shownList, items: shownList.items.map((k) => (k.id === now.id ? now : k)) } : shownList));
              setRevoking(null);
              setStatus(key.enrolled === 0 ? t('keys.revoked.none', { id: key.id }) : t('keys.revoked', { id: key.id, count: key.enrolled }));
              load();
            },
            (e: unknown) => {
              if (notFound(e)) {
                // Its folder was removed meanwhile, and the key with it: the list says how it stands now.
                revoked.current = true;
                setRevoking(null);
                setStatus(t('keys.gone', { id: key.id }));
                load();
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

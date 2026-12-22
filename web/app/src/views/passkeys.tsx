// Preferences' passkeys: a signed-in person's own
// passkeys, every page of `passkey_list`; Add a passkey (`passkey_registration_start`, the browser's
// `navigator.credentials.create`, then `passkey_create`); and Remove, through a dialog whose Cancel
// has the focus, with the item's `etag`. A local account's last passkey is refused by the server, and
// its words show here.

import type { Passkey } from '@salsa/api';
import { useContext, useEffect, useState } from 'preact/hooks';

import { allPages, api, isCode, messageOf, signedOut } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { ConfirmDialog } from '../ds/dialog.tsx';
import { t } from '../messages/index.ts';
import { createPasskey, passkeysSupported } from '../webauthn.ts';
import { when } from '../when.ts';
import { ErrorState, Loading } from './states.tsx';
import { User } from './user.ts';

type List =
  | { readonly state: 'loading' }
  | { readonly state: 'error'; readonly message: string }
  | { readonly state: 'ready'; readonly items: readonly Passkey[] };

function everyPasskey(): Promise<Passkey[]> {
  return allPages((cursor) => api.passkeyList(cursor === undefined ? {} : { cursor }));
}

export function PasskeysSection() {
  const { signedOut: onSignedOut } = useContext(User);
  const [list, setList] = useState<List>({ state: 'loading' });
  const [adding, setAdding] = useState(false);
  const [status, setStatus] = useState('');
  const [error, setError] = useState<string | null>(null);
  const [removing, setRemoving] = useState<Passkey | null>(null);
  const supported = passkeysSupported();

  const failed = (e: unknown) => {
    if (signedOut(e)) onSignedOut();
    else setList({ state: 'error', message: messageOf(e) });
  };
  const load = () => {
    everyPasskey().then((items) => setList({ state: 'ready', items }), failed);
  };
  useEffect(load, []);

  const add = () => {
    setAdding(true);
    setStatus('');
    setError(null);
    api
      .passkeyRegistrationStart()
      .then(async (started) => {
        const credential = await createPasskey(started.publicKey);
        return api.passkeyCreate({ ceremony: started.ceremony, credential });
      })
      .then(
        () => {
          setAdding(false);
          setStatus(t('passkeys.added'));
          load();
        },
        (e: unknown) => {
          setAdding(false);
          if (signedOut(e)) onSignedOut();
          else if (isCode(e, 403)) setError(t('passkeys.reauth'));
          else setError(t('passkeys.failed'));
        },
      );
  };



  return (
    <section class="prefs-passkeys" data-testid="app-prefs-passkeys" aria-labelledby="app-prefs-passkeys-title">
      <h2 id="app-prefs-passkeys-title">{t('passkeys.title')}</h2>
      {list.state === 'loading' && <Loading />}
      {list.state === 'error' && <ErrorState message={list.message} onRetry={load} />}
      {list.state === 'ready' &&
        (list.items.length === 0 ? (
          <p data-testid="app-passkeys-empty">{t('passkeys.empty')}</p>
        ) : (
          <ul class="passkeys" data-testid="app-passkeys-list" aria-label={t('passkeys.list')}>
            {list.items.map((passkey) => {
              const added = when(passkey.created_at);
              return (
                <li key={passkey.id} data-testid={`app-passkey-${passkey.id}`}>
                  <span>
                    {passkey.last_used_at === null
                      ? t('passkeys.item.never', { added })
                      : t('passkeys.item', { added, used: when(passkey.last_used_at) })}
                  </span>
                  <Button testId={`app-passkey-remove-${passkey.id}`} label={t('passkeys.remove.label', { added })} onClick={() => setRemoving(passkey)}>
                    {t('passkeys.remove')}
                  </Button>
                </li>
              );
            })}
          </ul>
        ))}
      {supported ? (
        <p>
          <Button testId="app-passkey-add" busy={adding} onClick={add}>
            {t('passkeys.add')}
          </Button>
        </p>
      ) : (
        <p class="view-text" data-testid="app-passkeys-unsupported">
          {t('passkeys.unsupported')}
        </p>
      )}
      <p role="status" data-testid="app-passkeys-status" class="admin-status">
        {status}
      </p>
      {error !== null && (
        <p role="alert" class="state-error" data-testid="app-passkeys-error">
          {error}
        </p>
      )}
      <ConfirmDialog
        id="app-passkey-remove"
        item={removing}
        title={() => t('passkeys.remove.title')}
        message={() => t('passkeys.remove.message')}
        confirm={t('passkeys.remove.confirm')}
        variant="primary"
        onCancel={() => setRemoving(null)}
        onConfirm={(passkey) => {
          setStatus('');
          setError(null);
          return api.passkeyDelete(passkey.id, { ifMatch: passkey.etag }).then(
            () => {
              setRemoving(null);
              setStatus(t('passkeys.removed'));
              load();
            },
            (e: unknown) => {
              setRemoving(null);
              if (signedOut(e)) onSignedOut();
              else if (isCode(e, 403)) setError(e.detail);
              else {
                setError(messageOf(e));
                load();
              }
            },
          );
        }}
      />
    </section>
  );
}

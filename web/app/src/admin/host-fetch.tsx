// Host trust from the app: under an ssh target's host key pin and an rdp target's
// certificate pin, Fetch the key (or the certificate) from the host asks the server for what the host presents
// (`admin_host_fetch`, through the dialer and a sandboxed adapter, audited), shows it, and pins it
// only when the admin chooses Pin this key (or certificate): nothing is trusted on first use.
//
// - The fetch is of the form's host and port as they are now. Changing either (or the kind)
//   drops what was fetched, so a pin is never taken from another address. A fetch still in flight
//   then is dropped too, as is any fetch a later one replaced: only the latest fetch of the form's
//   address as it is now may answer.
// - What the host presented: an SSH key's algorithm and fingerprint; a certificate's subject,
//   issuer, validity and SHA-256. Pin puts the fingerprint or SHA-256 in the field, and the
//   save checks it as any pin; a field that already holds it says so.
// - A refusal says why in words, with the server's detail: the destination policy, or a host that
//   didn't answer as an SSH (or RDP) server.

import type { HostIdentity } from '@salsa/api';
import { useEffect, useRef, useState } from 'preact/hooks';

import { api, isCode, messageOf } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { t } from '../messages/index.ts';

export type FetchKind = 'ssh' | 'rdp';

export interface HostFetchProps {
  readonly kind: FetchKind;
  /** The form's host and port, as typed. */
  readonly host: string;
  readonly port: string;
  /** The pin field's value now. */
  readonly pinned: string;
  /** Puts `pin` in the pin field. */
  readonly onPin: (pin: string) => void;
}

type State =
  | { readonly state: 'idle' }
  | { readonly state: 'busy' }
  | { readonly state: 'fetched'; readonly identity: HostIdentity }
  | { readonly state: 'failed'; readonly message: string };

/** The pin what the host presented makes. */
function pinOf(identity: HostIdentity): string {
  return identity.ssh?.fingerprint ?? identity.rdp?.sha256 ?? '';
}

/** `port` as a port number, or null. */
function portOf(port: string): number | null {
  const n = Number(port.trim());
  return Number.isInteger(n) && n >= 1 && n <= 65535 ? n : null;
}

export function HostFetch({ kind, host, port, pinned, onPin }: HostFetchProps) {
  const [shown, setShown] = useState<State>({ state: 'idle' });
  const [justPinned, setJustPinned] = useState(false);
  // The latest fetch's number: an answer to any other is of an address the form no longer holds,
  // or one a later fetch replaced, and is dropped.
  const latest = useRef(0);
  // What was fetched is of this address only.
  useEffect(() => {
    latest.current += 1;
    setShown({ state: 'idle' });
    setJustPinned(false);
  }, [kind, host, port]);
  useEffect(
    () => () => {
      latest.current += 1;
    },
    [],
  );

  const fetchIt = () => {
    latest.current += 1;
    const ticket = latest.current;
    const at = host.trim();
    const number = portOf(port);
    setJustPinned(false);
    if (at === '' || number === null) {
      setShown({ state: 'failed', message: t('admin.fetch.address-first') });
      return;
    }
    setShown({ state: 'busy' });
    api.adminHostFetch({ kind, host: at, port: number }).then(
      (identity) => {
        if (ticket === latest.current) setShown({ state: 'fetched', identity });
      },
      (e: unknown) => {
        if (ticket !== latest.current) return;
        const message = isCode(e, 403, 'target_denied')
          ? t('admin.fetch.denied', { host: `${at}:${String(number)}` })
          : isCode(e, 503)
            ? t(kind === 'ssh' ? 'admin.fetch.unavailable.ssh' : 'admin.fetch.unavailable.rdp', { detail: e.detail })
            : isCode(e, 400)
              ? t('admin.fetch.invalid', { detail: e.detail })
              : messageOf(e);
        setShown({ state: 'failed', message });
      },
    );
  };

  const identity = shown.state === 'fetched' ? shown.identity : null;
  const pin = identity === null ? '' : pinOf(identity);
  const isPinned = pin !== '' && pinned.trim() === pin;
  return (
    <div class="admin-fetch" data-testid={`admin-fetch-${kind}`}>
      <div class="admin-secret-buttons">
        <Button testId={`admin-fetch-${kind}-button`} busy={shown.state === 'busy'} onClick={fetchIt}>
          {shown.state === 'busy' ? t('admin.fetch.busy') : t(kind === 'ssh' ? 'admin.fetch.ssh' : 'admin.fetch.rdp')}
        </Button>
      </div>
      {shown.state === 'failed' && (
        <p role="alert" class="admin-fetch-error" data-testid={`admin-fetch-${kind}-error`}>
          {shown.message}
        </p>
      )}
      {identity !== null && (
        <div class="admin-fetch-result" data-testid={`admin-fetch-${kind}-result`}>
          <p>{t(kind === 'ssh' ? 'admin.fetch.presented.ssh' : 'admin.fetch.presented.rdp', { host: `${identity.host}:${identity.port}` })}</p>
          <dl>
            {identity.ssh && (
              <>
                <dt>{t('admin.fetch.algorithm')}</dt>
                <dd data-testid="admin-fetch-algorithm">{identity.ssh.algorithm}</dd>
                <dt>{t('admin.fetch.fingerprint')}</dt>
                <dd data-testid="admin-fetch-fingerprint">
                  <code>{identity.ssh.fingerprint}</code>
                </dd>
              </>
            )}
            {identity.rdp && (
              <>
                <dt>{t('admin.fetch.subject')}</dt>
                <dd data-testid="admin-fetch-subject">{identity.rdp.subject}</dd>
                <dt>{t('admin.fetch.issuer')}</dt>
                <dd data-testid="admin-fetch-issuer">{identity.rdp.issuer}</dd>
                <dt>{t('admin.fetch.validity')}</dt>
                <dd data-testid="admin-fetch-validity">{t('admin.fetch.validity.range', { from: identity.rdp.not_before, to: identity.rdp.not_after })}</dd>
                <dt>{t('admin.fetch.sha256')}</dt>
                <dd data-testid="admin-fetch-sha256">
                  <code>{identity.rdp.sha256}</code>
                </dd>
              </>
            )}
          </dl>
          {kind === 'ssh' ? (
            <p class="admin-secret-note">{t('admin.fetch.check')}</p>
          ) : (
            <>
              <p class="admin-secret-note">{t('admin.fetch.check.rdp')}</p>
              <p>
                <code data-testid="admin-fetch-command">{t('admin.fetch.check.rdp.command')}</code>
              </p>
            </>
          )}
          {isPinned ? (
            <p role="status" data-testid={`admin-fetch-${kind}-status`}>
              {t(justPinned ? 'admin.fetch.pinned' : 'admin.fetch.already')}
            </p>
          ) : (
            <>
              {pinned.trim() !== '' && (
                <p role="status" data-testid={`admin-fetch-${kind}-status`}>
                  {t('admin.fetch.differs')}
                </p>
              )}
              <div class="admin-secret-buttons">
                <Button
                  testId={`admin-fetch-${kind}-pin`}
                  onClick={() => {
                    onPin(pin);
                    setJustPinned(true);
                  }}
                >
                  {t(kind === 'ssh' ? 'admin.fetch.pin.ssh' : 'admin.fetch.pin.rdp')}
                </Button>
              </div>
            </>
          )}
        </div>
      )}
    </div>
  );
}

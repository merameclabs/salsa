// The SSH user CA in the app: in the form of an ssh target that a host's sshd
// signs in to, after its password, what that host needs to take Salsa's certificates, each with Copy,
// so that an admin adding a machine needs no shell on Salsa's server (`salsa ca show`, `salsa
// target list`). They are open while they are the next step (`open`: a new connection with no
// password, a saved one whose host just refused the sign-in), and folded under their heading
// otherwise: a host is set up once, and the form is read many times.
//
// 1. Salsa's SSH user CA (`admin_ssh_user_ca_get`), its public key's line and fingerprint, for the
//    file sshd_config's `TrustedUserCAKeys` names;
// 2. the target's principal, `NAME/USER` (AdminTarget's `principal`), from the form as it is now,
//    for the account's file in `AuthorizedPrincipalsFile`'s directory;
// 3. the two `sshd_config` lines (ssh-host.ts).

import type { SshUserCa } from '@salsa/api';
import { useEffect, useState } from 'preact/hooks';

import { api, messageOf } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { type MessageKey, t } from '../messages/index.ts';
import { CA_FILE, PRINCIPALS, SSHD_LINES, principalOf } from './ssh-host.ts';

type Ca = { readonly state: 'loading' } | { readonly state: 'ready'; readonly ca: SshUserCa } | { readonly state: 'failed'; readonly message: string };

type Copyable = 'key' | 'principal' | 'config';
type Copied = { readonly what: Copyable; readonly ok: boolean } | null;
const COPIED = { key: 'admin.ssh-setup.copied.key', principal: 'admin.ssh-setup.copied.principal', config: 'admin.ssh-setup.copied.config' } as const satisfies Record<Copyable, MessageKey>;

export function SshHostSetup({ name, user, open: wanted }: { readonly name: string; readonly user: string; readonly open: boolean }) {
  // Open as its caller wants it, until the admin folds or opens it; and again when that changes.
  const [open, setOpen] = useState(wanted);
  useEffect(() => setOpen(wanted), [wanted]);
  const [ca, setCa] = useState<Ca>({ state: 'loading' });
  const [copied, setCopied] = useState<Copied>(null);
  useEffect(() => {
    api.adminSshUserCaGet().then(
      (answer) => setCa({ state: 'ready', ca: answer }),
      (e: unknown) => {
        setCa({ state: 'failed', message: messageOf(e) });
      },
    );
  }, []);

  const copy = (what: Copyable, text: string) => {
    navigator.clipboard.writeText(text).then(
      () => setCopied({ what, ok: true }),
      () => setCopied({ what, ok: false }),
    );
  };
  const principal = principalOf(name, user);

  return (
    <details class="admin-fetch-result admin-setup" data-testid="admin-ssh-setup" open={open} onToggle={(e) => setOpen((e.currentTarget as HTMLDetailsElement).open)}>
      <summary data-testid="admin-ssh-setup-toggle">
        <span class="admin-standing">
          <h3>{t('admin.ssh-setup.title')}</h3>
          <span class="admin-secret-note">{t('admin.ssh-setup.hint')}</span>
        </span>
      </summary>
      <div class="admin-setup-steps">
        <p>{t('admin.ssh-setup.text')}</p>
        <p>{t('admin.ssh-setup.key', { file: CA_FILE })}</p>
        {ca.state === 'loading' && <p class="admin-secret-note">{t('admin.ssh-setup.loading')}</p>}
        {ca.state === 'failed' && (
          <p role="alert" class="admin-fetch-error">
            {t('admin.ssh-setup.failed', { detail: ca.message })}
          </p>
        )}
        {ca.state === 'ready' && (
          <>
            <pre class="admin-client-command" data-testid="admin-ssh-setup-key">
              <code>{ca.ca.public_key}</code>
            </pre>
            {/* Monospaced, on a line of its own width: a proportional one wrapped by its letters. */}
            <p data-testid="admin-ssh-setup-fingerprint">
              {t('admin.ssh-setup.fingerprint')} <code>{ca.ca.fingerprint}</code>
            </p>
            <div class="admin-secret-buttons">
              <Button testId="admin-ssh-setup-copy-key" label={t('admin.ssh-setup.copy.key')} onClick={() => copy('key', ca.ca.public_key)}>
                {t('admin.client.copy')}
              </Button>
            </div>
          </>
        )}
        {principal === null ? (
          <p data-testid="admin-ssh-setup-no-principal">{t('admin.ssh-setup.principal.none', { dir: PRINCIPALS })}</p>
        ) : (
          <>
            <p>{t('admin.ssh-setup.principal', { file: `${PRINCIPALS}/${user}` })}</p>
            <pre class="admin-client-command" data-testid="admin-ssh-setup-principal">
              <code>{principal}</code>
            </pre>
            <div class="admin-secret-buttons">
              <Button testId="admin-ssh-setup-copy-principal" label={t('admin.ssh-setup.copy.principal')} onClick={() => copy('principal', principal)}>
                {t('admin.client.copy')}
              </Button>
            </div>
          </>
        )}
        <p>{t('admin.ssh-setup.config')}</p>
        <pre class="admin-client-command" data-testid="admin-ssh-setup-config">
          <code>{SSHD_LINES}</code>
        </pre>
        <div class="admin-secret-buttons">
          <Button testId="admin-ssh-setup-copy-config" label={t('admin.ssh-setup.copy.config')} onClick={() => copy('config', SSHD_LINES)}>
            {t('admin.client.copy')}
          </Button>
        </div>
        <p class="admin-secret-note">{t('admin.ssh-setup.reads')}</p>
        <p role="status" class="admin-secret-note" data-testid="admin-ssh-setup-copied">
          {copied === null ? '' : copied.ok ? t(COPIED[copied.what]) : t('admin.ssh-setup.copy-failed')}
        </p>
      </div>
    </details>
  );
}

// A client target's computer: in the editor of a stored client target (a vnc
// target whose address is the Salsa client), above its form. The computer runs `salsa-client`,
// which dials out to Salsa, so it needs no inbound port.
//
// - Where it stands, from AdminTarget's `client`: no computer enrolled yet; or the computer that
//   enrolled, and whether its client is connected now.
// - "Make an enrolment code" (`admin_target_client_code`): the code, shown this once, with its end;
//   the client's downloads (`/download/FILE`, `[client] downloads`), or why there are none; and
//   the command to run on the computer, with the server's URL, the code and the certificate's pin:
//   Linux's, and Windows' too when the server offers the Windows build,
//   where the client offers the computer's own screen and starts at each logon.
//   On plain http://localhost, which no other computer reaches, it says what to do first instead.
//   A new code replaces the last; enrolling a second computer shuts out the first, which the
//   button's words say once one has enrolled.
// - While a code is shown and its computer hasn't connected, the target is read again every few
//   seconds: once it has, the code is gone (used) and the status says the computer is connected.
// - While the form gives the target an address in place of its client (`leaving`), the panel says
//   what saving does (its sessions end and its client stops) in place of its status and its code.

import type { ClientCode, ClientStatus } from '@salsa/api';
import { useEffect, useRef, useState } from 'preact/hooks';

import { api, messageOf, notFound } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { LICENCE_FILES } from '../licences.ts';
import { t } from '../messages/index.ts';
import { when } from '../when.ts';

/** How often the target is read while a code waits for its computer. */
const POLL_MS = 2000;

export interface ClientEnrolProps {
  /** The stored client target's name. */
  readonly name: string;
  /** Its enrolment, as last read. */
  readonly client: ClientStatus;
  /** The enrolment read again. */
  readonly onClient: (client: ClientStatus) => void;
  /** Whether the form, as it stands, gives the target an address in place of its client. */
  readonly leaving: boolean;
}

/** The Windows build among the downloads, if the server offers one. */
export function windowsDownload(downloads: readonly string[]): string | null {
  return downloads.find((file) => file.startsWith('salsa-client-windows-')) ?? null;
}

/** The command that enrols the computer, as it is typed there: on Linux, or on Windows with the
 * Windows build's file name. */
export function enrolCommand(code: ClientCode, windows: string | null = null): string {
  return t(windows === null ? 'admin.client.command' : 'admin.client.command.windows', { url: code.url, code: code.code, pin: code.pin ?? '', file: windows ?? '' });
}

/** Whether Salsa is on plain http://localhost, which no other computer reaches: enrolling waits for
 * a name and a certificate, and the page says where that is written. */
const localOnly = () => location.protocol === 'http:';

const LocalOnly = () => (
  <p class="admin-secret-note" data-testid="app-admin-client-local">
    {t('admin.client.local')}
  </p>
);

export function ClientEnrol({ name, client, onClient, leaving }: ClientEnrolProps) {
  const [code, setCode] = useState<ClientCode | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // The computer enrolled when the code was made: a code is used once another (or the same one,
  // again) has enrolled since.
  const enrolledBefore = useRef<string | null>(null);
  const used = code !== null && client.enrolled_at !== null && client.enrolled_at !== enrolledBefore.current;
  const waiting = code !== null && !(used && client.connected);

  useEffect(() => {
    if (!waiting) return undefined;
    const timer = window.setInterval(() => {
      api.adminTargetGet(name).then(
        (answer) => {
          if (answer.client !== null) {
            onClient(answer.client);
            return;
          }
          // Given an address meanwhile: no longer a client target, so its code enrols nothing.
          setCode(null);
          setError(t('admin.client.gone', { name }));
        },
        (e: unknown) => {
          if (notFound(e)) {
            // Deleted meanwhile, in another tab or by another admin: its code enrols nothing now.
            setCode(null);
            setError(t('admin.client.gone', { name }));
          }
          // Anything else is tried again at the next read.
        },
      );
    }, POLL_MS);
    return () => window.clearInterval(timer);
  }, [waiting, name]);

  const make = () => {
    setBusy(true);
    setError(null);
    api.adminTargetClientCode(name).then(
      (made) => {
        setBusy(false);
        enrolledBefore.current = client.enrolled_at;
        setCode(made);
      },
      (e: unknown) => {
        setBusy(false);
        setError(notFound(e) ? t('admin.client.gone', { name }) : messageOf(e));
      },
    );
  };

  const windows = code === null ? null : windowsDownload(code.downloads);
  const status =
    client.hostname === null || client.enrolled_at === null
      ? t('admin.client.none')
      : t(client.connected ? 'admin.client.connected' : 'admin.client.offline', { host: client.hostname, at: when(client.enrolled_at) });

  return (
    <section class="admin-section admin-client" aria-labelledby="app-admin-client-title" data-testid="app-admin-client">
      <div class="admin-section-head">
        <h2 id="app-admin-client-title">{t('admin.client.title')}</h2>
        <p>{t('admin.client.text')}</p>
      </div>
      <p role="status" data-testid="app-admin-client-status" class={leaving ? 'admin-client-leaving' : undefined}>
        {leaving ? t(client.hostname === null ? 'admin.client.leaving.none' : 'admin.client.leaving', { name, host: client.hostname ?? '' }) : status}
      </p>
      {!leaving && localOnly() && <LocalOnly />}
      {!leaving && !localOnly() && (
        <>
          {code === null && client.code_expires_at !== null && (
            <p class="admin-secret-note">
              {t('admin.client.earlier', { at: when(client.code_expires_at) })}
            </p>
          )}
          <div class="admin-secret-buttons">
            <Button testId="app-admin-client-code" busy={busy} onClick={make}>
              {t(client.hostname === null ? 'admin.client.make' : 'admin.client.again')}
            </Button>
          </div>
          {client.hostname !== null && code === null && <p class="admin-secret-note">{t('admin.client.again.note', { host: client.hostname })}</p>}
          {error !== null && (
            <p role="alert" class="admin-fetch-error" data-testid="app-admin-client-error">
              {error}
            </p>
          )}
          {code !== null && !used && (
            <div class="admin-fetch-result admin-client-code" data-testid="app-admin-client-made">
              <p>
                {t('admin.client.code', { at: when(code.expires_at) })} <code class="admin-client-code-value" data-testid="app-admin-client-code-value">{code.code}</code>
              </p>
              <EnrolSteps key={code.code} id="app-admin-client" downloads={code.downloads} linux={enrolCommand(code)} windows={windows === null ? null : enrolCommand(code, windows)} />
              <p class="admin-secret-note">{t('admin.client.vnc')}</p>
              {windows !== null && <p class="admin-secret-note" data-testid="app-admin-client-windows-note">{t('admin.client.windows')}</p>}
              <p class="admin-secret-note">{t('admin.client.pin')}</p>
            </div>
          )}
        </>
      )}
    </section>
  );
}

/** How a computer enrols, as a code's panel and a new key's dialog show it, in two steps: the
 * client's downloads (or why there are none), and the command to run there, Linux's and (with the
 * Windows build) Windows', each with Copy beside it; the client's licences last, in small print.
 * Its test ids start `id`. */
export function EnrolSteps({ id, downloads, linux, windows, run = t('admin.client.step.run') }: {
  readonly id: string;
  readonly downloads: readonly string[];
  readonly linux: string;
  readonly windows: string | null;
  readonly run?: string;
}) {
  const [copied, setCopied] = useState<'yes' | 'failed' | null>(null);
  const copy = (text: string) => {
    navigator.clipboard.writeText(text).then(
      () => setCopied('yes'),
      () => setCopied('failed'),
    );
  };
  if (localOnly()) return <LocalOnly />;
  return (
    <>
      <div class="admin-secret">
      <h3>{t('admin.client.step.download')}</h3>
      {downloads.length === 0 ? (
        <p data-testid={`${id}-no-downloads`}>{t('admin.client.no-downloads')}</p>
      ) : (
        <ul class="admin-client-downloads">
          {downloads.map((name) => (
            <li key={name}>
              <a href={`/download/${encodeURIComponent(name)}`} download={name} data-testid={`${id}-download-${name}`}>
                {name}
              </a>
            </li>
          ))}
        </ul>
      )}
      <p class="admin-secret-note">{t('admin.client.step.save')}</p>
      </div>
      <div class="admin-secret">
      <h3>{run}</h3>
      {windows !== null && <p>{t('admin.client.on.linux')}</p>}
      <div class="enrol-command">
        <pre class="admin-client-command" data-testid={`${id}-command`}>
          <code>{linux}</code>
        </pre>
        <Button size="small" testId={`${id}-copy`} label={t('admin.client.copy.label')} onClick={() => copy(linux)}>
          {t('admin.client.copy')}
        </Button>
      </div>
      {windows !== null && (
        <>
          <p>{t('admin.client.on.windows')}</p>
          <div class="enrol-command">
            <pre class="admin-client-command" data-testid={`${id}-command-windows`}>
              <code>{windows}</code>
            </pre>
            <Button size="small" testId={`${id}-copy-windows`} label={t('admin.client.copy.windows.label')} onClick={() => copy(windows)}>
              {t('admin.client.copy')}
            </Button>
          </div>
        </>
      )}
      <p role="status" class="admin-secret-note" data-testid={`${id}-copied`}>
        {copied === 'yes' ? t('admin.client.copied') : copied === 'failed' ? t('admin.client.copy-failed') : ''}
      </p>
      </div>
      <p class="admin-secret-note" data-testid={`${id}-licences`}>
        {t('admin.client.licences')}{' '}
        {LICENCE_FILES.map(([name, at], i) => (
          <span key={name}>
            {i > 0 && ', '}
            <a href={at} target="_blank" rel="noopener" data-testid={`${id}-licence-${name}`}>
              <code>{name}</code>
            </a>
          </span>
        ))}
      </p>
    </>
  );
}

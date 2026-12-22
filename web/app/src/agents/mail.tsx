// The mail server, on the server's settings page: the
// one notifications go out through to a person with no browser that shows them. A form of its
// host, port, security, user, password and from address (`admin_mail_get`, then `admin_mail_put`
// with `If-None-Match: *` the first time, else by the tag it read); the password is a password
// field, sent and never read back: left empty it keeps the one kept, which the server keeps only
// for the same host, port, security and user, as the form says before it sends. Send a test mail
// (`admin_mail_test`) mails the signed-in admin's own verified email now, and its outcome is said
// under the buttons: sent, or the mail server's refusal, a TLS failure, no verified email. Remove
// (`admin_mail_delete`) forgets it and its password. When the server config names `[smtp]`, it
// wins, and the section says so, with its host and port, as a save does.

import type { AdminMail, MailWrite } from '@salsa/api';
import { useContext, useEffect, useRef, useState } from 'preact/hooks';

import { api, fieldErrors, isCode, messageOf, notFound, signedOut } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { Field } from '../ds/field.tsx';
import { Select } from '../ds/select.tsx';
import { t } from '../messages/index.ts';
import { ErrorState, Loading } from '../views/states.tsx';
import { User } from '../views/user.ts';
import { mailInUseText, mailSavedText } from './admin-views.ts';

type Security = MailWrite['security'];
const SECURITIES: readonly Security[] = ['starttls', 'tls', 'none'];
/** Each security's port when none is typed, as the server's. */
const PORTS: Readonly<Record<Security, number>> = { starttls: 587, tls: 465, none: 25 };

type Read =
  | { readonly state: 'loading' }
  | { readonly state: 'error'; readonly message: string }
  | { readonly state: 'ready'; readonly mail: AdminMail };

/** Each field's error, and `form`: a refusal of none of them. */
type Errors = Partial<Record<'host' | 'port' | 'user' | 'password' | 'from' | 'form', string>>;

/** What the last action came to: said under the buttons, as a status or an alert. */
type Said = { readonly ok: boolean; readonly text: string } | null;

export function MailSection() {
  const { signedOut: onSignedOut } = useContext(User);
  const [read, setRead] = useState<Read>({ state: 'loading' });
  const [host, setHost] = useState('');
  const [port, setPort] = useState('');
  const [security, setSecurity] = useState<Security>('starttls');
  const [user, setUser] = useState('');
  const [password, setPassword] = useState('');
  const [from, setFrom] = useState('');
  const [errors, setErrors] = useState<Errors>({});
  const [busy, setBusy] = useState<'save' | 'test' | 'remove' | null>(null);
  const [said, setSaid] = useState<Said>(null);
  const hostRef = useRef<HTMLInputElement>(null);

  /** The form as `mail` has it. */
  const show = (mail: AdminMail) => {
    const s = mail.app?.settings;
    setHost(s?.host ?? '');
    setPort(s === undefined ? '' : String(s.port));
    setSecurity(s?.security ?? 'starttls');
    setUser(s?.user ?? '');
    setPassword('');
    setFrom(s?.from ?? '');
    setErrors({});
    setRead({ state: 'ready', mail });
  };
  const failed = (e: unknown): boolean => {
    if (signedOut(e)) {
      onSignedOut();
      return true;
    }
    return false;
  };
  const load = () => {
    setRead({ state: 'loading' });
    api.adminMailGet().then(show, (e: unknown) => {
      if (!failed(e)) setRead({ state: 'error', message: messageOf(e) });
    });
  };
  useEffect(load, []);
  /** Reads it again with the form kept on the page (and the focus where it is). */
  const refresh = () => {
    api.adminMailGet().then(show, (e: unknown) => {
      if (!failed(e)) setSaid({ ok: false, text: messageOf(e) });
    });
  };

  if (read.state === 'loading') return <Loading />;
  if (read.state === 'error') return <ErrorState message={read.message} onRetry={load} />;
  const mail = read.mail;
  const app = mail.app;

  const save = () => {
    const found: Errors = {};
    if (host.trim() === '') found.host = t('mail.required');
    const typed = port.trim() === '' ? null : Number(port);
    if (typed !== null && (!Number.isInteger(typed) || typed < 1 || typed > 65_535)) found.port = t('mail.port-invalid');
    if (from.trim() === '') found.from = t('mail.required');
    const named = user.trim();
    if (named !== '' && security === 'none') found.user = t('mail.user-clear');
    // A kept password goes only where it was written for: the server refuses it too.
    const kept =
      app !== null &&
      app.password.set &&
      app.settings.host === host.trim().toLowerCase() &&
      app.settings.port === (typed ?? PORTS[security]) &&
      app.settings.security === security &&
      app.settings.user === named;
    if (named !== '' && password === '' && !kept) found.password = app?.password.set ? t('mail.password-again') : t('mail.password-required');
    setErrors(found);
    setSaid(null);
    if (Object.keys(found).length > 0) return;
    setBusy('save');
    const body: MailWrite = {
      host: host.trim(),
      port: typed,
      security,
      user: named === '' ? null : named,
      from: from.trim(),
      ...(password === '' || named === '' ? {} : { password }),
    };
    api.adminMailPut(body, app === null ? { ifNoneMatch: '*' } : { ifMatch: app.etag }).then(
      (now) => {
        setBusy(null);
        show(now);
        setSaid({ ok: true, text: mailSavedText(now) });
      },
      (e: unknown) => {
        setBusy(null);
        if (failed(e)) return;
        // Changed or removed in another tab since this page read it: shown as it is now.
        if (isCode(e, 412) || notFound(e)) {
          setSaid({ ok: false, text: t('mail.stale') });
          refresh();
          return;
        }
        const at: Errors = {};
        for (const f of fieldErrors(e)) {
          if (f.name === '/host') at.host ??= f.detail;
          else if (f.name === '/port') at.port ??= f.detail;
          else if (f.name === '/user') at.user ??= f.detail;
          else if (f.name === '/password') at.password ??= f.detail;
          else if (f.name === '/from') at.from ??= f.detail;
          else at.form ??= f.detail;
        }
        setErrors(Object.keys(at).length > 0 ? at : { form: messageOf(e) });
      },
    );
  };

  const test = () => {
    setSaid(null);
    setBusy('test');
    api.adminMailTest().then(
      (tested) => {
        setBusy(null);
        setSaid({ ok: tested.sent, text: tested.message });
      },
      (e: unknown) => {
        setBusy(null);
        if (!failed(e)) setSaid({ ok: false, text: messageOf(e) });
      },
    );
  };

  const remove = () => {
    if (app === null) return;
    setSaid(null);
    setBusy('remove');
    api.adminMailDelete({ ifMatch: app.etag }).then(
      () => {
        setBusy(null);
        show({ ...mail, in_use: mail.config === null ? 'none' : 'config', app: null, etag: null });
        setSaid({ ok: true, text: t('mail.removed') });
        // Its button is gone: the focus goes to the form's first field.
        hostRef.current?.focus();
      },
      (e: unknown) => {
        setBusy(null);
        if (failed(e)) return;
        if (isCode(e, 412) || notFound(e)) {
          setSaid({ ok: false, text: t('mail.stale') });
          refresh();
          return;
        }
        setSaid({ ok: false, text: messageOf(e) });
      },
    );
  };

  return (
    <div class="mail-server">
      <p class="view-text mail-in-use" data-testid="app-mail-in-use">
        {mailInUseText(mail)}
      </p>
      <form
        id="app-mail-form"
        noValidate
        onSubmit={(e) => {
          e.preventDefault();
          if (busy === null) save();
        }}
      >
        <Field id="app-mail-host" label={t('mail.host')} description={t('mail.host.help')} value={host} onInput={setHost} inputRef={hostRef} error={errors.host} errorAlert required />
        <Select
          id="app-mail-security"
          label={t('mail.security')}
          description={t('mail.security.help')}
          value={security}
          choices={SECURITIES.map((s) => ({ value: s, label: t(`mail.security.${s}`) }))}
          onChange={(v) => {
            const next = v as Security;
            // A port that was the old security's own follows the new one's.
            if (port.trim() === String(PORTS[security])) setPort(String(PORTS[next]));
            setSecurity(next);
          }}
        />
        <Field
          id="app-mail-port"
          label={t('mail.port')}
          description={t('mail.port.help', { port: PORTS[security] })}
          type="number"
          value={port}
          onInput={setPort}
          error={errors.port}
          errorAlert
        />
        <Field id="app-mail-user" label={t('mail.user')} description={t('mail.user.help')} value={user} onInput={setUser} error={errors.user} errorAlert />
        <Field
          id="app-mail-password"
          label={t('mail.password')}
          description={app?.password.set ? t('mail.password.kept') : t('mail.password.help')}
          type="password"
          value={password}
          onInput={setPassword}
          error={errors.password}
          errorAlert
        />
        <Field id="app-mail-from" label={t('mail.from')} description={t('mail.from.help')} value={from} onInput={setFrom} error={errors.from} errorAlert required />
        {errors.form !== undefined && (
          <p role="alert" data-testid="app-mail-error" class="admin-status mail-refused">
            {errors.form}
          </p>
        )}
        <div class="policy-buttons">
          <Button variant="primary" type="submit" testId="app-mail-save" busy={busy === 'save'} disabled={busy !== null && busy !== 'save'}>
            {t('mail.save')}
          </Button>
          <Button testId="app-mail-test" busy={busy === 'test'} disabled={busy !== null && busy !== 'test'} onClick={test}>
            {t('mail.test')}
          </Button>
          {app !== null && (
            <Button testId="app-mail-remove" busy={busy === 'remove'} disabled={busy !== null && busy !== 'remove'} onClick={remove}>
              {t('mail.remove')}
            </Button>
          )}
        </div>
      </form>
      <p role="status" data-testid="app-mail-said" class="admin-status">
        {said?.ok === true && said.text}
      </p>
      <p role="alert" data-testid="app-mail-refused" class="admin-status mail-refused">
        {said?.ok === false && said.text}
      </p>
    </div>
  );
}

// First run: a new server's first admin, made from the
// link `salsa serve` printed. The view reads the code from the URL's fragment and takes it out of the
// URL (the history entry keeps it, so a reload still has it), asks `GET /auth/methods` whether first
// run is open, and completes it with the email, the name and a new passkey (`sign-in.ts`'s
// `completeFirstRun`). The new admin is then signed in: the shell loads `me`, and the app goes home.
//
// It asks for what it doesn't know: the link's code isn't a field unless the page was opened
// without one, or the server refused it. An empty email or name is said at its field, before
// anything is asked of the server.
//
// Its steps show where the admin is: their passkey (this page), then the server's
// set-up (home's checklist, whose title the second step's is).
//
// The body of its page: the shell gives it its root and heading (the welcome card), and loads it with
// the person's views' chunk.

import { useContext, useEffect, useRef, useState } from 'preact/hooks';

import { Field } from '../ds/field.tsx';
import { Form, type FormError } from '../ds/form.tsx';
import { codeFromFragment } from '../first-run.ts';
import { t } from '../messages/index.ts';
import { go } from '../navigate.ts';
import { BASE, href } from '../routes.ts';
import { completeFirstRun, SignInError, signInMethods } from '../sign-in.ts';
import { passkeysSupported } from '../webauthn.ts';
import { Loading } from './states.tsx';
import { User } from './user.ts';

const FIELDS = { code: 'app-first-run-code', email: 'app-first-run-email', name: 'app-first-run-name' } as const;
type FieldName = keyof typeof FIELDS;

interface Errors {
  readonly list: readonly FormError[];
  readonly at: Partial<Record<FieldName, string>>;
  readonly seq: number;
}

/** Where the history entry keeps the code once it is out of the URL, so that a reload of the tab
 * still has it (and the URL, its title and the address bar don't). */
const KEPT = 'salsaSetupCode';

/** The fragment's code, else the one this history entry kept, read once as the module first renders
 * the view; taken out of the URL, and kept in the entry's state. */
function takeCode(): string {
  const kept: unknown = (history.state as Record<string, unknown> | null)?.[KEPT];
  const code = codeFromFragment(location.hash) ?? (typeof kept === 'string' ? kept : null);
  if (location.hash !== '' || code !== null) {
    const state = code === null ? history.state : { ...((history.state as object | null) ?? {}), [KEPT]: code };
    history.replaceState(state, '', location.pathname + location.search);
  }
  return code ?? '';
}

/** Where the admin is: their passkey now, then the server's set-up, which home's checklist leads. */
function Steps() {
  return (
    <ol class="steps" aria-label={t('first-run.steps')} data-testid="app-first-run-steps">
      <li aria-current="step">
        <span class="steps-n" aria-hidden="true">1</span>
        {t('first-run.step.admin')}
      </li>
      <li>
        <span class="steps-n" aria-hidden="true">2</span>
        {t('first-run.step.server')}
      </li>
    </ol>
  );
}

export function FirstRunView() {
  const { user, reload } = useContext(User);
  const [open, setOpen] = useState<boolean | null>(null);
  const [code, setCode] = useState(takeCode);
  // The link's code isn't asked for again, until the server refuses it.
  const [askCode, setAskCode] = useState(() => code === '');
  const [email, setEmail] = useState('');
  const [name, setName] = useState('');
  const [busy, setBusy] = useState(false);
  const [errors, setErrors] = useState<Errors>({ list: [], at: {}, seq: 0 });

  useEffect(() => {
    let live = true;
    signInMethods().then(
      (methods) => live && setOpen(methods.first_run),
      // The routes answer the truth at the submit: a 404 there says it is set up.
      () => live && setOpen(true),
    );
    return () => {
      live = false;
    };
  }, []);

  // A signed-in person goes home (the shell's `me`, once known), and whoever has just finished here
  // does whatever it says; sooner, home would find nobody signed in and show sign-in for a moment.
  const finished = useRef(false);
  useEffect(() => {
    if (user.state === 'ready' || (finished.current && user.state !== 'loading')) go(BASE, { replace: true });
  }, [user]);

  const fail = (list: FormError[], at: Partial<Record<FieldName, string>>) => setErrors((old) => ({ list, at, seq: old.seq + 1 }));

  const submit = () => {
    // What is missing is said here, in the form's words: the server's are for what it alone knows.
    const missing = (['code', 'email', 'name'] as const).filter((field) => ({ code, email, name })[field].trim() === '');
    if (missing.length > 0) {
      if (missing.includes('code')) setAskCode(true);
      const at: Partial<Record<FieldName, string>> = {};
      for (const field of missing) at[field] = t(`first-run.missing.${field}`);
      fail(
        missing.map((field) => ({ field: FIELDS[field], text: t(`first-run.missing.${field}`) })),
        at,
      );
      return;
    }
    setBusy(true);
    completeFirstRun(code, email, name).then(
      () => {
        finished.current = true;
        reload();
      },
      (e: unknown) => {
        setBusy(false);
        if (!(e instanceof SignInError)) {
          // The browser's own refusal of the passkey (cancelled, or no authenticator).
          fail([{ field: null, text: t('first-run.passkey-failed') }], {});
          return;
        }
        if (e.status === 404) {
          setOpen(false);
          return;
        }
        if (e.status === 403 && e.code === 'forbidden') {
          const text = t('first-run.wrong-code');
          setAskCode(true);
          fail([{ field: FIELDS.code, text }], { code: text });
          return;
        }
        const member = /^(email|name): (.*)$/s.exec(e.message);
        if (e.status === 400 && member?.[1] !== undefined && member[2] !== undefined) {
          const field = member[1] as FieldName;
          const label = t(field === 'email' ? 'first-run.email' : 'first-run.name');
          fail([{ field: FIELDS[field], text: t('first-run.error', { label, detail: member[2] }) }], { [field]: member[2] });
          return;
        }
        // The finish's 401 (the passkey wasn't registered), or anything else.
        fail([{ field: null, text: e.status === 401 ? t('first-run.passkey-failed') : e.message }], {});
      },
    );
  };

  return (
    <>
      {open === null ? (
        <Loading />
      ) : !open ? (
        <div data-testid="app-first-run-done" class="view">
          <p>{t('first-run.done')}</p>
          <p class="welcome-action">
            <a class="ds-button primary" href={href({ view: 'sign-in', returnTo: null, loginError: null })} data-testid="app-first-run-sign-in">
              {t('first-run.sign-in')}
            </a>
          </p>
        </div>
      ) : !passkeysSupported() ? (
        <p role="alert" class="state-error">
          {t('first-run.unsupported')}
        </p>
      ) : (
        <>
          <Steps />
          <p class="view-text">{t('first-run.text')}</p>
          <Form
            id="app-first-run-form"
            errors={errors.list}
            errorsSeq={errors.seq}
            onSubmit={submit}
            submit={t('first-run.submit')}
            busy={busy}
            testId="app-first-run-form"
            submitTestId="app-first-run-submit"
            summaryTestId="app-first-run-errors"
          >
            {askCode && (
              <Field
                id={FIELDS.code}
                label={t('first-run.code')}
                value={code}
                onInput={setCode}
                description={t('first-run.code.help')}
                error={errors.at.code}
                required
              />
            )}
            <Field id={FIELDS.email} type="email" label={t('first-run.email')} value={email} onInput={setEmail} error={errors.at.email} required />
            <Field id={FIELDS.name} autocomplete="name" label={t('first-run.name')} value={name} onInput={setName} error={errors.at.name} required />
          </Form>
        </>
      )}
    </>
  );
}

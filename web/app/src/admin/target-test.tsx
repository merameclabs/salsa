// Test connection: on a saved target's page, "Test connection" tries the target as a session
// opens it (`admin_target_test`: through the dialer and a sandboxed adapter, with its own
// credentials, audited), and says what each step did: the host reached, its key or certificate
// the one trusted, its credentials taken. What failed says why in words, with the server's
// detail.
//
// - It tests the target as saved: the form's unsaved changes aren't in it, and the panel says so.
// - A test of another target (the page reloaded for another name) or one a later test replaced
//   doesn't answer here: only the latest test of this target may.

import type { TargetTest as TestAnswer } from '@salsa/api';
import { Fragment } from 'preact';
import { useContext, useEffect, useRef, useState } from 'preact/hooks';

import { api, messageOf, signedOut } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { type MessageKey, t } from '../messages/index.ts';
import { User } from '../views/user.ts';
import { probeWords, trustLabel, why } from './test-words.ts';

type State =
  | { readonly state: 'idle' }
  | { readonly state: 'busy' }
  | { readonly state: 'done'; readonly answer: TestAnswer }
  | { readonly state: 'failed'; readonly message: string };

type Step = TestAnswer['reach'];

/**
 * What a test that passed established, in words: only what it checked. A host with nothing
 * pinned (`trust: none`) wasn't verified, and a sign-in that wasn't tried wasn't taken.
 */
function passed(answer: TestAnswer, host: string): string {
  const unchecked = answer.trust === 'none';
  const untried = answer.sign_in === 'untried';
  const key: MessageKey =
    unchecked && untried
      ? 'admin.test.ok-unchecked-untried'
      : unchecked
        ? 'admin.test.ok-unchecked'
        : untried
          ? 'admin.test.ok-untried'
          : 'admin.test.ok';
  return t(key, { host });
}

const STEP_WORD: Readonly<Record<Step, MessageKey>> = {
  passed: 'admin.test.step.passed',
  failed: 'admin.test.step.failed',
  untried: 'admin.test.step.untried',
  none: 'admin.test.step.none',
};

/** An rdp test's report: what the host's desktop showed while the test watched it, and what is
 * kept of it for the connection. */
function Probe({ probe }: { readonly probe: NonNullable<TestAnswer['probe']> }) {
  const words = probeWords(probe);
  const rows: ReadonlyArray<readonly [string, MessageKey, string | null]> = [
    ['gfx', 'admin.test.probe.gfx.label', words.gfx],
    ['video', 'admin.test.probe.video.label', words.video],
    ['codecs', 'admin.test.probe.codecs.label', words.codecs],
    ['rate', 'admin.test.probe.rate.label', words.rate],
    ['stored', 'admin.test.probe.stored.label', probe.stored],
  ];
  return (
    <section aria-labelledby="admin-test-probe-title" data-testid="admin-test-probe">
      <h3 id="admin-test-probe-title">{t('admin.test.probe.title')}</h3>
      <p>{t('admin.test.probe.text')}</p>
      <dl>
        {rows.map(([id, label, value]) =>
          value === null ? null : (
            <Fragment key={id}>
              <dt>{t(label)}</dt>
              <dd data-testid={`admin-test-probe-${id}`}>{value}</dd>
            </Fragment>
          ),
        )}
      </dl>
      {probe.ended !== 'time' && (
        <p data-testid="admin-test-probe-ended">{t('admin.test.probe.ended', { seconds: probe.seconds, code: probe.ended })}</p>
      )}
    </section>
  );
}

/** `hostTrust` is the saved target's `host_trust` type, an ssh target's, or `ca` for a vnc target
 * whose VNC server's certificate its CA checks (else null). */
export function TargetTest({ name, hostTrust }: { readonly name: string; readonly hostTrust: string | null }) {
  const { signedOut: onSignedOut } = useContext(User);
  const [shown, setShown] = useState<State>({ state: 'idle' });
  // The latest test's number: an answer to any other is dropped.
  const latest = useRef(0);
  useEffect(() => {
    latest.current += 1;
    setShown({ state: 'idle' });
  }, [name]);
  useEffect(
    () => () => {
      latest.current += 1;
    },
    [],
  );

  const test = () => {
    latest.current += 1;
    const ticket = latest.current;
    setShown({ state: 'busy' });
    api.adminTargetTest(name).then(
      (answer) => {
        if (ticket === latest.current) setShown({ state: 'done', answer });
      },
      (e: unknown) => {
        if (signedOut(e)) {
          onSignedOut();
          return;
        }
        if (ticket === latest.current) setShown({ state: 'failed', message: messageOf(e) });
      },
    );
  };

  const answer = shown.state === 'done' ? shown.answer : null;
  const host = answer === null ? '' : `${answer.host}:${answer.port}`;
  const steps: ReadonlyArray<readonly [string, MessageKey, Step]> =
    answer === null
      ? []
      : [
          ['reach', 'admin.test.reach', answer.reach],
          ['trust', trustLabel(answer.kind, hostTrust), answer.trust],
          ['sign-in', 'admin.test.sign-in', answer.sign_in],
        ];
  return (
    <section class="admin-section" aria-labelledby="admin-test-title" data-testid="admin-test">
      <div class="admin-section-head">
        <h2 id="admin-test-title">{t('admin.test.title')}</h2>
        <p>{t('admin.test.text')}</p>
      </div>
      <div class="admin-secret-buttons">
        <Button testId="admin-test-button" busy={shown.state === 'busy'} onClick={test}>
          {shown.state === 'busy' ? t('admin.test.busy') : t('admin.test.button')}
        </Button>
      </div>
      {shown.state === 'failed' && (
        <p role="alert" class="admin-fetch-error" data-testid="admin-test-error">
          {shown.message}
        </p>
      )}
      {answer !== null && (
        <div class="admin-fetch-result" data-testid="admin-test-result" data-ok={String(answer.ok)}>
          {answer.ok ? (
            <p role="status" data-testid="admin-test-summary">
              {passed(answer, host)}
            </p>
          ) : (
            <p role="alert" class="admin-fetch-error" data-testid="admin-test-summary">
              {why(answer.code, host, answer.why, hostTrust)}
            </p>
          )}
          <dl>
            {steps.map(([id, label, step]) => (
              <Fragment key={id}>
                <dt>{t(label, { host })}</dt>
                <dd data-testid={`admin-test-${id}`} data-step={step}>
                  {t(STEP_WORD[step])}
                </dd>
              </Fragment>
            ))}
            {(!answer.ok || answer.sign_in === 'untried' || answer.trust === 'none') && (
              <>
                <dt>{t('admin.test.detail')}</dt>
                <dd data-testid="admin-test-detail">{answer.message}</dd>
              </>
            )}
          </dl>
          {answer.probe !== null && <Probe probe={answer.probe} />}
        </div>
      )}
    </section>
  );
}

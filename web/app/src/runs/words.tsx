// What a run's model said, on a run's card: the Runs view's and
// home's Waiting for you. A run whose agent answered in words and waits shows the answer's first lines,
// with the person's reply written under it (`ReplyBox`), so that they answer without leaving the
// list, and **That’s all: mark done**, which ends it done, the answer its summary (`run_done`); an
// ended run shows its summary's, after why it ended (a failed run's reason: whose it is to mend).
// A held action's words and buttons are here too: the lists' rows (row.tsx) and the bar over a
// watched run's screen (workspace/session.tsx) both have them.

import type { AgentSession, Approval, Run } from '@salsa/api';
import type { ComponentChildren } from 'preact';
import { useEffect, useState } from 'preact/hooks';

import { api, fieldErrors, messageOf } from '../api.ts';
import { type Answer, decideListed } from '../confirms/decide.ts';
import { approverText, decidable, decideLabel, fewOf, heldAll, plainText } from '../confirms/model.ts';
import { refresh, sessionSays } from '../confirms/waiting.ts';
import { Button } from '../ds/button.tsx';
import { Field } from '../ds/field.tsx';
import { t } from '../messages/index.ts';
import { href } from '../routes.ts';
import { when } from '../when.ts';
import { spanText } from './glance.ts';
import { endedWords } from './model.ts';
import { plainOf } from './plain.ts';
import { runWords } from '../workspace/agent-model.ts';

/** The time now, again every few seconds, so that how long a run has waited is said as it is though
 * nothing else on the page changed. */
export function useNow(): number {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 5000);
    return () => clearInterval(timer);
  }, []);
  return now;
}

/** What a run's model said, as a card shows it: its answer or
 * its summary, the first lines of its words as plain text, the whole in the tooltip. */
export function RunWords({ label, text, testId }: { readonly label?: string; readonly text: string; readonly testId: string }) {
  const words = plainOf(text);
  return (
    <p class={`run-words${label === undefined ? '' : ' run-answer'}`} title={words} data-testid={testId}>
      {label !== undefined && <span class="run-words-label">{label} </span>}
      {words}
    </p>
  );
}

/** Why `run` ended, in words: whose a failed run's reason is
 * to mend, and for an admin whose provider refused it, the link to mend it by. */
export function EndedWhy({ run, admin, testId }: { readonly run: Run; readonly admin: boolean; readonly testId: string }) {
  const words = endedWords(run, admin);
  return (
    <>
      {t(words.key, words.params)}
      {words.key === 'runs.why.provider.admin' && (
        <>
          {' '}
          <a href={href({ view: 'admin-providers' })} data-testid={`${testId}-mend`}>
            {t('runs.why.provider.open')}
          </a>
        </>
      )}
    </>
  );
}

/** Ends `run`, which waits with its answer, done (`run_done`); `said` hears what to say of it. */
export function markDone(run: Run, said: (words: string) => void): void {
  settled(api.runDone(run.id), t('runs.done.said', runWords(run)), said);
}

/** Stops `run`; `said` hears what to say of it. */
export function stopRun(run: Run, said: (words: string) => void): void {
  settled(api.runStop(run.id), t('runs.stopped', runWords(run)), said);
}

/** Says `words` once `call` is answered, or why it failed, and has what waits read again. */
function settled(call: Promise<unknown>, words: string, said: (words: string) => void): void {
  call
    .then(() => words, messageOf)
    .then((text) => {
      said(text);
      refresh();
    });
}

/** Hands `session`, which a run of `run`'s lists as open, back to its agent; `said` hears what to say. */
export function handBack(session: AgentSession, run: Run, said: (words: string) => void): void {
  settled(api.agentSessionLease(session.handle, { op: 'hand_back' }), sessionSays('handed-back', session, [run]), said);
}

interface SendBoxProps {
  readonly id: string;
  readonly testId: string;
  readonly label: string;
  /** The field's name and the button's, where a list has several. */
  readonly name?: string;
  readonly buttonName?: string;
  readonly button: string;
  readonly buttonTestId: string;
  readonly busy?: boolean;
  readonly primary?: boolean;
  /** Sends nothing typed too: the button does more than send. */
  readonly optional?: boolean;
  /** Sends what was typed; refused, the words are kept and why is said at the field. */
  readonly send: (text: string) => Promise<unknown>;
  /** What else there is to do in place of sending, after its button. */
  readonly beside?: ComponentChildren;
}

/** Words for an agent and the button that sends them, on one line. */
export function SendBox({ id, testId, label, name, buttonName, button, buttonTestId, busy: other = false, primary = true, optional = false, send, beside }: SendBoxProps) {
  const [text, setText] = useState('');
  const [sending, setSending] = useState(false);
  const [error, setError] = useState<string>();
  const busy = sending || other;
  return (
    <form
      class={`run-reply${beside === undefined ? '' : ' run-reply-more'}`}
      noValidate
      onSubmit={(e) => {
        e.preventDefault();
        if (busy || (!optional && text.trim() === '')) return;
        setSending(true);
        setError(undefined);
        send(text)
          .then(
            () => setText(''),
            (e: unknown) => setError(fieldErrors(e)[0]?.detail ?? messageOf(e)),
          )
          .then(() => {
            setSending(false);
            refresh();
          });
      }}
    >
      <Field id={id} testId={testId} label={label} name={name} value={text} onInput={setText} error={error} errorAlert />
      <Button variant={primary ? 'primary' : 'secondary'} type="submit" busy={busy} testId={buttonTestId} {...(buttonName === undefined ? {} : { label: buttonName })}>
        {button}
      </Button>
      {beside}
    </form>
  );
}

/** The reply to `run`, whose agent waits for one, written where the run is listed: Enter or Send
 * sends it (`run_message`), and the agent goes on. `said` hears that it went; a refusal is said at
 * the field, the words kept. `beside` is what else ends the wait. */
export function ReplyBox({ run, said, beside }: { readonly run: Run; readonly said: (words: string) => void; readonly beside?: ComponentChildren }) {
  const words = runWords(run);
  return (
    <SendBox
      id={`app-reply-${run.id}`}
      testId="app-run-reply"
      label={t('runs.reply')}
      name={t('runs.reply.label', words)}
      button={t('runs.reply.send')}
      buttonName={t('runs.reply.send.label', words)}
      buttonTestId="app-run-reply-send"
      send={(text) => api.runMessage(run.id, { text }).then(() => said(t('runs.reply.sent', words)))}
      beside={beside}
    />
  );
}

/** The action a run waits to have confirmed, in plain words and in detail, whose it is to decide
 * when it is an approver's, and how soon it expires. */
export function HeldLine({ approval: a, now }: { readonly approval: Approval; readonly now: number }) {
  const all = heldAll(a);
  const few = all === null ? null : fewOf(all);
  const detail = (text: string | null) => (
    <code class="run-held-detail" data-testid="app-runs-run-held-detail">
      {text}
    </code>
  );
  return (
    <div class="run-held" data-testid="app-runs-run-held">
      <span class="confirm-label">{t('runs.held')}</span> <span data-testid="app-runs-run-held-what">{plainText(a)}</span>
      {/* Confirm is beside it: all of it is here, or it says it is cut, and a press shows the rest. */}
      {all !== null &&
        (few === all ? (
          detail(all)
        ) : (
          <details class="run-held-more" data-testid="app-runs-run-held-more">
            <summary data-testid="app-runs-run-held-all">
              <span class="run-held-few">
                <code class="run-held-detail">{few}…</code> <strong>{t('runs.held.cut')}</strong>{' '}
              </span>
              {t('runs.held.all', { chars: [...all].length.toLocaleString('en') })}
            </summary>
            {detail(all)}
          </details>
        ))}
      {a.grace_until === null && (
        <time class="run-time" dateTime={a.expires_at} title={when(a.expires_at)} data-testid="app-runs-run-expires">
          {t('runs.held.expires', { time: spanText(Date.parse(a.expires_at) - now) })}
        </time>
      )}
      {a.hold === 'approver' && <span class="run-step">{approverText(a)}</span>}
    </div>
  );
}

/** The action of `run` that nobody confirmed in time: what waits, that it didn't run, and until when
 * the run stays put on it (since when is the row's time). */
export function LapsedLine({ run, now }: { readonly run: Run; readonly now: number }) {
  const lapse = run.lapsed;
  if (lapse == null) return null;
  return (
    <div class="run-held" data-testid="app-runs-run-lapsed">
      <span class="confirm-label">{t('runs.held')}</span> <code class="run-held-detail">{lapse.text}</code>
      <span title={when(lapse.until)}>{t('runs.lapsed', { time: spanText(Date.parse(lapse.until) - now) })}</span>
    </div>
  );
}

/** Confirm and Decline of the action `run` waits to have confirmed (`held`: null until it is
 * read), while it is the person's to decide, and Details: its own page. Of one that nobody
 * confirmed in time, Ask again and Decline. */
export function HeldButtons({ run, id, held, busy, answer }: { readonly run: Run; readonly id: string; readonly held: Approval | null; readonly busy: boolean; readonly answer: Answer }) {
  const yours = held !== null && decidable(held);
  const decide = (decision: 'confirm' | 'decline') => held !== null && answer(run.id, (said) => decideListed(held, decision, said));
  const lapse = run.lapsed;
  if (lapse != null) {
    return (
      <>
        <Button variant="primary" busy={busy} testId="app-runs-run-ask-again" label={t('runs.lapsed.ask.label', runWords(run))} onClick={() => answer(run.id, (said) => settled(api.runAskAgain(run.id), t('runs.lapsed.asked', runWords(run)), said))}>
          {t('runs.lapsed.ask')}
        </Button>
        <Button busy={busy} testId="app-runs-run-decline" label={t('runs.lapsed.decline.label', runWords(run))} onClick={() => answer(run.id, (said) => settled(api.runDecide(run.id, lapse.approval, { decision: 'decline' }), t('confirm.declined', { what: lapse.text }), said))}>
          {t('confirm.no')}
        </Button>
      </>
    );
  }
  return (
    <>
      {yours && (
        <>
          <Button variant="primary" busy={busy} testId="app-runs-run-confirm" label={decideLabel(held, 'confirm', run.task)} onClick={() => decide('confirm')}>
            {t('confirm.yes')}
          </Button>
          <Button busy={busy} testId="app-runs-run-decline" label={decideLabel(held, 'decline', run.task)} onClick={() => decide('decline')}>
            {t('confirm.no')}
          </Button>
        </>
      )}
      <a class={`ds-button${yours ? '' : ' primary'}`} href={href({ view: 'confirm', id })} aria-label={t('runs.answer.label', runWords(run))} data-testid="app-runs-run-answer">
        {t('runs.answer')}
      </a>
    </>
  );
}

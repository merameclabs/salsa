// The inbox and one confirmation, a chunk of their own.
//
// - **The inbox** (`/app/inbox`, the banner's Inbox): a card for each thing its badge counts, from
//   the app's one poller (waiting.ts). First the person's pending confirmations, with Confirm and
//   Decline in place, and their agents' pending requests for a person (a sign-in, a code, a
//   CAPTCHA: request.tsx), with the way to the session, in one list, the one that ends soonest
//   first (`askedOf`); then, while any agent run waits for the person's reply, or for a change (its
//   model's `wait_for`), those runs, each the row Runs has (runs/row.tsx); then their agents' open
//   sessions (`agent_session_list`, read every 5 s while the page is visible), each with its
//   agent, target, kind, its run's state in the words Runs has (else who is in control), how long
//   it has been open, and Watch: the workspace's join of a desktop, or of each tty job of a
//   terminal, which watches (Take over, Hand back and Pause are the watching tab's). A session
//   with nothing to watch (an agent's SSH session with no tty job) has Pause and Hand back in its
//   row instead (`agent_session_lease`), so that a person can hand back a session the agent's live
//   view in an MCP Apps host paused. On a phone the table's rows are blocks (`stacks`).
// - **One confirmation** (`/app/confirmations/ID`, the link a held MCP call gives the person):
//   read at once and every 2 s while it is pending, so a decision made elsewhere shows; Confirm and
//   Decline while it is pending, and its state in words once it isn't; for a run's, the run's task
//   and its session to see first, from the app's one poller, as the inbox has them. One that isn't
//   the person's, or no longer kept, says so. A confirmed `type_secret`'s has, for an admin,
//   Remember this field (remember.tsx): its field, registered as a field template of its target.
//
// A decision answered 412 was made elsewhere first; the item is read again. Focus: when the card or
// row that has it goes (decided here or elsewhere, expired, ended), the focus goes to the next
// confirmation's Confirm or the next row's Watch, else the list's heading; a row's Pause, once it has
// paused, gives the focus to the Hand back in its place, and back; on a confirmation's own page,
// when its buttons go, to its state (ds/focus-kept.ts).

import type { AgentSession, Approval, Run } from '@salsa/api';
import type { ComponentChildren } from 'preact';
import { useContext, useEffect, useRef, useState } from 'preact/hooks';

import { allPages, api, isCode, messageOf, notFound, signedOut } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { EmptyState } from '../ds/empty-state.tsx';
import { inbox } from '../ds/icons.ts';
import { StatusPill } from '../ds/pill.tsx';
import { useFocusKept } from '../ds/focus-kept.ts';
import { Table } from '../ds/table.tsx';
import { t } from '../messages/index.ts';
import { NO_FILTER } from '../recordings.ts';
import { href, stepsHref } from '../routes.ts';
import { LiveNow } from '../views/live-now.tsx';
import { ErrorState, Loading } from '../views/states.tsx';
import { User } from '../views/user.ts';
import { when } from '../when.ts';
import { ConfirmationCard } from './card.tsx';
import { decideListed, useAnswers, useWaiting } from './decide.ts';
import { RememberField } from './remember.tsx';
import { askedOf, decidable, decidedText, kindText, leaseText, rememberable, requestText, rowLease, statusKey, suspendedText, watches } from './model.ts';
import { RequestCard } from './request.tsx';
import { lists, replies, sessionOf } from '../runs/model.ts';
import { pillOf, spanText } from '../runs/glance.ts';
import { RunRow } from '../runs/row.tsx';
import { hrefOfRun } from '../runs/sessions.ts';
import { useNow } from '../runs/words.tsx';
import { agentOf, decided, refresh, runOf, sessionSays } from './waiting.ts';

/** How often the agents' sessions are read while the inbox is visible. */
export const SESSIONS_POLL_MS = 5000;

/** How often one pending confirmation is read again. */
export const CONFIRM_POLL_MS = 2000;

/** Decides `a`: the decided confirmation, or the error. */
function decide(a: Approval, decision: 'confirm' | 'decline'): Promise<Approval> {
  return api.approvalDecide(a.id, { decision });
}

export function InboxView() {
  return (
    <>
      <Confirmations />
      <Waiters state="asking" name="replies" />
      <Waiters state="sleeping" name="sleeping" />
      <AgentSessions />
    </>
  );
}

/** A section's heading, and beside it on its line what was just done there (a live region): said
 * where the eye is, it moves nothing under the pointer, so that the next card's Confirm is where
 * the last one's was. */
function Head({ id, status, statusId, children }: { readonly id: string; readonly status: string; readonly statusId: string; readonly children: ComponentChildren }) {
  return (
    <div class="confirm-meta inbox-head">
      <h2 id={id} tabIndex={-1}>
        {children}
      </h2>
      <p role="status" data-testid={statusId}>
        {status}
      </p>
    </div>
  );
}

/** The runs whose agent is in `state`, from the app's one poller, each the row Runs has: those that
 * wait for the person's reply, with a field for it, and those that wait for a change. Shown while
 * there is one, or something to say of the last. */
function Waiters({ state, name }: { readonly state: Run['state']; readonly name: 'replies' | 'sleeping' }) {
  const { user } = useContext(User);
  const read = useWaiting();
  const now = useNow();
  const [status, setStatus] = useState('');
  const [busy, answer] = useAnswers(setStatus);
  const section = useRef<HTMLElement>(null);
  const all = read.state === 'ready' ? lists(read.runs, read.sessions) : null;
  const rows = all === null ? [] : [...all.needs, ...all.running].filter((r) => r.run.state === state);
  const heading = `app-inbox-${name}-heading`;
  // A row that goes with the focus (its reply sent): the next one's reply, else the heading, which
  // stays with what the reply came to.
  useFocusKept({ root: () => section.current, item: '[data-testid="app-runs-run"]', control: '[data-testid="app-run-reply"]', fallback: heading }, [read]);
  if (rows.length === 0 && status === '') return null;
  return (
    <section class="inbox-section" data-testid={`app-inbox-${name}`} aria-labelledby={heading} ref={section}>
      <Head id={heading} status={status} statusId={`app-inbox-${name}-status`}>
        {t(name === 'replies' ? 'inbox.replies.title' : 'inbox.sleeping.title')}
      </Head>
      {rows.length > 0 && (
        <ul class="run-list">
          {rows.map((row) => (
            <li key={row.run.id}>
              <RunRow row={row} approvals={NONE} kept={false} now={now} admin={user.state === 'ready' && user.me.admin} busy={busy} answer={answer} onSaid={setStatus} />
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}

/** Neither kind of row waits for a confirmation. */
const NONE: ReadonlyMap<string, Approval> = new Map();

/** For a confirmation the Inbox lists: the task of the run it holds, and where its session is seen
 * first: the run's desktop or terminal to watch while it is open, else its agent panel; another
 * agent's open session on its target, to watch. */
function heldFor(a: Approval, runs: readonly Run[], sessions: readonly AgentSession[]): { readonly task: string | null; readonly see: string | null; readonly since: string | null } {
  const run = runs.find((r) => r.waiting === a.id);
  if (run !== undefined) return { task: run.task, since: run.since, see: hrefOfRun(run, sessionOf(run, sessions)) };
  const open = sessions.find((s) => s.agent === a.agent.id && s.target === a.target);
  const watch = open === undefined ? undefined : watches(open)[0];
  return { task: null, since: null, see: watch === undefined ? null : href({ view: 'join', session: watch.id, kind: watch.kind }) };
}

function Confirmations() {
  const list = useWaiting();
  const now = useNow();
  const [status, setStatus] = useState('');
  const [busy, answer] = useAnswers(setStatus);
  const section = useRef<HTMLElement>(null);

  // A confirmation that goes with the focus (decided here or elsewhere, expired): the next
  // confirmation's Confirm (the one now at its place among them), else the heading. Never a
  // request's Watch between them: a second Enter would leave the page.
  useFocusKept(
    { root: () => section.current, item: '[data-testid="app-confirm"]', control: '[data-testid="app-confirm-yes"]', fallback: 'app-inbox-confirms-heading' },
    [list],
  );

  const runs = list.state === 'ready' ? list.runs : [];
  const cards = list.state === 'ready' ? askedOf(list.items, list.sessions) : [];
  const onDecide = (a: Approval, decision: 'confirm' | 'decline') =>
    answer(a.id, (said) => decideListed(a, decision, said, list.state === 'ready' ? heldFor(a, list.runs, list.sessions).task : null));
  /** Hands a session with nothing to watch back to its agent, which ends its request. */
  const onHandBack = (s: AgentSession) =>
    answer(s.handle, (said) => {
      api.agentSessionLease(s.handle, { op: 'hand_back' }).then(
        () => {
          said(sessionSays('handed-back', s, runs));
          refresh();
        },
        (e: unknown) => {
          said(notFound(e) ? t('inbox.sessions.gone') : messageOf(e));
          refresh();
        },
      );
    });

  return (
    <section class="inbox-section" data-testid="app-inbox-confirms" aria-labelledby="app-inbox-confirms-heading" ref={section}>
      <Head id="app-inbox-confirms-heading" status={status} statusId="app-inbox-status">
        {t('inbox.confirms.title')}
      </Head>
      {list.state === 'loading' && <Loading />}
      {list.state === 'error' && (
        <p class="view-text" data-testid="app-inbox-confirms-failed">
          {t('inbox.confirms.failed')}
        </p>
      )}
      {/* Nothing waits: no card here, and no reply under it. */}
      {list.state === 'ready' && cards.length === 0 && replies(list.runs).length === 0 && (
        <EmptyState
          icon={inbox}
          testId="app-inbox-confirms-empty"
          text={t('inbox.confirms.empty')}
          action={
            <p class="ds-empty-links">
              <a href={href({ view: 'runs' })} data-testid="app-inbox-empty-runs">
                {t('inbox.confirms.empty.runs')}
              </a>
              <a href={href({ view: 'recordings', filter: NO_FILTER })} data-testid="app-inbox-empty-recordings">
                {t('inbox.confirms.empty.recordings')}
              </a>
            </p>
          }
        />
      )}
      {list.state === 'ready' && cards.length > 0 && (
        <ul class="confirm-list" data-testid="app-inbox-confirm-list">
          {cards.map((card) => {
            if (card.kind === 'request') {
              const s = card.session;
              return (
                <li key={s.handle}>
                  <RequestCard session={s} run={runOf(s, list.runs)} busy={busy === s.handle} now={now} onHandBack={onHandBack} />
                </li>
              );
            }
            const a = card.approval;
            const { task, see, since } = heldFor(a, list.runs, list.sessions);
            return (
              <li key={a.id}>
                <ConfirmationCard approval={a} busy={busy === a.id} onDecide={onDecide} task={task} see={see} since={since} />
              </li>
            );
          })}
        </ul>
      )}
    </section>
  );
}

type Sessions =
  | { readonly state: 'loading' }
  | { readonly state: 'error'; readonly message: string }
  | { readonly state: 'ready'; readonly items: readonly AgentSession[] };

function AgentSessions() {
  const [list, setList] = useState<Sessions>({ state: 'loading' });
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const alive = useRef(true);
  const asked = useRef(0);
  const section = useRef<HTMLElement>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [status, setStatus] = useState('');
  // The person's runs, from what waits: a run's session is named by its task (`agentOf`).
  const read = useWaiting();
  const now = useNow();
  const runs = read.state === 'ready' ? read.runs : [];
  const agent = (s: AgentSession) => agentOf(s, runs);
  const says = (what: Parameters<typeof sessionSays>[0], s: AgentSession) => sessionSays(what, s, runs);
  // A run's session says the run's state, in the words and the pill its row in Runs has.
  const rows = read.state === 'ready' ? lists(read.runs, read.sessions) : null;
  const pill = (s: AgentSession) => {
    const run = runOf(s, runs);
    const row = run === null || rows === null ? undefined : [...rows.needs, ...rows.running].find((r) => r.run.id === run.id);
    return row === undefined ? null : pillOf(row);
  };
  // A row that goes with the focus (its session ended): the next row's Watch, or its Pause or Hand
  // back when it has nothing to watch, else the heading; a Pause or Hand back pressed gives it to the
  // other one, in its place.
  useFocusKept(
    { root: () => section.current, item: 'tbody > tr', control: ':is(button, [data-testid="app-inbox-session-watch"])', fallback: 'app-inbox-sessions-heading' },
    [list],
  );

  const load = () => {
    if (timer.current !== null) clearTimeout(timer.current);
    timer.current = null;
    const seq = ++asked.current;
    const next = () => {
      timer.current = setTimeout(() => (document.visibilityState === 'visible' ? load() : next()), SESSIONS_POLL_MS);
    };
    allPages((page) => api.agentSessionList(page)).then(
      (items) => {
        if (!alive.current || seq !== asked.current) return;
        setList({ state: 'ready', items });
        next();
      },
      (e: unknown) => {
        if (!alive.current || seq !== asked.current) return;
        setList((shown) => (shown.state === 'ready' ? shown : { state: 'error', message: messageOf(e) }));
        next();
      },
    );
  };
  /** Pauses the session's agent, or hands the session back to it: the row shows the new lease at
   * once, and the list is read again. A session gone meanwhile leaves with the next read. */
  const changeLease = (s: AgentSession, op: 'pause' | 'hand_back') => {
    setBusy(s.handle);
    setStatus('');
    api.agentSessionLease(s.handle, { op }).then(
      (changed) => {
        if (!alive.current) return;
        setBusy(null);
        setList((shown) =>
          shown.state === 'ready'
            ? { state: 'ready', items: shown.items.map((i) => (i.handle === s.handle ? { ...i, lease: changed.lease, request: changed.request } : i)) }
            : shown,
        );
        setStatus(says(op === 'pause' ? 'paused' : 'handed-back', s));
        load();
        // A hand-back ends the session's request: the banner's count drops at once.
        refresh();
      },
      (e: unknown) => {
        if (!alive.current) return;
        setBusy(null);
        setStatus(notFound(e) ? t('inbox.sessions.gone') : messageOf(e));
        load();
      },
    );
  };

  useEffect(() => {
    alive.current = true;
    load();
    return () => {
      alive.current = false;
      if (timer.current !== null) clearTimeout(timer.current);
    };
  }, []);

  return (
    <section class="inbox-section" data-testid="app-inbox-sessions" aria-labelledby="app-inbox-sessions-heading" ref={section}>
      <Head id="app-inbox-sessions-heading" status={status} statusId="app-inbox-sessions-status">
        {t('inbox.sessions.title')}
      </Head>
      {list.state === 'loading' && <Loading />}
      {list.state === 'error' && <ErrorState message={list.message} onRetry={load} />}
      {list.state === 'ready' && list.items.length === 0 && (
        <>
          <p data-testid="app-inbox-sessions-empty">{t('inbox.sessions.empty')}</p>
          {/* An agent with a key of its own acts for no one: an admin finds its sessions there. */}
          <LiveNow />
        </>
      )}
      {list.state === 'ready' && list.items.length > 0 && (
        <Table
          id="app-inbox-sessions-table"
          caption={t('inbox.sessions.caption')}
          captionHidden
          stacks
          columns={[t('inbox.sessions.agent'), t('inbox.sessions.target'), t('inbox.sessions.kind'), t('inbox.sessions.control'), t('inbox.sessions.since')]}
          actions={t('inbox.sessions.actions')}
          rows={list.items.map((s) => {
            const state = pill(s);
            const request = requestText(s);
            const suspended = suspendedText(s);
            const links = watches(s);
            const lease = rowLease(s);
            return {
              key: s.handle,
              header: (
                <span data-testid={`app-inbox-session-${s.handle}`}>
                  <span class="inbox-session-agent" data-testid="app-inbox-session-agent" title={agent(s)}>
                    {agent(s)}
                  </span>
                </span>
              ),
              cells: [
                s.target,
                kindText(s),
                <span key="control" data-testid="app-inbox-session-control">
                  {state === null ? (
                    leaseText(s)
                  ) : (
                    <StatusPill tone={state.tone} testId="app-inbox-session-state">
                      {t(state.key)}
                    </StatusPill>
                  )}
                  {suspended !== null && (
                    <>
                      {' '}
                      <span class="inbox-session-suspended" data-testid="app-inbox-session-suspended">
                        {suspended}
                      </span>
                    </>
                  )}
                  {request !== null && s.request !== null && (
                    <>
                      {' '}
                      {/* The request (a card above has it too), in words that wrap: a reason may be
                          500 bytes, and on one line it would push the row's buttons off-screen. */}
                      <span class="inbox-session-request">
                        <strong data-testid="app-inbox-session-request">{request}</strong>{' '}
                        {/* The agent's words, as text, under the label that says whose they are. */}
                        <span data-testid="app-inbox-session-request-label">{t('lease.request.words')}</span>{' '}
                        <span data-testid="app-inbox-session-request-reason" class="inbox-session-request-reason">
                          {s.request.reason}
                        </span>
                      </span>
                    </>
                  )}
                </span>,
                <time key="since" dateTime={s.created} title={when(s.created)} data-testid="app-inbox-session-since">
                  {spanText(now - Date.parse(s.created))}
                </time>,
              ],
              actions: (
                <>
                  {lease.pause && (
                    <Button
                      size="small"
                      busy={busy === s.handle}
                      testId="app-inbox-session-pause"
                      label={says('pause', s)}
                      onClick={() => changeLease(s, 'pause')}
                    >
                      {t('agent.pause')}
                    </Button>
                  )}
                  {lease.handBack && (
                    <Button
                      size="small"
                      busy={busy === s.handle}
                      testId="app-inbox-session-hand-back"
                      label={says('hand-back', s)}
                      onClick={() => changeLease(s, 'hand_back')}
                    >
                      {t('lease.hand-back')}
                    </Button>
                  )}
                  {links.map((w) => (
                    <a
                      key={w.id}
                      href={href({ view: 'join', session: w.id, kind: w.kind })}
                      class={`inbox-session-watch${w.kind === 'desktop' ? ' ds-button' : ''} small`}
                      data-testid="app-inbox-session-watch"
                      aria-label={w.kind === 'desktop' ? says('watch', s) : undefined}
                    >
                      {w.label}
                    </a>
                  ))}
                </>
              ),
            };
          })}
        />
      )}
    </section>
  );
}

type One =
  | { readonly state: 'loading' }
  | { readonly state: 'error'; readonly message: string }
  | { readonly state: 'gone' }
  | { readonly state: 'ready'; readonly approval: Approval };

/** One confirmation: what a held call's link opens. */
export function ConfirmView({ id }: { readonly id: string }) {
  const { user } = useContext(User);
  const admin = user.state === 'ready' && user.me.admin;
  const [shown, setShown] = useState<One>({ state: 'loading' });
  const [busy, setBusy] = useState(false);
  const [status, setStatus] = useState('');
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const alive = useRef(true);
  const asked = useRef(0);
  // Whether the last read that answered said it still waits: it is then read again.
  const pending = useRef(false);
  // How many reads in a row have failed while it waits.
  const failures = useRef(0);
  const stateRef = useRef<HTMLParagraphElement>(null);
  // The person's runs and their sessions, from what waits: the run it holds, by which its card is
  // named (two runs held on one target read alike else), and its session to see first.
  const read = useWaiting();
  // Once decided, its run waits on it no more: what was found of it while it waited is kept.
  const heldSeen = useRef<Record<string, ReturnType<typeof heldFor>>>({});
  const heldNow = (a: Approval) => {
    const found = heldFor(a, read.state === 'ready' ? read.runs : [], read.state === 'ready' ? read.sessions : []);
    if (found.task !== null) heldSeen.current[a.id] = found;
    return heldSeen.current[a.id] ?? found;
  };
  // Its buttons gone with the focus (decided elsewhere, expired): its state.
  useFocusKept(
    { root: () => stateRef.current?.parentElement ?? null, item: '[data-testid="app-confirm"]', control: '[data-testid="app-confirm-yes"]', fallback: 'app-confirm-state' },
    [shown],
  );

  const load = () => {
    if (timer.current !== null) clearTimeout(timer.current);
    timer.current = null;
    const seq = ++asked.current;
    api.approvalGet(id).then(
      (approval) => {
        if (!alive.current || seq !== asked.current) return;
        setShown({ state: 'ready', approval });
        pending.current = approval.status === 'pending';
        failures.current = 0;
        if (pending.current) timer.current = setTimeout(load, CONFIRM_POLL_MS);
      },
      (e: unknown) => {
        if (!alive.current || seq !== asked.current) return;
        if (notFound(e)) setShown({ state: 'gone' });
        else if (pending.current) {
          // One that is shown and waits is read again: a read that failed once doesn't end them.
          // The second in a row says why, with Retry, so that it isn't shown with its buttons as
          // if it still waited; so does, at once, one refused because of who asks.
          if (!signedOut(e) && !isCode(e, 403) && ++failures.current < 2) {
            timer.current = setTimeout(load, CONFIRM_POLL_MS);
            return;
          }
          pending.current = false;
          failures.current = 0;
          setShown({ state: 'error', message: messageOf(e) });
        } else setShown((now) => (now.state === 'ready' ? now : { state: 'error', message: messageOf(e) }));
      },
    );
  };
  useEffect(() => {
    alive.current = true;
    pending.current = false;
    load();
    return () => {
      alive.current = false;
      if (timer.current !== null) clearTimeout(timer.current);
    };
  }, [id]);

  const onDecide = (a: Approval, decision: 'confirm' | 'decline') => {
    setBusy(true);
    setStatus('');
    asked.current += 1;
    decide(a, decision).then(
      (done) => {
        setBusy(false);
        setShown({ state: 'ready', approval: done });
        setStatus(decidedText(done));
        decided(a.id);
        stateRef.current?.focus();
      },
      (e: unknown) => {
        setBusy(false);
        if (isCode(e, 412)) setStatus(t('confirm.stale'));
        else setStatus(messageOf(e));
        load();
        refresh();
      },
    );
  };

  // The run it is of, once decided: the way on to what came of it.
  const done = shown.state === 'ready' && shown.approval.status !== 'pending' ? shown.approval : null;
  const run = done === null || read.state !== 'ready' ? undefined : read.runs.find((r) => done.agent.id.startsWith(`${r.id}/`));
  return (
    <>
      {/* Once decided, its state says so to the eye, and has the focus. */}
      <p role="status" class={done === null ? 'admin-status' : 'visually-hidden'} data-testid="app-confirm-status">
        {status}
      </p>
      {shown.state === 'loading' && <Loading />}
      {shown.state === 'error' && <ErrorState message={shown.message} onRetry={load} />}
      {shown.state === 'gone' && (
        <p class="view-text" data-testid="app-confirm-gone">
          {t('confirm.gone')}
        </p>
      )}
      {shown.state === 'ready' && (
        <>
          <p id="app-confirm-state" class="confirm-state" data-testid="app-confirm-state" data-status={shown.approval.status} tabIndex={-1} ref={stateRef}>
            {shown.approval.status === 'pending' ? (
              <StatusPill tone="warning">{t(decidable(shown.approval) ? 'confirm.status.pending' : 'confirm.status.approver')}</StatusPill>
            ) : (
              t(statusKey(shown.approval.status))
            )}
          </p>
          <ConfirmationCard approval={shown.approval} busy={busy} onDecide={onDecide} level={2} {...heldNow(shown.approval)} />
          {rememberable(shown.approval, admin) && <RememberField key={shown.approval.id} approval={shown.approval} />}
        </>
      )}
      <p class="confirm-buttons">
        {run !== undefined && (
          <a class="ds-button" href={stepsHref(run)} data-testid="app-confirm-run">
            {t('session.ended.run.steps')}
          </a>
        )}
        <a href={href({ view: 'inbox' })} data-testid="app-confirm-inbox">
          {t('confirm.inbox')}
        </a>
      </p>
    </>
  );
}

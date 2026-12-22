// The inbox and one confirmation, a chunk of their own.
//
// - **The inbox** (`/app/inbox`, the banner's Inbox): the person's pending confirmations, newest
//   first, from the app's one poller (waiting.ts), each a card with Confirm and Decline in place;
//   then, while any agent run waits for the person's reply (the model
//   asked something in words), those runs, each with its task and target and Reply, its target's
//   agent panel, where the reply is written; then, while any waits for a change
//   (its model's `wait_for`), those runs, each with what it waits for and until when, and Steps,
//   its agent panel, where it is woken, written to or stopped; then their agents' open sessions (`agent_session_list`, read every 5 s while the page is
//   visible), each with its agent, target, kind, who is in control and the agent's request for a
//   person (Salsa's sentence, then the agent's words as text), and Watch: the workspace's join of
//   a desktop, or of each tty job of a terminal, which watches (Take over, Hand back and Pause are
//   the watching tab's). A session with nothing to watch (an agent's SSH session with no tty job)
//   has Pause and Hand back in its row instead (`agent_session_lease`), so that a person can hand
//   back a session the agent's live view in an MCP Apps host paused.
// - **One confirmation** (`/app/confirmations/ID`, the link a held MCP call gives the person):
//   read at once and every 2 s while it is pending, so a decision made elsewhere shows; Confirm and
//   Decline while it is pending, and its state in words once it isn't; for a run's, the run's task
//   and its session to see first, from the app's one poller, as the inbox has them. One that isn't
//   the person's, or no longer kept, says so. A confirmed `type_secret`'s has, for an admin,
//   Remember this field (remember.tsx): its field, registered as a field template of its target.
//
// A decision answered 412 was made elsewhere first; the item is read again. Focus: when the card or
// row that has it goes (decided here or elsewhere, expired, ended), the focus goes to the next
// card's Confirm or the next row's Watch, else the list's heading; a row's Pause, once it has
// paused, gives the focus to the Hand back in its place, and back; on a confirmation's own page,
// when its buttons go, to its state (ds/focus-kept.ts).

import type { AgentSession, Approval, Run } from '@salsa/api';
import { useContext, useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks';

import { allPages, api, isCode, messageOf, notFound, signedOut } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { EmptyState } from '../ds/empty-state.tsx';
import { inbox } from '../ds/icons.ts';
import { useFocusKept } from '../ds/focus-kept.ts';
import { Table } from '../ds/table.tsx';
import { t } from '../messages/index.ts';
import { NO_FILTER } from '../recordings.ts';
import { href } from '../routes.ts';
import { ErrorState, Loading } from '../views/states.tsx';
import { User } from '../views/user.ts';
import { when } from '../when.ts';
import { ConfirmationCard } from './card.tsx';
import { decideListed } from './decide.ts';
import { RememberField } from './remember.tsx';
import { decidable, decidedText, kindText, leaseText, rememberable, requestText, rowLease, statusKey, suspendedText, watches } from './model.ts';
import { replies, sessionOf, sleeping } from '../runs/model.ts';
import { watchOf } from '../runs/sessions.ts';
import { RunWords } from '../runs/words.tsx';
import { type Waiting, agentOf, decided, onWaiting, refresh, refreshIfIdle, sessionSays, waiting } from './waiting.ts';
import { runWords } from '../workspace/agent-model.ts';

/** How often the agents' sessions are read while the inbox is visible: the old page's 5 s. */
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
      <p class="view-text">{t('inbox.text')}</p>
      <Confirmations />
      <Replies />
      <Sleeping />
      <AgentSessions />
    </>
  );
}

/** The runs whose agent waits for the person's reply, from the app's one poller: shown while there
 * is one. */
function Replies() {
  const [read, setRead] = useState<Waiting>(waiting);
  useEffect(() => {
    setRead(waiting());
    return onWaiting(setRead);
  }, []);
  const asking: readonly Run[] = read.state === 'ready' ? replies(read.runs) : [];
  if (asking.length === 0) return null;
  return (
    <section class="inbox-section" data-testid="app-inbox-replies" aria-labelledby="app-inbox-replies-heading">
      <h2 id="app-inbox-replies-heading" tabIndex={-1}>
        {t('inbox.replies.title')}
      </h2>
      <p class="view-text">{t('inbox.replies.text')}</p>
      <ul class="confirm-list">
        {asking.map((run) => (
          <li key={run.id}>
            <article class="confirm-card run-card run-card-needs" data-testid="app-inbox-reply" data-run={run.id} aria-labelledby={`app-inbox-reply-${run.id}`}>
              <h3 id={`app-inbox-reply-${run.id}`} class="run-task" title={run.task} data-testid="app-inbox-reply-task">
                {run.task}
              </h3>
              <p class="view-text">{t('runs.on', { target: run.target, provider: run.provider, model: run.model, when: when(run.created_at) })}</p>
              {run.since !== null && (
                <p class="run-state">
                  <time dateTime={run.since} data-testid="app-inbox-reply-since">
                    {t('runs.waiting.since', { when: when(run.since) })}
                  </time>
                </p>
              )}
              {run.answer !== null && <RunWords label={t('runs.said')} text={run.answer} testId="app-inbox-reply-said" />}
              <div class="confirm-buttons">
                <a
                  class="ds-button primary"
                  href={href({ view: 'session', target: run.target, focus: 'agent', run: run.id })}
                  aria-label={t('runs.reply.label', runWords(run))}
                  data-testid="app-inbox-reply-open"
                >
                  {t('runs.reply')}
                </a>
              </div>
            </article>
          </li>
        ))}
      </ul>
    </section>
  );
}

/** The runs whose agent waits for a change, from the app's one poller: shown while there is one. */
function Sleeping() {
  const [read, setRead] = useState<Waiting>(waiting);
  useEffect(() => {
    setRead(waiting());
    return onWaiting(setRead);
  }, []);
  const asleep: readonly Run[] = read.state === 'ready' ? sleeping(read.runs) : [];
  if (asleep.length === 0) return null;
  return (
    <section class="inbox-section" data-testid="app-inbox-sleeping" aria-labelledby="app-inbox-sleeping-heading">
      <h2 id="app-inbox-sleeping-heading" tabIndex={-1}>
        {t('inbox.sleeping.title')}
      </h2>
      <p class="view-text">{t('inbox.sleeping.text')}</p>
      <ul class="confirm-list">
        {asleep.map((run) => (
          <li key={run.id}>
            <article class="confirm-card run-card" data-testid="app-inbox-sleeper" data-run={run.id} aria-labelledby={`app-inbox-sleeper-${run.id}`}>
              <h3 id={`app-inbox-sleeper-${run.id}`} class="run-task" title={run.task} data-testid="app-inbox-sleeper-task">
                {run.task}
              </h3>
              <p class="view-text">{t('runs.on', { target: run.target, provider: run.provider, model: run.model, when: when(run.created_at) })}</p>
              <p class="run-state" data-testid="app-inbox-sleeper-what">
                {t('inbox.sleeping.what', { what: run.wait?.what ?? '', until: when(run.wait?.until ?? '') })}
              </p>
              <div class="confirm-buttons">
                <a
                  class="ds-button"
                  href={href({ view: 'session', target: run.target, focus: 'agent', run: run.id })}
                  aria-label={t('runs.open.label', runWords(run))}
                  data-testid="app-inbox-sleeper-open"
                >
                  {t('runs.open')}
                </a>
              </div>
            </article>
          </li>
        ))}
      </ul>
    </section>
  );
}

/** For a confirmation the Inbox lists: the task of the run it holds, and where its session is seen
 * first: the run's desktop or terminal to watch while it is open, else its agent panel; another
 * agent's open session on its target, to watch. */
function heldFor(a: Approval, runs: readonly Run[], sessions: readonly AgentSession[]): { readonly task: string | null; readonly see: string | null; readonly since: string | null } {
  const run = runs.find((r) => r.waiting === a.id) ?? null;
  if (run !== null) {
    const watch = watchOf(run, sessionOf(run, sessions));
    return { task: run.task, since: run.since, see: watch === null ? href({ view: 'session', target: run.target, focus: 'agent', run: run.id }) : href({ view: 'join', session: watch.id, kind: watch.kind }) };
  }
  const open = sessions.find((s) => s.agent === a.agent.id && s.target === a.target);
  const watch = open === undefined ? undefined : watches(open)[0];
  return { task: null, since: null, see: watch === undefined ? null : href({ view: 'join', session: watch.id, kind: watch.kind }) };
}

function Confirmations() {
  const { signedOut: onSignedOut } = useContext(User);
  const [list, setList] = useState<Waiting>(waiting);
  const [busy, setBusy] = useState<string | null>(null);
  const [status, setStatus] = useState('');
  const section = useRef<HTMLElement>(null);
  useEffect(() => {
    setList(waiting());
    const off = onWaiting(setList);
    refreshIfIdle();
    return off;
  }, []);

  // A card that goes with the focus (decided here or elsewhere, expired): the next card's Confirm
  // (the one now at its place), else the heading.
  useFocusKept(
    { root: () => section.current, item: '[data-testid="app-confirm"]', control: '[data-testid="app-confirm-yes"]', fallback: 'app-inbox-confirms-heading' },
    [list],
  );

  const onDecide = (a: Approval, decision: 'confirm' | 'decline') => {
    setBusy(a.id);
    setStatus('');
    decideListed(a, decision, (said) => {
      setBusy(null);
      if (said === null) onSignedOut();
      else setStatus(said);
    });
  };

  return (
    <section class="inbox-section" data-testid="app-inbox-confirms" aria-labelledby="app-inbox-confirms-heading" ref={section}>
      <h2 id="app-inbox-confirms-heading" tabIndex={-1}>
        {t('inbox.confirms.title')}
      </h2>
      <p class="view-text">{t('inbox.confirms.text')}</p>
      <p role="status" class="admin-status" data-testid="app-inbox-status">
        {status}
      </p>
      {list.state === 'loading' && <Loading />}
      {list.state === 'error' && (
        <p class="view-text" data-testid="app-inbox-confirms-failed">
          {t('inbox.confirms.failed')}
        </p>
      )}
      {list.state === 'ready' && list.items.length === 0 && (
        <EmptyState
          icon={inbox}
          testId="app-inbox-confirms-empty"
          text={t('inbox.confirms.empty')}
          hint={t('inbox.confirms.empty.hint')}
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
      {list.state === 'ready' && list.items.length > 0 && (
        <ul class="confirm-list" data-testid="app-inbox-confirm-list">
          {list.items.map((a) => {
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
  const { signedOut: onSignedOut } = useContext(User);
  const [list, setList] = useState<Sessions>({ state: 'loading' });
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const alive = useRef(true);
  const asked = useRef(0);
  const section = useRef<HTMLElement>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [status, setStatus] = useState('');
  // The person's runs, from what waits: a run's session is named by its task (`agentOf`).
  const [read, setRead] = useState<Waiting>(waiting);
  useEffect(() => {
    setRead(waiting());
    return onWaiting(setRead);
  }, []);
  const runs = read.state === 'ready' ? read.runs : [];
  const agent = (s: AgentSession) => agentOf(s, runs);
  const says = (what: Parameters<typeof sessionSays>[0], s: AgentSession) => sessionSays(what, s, runs);
  // A row's Pause or Hand back pressed: once the lease has changed, the focus goes to the other one,
  // in its place, if the pressed one had it. Before useFocusKept's check, which then finds it kept.
  const swapped = useRef<{ readonly handle: string; readonly to: string; readonly from: HTMLElement } | null>(null);
  useLayoutEffect(() => {
    const swap = swapped.current;
    if (swap === null) return;
    swapped.current = null;
    const active = document.activeElement;
    if (active !== null && active !== document.body && active !== swap.from) return;
    const row = section.current?.querySelector(`[data-testid="app-inbox-session-${swap.handle}"]`)?.closest('tr');
    row?.querySelector<HTMLElement>(`[data-testid="${swap.to}"]`)?.focus();
  }, [list]);
  // A row that goes with the focus (its session ended): the next row's Watch, else the heading.
  useFocusKept(
    { root: () => section.current, item: 'tbody > tr', control: '[data-testid="app-inbox-session-watch"]', fallback: 'app-inbox-sessions-heading' },
    [list],
  );

  const load = () => {
    if (timer.current !== null) clearTimeout(timer.current);
    timer.current = null;
    const seq = ++asked.current;
    const next = () => {
      timer.current = setTimeout(() => (document.visibilityState === 'visible' ? load() : next()), SESSIONS_POLL_MS);
    };
    allPages((cursor) => api.agentSessionList(cursor === undefined ? { limit: 200 } : { limit: 200, cursor })).then(
      (items) => {
        if (!alive.current || seq !== asked.current) return;
        setList({ state: 'ready', items });
        next();
      },
      (e: unknown) => {
        if (!alive.current || seq !== asked.current) return;
        if (signedOut(e)) onSignedOut();
        else {
          setList((shown) => (shown.state === 'ready' ? shown : { state: 'error', message: messageOf(e) }));
          next();
        }
      },
    );
  };
  /** Pauses the session's agent, or hands the session back to it: the row shows the new lease at
   * once, and the list is read again. A session gone meanwhile leaves with the next read. */
  const changeLease = (s: AgentSession, op: 'pause' | 'hand_back') => {
    const pressed = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    setBusy(s.handle);
    setStatus('');
    api.agentSessionLease(s.handle, { op }).then(
      (changed) => {
        if (!alive.current) return;
        setBusy(null);
        if (pressed?.dataset['testid'] === (op === 'pause' ? 'app-inbox-session-pause' : 'app-inbox-session-hand-back')) {
          swapped.current = { handle: s.handle, to: op === 'pause' ? 'app-inbox-session-hand-back' : 'app-inbox-session-pause', from: pressed };
        }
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
        if (signedOut(e)) onSignedOut();
        else {
          setStatus(notFound(e) ? t('inbox.sessions.gone') : messageOf(e));
          load();
        }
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
      <h2 id="app-inbox-sessions-heading" tabIndex={-1}>
        {t('inbox.sessions.title')}
      </h2>
      <p class="view-text">{t('inbox.sessions.text')}</p>
      <p role="status" class="admin-status" data-testid="app-inbox-sessions-status">
        {status}
      </p>
      {list.state === 'loading' && <Loading />}
      {list.state === 'error' && <ErrorState message={list.message} onRetry={load} />}
      {list.state === 'ready' && list.items.length === 0 && <p data-testid="app-inbox-sessions-empty">{t('inbox.sessions.empty')}</p>}
      {list.state === 'ready' && list.items.length > 0 && (
        <Table
          id="app-inbox-sessions-table"
          caption={t('inbox.sessions.caption')}
          columns={[t('inbox.sessions.since'), t('inbox.sessions.agent'), t('inbox.sessions.target'), t('inbox.sessions.kind'), t('inbox.sessions.control')]}
          actions={t('inbox.sessions.actions')}
          rows={list.items.map((s) => {
            const request = requestText(s);
            const suspended = suspendedText(s);
            const links = watches(s);
            const lease = rowLease(s);
            return {
              key: s.handle,
              header: (
                <span data-testid={`app-inbox-session-${s.handle}`}>
                  <time dateTime={s.created}>{when(s.created)}</time>
                </span>
              ),
              cells: [
                <span key="agent" class="inbox-session-agent" data-testid="app-inbox-session-agent" title={agent(s)}>
                  {agent(s)}
                </span>,
                s.target,
                kindText(s),
                <span key="control" data-testid="app-inbox-session-control">
                  {leaseText(s)}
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
                      {/* The request under who is in control, in words that wrap: a reason may be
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
              ],
              actions: (
                <>
                  {links.length === 0 && <span class="inbox-session-no-watch" data-testid="app-inbox-session-no-watch">{t('inbox.sessions.no-watch')}</span>}
                  {lease.pause && (
                    <Button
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
                      class="inbox-session-watch"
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
  const { user, signedOut: onSignedOut } = useContext(User);
  const admin = user.state === 'ready' && user.me.admin;
  const [shown, setShown] = useState<One>({ state: 'loading' });
  const [busy, setBusy] = useState(false);
  const [status, setStatus] = useState('');
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const alive = useRef(true);
  const asked = useRef(0);
  const stateRef = useRef<HTMLParagraphElement>(null);
  // The person's runs and their sessions, from what waits: the run it holds, by which its card is
  // named (two runs held on one target read alike else), and its session to see first.
  const [read, setRead] = useState<Waiting>(waiting);
  useEffect(() => {
    setRead(waiting());
    return onWaiting(setRead);
  }, []);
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
        if (approval.status === 'pending') timer.current = setTimeout(load, CONFIRM_POLL_MS);
      },
      (e: unknown) => {
        if (!alive.current || seq !== asked.current) return;
        if (signedOut(e)) onSignedOut();
        else if (notFound(e)) setShown({ state: 'gone' });
        else setShown((now) => (now.state === 'ready' ? now : { state: 'error', message: messageOf(e) }));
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
        if (signedOut(e)) onSignedOut();
        else if (isCode(e, 412)) setStatus(t('confirm.stale'));
        else setStatus(messageOf(e));
        load();
        refresh();
      },
    );
  };

  return (
    <>
      <p role="status" class="admin-status" data-testid="app-confirm-status">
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
            {t(decidable(shown.approval) || shown.approval.status !== 'pending' ? statusKey(shown.approval.status) : 'confirm.status.approver')}
          </p>
          <ConfirmationCard approval={shown.approval} busy={busy} onDecide={onDecide} level={2} {...heldNow(shown.approval)} />
          {rememberable(shown.approval, admin) && <RememberField key={shown.approval.id} approval={shown.approval} />}
        </>
      )}
      <p>
        <a href={href({ view: 'inbox' })} data-testid="app-confirm-inbox">
          {t('confirm.inbox')}
        </a>
      </p>
    </>
  );
}

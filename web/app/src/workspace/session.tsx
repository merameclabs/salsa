// A workspace tab's panel: the session's element, <salsa-terminal> or
// <salsa-desktop>, and its controls, in this order:
// - the actions, at the end of the workspace's bar: Agent, Ask, Full screen and the
//   Session menu, which holds the keys, the clipboard, the zoom, Details and Close, and at its foot
//   the escape chord's hint, with the person's chord, which describes a desktop's keyboard and is
//   Full screen's tooltip (the escape chord lands on Full screen). While the tab is shown, the
//   chord held presses nothing in the page, and leaves the session's full screen wherever the
//   focus is. The first session a person opens says the hint once, as a toast (not on a phone).
//   Before them, in the bar too: who watches, while another run needs the person Next, a link to
//   it, the recording's paused input, the outage's freeze, and a watched desktop's paused picture
//   (while the server's picture work catches up: D6);
// - the strip, when it has something to say: while
//   it watches an agent's session, who acts on it with Pause, Take over and Hand
//   back (`agent_session_lease`), and the agent's request for a person, its reason as text; on a
//   desktop, Follow along, this tab's toggle of the agent's pace; for a run of the person's, also its
//   last step, Steps and Stop, what it waits for answered in place (a held action, a reply: as its
//   row in Runs has them), and, while the agent doesn't act, a word to tell it as they hand back. The
//   status in words is there for a screen reader;
// - the element, with its state over it: a skeleton with the target's name while it connects, a
//   line over the screen while it reconnects, and once it has ended what ended it, with Reopen;
//   or, when a Reopen can only fail (its access taken away, its target removed: failure.ts's
//   `reopens`), with Back to Targets in its place, the screen it last showed kept under it;
//   a joined session of the person's own run, once the run ended, how it ended (its state, and
//   what the agent said or why) with See its steps, its target's agent panel on the run, in
//   Reopen's place: nothing is left to reopen;
//   the details panel over its corner; and beside a target's the agent panel
//   (agent.tsx), as tall as the screen, which its action (Agent) shows and hides, and which a run on
//   the target shows;
// - the toasts: notices, who started watching, the clipboard, the join link;
// - the prompt dialog for the target's sign-in questions, while this tab is the one shown;
// - a terminal's skipped-lines dialog (skipped.tsx), from a marker's `salsa-gap` or the
//   session menu's Skipped lines…, which opens the newest gap.
// - a desktop's zoom: Fit to window (the default) or 100%, the Session menu's
//   radio group, kept per tab.
// - a desktop target's Teach a skill (teach.tsx), from the Session
//   menu while the page controls it: the strip counts the steps the person does, with Stop and
//   Cancel; Stop opens the dialog of what they did, which drafts the skill.
// - files to and from the target (files.tsx, in a chunk of its own), while the page controls its own
//   target's session and the target lets them: the Files panel, beside the screen in the agent
//   panel's place; files dropped on the screen; the Session menu's Upload files… and Download
//   files…; and the transfers over the screen's corner while the panel is hidden. The element's
//   `fileMoves` moves them, with the person's sign-in.
//
// A target's tab reads the target's kind first (`target_get`), unless a list of the page showed it
// (known-targets.ts: home's), when its session starts at once and `target_get` goes beside it, to
// make the right element if the target changed since; a join's kind comes with its link.
// The element is made once and kept while the tab lives: leaving the route hides it, and removing
// it (closing the tab) closes its session.

import type { Approval, Run, TargetDetail } from '@salsa/api';
import type {
  ClipboardDetail,
  DesktopDetails,
  ErrorDetail,
  GapDetail,
  LeaseDetail,
  NoticeDetail,
  PromptDetail,
  SessionStatus,
  StatusDetail,
  TicketRequest,
  WatchersDetail,
} from '@salsa/client';
import type { SalsaDesktopElement, SalsaTerminalElement } from '@salsa/elements';
import type { Ref, RefObject } from 'preact';
import { useContext, useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks';

import { api, messageOf, notFound, signedOut } from '../api.ts';
import { useAnswers, useWaiting } from '../confirms/decide.ts';
import { GraceBar } from '../confirms/grace.tsx';
import { type Waiting, gracesOf, onWaiting, ownJoined, refresh, waiting } from '../confirms/waiting.ts';
import { Button } from '../ds/button.tsx';
import { Dialog } from '../ds/dialog.tsx';
import { useFocusKept } from '../ds/focus-kept.ts';
import { Icon } from '../ds/icon.tsx';
import { bot, circleQuestionMark, ellipsis, folder, maximize, rotateCw, x } from '../ds/icons.ts';
import { Menu, type MenuItem } from '../ds/menu.tsx';
import { safeId } from '../ds/tabs.tsx';
import { addToast, TOAST_MS, type ToastItem, Toasts } from '../ds/toast.tsx';
import { t } from '../messages/index.ts';
import { Prefs } from '../preferences.ts';
import { href, type SessionKind, stepsHref } from '../routes.ts';
import { knownKind } from '../known-targets.ts';
import { whenSignedIn } from '../signed-in.ts';
import { ticketSource } from '../tickets.ts';
import { hrefOfRun, nextNeed, sessionsOf } from '../runs/sessions.ts';
import { HeldButtons, HeldLine, LapsedLine, ReplyBox, RunWords, SendBox, stopRun, useNow } from '../runs/words.tsx';
import { filesViews, sessionClient } from '../views/chunk.tsx';
import { ErrorState } from '../views/states.tsx';
import { User, isJsonSignIn } from '../views/user.ts';
import { type Why, failureText, reopens, whyIn } from './failure.ts';
import { chordLabel, chordOf } from './chord.ts';
import { type ReadFormats, clipboardFormats } from './clipboard-read.ts';
import type { Joined, WorkspaceTab } from './model.ts';
import { type Notice, noticeMessage } from './notices.ts';
import { AgentPanel } from './agent.tsx';
import { claimAgentFocus, onAgentFocusAsked } from './agent-focus.ts';
import { endKey, runOfSession, runWords, targetOfSession } from './agent-model.ts';
import { ESCAPE_TWICE_MS, claimHeld, claimTakeOver, handKey, handTakes, holdAcrossReload, keptFromAgent, leaseButtons, leaseHandle, leaseAsks, leaseKey, leaseRequestView, onTakeOverAsked } from './lease.ts';
import { Skipped, type SkippedOpen } from './skipped.tsx';
import type { FilesHub, SessionActs } from './files.tsx';
import { type Demonstrated, TeachDialog, TeachStrip } from './teach.tsx';
import { AskDialog } from './ask.tsx';
import { pageEgress, pageTransport, withPageLatency } from './page-params.ts';
import { type RememberingTickets, pageReaches, pageStorage, rememberingTickets } from './transport-memory.ts';
import { watchersText } from './watchers.ts';

/** What the tab list shows of a panel's session. */
export interface PanelState {
  readonly status: SessionStatus;
  /** A prompt waits for an answer: the tab says "needs you". */
  readonly prompt: boolean;
  /** Its element, once its target's kind is known: the tab's icon. */
  readonly kind: SessionKind;
}

type SessionElement = SalsaTerminalElement | SalsaDesktopElement;

export interface SessionPanelProps {
  readonly tab: WorkspaceTab;
  /** This tab is selected and the workspace shows. */
  readonly visible: boolean;
  readonly onState: (key: string, state: PanelState) => void;
  readonly onClose: (key: string) => void;
  readonly onNotFound: (key: string) => void;
  /** This tab's open or join found the browser signed out: it has no session to keep, and goes. */
  readonly onRefused: (key: string) => void;
  /** What a join's session is, read from the live sessions. */
  readonly onJoined: (key: string, joined: Joined) => void;
}

type Loaded =
  | { readonly state: 'loading' }
  | { readonly state: 'error'; readonly message: string }
  | { readonly state: 'ready'; readonly kind: SessionKind; readonly protocol: 'vnc' | 'rdp' | null };

/** The element a target's kind needs. */
function loadedOf(target: Pick<TargetDetail, 'kind'>): Loaded {
  return target.kind === 'ssh' ? { state: 'ready', kind: 'terminal', protocol: null } : { state: 'ready', kind: 'desktop', protocol: target.kind };
}

/** A tab's title: a target's name; a join's target and who opened it, or "Session ID" until (or
 * unless) that has been read; an admin's unlisted watch's says so (invisible monitoring). */
export function tabTitle(tab: WorkspaceTab): string {
  if (tab.kind === 'target') return tab.name;
  const name = tab.joined === undefined ? t('workspace.join.title', { id: tab.name }) : t('workspace.join.named', tab.joined);
  return tab.unlisted === true ? t('workspace.join.unlisted', { name }) : name;
}

/** What the running session `id` is, from the live sessions (it alone); null
 * when it isn't among them. */
async function joinedSession(id: string): Promise<Joined | null> {
  const found = (await api.liveSessionList({ id, limit: 1 })).items[0];
  return found === undefined ? null : { target: found.target, who: found.who };
}

export function SessionPanel(props: SessionPanelProps) {
  const { tab, onNotFound, onRefused, onJoined } = props;
  // A join's title: whoever reads the live sessions (an admin who watches from
  // their list, an auditor) reads what this one is, once. The person's own agent's session
  // is named from what waits, which reads their agents' sessions and runs: its target
  // and its run's task, its run's own once the session has gone (a tab restored after the run
  // ended). Any other tab keeps its id, as does one whose session has gone
  // with no run of theirs or whose read fails: the session's own error says so.
  const { user } = useContext(User);
  const reads = user.state === 'ready' && (user.me.admin || user.me.auditor);
  useEffect(() => {
    if (tab.kind !== 'join' || tab.joined !== undefined) return undefined;
    let live = true;
    // The first of the two reads that names it names it, once.
    const name = (joined: Joined | null) => {
      if (live && joined !== null) {
        live = false;
        onJoined(tab.key, joined);
      }
    };
    const own = (w: Waiting) => name(ownJoined(w, tab.name));
    own(waiting());
    const off = onWaiting(own);
    if (reads) joinedSession(tab.name).then(name, () => {});
    return () => {
      live = false;
      off();
    };
  }, [reads]);
  // A target a list of this page showed (known-targets.ts) starts as that list said it is: the
  // session's launch doesn't wait for `target_get`.
  const [loaded, setLoaded] = useState<Loaded>(() => {
    if (tab.kind === 'join') return tab.sessionKind !== null ? { state: 'ready', kind: tab.sessionKind, protocol: null } : { state: 'loading' };
    const listed = knownKind(tab.name);
    return listed === null ? { state: 'loading' } : loadedOf({ kind: listed });
  });
  // Whether `loaded` is a list's word, which `target_get` hasn't confirmed yet.
  const assumed = useRef(tab.kind === 'target' && loaded.state === 'ready');
  const [attempt, setAttempt] = useState(0);
  // The person's preferences first: the session takes them once, as it is made.
  const { read } = useContext(Prefs);
  // Asked as the panel is placed, not after the next frame as a `useEffect` would be:
  // the session's first paint waits for this answer, unless a list said
  // the target's kind, when it goes beside the session's launch. Its answer is the target as it
  // is now: a kind or protocol other than the list's makes the right element (Session's `key`),
  // whose session opens as the target is; a target gone is not found, as when the route was typed.
  useLayoutEffect(() => {
    if (loaded.state === 'ready' && !assumed.current) return undefined;
    let live = true;
    if (loaded.state === 'error') setLoaded({ state: 'loading' });
    api.targetGet(tab.name).then(
      (target) => {
        if (!live) return;
        assumed.current = false;
        setLoaded(loadedOf(target));
      },
      (e: unknown) => {
        if (!live) return;
        // Read as the tab opens, before it has a session: one refused so has nothing to keep.
        if (signedOut(e)) onRefused(tab.key);
        else if (notFound(e)) onNotFound(tab.key);
        // The session runs on the list's word.
        else if (assumed.current) assumed.current = false;
        else setLoaded({ state: 'error', message: messageOf(e) });
      },
    );
    return () => {
      live = false;
    };
  }, [attempt]);
  if (loaded.state === 'loading' || !read) {
    return (
      <div class="session-main">
        <div class="session-stage">
          <Starting name={tabTitle(tab)} status="connecting" />
        </div>
      </div>
    );
  }
  if (loaded.state === 'error') return <ErrorState message={loaded.message} onRetry={() => setAttempt((n) => n + 1)} />;
  // Keyed by what the element is: a target found to be another kind than its list said gets a new
  // element (and the old one's session closes as it is removed).
  return <Session key={`${loaded.kind}:${loaded.protocol ?? ''}`} {...props} kind={loaded.kind} protocol={loaded.protocol} />;
}

/** Where the escape chord's toast is remembered as said. */
const HINT_KEY = 'salsa.hint.chord';
/** Where the hand's toast is: a click or a key takes over. */
const HAND_HINT_KEY = 'salsa.hint.hand';

/** Whether this browser says the hint at `key` now (by default the escape chord's, at the first
 * session it opens): true once, then never (nor with no storage, whose toast would come every
 * time). A browser with no keyboard to hold the chord on, a phone's (no fine pointer),
 * is never told it, and still told on a computer. */
function firstHint(key = HINT_KEY): boolean {
  if (!matchMedia('(any-pointer: fine)').matches) return false;
  try {
    if (localStorage.getItem(key) !== null) return false;
    localStorage.setItem(key, '1');
    return true;
  } catch {
    return false;
  }
}

/** A session not yet open: the grey shape of its screen, with its name and its state. */
function Starting({ name, status }: { readonly name: string; readonly status: SessionStatus }) {
  return (
    <div class="session-skeleton" data-testid="app-session-skeleton" aria-hidden="true">
      <p class="session-skeleton-state">
        <span class="session-spinner" />
        {t(status === 'prompt' ? 'session.starting.prompt' : 'session.starting', { name })}
      </p>
    </div>
  );
}

/** A tab's ids' prefix. */
function idOf(key: string): string {
  return `app-s-${safeId(key)}`;
}

/** A notice's toast text, or null when it makes none. */
function noticeText(notice: Notice): string | null {
  const message = noticeMessage(notice);
  return message === null ? null : t(message.key, message.params);
}

function Session({
  tab,
  kind,
  protocol,
  visible,
  onState,
  onClose,
  onRefused,
}: SessionPanelProps & { readonly kind: SessionKind; readonly protocol: 'vnc' | 'rdp' | null }) {
  const { preferences } = useContext(Prefs);
  // What a new session takes once: the layout and sound (desktops), screen-reader mode (terminals).
  const initial = useRef(preferences).current;
  const element = useRef<SessionElement>(null);
  // Under the race, what the browser learnt of WebTransport to the edge (transport-memory.ts).
  const memory = useRef<RememberingTickets | null>(null);
  const full = useRef<HTMLButtonElement>(null);
  const actions = useRef<HTMLDivElement>(null);
  const reopen = useRef<HTMLButtonElement>(null);
  const backToTargets = useRef<HTMLAnchorElement>(null);
  const steps = useRef<HTMLAnchorElement>(null);
  const firstField = useRef<HTMLInputElement>(null);
  const [status, setStatus] = useState<StatusDetail | null>(null);
  // Why the session failed: its code, said in words for whoever reads it (an admin's own).
  const [error, setError] = useState<string | null>(null);
  // The certificate the target presented, when its failure is certificate_mismatch: for an admin to pin.
  const [presented, setPresented] = useState<string | null>(null);
  // Why the target is unsupported or can't be reached, when its failure is target_unsupported or
  // target_unreachable and the server said.
  const [why, setWhy] = useState<Why | null>(null);
  const { user } = useContext(User);
  const admin = user.state === 'ready' && user.me.admin;
  // Whoever reads the live sessions (an admin, an auditor) watches from that list.
  const reads = user.state === 'ready' && (user.me.admin || user.me.auditor);
  // A sign-in by Guacamole's encrypted JSON opens its connections, and has no agent, no share
  // and no skill to teach.
  const person = !isJsonSignIn(user);
  const [watchers, setWatchers] = useState<WatchersDetail | null>(null);
  const [paused, setPaused] = useState(false);
  // The outage model's freeze: the server can't read its store's kill log (locking: fail_closed).
  const [locked, setLocked] = useState(false);
  // A V or stills desktop's picture, paused while the server's picture work catches up (D6).
  const [frozen, setFrozen] = useState(false);
  const [details, setDetails] = useState<DesktopDetails | null>(null);
  const [prompt, setPrompt] = useState<PromptDetail | null>(null);
  const [answers, setAnswers] = useState<string[]>([]);
  const [toasts, setToasts] = useState<ToastItem[]>([]);
  const [tip, setTip] = useState(false);
  // The toast, the first time, that a click or a key takes over.
  const [handTip, setHandTip] = useState(false);
  const [showDetails, setShowDetails] = useState(false);
  const [muted, setMuted] = useState(initial.muted);
  const [reader, setReader] = useState(initial.screen_reader);
  // A desktop's zoom, this tab's own.
  const [zoom, setZoom] = useState<'fit' | '100%'>('fit');
  // Follow along, this watching tab's own.
  const [follow, setFollow] = useState(false);
  // The skipped-lines dialog, and how many gaps the terminal has (read as the menu opens).
  const [skipped, setSkipped] = useState<SkippedOpen | null>(null);
  const [gapCount, setGapCount] = useState(0);
  // The agent panel beside a target's session, shown by its button or by a run on it.
  const [agentShown, setAgentShown] = useState(false);
  // How many times the Agent button opened the panel: each time, the focus moves into it.
  const [agentOpened, setAgentOpened] = useState(0);
  // How many times a run's Reply or Steps asked for the panel's focus (`?focus=agent`): each time it
  // shows, with the focus in it once its run is read. Until then the session doesn't take the focus
  // as it opens, so that a reply typed meanwhile never goes to the host.
  const [agentFocus, setAgentFocus] = useState(0);
  // The run the newest such request named, which the panel shows.
  const [agentRun, setAgentRun] = useState<string | null>(null);
  // The run the panel shows.
  const [panelRun, setPanelRun] = useState<string | null>(null);
  const agentFocusing = useRef(false);
  // A watched agent session's lease, and a change of it in progress or failed.
  const [lease, setLease] = useState<LeaseDetail | null>(null);
  const tookFor = useRef<string | null>(null);
  const [leaseBusy, setLeaseBusy] = useState(false);
  const [leaseError, setLeaseError] = useState<string | null>(null);
  const leaseGroup = useRef<HTMLDivElement>(null);
  // Whether the policy lets the person ask about their own desktop's screen,
  // and the Ask's dialog.
  const [askable, setAskable] = useState(false);
  const [asking, setAsking] = useState(false);
  // Teach a skill, while the person teaches; then what they did.
  const [teaching, setTeaching] = useState(false);
  const [taught, setTaught] = useState<Demonstrated | null>(null);
  // The session's files, once it is open and its target lets them move: what the panel and the
  // cards draw. Then whether the panel shows, how many times the person opened it (each time the
  // focus moves into it), and a drag of files over the screen.
  const [hub, setHub] = useState<FilesHub | null>(null);
  const [filesShown, setFilesShown] = useState(false);
  const [filesOpened, setFilesOpened] = useState(0);
  const [dragging, setDragging] = useState(false);
  const id = idOf(tab.key);
  const state = status?.status ?? 'idle';
  // A join's run, when one of the person's own runs opened its session,
  // read from what waits (which lists their runs, ended ones too): kept as read, a new one only
  // when its state, its words or its last step change.
  const [run, setRun] = useState<Run | null>(null);
  useEffect(() => {
    if (tab.kind !== 'join') return undefined;
    const handle = leaseHandle(tab.name);
    const read = (w: Waiting) => {
      if (w.state !== 'ready') return;
      const found = runOfSession(w.runs, handle);
      setRun((was) => (was !== null && found !== null && was.id === found.id && was.state === found.state && was.summary === found.summary && was.answer === found.answer && was.waiting === found.waiting && was.lapsed?.at === found.lapsed?.at && was.step?.text === found.step?.text ? was : found));
    };
    read(waiting());
    return onWaiting(read);
  }, []);
  const runEnd = run === null ? null : endKey(run);
  // The run while it goes on: what the bar over its screen answers, hands back and stops.
  const going = runEnd === null ? run : null;
  const waits = useWaiting();
  const now = useNow();
  const say = (said: string) => said !== '' && toast({ kind: 'grace', text: said });
  const [answering, answer] = useAnswers(say);
  const stopping = answering !== null;
  // An answer given in the bar that goes with the focus gives it to the bar.
  const strip = useRef<HTMLDivElement>(null);
  useFocusKept({ root: () => strip.current, item: '.session-request', control: '.ds-button', fallback: () => leaseGroup.current }, [run, waits]);
  // The next run that needs the person, from any tab: they go through them without the list.
  const next = visible ? nextNeed(waits, run?.id ?? panelRun) : null;
  // The agent's acts held a few seconds for the person to stop, over the
  // desktop where the server marks their targets.
  const [graces, setGraces] = useState<readonly Approval[]>([]);
  useEffect(() => {
    if (tab.kind !== 'join') return undefined;
    const handle = leaseHandle(tab.name);
    const read = (w: Waiting) => {
      const now = gracesOf(w, handle);
      setGraces((was) => (was.length === now.length && was.every((a, i) => a.id === now[i]?.id) ? was : now));
    };
    read(waiting());
    return onWaiting(read);
  }, []);
  // The watched session's own target: a run over several names its first.
  const runTarget = run === null ? '' : targetOfSession(run, leaseHandle(tab.name));

  const toast = (item: Omit<ToastItem, 'id'>) => setToasts((list) => addToast(list, item));

  // The bar keeps room at its end for the shown panel's actions, as wide as they are.
  useLayoutEffect(() => {
    const el = actions.current;
    if (!visible || el === null) return;
    el.closest<HTMLElement>('.workspace')?.style.setProperty('--ws-actions', `${el.offsetWidth}px`);
  });

  // The first session a person opens says the escape chord once (it was a line of its own): a
  // toast at the screen's top, under the action it names, for as long as the others show. Not at
  // the window's foot with the others, where it would take the clicks meant for the screen's
  // corner as the session opens.
  useEffect(() => {
    if (state !== 'open' || !visible || !firstHint()) return;
    setTip(true);
  }, [state, visible]);
  useEffect(() => {
    if (!tip) return undefined;
    const timer = setTimeout(() => setTip(false), TOAST_MS);
    return () => clearTimeout(timer);
  }, [tip]);

  // A session that ends under the keyboard gives it to Reopen, or to Back to Targets when a Reopen
  // can only fail, rather than to nothing; an agent's whose run ended, to See its steps (its run's
  // end may be read after the session's).
  useEffect(() => {
    if (!(state === 'closed' || state === 'error') || !visible) return;
    const active = document.activeElement;
    if (active === null || active === document.body || active === element.current) (steps.current ?? backToTargets.current ?? reopen.current)?.focus();
  }, [state, runEnd, error]);
  // A run's session that ends asks at once how the run is, rather than a poll later.
  useEffect(() => {
    if ((state === 'closed' || state === 'error') && run !== null && runEnd === null) refresh();
  }, [state]);
  const start = () => {
    const el = element.current;
    if (el === null) return;
    if (tab.kind === 'join') el.join(tab.name);
    else el.connect();
  };

  // The session starts as its element is placed, not a frame later: its
  // first paint waits for the connection.
  useLayoutEffect(() => {
    const el = element.current;
    if (el === null) return;
    el.assets = __SALSA_CLIENT_ASSETS__;
    // A resume refused waits for the next sign-in, its session kept (paused); an open or a join
    // refused has none to keep, and its tab goes.
    const refused = (request: TicketRequest) => {
      if (request.kind !== 'resume') onRefused(tab.key);
    };
    const tickets = withPageLatency(ticketSource(api, sessionClient.value!.TicketError, refused, whenSignedIn, tab.unlisted === true));
    if (pageTransport === 'auto') memory.current = rememberingTickets(tickets, pageStorage(), Date.now, pageReaches());
    el.tickets = memory.current?.tickets ?? tickets;
    // (A join, another's session or a watched one, moves none.)
    if (tab.kind === 'target') el.fileAccess = sessionClient.value!.ownFiles;
    el.transport = pageTransport;
    if (kind === 'desktop' && pageEgress !== 'auto') (el as SalsaDesktopElement).egress = pageEgress;
    if (tab.kind === 'target') el.target = tab.name;
    start();
  }, []);

  // A run's Reply or Steps, asked of this tab as it opened or while it is open.
  useEffect(() => {
    if (tab.kind !== 'target') return undefined;
    const focusAgent = () => {
      const asked = claimAgentFocus(tab.name);
      if (asked === null) return;
      agentFocusing.current = true;
      setAgentRun(asked.run);
      setAgentShown(true);
      setAgentFocus((n) => n + 1);
    };
    focusAgent();
    return onAgentFocusAsked(tab.name, focusAgent);
  }, []);

  // An agent's request for a person needs them as a sign-in's questions do, until a person holds it.
  const asks = prompt !== null || leaseAsks(lease, state === 'open');
  useEffect(() => {
    onState(tab.key, { status: state, prompt: asks, kind });
    // A session that opens or reconnects is on a server that isn't fenced (a fenced one attaches
    // no one), so the freeze it had is over, whether or not this page heard so: a session that
    // ended frozen says nothing more, and a server whose edge restarted tells no one.
    if (state !== 'open') setLocked(false);
    // The server tells a page that attaches again whether its picture is paused.
    if (state !== 'open') setFrozen(false);
    // A session that ended took its recording's stall with it, and Reopen reuses this panel: the
    // session it starts says so itself when its own recording falls behind. One that reconnects
    // is the same session, whose recording may be behind still.
    if (state !== 'open' && state !== 'reconnecting') setPaused(false);
  }, [state, asks]);

  /** Gives the session the keyboard for a take-over, once: as the page says that the person is in
   * control, which the session hears before the take-over's own answer when another node carries
   * that, or at the answer. What they type at once is then never lost. */
  const taking = useRef(false);
  const driveNow = () => {
    if (taking.current) element.current?.focus();
    taking.current = false;
  };
  /** Changes the lease of the watched agent session: a take-over names this attachment's slot,
   * and gives it the keyboard; a pause or a hand-back keeps the focus in the lease bar, whose
   * buttons change. `told`: the person's words went to the agent just before, which a failure says. */
  const changeLease = (op: 'pause' | 'take_over' | 'hand_back', moveFocus = true, told = false) => {
    const viewer = status?.viewer ?? null;
    if (op === 'take_over' && viewer === null) return;
    taking.current = op === 'take_over';
    setLeaseBusy(true);
    setLeaseError(null);
    api.agentSessionLease(leaseHandle(tab.name), op === 'take_over' && viewer !== null ? { op, viewer } : { op }).then(
      () => {
        setLeaseBusy(false);
        if (op === 'take_over') driveNow();
        else if (moveFocus) leaseGroup.current?.focus();
        // The banner's counts follow at once (they lagged a poll behind the hand-back).
        refresh();
      },
      (e: unknown) => {
        taking.current = false;
        setLeaseBusy(false);
        setLeaseError(told ? t('lease.note.went', { reason: messageOf(e) }) : messageOf(e));
      },
    );
  };
  // The agent panel's Take over, asked of this tab as it opened or while it is open: it takes over
  // once it watches, once (a later reconnect only watches).
  const watching = lease !== null && state === 'open' && status?.viewer != null;
  const takeAsked = useRef<boolean | null>(null);
  if (takeAsked.current === null) takeAsked.current = tab.kind === 'join' && claimTakeOver(leaseHandle(tab.name));
  // The page was reloaded while the person held the session: they go on, once this tab watches,
  // unless the agent has it again meanwhile.
  const heldBefore = useRef<boolean | null>(null);
  if (heldBefore.current === null) heldBefore.current = tab.kind === 'join' && claimHeld(leaseHandle(tab.name));
  const takeIfAsked = () => {
    if (!watching) return;
    const goesOn = heldBefore.current && lease.state !== 'agent';
    heldBefore.current = false;
    if (!takeAsked.current && !goesOn) return;
    takeAsked.current = false;
    changeLease('take_over');
  };
  // What the panel's request calls: this render's, which knows whether it watches and its slot.
  const takeLatest = useRef(takeIfAsked);
  takeLatest.current = takeIfAsked;
  useEffect(() => {
    if (tab.kind !== 'join') return undefined;
    return onTakeOverAsked(leaseHandle(tab.name), () => {
      takeAsked.current = true;
      takeLatest.current();
    });
  }, []);
  useEffect(takeIfAsked, [watching]);

  // On a watched agent's desktop no person holds, the person's press or key
  // takes over (lease.ts). What it swallowed, the press and the keys down, has its release
  // swallowed too, so that no half of it reaches the desktop once it is theirs; a press or a key it
  // lets through forgets a release that never came (let go outside the stage, or the focus gone).
  const role = status?.role ?? null;
  const holds = watching && role === 'controller' && lease.state === 'person';
  useLayoutEffect(() => {
    if (holds) driveNow();
  }, [holds]);
  useEffect(() => (holds ? holdAcrossReload(leaseHandle(tab.name)) : undefined), [holds]);
  const byHand = kind === 'desktop' && lease !== null && handTakes(lease.state, role, watching, preferences.input_takes_over);
  const swallowed = useRef<{ pointer: number | null; keys: Set<string>; escape: number | null }>({ pointer: null, keys: new Set(), escape: null });
  // On the desktop itself: not on a button drawn over it (an agent's mark's X),
  // whose press or key reaches here as the desktop's, from inside its shadow root.
  const onDesktop = (e: Event) => {
    const from = e.composedPath()[0];
    return e.target === element.current && !(from instanceof Element && from.closest('button') !== null);
  };
  const onHandPress = (e: PointerEvent) => {
    // A touch pans and zooms a phone's view: only a mouse's or a pen's press is a click.
    if (!byHand || !onDesktop(e) || e.pointerType === 'touch') {
      if (swallowed.current.pointer === e.pointerId) swallowed.current.pointer = null;
      return;
    }
    e.preventDefault();
    e.stopPropagation();
    swallowed.current.pointer = e.pointerId;
    if (!leaseBusy) changeLease('take_over');
  };
  const onHandRelease = (e: PointerEvent) => {
    if (swallowed.current.pointer !== e.pointerId) return;
    swallowed.current.pointer = null;
    e.preventDefault();
    e.stopPropagation();
  };
  const onHandKey = (e: KeyboardEvent) => {
    if (!byHand || !onDesktop(e)) {
      swallowed.current.keys.delete(e.code);
      return;
    }
    const what = handKey(e.key, chordOf(e), preferences.escape_chord);
    if (what === 'pass') {
      swallowed.current.keys.delete(e.code);
      return;
    }
    e.preventDefault();
    e.stopPropagation();
    swallowed.current.keys.add(e.code);
    if (e.repeat || leaseBusy) return;
    if (what === 'take') {
      swallowed.current.escape = null;
      changeLease('take_over');
      return;
    }
    const was = swallowed.current.escape;
    const twice = was !== null && e.timeStamp - was <= ESCAPE_TWICE_MS;
    swallowed.current.escape = twice ? null : e.timeStamp;
    // The second Escape pauses; the keyboard stays on the desktop, whose next key takes over.
    if (twice && lease?.state === 'agent') changeLease('pause', false);
  };
  const onHandKeyUp = (e: KeyboardEvent) => {
    if (!swallowed.current.keys.delete(e.code)) return;
    e.preventDefault();
    e.stopPropagation();
  };
  useEffect(() => {
    if (byHand && visible && firstHint(HAND_HINT_KEY)) setHandTip(true);
  }, [byHand, visible]);
  useEffect(() => {
    if (!handTip) return undefined;
    const timer = setTimeout(() => setHandTip(false), TOAST_MS);
    return () => clearTimeout(timer);
  }, [handTip]);

  const onStatus = (e: CustomEvent<StatusDetail>) => {
    memory.current?.status(e.detail.status, e.detail.transport);
    setStatus(e.detail);
    setError(e.detail.error);
    if (e.detail.error !== 'certificate_mismatch') setPresented(null);
    if (e.detail.error !== 'target_unsupported' && e.detail.error !== 'target_unreachable') setWhy(null);
    // The round ends when the session opens, fails or closes: the dialog goes, with its values.
    if (e.detail.status !== 'prompt') {
      setPrompt(null);
      setAnswers([]);
    }
  };
  const onReady = () => {
    const el = element.current;
    const active = document.activeElement;
    // The focus goes into the element unless the person has put it somewhere else since, or a
    // run's Reply or Steps asked for it in the agent panel.
    if (visible && !agentFocusing.current && (active === null || active === document.body || active === el || active.matches('main h1'))) el?.focus();
  };
  const onNotice = (e: CustomEvent<NoticeDetail>) => {
    const notice = e.detail;
    if (notice.kind === 'recording') setPaused(notice.action === 'blocked');
    if (notice.kind === 'locking') setLocked(notice.action === 'blocked');
    if (notice.kind === 'picture') setFrozen(notice.action === 'blocked');
    const text = noticeText(notice);
    if (text !== null) toast({ kind: notice.kind, text });
  };
  const onWatchers = (e: CustomEvent<WatchersDetail>) => {
    setWatchers(e.detail);
    for (const name of e.detail.joined) toast({ kind: 'watching', text: t('session.toast.watching', { name }) });
  };
  const onClipboard = (e: CustomEvent<ClipboardDetail>) => {
    if (e.detail.written) {
      // A desktop's copies show nothing; a terminal's program writing the clipboard is said.
      if (kind === 'terminal') toast({ kind: 'clipboard', text: t('session.toast.clipboard-written') });
      return;
    }
    // The text lives in this toast's action alone, and goes with it.
    const text = e.detail.text;
    toast({
      kind: 'clipboard',
      text: t('session.toast.clipboard-refused'),
      action: { text: t('session.toast.clipboard-copy'), run: () => void navigator.clipboard.writeText(text).catch(() => {}) },
    });
  };

  // The escape chord: the focus on Full screen, with its ring even when the last input was a click
  // (a keyboard user must see where the keys went, WCAG 2.4.7). When it also ends the session's own
  // full screen, the browser drops the focus as it leaves full screen, so it goes there again after.
  const onEscape = () => {
    const button = full.current;
    const focusButton = () => button?.focus({ focusVisible: true } as FocusOptions);
    if (document.fullscreenElement !== null) document.addEventListener('fullscreenchange', focusButton, { once: true });
    focusButton();
  };
  // A held escape chord presses nothing: while this session is shown, its
  // keydown is prevented wherever the focus is, repeats included, so that Full screen, where the
  // chord put the focus, isn't pressed by the key the person still holds. In the session's own
  // full screen it leaves full screen wherever the focus is: the session's
  // keyboard does that on its own key path, and any other focus (the element's box, the body) here.
  useEffect(() => {
    if (!visible) return undefined;
    const onKey = (e: KeyboardEvent) => {
      if (chordOf(e) !== preferences.escape_chord) return;
      e.preventDefault();
      const el = element.current;
      if (e.repeat || el === null || document.fullscreenElement !== el || el.matches(':focus-within')) return;
      onEscape();
      void document.exitFullscreen().catch(() => {});
    };
    document.addEventListener('keydown', onKey, true);
    return () => document.removeEventListener('keydown', onKey, true);
  }, [visible, preferences.escape_chord]);
  const back = () => element.current?.focus();
  const terminalGaps = () => (kind === 'terminal' ? (element.current as SalsaTerminalElement | null)?.gaps ?? [] : []);
  const refreshGaps = () => setGapCount(terminalGaps().length);
  /** Opens the skipped lines of a marker's `detail`, or with none the newest gap. */
  const showSkipped = (detail: GapDetail | null) => {
    const gaps = terminalGaps();
    const recording = detail?.recording ?? status?.recording ?? null;
    if (recording === null) return;
    const gap = detail === null ? (gaps.at(-1) ?? null) : detail.first === null ? null : (gaps.find((g) => g.first === detail.first && g.count === detail.count) ?? { first: detail.first, count: detail.count });
    const ended = !(state === 'open' || state === 'reconnecting');
    setSkipped({ recording, gaps, gap, count: gap?.count ?? detail?.count ?? 0, ended });
  };
  const close = () => {
    element.current?.close();
    onClose(tab.key);
  };
  const fullscreen = (pointerLock = false) => {
    const el = element.current;
    const entering = pointerLock ? (el as SalsaDesktopElement | null)?.lockPointer() : el?.fullscreen();
    entering?.catch(() => {
      toast({ kind: 'fullscreen', text: noticeText({ kind: 'fullscreen', action: 'failed', detail: null }) ?? '' });
    });
  };
  const send = (chord: string) => {
    element.current?.sendKeys(chord);
    back();
  };
  const paste = () => {
    const el = element.current;
    const refused = (detail: 'read' | 'empty') =>
      toast({ kind: 'paste', text: noticeText({ kind: 'clipboard_to_remote', action: 'blocked', detail }) ?? '' });
    let reading: Promise<ReadFormats>;
    try {
      // In the click itself: the browser asks for the person's gesture. Every format the
      // clipboard has (the rich clipboard), where the browser reads them; its text elsewhere.
      reading = typeof navigator.clipboard.read === 'function' ? navigator.clipboard.read().then(clipboardFormats) : navigator.clipboard.readText().then((text) => ({ text }));
    } catch {
      reading = Promise.reject(new Error('no clipboard'));
    }
    back();
    reading.then(
      (clip) => {
        if ((clip.text ?? '') === '' && clip.html === undefined && clip.png === undefined) refused('empty');
        else if (kind === 'desktop') (el as SalsaDesktopElement | null)?.pasteFormats(clip);
        else el?.paste(clip.text ?? '');
      },
      () => refused('read'),
    );
  };
  const copyLink = () => {
    const session = status?.session;
    if (session === null || session === undefined) return;
    const link = `${location.origin}${href({ view: 'join', session, kind })}`;
    navigator.clipboard.writeText(link).then(
      () => toast({ kind: 'link', text: t('session.toast.link', { link }) }),
      () => toast({ kind: 'link', text: t('session.toast.link-refused', { link }) }),
    );
  };
  // The person shares their own session, then copies its join link, which
  // anyone who may use its target can watch it by until it ends.
  const share = () => {
    const session = status?.session;
    if (session === null || session === undefined) return;
    back();
    const link = `${location.origin}${href({ view: 'join', session, kind })}`;
    const words = { link, target: tab.name };
    api.liveSessionShare(session).then(
      () =>
        navigator.clipboard.writeText(link).then(
          () => toast({ kind: 'link', text: t('session.toast.shared', words) }),
          () => toast({ kind: 'link', text: t('session.toast.shared-copy', words) }),
        ),
      (e: unknown) => toast({ kind: 'link', text: t('session.toast.share-failed', { why: messageOf(e) }) }),
    );
  };
  const acts: SessionActs = {
    focus: back,
    paste: () => send('Ctrl+V'),
    type: kind === 'desktop' ? (text) => [...text].forEach(send) : null,
  };
  /** Shows the panel, in the agent's place, with the focus in it. */
  const openFiles = () => {
    setAgentShown(false);
    setFilesShown(true);
    setFilesOpened((n) => n + 1);
  };
  // The details' own Hide: the focus to the menu that shows them again.
  const hideDetails = () => {
    setShowDetails(false);
    document.getElementById(`${id}-menu`)?.focus();
  };
  const submit = () => {
    if (prompt === null) return;
    element.current?.answer(prompt.round, prompt.prompts.map((_, i) => answers[i] ?? ''));
    setAnswers([]);
    setPrompt(null);
  };

  const open = state === 'open';
  // Ask: only on a person's own desktop, while the policy allows it there.
  const ownDesktop = status?.session ?? null;
  useEffect(() => {
    setAskable(false);
    if (!open || kind !== 'desktop' || tab.kind !== 'target' || ownDesktop === null) return;
    api.liveSessionAskGet(ownDesktop).then((ask) => setAskable(ask.allowed), () => {});
  }, [open, ownDesktop]);
  const ended = state === 'closed' || state === 'error';
  // Its files, from the first word that the target moves any; each session's are its own.
  const session = status?.session ?? null;
  useEffect(() => {
    const moves = open ? (element.current?.fileMoves ?? null) : null;
    if (moves === null || hub?.moves === moves) return undefined;
    let live = true;
    const ready = () => {
      if (!moves.offered?.ways.some((w) => w.why_not !== 'off')) return;
      moves.removeEventListener('ways', ready);
      filesViews.get().then(
        ({ FilesHub: Hub }) => {
          if (!live) return;
          const made = new Hub(tab.name, moves, sessionClient.value!);
          made.onNotice = (text) => toast({ kind: 'files', text });
          setHub((was) => {
            was?.close();
            return made;
          });
        },
        () => {},
      );
    };
    moves.addEventListener('ways', ready);
    ready();
    return () => {
      live = false;
      moves.removeEventListener('ways', ready);
    };
  }, [open, session]);
  useEffect(() => () => hub?.close(), [hub]);
  useEffect(() => {
    if (ended) hub?.close();
  }, [ended, hub]);
  // (What the target lets move may change while it is open.)
  const [, drawWays] = useState(0);
  useEffect(() => {
    const again = () => drawWays((n) => n + 1);
    hub?.moves.addEventListener('ways', again);
    return () => hub?.moves.removeEventListener('ways', again);
  }, [hub]);
  // A sign-out in another tab, or the sign-in's expiry,
  // detached the session; its resume waits for the browser's next sign-in, here or in another tab.
  const waitingSignIn = state === 'reconnecting' && user.state === 'signed-out';
  const controls = status?.role === 'controller';
  // Teaching ends with the control of the session: what was taught so far is dropped.
  useEffect(() => {
    if (!(open && controls)) setTeaching(false);
  }, [open, controls]);
  // The menu, in groups a line apart: what goes to the computer (its keys, the clipboard, files),
  // how the screen shows, showing it to others (people by a link, an agent by teaching), and what
  // any session has.
  const toComputer: MenuItem[] = [];
  const view: MenuItem[] = [];
  const others: MenuItem[] = [];
  if (open && kind === 'desktop' && controls) {
    toComputer.push(
      { id: 'ctrl-alt-del', text: t('session.menu.ctrl-alt-del'), testId: 'app-session-menu-ctrl-alt-del', onSelect: () => send('Ctrl+Alt+Delete') },
      { id: 'win', text: t('session.menu.win'), testId: 'app-session-menu-win', onSelect: () => send('Meta') },
      { id: 'alt-tab', text: t('session.menu.alt-tab'), testId: 'app-session-menu-alt-tab', onSelect: () => send('Alt+Tab') },
      { id: 'paste', text: t('session.menu.paste'), testId: 'app-session-menu-paste', onSelect: paste },
    );
    // Pointer lock (design §9): full screen, where a click on the desktop locks the pointer.
    view.push({ id: 'pointer-lock', text: t('session.menu.pointer-lock'), testId: 'app-session-menu-pointer-lock', onSelect: () => fullscreen(true) });
  }
  if (open && kind === 'desktop' && details !== null && details.sound !== 'none') {
    view.push({
      id: 'mute',
      text: t('session.menu.mute'),
      kind: 'checkbox',
      checked: muted,
      testId: 'app-session-menu-mute',
      onSelect: () => {
        setMuted((m) => !m);
        back();
      },
    });
  }
  if (open && kind === 'terminal') {
    view.push({
      id: 'screen-reader',
      text: t('session.menu.screen-reader'),
      kind: 'checkbox',
      checked: reader,
      testId: 'app-session-menu-screen-reader',
      onSelect: () => {
        setReader((r) => !r);
        back();
      },
    });
  }
  if (open && kind === 'terminal' && gapCount > 0) {
    view.push({ id: 'skipped', text: t('session.menu.skipped'), testId: 'app-session-menu-skipped', onSelect: () => showSkipped(null) });
  }
  // A person's own session moves files; a join (another's session, or a watched one) doesn't. The
  // menu offers what the target's setting allows.
  const own = open && controls && tab.kind === 'target';
  const files = own && hub !== null && !hub.closed && (hub.allows('upload') || hub.allows('download')) ? hub : null;
  const dropsTo = files?.dropsTo ?? null;
  if (files?.allows('upload') === true) {
    toComputer.push({
      id: 'upload',
      text: t('session.menu.upload'),
      testId: 'app-session-menu-upload',
      // (What can't be sent now, the panel says why.)
      onSelect: () => {
        if (files.dropsTo === null) openFiles();
        else {
          filesViews.value!.pick('files', (picked) => {
            files.send(picked);
            back();
          });
        }
      },
    });
  }
  if (files?.allows('download') === true) toComputer.push({ id: 'download', text: t('session.menu.download'), testId: 'app-session-menu-download', onSelect: openFiles });
  if (open) others.push({ id: 'copy-link', text: t('session.menu.copy-link'), testId: 'app-session-menu-copy-link', onSelect: copyLink });
  // Only the person who opened it shares it: a join (another's, or a watched one) doesn't.
  if (open && tab.kind === 'target' && person) others.push({ id: 'share', text: t('session.menu.share'), testId: 'app-session-menu-share', onSelect: share });
  if (open && kind === 'desktop' && controls && tab.kind === 'target' && person && !teaching) {
    others.push({
      id: 'teach',
      text: t('session.menu.teach'),
      testId: 'app-session-menu-teach',
      onSelect: () => {
        setTeaching(true);
        back();
      },
    });
  }
  if (open && kind === 'desktop') {
    const zoomTo = (to: 'fit' | '100%') => () => {
      setZoom(to);
      back();
    };
    // Last of its group: the group's label reads over the two sizes alone.
    view.push(
      {
        id: 'zoom-fit',
        text: t('session.menu.zoom-fit'),
        kind: 'radio',
        group: t('session.menu.zoom'),
        checked: zoom === 'fit',
        testId: 'app-session-menu-zoom-fit',
        onSelect: zoomTo('fit'),
      },
      { id: 'zoom-100', text: t('session.menu.zoom-100'), kind: 'radio', checked: zoom === '100%', testId: 'app-session-menu-zoom-100', onSelect: zoomTo('100%') },
    );
  }
  // What any session has, whatever its state: Details, and Close (the tab's close button's, for the
  // keyboard as much as Delete on the tab).
  const always: MenuItem[] = [
    { id: 'details', text: t('session.details'), kind: 'checkbox', checked: showDetails, testId: 'app-session-details', onSelect: () => setShowDetails((d) => !d) },
    { id: 'close', text: t('session.close'), testId: 'app-session-close', onSelect: close },
  ];
  const items: MenuItem[] = [toComputer, view, others, always]
    .filter((group) => group.length > 0)
    .flatMap((group, i) => group.map((item, j) => (i > 0 && j === 0 ? { ...item, separated: true } : item)));

  // What the terminal and the desktop share.
  const screen = {
    class: 'session-screen',
    hidden: !visible,
    escapeChord: preferences.escape_chord,
    'onsalsa-status': onStatus,
    'onsalsa-error': (e: CustomEvent<ErrorDetail>) => {
      setError(e.detail.code);
      setPresented(e.detail.presented ?? null);
      setWhy(whyIn(e.detail));
    },
    'onsalsa-ready': onReady,
    'onsalsa-escape': onEscape,
    'onsalsa-prompt': (e: CustomEvent<PromptDetail>) => {
      setAnswers([]);
      setPrompt(e.detail);
    },
    'onsalsa-notice': onNotice,
    'onsalsa-watchers': onWatchers,
    'onsalsa-lease': (e: CustomEvent<LeaseDetail>) => setLease(e.detail),
    'onsalsa-clipboard': onClipboard,
  };
  // The agent's panel, which a run on the target shows, has the place before the files'.
  const { FilesPanel, FilesCards } = filesViews.value ?? ({} as never);
  const filesOpen = files !== null && filesShown && !agentShown;
  const offered = lease === null ? null : leaseButtons(lease.state, role);
  const request = leaseRequestView(lease?.request, state === 'open');
  // What this tab took over for: still done by the person when the session dropped and they reopened it.
  if (role === 'controller' && request !== null) tookFor.current = request.reason;
  const did = role === 'controller' || (request !== null && tookFor.current === request.reason);
  // What the agent hears once it is handed back, where that isn't plain.
  const hears = lease === null || (role !== 'controller' && request === null) ? null : (
    <span class="view-text" data-testid="app-lease-hears">
      {t(!did ? 'lease.hears.undone' : keptFromAgent(kind, lease.request?.kind) ? 'lease.hears.kept' : 'lease.hears')}
    </span>
  );
  // What a watched run waits for, answered here as in Runs: the person looks at what it is about.
  const held = run?.waiting == null || waits.state !== 'ready' ? null : (waits.items.find((a) => a.id === run.waiting) ?? null);
  const asked = run?.state === 'waiting' || run?.state === 'asking';
  const watchersLine = state === 'open' ? watchersText(watchers) : null;

  // A paused agent is resumed; a session a person took over is handed back.
  const goOn = t(lease?.state === 'paused' ? 'lease.resume' : 'lease.hand-back');
  const inControl = watchers?.participants.find((p) => p.role === 'controller' && !p.you)?.name;
  const hint = t('session.hint', { chord: chordLabel(preferences.escape_chord) });
  // How a terminal's shell ended, once it has: its exit status or the signal that killed it.
  const exitLine = state !== 'closed' ? null : exitWords(status);
  // The desktop of an agent of the person's that signed in to this tab's account, which put it out.
  const taker =
    error !== 'signed_in_elsewhere' || waits.state !== 'ready'
      ? null
      : (waits.runs.flatMap((r) => sessionsOf(r, waits.sessions)).find((s) => s.target === tab.name && s.watch !== null)?.watch ?? null);
  const errorLine = (
    <p role="alert" data-testid="app-session-error" data-code={error ?? undefined} class="ds-error session-error" hidden={error === null}>
      {error === null ? '' : taker !== null ? t('session.error.signed_in_elsewhere.agent') : failureText(error, admin, presented, why)}
    </p>
  );

  return (
    <>
      {/* The actions: drawn at the end of the workspace's bar, over the room it keeps for them; and
          before them who watches and the recording's paused input, which never move the screen. */}
      <div class="session-actions" ref={actions} hidden={!visible}>
        {/* A watcher of a person's session: the way back to the list they watch from, and that they
            only watch (a watched agent's session says who is in control in its strip). In the bar,
            so that the screen keeps its room. */}
        {open && tab.kind === 'join' && role === 'viewer' && lease === null && (
          <>
            {reads && (
              <a class="session-next" href={href({ view: 'live' })} data-testid="app-session-live">
                {t('nav.live')}
              </a>
            )}
            <p data-testid="app-session-view-only" class="session-watchers" title={inControl === undefined ? t('session.view-only.hint') : t('session.view-only.named', { name: inControl })}>
              {t('session.view-only')}
            </p>
          </>
        )}
        {/* Who watches this attachment: none once it has ended or failed (a join of the wrong kind). */}
        {watchersLine !== null && (
          <p data-testid="app-session-watchers" class="session-watchers" title={watchersLine}>
            {watchersLine}
          </p>
        )}
        {next !== null && (
          <a class="session-next" href={hrefOfRun(next.run, next.session)} title={next.run.task} data-testid="app-session-next">
            {t('session.next', runWords(next.run))}
            <span class="visually-hidden">{t('session.next.on', { target: next.run.target })}</span>
          </a>
        )}
        <p role="status" data-testid="app-session-recording" class="session-recording" hidden={!(paused && open)}>
          {paused && open ? t('session.recording') : ''}
        </p>
        {/* The outage model's freeze (locking: fail_closed): the server can't read its revocations. */}
        <p role="status" data-testid="app-session-locking" class="session-recording" title={locked && open ? t('session.locking') : undefined} hidden={!(locked && open)}>
          {locked && open ? t('session.locking') : ''}
        </p>
        {/* D6: the server's picture work fell behind and was detached; it comes back at an Epoch. */}
        <p role="status" data-testid="app-session-picture" class="session-recording" title={frozen && open ? t('session.picture') : undefined} hidden={!(frozen && open)}>
          {frozen && open ? t('session.picture') : ''}
        </p>
        <div
          role="toolbar"
          aria-label={t('session.toolbar')}
          data-testid="app-session-toolbar"
          class="session-toolbar"
          onPointerDownCapture={refreshGaps}
          onKeyDownCapture={refreshGaps}
        >
          {tab.kind === 'target' && person && (
            <button
              type="button"
              class="ds-button quiet session-action"
              data-testid="app-session-agent"
              aria-expanded={agentShown ? 'true' : 'false'}
              aria-controls={`${id}-agent`}
              title={t('session.agent')}
              onClick={() => {
                if (!agentShown) setAgentOpened((n) => n + 1);
                setFilesShown(false);
                setAgentShown(!agentShown);
              }}
            >
              <Icon icon={bot} />
              <span class="session-action-name">{t('session.agent')}</span>
            </button>
          )}
          {files !== null && (
            <button
              type="button"
              class="ds-button quiet session-action"
              data-testid="app-session-files"
              aria-expanded={filesOpen ? 'true' : 'false'}
              aria-controls={`${id}-files`}
              title={t('session.files')}
              onClick={() => (filesOpen ? setFilesShown(false) : openFiles())}
            >
              <Icon icon={folder} />
              <span class="session-action-name">{t('session.files')}</span>
            </button>
          )}
          {askable && open && (
            <button type="button" class="ds-button quiet session-action" data-testid="app-session-ask" title={t('session.ask')} onClick={() => setAsking(true)}>
              <Icon icon={circleQuestionMark} />
              <span class="session-action-name">{t('session.ask')}</span>
            </button>
          )}
          <button type="button" class="ds-button quiet session-action" data-testid="app-session-fullscreen" ref={full} title={hint} onClick={() => fullscreen()}>
            <Icon icon={maximize} />
            <span class="session-action-name">{t('session.fullscreen')}</span>
          </button>
          <Menu
            id={`${id}-menu`}
            button={
              <>
                <Icon icon={ellipsis} />
                <span class="visually-hidden">{t('session.menu')}</span>
              </>
            }
            className="quiet icon session-action"
            chevron={false}
            tip={t('session.menu')}
            items={items}
            note={{ id: `${id}-hint`, text: hint, testId: 'app-session-hint' }}
            testId="app-session-menu"
            listTestId="app-session-menu-list"
          />
        </div>
      </div>
      <p role="status" data-testid="app-session-status" class="visually-hidden">
        {t(`session.status.${state}`)}
      </p>
      {/* An agent's session's lease and request, shown while there is one. */}
      <div class="session-strip" data-testid="app-session-strip" ref={strip}>
        {teaching && open && controls && (
          <TeachStrip
            element={element as RefObject<HTMLElement>}
            target={tab.name}
            onStopped={(shown) => {
              setTeaching(false);
              setTaught(shown);
            }}
            onCancel={() => {
              setTeaching(false);
              back();
            }}
          />
        )}
        {lease !== null && offered !== null && open && (
          <div role="group" aria-label={t('lease.label')} class="session-lease" data-testid="app-lease" tabIndex={-1} ref={leaseGroup}>
            <p role="status" data-testid="app-lease-state" class="session-lease-state" data-state={lease.state}>
              {t(leaseKey(lease.state, role))}
            </p>
            {offered.pause && (
              <Button testId="app-lease-pause" busy={leaseBusy} onClick={() => changeLease('pause')}>
                {t('lease.pause')}
              </Button>
            )}
            {offered.takeOver && (
              <Button variant="primary" testId="app-lease-take-over" busy={leaseBusy} onClick={() => changeLease('take_over')}>
                {t('lease.take-over')}
              </Button>
            )}
            {offered.handBack &&
              (going === null ? (
                <Button testId="app-lease-hand-back" busy={leaseBusy} onClick={() => changeLease('hand_back')}>
                  {goOn}
                </Button>
              ) : (
                <SendBox
                  id={`${id}-note`}
                  testId="app-lease-note"
                  label={t('lease.note')}
                  button={goOn}
                  buttonTestId="app-lease-hand-back"
                  primary={role === 'controller'}
                  optional
                  busy={leaseBusy}
                  send={async (text) => {
                    // Before the hand-back, so that the agent has read it when it goes on.
                    const told = text.trim() !== '';
                    if (told) await api.runMessage(going.id, { text });
                    changeLease('hand_back', true, told);
                  }}
                />
              ))}
            {request === null && hears}
            {lease.state === 'agent' && going?.step != null && (
              <p class="run-step" title={going.step.text} data-testid="app-lease-step">
                {t('runs.step', { step: going.step.text })}
              </p>
            )}
            <p role="alert" data-testid="app-lease-error" class="ds-error" hidden={leaseError === null}>
              {leaseError ?? ''}
            </p>
            {/* At the row's end, apart from who is in control: the agent's pace, its steps, and Stop. */}
            {((kind === 'desktop' && lease.state !== 'person') || going !== null) && (
              <div class="session-lease-run">
              {kind === 'desktop' && lease.state !== 'person' && (
                <button
                  type="button"
                  class="ds-button session-follow"
                  aria-pressed={follow ? 'true' : 'false'}
                  title={t('lease.follow.hint')}
                  data-testid="app-lease-follow"
                  onClick={() => setFollow(!follow)}
                >
                  {t('lease.follow')}
                </button>
              )}
              {going !== null && (
                <>
                  <a class="ds-button" href={stepsHref(going, runTarget)} aria-label={t('runs.open.label', runWords(going, runTarget))} data-testid="app-lease-steps">
                    {t('runs.open')}
                  </a>
                  <Button testId="app-lease-stop" busy={stopping} label={t('runs.stop.label', runWords(going, runTarget))} onClick={() => answer(going.id, (said) => stopRun(going, said))}>
                    {t('runs.stop')}
                  </Button>
                </>
              )}
              </div>
            )}
          </div>
        )}
        {/* What the run waits for the person to answer: its held action, or its agent's words. */}
        {going !== null && asked && open && (
          <div class="session-request" data-testid="app-lease-asked">
            {held !== null && <HeldLine approval={held} now={now} />}
            <LapsedLine run={going} now={now} />
            {going.state === 'asking' ? (
              <>
                {going.answer !== null && <RunWords label={t('runs.said')} text={going.answer} testId="app-lease-said" />}
                <ReplyBox run={going} said={say} />
              </>
            ) : (
              <div class="confirm-buttons">
                <HeldButtons run={going} id={going.waiting ?? ''} held={held} busy={stopping} answer={answer} />
              </div>
            )}
          </div>
        )}
        {/* The agent's request: Salsa's sentence, then the agent's words, as text. */}
        {request !== null && (
          <div class="session-request" data-testid="app-lease-request">
            <p>
              <span data-testid="app-lease-request-what" class="session-request-what">
                {request.what}
              </span>{' '}
              {hears}
            </p>
            <p>
              <span data-testid="app-lease-request-label">{request.label}</span>{' '}
              <span data-testid="app-lease-request-reason" class="session-request-reason">
                {request.reason}
              </span>
            </p>
          </div>
        )}
      </div>
      <div class="session-main">
        {/* Before the element in the page's order (the element keeps Tab), beside it on the screen. */}
        {tab.kind === 'target' && person && (
          <AgentPanel
            id={id}
            target={tab.name}
            shown={agentShown && visible}
            opened={agentOpened}
            focusAsked={agentFocus}
            focusRun={agentRun}
            onFocused={() => {
              agentFocusing.current = false;
            }}
            onRun={(run) => {
              setPanelRun(run?.id ?? null);
              if (run !== null) setAgentShown(true);
            }}
          />
        )}
        {files !== null && filesOpened > 0 && (
          <FilesPanel
            key={files.moves.session}
            id={id}
            hub={files}
            acts={acts}
            shown={filesOpen && visible}
            opened={filesOpened}
            admin={admin}
            onClose={() => {
              setFilesShown(false);
              back();
            }}
          />
        )}
        <div
          class="session-stage"
          data-state={state}
          onPointerDownCapture={onHandPress}
          onPointerUpCapture={onHandRelease}
          onKeyDownCapture={onHandKey}
          onKeyUpCapture={onHandKeyUp}
          onDragOver={(e) => {
            if (!own || !(e.dataTransfer?.types.includes('Files') ?? false)) return;
            // A target that takes none says so, and the browser doesn't open the file in the page's place.
            e.preventDefault();
            e.dataTransfer!.dropEffect = dropsTo === null ? 'none' : 'copy';
            setDragging(true);
          }}
          onDragLeave={(e) => {
            if (!(e.currentTarget as HTMLElement).contains(e.relatedTarget as Node | null)) setDragging(false);
          }}
          onDrop={(e) => {
            setDragging(false);
            if (!own || e.dataTransfer === null || !e.dataTransfer.types.includes('Files')) return;
            e.preventDefault();
            if (files === null || dropsTo === null) return;
            void sessionClient.value!.droppedFiles(e.dataTransfer).then((picked) => files.send(picked));
            // (The keyboard is the desktop's, for the Ctrl+V.)
            back();
          }}
        >
          {/* A hold's Stop that goes with the focus gives it to the agent's lease (Pause, Take over), else the title. */}
          <GraceBar
            graces={graces}
            onSaid={say}
            fallback={() => leaseGroup.current ?? document.querySelector<HTMLElement>('main h1')}
          />
          {kind === 'terminal' ? (
            <salsa-terminal
              ref={element as Ref<SalsaTerminalElement>}
              data-testid="app-session-terminal"
              screenReader={reader}
              onsalsa-gap={(e: CustomEvent<GapDetail>) => showSkipped(e.detail)}
              {...screen}
            />
          ) : (
            <salsa-desktop
              ref={element as Ref<SalsaDesktopElement>}
              data-testid="app-session-desktop"
              aria-describedby={`${id}-hint`}
              {...(protocol === null ? {} : { protocol })}
              keyboardLayout={initial.keyboard_layout}
              cmdCtrl={preferences.cmd_as_ctrl}
              muted={muted}
              zoom={zoom}
              followAlong={follow}
              onsalsa-details={(e: CustomEvent<DesktopDetails>) => setDetails(e.detail)}
              {...screen}
            />
          )}
          {(state === 'idle' || state === 'connecting' || state === 'prompt') && <Starting name={tabTitle(tab)} status={state} />}
          {state === 'reconnecting' && !waitingSignIn && (
            <p class="session-reconnecting" data-testid="app-session-reconnecting" aria-hidden="true">
              <span class="session-spinner" />
              {t('session.status.reconnecting')}
            </p>
          )}
          {ended ? (
            <div class="session-ended" data-testid="app-session-ended">
              {run !== null && runEnd !== null ? (
                <div class="session-ended-card" data-run={run.id}>
                  <p class="session-ended-title" data-testid="app-session-ended-title">
                    {t(runEnd, { target: runTarget })}
                  </p>
                  {run.summary !== null && run.summary !== '' && (
                    <RunWords label={t(run.state === 'done' ? 'runs.said' : 'session.ended.run.why')} text={run.summary} testId="app-session-ended-said" />
                  )}
                  <a
                    ref={steps}
                    class="ds-button primary"
                    href={stepsHref(run, runTarget)}
                    aria-label={t('session.ended.run.steps.label', { target: runTarget })}
                    data-testid="app-session-steps"
                  >
                    {t('session.ended.run.steps')}
                  </a>
                </div>
              ) : (
                <div class="session-ended-card">
                  <p class="session-ended-title" data-testid="app-session-ended-title">
                    {/* A join that never learnt its session's name (a link to one that is gone) has none to say. */}
                    {tab.kind === 'join' && tab.joined === undefined
                      ? t(state === 'error' ? 'session.ended.failed.unnamed' : 'session.ended.closed.unnamed')
                      : t(state === 'error' ? 'session.ended.failed' : 'session.ended.closed', { name: tabTitle(tab) })}
                  </p>
                  {exitLine !== null && <p data-testid="app-session-exit">{exitLine}</p>}
                  {errorLine}
                  {state === 'error' && !reopens(error) ? (
                    // A Reopen would only clear the
                    // screen and fail again, so the person goes back to their targets.
                    <a ref={backToTargets} class="ds-button primary" href={href({ view: 'home', q: '' })} data-testid="app-session-targets">
                      {t('session.ended.targets')}
                    </a>
                  ) : (
                    <>
                      {taker !== null && (
                        <a class="ds-button primary" href={href({ view: 'join', session: taker.id, kind: taker.kind })} data-testid="app-session-watch-agent">
                          {t('session.ended.watch')}
                        </a>
                      )}
                      <Button variant={taker === null ? 'primary' : 'secondary'} icon={rotateCw} testId="app-session-reconnect" buttonRef={reopen} onClick={start}>
                        {t('session.reconnect')}
                      </Button>
                      {tab.kind === 'join' && reads && lease === null && (
                        <a class="ds-button" href={href({ view: 'live' })} data-testid="app-session-live">
                          {t('nav.live')}
                        </a>
                      )}
                    </>
                  )}
                </div>
              )}
            </div>
          ) : (
            <div class="session-float">
              {errorLine}
              {waitingSignIn && (
                <p role="alert" data-testid="app-session-signed-out" class="ds-error session-error">
                  {t('session.signed-out')}{' '}
                  <a href={href({ view: 'sign-in', returnTo: null, loginError: null })} target="_blank" rel="noopener" data-testid="app-session-sign-in">
                    {t('session.signed-out.sign-in')}
                  </a>
                </p>
              )}
            </div>
          )}
          <div class="session-tip" role="status">
            {tip && (
              <div class="ds-toast" data-testid="app-session-tip">
                <span class="ds-toast-text">{hint}</span>
                <Button variant="quiet" size="small" icon={x} iconOnly label={t('toast.dismiss')} testId="app-session-tip-dismiss" onClick={() => setTip(false)} />
              </div>
            )}
            {handTip && byHand && (
              <div class="ds-toast" data-testid="app-session-hand-tip">
                <span class="ds-toast-text">{t('lease.hand.hint')}</span>
                <Button variant="quiet" size="small" icon={x} iconOnly label={t('toast.dismiss')} testId="app-session-hand-tip-dismiss" onClick={() => setHandTip(false)} />
              </div>
            )}
          </div>
          <Details id={`${id}-details`} shown={showDetails} status={status} kind={kind} details={details} onHide={hideDetails} />
          {dragging && own && (
            <p class="session-drop" data-testid="app-session-drop" data-off={dropsTo === null ? 'true' : undefined} aria-hidden="true">
              {dropsTo === null
                ? t(!open || hub?.allows('upload') === true ? 'files.drop.not-now' : 'files.drop.off', { target: tab.name })
                : dropsTo !== 'folder'
                  ? t(dropsTo === 'clipboard' ? 'files.drop.clipboard' : 'files.drop.other', { target: tab.name })
                  : files!.folder === ''
                    ? t('files.drop.home', { target: tab.name })
                    : t('files.drop.folder', { target: tab.name, folder: files!.folder })}
            </p>
          )}
          {hub !== null && <FilesCards hub={hub} acts={acts} shown={visible && !filesOpen} />}
        </div>
      </div>
      <Toasts
        label={t('session.toasts')}
        toasts={toasts}
        onDismiss={(dismissed) => setToasts((list) => list.filter((each) => each.id !== dismissed))}
        testId="app-toasts"
        toastTestId="app-toast"
        actionTestId="app-toast-action"
        dismissTestId="app-toast-dismiss"
      />
      {kind === 'terminal' && (
        <Skipped id={id} shown={visible ? skipped : null} onClose={() => setSkipped(null)} returnFocus={() => element.current} />
      )}
      {askable && ownDesktop !== null && (
        <AskDialog
          open={asking && visible}
          session={ownDesktop}
          element={element}
          onAsked={(run) => {
            setAsking(false);
            setAgentRun(run);
            setAgentShown(true);
            setAgentFocus((n) => n + 1);
          }}
          onClose={() => {
            setAsking(false);
            back();
          }}
          returnFocus={() => element.current}
        />
      )}
      {kind === 'desktop' && (
        <TeachDialog
          shown={visible ? taught : null}
          onClose={() => {
            setTaught(null);
            back();
          }}
          returnFocus={() => element.current}
        />
      )}
      <Dialog
        id={`${id}-prompt`}
        open={prompt !== null && visible}
        title={t('session.prompt.title', { name: tabTitle(tab) })}
        message={
          prompt !== null && (prompt.name !== null || prompt.instruction !== null) ? (
            <>
              {prompt.name !== null && <p data-testid="app-prompt-name">{prompt.name}</p>}
              {prompt.instruction !== null && (
                <p class="session-prompt-instruction" data-testid="app-prompt-instruction">
                  {prompt.instruction}
                </p>
              )}
            </>
          ) : undefined
        }
        onClose={close}
        initialFocus={firstField}
        testId="app-prompt-dialog"
        titleTestId="app-prompt-title"
        buttons={
          <>
            <Button variant="primary" testId="app-prompt-submit" onClick={submit}>
              {t('session.prompt.submit')}
            </Button>
            <Button testId="app-prompt-cancel" onClick={close}>
              {t('session.prompt.cancel')}
            </Button>
          </>
        }
      >
        {prompt?.prompts.map((p, i) => (
          <div class="ds-field" key={`${prompt.round}-${i}`}>
            <label for={`${id}-prompt-${i}`}>{p.text}</label>
            <input
              id={`${id}-prompt-${i}`}
              ref={i === 0 ? firstField : null}
              type={(p.echo ? 'text' : 'password') as 'text'}
              autocomplete="off"
              autocapitalize="off"
              spellcheck={false}
              value={answers[i] ?? ''}
              data-testid={`app-prompt-input-${i}`}
              onInput={(e) => {
                const value = (e.currentTarget as HTMLInputElement).value;
                setAnswers((list) => {
                  const next = [...list];
                  next[i] = value;
                  return next;
                });
              }}
              onKeyDown={(e) => {
                if (e.key !== 'Enter') return;
                e.preventDefault();
                if (i + 1 < prompt.prompts.length) document.getElementById(`${id}-prompt-${i + 1}`)?.focus();
                else submit();
              }}
            />
          </div>
        ))}
      </Dialog>
    </>
  );
}

/** A signal's name as people know it: `SIGTERM` for SSH's `TERM`. */
function signalName(signal: string): string {
  return signal.startsWith('SIG') ? signal : `SIG${signal}`;
}

/** How the shell ended, in words, or null while it hasn't (or the session doesn't say). */
function exitWords(status: StatusDetail | null): string | null {
  if (status?.exitSignal != null) return t('session.exit.signal', { signal: signalName(status.exitSignal) });
  if (status?.exitStatus != null) return t('session.exit.status', { status: status.exitStatus });
  return null;
}

/** The details panel: the session, the role, the transport and its path; a terminal's exit; a
 * desktop's egress, display, keyboard and sound. */
function Details({ id, shown, status, kind, details, onHide }: {
  readonly id: string;
  readonly shown: boolean;
  readonly status: StatusDetail | null;
  readonly kind: SessionKind;
  readonly details: DesktopDetails | null;
  readonly onHide: () => void;
}) {
  const none = t('session.details.none');
  const rows: [string, string, string][] = [
    ['session', t('session.details.session'), status?.session ?? none],
    ['role', t('session.details.role'), status?.role == null ? none : t(`session.details.role.${status.role}`)],
    ['transport', t('session.details.transport'), status?.transport == null ? none : t(`session.details.transport.${status.transport}`)],
  ];
  // Only where the ticket named the session's server's own address.
  if (status?.path != null) rows.push(['path', t('session.details.path'), t(`session.details.path.${status.path}`)]);
  if (kind === 'terminal') {
    rows.push([
      'exit',
      t('session.details.exit'),
      status?.exitSignal != null
        ? signalName(status.exitSignal)
        : status?.exitStatus != null
          ? t('session.details.exit.status', { status: status.exitStatus })
          : none,
    ]);
  }
  if (kind === 'desktop') {
    const egress = details?.egress == null ? none : t(`session.details.egress.${details.egress}`);
    const display = details?.display ?? null;
    const keyboard = details?.keyboard ?? null;
    rows.push(
      ['egress', t('session.details.egress'), details?.still == null || details.egress == null ? egress : t(`session.details.still.${details.still}`, { egress })],
      [
        'display',
        t('session.details.display'),
        display === null
          ? none
          : display.scale > 100
            ? t('session.details.display.scaled', { width: display.width, height: display.height, scale: display.scale })
            : t('session.details.display.size', { width: display.width, height: display.height }),
      ],
      [
        'keyboard',
        t('session.details.keyboard'),
        keyboard === null
          ? none
          : keyboard.mode === 'translated'
            ? t('session.details.keyboard.translated')
            : keyboard.layout === null
              ? t('session.details.keyboard.physical')
              : t('session.details.keyboard.physical-layout', { layout: t(`prefs.layout.${keyboard.layout}`) }),
      ],
      ['sound', t('session.details.sound'), t(`session.details.sound.${details?.sound ?? 'none'}`)],
    );
  }
  // Over the screen's corner, with a button that hides it again (as the menu's Details does).
  return (
    <div class="session-details" hidden={!shown}>
      <dl id={id} data-testid="app-session-details-panel" aria-label={t('session.details.label')}>
        {rows.map(([key, term, value]) => (
          <div key={key}>
            <dt>{term}</dt>
            <dd data-testid={`app-details-${key}`}>{value}</dd>
          </div>
        ))}
      </dl>
      <Button variant="quiet" size="small" icon={x} iconOnly label={t('session.details.hide')} testId="app-session-details-hide" onClick={onHide} />
    </div>
  );
}

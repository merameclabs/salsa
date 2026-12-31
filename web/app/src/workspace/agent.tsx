// The agent panel (Agents in the app), beside a target's session in the workspace: a person gives an
// agent a task on this target, on an LLM provider they may use, and follows it. The panel is
// @salsa/elements' `<salsa-agent>`, the one an embedder gets:
// the task and the provider, the run's state, the steps as a conversation, a held action's card with
// Confirm and Decline, Stop, Wake, the lease's Pause, Take over and Hand back, the message box, the
// link that watches its session, the focus after each of them and the steps' own scrolling are the
// element's (the element's source, its agent.ts, says each). What the app adds:
//
// - **Its source:** the API's `provider_list`, `run_create`, `run_events`, `run_stop`,
//   `run_decide`, `run_message`, `run_wake`, `agent_session_lease` and `speech_transcribe` (the
//   task's and the message box's microphones, while `provider_list` says the person may speak), with each refusal in the
//   app's words: a field's on the field, one that is no field's (the most runs one person may have
//   going) as the server's sentence, a run that is gone (no run of the person's has its id) as
//   `agent.gone`, which shows the task box again. A read that fails otherwise is tried again.
// - **From a skill**: the source's `skills` is the
//   API's `skill_list`, so the task box offers Skill (the person's skills that work on this
//   target) and the chosen one's inputs, as the Runs view's Start a run does and in its words. A
//   refusal of the skill is the source's on `skill`, and of its inputs on each by name (one over
//   the server's most characters before it is sent); the element reads the skills again and shows
//   the skill as it is now.
// - **Which run it shows:** the newest of the person's runs on its target among those what waits
//   has (every one going, and the newest 50 that ended: `readNow`), so a run goes on when its tab
//   closes, and a tab opened again finds it; a run's Reply or Steps names its
//   run (`&run=`), which the panel shows instead, since a run that sleeps for days needn't be its
//   target's newest.
// - **Watch and Take over** go to the session's own tab in the workspace: Take over selects or
//   opens it, and it takes over once it watches (a take-over names a watching slot, and the panel
//   isn't one).
// - **A run over several targets** (started in the Runs view): each of its
//   targets' tabs shows it, and **Also on** (the element's slot `details`) links the run's other
//   targets' tabs, with a Watch for each while there is something to watch there.
// - **Its place:** the panel is as tall as the session beside it, whatever its steps, and the
//   session is never resized by what the agent does. Hidden, it keeps following its run.
// - **The keyboard:** the session keeps Tab, so the panel comes before it in the page's order,
//   after the toolbar (the escape chord lands there). Opening it from its button puts the focus in
//   it: on the task, or on its heading when a run is there. A run's Reply and Steps in the Inbox
//   and the Runs view (`?focus=agent`, agent-focus.ts) show the panel and, once its run is read,
//   put the focus on the reply box while the run asks, else on the steps: never in the session,
//   where a reply typed would go to the host.
// - **Read aloud** (read-aloud.ts): a toggle in the head (the
//   element's slot `actions`) whose voice says, while the panel is shown, what its run says and
//   asks of the person as it comes (agent-aloud.ts): not what the run did before the panel followed
//   it, unless the panel started it. Stop silences it.
// - **Talk** (@salsa/client's `listen`): a toggle beside Read aloud,
//   while the person may speak. On, the microphone stays open and each utterance, found in the
//   browser, is transcribed and sent as the person's words (the element's `send`: a message to the
//   run, or the task when no run goes on), and Read aloud is on; nothing is heard while the voice
//   speaks. "Stop" or "pause" alone pauses the run's session (the lease's pause). It says
//   "Listening" in the head and the tab's title (talking.ts), and turns off on Escape, when the
//   panel is hidden, when the tab is hidden for a minute, after 3 minutes of silence (said in the
//   head), and when another panel's Talk turns on.
// - **The providers and the skills** are read again each time the panel is shown (its button, or
//   its tab coming back), and at New task (the element's own): an admin may have set a provider up
//   or removed one since, and the person may have written a skill.

import type { Run } from '@salsa/api';
import type { AgentEvent, AgentMessages, AgentRun, AgentSource, AgentWatch, SalsaAgentElement } from '@salsa/elements';
import { useEffect, useMemo, useRef, useState } from 'preact/hooks';

import { api, fieldErrors, isCode, messageOf, notFound } from '../api.ts';
import { readNow, refresh as refreshWaiting } from '../confirms/waiting.ts';
import { Icon } from '../ds/icon.tsx';
import { mic, volume2 } from '../ds/icons.ts';
import { codeText, has, t } from '../messages/index.ts';
import { go, onNavigate } from '../navigate.ts';
import { href } from '../routes.ts';
import { onReadAloud, readAloud, readingRun, say, setReadAloud, silence, voice } from '../read-aloud.ts';
import { sessionClient } from '../views/chunk.tsx';
import { aloudOf } from './agent-aloud.ts';
import { othersOf } from './agent-others.ts';
import { Button } from '../ds/button.tsx';
import { Once } from '../runs/once.ts';
import { improveAfter } from '../skills/handoff.ts';
import { LIMITS, lengthOf } from '../skills/model.ts';
import { speechWords, transcribe } from '../speech.ts';
import { pauses, startTalk } from '../talking.ts';
import { ENDED, runFor, runWords, sentence, stateKey, stateParams, tooLong } from './agent-model.ts';
import { askTakeOver, forgetTakeOver, requestKey } from './lease.ts';

/** How long one events request waits for a new event. */
export const EVENTS_WAIT_MS = 20_000;

export interface AgentPanelProps {
  /** The panel's ids' prefix. */
  readonly id: string;
  readonly target: string;
  /** Whether it is shown: hidden, it keeps following its run. */
  readonly shown: boolean;
  /** How many times its button opened it: each time, the focus moves into it. */
  readonly opened: number;
  /** How many times a run's Reply or Steps asked for its focus (`?focus=agent`): each time, once
   * its run (`focusRun`, else the target's newest) is read, the focus moves to the reply box while the run asks, else to
   * the steps (or the task box when no run is there). */
  readonly focusAsked: number;
  /** The run the newest such request named (`&run=`): the panel shows it, read again at each
   * request, rather than the target's newest run. `null`: the newest. */
  readonly focusRun: string | null;
  /** Says that the focus asked for is in the panel (or won't be: the panel is hidden). */
  readonly onFocused: () => void;
  /** Says when a run is there, so the tab can show the panel. */
  readonly onRun: (run: AgentRun | null) => void;
}

/** The element's words, the app's. */
function words(): AgentMessages {
  return {
    title: t('agent.title'),
    noProvider: t('agent.no-provider'),
    task: (target) => t('agent.task', { target }),
    taskHelp: t('agent.task.help'),
    taskRequired: t('agent.task.required'),
    provider: t('agent.provider'),
    providerChoice: (name, model) => t('agent.provider.choice', { name, model }),
    start: t('agent.start'),
    // The Runs view's words for a run from a skill (runs/new-run.tsx).
    skill: t('runs.new.skill'),
    skillNone: t('runs.new.skill.none'),
    skillChoice: (name, description) => [name, description].join(': '),
    skillHelp: t('runs.new.skill.help'),
    taskMore: t('runs.new.task.more'),
    inputRequired: (name) => t('runs.new.input.required', { name }),
    skillGone: (name) => t('runs.new.skill.gone', { name }),
    skillNotOn: (name, target) => t('runs.new.skill.not-on', { name, target }),
    skillChanged: (name, version) => t('runs.new.skill.changed', { name, version }),
    run: (task, provider, model) => t('agent.run', { task, provider, model }),
    meta: (provider, target) => t('agent.meta', { provider, target }),
    pill: (state) => {
      const key = `agent.pill.${state}`;
      return has(key) ? t(key) : state;
    },
    tokens: (tokens, budget) => t('agent.tokens', { tokens, budget }),
    stop: t('agent.stop'),
    again: t('agent.again'),
    steps: t('agent.steps'),
    stepsHelp: t('agent.steps.help'),
    confirm: t('agent.confirm'),
    approver: t('agent.approver'),
    decline: t('agent.decline'),
    heldWhat: (what, target) => (target === '' ? what : t('agent.held.what', { what, target })),
    heldTitle: t('agent.held.title'),
    heldHelp: t('agent.held.help'),
    lapsed: t('agent.held.lapsed'),
    askAgain: t('agent.held.ask-again'),
    heldCut: t('agent.held.cut'),
    details: t('agent.held.details'),
    // The element's run is the API's, as the app's source read it.
    state: (_state, run) => t(stateKey(run as unknown as Run), stateParams(run as unknown as Run)),
    step: (kind) => {
      const key = `agent.step.${kind}`;
      return has(key) ? t(key) : `${kind}:`;
    },
    failure: (code) => (code === '' ? t('agent.failure.none') : codeText('agent.failure', code)),
    trouble: (message, seconds) => t('agent.trouble', { message, seconds }),
    wake: t('agent.wake'),
    watch: t('agent.watch'),
    moment: (time) => t('agent.moment', { time }),
    leaseLabel: t('lease.label'),
    pause: t('agent.pause'),
    takeOver: t('lease.take-over'),
    handBack: t('lease.hand-back'),
    resume: t('agent.resume'),
    held: (lease, kind) => t(lease === 'paused' ? 'agent.lease.paused' : lease === 'asks' ? 'agent.lease.asks' : kind === 'terminal' ? 'agent.lease.person.terminal' : 'agent.lease.person'),
    request: (kind) => t(requestKey(kind)),
    requestWords: t('lease.request.words'),
    message: t('agent.message'),
    reply: t('agent.message.reply'),
    messageHelp: t('agent.message.help'),
    messageRequired: t('agent.message.required'),
    send: t('agent.message.send'),
    sending: t('agent.message.sending'),
    speech: speechWords(),
  };
}

// The element draws as it is made, before any prop is set, with its default words, which the
// app's build leaves out (vite.app.config.ts: they are an empty object there). So the app's words
// are its defaults, set as the first panel draws, before its element is made (it sets no
// `messages`): the client isn't there yet as this module loads (workspace/client.ts).
let worded = false;

/** Gives the element the app's words, before the first is made. */
export function wordAgent(): void {
  if (!worded) Object.assign(sessionClient.value!.AGENT_MESSAGES, words());
  worded = true;
}

/** Where the workspace watches `watch`: the session's own tab. */
function watchHref(watch: { readonly id: string; readonly kind: 'desktop' | 'terminal' }): string {
  return href({ view: 'join', session: watch.id, kind: watch.kind });
}

/** Selects or opens the run's session's tab, which takes over once it watches. A tab that opens
 * takes the request as it first renders; if none did (the workspace was full), the request goes
 * at the next navigation, so that no later tab takes over when it was only asked to watch. */
function takeOver(watch: AgentWatch): void {
  go(watchHref(watch));
  if (askTakeOver(watch.session)) return;
  const off = onNavigate(() => {
    off();
    forgetTakeOver(watch.session);
  });
}

export function AgentPanel({ id, target, shown, opened, focusAsked, focusRun, onFocused, onRun }: AgentPanelProps) {
  wordAgent();
  const element = useRef<SalsaAgentElement>(null);
  // The run and its events as the element last read them: what Also on is drawn from.
  const [run, setRun] = useState<AgentRun | null>(null);
  const [events, setEvents] = useState<readonly AgentEvent[]>([]);
  // Whether the run the panel was last asked to show has been read, found or not.
  const [read, setRead] = useState(false);
  // The run the element was asked to follow and hasn't read yet, and the request (`focusAsked`) it
  // was asked at.
  const awaited = useRef<{ readonly id: string; readonly asked: number } | null>(null);
  // A run's Reply or Steps asked for the focus, which goes once the run is read.
  const focusReply = useRef(false);
  // The request (`focusAsked`) whose run the last read was of: the focus waits for the read of
  // its own run, not the one shown before (which may be gone by the time the new one is read).
  const readFor = useRef(0);
  // Read aloud: whether it is on, the run started in this panel (all of whose words come after),
  // and the run whose events the panel has had a read of (its first read is what it did before).
  const [aloud, setAloud] = useState(readAloud);
  const started = useRef<string | null>(null);
  const heard = useRef<string | null>(null);
  // Talk: whether the person may speak (the providers' `speech`), whether it listens, what it
  // last said in the head (why it turned off, a pause, a trouble), and how it ends.
  const [speech, setSpeech] = useState(false);
  const [talk, setTalk] = useState(false);
  const [talkNote, setTalkNote] = useState('');
  const talkEnd = useRef<(() => void) | null>(null);

  // Made once: the element reads its providers and its run again with a new source.
  const source = useMemo<AgentSource>(() => {
    // Start pressed again after no answer is the run that the first one began.
    const once = new Once();
    /** A refusal in the app's words, and the sign-in when it says the browser is signed out. */
    const refuse = (e: unknown, more: { readonly retryable?: boolean } = {}): never => {
      throw Object.assign(new Error(messageOf(e)), more);
    };
    /** The server's own reason (`you have 16 runs going…`), when a refusal that is no field's has one. */
    const reason = (e: unknown): never => {
      if (isCode(e, 400) && e.detail.trim() !== '') throw new Error(sentence(e.detail));
      return refuse(e);
    };
    return {
      providers: () =>
        api.providerList().then((list) => {
          setSpeech(list.speech === true);
          return list;
        }, refuse),
      skills: () => api.skillList().catch(refuse),
      start: (request) => {
        const long = tooLong(request.task);
        if (long !== null) return Promise.reject(Object.assign(new Error(t('agent.text.long', long)), { field: 'task' }));
        // An input over the server's limit is said here, with the limit, as the Runs view says it.
        const inputs = Object.fromEntries(
          Object.entries(request.inputs ?? {}).flatMap(([name, value]) => (lengthOf(value) > LIMITS.input ? [[name, t('runs.new.input.long', { name, count: lengthOf(value) })]] : [])),
        );
        if (Object.keys(inputs).length > 0) return Promise.reject(Object.assign(new Error(Object.values(inputs).join(' ')), { inputs }));
        // From a skill, the task may be no words: the run's task is then the skill's description.
        return once.start(request, (keyed) => api.runCreate(keyed)).then((made) => {
          started.current = made.id;
          return made;
        }, (e: unknown) => {
          const fields = fieldErrors(e);
          // Each input's own refusal, by its name (`/inputs/NAME`): the element says each on its input.
          const wrong = fields.filter((f) => f.name.startsWith('/inputs/')).map((f) => [f.name.slice('/inputs/'.length), sentence(f.detail)] as const);
          if (wrong.length > 0) throw Object.assign(new Error(wrong.map((w) => w.join(': ')).join(' ')), { inputs: Object.fromEntries(wrong) });
          const at = fields.find((f) => ['/task', '/provider', '/target', '/skill', '/inputs'].includes(f.name));
          if (at !== undefined) throw Object.assign(new Error(sentence(at.detail)), { field: at.name === '/provider' ? 'provider' : at.name === '/skill' || at.name === '/inputs' ? 'skill' : 'task' });
          if (isCode(e, 413)) throw Object.assign(new Error(t('agent.text.large')), { field: 'task' });
          return reason(e);
        });
      },
      events: (id, after) =>
        api.runEvents(id, after === null ? { wait_ms: EVENTS_WAIT_MS } : { after, wait_ms: EVENTS_WAIT_MS }).then(
          (page) => {
            // A run of another target's (a link written by hand) isn't this panel's to show.
            if (!page.run.targets.includes(target)) throw new Error(t('agent.gone'));
            return page;
          },
          (e: unknown) => {
            // The run is gone (the server forgot it): the task box again, and why.
            if (notFound(e)) throw new Error(t('agent.gone'));
            // Any other failed read (the server restarting, the network) is tried again.
            return refuse(e, { retryable: true });
          },
        ),
      stop: (id) => {
        // Stopped, it says nothing more.
        silence();
        return api.runStop(id).catch(refuse);
      },
      decide: (id, approval, decision) =>
        api.runDecide(id, approval, { decision }).then(() => {
          // The banner's Inbox counts it no more, now rather than at its next read.
          refreshWaiting();
        }, refuse),
      confirmation: (id, approval) => api.runConfirmation(id, approval).then((held) => held.text),
      message: (id, text) => {
        const long = tooLong(text);
        if (long !== null) return Promise.reject(new Error(t('agent.text.long', long)));
        return api.runMessage(id, { text }).then((said) => {
          // A reply answers what waited: the banner's Runs and Inbox follow at once.
          refreshWaiting();
          return said;
        }).catch((e: unknown) => {
          const at = fieldErrors(e).find((f) => f.name === '/text');
          if (at !== undefined) throw new Error(sentence(at.detail));
          if (isCode(e, 412)) throw new Error(t('agent.message.ended'));
          if (isCode(e, 413)) throw new Error(t('agent.text.large'));
          return reason(e);
        });
      },
      askAgain: (id) => api.runAskAgain(id).then(() => refreshWaiting(), refuse),
      wake: (id) =>
        api.runWake(id).catch((e: unknown) => {
          // It woke meanwhile (the change came, or a message): its events say so.
          if (!isCode(e, 412)) refuse(e);
        }),
      lease: (session, op) => api.agentSessionLease(session, { op }).catch(refuse),
      transcribe,
    };
  }, []);

  /** Has the element follow run `runId`, asked at request `asked`; the read is done once the
   * element has read it (its `salsa-run`), or at once when it shows that run already. */
  const follow = (runId: string, asked: number) => {
    const el = element.current;
    if (el === null) return;
    if (el.current?.id === runId) {
      awaited.current = null;
      readFor.current = asked;
      setRead(true);
      return;
    }
    awaited.current = { id: runId, asked };
    el.run = runId;
  };

  // This target's newest run, or the run a Reply or Steps named: read again at each such request,
  // since the panel may show another run meanwhile (one started in it).
  useEffect(() => {
    let live = true;
    setRead(false);
    awaited.current = null;
    if (focusRun !== null) {
      // A run the server no longer has is said by the read of its events (`agent.gone`).
      follow(focusRun, focusAsked);
      return undefined;
    }
    const done = () => {
      readFor.current = focusAsked;
      setRead(true);
    };
    // The person's runs as what waits has them now (every one going, and the newest 50 that
    // ended): no list of the panel's own, whose 200 runs took 12 s on a slow link as the desktop
    // beside it opened. A failed read says why elsewhere (the banner); with no run, the task box.
    readNow().then((w) => {
      if (!live) return;
      const found = w.state === 'ready' ? runFor(w.runs, target) : null;
      if (found === null) done();
      else follow(found.id, focusAsked);
    });
    return () => {
      live = false;
    };
  }, [target, focusRun, focusRun === null ? 0 : focusAsked]);

  // The providers and the skills are read again each time the panel is shown (its button, or its
  // tab coming back), since an admin may have set a provider up or removed one meanwhile, and the
  // person may have written a skill or removed one.
  const first = useRef(true);
  useEffect(() => {
    // The element read them as it came.
    if (first.current) first.current = false;
    else if (shown) {
      element.current?.refreshProviders();
      element.current?.refreshSkills();
    }
  }, [shown]);

  // Opened from its button: the focus moves into the panel.
  useEffect(() => {
    if (opened === 0 || !shown) return;
    element.current?.focus();
  }, [opened]);

  // A run's Reply or Steps: the focus goes once the run is read.
  useEffect(() => {
    if (focusAsked > 0) focusReply.current = true;
  }, [focusAsked]);

  // After every render: the focus a run's Reply or Steps asked for, once the run is read.
  useEffect(() => {
    if (!focusReply.current || !read || (focusRun !== null && readFor.current !== focusAsked)) return;
    focusReply.current = false;
    if (shown) element.current?.focusRun();
    onFocused();
  });

  useEffect(() => {
    const off = onReadAloud(setAloud);
    return () => void off();
  }, []);

  // A shown panel reads its run's words: the announcer of runs that need the person leaves it out.
  useEffect(() => (shown && run !== null ? readingRun(run.id) : undefined), [shown, run?.id]);

  /** Talk off: the microphone let go, and `why` said when it turned off by itself. */
  const stopTalk = (why = '') => {
    talkEnd.current?.();
    talkEnd.current = null;
    setTalk(false);
    setTalkNote(why);
  };

  /** Talk on: each utterance's words sent as the person's, or a pause; and Read aloud on. */
  const talkOn = () => {
    setReadAloud(true);
    const ear = sessionClient.value!.listen({
      transcribe,
      heard: (words) => {
        const el = element.current;
        if (el === null) return;
        setTalkNote('');
        if (!pauses(words)) return el.send(words);
        const session = el.watch?.session;
        if (session === undefined) return setTalkNote(t('talk.no-pause'));
        api.agentSessionLease(session, { op: 'pause' }).then(
          () => setTalkNote(t('talk.paused')),
          (e: unknown) => setTalkNote(messageOf(e)),
        );
      },
      speaking: () => voice()?.speaking === true,
      trouble: setTalkNote,
      stopped: (why) => stopTalk(why === 'silent' ? t('talk.silent') : t('speech.denied')),
    });
    const alone = startTalk(() => stopTalk());
    const escape = (e: KeyboardEvent) => {
      if (e.key === 'Escape') stopTalk();
    };
    let away: ReturnType<typeof setTimeout> | undefined;
    const seen = () => {
      clearTimeout(away);
      if (document.hidden) away = setTimeout(() => stopTalk(t('talk.hidden')), 60_000);
    };
    addEventListener('keydown', escape, true);
    document.addEventListener('visibilitychange', seen);
    talkEnd.current = () => {
      ear.end();
      alone();
      clearTimeout(away);
      removeEventListener('keydown', escape, true);
      document.removeEventListener('visibilitychange', seen);
    };
    setTalk(true);
    setTalkNote('');
  };

  // Hidden, or gone, the panel listens no more.
  useEffect(() => {
    if (!shown && talkEnd.current !== null) stopTalk();
  }, [shown]);
  useEffect(() => () => talkEnd.current?.(), []);

  /** Says what came of the run, while Read aloud is on and the panel is shown: of its first read,
   * only when the panel started it (the rest is what it did before the panel followed it). */
  const hear = (now: AgentRun, fresh: readonly AgentEvent[]) => {
    const first = heard.current !== now.id;
    heard.current = now.id;
    if ((first && started.current !== now.id) || !shown || !readAloud()) return;
    for (const line of aloudOf(element.current?.events ?? fresh, fresh, now.waiting)) say(line);
  };

  /** The element read its run, or has none: the tab shows the panel for a run, and Also on is
   * drawn from it. */
  const onRead = (now: AgentRun | null) => {
    const el = element.current;
    setRun(now);
    setEvents(el === null ? [] : el.events);
    const waited = awaited.current;
    if (waited !== null && (now === null || now.id === waited.id)) {
      awaited.current = null;
      readFor.current = waited.asked;
      setRead(true);
    }
  };

  // An ended run that its person put right: its skill can learn that, while it is as the run had it
  // and theirs to change. A failed read offers nothing here; the run's row in Runs still does.
  const done = run as Run | null;
  const lesson = shown && done?.skill?.corrected === true ? done.id : null;
  const [learns, setLearns] = useState<string | null>(null);
  useEffect(() => {
    if (lesson === null) return;
    const had = done!.skill!;
    api.skillList().then(
      ({ items }) => items.some((s) => s.name === had.name && s.editable && s.version === had.version) && setLearns(lesson),
      () => undefined,
    );
  }, [lesson]);

  return (
    <aside class="agent-panel" id={`${id}-agent`} hidden={!shown} aria-label={t('agent.title')} data-testid="app-agent-panel">
      <salsa-agent
        ref={element}
        target={target}
        source={source}
        link={watchHref}
        takeOver={takeOver}
        onsalsa-run={(e) => {
          onRead(e.detail.run);
          onRun(e.detail.run);
          // Its run changed state: the banner's counts follow at once, not a poll later.
          refreshWaiting();
        }}
        onsalsa-events={(e) => {
          onRead(e.detail.run);
          hear(e.detail.run, e.detail.events);
        }}
      >
        {/* Read aloud, where the browser has a voice: a toggle, the person's, which every panel follows. */}
        {voice() !== null && (
          <button
            type="button"
            slot="actions"
            class="ds-button icon small agent-aloud"
            aria-pressed={aloud ? 'true' : 'false'}
            title={t('agent.aloud')}
            data-testid="app-agent-aloud"
            onClick={() => setReadAloud(!aloud)}
          >
            <Icon icon={volume2} />
            <span class="visually-hidden">{t('agent.aloud')}</span>
          </button>
        )}
        {/* Talk, where the person may speak and the browser records: a toggle, and what it says. */}
        {speech && typeof MediaRecorder !== 'undefined' && (
          <>
            <button
              type="button"
              slot="actions"
              class="ds-button icon small"
              aria-pressed={talk ? 'true' : 'false'}
              data-state={talk ? 'listening' : 'idle'}
              title={t('talk.toggle')}
              data-testid="app-agent-talk"
              onClick={() => (talk ? stopTalk() : talkOn())}
            >
              <Icon icon={mic} />
              <span class="visually-hidden">{t('talk.toggle')}</span>
            </button>
            <span slot="actions" role="status" class="agent-talk" data-testid="app-agent-talk-state">
              {[talk && t('talk.on'), talkNote].filter(Boolean).join('. ')}
            </span>
          </>
        )}
        {/* A run on a terminal acts in a session of its own: the terminal beside the panel is the
            person's, and stays as it is. */}
        {run !== null && !(ENDED as readonly string[]).includes(run.state) && events.some((e) => e.kind === 'session' && e.detail['desktop'] !== true) && (
          <p slot="details" class="agent-others" data-testid="app-agent-own-session">
            {t('agent.own-session')}
          </p>
        )}
        {/* A run over several targets: its other sessions, each in its own target's tab (whose
            panel follows the same run), and watched there while it is open. */}
        {run !== null && (run.targets?.length ?? 0) > 1 && (
          <p slot="details" class="agent-others" data-testid="app-agent-others">
            {t('runs.new.also')}:
            {othersOf(run, events, target, sessionClient.value!.agentWatch).map((o, k) => (
              <span key={o.target} data-testid="app-agent-other" data-target={o.target}>
                {k === 0 ? ' ' : ', '}
                <a href={href({ view: 'session', target: o.target, focus: 'agent' })} data-testid="app-agent-other-open">
                  {o.target}
                </a>
                {o.watch !== null && (
                  <>
                    {' ('}
                    {/* Its words are the Runs view's link's, which its name starts with: what a
                        person reads is in what a screen reader says and a voice asks for. */}
                    <a href={watchHref(o.watch)} aria-label={t('runs.watch.label', runWords(run, o.target))} data-testid="app-agent-other-watch">
                      {t('runs.watch')}
                    </a>
                    {')'}
                  </>
                )}
              </span>
            ))}
          </p>
        )}
      </salsa-agent>
      {lesson && learns === lesson && (
        <div role="status" class="agent-learns" data-testid="app-agent-learns">
          <p>{t('runs.corrected', { name: done!.skill!.name })}</p>
          <Button testId="app-agent-improve" onClick={() => improveAfter(done!)}>
            {t('runs.improve')}
          </Button>
        </div>
      )}
    </aside>
  );
}

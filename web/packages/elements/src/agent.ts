// `<salsa-agent>`:
// the agent panel, for one target, which Salsa's app shows beside a target's
// session. A person gives an agent a task, on a provider when there is a choice, and oversees it as
// a conversation. Everything goes through the host's `source`, whose methods are its backend's
// `provider_list`, `run_create`, `run_events`, `run_stop` and `run_decide`, and, each only when the
// host gives it, `run_message`, `run_wake`, `agent_session_lease` and `skill_list`.
//
// - **The head**: the run's state in a word (a pill in the state's colour: at work, waiting for
//   the person, paused, theirs, how it ended), its provider and target, and at its end, always in
//   the same place, Stop (in the danger colour) until the run ends, then New task, which reads the
//   providers again; Wake is before it while the run sleeps. Who acts on its session is a row
//   under that, each by its name: Pause, Take over, and what gives the session back to the agent, the primary
//   action unless the agent asks for a person, when Take over is (Hand back from a person who
//   took over, Resume after a pause alone), and the link that watches the session. Under the head a
//   line says the tokens used once a run at work has a quarter of its budget left, or less (a
//   meter, for a screen reader always). The state's sentence is the
//   status a screen reader hears; it shows only where the pill doesn't say it all (a wait's what
//   and until when, a refusal).
// - **The steps are a conversation** (a list that is a log, so a screen reader hears each): the
//   task and the person's messages on the person's side, the agent's words as its messages, its
//   actions as compact rows with an icon for their kind, each opening to its whole words,
//   what came of them under them (but a bare `done`, which a screen reader alone hears; of an action that only looked, two lines until its
//   row is opened, so that what may have changed something stands out; an error as Salsa's sentence for its code, then the
//   server's words; a refusal someone decided on in a quiet tone; a decline once, as the
//   decision's step; a held action, once decided, by its row and the decision alone), and, while
//   the agent is at work, the word for it at their end, which moves. Its request for a person is a message that
//   stands out. The steps' list takes the keyboard as one stop: Enter moves from it to the newest
//   action, the arrow keys between actions, and Escape back.
// - **A held action** is a card at the foot of the steps, in the warning colour, which stays in
//   view while they scroll: "Your agent wants to", then what and where in plain words (the action
//   it was held at), that it doesn't run unless the person confirms, the held call as the policy saw it
//   in its details, and Confirm and Decline. It is in
//   the steps' list, so a screen reader hears it as it comes, and never taller than the list.
// - **An action nobody confirmed in time** (the run's `lapsed`) is a card in its place: the same
//   words for the action, that nobody answered and it hasn't run, and Ask again
//   (`source.askAgain`), which holds it anew, and Decline.
// - **One run at a time:** the task form is there only while no run is followed, so no second
//   run's steps mix with the first's. The run followed is the attribute `run`, which the element
//   sets when it starts one, so a host that keeps it (the `salsa-run` event) follows it again
//   after a reload, from its first event.
// - **A failed read** whose error is `retryable` (the backend restarting, a 5xx, a 429) is tried
//   again, after 1 s and then twice as long each time up to 10 s, and a line says why; any other
//   failure ends the follow, says why, and shows the task form again.
// - **A refused start** whose error names a `field` (`task`, `provider` or `skill`) is said on that
//   field, and one with `inputs` (a skill's inputs that are wrong, each by its name) on those
//   inputs; any other, in the status line. The focus goes to the first field that is wrong.
// - **From a skill** (`source.skills`): the task form
//   offers Skill, the skills that work on the element's target, and the chosen one's inputs, each
//   required; the task is then words added to it, and may be empty. The skills are read again
//   when one is chosen and when a start from one is refused, so the form shows the skill as it is
//   now: one that is gone, or no longer works on the target, is unchosen and Skill says why; one
//   that changed shows its inputs as they are now (what was typed kept), and the status says its
//   version. With no `skills`, or none on the target, there is no Skill.
// - **A message** (`source.message`): while the run goes on, a box under the steps, as in a chat,
//   sends the person's words, which the model reads at its next turn; while it asks (`asking`),
//   the box is the reply's. Enter sends; Shift+Enter starts a new line. What was sent shows at
//   once on the person's side, until the run's own step for it comes; when the send fails it is
//   back in the box, and the failure is said under it.
// - **A wait:** while the run sleeps, the status says what for, and Wake (`source.wake`) makes it
//   look now.
// - **The lease:** while a run with something to watch goes on, who acts on its session: Pause and
//   Hand back (`source.lease`), Take over (the host's `takeOver`, which shows the session and takes
//   it over there: a take-over names a watching element's slot, and the panel isn't one), and the
//   pill says while the agent waits for the hand-back.
// - **Speech** (`source.transcribe`): while the providers' list says
//   the person may speak (`speech`), a microphone beside the task and the message box records what
//   they say, and the words go into the box for them to read, edit and send (@salsa/client's
//   `microphone`). Why no words came is said on the box.
// - **Watch:** with `link`, a link to where the host shows the run's session, while there is one.
// - **When each was:** with `moment`, a step's time, a link to where the host shows that moment (its
//   session's recording).
// - **Its size:** the element is a column as tall as the host makes it; the task form scrolls in
//   its own box where that is too short for it, and its steps scroll in their
//   own list, which follows the newest step unless the person scrolled back, is at its end when a
//   confirmation comes, and again when the element is shown after being hidden.
// - **The focus:** `focus()` goes to the task, or to the heading when a run is there. Start, Stop,
//   Wake, Confirm, Decline, Pause and Hand back put it on the steps, since each removes the button
//   pressed; `focusRun()` puts it where the person acts on the run (the reply box while it asks,
//   else the steps). A piece that goes while it has the focus leaves it in the element.
// - **Its words** are `messages`; the model's are untrusted text, never markup: the Markdown models
//   write (emphasis, code, lists, headings, links) is drawn by markdown.ts, which makes every
//   element itself and puts each of the model's words in a text node.
// - **The slots:** `actions` goes before Stop, and `details` between the head and
//   the steps: a host's own controls and words for the run.

import { type Microphone, type MicrophoneWords, microphone, shown } from '@salsa/client';

// The words first: the bundler writes modules in the order they are imported, and in
// salsa-elements.js the agent's words then follow the confirmations', which are much like them
// (0.03 kB gzipped).
import { FAILURES } from './agent-words.ts';
import { markdown } from './markdown.ts';
import { type ActionKind, type AgentEvent, type AgentRun, type AgentSkill, type AgentStep, type AgentWatch, RUN_ENDED, agentSteps, asksOf, endOf, goesOn, heldOf, leaseOf, ofTarget, pillOf, sessionOf, skillsOn, toneOf, watchIn } from './agent-model.ts';
import * as icons from './icons.ts';
import { arrange, busy, callable, draw, failureText, h, isBusy, uiRoot } from './ui.ts';

const piece = (part: string) => ({ part, testid: `salsa-agent-${part}` });

export { type AgentEvent, type AgentRun, type AgentSkill, type AgentWatch, RUN_ENDED, agentWatch } from './agent-model.ts';

/** A read of a run's events, as the API's `run_events` answers. */
export interface AgentEvents {
  readonly run: AgentRun;
  readonly events: readonly AgentEvent[];
  /** The `after` of the next read. */
  readonly after: number;
}

/** A step's time, as its link says it, and the link: where the host shows that moment. */
export interface AgentMoment {
  readonly time: string;
  readonly href: string;
}

export interface AgentProvider {
  readonly name: string;
  readonly model: string;
}

/**
 * The host's agent source: its backend's run operations. A rejection's `message` is shown; one
 * whose `retryable` is true, from `events`, is tried again; one from `start` whose `field` is
 * `task`, `provider` or `skill` is shown on that field, and one with `inputs` (an object: a
 * skill's inputs that are wrong, by name, and what is wrong with each) on those inputs. The panel
 * offers what `message`, `wake`, `lease` and `skills` do only when the source has them.
 */
export interface AgentSource {
  /** The providers the person may use (`provider_list`), and whether they may say a task or a
   * message aloud (`speech`). */
  providers(signal: AbortSignal): Promise<{ readonly items: readonly AgentProvider[]; readonly speech?: boolean }>;
  /** Starts a run (`run_create`): from `skill` with its `inputs` filled in when the person chose
   * one, the `task` then their words added to it (`''` for none). */
  start(request: { readonly task: string; readonly target: string; readonly provider?: string; readonly skill?: string; readonly inputs?: Readonly<Record<string, string>> }): Promise<AgentRun>;
  /** The run's events after `after` (null: from the first), waiting for one a while (`run_events`). */
  events(run: string, after: number | null, signal: AbortSignal): Promise<AgentEvents>;
  /** Stops the run (`run_stop`). */
  stop(run: string): Promise<unknown>;
  /** Decides its held action (`run_decide`). */
  decide(run: string, approval: string, decision: 'confirm' | 'decline'): Promise<unknown>;
  /** All that a held action does, in words (`run_confirmation`'s `text`), asked for when its event is
   * `cut`: with it the card shows the whole and has Confirm. */
  confirmation?(run: string, approval: string): Promise<string>;
  /** Sends the person's words to the run (`run_message`): with it, the panel has its message box. */
  message?(run: string, text: string): Promise<unknown>;
  /** Holds anew the action nobody confirmed in time (`run_ask_again`): with it, the card of a
   * run's `lapsed` has Ask again. */
  askAgain?(run: string): Promise<unknown>;
  /** Wakes a sleeping run (`run_wake`): with it, the panel has Wake. */
  wake?(run: string): Promise<unknown>;
  /** Pauses the agent on its session, or hands the session back (`agent_session_lease`): with it,
   * the panel has Pause and Hand back. */
  lease?(session: string, op: 'pause' | 'hand_back'): Promise<unknown>;
  /** The skills the person may start a run from (`skill_list`): with it, the task form offers
   * those that work on the element's target, and the chosen one's inputs. */
  skills?(signal: AbortSignal): Promise<{ readonly items: readonly AgentSkill[] }>;
  /** A clip said aloud, as words (`speech_transcribe`): with it, while `providers` says `speech`,
   * the task and the message box have a microphone. */
  transcribe?(clip: Blob): Promise<string>;
}

export interface AgentMessages {
  readonly title: string;
  readonly noProvider: string;
  readonly task: (target: string) => string;
  readonly taskHelp: string;
  readonly taskRequired: string;
  readonly provider: string;
  readonly providerChoice: (name: string, model: string) => string;
  readonly start: string;
  /** The choice of a skill: its label, the choice of none, one skill's, and its help. */
  readonly skill: string;
  readonly skillNone: string;
  readonly skillChoice: (name: string, description: string) => string;
  readonly skillHelp: string;
  /** The task's label while a skill is chosen: the person's words are added to it. */
  readonly taskMore: string;
  /** An input of the skill left empty. */
  readonly inputRequired: (name: string) => string;
  /** Why the skill chosen is chosen no more: the person may no longer use it, or it no longer
   * works on the element's target. */
  readonly skillGone: (name: string) => string;
  readonly skillNotOn: (name: string, target: string) => string;
  /** The skill changed since the form read it: the version it shows now. */
  readonly skillChanged: (name: string, version: number) => string;
  /** The run in a sentence: what its provider and target say when pointed at (their `title`). */
  readonly run: (task: string, provider: string, model: string) => string;
  /** The run's provider and target, beside its state. */
  readonly meta: (provider: string, target: string) => string;
  /** The run's state in a word, which the pill says: a run's `state`, or while it runs and the
   * agent doesn't act on its session, `paused`, `yours` (its person has it) or `asks` (it asks
   * for a person there). */
  readonly pill: (state: string) => string;
  /** The tokens used, which the meter is named by. */
  readonly tokens: (tokens: number, budget: number) => string;
  readonly stop: string;
  readonly again: string;
  readonly steps: string;
  /** How the keyboard reaches an action's details from the steps: the steps' description. */
  readonly stepsHelp: string;
  readonly confirm: string;
  readonly decline: string;
  /** Said in place of Confirm and Decline when an approver, not the person, decides it. */
  readonly approver: string;
  /** What a held action will do, in plain words: the action's words, and its target (`''` when
   * the words say it). */
  readonly heldWhat: (what: string, target: string) => string;
  /** The held action's card's title, which its plain words go on from (`Your agent wants to`),
   * and under them what holding it means for the person. */
  readonly heldTitle: string;
  readonly heldHelp: string;
  /** Of an action nobody confirmed in time: what its card says under the action, and what holds
   * it anew. */
  readonly lapsed: string;
  readonly askAgain: string;
  /** Said in place of Confirm when the card doesn't have all of a held action. */
  readonly heldCut: string;
  /** What opens the held call as the policy saw it. */
  readonly details: string;
  /** The run's state, in words: `run` has a sleeping run's `wait`. */
  readonly state: (state: string, run: AgentRun) => string;
  /** A step's label, by its event's kind (and `failed`, `refused`, `confirmed`, `declined`,
   * `expired`, `request`). */
  readonly step: (kind: string) => string;
  /** What an action's result whose error is `code` (the API's: `policy_denied`,
   * `target_unavailable`…) means, in a sentence a person reads before the server's own words. */
  readonly failure: (code: string) => string;
  /** Why the run isn't being followed for now, and when it is tried again. */
  readonly trouble: (message: string, seconds: number) => string;
  readonly wake: string;
  /** The link to where the host shows the run's session. */
  readonly watch: string;
  /** A step's time's name, for its link (`moment`). */
  readonly moment: (time: string) => string;
  /** What Pause, Take over and Hand back are a group of. */
  readonly leaseLabel: string;
  readonly pause: string;
  readonly takeOver: string;
  readonly handBack: string;
  /** What Hand back says after Pause, when no person took the session over (without it, `handBack`). */
  readonly resume?: string;
  /** The status while the agent doesn't act on its session: it is `paused`, it `asks` for a
   * person, or a `person` has it (a `desktop` or a `terminal`). */
  readonly held: (lease: 'paused' | 'asks' | 'person', kind: 'desktop' | 'terminal') => string;
  /** Salsa's sentence for the agent's request for a person, by its kind (`captcha`, `2fa`, `login`,
   * `approval`, or any other). */
  readonly request: (kind: string) => string;
  /** What comes before the agent's own words of its request, saying whose they are. */
  readonly requestWords: string;
  /** The message box's label, and its label while the run asks. */
  readonly message: string;
  readonly reply: string;
  readonly messageHelp: string;
  readonly messageRequired: string;
  readonly send: string;
  /** What a message says while it is on its way to the run. */
  readonly sending: string;
  /** The microphones' names, and why no words came. */
  readonly speech: MicrophoneWords;
}

const STATES: Readonly<Record<string, string>> = {
  starting: 'Starting…',
  running: 'Working…',
  waiting: 'Waiting for you to confirm an action.',
  asking: 'Waiting for your reply.',
  sleeping: 'Sleeping until a change. Salsa wakes it then.',
  retrying: 'The provider isn’t answering. Salsa keeps trying, and the agent continues when it answers.',
  done: 'Done.',
  unfinished: 'It ended, but its last change failed.',
  failed: 'It failed.',
  stopped: 'Stopped.',
  budget: 'It ran out of tokens.',
  killed: 'Its agent was killed.',
};

const PILLS: Readonly<Record<string, string>> = {
  starting: 'Starting',
  running: 'Working',
  waiting: 'Waiting for you',
  asking: 'Waiting for you',
  asks: 'Waiting for you',
  paused: 'Paused',
  yours: 'You’re in control',
  sleeping: 'Sleeping',
  retrying: 'Retrying',
  done: 'Done',
  unfinished: 'Unfinished',
  failed: 'Failed',
  stopped: 'Stopped',
  budget: 'Out of tokens',
  killed: 'Killed',
};

const STEPS: Readonly<Record<string, string>> = {
  started: 'Task:',
  model: 'It said:',
  action: 'It does:',
  result: 'Result:',
  failed: 'Failed:',
  refused: 'Not run:',
  session: 'Session open',
  confirmation: 'Confirm?',
  confirmed: 'You confirmed it.',
  declined: 'You declined it.',
  'confirmed-other': 'An approver confirmed it.',
  'declined-other': 'An approver declined it.',
  'confirmed-by': 'Confirmed by:',
  'declined-by': 'Declined by:',
  expired: 'Nobody answered in time: the confirmation expired.',
  ended: 'Ended:',
  'ended-said': 'Ended',
  lease: 'Control:',
  request: 'It asks you:',
  message: 'You said:',
  sleeping: 'It waits for:',
  woke: 'Woke:',
  resumed: 'Salsa restarted, and the run went on from where it was.',
  'resumed-held': 'Salsa restarted, so the action you were asked to confirm didn’t run. The agent will ask again if it still needs it.',
  retrying: 'Waiting for the provider:',
  skill: 'It uses your skill:',
};

const REQUESTS: Readonly<Record<string, string>> = {
  captcha: 'The agent asks you to solve a CAPTCHA.',
  '2fa': 'The agent asks you to enter a second factor.',
  login: 'The agent asks you to sign in.',
  approval: 'The agent asks you to approve something.',
};

// Left out of a build that sets every word itself, Salsa's app's (build.d.ts).
export const AGENT_MESSAGES: AgentMessages = typeof __SALSA_ELEMENTS_WORDS__ === 'undefined' || __SALSA_ELEMENTS_WORDS__ ? {
  title: 'Agent',
  noProvider: 'No model provider is set up for you yet. Ask an admin to set one up.',
  task: (target) => `Task for an agent on ${target}`,
  taskHelp: 'What it should do, in your words. You can stop it at any time.',
  taskRequired: 'Say what the agent should do.',
  provider: 'Provider',
  providerChoice: (name, model) => `${name} (${model})`,
  start: 'Start',
  skill: 'Skill',
  skillNone: 'None: the task in your words',
  skillChoice: (name, description) => `${name}: ${description}`,
  skillHelp: 'A task you taught Salsa. The agent follows its instructions, with the inputs you fill in.',
  taskMore: 'Anything to add (optional)',
  inputRequired: (name) => `Fill in ${name}.`,
  skillGone: (name) => `There is no skill ${name} that you may use any more: it was removed, or is no longer shared with you.`,
  skillNotOn: (name, target) => `The skill ${name} doesn’t work on ${target}, so no skill is chosen: say the task in your words.`,
  skillChanged: (name, version) => `The skill ${name} changed meanwhile: this is its version ${version}.`,
  run: (task, provider, model) => `On ${provider} (${model}): ${task}`,
  meta: (provider, target) => `${provider} · ${target}`,
  pill: (state) => PILLS[state] ?? state,
  tokens: (tokens, budget) => `${tokens} of ${budget} tokens used`,
  stop: 'Stop',
  again: 'New task',
  steps: 'What the agent does',
  stepsHelp: 'Enter moves to the newest action, the arrow keys between actions, and Escape back here.',
  confirm: 'Confirm',
  approver: 'An approver must confirm this, not you.',
  decline: 'Decline',
  heldWhat: (what, target) => (target === '' ? what : `${what} on ${target}`),
  heldTitle: 'Your agent wants to',
  heldHelp: 'It doesn’t run unless you confirm.',
  lapsed: 'Nobody answered in time, so it hasn’t run.',
  askAgain: 'Ask again',
  heldCut: 'Not all shown: it can’t be confirmed here.',
  details: 'Details',
  state: (state, run) =>
    state === 'sleeping' && run.wait != null
      ? `Sleeping until ${run.wait.what}, or ${new Date(run.wait.until).toLocaleString()} at the latest. Salsa wakes it then.`
      : (STATES[endOf(run)] ?? state),
  step: (kind) => STEPS[kind] ?? `${kind}:`,
  failure: (code) => FAILURES[code] ?? (code === '' ? 'It didn’t work.' : `It didn’t work (${code}).`),
  trouble: (message, seconds) => `Not following the run: ${message} Trying again in ${seconds} s.`,
  wake: 'Wake',
  watch: 'Watch',
  moment: (time) => `See ${time} in the recording`,
  leaseLabel: 'Who acts on its session',
  pause: 'Pause',
  takeOver: 'Take over',
  handBack: 'Hand back',
  resume: 'Resume',
  held: (lease, kind) => (lease === 'paused' ? 'Paused.' : lease === 'asks' ? 'It asks for you.' : `You’re in control of its ${kind}.`),
  request: (kind) => REQUESTS[kind] ?? 'The agent asks you for help.',
  requestWords: 'In the agent’s words (Salsa hasn’t checked them):',
  message: 'Tell the agent what to change',
  reply: 'Your reply to the agent',
  messageHelp: 'It reads it at its next turn. Enter sends it; Shift+Enter starts a new line.',
  messageRequired: 'Write something to send.',
  send: 'Send',
  sending: 'Sending…',
  speech: {
    speak: 'Say it aloud',
    stop: 'Stop and transcribe',
    denied: 'The browser didn’t let Salsa use a microphone: allow it in the site’s settings.',
    silent: 'Nothing was heard: try again, nearer the microphone.',
  },
} : ({} as AgentMessages);

export interface SalsaAgentElementEventMap {
  /** The run followed, at its start and each change of its state; null when there is none, or
   * when the one asked for (the attribute `run`) can't be followed. */
  'salsa-run': CustomEvent<{ readonly run: AgentRun | null }>;
  /** Each read of the run that brought events: the run as read, and the events it brought (the
   * element's `events` has them all). */
  'salsa-events': CustomEvent<{ readonly run: AgentRun; readonly events: readonly AgentEvent[] }>;
}

/** An action's icon, by its kind. */
const ACTION_ICONS: Readonly<Record<ActionKind, icons.Path>> = {
  click: icons.mousePointerClick,
  type: icons.type,
  key: icons.command,
  command: icons.terminal,
  look: icons.eye,
  wait: icons.clock,
  other: icons.play,
};


/** One of the chosen skill's inputs in the task form: its field, with its label, its box and what
 * is wrong with it. */
interface SkillInput {
  readonly name: string;
  readonly field: HTMLDivElement;
  readonly input: HTMLInputElement;
  readonly error: HTMLSpanElement;
}

/** How near its end (in CSS pixels) the steps' list counts as following the newest step. */
const FOLLOW_WITHIN = 32;

/** Where a field's refusal is said, by the field's id. */
const refusal = (id: string, of = id) => h('span', { className: 'field-error', id: `${id}-error`, testid: `salsa-agent-${of}-error` });

/**
 * `<salsa-agent>`: an agent on `target`, through `source`. Attributes: `target`, and `run` (the run
 * followed: set it to follow a run already going). Properties: `source`, `messages`, `link` and
 * `takeOver`. Focusing the element focuses its task, or its heading when a run is there.
 *
 * Its parts (`::part()`): `head`, and in it `heading`, `state` (the pill that says the run's state
 * in a word), `run` (its provider and target), `actions` (`wake`, `stop`, `again`) and the
 * group `lease` (`pause`, `take-over`, `hand-back` and `watch`); `tokens` (the meter); `status`
 * and `trouble`; `no-provider`; `form` with `skill`, `input` (each of the chosen skill's inputs),
 * `task`, `provider` and `start`; `log`, and in it
 * `steps`, each step a `step` and a `step-KIND` (its event's kind), a message on its way a `step`
 * and a `pending`, `lapsed` (the card of an action nobody confirmed in time), and `held` (the card of an action held for the person, with `confirm` and
 * `decline`); and `message-form` (`message`, `send`).
 */
export class SalsaAgentElement extends HTMLElement {
  static get observedAttributes(): string[] {
    return ['target', 'run'];
  }

  #source: AgentSource | null = null;
  #messages: AgentMessages = AGENT_MESSAGES;
  #link: ((watch: AgentWatch) => string) | null = null;
  #takeOver: ((watch: AgentWatch) => void) | null = null;
  #moment: ((event: AgentEvent) => AgentMoment | null) | null = null;
  #providers: readonly AgentProvider[] | null = null;
  #providersAsk = 0;
  /** Whether the person may speak (`provider_list`'s `speech`), and the boxes' microphones. */
  #speech = false;
  #mics: Microphone[] = [];
  /** The skills as last read (null: none read, or the source has none), the read going, and who
   * waits for the newest read's answer. */
  #skills: readonly AgentSkill[] | null = null;
  #skillsAsk = 0;
  #skillsThen: Array<(unchose: string) => void> = [];
  /** Which Start, or choice of a skill, the form is at: a refused start is said on the form only
   * while it is the last of them (the skills are read again first, and the form is the person's
   * meanwhile). */
  #formAt = 0;
  /** The Skill choices as drawn, and the chosen skill's inputs with the skill they are of. */
  #listed = '';
  #inputs: SkillInput[] = [];
  #inputsOf = '';
  #made = 0;
  #run: AgentRun | null = null;
  #events: AgentEvent[] = [];
  /** The follow going: its run's id and how to end it. */
  #follow: { readonly id: string; readonly abort: AbortController } | null = null;
  /** Set while the element writes its own `run` attribute. */
  #writing = false;
  #status = '';
  #trouble = '';
  #following = true;
  /** Tells of the steps' list's size; and whether the list's end is owed, which it is from when
   * the list is found with no box until it is found with one: see `#toEnd()`. */
  #sized: ResizeObserver | null = null;
  #owed = false;
  /** The person's messages on their way to the run: each shows on their side until the run's
   * own step for it comes (a `message` event after `after`), or its send fails. */
  #pending: { readonly id: number; readonly text: string; readonly after: number }[] = [];
  #sent = 0;
  /** Words said (`send`) that wait for the start or the message on its way: each goes once the one
   * before it has, in the order said. */
  #heard: string[] = [];
  /** The held action's card, and the confirmation it is of. */
  #card: HTMLElement | null = null;
  #carded = '';
  /** The confirmation whose whole was asked for (its event is `cut`), and the whole once it came. */
  #whole: readonly [approval: string, text: string] = ['', ''];
  readonly #head: HTMLDivElement;
  readonly #heading: HTMLHeadingElement;
  readonly #pill: HTMLSpanElement;
  readonly #statusLine: HTMLParagraphElement;
  readonly #stateWords: HTMLSpanElement;
  readonly #statusWords: HTMLSpanElement;
  readonly #troubleLine: HTMLParagraphElement;
  readonly #actions: HTMLDivElement;
  readonly #actionsSlot: HTMLSlotElement;
  readonly #wake: HTMLButtonElement;
  readonly #stop: HTMLButtonElement;
  readonly #again: HTMLButtonElement;
  readonly #lease: HTMLDivElement;
  readonly #pause: HTMLButtonElement;
  readonly #take: HTMLButtonElement;
  readonly #handBack: HTMLButtonElement;
  readonly #noProvider: HTMLParagraphElement;
  readonly #form: HTMLFormElement;
  readonly #skillField: HTMLDivElement;
  readonly #skillLabel: HTMLLabelElement;
  readonly #skill: HTMLSelectElement;
  readonly #skillHelp: HTMLSpanElement;
  readonly #skillError: HTMLSpanElement;
  readonly #taskField: HTMLDivElement;
  readonly #taskLabel: HTMLLabelElement;
  readonly #taskHelp: HTMLSpanElement;
  readonly #task: HTMLTextAreaElement;
  readonly #taskError: HTMLSpanElement;
  readonly #providerField: HTMLDivElement;
  readonly #providerLabel: HTMLLabelElement;
  readonly #provider: HTMLSelectElement;
  readonly #providerError: HTMLSpanElement;
  readonly #start: HTMLButtonElement;
  readonly #runTask: HTMLParagraphElement;
  readonly #watch: HTMLAnchorElement;
  readonly #meter: HTMLDivElement;
  readonly #details: HTMLSlotElement;
  readonly #log: HTMLDivElement;
  readonly #stepsHelp: HTMLSpanElement;
  readonly #steps: HTMLOListElement;
  readonly #messageForm: HTMLFormElement;
  readonly #messageLabel: HTMLLabelElement;
  readonly #messageHelp: HTMLSpanElement;
  readonly #message: HTMLTextAreaElement;
  readonly #messageError: HTMLSpanElement;
  readonly #send: HTMLButtonElement;
  readonly #taskMic: HTMLButtonElement;
  readonly #messageMic: HTMLButtonElement;

  constructor() {
    super();
    const root = uiRoot(this);
    const style = new CSSStyleSheet();
    style.replaceSync(`
:host { display: flex; flex-direction: column; gap: var(--_s2); min-height: 0;
  --_s1: var(--salsa-space-1, 0.25rem); --_s2: var(--salsa-space-2, 0.5rem); --_s3: var(--salsa-space-3, 0.75rem); --_f1: var(--salsa-font-size-1, 0.8125rem); --_muted: var(--salsa-color-text-muted, #5d5d68); --_text: var(--salsa-color-text, #18181b); --_warn: var(--salsa-color-warning, #9a5b00); --_warn-bg: var(--salsa-color-warning-subtle, #fdf0cf); --_bad: var(--salsa-color-danger, #b91c1c); --_r: var(--salsa-radius, 0.375rem); --_rl: var(--salsa-radius-lg, 0.5rem); }
p { margin: 0; }
.head, .help, .status, .trouble, .no-provider, .message-form { flex: none; }
::slotted(*) { flex: none; margin: 0; }
svg { width: 1.125em; height: 1.125em; }
.head { display: flex; flex-wrap: wrap; align-items: center; gap: var(--_s1) var(--_s2); }
h2 { margin: 0; font-size: 1.25em; }
h2:focus { outline: none; }
.pill { white-space: nowrap; }
.run { flex: 1 1 0; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--_muted); font-size: 0.8125rem; }
.actions { flex-wrap: nowrap; margin-inline-start: auto; }
.actions, .lease { gap: var(--_s1); }
.lease { flex: 100%; }
.head button, .head .button { min-height: 1.75rem; padding: 0 var(--_s2); font-size: 0.8125rem; }
button.danger { color: var(--_bad); }
.status { font-size: var(--_f1); font-weight: 600; overflow-wrap: anywhere; }
form { display: grid; gap: var(--_s2); }
/* The task form scrolls in its own box where the host leaves it too little height (a skill may
   have many inputs), with room around it for the focus ring of what is at its edges. */
.task-form { justify-items: start; flex: 0 1 auto; min-height: 0; margin: -3px; padding: 3px; overflow-y: auto; }
.field { display: grid; gap: var(--_s1); width: 100%; min-width: 0; overflow-wrap: anywhere; }
.field label { max-width: none; }
textarea, select, input { width: 100%; max-width: 100%; }
.help { color: var(--_muted); font-size: var(--_f1); }
.log { position: relative; flex: 1 1 16rem; min-height: 8rem; overflow-y: auto; border: 1px solid var(--_line);
  border-radius: var(--_r); padding: var(--_s2) var(--_s3); }
ol { display: flex; flex-direction: column; gap: var(--_s2); margin: 0; padding: 0; list-style: none; font-size: var(--_f1); }
li { overflow-wrap: anywhere; }
.text, .words, .held-what, .held pre { white-space: pre-wrap; }
.md { white-space: normal; }
.md p { margin: 0; white-space: pre-wrap; }
.md > * + * { margin-top: var(--_s1); }
.md ul, .md ol { display: block; padding-inline-start: 1.25em; list-style: revert; }
.md pre { margin: 0; padding: var(--_s1) var(--_s2); border-radius: var(--_r); background: color-mix(in srgb, currentColor 8%, transparent); white-space: pre-wrap; }
.md hr { border: 0; border-top: 1px solid var(--_line); }
code { font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; font-size: 0.92em; }
:not(pre) > code { padding: 0 0.25em; border-radius: var(--_r); background: color-mix(in srgb, currentColor 10%, transparent); }
.bubble a { color: inherit; }
.label { font-weight: 600; }
.bubble { align-self: start; max-width: 88%; padding: var(--_s2) var(--_s3); border-radius: var(--_rl);
  background: var(--_sunken); color: var(--_text); }
.me { align-self: end; background: var(--salsa-color-accent-subtle, #fbe9e0); }
.pending { border: 1px dashed var(--salsa-color-border, #85858f); }
.sending { display: block; color: var(--_muted); font-size: 0.75rem; }
.ask { max-width: 100%; border: 1px solid var(--_warn); background: var(--_warn-bg); }
.ask svg { margin-inline-end: var(--_s1); color: var(--_warn); vertical-align: -0.2em; }
.ask .text { font-weight: 600; }
.ask .words { display: block; margin-top: var(--_s1); }
.note, ol::after { color: var(--_muted); font-size: 0.8125rem; text-align: center; }
ol::after { content: attr(data-at); animation: at 1.6s infinite; }
@keyframes at { 50% { opacity: 0.4; } }
@media (prefers-reduced-motion: reduce) { ol::after { animation: none; } }
summary { display: flex; align-items: center; gap: var(--_s2); border-radius: var(--_r); cursor: pointer; }
summary::-webkit-details-marker { display: none; }
summary::after { content: ""; flex: none; width: 0.35em; height: 0.35em; margin-inline: 0.2em; border: solid currentColor; border-width: 0 1.5px 1.5px 0; transform: rotate(-45deg); }
[open] > summary::after { transform: rotate(45deg); }
summary:hover { background: var(--_sunken); }
.act svg, .act summary::after { color: var(--_muted); }
.act .text { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.act [open] .text { white-space: pre-wrap; }
.act .text::first-letter { text-transform: uppercase; }
.moment { float: inline-start; margin-inline-end: var(--_s2); color: var(--_muted); font-size: 0.8125rem; font-variant-numeric: tabular-nums; line-height: 1.75; white-space: nowrap; flex: none; }
:has(> .moment) { text-align: start; }
.res { color: var(--_muted); font-size: 0.8125rem; }
.res { margin: calc(0px - var(--_s1)) 0 0 calc(1.125em + var(--_s2)); }
.look + .res .text { display: -webkit-box; overflow: hidden; -webkit-box-orient: vertical; -webkit-line-clamp: 2; }
.look:has([open]) + .res .text { display: block; }
.bad { color: var(--_bad); }
.held { position: sticky; bottom: 0; display: flex; flex-wrap: wrap; align-items: center; gap: var(--_s2); max-height: 100%; margin-top: var(--_s2); overflow-y: auto;
  padding: var(--_s2) var(--_s3); border: 1px solid var(--_warn);
  border-radius: var(--_rl); background: var(--_warn-bg); color: var(--_text);
  font-size: var(--_f1); overflow-wrap: anywhere; }
.held p, .held pre, .held [open] { flex: 1 1 100%; }
.held details { margin-inline-start: auto; }
.held-title { margin-bottom: calc(0px - var(--_s1)); color: var(--_warn); font-size: 0.8125rem; font-weight: 600; }
.held-what { font-weight: 600; }
.held-what::first-letter { text-transform: lowercase; }
.held summary { width: max-content; font-size: 0.8125rem; }
.held summary:hover { background: none; text-decoration: underline; }
.confirm { display: flex; gap: var(--_s2); }
.message-form { grid-template-columns: minmax(0, 1fr) auto; align-items: end; gap: var(--_s1) var(--_s2); }
.message-form:has(.mic) { grid-template-columns: minmax(0, 1fr) auto auto; }
.mic { justify-self: start; min-width: 2.25rem; padding: 0; }
.mic[data-state=listening] { border-color: var(--_bad); color: var(--_bad); box-shadow: 0 0 0 calc(1px + var(--level, 0) * 5px) color-mix(in srgb, var(--_bad) 35%, transparent); }
.message-form .field-error { grid-column: 1 / -1; }
.message-form textarea { min-width: 0; max-height: 8rem; field-sizing: content; resize: none; }
::placeholder { color: var(--_muted); opacity: 1; }
.unseen { position: absolute; inline-size: 1px; block-size: 1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; }
`);
    root.adoptedStyleSheets = [...root.adoptedStyleSheets, style];

    this.#heading = h('h2', { tabIndex: -1, part: 'heading' });
    // The pill is the state for the eye; the status line under it is the state for a screen reader.
    this.#pill = h('span', { className: 'pill', ...piece('state'), 'aria-hidden': 'true' });
    this.#stateWords = h('span');
    this.#statusWords = h('span');
    this.#statusLine = h('p', { role: 'status', className: 'status', ...piece('status') }, this.#stateWords, this.#statusWords);
    this.#wake = h('button', { type: 'button', ...piece('wake') });
    this.#wake.addEventListener('click', () => this.#wakeRun());
    this.#stop = h('button', { type: 'button', className: 'danger', ...piece('stop') });
    this.#stop.addEventListener('click', () => this.#stopRun());
    this.#again = h('button', { type: 'button', className: 'primary', ...piece('again') });
    this.#again.addEventListener('click', () => this.#newTask());
    this.#actionsSlot = h('slot', { name: 'actions' });
    this.#actions = h('div', { className: 'row actions', part: 'actions' });
    this.#pause = h('button', { type: 'button', ...piece('pause') });
    this.#pause.addEventListener('click', () => this.#changeLease('pause', this.#pause));
    this.#take = h('button', { type: 'button', ...piece('take-over') });
    this.#take.addEventListener('click', () => {
      const watch = this.watch;
      if (watch !== null) this.#takeOver?.(watch);
    });
    // Hand back (Resume, after a pause alone) is there while the agent doesn't act.
    this.#handBack = h('button', { type: 'button', className: 'primary', ...piece('hand-back') });
    this.#handBack.addEventListener('click', () => this.#changeLease('hand_back', this.#handBack));
    this.#lease = h('div', { className: 'row lease', role: 'group', part: 'lease' });
    this.#head = h('div', { className: 'head', part: 'head' });
    this.#troubleLine = h('p', { role: 'status', className: 'trouble muted', ...piece('trouble') });
    this.#noProvider = h('p', { className: 'no-provider', ...piece('no-provider') });

    /** A field's label and its help, by its id. */
    const label = (htmlFor: string, className = '') => h('label', { htmlFor, className });
    const help = (of: string, className = 'help') => h('span', { className, id: `${of}-help` });
    this.#skillLabel = label('skill');
    this.#skillHelp = help('skill');
    this.#skillError = refusal('skill');
    this.#skill = h('select', { id: 'skill', ...piece('skill'), 'aria-describedby': 'skill-help' });
    this.#skill.addEventListener('change', () => this.#chooseSkill());
    this.#skillField = h('div', { className: 'field' }, this.#skillLabel, this.#skill, this.#skillHelp);
    this.#taskLabel = label('task');
    this.#taskHelp = help('task');
    this.#taskError = refusal('task');
    this.#task = h('textarea', { id: 'task', rows: 4, ...piece('task'), 'aria-describedby': 'task-help' });
    this.#taskField = h('div', { className: 'field' }, this.#taskLabel, this.#task, this.#taskHelp);
    /** A box's microphone: made at its first press, its words in the box, why none came on it. */
    const mic = (field: HTMLTextAreaElement, say: (why: string | null) => void, testid: string) => {
      const button = h('button', { type: 'button', className: 'mic', part: 'microphone', testid }, draw(icons.mic));
      let made: Microphone | null = null;
      button.addEventListener('click', () => {
        if (made === null) {
          made = microphone(button, {
            field,
            words: this.#messages.speech,
            say,
            transcribe: (clip) => this.#source?.transcribe?.(clip) ?? Promise.reject(new Error('')),
          });
          this.#mics.push(made);
        }
        made.press();
      });
      return button;
    };
    this.#taskMic = mic(
      this.#task,
      (why) => {
        this.#refused('task', why);
        this.#render();
      },
      'salsa-agent-task-mic',
    );
    this.#providerLabel = label('provider');
    this.#provider = h('select', { id: 'provider', ...piece('provider') });
    this.#providerError = refusal('provider');
    this.#providerField = h('div', { className: 'field' }, this.#providerLabel, this.#provider);
    this.#start = h('button', { type: 'submit', className: 'primary', ...piece('start') });
    this.#form = h('form', { className: 'task-form', part: 'form' });
    this.#form.addEventListener('submit', (e) => {
      e.preventDefault();
      this.#startRun();
    });

    this.#runTask = h('p', { className: 'run', part: 'run', testid: 'salsa-agent-run-task' });
    this.#watch = h('a', { className: 'button', ...piece('watch') });
    this.#meter = h('div', { role: 'meter', ...piece('tokens'), 'aria-valuemin': '0' });
    this.#details = h('slot', { name: 'details' });
    this.#stepsHelp = help('steps', 'unseen');
    this.#steps = h('ol', { ...piece('steps') });
    this.#messageLabel = label('message', 'unseen');
    this.#messageHelp = help('message', 'unseen');
    this.#messageError = refusal('message');
    this.#messageError.role = 'alert';
    this.#message = h('textarea', { id: 'message', rows: 1, ...piece('message'), 'aria-describedby': 'message-help' });
    this.#message.addEventListener('input', () => {
      if (this.#messageError.textContent !== '') this.#messageRefused(null);
    });
    this.#message.addEventListener('keydown', (e) => {
      if (e.key !== 'Enter' || e.shiftKey || e.isComposing) return;
      e.preventDefault();
      this.#sendMessage();
    });
    this.#send = h('button', { type: 'submit', part: 'send', testid: 'salsa-agent-message-send' });
    this.#messageMic = mic(this.#message, (why) => this.#messageRefused(why), 'salsa-agent-message-mic');
    this.#messageForm = h('form', { className: 'message-form', ...piece('message-form') }, this.#messageLabel, this.#message, this.#send, this.#messageHelp);
    this.#messageForm.addEventListener('submit', (e) => {
      e.preventDefault();
      this.#sendMessage();
    });
    // Its steps scroll in it, the keyboard's too. (It is positioned, so that a step's unseen label,
    // which is out of the flow, scrolls and is clipped with its step: the page is no taller for it.)
    this.#log = h('div', { role: 'log', className: 'log', tabIndex: 0, ...piece('log'), 'aria-describedby': 'steps-help' }, this.#steps);
    // The steps are one stop for Tab, so that Confirm is the next one however many actions there
    // are: Enter on them goes to the newest action, the arrows between actions, Escape back.
    this.#log.addEventListener('keydown', (e) => {
      const rows = Array.from(this.#steps.querySelectorAll<HTMLElement>('summary, .moment'));
      const at = rows.indexOf(root.activeElement as HTMLElement);
      if (at < 0 && (e.key !== 'Enter' || e.target !== this.#log)) return;
      const to = at < 0 ? rows.at(-1) : e.key === 'ArrowUp' ? rows[at - 1] : e.key === 'ArrowDown' ? rows[at + 1] : e.key === 'Escape' ? this.#log : null;
      if (to === null) return;
      e.preventDefault();
      to?.focus();
    });
    this.#log.addEventListener('scroll', () => {
      const list = this.#log;
      // Without a box, or with its end owed since it had none (`#toEnd()`), the scroll is the
      // browser's: it takes the list's place away as the element is hidden and puts it back as it
      // is shown, and says so here. It isn't the person scrolling back.
      if (this.#owed || list.getClientRects().length === 0) return;
      this.#following = list.scrollHeight - list.scrollTop - list.clientHeight <= FOLLOW_WITHIN;
    });
    // A list that follows is at its end whenever its size changes: shown again after being hidden
    // (nothing scrolls while it is), or made shorter by its host.
    if (typeof ResizeObserver === 'function') {
      this.#sized = new ResizeObserver(() => this.#toEnd(true));
      this.#sized.observe(this.#log);
    }
    this.#render();
  }

  /** The target its runs work on: the attribute `target`. */
  get target(): string {
    return this.getAttribute('target') ?? '';
  }

  set target(value: string) {
    this.setAttribute('target', String(value));
  }

  /** The id of the run followed (the attribute `run`), `''` for none. Setting it follows that run
   * from its first event, and `''` shows the task form. */
  get run(): string {
    return this.getAttribute('run') ?? '';
  }

  set run(value: string) {
    if (value === '') this.removeAttribute('run');
    else this.setAttribute('run', String(value));
  }

  /** The run followed, as last read; null with none. */
  get current(): AgentRun | null {
    return this.#run;
  }

  /** The run's events read so far. */
  get events(): readonly AgentEvent[] {
    return this.#events;
  }

  /** What a person watches of the run now, on the element's target: its desktop's session, or the
   * terminal its runner opened for them; null with nothing to watch, or once the run ended. */
  get watch(): AgentWatch | null {
    return goesOn(this.#run) ? watchIn(this.#mine()) : null;
  }

  get source(): AgentSource | null {
    return this.#source;
  }

  set source(value: AgentSource | null) {
    if (value !== null && (typeof value !== 'object' || typeof value.events !== 'function')) {
      throw new TypeError('source is an AgentSource (providers, start, events, stop, decide) or null');
    }
    this.#source = value;
    // With no source nothing is followed: the next one follows the `run` again.
    if (value === null) this.#endFollow();
    // A source with no skills offers none: what the last one listed isn't its.
    if (value?.skills === undefined) {
      this.#skillsAsk++;
      this.#skills = null;
      this.#settleSkill();
    }
    if (this.isConnected) this.#begin();
    else this.#render();
  }

  get messages(): AgentMessages {
    return this.#messages;
  }

  set messages(value: Partial<AgentMessages>) {
    this.#messages = { ...AGENT_MESSAGES, ...value };
    // The steps are said again in the new words.
    for (const li of Array.from(this.#steps.children)) delete (li as HTMLElement).dataset['key'];
    this.#carded = '';
    this.#provider.replaceChildren(...this.#choices());
    this.#listed = '';
    this.#settleSkill();
    this.#render();
  }

  /** Where the host shows what a person watches of the run (`(watch) => string`, a URL): with it,
   * the run's line ends with a link there while there is something to watch. Null (the default):
   * no link. */
  get link(): ((watch: AgentWatch) => string) | null {
    return this.#link;
  }

  set link(value: ((watch: AgentWatch) => string) | null) {
    callable(value, 'link');
    this.#link = value;
    this.#render();
  }

  /** What Take over does (`(watch) => void`): the host shows the run's session (a
   * `<salsa-desktop>` or `<salsa-terminal>` that joins `watch.id`) and takes it over there, with
   * `agent_session_lease`'s `take_over` naming that element's `status.viewer`. Null (the default):
   * no Take over. */
  get takeOver(): ((watch: AgentWatch) => void) | null {
    return this.#takeOver;
  }

  set takeOver(value: ((watch: AgentWatch) => void) | null) {
    callable(value, 'takeOver');
    this.#takeOver = value;
    this.#render();
  }

  /** When a step was, and where the host shows it (`(event) => {time, href}`, or null for a step it
   * has no place for): with it, each step starts with that time, a link there. Set it before the
   * run. Null (the default): no times. */
  get moment(): ((event: AgentEvent) => AgentMoment | null) | null {
    return this.#moment;
  }

  set moment(value: ((event: AgentEvent) => AgentMoment | null) | null) {
    callable(value, 'moment');
    this.#moment = value;
  }

  /** Reads the providers again (an admin may have set one up). The one chosen stays chosen while
   * it is still there. */
  refreshProviders(): void {
    const source = this.#source;
    if (source === null) return;
    const ask = ++this.#providersAsk;
    Promise.resolve()
      .then(() => source.providers(new AbortController().signal))
      .then(
        (list) => {
          if (ask !== this.#providersAsk) return;
          const had = this.#provider.value;
          const same =
            this.#providers !== null &&
            this.#providers.length === list.items.length &&
            this.#providers.every((p, k) => p.name === list.items[k]?.name && p.model === list.items[k]?.model);
          this.#providers = list.items;
          this.#speech = list.speech === true;
          // With no choice left to show a provider's refusal on, the status line says it.
          if (list.items.length < 2 && this.#providerError.textContent !== '') {
            this.#status = this.#providerError.textContent ?? '';
            this.#refused('provider', null);
          }
          // A list that didn't change keeps its options, and an open choice with them.
          if (!same) {
            this.#provider.replaceChildren(...this.#choices());
            if (list.items.some((p) => p.name === had)) this.#provider.value = had;
          }
          this.#render();
        },
        (error: unknown) => {
          if (ask !== this.#providersAsk) return;
          this.#status = failureText(error);
          this.#render();
        },
      );
  }

  /** Reads the skills again (the person may have written one, or one may be gone), when the
   * source has them. The one chosen stays chosen while it still works on the target; otherwise
   * none is, and Skill says why. */
  refreshSkills(): void {
    this.#readSkills();
  }

  /** Reads the skills again and shows the form by them (`#settleSkill()`). `then` hears the
   * answer of the newest read, whichever asked for it: the skill it unchose ('' for none, as
   * when the read failed, which leaves the skills as they were). */
  #readSkills(then?: (unchose: string) => void): void {
    const source = this.#source;
    if (then !== undefined) this.#skillsThen.push(then);
    const done = (unchose: string) => {
      const waiting = this.#skillsThen;
      this.#skillsThen = [];
      for (const told of waiting) told(unchose);
    };
    const ask = ++this.#skillsAsk;
    Promise.resolve()
      .then(() => (source?.skills === undefined ? null : source.skills(new AbortController().signal)))
      .then(
        (list) => {
          if (ask !== this.#skillsAsk) return;
          if (list === null) return done('');
          this.#skills = list.items;
          const unchose = this.#settleSkill();
          this.#render();
          done(unchose);
        },
        () => {
          if (ask === this.#skillsAsk) done('');
        },
      );
  }

  /** The skills a run on the element's target may start from. */
  #offered(): AgentSkill[] {
    return skillsOn(this.#skills ?? [], this.target);
  }

  /** The skill chosen, as last read; null for none. */
  #chosen(): AgentSkill | null {
    const name = this.#skill.value;
    return name === '' ? null : (this.#offered().find((k) => k.name === name) ?? null);
  }

  /** The form by the skills as they are now: Skill's choices (a list that didn't change keeps its
   * options, and an open choice with them), and the chosen one's inputs. A chosen skill that is
   * offered no more is unchosen, and Skill says why (the status line, with no skill left to
   * choose); its name is returned, '' when nothing was unchosen. */
  #settleSkill(): string {
    const m = this.#messages;
    const offered = this.#offered();
    const was = this.#skill.value;
    const listed = JSON.stringify(offered.map((k) => [k.name, k.description]));
    if (listed !== this.#listed) {
      this.#listed = listed;
      this.#skill.replaceChildren(h('option', { value: '' }, m.skillNone), ...offered.map((k) => h('option', { value: k.name }, m.skillChoice(k.name, k.description))));
    }
    const stays = was === '' || offered.some((k) => k.name === was);
    this.#skill.value = stays ? was : '';
    if (!stays) {
      const why = (this.#skills ?? []).some((k) => k.name === was) ? m.skillNotOn(was, this.target) : m.skillGone(was);
      this.#refused('skill', offered.length > 0 ? why : null);
      // With no skill left, Skill isn't shown: the status says it, unless it is a run's.
      if (offered.length === 0 && this.#run === null && this.#follow === null) this.#status = why;
    }
    this.#drawInputs();
    return stays ? '' : was;
  }

  /** The chosen skill's inputs as fields, in its order: one it had keeps its field, and what was
   * typed in it; another skill's are new. */
  #drawInputs(): void {
    const skill = this.#chosen();
    const had = this.#inputsOf === (skill?.name ?? '') ? this.#inputs : [];
    this.#inputsOf = skill?.name ?? '';
    this.#inputs = (skill?.inputs ?? []).map((name) => {
      const kept = had.find((i) => i.name === name);
      if (kept !== undefined) return kept;
      const id = `input-${++this.#made}`;
      const input = h('input', { id, type: 'text', part: 'input', testid: `salsa-agent-input-${name}`, 'aria-required': 'true' });
      const error = refusal(id, `input-${name}`);
      return { name, input, error, field: h('div', { className: 'field' }, h('label', { htmlFor: id }, name), input) };
    });
  }

  /** The person chose a skill, or none: its inputs, empty, and the skills read again, so that it
   * is offered as it is now (gone meanwhile, it is unchosen, and Skill says why). */
  #chooseSkill(): void {
    const name = this.#skill.value;
    this.#formAt++;
    this.#refused('skill', null);
    this.#refused('task', null);
    this.#status = '';
    this.#inputsOf = '';
    this.#drawInputs();
    this.#render();
    if (name === '') return;
    this.#readSkills((unchose) => {
      if (unchose === name) this.#toWrong();
    });
  }

  /** The focus to the first field of the form that says what is wrong (the task, when none
   * does), while the form is there. */
  #toWrong(): void {
    if (!this.#form.isConnected) return;
    const first = [this.#skill, ...this.#inputs.map((i) => i.input), this.#task, this.#provider].find((c) => c.isConnected && c.getAttribute('aria-invalid') === 'true');
    (first ?? this.#task).focus();
  }

  /** Focuses the task, or the heading when a run is there (the form isn't). */
  override focus(options?: FocusOptions): void {
    (this.#form.isConnected ? this.#task : this.#heading).focus(options);
  }

  /** Puts the focus where the person acts on the run: on the reply box while the run asks, else
   * on its steps, at their end; with no run, as `focus()`. */
  focusRun(): void {
    if (this.#run?.state === 'asking' && this.#messageForm.isConnected) this.#message.focus();
    else if (this.#log.isConnected) this.#log.focus();
    else this.focus();
    this.#following = true;
    this.#toEnd();
  }

  /** Sends `text` as the person's words, as Send and Start do (a host's hands-free talk): a
   * message to the run while it goes on, else the task of a new run. Words sent while a start or a
   * message is on its way wait for it, and go in turn: to the run it started, say. What was typed
   * stays in its box. */
  send(text: string): void {
    this.#heard.push(text);
    this.#sendHeard();
  }

  /** Sends the first words said that wait, unless a start or a message is on its way, or a run
   * followed hasn't been read yet (its end decides where they go). */
  #sendHeard(): void {
    if (isBusy(this.#start) || isBusy(this.#send) || (this.#run === null && this.#follow !== null)) return;
    const text = this.#heard.shift();
    if (text === undefined) return;
    if (this.#run !== null && !goesOn(this.#run)) this.#newTask();
    if (this.#run === null) this.#startRun(text);
    else this.#sendMessage(text);
  }

  /** Puts `text`, which wasn't sent, back in `box`, then the words said after it, then what was
   * typed there meanwhile. `null`: what wasn't sent is what the box holds. */
  #unsent(box: HTMLTextAreaElement, text: string | null): void {
    const said = this.#heard.splice(0);
    box.value = (text === null ? [box.value, ...said] : [text, ...said, box.value]).filter((w) => w.trim() !== '').join('\n');
  }

  /** @internal */
  connectedCallback(): void {
    if (this.#source !== null) this.#begin();
  }

  /** @internal */
  disconnectedCallback(): void {
    this.#endFollow();
    for (const m of this.#mics) m.end();
  }

  /** @internal */
  attributeChangedCallback(name: string, old: string | null, value: string | null): void {
    if (name === 'target') {
      // The skills offered are those that work on it.
      this.#settleSkill();
      this.#render();
      return;
    }
    if (this.#writing || old === value || !this.isConnected) return;
    this.#endFollow();
    this.#run = null;
    this.#events = [];
    this.#status = '';
    if (value !== null && value !== '' && this.#source !== null) this.#followRun(value);
    this.#render();
  }

  /** Reads the providers, and follows the `run` if there is one and none is followed. */
  #begin(): void {
    this.refreshProviders();
    this.refreshSkills();
    const id = this.run;
    if (this.#source !== null && id !== '' && this.#follow?.id !== id) this.#followRun(id);
    this.#render();
  }

  #choices(): HTMLOptionElement[] {
    return (this.#providers ?? []).map((p) => h('option', { value: p.name }, this.#messages.providerChoice(p.name, p.model)));
  }

  /** The run's events of its session on the element's target: a run over several targets has a
   * session on each; any other run's events are all its one session's. */
  #mine(): readonly AgentEvent[] {
    return (this.#run?.targets?.length ?? 1) > 1 ? ofTarget(this.#events, this.target) : this.#events;
  }

  #said(run: AgentRun | null): void {
    this.dispatchEvent(new CustomEvent('salsa-run', { detail: { run }, bubbles: true, composed: true }));
  }

  #setRun(run: AgentRun | null): void {
    const before = this.#run;
    this.#run = run;
    this.#writing = true;
    try {
      if (run === null) this.removeAttribute('run');
      else this.setAttribute('run', run.id);
    } finally {
      this.#writing = false;
    }
    if (before?.id !== run?.id || before?.state !== run?.state) this.#said(run);
  }

  #endFollow(): void {
    this.#follow?.abort.abort();
    this.#follow = null;
    this.#trouble = '';
  }

  /** Follows run `id` from its first event until it ends, the element leaves, or another is
   * followed. */
  #followRun(id: string): void {
    this.#endFollow();
    const abort = new AbortController();
    const follow = { id, abort };
    this.#follow = follow;
    this.#events = [];
    this.#following = true;
    // The message box is the run's: another run's starts empty.
    this.#pending = [];
    this.#message.value = '';
    this.#messageRefused(null);
    for (const b of [this.#wake, this.#stop, this.#pause, this.#handBack, this.#send]) busy(b, false);
    const live = () => this.#follow === follow && !abort.signal.aborted;
    void (async () => {
      let after: number | null = null;
      let wait = 0;
      while (live()) {
        const source = this.#source;
        if (source === null) return;
        let page: AgentEvents;
        try {
          page = await source.events(id, after, abort.signal);
        } catch (error) {
          if (!live()) return;
          if ((error as { retryable?: unknown } | null)?.retryable === true) {
            wait = Math.min(Math.max(2 * wait, 1000), 10_000);
            this.#trouble = this.#messages.trouble(failureText(error), wait / 1000);
            this.#render();
            await new Promise((resolve) => setTimeout(resolve, wait));
            continue;
          }
          // Refused (the run is gone, say): the follow ends, and the task form is back.
          const had = this.#run;
          this.#follow = null;
          this.#trouble = '';
          this.#events = [];
          this.#setRun(null);
          this.#status = failureText(error);
          this.#render();
          // A run asked for by the attribute and never read: the host hears that there is none.
          if (had === null) this.#said(null);
          this.#sendHeard();
          return;
        }
        if (!live()) return;
        wait = 0;
        this.#trouble = '';
        this.#events = [...this.#events, ...page.events];
        after = page.after;
        // What a press waited for has come, or hasn't: its button may be pressed again.
        if (page.events.length > 0) for (const b of [this.#wake, this.#pause, this.#handBack]) busy(b, false);
        const ended = RUN_ENDED.includes(page.run.state) && this.#events.some((e) => e.kind === 'ended');
        if (ended) this.#follow = null;
        this.#setRun(page.run);
        this.#render();
        this.#sendHeard();
        if (page.events.length > 0) {
          this.dispatchEvent(new CustomEvent('salsa-events', { detail: { run: page.run, events: page.events }, bubbles: true, composed: true }));
        }
        if (ended) return;
      }
    })();
  }

  /** Says `text` on the task, the provider, the skill or one of its inputs (null: nothing), and
   * marks the field. */
  #refused(field: 'task' | 'provider' | 'skill' | SkillInput, text: string | null): void {
    const [control, error, help] =
      field === 'task'
        ? [this.#task, this.#taskError, 'task-help']
        : field === 'provider'
          ? [this.#provider, this.#providerError, '']
          : field === 'skill'
            ? [this.#skill, this.#skillError, 'skill-help']
            : [field.input, field.error, ''];
    error.textContent = text ?? '';
    if (text === null) control.removeAttribute('aria-invalid');
    else control.setAttribute('aria-invalid', 'true');
    const described = [help, text === null ? '' : error.id].filter((id) => id !== '').join(' ');
    if (described === '') control.removeAttribute('aria-describedby');
    else control.setAttribute('aria-describedby', described);
  }

  /** Says `text` under the message box (null: nothing), and marks the box. */
  #messageRefused(text: string | null): void {
    if (text === null) {
      this.#message.removeAttribute('aria-invalid');
      this.#messageError.remove();
      this.#messageError.textContent = '';
    } else {
      this.#messageError.textContent = text;
      this.#message.setAttribute('aria-invalid', 'true');
      if (this.#messageError.parentNode !== this.#messageForm) this.#messageForm.append(this.#messageError);
    }
    this.#message.setAttribute('aria-describedby', text === null ? 'message-help' : 'message-help message-error');
  }

  /** Starts a run on the task box's words, or on `spoken` (`send`), which leaves the box as typed. */
  #startRun(spoken?: string): void {
    const source = this.#source;
    if (source === null || isBusy(this.#start) || this.#run !== null || this.#follow !== null) return;
    const m = this.#messages;
    const task = (spoken ?? this.#task.value).trim();
    // From a skill, the task is words added to it, and may be empty; each of its inputs is required.
    const skill = this.#chosen();
    this.#refused('task', task === '' && skill === null ? m.taskRequired : null);
    this.#refused('provider', null);
    this.#refused('skill', null);
    for (const input of this.#inputs) this.#refused(input, input.input.value.trim() === '' ? m.inputRequired(input.name) : null);
    this.#status = '';
    this.#render();
    if (this.#form.querySelector('[aria-invalid]') !== null) {
      if (spoken !== undefined) this.#unsent(this.#task, spoken);
      this.#toWrong();
      return;
    }
    busy(this.#start, true);
    const at = ++this.#formAt;
    const provider = this.#provider.value;
    const inputs = Object.fromEntries(this.#inputs.map((i) => [i.name, i.input.value.trim()]));
    Promise.resolve()
      .then(() => source.start({ task, target: this.target, ...(provider === '' ? {} : { provider }), ...(skill === null ? {} : { skill: skill.name, inputs }) }))
      .then(
        (run) => {
          busy(this.#start, false);
          // Another run is followed by now (the host set `run` meanwhile): that one stays.
          if (this.#run === null && this.#follow === null) {
            if (spoken === undefined) this.#task.value = '';
            for (const i of this.#inputs) i.input.value = '';
            this.#setRun(run);
            this.#followRun(run.id);
            this.#render();
            this.#log.focus();
          }
          // Words said meanwhile go to the run.
          this.#sendHeard();
        },
        (error: unknown) => {
          busy(this.#start, false);
          // Not started, the words are in the task box to read and start again.
          this.#unsent(this.#task, spoken ?? null);
          const { field, inputs: wrong } = (error ?? {}) as { field?: unknown; inputs?: unknown };
          const said: Readonly<Record<string, unknown>> = typeof wrong === 'object' && wrong !== null ? (wrong as Record<string, unknown>) : {};
          /** The refusal, on the form as it is now: on its field, on each input it names (one
           * the skill gained meanwhile is empty, which is said) or in the status line; and the
           * focus to the first field that is wrong. `unchose`: the skill was unchosen, and Skill
           * says why, which is the refusal's reason. */
          const show = (unchose: boolean) => {
            const now = this.#chosen();
            let placed = unchose;
            const on = (at: 'task' | 'provider' | 'skill' | SkillInput, text: string) => {
              this.#refused(at, text);
              placed = true;
            };
            if (!unchose) {
              for (const input of this.#inputs) {
                const why = input.input.value.trim() === '' ? m.inputRequired(input.name) : said[input.name];
                if (typeof why === 'string') on(input, why);
              }
              if (field === 'task' || (field === 'provider' && this.#providerField.isConnected) || (field === 'skill' && now !== null)) on(field, failureText(error));
            }
            // The skill changed meanwhile: its inputs are shown as they are now, and its version said.
            const changed = skill !== null && now !== null && now.version !== skill.version;
            if (changed) this.#status = m.skillChanged(now.name, now.version);
            else if (!placed) this.#status = failureText(error);
            this.#render();
            if (placed) this.#toWrong();
            // A provider refused is one the person may no longer use (removed since the list was
            // read): the choice is read again, and offers what there is now.
            if (field === 'provider') this.refreshProviders();
          };
          // A start from a skill refused for a field or an input: the skill may have changed or
          // gone meanwhile, so it is read again, and the refusal shown on the form as it is now.
          // Not on a form the person began again meanwhile (another skill chosen, another Start),
          // nor over a run followed since: the refusal isn't of what is shown by then.
          const named = typeof field === 'string' || Object.keys(said).length > 0;
          if (skill !== null && named) {
            this.#readSkills((unchose) => {
              if (at === this.#formAt && this.#run === null && this.#follow === null) show(unchose === skill.name);
            });
          } else show(false);
        },
      );
  }

  /** Does `act` on the run from `button`, busy meanwhile: done, the focus goes to the steps (the
   * button goes with what it did) and they follow; failed, the status says why. The button stays
   * busy until the run's next events when `kept`. */
  #press(button: HTMLButtonElement, act: (source: AgentSource, run: string) => Promise<unknown> | undefined, kept: boolean): void {
    const source = this.#source;
    // Before the first read answers, the run is the one followed.
    const id = this.#run?.id ?? this.#follow?.id;
    if (source === null || id === undefined || isBusy(button)) return;
    busy(button, true);
    Promise.resolve()
      .then(() => act(source, id))
      .then(
        () => {
          if ((this.#run?.id ?? this.#follow?.id) !== id) return;
          if (!kept) busy(button, false);
          this.#status = '';
          this.#following = true;
          this.#render();
          if (this.#log.isConnected) this.#log.focus();
        },
        (error: unknown) => {
          if ((this.#run?.id ?? this.#follow?.id) !== id) return;
          busy(button, false);
          this.#status = failureText(error);
          this.#render();
        },
      );
  }

  #stopRun(): void {
    this.#press(this.#stop, (source, run) => source.stop(run), false);
  }

  #wakeRun(): void {
    this.#press(this.#wake, (source, run) => source.wake?.(run), true);
  }

  #decide(approval: string, decision: 'confirm' | 'decline', button: HTMLButtonElement): void {
    // Confirm and Decline stay busy: they go once the run's events say it is decided.
    this.#press(button, (source, run) => source.decide(run, approval, decision), true);
  }

  #changeLease(op: 'pause' | 'hand_back', button: HTMLButtonElement): void {
    const session = this.watch?.session ?? sessionOf(this.#mine());
    if (session === null) return;
    this.#press(button, (source) => source.lease?.(session, op), true);
  }

  /** Sends the message box's words to the run, or `spoken` (`send`), which leaves the box as typed:
   * they join the model's next turn. They show at once on the person's side, and the box is empty
   * for the next; refused, they are back in the box. */
  #sendMessage(spoken?: string): void {
    const source = this.#source;
    const run = this.#run;
    if (source === null || source.message === undefined || run === null || isBusy(this.#send)) return;
    const text = (spoken ?? this.#message.value).trim();
    if (text === '') {
      this.#messageRefused(this.#messages.messageRequired);
      return;
    }
    this.#messageRefused(null);
    busy(this.#send, true);
    const mine = { id: ++this.#sent, text, after: this.#events.at(-1)?.seq ?? -1 };
    this.#pending.push(mine);
    if (spoken === undefined) this.#message.value = '';
    this.#following = true;
    this.#render();
    Promise.resolve()
      .then(() => source.message?.(run.id, text))
      .then(
        () => {
          if (this.#run?.id !== run.id) return;
          busy(this.#send, false);
          this.#status = '';
          this.#render();
          this.#sendHeard();
        },
        (error: unknown) => {
          if (this.#run?.id !== run.id) return;
          busy(this.#send, false);
          this.#pending = this.#pending.filter((p) => p !== mine);
          // What was typed meanwhile stays, after what wasn't sent.
          this.#unsent(this.#message, text);
          this.#messageRefused(failureText(error));
          this.#render();
        },
      );
  }

  /** New task: the task form again, with the providers read again (an admin may have set one up
   * or removed one while the run went on), the one chosen kept while it is still there. */
  #newTask(): void {
    this.#endFollow();
    this.#events = [];
    this.#status = '';
    this.#setRun(null);
    this.refreshProviders();
    this.refreshSkills();
    this.#render();
    this.focus();
  }

  /** The steps' list at its end, while it follows. `told`: the observer of its size calls. */
  #toEnd(told = false): void {
    const list = this.#log;
    if (list.getClientRects().length > 0) {
      this.#owed = false;
      if (this.#following) list.scrollTop = list.scrollHeight;
      return;
    }
    // It has no box (the element is hidden, or shows no run): nothing scrolls, so its end is owed
    // for when it has one, which the observer says. Told of no box, it will. Not told (steps drawn
    // in the frame the element was hidden in), it may never: it tells of a size that differs from
    // the last it told of, and a list hidden and shown again between two frames has the size it
    // had. So it observes anew, once: it has then told of no size, and tells of the list's box at
    // the first frame that has one. (Never from its own call: that is a loop of the observer's.)
    if (this.#owed || this.#sized === null) return;
    this.#owed = true;
    if (told) return;
    this.#sized.unobserve(list);
    this.#sized.observe(list);
  }

  #render(): void {
    const root = this.shadowRoot;
    if (root === null) return;
    const m = this.#messages;
    const source = this.#source;
    const run = this.#run;
    const followed = run !== null || this.#follow !== null;
    const running = goesOn(run);
    const focused = root.activeElement;

    // Who acts on its session, while it runs: the agent, no one, or a person.
    const mine = this.#mine();
    const watching = running ? watchIn(mine) : null;
    const lease = leaseOf(mine);
    // The session the lease is of: the watched one's, or, once a terminal run's terminal for the
    // person has ended (nothing to watch or take over), its session's, which may still be handed back.
    const leased = watching !== null ? watching.session : running && lease !== 'agent' ? sessionOf(mine) : null;
    const asks = asksOf(mine);
    const held = run !== null && run.state === 'running' && lease !== 'agent';

    // The state: a word for the eye (the pill), and its sentence for a screen reader, which shows
    // only where the word doesn't say it all (what a sleeping run waits for), as a refusal does.
    this.#heading.textContent = m.title;
    this.#heading.classList.toggle('unseen', run !== null);
    const state = run === null ? '' : held ? m.held(lease === 'person' ? 'person' : asks ? 'asks' : 'paused', watching?.kind ?? 'desktop') : m.state(run.state, run);
    const told = run?.state === 'sleeping';
    this.#stateWords.textContent = state;
    this.#stateWords.classList.toggle('unseen', !told);
    this.#statusWords.textContent = this.#status === '' || state === '' ? this.#status : ` ${this.#status}`;
    this.#statusLine.classList.toggle('unseen', !told && this.#status === '');
    this.#wake.textContent = m.wake;
    this.#stop.textContent = m.stop;
    this.#again.textContent = m.again;
    this.#pause.textContent = m.pause;
    this.#take.textContent = m.takeOver;
    this.#lease.setAttribute('aria-label', m.leaseLabel);
    const waking = run !== null && run.state === 'sleeping' && source?.wake !== undefined;
    if (!waking) busy(this.#wake, false);
    const changes = leased !== null && source?.lease !== undefined;
    const buttons = [
      changes && lease === 'agent' && watching !== null && this.#pause,
      lease !== 'person' && watching !== null && this.#takeOver !== null && this.#take,
      changes && lease !== 'agent' && this.#handBack,
    ];
    for (const b of [this.#pause, this.#handBack]) if (!buttons.includes(b)) busy(b, false);
    // Hand back is a person's who took over; after a pause alone it is Resume. What the person
    // does next is the primary action: while the agent asks for them, to take over.
    this.#handBack.textContent = (lease === 'paused' && m.resume) || m.handBack;
    this.#handBack.classList.toggle('primary', !asks || lease === 'person');
    this.#take.classList.toggle('primary', asks);
    const linked = watching !== null && this.#link !== null ? this.#link(watching) : null;
    if (linked !== null) {
      this.#watch.textContent = m.watch;
      if (this.#watch.getAttribute('href') !== linked) this.#watch.setAttribute('href', linked);
    }
    // Stop is the last thing of the head's first row, whatever else the run offers: always where
    // it was. Who acts on its session, and the link that watches it, are a row of their own.
    arrange(this.#actions, [
      this.#actionsSlot,
      waking && this.#wake,
      (running || (run === null && this.#follow !== null)) && this.#stop,
      run !== null && !running && this.#again,
    ]);
    const row = [...buttons, linked !== null && this.#watch];
    arrange(this.#lease, row);
    arrange(this.#head, [this.#heading, run !== null && this.#pill, run !== null && this.#runTask, this.#actions, row.some((b) => b !== false) && this.#lease]);
    this.#troubleLine.textContent = this.#trouble;

    const providers = this.#providers;
    this.#noProvider.textContent = m.noProvider;
    const offered = this.#skill.options.length > 1;
    this.#skillLabel.textContent = m.skill;
    this.#skillHelp.textContent = m.skillHelp;
    this.#taskLabel.textContent = this.#skill.value === '' ? m.task(this.target) : m.taskMore;
    this.#taskHelp.textContent = m.taskHelp;
    this.#providerLabel.textContent = m.provider;
    this.#start.textContent = m.start;
    const speaks = this.#speech && source?.transcribe !== undefined;
    // A microphone not pressed yet is named here; once pressed, it names itself (speak or stop).
    // (The app's build gives the words after the element first draws: `__SALSA_ELEMENTS_WORDS__`.)
    const speak = m.speech?.speak ?? '';
    for (const b of [this.#taskMic, this.#messageMic]) {
      if (b.dataset['state'] !== undefined) continue;
      b.setAttribute('aria-label', speak);
      b.title = speak;
    }
    arrange(this.#taskField, [this.#taskLabel, this.#task, speaks && this.#taskMic, this.#taskHelp, this.#taskError.textContent !== '' && this.#taskError]);
    arrange(this.#messageForm, [this.#messageLabel, this.#message, speaks && this.#messageMic, this.#send, this.#messageHelp, this.#messageError.textContent !== '' && this.#messageError]);
    arrange(this.#providerField, [this.#providerLabel, this.#provider, this.#providerError.textContent !== '' && this.#providerError]);
    arrange(this.#skillField, [this.#skillLabel, this.#skill, this.#skillHelp, this.#skillError.textContent !== '' && this.#skillError]);
    for (const i of this.#inputs) arrange(i.field, [i.field.firstElementChild, i.input, i.error.textContent !== '' && i.error]);
    arrange(this.#form, [offered && this.#skillField, ...this.#inputs.map((i) => i.field), this.#taskField, providers !== null && providers.length > 1 && this.#providerField, this.#start]);

    // What the run holds for the person's decision, and whether it takes their words.
    const holds = run !== null && running ? heldOf(this.#events, run.waiting, run.target) : null;
    const writes = running && source?.message !== undefined;
    if (run !== null) {
      const pill = pillOf(run, lease, asks);
      this.#pill.textContent = m.pill(pill);
      this.#pill.dataset['tone'] = toneOf(pill);
      this.#runTask.textContent = m.meta(run.provider, this.target === '' ? run.target : this.target);
      this.#runTask.title = m.run(run.task, run.provider, run.model);
      const used = m.tokens(run.tokens, run.budget);
      // In words, and only once they matter: while the run goes on with a quarter of its budget left, or less.
      this.#meter.textContent = used;
      this.#meter.className = running && run.tokens * 4 >= run.budget * 3 ? 'help' : 'unseen';
      this.#meter.setAttribute('aria-label', used);
      this.#meter.setAttribute('aria-valuemax', String(run.budget));
      this.#meter.setAttribute('aria-valuenow', String(Math.min(run.tokens, run.budget)));
      this.#log.setAttribute('aria-label', m.steps);
      this.#stepsHelp.textContent = m.stepsHelp;
      const ask = run.state === 'asking' ? m.reply : m.message;
      this.#messageLabel.textContent = ask;
      this.#message.placeholder = ask;
      this.#messageHelp.textContent = m.messageHelp;
      this.#send.textContent = m.send;
      this.#send.classList.toggle('primary', run.state === 'asking');
      // A message's own step has come, or the run takes no more: it is on its way no longer.
      const claimed = new Set<number>();
      this.#pending = this.#pending.filter((p) => {
        const step = this.#events.find((e) => e.kind === 'message' && e.seq > p.after && !claimed.has(e.seq));
        if (step !== undefined) claimed.add(step.seq);
        return step === undefined && writes;
      });
      // An action nobody confirmed in time: it didn't run, and the person asks again or declines.
      const lapse = holds === null && running ? (run.lapsed ?? null) : null;
      this.#drawSteps(holds?.approval ?? lapse?.approval ?? null, lapse !== null);
      if (lapse !== null) {
        if (this.#carded !== `l${lapse.approval}`) {
          // In the action's own words, as it was held; the server's where the events don't have it.
          const was = heldOf(this.#events, lapse.approval, run.target);
          const button = (name: 'askAgain' | 'decline', act: (source: AgentSource) => Promise<unknown>) => {
            const b = h('button', { type: 'button', className: name === 'decline' ? '' : 'primary', testid: `salsa-agent-${name === 'decline' ? name : 'ask-again'}` }, m[name]);
            b.addEventListener('click', () => this.#press(b, act, true));
            return b;
          };
          this.#card = h(
            'section',
            { className: 'held', role: 'group', ...piece('lapsed'), 'aria-labelledby': 'held-title' },
            h('p', { className: 'held-title', id: 'held-title' }, m.heldTitle),
            h('p', { className: 'held-what' }, shown(was === null ? lapse.text : m.heldWhat(was.what, was.on))),
            h('p', { className: 'help' }, m.lapsed),
            h('div', { className: 'confirm' }, source?.askAgain && button('askAgain', (s) => s.askAgain!(run.id)), button('decline', (s) => s.decide(run.id, lapse.approval, 'decline'))),
          );
          this.#carded = `l${lapse.approval}`;
          this.#following = true;
        }
      } else if (holds === null) {
        this.#card = null;
        this.#carded = '';
      } else if (this.#carded !== holds.approval) {
        const approval = holds.approval;
        if (holds.cut && !holds.approver && this.#whole[0] !== approval && source?.confirmation) {
          this.#whole = [approval, ''];
          source
            .confirmation(run.id, approval)
            .then((text) => {
              this.#whole = [approval, text];
              this.#carded = '';
              this.#render();
            })
            .catch(() => {
              // The card stays without Confirm, and a draw asks again no sooner than in 5 s.
              setTimeout(() => {
                if (this.#whole[0] === approval) [this.#whole, this.#carded] = [['', ''], ''];
                if (this.isConnected) this.#render();
              }, 5000);
            });
        }
        const whole = this.#whole[0] === approval ? this.#whole[1] : '';
        const more = whole || holds.more;
        const button = (decision: 'confirm' | 'decline') => {
          const b = h('button', { type: 'button', className: decision === 'confirm' ? 'primary' : '', part: decision, testid: `salsa-agent-${decision}` }, m[decision]);
          b.addEventListener('click', () => this.#decide(approval, decision, b));
          return b;
        };
        this.#card = h(
          'section',
          { className: 'held', role: 'group', ...piece('held'), 'aria-labelledby': 'held-title' },
          h('p', { className: 'held-title', id: 'held-title' }, m.heldTitle),
          h('p', { className: 'held-what', testid: 'salsa-agent-held-what' }, shown(m.heldWhat(holds.what, holds.on))),
          // All of it is above Confirm; what isn't shown whole has no Confirm here.
          more && h('pre', {}, shown(more)),
          h('p', { className: 'help' }, m.heldHelp),
          // Confirm is the first stop after the steps; the details are beside it, and open under it.
          holds.approver ? h('p', { testid: 'salsa-agent-held-approver' }, m.approver) : h('div', { className: 'confirm' }, holds.cut && !whole ? m.heldCut : button('confirm'), button('decline')),
          h('details', {}, h('summary', {}, m.details), h('pre', { testid: 'salsa-agent-held-raw' }, shown(holds.raw))),
        );
        this.#carded = approval;
        // A confirmation is shown as it comes, wherever the person had scrolled to.
        this.#following = true;
      }
      // While the agent is at work, the steps end in the word for it, which moves: a model thinks
      // for a while between steps, and nothing else shows that it does.
      if (this.#card === null && toneOf(pill) === 'info') this.#steps.dataset['at'] = m.state(run.state, run);
      else delete this.#steps.dataset['at'];
      arrange(this.#log, [this.#steps, this.#card]);
    } else {
      this.#steps.replaceChildren();
      this.#card = null;
      this.#carded = '';
    }

    arrange(root, [
      this.#head,
      run !== null && this.#meter,
      this.#statusLine,
      this.#trouble !== '' && this.#troubleLine,
      !followed && providers !== null && providers.length === 0 && this.#noProvider,
      !followed && providers !== null && providers.length > 0 && this.#form,
      ...(run === null ? [] : [this.#details, this.#stepsHelp, this.#log, writes && this.#messageForm]),
    ]);
    // A piece that went with the focus on it (Stop as the run ends, Pause as another page pauses,
    // a Confirm decided elsewhere) leaves the focus in the panel: on the steps, else as focus().
    if (focused !== null && root.activeElement === null) {
      if (this.#log.isConnected) this.#log.focus();
      else this.focus();
    }
    this.#toEnd();
  }

  /** The run's steps, as a conversation. Those already listed stay as they are (a screen reader
   * hears only the new ones). The confirmation the run waits for (`waiting`) is the card's, at
   * their foot, as is one nobody answered in time (`lapsed`); decided, it is a step. After them, the person's messages on their way. */
  #drawSteps(waiting: string | null, lapsed = false): void {
    const m = this.#messages;
    const shown = new Map<string, Element>();
    for (const li of Array.from(this.#steps.children)) shown.set((li as HTMLElement).dataset['key'] ?? '', li);
    const kept = (key: string, make: () => HTMLLIElement): Element => {
      const had = shown.get(key);
      if (had !== undefined) return had;
      const li = make();
      li.dataset['key'] = key;
      return li;
    };
    const items = agentSteps(this.#events, waiting)
      // The card of a confirmation nobody answered says so: the note of it would say it twice.
      .filter((s, i, all) => s.approval === null && !(lapsed && s.label === 'expired' && all[i - 1]?.approval != null))
      // A run started from a skill has two steps of its `started` event: its task, and the skill.
      .map((s) => kept(`${s.seq}${s.kind === 'skill' ? 's' : ''}`, () => this.#step(s)));
    const sending = this.#pending.map((p) =>
      kept(`p${p.id}`, () =>
        h(
          'li',
          { className: 'bubble me pending', part: 'step pending', testid: 'salsa-agent-pending' },
          h('span', { className: 'label unseen' }, m.step('message')),
          ' ',
          h('span', { className: 'text' }, p.text),
          h('span', { className: 'sending' }, m.sending),
        ),
      ),
    );
    // In place: a node that stays isn't moved, so the focus on it (an action's row) stays.
    arrange(this.#steps, [...items, ...sending]);
  }

  /** One step's element: whose words they are is its label, which a bubble and an action's row
   * say by their look, and so keep for a screen reader alone. */
  #step(s: AgentStep): HTMLLIElement {
    const m = this.#messages;
    // A result that failed, or that someone's decision kept from running (`refused`, quiet).
    const failed = s.as === 'result' && (s.label === 'failed' || s.label === 'refused');
    const side = s.as === 'person' ? 'bubble me' : s.as === 'agent' ? 'bubble' : s.as === 'request' ? 'bubble ask' : s.as === 'action' ? `act${s.looks ? ' look' : ''}` : s.as === 'result' ? `res${s.label === 'failed' ? ' bad' : s.text === 'done' ? ' unseen' : ''}` : 'note';
    const li = h('li', { className: side, part: `step step-${s.kind}`, testid: `salsa-agent-step-${s.kind}` });
    const seen = s.as === 'note' || failed;
    const text = s.request === null ? s.text : m.request(s.request.kind);
    // A note that is its label alone (a session open, a decision, the end) is quiet: no strong words.
    const label = h('span', { className: !seen ? 'label unseen' : failed || (text !== '' && s.kind !== 'session') ? 'label' : '' }, m.step(s.label));
    const words: Array<Node | string> = [label];
    if (failed) {
      // Salsa's sentence for its code first, then the server's words; the code itself is on
      // `data-code`, not in the words.
      if (s.code !== '') li.dataset['code'] = s.code;
      const why = s.text === '' ? [] : [' ', h('span', { className: 'why' }, s.text[0]!.toUpperCase() + s.text.slice(1))];
      words.push(' ', h('span', { className: 'text' }, m.failure(s.code), ...why));
    } else if (text !== '') {
      // The model's words, and a run's end (its summary, in the model's words), are its Markdown.
      // A session's id is no word of a person's: it is there for a screen reader and a host alone.
      words.push(' ', s.as === 'agent' || s.kind === 'ended' ? markdown(text, 'text') : h('span', { className: s.kind === 'session' ? 'text unseen' : 'text' }, text));
    }
    const event = this.#events.find((e) => e.seq === s.seq);
    const moment = event === undefined || s.kind === 'skill' ? null : (this.#moment?.(event) ?? null);
    if (moment !== null) {
      li.append(h('a', { className: 'moment', href: moment.href, tabIndex: -1, title: m.moment(moment.time), testid: 'salsa-agent-moment' }, moment.time), ' ');
    }
    if (s.action !== null) {
      // Opened, it shows its words whole (and all of what a look found): there is no more to an action.
      li.append(h('details', {}, h('summary', { tabIndex: -1 }, draw(ACTION_ICONS[s.action.kind]), ...words)));
      return li;
    }
    if (s.as === 'request') li.append(draw(icons.hand));
    li.append(...words);
    // The agent's own words of its request, after the words that say whose they are.
    if (s.request !== null) {
      li.append(' ', h('span', { className: 'words' }, m.requestWords, ' ', h('span', { testid: 'salsa-agent-request-reason' }, s.request.reason)));
    }
    return li;
  }
}

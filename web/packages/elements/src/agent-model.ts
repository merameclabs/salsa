// `<salsa-agent>`'s model, with no DOM (agent.ts draws it; agent-model.test.ts holds it): what a
// run's events say as steps, who acts on its session (the lease), what a person watches of it, the
// word its state is said in (the pill), and the action it holds for the person, in plain words.
// The package's API has its types and `agentWatch`; the rest is the element's own, tagged internal.
// (The tag isn't written out up here: tsc strips a declaration whose leading comments have it,
// and this comment leads `AgentRun`, which the package's declarations then lacked.)

/** A run, as the API's `Run` (the members the panel uses). */
export interface AgentRun {
  readonly id: string;
  readonly task: string;
  readonly target: string;
  readonly provider: string;
  readonly model: string;
  /** `starting`, `running`, `waiting`, `asking`, `sleeping`, `retrying` (its provider couldn't
   * answer, and Salsa asks it again), or how it ended: `done`, `failed`, `stopped`, `budget`,
   * `killed`. */
  readonly state: string;
  /** The confirmation it waits for, or null. */
  readonly waiting: string | null;
  /** The confirmation nobody answered in time, and its action in words: it didn't run, and the
   * run waits for the person to ask again or decline. */
  readonly lapsed?: { readonly approval: string; readonly text: string } | null;
  readonly tokens: number;
  readonly budget: number;
  /** Its targets, for a run over several (the first is `target`): its `session` and `lease`
   * events name theirs, and the panel watches and leases its own target's. */
  readonly targets?: readonly string[];
  /** While it is `sleeping`: what it waits for (the model's words) and until when (RFC 3339). */
  readonly wait?: { readonly what: string; readonly until: string } | null;
  /** For a run that is `done` though its last change failed: that change. Its pill says
   * `unfinished`, not `done`. */
  readonly failed_step?: { readonly text: string } | null;
}

/** One of a run's events, as the API's `RunEvent`. */
export interface AgentEvent {
  readonly seq: number;
  /** When (RFC 3339): what a host's `moment` reads. */
  readonly at?: string;
  readonly kind: string;
  readonly text: string;
  readonly detail: Readonly<Record<string, unknown>>;
}

/** A skill a run may start from, as the API's `Skill` (the members the panel uses). */
export interface AgentSkill {
  readonly name: string;
  readonly description: string;
  /** The names of its inputs, which a run from it fills in, each with a value. */
  readonly inputs: readonly string[];
  /** The targets it works on; none: any target. */
  readonly targets: readonly string[];
  readonly version: number;
}

/** What a person watches of a run: the id a watch joins (`join()` of `<salsa-desktop>` or
 * `<salsa-terminal>`), the kind of session it is, and the agent session's handle (the lease's). */
export interface AgentWatch {
  readonly id: string;
  readonly kind: 'desktop' | 'terminal';
  readonly session: string;
}

/** The states a run ends in. */
export const RUN_ENDED: readonly string[] = ['done', 'failed', 'stopped', 'budget', 'killed'];

/** Whether the run goes on (it hasn't ended): until then it may be stopped, and takes a message
 * from the person, whatever it waits for.
 * @internal */
export function goesOn(run: AgentRun | null): boolean {
  return run !== null && !RUN_ENDED.includes(run.state);
}

/** Who acts on a run's session: the agent, no one, or a person.
 * @internal */
export type AgentLease = 'agent' | 'paused' | 'person';

/** What an action does, which its icon says: a pointer's act (`click`), text typed (`type`), keys
 * pressed (`key`), a command run (`command`), a look at the screen (`look`), a wait (`wait`), or
 * anything else (`other`: a session opened, a file read or written).
 * @internal */
export type ActionKind = 'click' | 'type' | 'key' | 'command' | 'look' | 'wait' | 'other';

const TOOLS: Readonly<Record<string, ActionKind>> = { shell_run: 'command', shell_write: 'type', observe: 'look' };

/** The kind of an `action` event: by its tool, and for a desktop's act by the first of its
 * actions, as the event's words say it (`click at…`, `type “…”`, `press Return`, `wait 500 ms`).
 * @internal */
export function actionKind(event: AgentEvent): ActionKind {
  const tool = word(event, 'tool');
  if (tool !== 'act') return TOOLS[tool] ?? 'other';
  if (/^type /.test(event.text)) return 'type';
  if (/^press (?!the mouse)/.test(event.text)) return 'key';
  if (/^wait /.test(event.text)) return 'wait';
  return /^(\w+ )?(\w+-)?click|^(move|scroll|drag|press|release)\b/.test(event.text) ? 'click' : 'other';
}

/** One step the panel lists.
 * @internal */
export interface AgentStep {
  readonly seq: number;
  readonly kind: string;
  /** Its label's kind (`messages.step`): a result that failed is `failed`, and one the policy or a
   * person's hold on the session kept from running is `refused` (`REFUSALS`). */
  readonly label: string;
  /** Its words: of a result that failed, the server's message, its code taken off (`code`). */
  readonly text: string;
  /** A result's error code (`policy_denied`, `target_unavailable`…), which a person reads as Salsa's
   * sentence for it (`messages.failure`); '' for any other step. */
  readonly code: string;
  /** How it is drawn: the person's words (`person`), the agent's (`agent`), an action's row
   * (`action`), what came of one (`result`), the agent's request for a person (`request`), or a
   * line of the run's own (`note`). */
  readonly as: 'person' | 'agent' | 'action' | 'result' | 'request' | 'note';
  /** An action's kind, and its event's detail (the raw action; `looks` is Salsa's own mark, not the action's); null for any other step. */
  readonly action: { readonly kind: ActionKind; readonly raw: string } | null;
  /** An action that only looked, as Salsa read it: what came of it is said in short. */
  readonly looks: boolean;
  /** A confirmation's id, while the run waits for it. */
  readonly approval: string | null;
  /** The agent's request for a person a `lease` event carries, while it waits for one: its kind
   * and its words (untrusted text), shown under Salsa's sentence for the kind. */
  readonly request: { readonly kind: string; readonly reason: string } | null;
}

/** The error codes that say an action didn't run because someone decided so, not because it
 * failed: the policy's refusal, and a session a person paused or took over (the agent waits for
 * the hand-back). A result with one is `refused`, in a quiet tone.
 * @internal */
export const REFUSALS: readonly string[] = ['policy_denied', 'paused', 'control_revoked', 'observer_required'];

/** A failed result's error code and message: its text is `CODE: MESSAGE` (the API's `RunEvent`),
 * else the code is '' and the message the whole text. */
function failureOf(text: string): { code: string; message: string } {
  const m = /^([a-z][a-z0-9_]*): /.exec(text);
  return m === null ? { code: '', message: text } : { code: m[1]!, message: text.slice(m[0].length) };
}

/** A string member of an event's detail, or ''. */
function word(event: AgentEvent, member: string): string {
  const value = event.detail[member];
  return typeof value === 'string' ? value : '';
}

/** A `lease` event's request while it waits for a person, or null. A person who took the session
 * over is said as a take-over: the request is open until they hand back, but waits for no one. */
function requestOf(event: AgentEvent): AgentStep['request'] {
  if (event.detail['state'] === 'person') return null;
  const r = event.detail['request'];
  if (typeof r !== 'object' || r === null) return null;
  const { kind, reason } = r as { kind?: unknown; reason?: unknown };
  return typeof kind === 'string' && typeof reason === 'string' ? { kind, reason } : null;
}

/** The skills of `skills` a run on `target` may start from: those that name no target, or it.
 * @internal */
export function skillsOn(skills: readonly AgentSkill[], target: string): AgentSkill[] {
  return skills.filter((k) => k.targets.length === 0 || k.targets.includes(target));
}

/** The skill a `started` event names (a run started from one), as a `skill` event says the one a
 * run picks later: `NAME, version N`; '' when it names none. */
function skillOf(event: AgentEvent): string {
  const skill = event.detail['skill'];
  if (typeof skill !== 'object' || skill === null) return '';
  const { name, version } = skill as { name?: unknown; version?: unknown };
  return typeof name === 'string' && typeof version === 'number' ? `${name}, version ${version}` : '';
}

/** The steps of `events`: each but `usage` (the tokens line says it), `asking` (the state says
 * it), and the result a person's decline makes (the edge's `policy_denied` to the model: the
 * `declined` step says it, once). A confirmation carries its approval while it is the one `waiting` names; a `lease` event
 * with the agent's request for a person is that request. Of `retrying` events one after another
 * (its provider couldn't answer, again and again), the newest is the step. A run started from a
 * skill has a `skill` step after its task (of the `started` event's `seq`), which names the skill
 * and its version as the step of a skill picked later does.
 * @internal */
export function agentSteps(events: readonly AgentEvent[], waiting: string | null): AgentStep[] {
  const out: AgentStep[] = [];
  // Whether the newest decision was a decline whose call's refusal hasn't come yet: the call held
  // is sent again once decided, and said once (no `action` comes between).
  let declined = false;
  // The confirmations held for an approver, who isn't the run's person: their yes or no is said so.
  const others = new Set<string>();
  // Whether the newest action only looked: its command's exit code is an answer (`grep` found nothing).
  let looks = false;
  for (const e of events) {
    if (e.kind === 'usage' || e.kind === 'asking') continue;
    if (e.kind === 'result' || e.kind === 'action' || e.kind === 'confirmation') {
      const refusal = declined && e.kind === 'result' && e.detail['ok'] === false && failureOf(e.text).code === 'policy_denied';
      declined = false;
      if (refusal) continue;
    }
    if (e.kind === 'retrying' && out.at(-1)?.kind === 'retrying') out.pop();
    let label = e.kind;
    let text = e.text;
    let approval: string | null = null;
    let request: AgentStep['request'] = null;
    let code = '';
    if (e.kind === 'result' && e.detail['ok'] === false) {
      ({ code, message: text } = failureOf(e.text));
      label = REFUSALS.includes(code) ? 'refused' : 'failed';
      // What the message of these adds to the code's sentence is for the model: which tool to wait with.
      if (code === 'paused' || code === 'control_revoked') text = '';
    }
    if (e.kind === 'action') looks = e.detail['looks'] === true;
    // A command that ended with an error is found among those that didn't.
    if (e.kind === 'result' && !looks && word(e, 'tool') === 'shell_run' && /^exit [1-9]/.test(text)) label = 'failed';
    if (e.kind === 'resumed') {
      text = '';
      if (e.detail['held'] === true) label = 'resumed-held';
    }
    if (e.kind === 'session') text = word(e, 'handle');
    // Of the server's sentence, when Salsa asks again: which provider and why are an admin's to read.
    if (e.kind === 'retrying') text = text.replace(/^.*\. (?=Salsa )/s, '');
    // An end in the agent's last words, which are the step before it, says them once.
    if (e.kind === 'ended' && out.at(-1)?.kind === 'model' && out.at(-1)!.text === text) {
      label = 'ended-said';
      text = '';
    }
    if (e.kind === 'decided') {
      // A confirmation nobody answered in time is neither the person's yes nor their no.
      const decision = word(e, 'decision');
      label = decision === 'declined' || decision === 'expired' ? decision : 'confirmed';
      text = label === 'expired' ? '' : word(e, 'by_who');
      if (text !== '') label += '-by';
      else if (label !== 'expired' && others.has(word(e, 'approval'))) label += '-other';
      declined = decision === 'declined';
    }
    if (e.kind === 'lease') {
      request = requestOf(e);
      if (request !== null) {
        label = 'request';
        text = '';
      }
    }
    if (e.kind === 'confirmation') {
      const id = word(e, 'approval');
      approval = id !== '' && id === waiting ? id : null;
      if (word(e, 'hold') === 'approver') others.add(id);
      // Decided, it is said by its action before it and the decision after it.
      if (approval === null && out.at(-1)?.as === 'action' && out.at(-1)!.text !== '') continue;
    }
    const as = request !== null ? 'request' : e.kind === 'started' || e.kind === 'message' ? 'person' : e.kind === 'model' ? 'agent' : e.kind === 'action' || e.kind === 'result' ? e.kind : 'note';
    out.push({ seq: e.seq, kind: e.kind, label, text, code, as, action: e.kind === 'action' ? { kind: actionKind(e), raw: JSON.stringify({ ...e.detail, looks: undefined }) } : null, looks: e.kind === 'action' && looks, approval, request });
    const from = e.kind === 'started' ? skillOf(e) : '';
    if (from !== '') out.push({ seq: e.seq, kind: 'skill', label: 'skill', text: from, code: '', as: 'note', action: null, looks: false, approval: null, request: null });
  }
  return out;
}

/** The action a run holds for its person's decision.
 * @internal */
export interface AgentHeld {
  readonly approval: string;
  /** What the agent will do, in the words of the action it was held at, its first letter a
   * capital (`Click at (683, 384), type “salsa”`); the policy's words when no action said it. */
  readonly what: string;
  /** Where, when `what` doesn't say (a run over several targets says it in each action): the
   * target the held call names, else ''. */
  readonly on: string;
  /** The held call as the policy saw it (`keyboard: click 683,384 left x1 on desk-1`). */
  readonly raw: string;
  /** What the held call does besides what `what` says: a command's setup, a window, the model's
   * safety checks, a file's text; else ''. */
  readonly more: string;
  /** The events don't have all of it: it is confirmed where the whole is. */
  readonly cut: boolean;
  /** Held for an approver who isn't the run's person (approver role): not theirs to decide. */
  readonly approver: boolean;
}

/** The action the run waits for a decision on (`waiting`, its confirmation's id), from its
 * `confirmation` event and the `action` event before it; null when it waits for none. `target` is
 * the run's own: a run over several says each action's target in the action's words.
 * @internal */
export function heldOf(events: readonly AgentEvent[], waiting: string | null, target: string): AgentHeld | null {
  if (waiting === null) return null;
  let at = events.length - 1;
  while (at >= 0 && (events[at]!.kind !== 'confirmation' || word(events[at]!, 'approval') !== waiting)) at -= 1;
  if (at < 0) return null;
  const raw = events[at]!.text;
  const rest = { raw, more: word(events[at]!, 'more'), cut: !!events[at]!.detail['cut'], approver: word(events[at]!, 'hold') === 'approver' };
  // The call held is the one just said: nothing but its own action comes between.
  const said = events[at - 1]?.kind === 'action' ? events[at - 1]! : null;
  if (said === null || said.text === '') return { approval: waiting, what: raw, on: '', ...rest };
  return { approval: waiting, what: said.text[0]!.toUpperCase() + said.text.slice(1), on: word(said, 'target') !== '' ? '' : target, ...rest };
}

/** A run's state, but `unfinished` once it is done though its last change failed.
 * @internal */
export function endOf(run: AgentRun): string {
  return run.failed_step != null && run.state === 'done' ? 'unfinished' : run.state;
}

/** The word a run's state is said in, at the head of the panel: its state, but while it runs and
 * the agent doesn't act on its session, who does (`yours`: its person; `paused`: no one), or that
 * it asks for a person there (`asks`); and once it is done though its last change failed,
 * `unfinished`.
 * @internal */
export function pillOf(run: AgentRun, lease: AgentLease, asks: boolean): string {
  if (run.state !== 'running' || lease === 'agent') return endOf(run);
  return lease === 'person' ? 'yours' : asks ? 'asks' : 'paused';
}

/** A pill's tone, as Salsa's status colours: `warning` waits for the person or is
 * theirs to look at, `info` is at work, `danger` is an end short of the task, and the rest are
 * `neutral`: `done` too, which is its agent's word, and not checked.
 * @internal */
export function toneOf(pill: string): 'neutral' | 'warning' | 'danger' | 'info' {
  if (pill === 'starting' || pill === 'running') return 'info';
  if (pill === 'waiting' || pill === 'asking' || pill === 'asks' || pill === 'yours' || pill === 'unfinished') return 'warning';
  if (pill === 'failed' || pill === 'budget' || pill === 'killed') return 'danger';
  return 'neutral';
}

/** The events of the run's session on `target`, with those of no session's: a run over several
 * targets has a session on each, and its `session` and `lease` events name theirs.
 * @internal */
export function ofTarget(events: readonly AgentEvent[], target: string): AgentEvent[] {
  return events.filter((e) => {
    const named = e.detail['target'];
    return (e.kind !== 'session' && e.kind !== 'lease') || typeof named !== 'string' || named === target;
  });
}

/** Who acts on the run's session now, by its newest `lease` event: the agent until one comes.
 * @internal */
export function leaseOf(events: readonly AgentEvent[]): AgentLease {
  for (let i = events.length - 1; i >= 0; i -= 1) {
    const e = events[i]!;
    if (e.kind !== 'lease') continue;
    const state = e.detail['state'];
    if (state === 'agent' || state === 'paused' || state === 'person') return state;
  }
  return 'agent';
}

/** Whether the agent asks for a person now: its newest `lease` event carries its request, and no
 * one has taken it over.
 * @internal */
export function asksOf(events: readonly AgentEvent[]): boolean {
  for (let i = events.length - 1; i >= 0; i -= 1) {
    const e = events[i]!;
    if (e.kind === 'lease') return requestOf(e) !== null;
  }
  return false;
}

/** The run's newest `session` event, while that session is open: a run opens its session again
 * after each wait, and holds none while it waits; a restart of the server (`resumed`) ends the
 * sessions it held. */
function openedOf(events: readonly AgentEvent[]): AgentEvent | null {
  for (let i = events.length - 1; i >= 0; i -= 1) {
    const e = events[i]!;
    if (e.kind === 'sleeping' || e.kind === 'resumed') return null;
    if (e.kind === 'session') return e;
  }
  return null;
}

/** The handle of the run's session, from its newest `session` event; null before it opened, and
 * while it waits.
 * @internal */
export function sessionOf(events: readonly AgentEvent[]): string | null {
  const handle = openedOf(events)?.detail['handle'];
  return typeof handle === 'string' ? handle : null;
}

/** What a person watches of a run, from its events: a desktop's session (its `session` event's
 * handle), or on a terminal the newest terminal the runner opened for a person (a result's `watch`,
 * `HANDLE/JOB`), once there is one and until a result says its shell ended (its `ended`: nothing is
 * left to watch or take over); null otherwise.
 * @internal */
export function watchIn(events: readonly AgentEvent[]): AgentWatch | null {
  const opened = openedOf(events);
  if (opened === null) return null;
  const handle = opened.detail['handle'];
  if (typeof handle !== 'string') return null;
  if (opened.detail['desktop'] === true) return { id: handle, kind: 'desktop', session: handle };
  const gone = new Set<string>();
  for (let i = events.length - 1; i >= 0 && events[i] !== opened; i -= 1) {
    const e = events[i]!;
    if (e.kind !== 'result') continue;
    const { watch, ended } = e.detail as { watch?: unknown; ended?: unknown };
    if (typeof ended === 'string') gone.add(ended);
    if (typeof watch === 'string' && watch.startsWith(`${handle}/`)) return gone.has(watch) ? null : { id: watch, kind: 'terminal', session: handle };
  }
  return null;
}

/**
 * What a person watches of a run whose events are `events`, on `target` (for a run over several
 * targets; without it, of every event): a desktop's session, or the terminal its runner opened for
 * a person; null while there is nothing to watch (before its session opens, while it sleeps). A
 * host shows it in a `<salsa-desktop>` or `<salsa-terminal>` with `join(watch.id)`.
 */
export function agentWatch(events: readonly AgentEvent[], target?: string): AgentWatch | null {
  return watchIn(target === undefined ? events : ofTarget(events, target));
}

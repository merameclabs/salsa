// The task a person is writing in the form that starts a run (runs/new-run.tsx), kept while the page is
// open, so that leaving home or Runs loses none of its words; and its Start, whose answer can come
// seconds later (the server's store locked that long), when that form is gone. The answer goes to the
// form shown then, on whichever page; with none, the shell says a refusal over the page (`onSaid`), and
// the next form says it beside the words. A module of the entry's,
// as new-task.ts is, so that the shell and both pages share it. Each is its person's: someone else
// signed in on the same page finds nothing.

import type { Run, RunRequest, Skill } from '@salsa/api';

import { type Doubt, type KeptStart, Once } from './once.ts';

/** What the form has, as typed and chosen. */
export interface Draft {
  readonly target: string;
  readonly also: readonly string[];
  readonly provider: string;
  readonly skill: string;
  readonly values: Readonly<Record<string, string>>;
  readonly task: string;
}

/** What a Start sent, for its refusal: the skill as it was then, its inputs and the run's targets. */
export interface Sent {
  readonly skill: Skill | null;
  readonly values: Readonly<Record<string, string>>;
  readonly targets: readonly string[];
}

/** Why a Start brought no run, in a sentence, and whether it may have started one all the same: the
 * answer never came, so nobody can say. */
export interface Refusal {
  readonly why: string;
  readonly unsure: boolean;
  /** The run that an earlier Start began, when this one was refused for that. */
  readonly run?: string;
}

/** The task as it is written to storage (kept.ts): of the skill's inputs the names alone, for a value
 * may be a secret. */
export interface KeptTask {
  readonly draft: Omit<Draft, 'values'>;
  readonly inputs: readonly string[];
  readonly why: string;
  readonly start: KeptStart | null;
}

/** The form shown: what hears the answer to a Start. */
export interface StartForm {
  readonly started: (run: Run) => void;
  readonly refused: (e: unknown, sent: Sent) => void;
}

const EMPTY: Draft = { target: '', also: [], provider: '', skill: '', values: {}, task: '' };

let who = '';
let draft = EMPTY;
let starting = false;
let why = '';
let form: StartForm | null = null;
let hear: (refusal: Refusal | null) => void = () => {};
/** The Starts of the draft, each one run however often it is sent. */
const once = new Once();
/** Another Start may have started a run too: it had no answer, and the draft has changed since. */
let left = false;
let hearLeft: (left: boolean) => void = () => {};
/** Raised at each `forget`: a Start's answer is its own turn's alone. */
let turn = 0;

/** `me`'s draft, whether its Start is still on its way, and why its last was refused ('' when it
 * wasn't). */
export function draftOf(me: string): { readonly draft: Draft; readonly starting: boolean; readonly why: string } {
  if (me !== who) forget();
  who = me;
  return { draft, starting, why };
}

/** Keeps the form's draft: one with no word typed is none (the choices alone aren't kept), unless
 * it was sent (a skill that asks for no words) and hasn't been started. */
export function keep(now: Draft): void {
  const words = now.task !== '' || Object.values(now.values).some((v) => v !== '');
  draft = words || starting || why !== '' ? now : EMPTY;
}

/** The form shown now, or null as it goes. */
export function showForm(now: StartForm | null): void {
  form = now;
}

/** Starts `request` with `create`; the same one again, after no answer, is the same run. Started
 * with other words then, the earlier one is still said (`onLeft`): it may have started too. */
export function start(request: RunRequest, create: (request: RunRequest) => Promise<Run>): Promise<Run> {
  if (once.leaves(request)) sayLeft(true);
  return once.start(request, create);
}

/** Whether the last Start may have started a run, and whether the same one again is safe. */
export function doubt(): Doubt {
  return once.doubt;
}

/** Says that an earlier Start may have started a run too, or that the person has read it. */
export function sayLeft(now: boolean): void {
  left = now;
  hearLeft(now);
}

/** Tells `listener` what `sayLeft` says, and what it said last. */
export function onLeft(listener: (left: boolean) => void): () => void {
  hearLeft = listener;
  listener(left);
  return () => (hearLeft = () => {});
}

/** Waits for the answer to a Start of the draft; `words` says a failure. */
export function awaitStart(asked: Promise<Run>, sent: Sent, words: (e: unknown) => Refusal): void {
  const mine = turn;
  starting = true;
  why = '';
  hear(null);
  asked.then(
    (run) => {
      if (mine !== turn) return;
      starting = false;
      draft = EMPTY;
      form?.started(run);
    },
    (e: unknown) => {
      if (mine !== turn) return;
      starting = false;
      const refusal = words(e);
      why = refusal.why;
      if (form === null) hear(refusal);
      else form.refused(e, sent);
    },
  );
}

/** Says over the page why the draft wasn't started; null takes it back. */
export function sayRefused(refusal: Refusal | null): void {
  hear(refusal);
}

/** Tells `listener` what `sayRefused` says. */
export function onSaid(listener: (refusal: Refusal | null) => void): () => void {
  hear = listener;
  return () => (hear = () => {});
}

/** The task for storage, or null when none is typed; `unsure` says that its Start, still on its way,
 * went unanswered. */
export function packTask(unsure: string): KeptTask | null {
  if (who === '' || draft === EMPTY) return null;
  const { values, ...rest } = draft;
  return { draft: rest, inputs: Object.keys(values), why: starting ? unsure : why, start: once.pack(starting) };
}

/** `me`'s task as `packTask` gave it, its inputs to be filled in again. */
export function unpackTask(me: string, kept: KeptTask): void {
  who = me;
  draft = { ...kept.draft, values: Object.fromEntries(kept.inputs.map((name) => [name, ''])) };
  why = kept.why;
  if (kept.start !== null) once.unpack(kept.start);
}

/** Its person is signed in again: the form says that the task is `back`, or `unsure` whether it
 * started, and with `again` which inputs to fill in. */
export function sayBack(back: string, unsure: string, again: ((names: string) => string) | null): void {
  if (who === '' || draft === EMPTY || starting) return;
  const names = Object.keys(draft.values).filter((name) => draft.values[name] === '');
  const said = once.doubt === 'none' ? back : once.doubt === 'safe' ? unsure : why;
  why = again === null || names.length === 0 ? said : `${said} ${again(names.join(', '))}`;
}

/** Signed out: the next person here finds none of it, and no answer still on its way is theirs, the
 * same person signed in again among them. */
export function forget(): void {
  turn++;
  who = '';
  draft = EMPTY;
  starting = false;
  why = '';
  once.forget();
  hear(null);
  sayLeft(false);
}

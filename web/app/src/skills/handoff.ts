// What one page hands the next as it goes there, taken once: the draft a session's Teach a skill
// made, for the Skills page's New skill dialog; an ended run's skill, for the same dialog to
// improve; and a skill, for Runs' New task to start from. Nothing else keeps them: a reload loses
// them. And the changes to a skill that aren't saved yet, which a sign-in gives back (kept.ts).

import type { Run, SkillDraft } from '@salsa/api';

import { go } from '../navigate.ts';
import { href } from '../routes.ts';

/** A draft the model wrote, with what it couldn't tell. */
export type Drafted = NonNullable<SkillDraft['draft']> & { readonly questions: readonly string[] };

/** A skill to improve after `run`. */
export interface Improving {
  readonly skill: string;
  readonly run: string;
  /** The version of the skill the run had. */
  readonly version: number;
}

function handoff<T>(): readonly [(what: T) => void, () => T | null] {
  let held: T | null = null;
  return [
    (what) => {
      held = what;
    },
    () => {
      const what = held;
      held = null;
      return what;
    },
  ];
}

export const [handDraft, takeDraft] = handoff<Drafted>();
const [handImproving, takeImproving] = handoff<Improving>();
export { takeImproving };
/** Opens the Skills page to improve the skill of the ended `run`. */
export function improveAfter({ id, skill }: Pick<Run, 'id' | 'skill'>): void {
  const { name, version } = skill!;
  handImproving({ skill: name, run: id, version });
  go(href({ view: 'skills' }));
}
/** A skill's name. */
export const [handStart, takeStart] = handoff<string>();

/** What the dialog has of a skill that isn't saved: what kept.ts holds and writes to storage. */
export interface KeptEdit {
  /** The skill it changes; null: a new one. */
  readonly skill: string | null;
  readonly version: number;
  /** The fields' texts as the dialog opened, and as they are. */
  readonly from: Readonly<Record<string, string>>;
  readonly texts: Readonly<Record<string, string>>;
  /** What the person tells the model, what it asked, and their answers. */
  readonly words: string;
  readonly questions: readonly string[];
  readonly answers: readonly string[];
  readonly draft: Drafted | null;
  readonly after: Improving | null;
}

let edit: KeptEdit | null = null;
let held = false;

/** The dialog's changes now, or null as it closes; while signed out, what it had then stays. */
export function keepEdit(now: KeptEdit | null): void {
  if (!held) edit = now;
}
/** Holds the changes from now on (signed out), or no longer; `now` puts others in their place. */
export function holdEdit(on: boolean, now: KeptEdit | null = edit): void {
  held = on;
  edit = now;
}
export function heldEdit(): KeptEdit | null {
  return edit;
}
export function forgetEdit(): void {
  edit = null;
}

// Skills with no DOM: the names a field holds and what is wrong with them, and the
// body of a run started from a skill, as the runs view's Start a run sends it.

import type { RunRequest, Skill } from '@salsa/api';

import { t } from '../messages/index.ts';

/** Names typed with spaces or commas between them, once each, in the order typed. */
export function namesOf(text: string): string[] {
  return [...new Set(text.split(/[\s,]+/).filter((n) => n !== ''))];
}

/** The rule of a skill's name, a target's and a role's (the server's). */
export const NAME = /^[a-z0-9][a-z0-9-]{0,62}$/;
/** The rule of an input's name (the server's). */
export const INPUT = /^[a-z][a-z0-9_]{0,31}$/;
/** The server's limits: the most characters of a description, of instructions, of what a
 * person says of a task and of a run's input, and the most inputs, targets and roles a skill names. */
export const LIMITS = { description: 280, instructions: 20_000, about: 4000, input: 1000, inputs: 16, targets: 8, roles: 64 } as const;

/** An input's name from the words a person gave it (`Change number`: `change_number`): what the
 * rule allows of them, which is nothing when they hold no letter. */
export function inputName(words: string): string {
  return words
    .normalize('NFKD')
    .toLowerCase()
    .replace(/[\u0300-\u036f]/g, '')
    .replace(/[^a-z0-9]+/g, '_')
    .replace(/^[^a-z]+|_+$/g, '');
}

/** A line a change adds, takes away, or puts elsewhere. */
export interface LineChange {
  readonly kind: 'added' | 'removed' | 'moved';
  readonly line: string;
}

/** The most steps compared of two texts, each line of one with each of the other: past it (a text
 * of thousands of lines) every line that isn't at their same start or end counts as changed. */
const COMPARED = 4_000_000;

/** What changes from the instructions `was` to `now`, in their order: a line that went at one
 * place and came at another is moved, and one said twice now is added once. A step's number is no
 * part of its line: one more step renumbers those after it. */
export function lineChanges(was: string, now: string): LineChange[] {
  const lines = (text: string) => text.split('\n').map((l) => l.trim().replace(/^\d+\.\s+/, '')).filter((l) => l !== '');
  const [a, b] = [lines(was), lines(now)];
  while (a.length > 0 && a[0] === b[0]) [a, b].forEach((l) => l.shift());
  while (a.length > 0 && a.at(-1) === b.at(-1)) [a, b].forEach((l) => l.pop());
  // How many lines both have in the same order, from each place on: those stay.
  const kept: Uint16Array[] = [];
  const same = (i: number, j: number) => kept[i]?.[j] ?? 0;
  if (a.length * b.length <= COMPARED)
    for (let i = a.length; i-- > 0; ) {
      const row = (kept[i] = new Uint16Array(b.length));
      for (let j = b.length; j-- > 0; ) row[j] = a[i] === b[j] ? same(i + 1, j + 1) + 1 : Math.max(same(i + 1, j), same(i, j + 1));
    }
  const changes: { kind: LineChange['kind'] | null; line: string }[] = [];
  for (let i = 0, j = 0; i < a.length || j < b.length; ) {
    if (a[i] === b[j]) {
      i++;
      j++;
    } else if (i < a.length && same(i + 1, j) >= same(i, j + 1)) changes.push({ kind: 'removed', line: a[i++]! });
    else changes.push({ kind: 'added', line: b[j++]! });
  }
  // One that went and came again is moved, said where it is now.
  for (const c of changes) {
    const from = c.kind === 'added' && changes.find((g) => g.kind === 'removed' && g.line === c.line);
    if (from) [c.kind, from.kind] = ['moved', null];
  }
  return changes.filter((c): c is LineChange => c.kind !== null);
}

/** What the person says to the model that rewrites a skill: each question it asked that they
 * answered, with the answer, then their own words. Empty when they said nothing. */
export function aboutOf(questions: readonly string[], answers: readonly string[], words: string): string {
  const said = questions.flatMap((q, i) => ((answers[i] ?? '').trim() === '' ? [] : [t('skills.answered', { question: q, answer: answers[i]!.trim() })]));
  return [...said, words.trim()].filter((x) => x !== '').join('\n\n');
}

/** The characters of `text`, as the server counts them (code points). */
export function lengthOf(text: string): number {
  return [...text].length;
}

/** What is wrong with a text of more than `most` characters; null: nothing. */
export function longOf(text: string, most: number): string | null {
  const count = lengthOf(text);
  return count > most ? t('skills.long', { most, count }) : null;
}

/** What is wrong with a list of names, so that the dialog says it in its own words before the
 * server refuses it in the API's: the first name `rule` refuses, else that they are more than
 * `most`; null when nothing is. */
export function wrongNames(names: readonly string[], rule: RegExp, most: number): { readonly bad: string } | { readonly most: number } | null {
  const bad = names.find((n) => !rule.test(n));
  if (bad !== undefined) return { bad };
  return names.length > most ? { most } : null;
}

/** The first of `order` that `errors` has: the field the focus goes to. */
export function firstOf<K extends string>(order: readonly K[], errors: Readonly<Partial<Record<K, unknown>>>): K | null {
  return order.find((k) => errors[k] !== undefined) ?? null;
}

export interface InputFault {
  readonly name: string;
  readonly fault: 'empty' | 'long';
  readonly length: number;
}

/** What is wrong with the inputs of `skill` as `values` fill them in, in the skill's order: one
 * left empty, or one of more than the server's most characters (`length` of them). */
export function inputFaults(skill: Skill, values: Readonly<Record<string, string>>): InputFault[] {
  const faults: InputFault[] = [];
  for (const name of skill.inputs) {
    const length = lengthOf((values[name] ?? '').trim());
    if (length === 0) faults.push({ name, fault: 'empty', length });
    else if (length > LIMITS.input) faults.push({ name, fault: 'long', length });
  }
  return faults;
}

/** The targets `where` (a run's, as sent) that `skill` as it is now doesn't work on, of those the
 * person may use (`targets`): none when it names no target. */
export function lostTargets(skill: Skill | null, targets: readonly { readonly name: string }[], where: readonly string[]): string[] {
  const allowed = targetsFor(skill, targets).map((x) => x.name);
  return where.filter((name) => !allowed.includes(name));
}

/** The targets a run from `skill` may start on, of those the person may use: the skill's, when it
 * names some, else every one. */
export function targetsFor<T extends { readonly name: string }>(skill: Skill | null, targets: readonly T[]): readonly T[] {
  if (skill === null || skill.targets.length === 0) return targets;
  return targets.filter((x) => skill.targets.includes(x.name));
}

/** `run_create`'s body for `task` and `where` (a target or targets), from `skill` with its inputs
 * filled in, when there is one: only its own inputs, trimmed. */
export function runRequest(task: string, where: { readonly target: string } | { readonly targets: string[] }, skill: Skill | null, values: Readonly<Record<string, string>>, provider: string): RunRequest {
  const chosen = provider === '' ? {} : { provider };
  if (skill === null) return { task, ...where, ...chosen };
  const inputs = Object.fromEntries(skill.inputs.map((name) => [name, (values[name] ?? '').trim()]));
  return { skill: skill.name, inputs, ...(task === '' ? {} : { task }), ...where, ...chosen };
}

/** What a run's inputs say after the server refused it, against `skill` as it is now (read again):
 * `required(name)` for each of its inputs `values` leaves empty (one it gained), and the server's
 * error of each other one it still has. An input it lost has none: the form no longer shows or sends it.
 * `unplaced` is the server's errors of inputs `skill` doesn't have, `NAME: detail`. */
export function inputErrorsNow(
  skill: Skill,
  values: Readonly<Record<string, string>>,
  server: Readonly<Record<string, string>>,
  required: (name: string) => string,
): { readonly errors: Readonly<Record<string, string>>; readonly unplaced: readonly string[] } {
  const errors: Record<string, string> = {};
  for (const name of skill.inputs) {
    const said = server[name];
    if ((values[name] ?? '').trim() === '') errors[name] = required(name);
    else if (said !== undefined) errors[name] = said;
  }
  const unplaced = Object.entries(server)
    .filter(([name]) => !skill.inputs.includes(name))
    .map(([name, detail]) => `${name}: ${detail}`);
  return { errors, unplaced };
}

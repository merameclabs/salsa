// What a run submitted or changed, with no DOM, for the person who judges it (result.tsx): each act of
// its trajectory that sent what was typed, with the screen the agent was shown after it.
//
// Which act submits is a reading of the inputs, for a person's eye and no more: a press (a click or
// Return) after something was typed, but not an address, nor the press that only goes to the next field.

import { type Trajectory, pointerMarks } from '../trajectory.ts';

export interface Change {
  /** When, in ms from the recording's start. */
  readonly tMs: number;
  /** What was typed since the change before. */
  readonly typed: readonly string[];
  /** The screen after it: its SHA-256. */
  readonly sha: string;
  /** Where on it the act pressed last, across and down, as fractions of its width and height. */
  readonly x: number;
  readonly y: number;
}

interface Input {
  readonly type?: unknown;
  readonly keys?: unknown;
  readonly text?: unknown;
}

/** What stands for a value typed by a `type_secret`, which no record has. */
const HIDDEN = { type: 'type', text: '•••' };

const isReturn = (a: Input) => a.type === 'key' && /^(return|enter|kp_enter)$/i.test(String(a.keys));

/** The changes of `trajectory`, in order. The last screen the agent saw always ends them: with no
 * submission (a run that only read, or only clicked) it is all there is. */
export function changesOf({ entries }: Trajectory): Change[] {
  const marks = pointerMarks(entries);
  const calls = entries.flatMap((e) => (e.kind === 'call' && e.outcome === 'complete' ? [e] : []));
  const inputs = calls.map((e): Input[] => {
    const actions = (e.arguments as { actions?: unknown } | null)?.actions;
    if (!Array.isArray(actions)) return [];
    return (actions as Input[]).map((a) => (a?.type === 'type_secret' ? HIDDEN : a)).filter((a) => a?.type === 'type' || a?.type === 'click' || a?.type === 'key');
  });
  const changes: Change[] = [];
  let typed: string[] = [];
  let last: Change | null = null;
  calls.forEach((e, k) => {
    const did = inputs[k]!;
    did.forEach((a, n) => {
      if (a.type !== 'type') return;
      const text = String(a.text ?? '');
      // An address goes in the bar and is sent at once: no change.
      if (/^\w+:\/\/\S+$/.test(text) && (did[n + 1] === undefined || isReturn(did[n + 1]!))) return;
      typed.push(text);
    });
    const sha = e.images.at(-1);
    if (sha === undefined) return;
    const end = did.at(-1);
    const next = inputs.slice(k + 1).find((i) => i.length > 0)?.[0];
    const mark = marks.findLast((m) => m.call === e.call);
    last = { tMs: e.tMs, typed, sha, x: mark?.x ?? 0, y: mark?.y ?? 0 };
    if (typed.length > 0 && end !== undefined && (end.type === 'click' || isReturn(end)) && next?.type !== 'type') {
      changes.push(last);
      typed = [];
    }
  });
  // An image of a part of the screen (a closer look) isn't told from a whole one: the newest either way.
  if (last !== null && changes.at(-1)?.sha !== (last as Change).sha) changes.push(last);
  return changes;
}

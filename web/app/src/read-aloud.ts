// Read aloud: the agent's words said to the person in the
// browser's own voice (`speechSynthesis`: nothing leaves the browser, and no provider is needed),
// so that their eyes stay on the screen. The agent panel's toggle turns it on and off
// (workspace/agent.tsx), and says its run's new words (workspace/agent-aloud.ts); this module is
// what the whole app shares:
//
// - **The preference** is the person's, kept in this browser (localStorage `salsa.read-aloud`,
//   `on` or no key) as the theme is, so that it holds across a reload; every panel follows it.
// - **The voice:** each line is an utterance of its own, which the browser queues after those it
//   is saying, so that a new one interrupts nothing; turned off, `cancel()` silences it at once,
//   with what was queued.
// - **A run that needs the person, said:** while it is on, another of their runs that comes to need
//   them (a confirmation, a request for a person, a reply) is said in one short line that names it
//   by its task's first words, from the poller the Runs view uses (confirms/waiting.ts). A run a
//   shown panel reads (`reading`) is said there in its own words instead; what needed the person
//   when it was turned on, or at the poller's first read, is said by nothing.

import { type Waiting, onWaiting, waiting } from './confirms/waiting.ts';
import { t } from './messages/index.ts';
import { lists } from './runs/model.ts';
import { taskWords } from './workspace/agent-model.ts';

export const READ_ALOUD_KEY = 'salsa.read-aloud';

/** The browser's voice, if it has one: without it there is nothing to turn on. */
export function voice(): SpeechSynthesis | null {
  return typeof speechSynthesis === 'undefined' ? null : speechSynthesis;
}

let on = ((): boolean => {
  try {
    return typeof localStorage !== 'undefined' && localStorage.getItem(READ_ALOUD_KEY) === 'on';
  } catch {
    // Storage refused (a sandboxed frame, say): off.
    return false;
  }
})();
const listeners = new Set<(on: boolean) => void>();

/** Whether Read aloud is on (and the browser can speak). */
export function readAloud(): boolean {
  return on && voice() !== null;
}

/** Turns Read aloud on or off, and keeps it; off silences what is said and queued at once. */
export function setReadAloud(next: boolean): void {
  on = next;
  try {
    if (next) localStorage.setItem(READ_ALOUD_KEY, 'on');
    else localStorage.removeItem(READ_ALOUD_KEY);
  } catch {
    // Not kept, but followed.
  }
  if (!next) silence();
  needed = next ? needLines(waiting()) : null;
  for (const listener of listeners) listener(next);
}

/** Calls `listener` at each change of the preference; returns its removal. */
export function onReadAloud(listener: (on: boolean) => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

/** Says `text`, after what is being said, while Read aloud is on. */
export function say(text: string): void {
  const v = voice();
  if (!readAloud() || v === null || text.trim() === '') return;
  const line = new SpeechSynthesisUtterance(text);
  line.lang = document.documentElement.lang || 'en';
  v.speak(line);
}

/** Stops what is being said, and what was queued. */
export function silence(): void {
  voice()?.cancel();
}

/** The runs whose words a shown agent panel reads: the announcer leaves them to it. */
const reading = new Set<string>();

/** Says that a shown panel reads run `id`'s words; returns the end of it. */
export function readingRun(id: string): () => void {
  reading.add(id);
  return () => reading.delete(id);
}

/** The kinds of need a line says: what the person answers. A run paused, or one whose session they
 * hold, waits for what they did themselves. */
const SAID = ['confirm', 'request', 'reply'] as const;

/** What the person is needed for, by run: `RUN NEED` for each run that needs them for one of the
 * kinds said (a confirmation by its id, so that the next one is new), with its line. */
export function needLines(w: Waiting): Map<string, { readonly run: string; readonly line: string }> | null {
  if (w.state !== 'ready') return null;
  const out = new Map<string, { readonly run: string; readonly line: string }>();
  for (const { run, need } of lists(w.runs, w.sessions).needs) {
    if (need === null || !(SAID as readonly string[]).includes(need.kind)) continue;
    const key = `${run.id} ${need.kind === 'confirm' ? need.approval : need.kind}`;
    out.set(key, { run: run.id, line: t(`agent.aloud.need.${need.kind as (typeof SAID)[number]}`, { task: taskWords(run.task) }) });
  }
  return out;
}

/** The lines of what needs the person `now` and didn't `before`, but of the runs in `skip`. */
export function newNeeds(before: ReturnType<typeof needLines>, now: ReturnType<typeof needLines>, skip: ReadonlySet<string>): string[] {
  if (before === null || now === null) return [];
  return [...now].filter(([key, need]) => !before.has(key) && !skip.has(need.run)).map(([, need]) => need.line);
}

/** What needed the person at the last read, while Read aloud is on (null: nothing read yet). */
let needed: ReturnType<typeof needLines> = null;

/** Follows what waits, and says each run that comes to need the person; returns the end of it. */
export function announceNeeds(): () => void {
  needed = on ? needLines(waiting()) : null;
  return onWaiting((w) => {
    if (!on) return;
    const now = needLines(w);
    for (const line of newNeeds(needed, now, reading)) say(line);
    needed = now;
  });
}

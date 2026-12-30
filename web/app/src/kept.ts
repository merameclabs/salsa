// What a person typed survives a sign-in: the task not yet started (runs/draft.ts) and the changes to
// a skill not yet saved (skills/handoff.ts), once a call finds the browser signed out. While the page
// only shows its sign-in they stay in memory, shown nowhere, however long that is. Signing in with an
// identity provider leaves the page, so as the document goes they are written to the tab's own
// sessionStorage, for at most `MOST` from then, and the page that comes back takes them out at once.
// A reload onto a new version of the app (views/chunk.tsx) writes them too.
//
// They are one person's: anyone else signed in here finds nothing. A sign-out, in any tab, ends them:
// it leaves its time in localStorage, and what was typed under a sign-in from before it is dropped,
// as it is when the browser won't say. Never written: the values of a skill's inputs, any of which
// may be a secret.

import { t } from './messages/index.ts';
import { type KeptTask, forget as forgetTask, packTask, sayBack, unpackTask } from './runs/draft.ts';
import { type KeptEdit, forgetEdit, heldEdit, holdEdit } from './skills/handoff.ts';

const KEPT = 'salsa.kept';
const SIGNED_OUT = 'salsa.signed-out';
/** How long what was written waits for its person. */
const MOST = 30 * 60_000;

interface Kept {
  readonly v: 1;
  readonly who: string;
  /** When it was written, and when the sign-in it was typed under was found. */
  readonly at: number;
  readonly since: number;
  readonly task: KeptTask | null;
  readonly edit: KeptEdit | null;
}

/** Who was last signed in here ('': nobody yet), since when, and whether they no longer are. */
let who = '';
let since = 0;
let out = true;
/** What is held came from storage: without its inputs' values. */
let stored = false;

/** A sign-out begins: what was typed before it is nobody's, in every tab. */
export function stampSignOut(): void {
  try {
    localStorage.setItem(SIGNED_OUT, String(Date.now()));
  } catch {
    // No storage: `signedOutSince` can't read it either.
  }
}

function signedOutSince(then: number): boolean {
  try {
    return Number(localStorage.getItem(SIGNED_OUT) ?? -1) >= then;
  } catch {
    return true;
  }
}

/** Signed out here: nothing is kept. */
export function forgetKept(): void {
  forgetTask();
  forgetEdit();
  stored = false;
}

/** A call found the browser signed out: what is typed is held for its person. */
export function nowSignedOut(): void {
  if (out) return;
  out = true;
  holdEdit(true);
  if (signedOutSince(since)) forgetKept();
}

/** `me` is signed in: what was held is given back to them, or dropped. */
export function nowSignedIn(me: string): void {
  if (!out && who === me) return;
  if (who !== '') {
    if (who !== me || signedOutSince(since)) forgetKept();
    else sayBack(t('runs.kept'), t('runs.unsure'), stored ? (names) => t('runs.kept.inputs', { names }) : null);
  }
  who = me;
  since = Date.now();
  out = false;
  stored = false;
  holdEdit(false);
}

/** Writes what is typed, as the document goes. */
export function keepAcross(): void {
  const task = packTask(t('runs.unsure'));
  const edit = heldEdit();
  if (who === '' || (task === null && edit === null) || signedOutSince(since)) return;
  const kept: Kept = { v: 1, who, at: Date.now(), since, task, edit };
  try {
    sessionStorage.setItem(KEPT, JSON.stringify(kept));
  } catch {
    // No storage, or none left: what was typed goes with the page.
  }
}

/** Takes what the last document wrote out of the storage. */
function take(): Kept | null {
  try {
    const text = sessionStorage.getItem(KEPT);
    sessionStorage.removeItem(KEPT);
    const kept = JSON.parse(text ?? 'null') as Kept | null;
    const age = Date.now() - (kept?.at ?? 0);
    return kept?.v === 1 && age >= 0 && age <= MOST ? kept : null;
  } catch {
    return null;
  }
}

/** As the page starts: holds what the last document wrote, and writes in its turn as this one goes
 * signed out. */
export function startKeeping(page: Pick<EventTarget, 'addEventListener'> = window): void {
  const kept = take();
  if (kept !== null) {
    who = kept.who;
    since = kept.since;
    stored = true;
    if (kept.task !== null) unpackTask(who, kept.task);
    holdEdit(true, kept.edit);
  }
  page.addEventListener('pagehide', () => {
    if (out) keepAcross();
  });
  // Come back to with Back, the document still has it in memory.
  page.addEventListener('pageshow', (e) => {
    if ((e as PageTransitionEvent).persisted) take();
  });
}

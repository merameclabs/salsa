// What the one form that starts a run (runs/new-run.tsx) reads before it can say anything: the
// first page of the person's targets (never the whole inventory; its
// picker searches the server for the rest), the providers and the skills.
//
// On a page that starts on home they are asked as the page starts, beside `me` (main.tsx), rather
// than once home has drawn, so that home's task box has its first picture in home's first frame or
// the one after: its sentence is home's largest paint on a server with no
// provider. They are the page's own reads, never what an earlier visit saw: the box never shows
// what was so and no longer is. The first box placed takes them; a navigation first drops them.
// Home's own list of targets (views/home.tsx) takes the same first page, once, rather than asking
// for it again: home loads with one page of targets asked for.

import type { ProviderList, Skill, Target, TargetList } from '@salsa/api';

import { api, isCode } from '../api.ts';
import { onNavigate } from '../navigate.ts';

/** The form's choices, as read. */
export interface ChoicesRead {
  /** The first page of the person's targets, as home's list asks for it. */
  readonly targets: readonly Target[];
  /** Whether they have more than that page. */
  readonly more: boolean;
  readonly providers: ProviderList['items'];
  /** Whether the person may say the task aloud. */
  readonly speech: boolean;
  readonly skills: readonly Skill[];
}

/** The first page of the targets the person may use, as home's list asks for it. */
export const readTargets = (): Promise<TargetList> => api.targetList({});

/** The targets of `names` (a skill's: at most 8) that the person may use, in that order, each asked
 * for alone (`target_get`). One the server can't say (the network) counts as usable: Start's
 * answer says. */
export function usableTargets(names: readonly string[]): Promise<Target[]> {
  return Promise.all(
    names.map((name) =>
      api.targetGet(name).then(
        (x): Target | null => ({ name: x.name, kind: x.kind, host: null, group: null }),
        (e: unknown): Target | null => {
          if (isCode(e, 404)) return null;
          if (isCode(e, 401)) throw e;
          return { name, kind: 'ssh', host: null, group: null };
        },
      ),
    ),
  ).then((all) => all.filter((x): x is Target => x !== null));
}

/** The three reads. The skills are a choice the form offers: a failure to read them leaves it
 * without. */
export function readChoices(first: Promise<TargetList> = readTargets()): Promise<ChoicesRead> {
  const skills = api.skillList().then(
    (l) => l.items,
    () => [],
  );
  return Promise.all([first, api.providerList(), skills]).then(([page, list, items]) => ({ targets: page.items, more: page.next_cursor !== null, providers: list.items, speech: list.speech, skills: items }));
}

/** The reads asked as the page started, and their answer once it is there, with when (ms). */
interface Early {
  readonly promise: Promise<ChoicesRead>;
  value: ChoicesRead | undefined;
  at: number;
}

/** How long an early answer stays the box's: home drawn later than that (`me` failed, and Retry
 * came much later) reads again. */
export const EARLY_FRESH_MS = 10_000;

let early: Early | null = null;
/** The first page asked as the page started, for home's list, until it takes it. */
let earlyPage: { readonly promise: Promise<TargetList>; at: number } | null = null;

/** Asks for the choices now, for the home the page starts on. */
export function readChoicesEarly(): void {
  const page = readTargets();
  const read: Early = { promise: readChoices(page), value: undefined, at: 0 };
  read.promise.then(
    (value) => {
      read.value = value;
      read.at = Date.now();
    },
    // Taken, it is asked again; never taken (signed out), nobody waits for it.
    () => {},
  );
  early = read;
  const shared = { promise: page, at: 0 };
  page.then(
    () => {
      shared.at = Date.now();
    },
    () => {},
  );
  earlyPage = shared;
  const off = onNavigate(() => {
    early = null;
    earlyPage = null;
    off();
  });
}

/** The choices asked as the page started, once: their answer when it is there, and the read. A
 * read that failed is asked again (signed out then, the person has signed in since). Null when
 * none was asked, it was taken, the page went elsewhere first, or the answer is no longer fresh. */
export function takeEarlyChoices(): { readonly value: ChoicesRead | undefined; readonly promise: Promise<ChoicesRead> } | null {
  const read = early;
  early = null;
  if (read === null || (read.value !== undefined && Date.now() - read.at > EARLY_FRESH_MS)) return null;
  return { value: read.value, promise: read.promise.catch(() => readChoices()) };
}

/** The first page of the person's targets asked as the page started, for home's list: once. A
 * read that failed is asked again. Null when none was asked, the page went elsewhere first, or the
 * answer is no longer fresh. */
export function takeEarlyTargets(): Promise<TargetList> | null {
  const page = earlyPage;
  earlyPage = null;
  if (page === null || (page.at !== 0 && Date.now() - page.at > EARLY_FRESH_MS)) return null;
  return page.promise.catch(() => readTargets());
}

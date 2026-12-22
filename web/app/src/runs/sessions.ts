// What the runs view watches of a run, with no DOM: a run's watch, and a run's sessions as the view
// lists them. A module of its own, so that it is in the runs view's
// chunk and not in the app's entry (runs/model.ts is in the entry, for the banner's count).

import type { AgentSession, Run } from '@salsa/api';

import { type Watch, ended } from '../workspace/agent-model.ts';

/** A run's sessions as the view lists them, for a run over several targets:
 * each target in the run's order, with what a watch of it joins
 * while its session is open (as `watchOf`), and its newest session's recording once one opened. */
export function sessionsOf(run: Run, open: readonly AgentSession[]): { readonly target: string; readonly watch: Watch | null; readonly recording: string | null }[] {
  return run.targets.map((target) => {
    const newest = [...run.sessions].reverse().find((s) => s.target === target) ?? null;
    const live = newest === null || ended(run) ? undefined : open.find((s) => s.handle === newest.handle);
    let watch: Watch | null = null;
    if (newest !== null && live !== undefined) {
      if (newest.kind === 'desktop') watch = { id: newest.handle, kind: 'desktop' };
      else if (live.jobs[0] !== undefined) watch = { id: live.jobs[0].watch, kind: 'terminal' };
    }
    return { target, watch, recording: newest?.recording ?? null };
  });
}

/** What a watch of the run joins, while it runs with its session open: its desktop, or on a
 * terminal the newest terminal its runner opened for the person, which
 * its session lists among its tty jobs; null while a terminal's run has none, its steps being in
 * its target's agent panel. */
export function watchOf(run: Run, session: AgentSession | null = null): Watch | null {
  if (run.session === null || ended(run)) return null;
  if (run.kind === 'desktop') return { id: run.session, kind: 'desktop' };
  const job = session?.handle === run.session ? session.jobs[0] : undefined;
  return job === undefined ? null : { id: job.watch, kind: 'terminal' };
}

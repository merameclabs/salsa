// The agent panel's other sessions of a run over several targets, with
// no DOM: a module of its own, so that it is in the workspace's chunk (the person's views') and not
// in the app's entry (agent-model.ts is in the entry).

import { type Watch, ENDED } from './agent-model.ts';

/** The run's other sessions, for a run over several targets: each of its
 * targets but `target` (the panel's own), in the run's order, with what a person watches there
 * while it is open (a desktop's session, or a terminal its runner opened for them), else null.
 * `watch` says what a person watches of the events' session on a target: @salsa/elements'
 * `agentWatch`, which the panel gives (this module loads no element, so that node can test it). */
export function othersOf<Event>(
  run: { readonly state: string; readonly targets?: readonly string[] },
  events: readonly Event[],
  target: string,
  watch: (events: readonly Event[], target: string) => Watch | null,
): { readonly target: string; readonly watch: Watch | null }[] {
  const over = (ENDED as readonly string[]).includes(run.state);
  return (run.targets ?? []).filter((t) => t !== target).map((t) => ({ target: t, watch: over ? null : watch(events, t) }));
}

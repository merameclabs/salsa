// The keyboard in a target's agent panel, with no DOM: a run's Reply and
// Steps (the Inbox, the Runs view) open its target's route with `?focus=agent`, and the shell asks
// that target's tab to show its agent panel with the focus in it, rather than in the session, where
// a reply typed would go to the host's shell or desktop.
//
// The shell asks at each such navigation (`askAgentFocus`), before the workspace's module may have
// loaded: a tab that opens claims the request as it first renders (`claimAgentFocus`), an open one
// hears it (`onAgentFocusAsked`). The request is used once; one no tab took is dropped at the next
// navigation (`forgetAgentFocus`), so that a later plain open of the target keeps the session's
// focus.
//
// A request names the run it is for, when the link did (`&run=`): the panel shows that run, which
// needn't be the target's newest (a run sleeps for days while another starts).

/** What a request asks of a target's agent panel: the run it shows (`null`: the target's newest). */
export interface AgentFocus {
  readonly run: string | null;
}

/** The targets whose next tab is to put the focus in its agent panel, each with its request. */
const pending = new Map<string, AgentFocus>();
/** The open targets' tabs, each with what it does when the focus is asked of it. */
const listeners = new Map<string, Set<() => void>>();

/** Asks `target`'s tab to put the focus in its agent panel, on `run` when it is named: an open tab
 * at once, else the next to open. */
export function askAgentFocus(target: string, run: string | null = null): void {
  pending.set(target, { run });
  for (const listener of [...(listeners.get(target) ?? [])]) listener();
}

/** The request asked of `target`'s tab and not yet taken, once; `null` when there is none. */
export function claimAgentFocus(target: string): AgentFocus | null {
  const asked = pending.get(target);
  return pending.delete(target) ? asked! : null;
}

/** Drops every request no tab took. */
export function forgetAgentFocus(): void {
  pending.clear();
}

/** Calls `listener` when the focus is asked of `target`'s tab (which claims it); returns the
 * unsubscribe. */
export function onAgentFocusAsked(target: string, listener: () => void): () => void {
  let set = listeners.get(target);
  if (set === undefined) {
    set = new Set();
    listeners.set(target, set);
  }
  set.add(listener);
  return () => {
    set.delete(listener);
    if (set.size === 0) listeners.delete(target);
  };
}

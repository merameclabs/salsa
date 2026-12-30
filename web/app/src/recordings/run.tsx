// What a run did, beside the recording of one of its sessions (`?run=`): the agent panel's
// conversation (@salsa/elements' `<salsa-agent>`), each step with its time, which shows that moment in
// the recording (`&at=`), or in the recording of the run's other session it was in. A person back at a
// run that ended reads what it did, what was confirmed and by whom, and sees it, with no session
// opened on the target. A run that is gone leaves the recording alone.

import type { Run, RunEvent } from '@salsa/api';
import type { AgentEvent, AgentSource, SalsaAgentElement } from '@salsa/elements';
import { useMemo, useRef, useState } from 'preact/hooks';

import { api, messageOf, notFound } from '../api.ts';
import { t } from '../messages/index.ts';
import { go } from '../navigate.ts';
import { href, match } from '../routes.ts';
import { time } from '../when.ts';
import { EVENTS_WAIT_MS, wordAgent } from '../workspace/agent.tsx';
import { recordingOf } from './moments.ts';

export function RunSteps({ id, recording }: { readonly id: string; readonly recording: string }) {
  wordAgent();
  const [gone, setGone] = useState(false);
  const element = useRef<SalsaAgentElement>(null);
  const source = useMemo<AgentSource>(
    () => ({
      providers: () => Promise.resolve({ items: [] }),
      start: () => Promise.reject(new Error()),
      events: (run, after) =>
        api.runEvents(run, { ...(after !== null && { after }), wait_ms: EVENTS_WAIT_MS }).catch((e: unknown) => {
          setGone(notFound(e));
          throw Object.assign(new Error(messageOf(e)), { retryable: !notFound(e) });
        }),
      stop: (run) => api.runStop(run),
      decide: (run, approval, decision) => api.runDecide(run, approval, { decision }),
    }),
    [],
  );
  const moment = (event: AgentEvent) => {
    // The element's run and events are the API's, as the source read them.
    const el = element.current;
    const at = el?.current == null ? null : recordingOf(el.current as unknown as Run, el.events as readonly RunEvent[], event as RunEvent);
    return at === null ? null : { time: time(event.at!), href: href({ view: 'recording', id: at, run: id, at: Date.parse(event.at!) }) };
  };
  if (gone) return null;
  return (
    <aside
      class="agent-panel run-steps"
      aria-label={t('agent.steps')}
      data-testid="app-recording-run"
      onClick={(e) => {
        // A moment of this recording: the player goes there, and the focus stays on the step.
        const link = e.composedPath().find((n) => n instanceof HTMLAnchorElement);
        if (!(link instanceof HTMLAnchorElement) || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
        const to = match(link.pathname, link.search);
        if (to.view !== 'recording' || to.id !== recording) return;
        e.preventDefault();
        go(link.pathname + link.search, { replace: true, focus: 'keep' });
        // On a phone the player is under the steps.
        e.currentTarget.nextElementSibling?.scrollIntoView({ block: 'nearest' });
      }}
    >
      <salsa-agent ref={element} moment={moment} source={source} run={id} />
    </aside>
  );
}

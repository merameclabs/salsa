// A host in TypeScript (checks/embed/packages.sh), type-checked against the packages as their
// tarballs install them: strict, and with the packages' own declarations checked too
// (`skipLibCheck` off), so a declaration that names a module the tarballs don't bring fails here.
// It is never run. The plain example beside it is JavaScript, which says little about types; this
// uses each entry's types as a typed host does: an element by its tag, a ticket source, an event's
// detail, a list's source.

import { type StatusDetail, TicketError, type Ticket, type TicketRequest, type TicketSource } from '@salsa/client';
import { type AgentRun, type SalsaTerminalElement, type SalsaTerminalElementEventMap } from '@salsa/elements';
import { SalsaTargetsElement, type SalsaTargetsElementEventMap, type TargetItem, type TargetSource } from '@salsa/elements/lists';

const tickets: TicketSource = async (request: TicketRequest, signal: AbortSignal): Promise<Ticket> => {
  const response = await fetch('/tickets', { method: 'POST', body: JSON.stringify(request), signal });
  if (!response.ok) throw new TicketError('ticket_source', `the backend answered ${response.status}`);
  return (await response.json()) as Ticket;
};

const targets: TargetSource = async ({ q, cursor }, signal) => {
  const response = await fetch(`/api/targets?q=${encodeURIComponent(q)}&cursor=${cursor ?? ''}`, { signal });
  return (await response.json()) as { items: TargetItem[]; next_cursor: string | null };
};

// The elements' tags are in HTMLElementTagNameMap: no cast.
const terminal: SalsaTerminalElement | null = document.querySelector('salsa-terminal');
const list = document.querySelector('salsa-targets');
const agent = document.querySelector('salsa-agent');
if (terminal !== null && list instanceof SalsaTargetsElement && agent !== null) {
  terminal.tickets = tickets;
  terminal.addEventListener('salsa-status', (event: SalsaTerminalElementEventMap['salsa-status']) => {
    const detail: StatusDetail = event.detail;
    document.title = `${detail.status} ${detail.error ?? ''}`;
  });
  list.source = targets;
  // The list elements declare their events' map and no typed addEventListener: a host casts.
  list.addEventListener('salsa-open', (event) => {
    terminal.target = (event as SalsaTargetsElementEventMap['salsa-open']).detail.target.name;
    terminal.connect();
  });
  const run: AgentRun | null = agent.current;
  if (run !== null) document.title = `${run.id} ${run.state}`;
}

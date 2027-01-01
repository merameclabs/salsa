// The plain example's second page: the same four things as
// host.js, each drawn by one of Salsa's elements, which this script feeds from the page's backend
// (serve.py). Each element takes host functions, so the backend stays the only caller of Salsa:
// - <salsa-targets>' source is GET /api/targets?q=, and its `salsa-open` opens a target in the
//   terminal or the desktop;
// - <salsa-recordings>' source is the backend's GET /api/recordings (Salsa's recording_list), and
//   its `player` plays one in <salsa-player>, whose source reads the bytes from the backend;
// - <salsa-confirmations>' source is GET /api/confirmations (what the principal's runs wait for:
//   a held action, a run that asks, a run that sleeps), its `decide` posts the decision, and its
//   `open` follows a run that asks or sleeps in <salsa-agent>, where the person replies or wakes it;
// - <salsa-agent>'s source is the runs' routes, and the run it follows is kept across a reload:
//   with `message` and `wake`, the person replies to a run that asks, says a word mid-run, and
//   wakes one that sleeps; and, where the backend allows it, takes the run's desktop over and hands
//   it back.

import '@salsa/elements';
import { TicketError } from '@salsa/client';

/** An element of this page, by its test id. @returns {any} */
const byId = (id) => document.querySelector(`[data-testid="${id}"]`);

/** The backend's JSON answer to `path`, or an Error with its code and message, `retryable` when
 * trying again later may succeed. */
async function backend(path, body, signal) {
  const init = body === undefined ? { signal } : { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body), signal };
  let response;
  try {
    response = await fetch(path, init);
  } catch (e) {
    if (e.name === 'AbortError') throw e;
    throw Object.assign(new Error("the page's backend doesn't answer."), { code: 'unreachable', retryable: true });
  }
  const answer = await response.json().catch(() => null);
  if (!response.ok) {
    const error = answer?.error ?? {};
    const retryable = error.retryable === true || response.status === 429 || response.status >= 500;
    throw Object.assign(new Error(error.message ?? `${path} answered ${response.status}`), { code: error.code ?? `http_${response.status}`, retryable });
  }
  return answer;
}

async function tickets(request, signal) {
  try {
    return await backend('/tickets', request, signal);
  } catch (e) {
    throw new TicketError(e.code ?? 'ticket_source', e.message);
  }
}

// The targets: one opens in the terminal or the desktop.
const terminal = byId('els-terminal');
const desktop = byId('els-desktop');
const sessionStatus = byId('els-session-status');
for (const element of [terminal, desktop]) {
  element.tickets = tickets;
  element.addEventListener('salsa-status', (e) => {
    sessionStatus.textContent = `${element.target} ${e.detail.status}${e.detail.error === null ? '' : ` ${e.detail.error}`}`;
  });
}
const targets = byId('els-targets');
targets.source = ({ q }, signal) =>
  backend(`/api/targets${q === '' ? '' : `?q=${encodeURIComponent(q)}`}`, undefined, signal).then(({ items }) => ({ items, next_cursor: null }));
targets.addEventListener('salsa-open', ({ detail: { target } }) => {
  const [shown, other] = target.kind === 'ssh' ? [terminal, desktop] : [desktop, terminal];
  for (const element of [shown, other]) {
    if (!['idle', 'closed', 'error'].includes(element.status.status)) element.close();
  }
  other.hidden = true;
  shown.hidden = false;
  shown.target = target.name;
  if (shown === desktop) desktop.protocol = target.kind === 'rdp' ? 'rdp' : 'vnc';
  shown.connect();
  shown.focus();
});

// The recordings: the element plays one in the player, which reads its bytes from the backend.
const player = byId('els-player');
player.source = ({ recording, format, fromMs }, signal) =>
  fetch(`/api/recordings/${encodeURIComponent(recording)}/${format}${format === 'records' && fromMs > 0 ? `?from_ms=${fromMs}` : ''}`, { signal }).then(
    (response) => {
      if (!response.ok) throw new Error(`the recording's bytes answered ${response.status}`);
      return response;
    },
  );
const playerStatus = byId('els-player-status');
for (const name of ['salsa-player-state', 'salsa-player-time']) {
  player.addEventListener(name, () => {
    playerStatus.textContent = `${player.recording} ${player.state} ${Math.round(player.position)}/${player.duration} ms`;
  });
}
const recordings = byId('els-recordings');
recordings.source = (_, signal) => backend('/api/recordings', undefined, signal).then(({ items }) => ({ items, next_cursor: null }));
byId('els-recordings-refresh').addEventListener('click', () => recordings.refresh());

// What the principal's runs wait for: the inbox, decided through the backend.
const confirmations = byId('els-confirmations');
confirmations.source = (signal) => backend('/api/confirmations', undefined, signal);
confirmations.decide = (c, decision) => backend(`/api/runs/${encodeURIComponent(c.run)}/confirmations/${encodeURIComponent(c.id)}`, { decision });

// The agent, on the target chosen; the run it follows is kept by the tab, so a reload follows it
// again.
const agent = byId('els-agent');
const KEPT = 'plain.elements.run';
const run = (id) => `/api/runs/${encodeURIComponent(id)}`;
agent.source = {
  providers: (signal) => backend('/api/providers', undefined, signal),
  start: (request) => backend('/api/runs', request),
  events: (id, after, signal) => backend(`${run(id)}/events${after === null ? '' : `?after=${after}`}`, undefined, signal),
  stop: (id) => backend(`${run(id)}/stop`, {}),
  decide: (id, approval, decision) => backend(`${run(id)}/confirmations/${encodeURIComponent(approval)}`, { decision }),
  confirmation: (id, approval) => backend(`${run(id)}/confirmations/${encodeURIComponent(approval)}`).then(({ text }) => text),
  message: (id, text) => backend(`${run(id)}/messages`, { text }),
  wake: (id) => backend(`${run(id)}/wake`, {}),
};
agent.addEventListener('salsa-run', ({ detail }) => {
  if (detail.run === null) sessionStorage.removeItem(KEPT);
  else sessionStorage.setItem(KEPT, detail.run.id);
  // A run that waits shows in the inbox too, and one decided there goes from it.
  confirmations.refresh();
});
const agentTarget = byId('els-agent-target');
agentTarget.addEventListener('change', () => {
  agent.target = agentTarget.value;
});

// A run the inbox opens: the agent follows it on its target, and once it is read the focus goes
// where the person acts on it (the reply box while it asks, else its steps, with Wake).
let opened = null;
confirmations.open = (item) => {
  agentTarget.value = item.target;
  agent.target = item.target;
  agent.scrollIntoView({ block: 'nearest' });
  if (agent.current?.id === item.run) {
    agent.focusRun();
    return;
  }
  opened = item.run;
  agent.run = item.run;
};
agent.addEventListener('salsa-run', ({ detail }) => {
  if (opened === null) return;
  const read = detail.run?.id === opened;
  opened = null;
  // The element draws the run just after it says so.
  if (read) queueMicrotask(() => agent.focusRun());
});
// Where the backend lets the page's user take a run's desktop over, the agent has Pause, Take over
// and Hand back: Take over shows the desktop above, and gives it the keyboard and the pointer.
const lease = (session, change) => backend(`/api/sessions/${encodeURIComponent(session)}/lease`, change);
backend('/api/may').then((may) => {
  if (!may.take_over) return;
  agent.source = { ...agent.source, lease: (session, op) => lease(session, { op }) };
  agent.takeOver = async (watch) => {
    try {
      if (watch.kind !== 'desktop') throw new Error("a terminal of an agent's is taken over in Salsa's own page.");
      if (desktop.status.session !== watch.id || desktop.status.status !== 'open') await show(watch.id);
      await lease(watch.session, { op: 'take_over', viewer: desktop.status.viewer });
      desktop.focus();
    } catch (error) {
      sessionStatus.textContent = `not taken over: ${error.message}`;
    }
  };
});

/** Joins session `id` in the desktop above, and waits until it is open. */
function show(id) {
  if (!['idle', 'closed', 'error'].includes(desktop.status.status)) desktop.close();
  terminal.hidden = true;
  desktop.hidden = false;
  desktop.target = '';
  /** @type {Promise<void>} */
  const opened = new Promise((resolve, reject) => {
    desktop.addEventListener('salsa-status', function heard({ detail }) {
      if (!['open', 'closed', 'error'].includes(detail.status)) return;
      desktop.removeEventListener('salsa-status', heard);
      if (detail.status === 'open') resolve();
      else reject(new Error(`its desktop didn't open (${detail.error ?? detail.status})`));
    });
    desktop.join(id);
  });
  return opened;
}
backend('/api/targets').then(({ items }) => {
  agentTarget.replaceChildren(...items.map((t) => Object.assign(document.createElement('option'), { value: t.name, textContent: `${t.name} (${t.kind})` })));
  agent.target = agentTarget.value;
});
const kept = sessionStorage.getItem(KEPT);
if (kept !== null) agent.run = kept;

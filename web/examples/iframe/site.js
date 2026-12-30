// The iframe example's script (the embed kit): the site's own plain JavaScript, with nothing of
// Salsa's. It drives Salsa's iframe page by postMessage, and passes on what the frame asks for
// (its tickets, a recording's bytes) to this site's backend; and it follows the run the page shows,
// and has the frame watch the run's desktop, offering Wake while it sleeps and the message box
// (a reply while it asks) until it ends.

const byId = (id) => document.querySelector(`[data-testid="${id}"]`);
const frame = byId('site-frame');
// Salsa's origin: the frame's, to which every message goes, and from which every answer comes.
const salsa = new URL(frame.src).origin;
let ready;
const listening = new Promise((resolve) => {
  ready = resolve;
});

/** Posts `message` to the frame, once it listens; only Salsa's origin can read it. */
async function tell(message, transfer = []) {
  await listening;
  frame.contentWindow.postMessage(message, salsa, transfer);
}

/** What the backend answers for the frame's ticket request: Salsa's ticket, or its error. */
async function ticket(request) {
  const response = await fetch('/tickets', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(request) });
  const body = await response.json().catch(() => null);
  if (response.ok) return { ticket: body };
  return { error: { code: body?.error?.code ?? 'ticket_source', message: body?.error?.message ?? `the backend answered ${response.status}` } };
}

/** A recording's bytes, from the backend, for the frame's player. */
async function bytes({ recording, format, fromMs }) {
  const query = format === 'records' && fromMs > 0 ? `?from_ms=${fromMs}` : '';
  const response = await fetch(`/api/recordings/${encodeURIComponent(recording)}/${format}${query}`);
  if (!response.ok) return { status: response.status, body: null, contentType: '' };
  return { status: 200, body: await response.arrayBuffer(), contentType: response.headers.get('Content-Type') ?? '' };
}

window.addEventListener('message', async (event) => {
  // Only the frame, on Salsa's origin.
  if (event.source !== frame.contentWindow || event.origin !== salsa) return;
  const m = event.data;
  if (m?.type === 'salsa:ready') {
    ready();
  } else if (m?.type === 'salsa:ticket-request') {
    tell({ type: 'salsa:ticket', id: m.id, ...(await ticket(m.request)) });
  } else if (m?.type === 'salsa:bytes-request') {
    const answer = await bytes(m);
    tell({ type: 'salsa:bytes', id: m.id, ...answer }, answer.body === null ? [] : [answer.body]);
  } else if (m?.type === 'salsa:status') {
    const status = byId('site-frame-status');
    status.textContent = `${m.element} ${m.status}${m.error ? ` ${m.error}` : ''}`;
    status.dataset.session = m.session ?? '';
    // A watch that ended, or that something else replaced, says nothing of who acts.
    if (['closed', 'error'].includes(m.status)) showLease(null);
  } else if (m?.type === 'salsa:lease' && m.session === watching) {
    showLease(m.state);
  }
});
// The frame says `salsa:ready` once, as its script runs, which can be before this script listens (a
// reload takes the frame's page from the cache); asked, it says it again. A hello sent before the
// frame's page is there is lost, and that page's own `salsa:ready` comes after it.
frame.contentWindow.postMessage({ type: 'salsa:hello' }, salsa);

// The site's own colours, which the frame's elements take: the box around the picture, and a
// terminal's colours (the guide's "Theming" lists every property). The frame keeps them for what it
// shows next.
tell({
  type: 'salsa:theme',
  properties: {
    '--salsa-background': '#f3ebdd',
    '--salsa-terminal-background': '#fffaf0',
    '--salsa-terminal-foreground': '#2b2118',
    '--salsa-terminal-cursor': '#8a5a2b',
    '--salsa-terminal-red': '#a8322d',
    '--salsa-terminal-green': '#4d7a2a',
    '--salsa-terminal-yellow': '#8a6a10',
    '--salsa-terminal-blue': '#2d5f8a',
    '--salsa-terminal-white': '#6b5d4f',
    '--salsa-terminal-bright-white': '#2b2118',
  },
});

for (const button of document.querySelectorAll('[data-open]')) {
  button.addEventListener('click', () => tell({ type: 'salsa:open', target: button.dataset.open, kind: button.dataset.kind }));
}
for (const button of document.querySelectorAll('[data-play]')) {
  button.addEventListener('click', () => tell({ type: 'salsa:play', recording: button.dataset.play, kind: button.dataset.kind }));
}
document.querySelector('[data-close]').addEventListener('click', () => tell({ type: 'salsa:close' }));

// The run's desktop, watched in the frame as the agent drives it: a live view, which never acts on
// it. The frame's `salsa:lease` says who acts: the agent, no one (paused), or a person who took over
// in Salsa.
const LEASE = { agent: 'The agent acts.', paused: 'Paused: no one acts.', person: 'A person acts.' };
let watching = null;
function showLease(state) {
  const lease = byId('site-run-lease');
  if (lease !== null) lease.textContent = LEASE[state] ?? '';
}
/** Has the frame watch the run's session `handle`, once its `session` event names a desktop. */
function watchRun(handle) {
  watching = handle;
  tell({ type: 'salsa:watch', session: handle });
}

// The run the page shows: its steps so far are on the page, and the rest come from the backend's
// follow (a long poll), until it ends. A poll that fails is tried again, later each time.
const run = byId('site-run');
/** Shows all that the held action does, which can be confirmed only then. */
async function showHeld(id, approval) {
  const named = byId('site-run-approval');
  if (named.value === approval && !byId('site-run-confirm').disabled) return;
  named.value = approval;
  byId('site-run-held-text').textContent = '';
  byId('site-run-confirm').disabled = true;
  const response = await fetch(`/api/runs/${encodeURIComponent(id)}/confirmations/${encodeURIComponent(approval)}`).catch(() => null);
  if (response === null || !response.ok) return; // read again at the run's next answer
  byId('site-run-held-text').textContent = (await response.json()).text;
  byId('site-run-confirm').disabled = false;
}
async function follow() {
  const id = run.dataset.run;
  let after = run.dataset.after;
  let wait = 0;
  const trouble = byId('site-run-trouble');
  for (;;) {
    const response = await fetch(`/api/runs/${encodeURIComponent(id)}/events?after=${after}`).catch(() => null);
    const answer = response === null ? null : await response.json().catch(() => null);
    if (response === null || response.status === 429 || response.status >= 500) {
      wait = Math.min(Math.max(2 * wait, 1000), 10_000);
      trouble.textContent = `Not following ${id}. Trying again in ${wait / 1000} s.`;
      trouble.hidden = false;
      await new Promise((resolve) => setTimeout(resolve, wait));
      continue;
    }
    trouble.hidden = true;
    wait = 0;
    if (!response.ok) {
      byId('site-run-state').textContent = `refused ${answer?.error?.code}: ${answer?.error?.message}`;
      break;
    }
    for (const event of answer.events) {
      const li = document.createElement('li');
      for (const text of [event.kind, event.text]) li.append(Object.assign(document.createElement('span'), { textContent: text }));
      byId('site-run-steps').append(li);
      if (event.kind === 'session' && event.detail.desktop === true) watchRun(event.detail.handle);
    }
    after = answer.after;
    byId('site-run-state').textContent = `${id} ${answer.run.state}`;
    const waits = answer.run.state === 'waiting' ? answer.run.waiting : null;
    byId('site-run-held').hidden = waits === null;
    if (waits !== null) await showHeld(id, waits);
    // Wake while it sleeps; the message box's label says when the run waits for a reply.
    byId('site-run-wake-form').hidden = answer.run.state !== 'sleeping';
    byId('site-run-message-label').textContent = answer.run.state === 'asking' ? 'Your reply to the agent' : 'Message to the agent';
    if (['done', 'failed', 'stopped', 'budget', 'killed'].includes(answer.run.state) && answer.events.some((e) => e.kind === 'ended')) break;
  }
  // Ended, the run takes no decision, no wake and no words.
  for (const form of ['site-run-held', 'site-run-wake-form', 'site-run-message-form']) byId(form).hidden = true;
  byId('site-agent-start').disabled = false;
}
if (run !== null && run.dataset.going === 'true') {
  // The desktop the run drove before this page was made.
  if (run.dataset.watch !== '') watchRun(run.dataset.watch);
  follow();
}

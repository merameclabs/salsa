// The plain example's script (the embed kit): plain ES module JavaScript
// that imports only @salsa/elements and @salsa/client. It reaches Salsa only through this page's
// backend (serve.py), which calls Salsa's API as its service principal:
// - each element's ticket source posts the request to /tickets (POST /api/v1/embed/tickets);
// - the targets' list is GET /api/targets, and Open opens one in the terminal or the desktop;
// - the recordings' list is the backend's GET /api/recordings (Salsa's recording_list), and
//   <salsa-player> reads a recording from Salsa itself, with a playback grant the backend asks
//   for (POST /api/playback: embed_playback): no byte of it comes through the backend;
// - the terminal's files: <salsa-terminal>'s upload() and download() move them with Salsa itself,
//   with a file grant the backend asks for (POST /api/files: embed_files);
// - the agent: POST /api/runs starts a run, GET /api/runs/ID/events follows it, and its
//   confirmations and its stop are posts. A run on a desktop is watched beside its steps, in a
//   <salsa-desktop> that joins the run's session: its ticket source's `join` request asks the
//   backend for a view ticket.

import '@salsa/elements';
import { TicketError, fileGrantSource, playbackSource } from '@salsa/client';

const params = new URLSearchParams(location.search);
/** An element of this page, by its test id. @returns {any} */
const byId = (id) => document.querySelector(`[data-testid="${id}"]`);
byId('host-origin').textContent = location.origin;

/** Asks the backend for a ticket; an error answer is a TicketError with Salsa's (or the backend's)
 * code. */
async function tickets(request, signal) {
  const response = await fetch('/tickets', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(request),
    signal,
  });
  let body = null;
  try {
    body = await response.json();
  } catch {
    body = null;
  }
  if (!response.ok) {
    const error = body?.error ?? {};
    throw new TicketError(typeof error.code === 'string' ? error.code : 'ticket_source', error.message);
  }
  return body;
}

const events = byId('host-events');
function logEvent(tag, name, detail) {
  const li = document.createElement('li');
  li.textContent = `${tag} ${name} ${JSON.stringify(detail)}`;
  events.append(li);
}

for (const kind of ['terminal', 'desktop']) {
  const element = byId(`host-${kind}`);
  const target = params.get(kind) ?? '';
  byId(`host-${kind}-target`).textContent = target;
  element.target = target;
  element.tickets = tickets;
  const status = byId(`host-${kind}-status`);
  const render = () => {
    const s = element.status;
    const size = element.size;
    const shown = size === null ? '' : 'cols' in size ? ` ${size.cols}x${size.rows}` : ` ${size.width}x${size.height}`;
    status.textContent = `${s.status}${shown}${s.error === null ? '' : ` ${s.error}`}`;
  };
  for (const name of ['salsa-status', 'salsa-ready', 'salsa-resize', 'salsa-clipboard', 'salsa-error']) {
    element.addEventListener(name, (e) => {
      logEvent(element.localName, name, e.detail);
      render();
    });
  }
  byId(`host-${kind}-connect`).addEventListener('click', () => {
    try {
      element.connect();
    } catch (e) {
      logEvent(element.localName, 'connect-refused', { name: e.name, message: e.message });
    }
  });
  byId(`host-${kind}-close`).addEventListener('click', () => element.close());
  byId(`host-${kind}-fullscreen`).addEventListener('click', () => {
    element.fullscreen().catch((e) => logEvent(element.localName, 'fullscreen-refused', { message: String(e) }));
  });
}
byId('host-desktop-cad').addEventListener('click', () => byId('host-desktop').sendKeys('Ctrl+Alt+Delete'));

/** The page's backend's answer to `path`: its JSON, or an Error with the backend's (or Salsa's)
 * code and message, `retryable` when trying again later may succeed (the backend didn't answer,
 * a 5xx, a 429). */
async function backend(path, body) {
  const init = body === undefined ? {} : { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) };
  let response;
  try {
    response = await fetch(path, init);
  } catch {
    throw Object.assign(new Error("the page's backend doesn't answer"), { code: 'unreachable', retryable: true });
  }
  const answer = await response.json().catch(() => null);
  if (!response.ok) {
    const error = answer?.error ?? {};
    const retryable = error.retryable === true || response.status === 429 || response.status >= 500;
    throw Object.assign(new Error(error.message ?? `${path} answered ${response.status}`), { code: error.code ?? `http_${response.status}`, retryable });
  }
  return answer;
}

/** An `<li>` of `texts` (each a `<span>`), then `button` if any. */
function item(texts, button) {
  const li = document.createElement('li');
  for (const text of texts) {
    const span = document.createElement('span');
    span.textContent = text;
    li.append(span);
  }
  if (button !== undefined) li.append(button);
  return li;
}

function button(label, testid, onClick) {
  const b = document.createElement('button');
  b.type = 'button';
  b.textContent = label;
  b.dataset.testid = testid;
  b.addEventListener('click', onClick);
  return b;
}

// The targets: an ssh target opens in the terminal, a vnc or rdp one in the desktop.
function openTarget(target) {
  const kind = target.kind === 'ssh' ? 'terminal' : 'desktop';
  const element = byId(`host-${kind}`);
  if (element.status.status !== 'idle' && element.status.status !== 'closed' && element.status.status !== 'error') {
    element.close();
  }
  element.target = target.name;
  if (kind === 'desktop') element.protocol = target.kind === 'rdp' ? 'rdp' : 'vnc';
  byId(`host-${kind}-target`).textContent = target.name;
  element.connect();
  element.focus();
}

async function listTargets() {
  const { items } = await backend('/api/targets');
  const list = byId('host-targets');
  const select = byId('host-agent-target');
  list.replaceChildren(...items.map((t) => item([t.name, t.kind], button('Open', `host-open-${t.name}`, () => openTarget(t)))));
  select.replaceChildren(...items.map((t) => Object.assign(document.createElement('option'), { value: t.name, textContent: `${t.name} (${t.kind})` })));
}

// The terminal's files: <salsa-terminal> moves them with Salsa itself, with a file grant the
// backend asks Salsa for (fileGrantSource). Upload sends the chosen file to the path (a folder ending
// in / takes the file's name; empty is the home folder), Download fetches the path and saves it.
const terminal = byId('host-terminal');
terminal.files = fileGrantSource(async ({ session }, signal) => {
  const response = await fetch('/api/files', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ session }), signal });
  const answer = await response.json().catch(() => null);
  if (!response.ok) throw Object.assign(new Error(answer?.error?.message ?? `/api/files answered ${response.status}`), { code: answer?.error?.code ?? 'grant_source' });
  return answer;
});
// Each transfer's row by its id, and the transfers that haven't ended, for their Cancel.
const transfers = new Map();
const moving = new Map();
terminal.addEventListener('salsa-transfer', (e) => {
  const t = e.detail;
  let li = transfers.get(t.id);
  if (li === undefined) {
    li = document.createElement('li');
    li.dataset.testid = `host-transfer-${t.id}`;
    transfers.set(t.id, li);
    byId('host-transfers').append(li);
  }
  const error = t.error === null ? '' : ` ${t.error.code}: ${t.error.message}`;
  const text = document.createElement('span');
  text.dataset.testid = 'host-transfer-text';
  const bytes = t.state === 'going' || t.state === 'done' ? ` ${t.done}/${t.total}` : '';
  text.textContent = `${t.direction} ${t.path} ${t.state}${bytes}${error}`;
  const going = t.state === 'waiting' || t.state === 'going';
  li.replaceChildren(text, ...(going ? [button('Cancel', 'host-transfer-cancel', () => moving.get(t.id)?.cancel())] : []));
  if (t.state === 'done' && t.file !== null) {
    const a = Object.assign(document.createElement('a'), { href: URL.createObjectURL(t.file), download: t.path.split('/').filter(Boolean).at(-1) ?? 'file' });
    a.click();
    setTimeout(() => URL.revokeObjectURL(a.href), 60_000);
  }
});
function transfer(start) {
  try {
    const t = start();
    moving.set(t.id, t);
    void t.ended.then(() => moving.delete(t.id));
  } catch (e) {
    logEvent('salsa-terminal', 'transfer-refused', { name: e.name, message: e.message });
  }
}
byId('host-files-upload').addEventListener('click', () => {
  const file = byId('host-files-file').files[0];
  if (file === undefined) return;
  const path = byId('host-files-path').value.trim();
  transfer(() => terminal.upload(file, path === '' ? file.name : path.endsWith('/') ? `${path}${file.name}` : path));
});
byId('host-files-download').addEventListener('click', () => {
  transfer(() => terminal.download(byId('host-files-path').value.trim()));
});

// The recordings: <salsa-player> reads one from Salsa, with a grant the backend asks Salsa for.
const player = byId('host-player');
player.source = playbackSource(async ({ recording }, signal) => {
  const response = await fetch('/api/playback', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ recording }), signal });
  const answer = await response.json().catch(() => null);
  if (!response.ok) throw Object.assign(new Error(answer?.error?.message ?? `/api/playback answered ${response.status}`), { code: answer?.error?.code ?? 'grant_source' });
  return answer;
});
const playerStatus = byId('host-player-status');
const showPlayer = () => {
  const error = player.error === null ? '' : ` ${player.error.code}`;
  playerStatus.textContent = `${player.state} ${Math.round(player.position)}/${player.duration} ms${error}`;
  // The page's style sheet draws the box small and light until a recording is in it.
  player.toggleAttribute('data-used', player.state !== 'idle');
};
for (const name of ['salsa-player-state', 'salsa-player-time']) player.addEventListener(name, showPlayer);

async function play(recording) {
  player.recording = recording.id;
  player.kind = recording.kind;
  await player.load();
  player.play();
}

async function listRecordings() {
  const { items } = await backend('/api/recordings');
  byId('host-recordings').replaceChildren(
    ...items.map((r) => item([r.target, r.kind, r.started_at, `${r.duration_ms} ms`, r.state], button('Play', `host-play-${r.id}`, () => play(r)))),
  );
}
byId('host-recordings-refresh').addEventListener('click', () => listRecordings());
byId('host-player-play').addEventListener('click', () => player.play());
byId('host-player-pause').addEventListener('click', () => player.pause());

// The agent: a run of a task on a target, on a provider, followed by its events until it ends.
async function listProviders() {
  const { items } = await backend('/api/providers');
  byId('host-agent-provider').replaceChildren(
    ...items.map((p) => Object.assign(document.createElement('option'), { value: p.name, textContent: `${p.name} (${p.model})` })),
  );
}

// The run's desktop, watched as the agent drives it. Its `salsa-lease` event says who acts: the
// agent, no one (paused), or a person, here or in Salsa's own page.
const watch = byId('host-agent-watch');
watch.tickets = tickets;
const LEASE = { agent: 'The agent acts.', paused: 'Paused: no one acts.', person: 'A person acts.' };
watch.addEventListener('salsa-lease', (e) => {
  byId('host-agent-lease').textContent = LEASE[e.detail.state];
  logEvent(watch.localName, 'salsa-lease', e.detail);
  showControls();
});
for (const name of ['salsa-ready', 'salsa-error']) watch.addEventListener(name, (e) => logEvent(watch.localName, name, e.detail));
watch.addEventListener('salsa-status', (e) => {
  const s = e.detail;
  byId('host-agent-watch-status').textContent = `${s.status}${s.role === null ? '' : ` ${s.role}`}${s.error === null ? '' : ` ${s.error}`}`;
  // A watch that ended says nothing of who acts.
  if (['closed', 'error'].includes(s.status)) byId('host-agent-lease').textContent = '';
  showControls();
});

// Taking it over: where the backend allows it, its view tickets have `control`, and it asks Salsa
// to give this view the keyboard and the pointer, and to give the desktop back to the agent.
let mayTakeOver = false;
backend('/api/may').then((may) => {
  mayTakeOver = may.take_over;
  showControls();
});
function showControls() {
  const open = mayTakeOver && watch.status.status === 'open' && watch.lease !== null;
  const mine = open && watch.status.role === 'controller';
  byId('host-agent-take-over').hidden = !open || mine;
  byId('host-agent-hand-back').hidden = !mine;
}
const lease = (change) => backend(`/api/sessions/${encodeURIComponent(watch.status.session)}/lease`, change);
byId('host-agent-take-over').addEventListener('click', async () => {
  try {
    await lease({ op: 'take_over', viewer: watch.status.viewer });
    watch.focus();
  } catch (error) {
    logEvent('host', 'take-over-refused', error.message);
  }
});
byId('host-agent-hand-back').addEventListener('click', async () => {
  try {
    await lease({ op: 'hand_back' });
  } catch (error) {
    logEvent('host', 'hand-back-refused', error.message);
  }
});

/** Watches the run's session `handle`, once its `session` event names a desktop. */
function watchRun(handle) {
  if (watch.status.session === handle) return;
  if (!['idle', 'closed', 'error'].includes(watch.status.status)) watch.close();
  byId('host-agent-lease').textContent = '';
  byId('host-agent-watching').hidden = false;
  watch.join(handle);
}

const ENDED = ['done', 'failed', 'stopped', 'budget', 'killed'];
// The run this tab follows, kept across a reload.
const KEPT = 'plain.run';
let run = null;
/** The held action whose text the page shows. */
let shown = null;
let following = false;

function showRun(current) {
  run = current;
  byId('host-agent-state').textContent = `${current.id} ${current.state}`;
  const held = byId('host-agent-held');
  held.hidden = current.state !== 'waiting' || current.waiting === null;
  if (!held.hidden && shown !== current.waiting) showHeld(current.id, current.waiting);
}

/** Shows all that the held action does, and lets it be confirmed only then: the run's event may leave
 * out what a file gets, an environment or the rest of a long command (its `cut`). */
async function showHeld(id, approval) {
  shown = approval;
  byId('host-agent-held-text').textContent = '';
  byId('host-agent-confirm').disabled = true;
  try {
    const { text } = await backend(`/api/runs/${encodeURIComponent(id)}/confirmations/${encodeURIComponent(approval)}`);
    if (shown !== approval) return;
    byId('host-agent-held-text').textContent = text;
    byId('host-agent-confirm').disabled = false;
  } catch (error) {
    // Read again at the run's next answer.
    if (shown === approval) shown = null;
    logEvent('host', 'held-refused', { code: error.code, message: error.message });
  }
}

/** Follows run `id` from its first event until it ends. A poll that may succeed later (the
 * backend restarting, a network blip, Salsa busy) is tried again, each time later up to 10 s,
 * and the page says so; only a refusal (the run is gone, say) ends the follow. */
async function follow(id) {
  const trouble = byId('host-agent-trouble');
  let after = null;
  let wait = 0;
  for (;;) {
    let answer;
    try {
      answer = await backend(`/api/runs/${encodeURIComponent(id)}/events${after === null ? '' : `?after=${after}`}`);
    } catch (error) {
      if (!error.retryable) throw error;
      wait = Math.min(Math.max(2 * wait, 1000), 10_000);
      trouble.textContent = `Not following ${id}: ${error.message} (${error.code}). Trying again in ${wait / 1000} s.`;
      trouble.hidden = false;
      await new Promise((resolve) => setTimeout(resolve, wait));
      continue;
    }
    wait = 0;
    trouble.hidden = true;
    for (const event of answer.events) {
      byId('host-agent-steps').append(item([event.kind, event.text]));
      if (event.kind === 'session' && event.detail.desktop === true) watchRun(event.detail.handle);
    }
    after = answer.after;
    showRun(answer.run);
    if (ENDED.includes(answer.run.state) && answer.events.some((e) => e.kind === 'ended')) return;
  }
}

/** Directs one run at a time: `start()` names the run, which the page follows from its first event
 * until it ends. Start is off till then, so no second run's events mix with the first's, and Stop
 * reaches the run even before its first poll answers; the tab keeps the run's id, so a reload
 * follows it again. */
async function direct(start) {
  if (following) return;
  following = true;
  byId('host-agent-start').disabled = true;
  run = null;
  byId('host-agent-held').hidden = true;
  byId('host-agent-steps').replaceChildren();
  // The last run's desktop isn't this one's.
  if (!['idle', 'closed', 'error'].includes(watch.status.status)) watch.close();
  byId('host-agent-watching').hidden = true;
  try {
    const id = await start();
    sessionStorage.setItem(KEPT, id);
    run ??= { id, state: 'starting', waiting: null };
    await follow(id);
  } catch (error) {
    if (error.code === 'not_found') sessionStorage.removeItem(KEPT);
    byId('host-agent-state').textContent = `${error.retryable ? 'failed' : 'refused'} ${error.code}: ${error.message}`;
  } finally {
    // The follow has ended for good: nothing is being tried again, and nothing waits on a decision.
    byId('host-agent-trouble').hidden = true;
    byId('host-agent-held').hidden = true;
    following = false;
    byId('host-agent-start').disabled = false;
  }
}

byId('host-agent-form').addEventListener('submit', (e) => {
  e.preventDefault();
  const task = byId('host-agent-task').value;
  const target = byId('host-agent-target').value;
  const provider = byId('host-agent-provider').value;
  direct(async () => {
    const started = await backend('/api/runs', { task, target, provider });
    showRun(started);
    return started.id;
  });
});
const kept = sessionStorage.getItem(KEPT);
if (kept !== null) direct(async () => kept);

const refused = (what) => (error) => logEvent('host', `${what}-refused`, { code: error.code, message: error.message });
byId('host-agent-stop').addEventListener('click', () => {
  if (run !== null) backend(`/api/runs/${encodeURIComponent(run.id)}/stop`, {}).catch(refused('stop'));
});
for (const decision of ['confirm', 'decline']) {
  byId(`host-agent-${decision}`).addEventListener('click', () => {
    // The action shown, whatever waits by now.
    const approval = shown ?? run?.waiting;
    if (run === null || !approval) return;
    byId('host-agent-held').hidden = true;
    backend(`/api/runs/${encodeURIComponent(run.id)}/confirmations/${encodeURIComponent(approval)}`, { decision }).catch(refused(decision));
  });
}

listTargets().catch((error) => logEvent('host', 'targets-failed', { code: error.code, message: error.message }));
listProviders().catch((error) => logEvent('host', 'providers-failed', { code: error.code, message: error.message }));
listRecordings().catch((error) => logEvent('host', 'recordings-failed', { code: error.code, message: error.message }));

// The React example (the embed kit): a React application that imports only @salsa/elements and
// @salsa/client, and reaches Salsa only through its backend, the plain example's serve.py run with
// `--page web/examples/react/dist`. It does what the plain example does, the React way: the
// elements are rendered by React, and driven through refs.
// - each element's ticket source posts the request to /tickets (POST /api/v1/embed/tickets);
// - the targets' list is GET /api/targets, and Open opens one in the terminal or the desktop;
// - the recordings' list is the backend's GET /api/recordings (Salsa's recording_list), and
//   <salsa-player>'s source reads a recording's bytes from its /api/recordings/ID/records (or
//   /cast: recording_records, recording_cast);
// - the agent: POST /api/runs starts a run, GET /api/runs/ID/events follows it, and its
//   confirmations and its stop are posts; a run on a desktop is watched beside its steps, in a
//   <salsa-desktop> that joins the run's session (its `join` ticket is the backend's view ticket).

import '@salsa/elements';
import { TicketError } from '@salsa/client';
import { useEffect, useRef, useState } from 'react';
import { createRoot } from 'react-dom/client';

import './host.css';

// Where the backend serves @salsa/client's workers and WebAssembly.
const ASSETS = '/vendor/client/';

/** Asks the backend for a ticket; an error answer is a TicketError with Salsa's (or the backend's)
 * code. */
async function tickets(request, signal) {
  const response = await fetch('/tickets', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(request),
    signal,
  });
  const body = await response.json().catch(() => null);
  if (!response.ok) {
    const error = body?.error ?? {};
    throw new TicketError(typeof error.code === 'string' ? error.code : 'ticket_source', error.message);
  }
  return body;
}

/** The backend's answer to `path`: its JSON, or an Error with its code and message, `retryable`
 * when trying again later may succeed (the backend didn't answer, a 5xx, a 429). */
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

/** A terminal or a desktop: the element, rendered by React, opens `opened.name` each time the
 * page opens a target in it. */
function Session({ kind, opened }) {
  const ref = useRef(null);
  const [status, setStatus] = useState('idle');
  useEffect(() => {
    const element = ref.current;
    element.tickets = tickets;
    const show = () => setStatus(`${element.status.status}${element.status.error === null ? '' : ` ${element.status.error}`}`);
    element.addEventListener('salsa-status', show);
    return () => element.removeEventListener('salsa-status', show);
  }, []);
  useEffect(() => {
    if (opened === null) return;
    const element = ref.current;
    if (!['idle', 'closed', 'error'].includes(element.status.status)) element.close();
    element.target = opened.name;
    if (kind === 'desktop') element.protocol = opened.protocol;
    element.connect();
    element.focus();
  }, [opened]);
  const Element = kind === 'terminal' ? 'salsa-terminal' : 'salsa-desktop';
  return (
    <section className="host-section">
      <h2>
        {kind === 'terminal' ? 'Terminal' : 'Desktop'}: <span data-testid={`host-${kind}-target`}>{opened?.name ?? ''}</span>
      </h2>
      <p className="host-bar">
        <button type="button" data-testid={`host-${kind}-close`} onClick={() => ref.current.close()}>
          Close
        </button>
        <span className="host-status" data-testid={`host-${kind}-status`}>
          {status}
        </span>
      </p>
      <Element ref={ref} data-testid={`host-${kind}`} assets={ASSETS} />
    </section>
  );
}

function Targets({ targets, onOpen }) {
  return (
    <section className="host-section">
      <h2>Targets</h2>
      <ul className="host-list" data-testid="host-targets">
        {targets.map((t) => (
          <li key={t.name}>
            <span>{t.name}</span>
            <span>{t.kind}</span>
            <button type="button" data-testid={`host-open-${t.name}`} onClick={() => onOpen(t)}>
              Open
            </button>
          </li>
        ))}
      </ul>
    </section>
  );
}

/** The recordings: <salsa-player> reads the bytes from the backend, which reads them from Salsa. */
function Recordings({ log }) {
  const player = useRef(null);
  const [items, setItems] = useState([]);
  const [status, setStatus] = useState('idle');
  const list = () => backend('/api/recordings').then(({ items }) => setItems(items), log('recordings-failed'));
  useEffect(() => {
    const p = player.current;
    p.source = ({ recording, format, fromMs }, signal) =>
      fetch(`/api/recordings/${encodeURIComponent(recording)}/${format}${format === 'records' && fromMs > 0 ? `?from_ms=${fromMs}` : ''}`, { signal }).then(
        (response) => {
          if (!response.ok) throw new Error(`the recording's bytes answered ${response.status}`);
          return response;
        },
      );
    const show = () => {
      setStatus(`${p.state} ${Math.round(p.position)}/${p.duration} ms${p.error === null ? '' : ` ${p.error.code}`}`);
      // The page's style sheet draws the box small and light until a recording is in it.
      p.toggleAttribute('data-used', p.state !== 'idle');
    };
    p.addEventListener('salsa-player-state', show);
    p.addEventListener('salsa-player-time', show);
    list();
    return () => {
      p.removeEventListener('salsa-player-state', show);
      p.removeEventListener('salsa-player-time', show);
    };
  }, []);
  async function play(recording) {
    const p = player.current;
    p.recording = recording.id;
    p.kind = recording.kind;
    await p.load();
    p.play();
  }
  return (
    <section className="host-section">
      <h2>Recordings</h2>
      <p className="host-bar">
        <button type="button" data-testid="host-recordings-refresh" onClick={list}>
          Refresh
        </button>
      </p>
      <ul className="host-list" data-testid="host-recordings">
        {items.map((r) => (
          <li key={r.id}>
            <span>{r.target}</span>
            <span>{r.kind}</span>
            <span>{r.started_at}</span>
            <span>{r.duration_ms} ms</span>
            <span>{r.state}</span>
            <button type="button" data-testid={`host-play-${r.id}`} onClick={() => play(r).catch(log('play-failed'))}>
              Play
            </button>
          </li>
        ))}
      </ul>
      <p className="host-bar">
        <button type="button" data-testid="host-player-play" onClick={() => player.current.play()}>
          Play
        </button>
        <button type="button" data-testid="host-player-pause" onClick={() => player.current.pause()}>
          Pause
        </button>
        <span className="host-status" data-testid="host-player-status">
          {status}
        </span>
      </p>
      <salsa-player ref={player} data-testid="host-player" assets={ASSETS} />
    </section>
  );
}

// Who acts on a watched desktop, as the element's `salsa-lease` says it.
const LEASE = { agent: 'The agent acts.', paused: 'Paused: no one acts.', person: 'A person acts.' };

/** The run's desktop, watched as the agent drives it: a <salsa-desktop> that joins the session
 * `handle` each time the run's `session` event names a new one (a live view, which never acts on
 * it), and says who acts on it. Hidden until the run names one. */
function Watch({ handle }) {
  const ref = useRef(null);
  const [status, setStatus] = useState('idle');
  const [lease, setLease] = useState(null);
  useEffect(() => {
    const element = ref.current;
    element.tickets = tickets;
    const show = () => {
      const s = element.status;
      setStatus(`${s.status}${s.role === null ? '' : ` ${s.role}`}${s.error === null ? '' : ` ${s.error}`}`);
      // A watch that ended says nothing of who acts.
      if (['closed', 'error'].includes(s.status)) setLease(null);
    };
    const leased = (e) => setLease(e.detail.state);
    element.addEventListener('salsa-status', show);
    element.addEventListener('salsa-lease', leased);
    return () => {
      element.removeEventListener('salsa-status', show);
      element.removeEventListener('salsa-lease', leased);
    };
  }, []);
  useEffect(() => {
    const element = ref.current;
    if (!['idle', 'closed', 'error'].includes(element.status.status)) element.close();
    setLease(null);
    if (handle !== null) element.join(handle);
  }, [handle]);
  return (
    <div data-testid="host-agent-watching" hidden={handle === null}>
      <p className="host-bar">
        <span className="host-status" data-testid="host-agent-watch-status">
          {status}
        </span>
        <span className="host-status" data-testid="host-agent-lease" role="status">
          {lease === null ? '' : LEASE[lease]}
        </span>
      </p>
      <salsa-desktop ref={ref} data-testid="host-agent-watch" assets={ASSETS} />
    </div>
  );
}

const ENDED = ['done', 'failed', 'stopped', 'budget', 'killed'];
// The run this tab follows, kept across a reload.
const KEPT = 'react.run';

/** The agent: a task on a target, on a provider, followed by its events until it ends; one run at
 * a time, as the plain example directs it. */
function Agent({ targets, log }) {
  const [providers, setProviders] = useState([]);
  const [target, setTarget] = useState('');
  const [provider, setProvider] = useState('');
  const [task, setTask] = useState('');
  const [line, setLine] = useState('no run');
  const [run, setRun] = useState(null);
  const [steps, setSteps] = useState([]);
  const [trouble, setTrouble] = useState(null);
  const [following, setFollowing] = useState(false);
  // The desktop session the run drives, which the page watches; null till its `session` event.
  const [watching, setWatching] = useState(null);
  // The approval the page has decided, whose Confirm and Decline it no longer shows.
  const [decided, setDecided] = useState(null);
  // What the follow loop and the buttons read: the run as last seen, and whether one is followed.
  const current = useRef(null);
  const busy = useRef(false);

  useEffect(() => {
    backend('/api/providers').then(({ items }) => setProviders(items), log('providers-failed'));
    const kept = sessionStorage.getItem(KEPT);
    if (kept !== null) direct(async () => kept);
  }, []);
  // The first target and provider are chosen until the user chooses another.
  if (target === '' && targets.length > 0) setTarget(targets[0].name);
  if (provider === '' && providers.length > 0) setProvider(providers[0].name);

  function showRun(next) {
    current.current = next;
    setRun(next);
    setLine(`${next.id} ${next.state}`);
  }

  /** Follows run `id` from its first event until it ends. A poll that may succeed later is tried
   * again, each time later up to 10 s, and the page says so; only a refusal ends the follow. */
  async function follow(id) {
    let after = null;
    let wait = 0;
    for (;;) {
      let answer;
      try {
        answer = await backend(`/api/runs/${encodeURIComponent(id)}/events${after === null ? '' : `?after=${after}`}`);
      } catch (error) {
        if (!error.retryable) throw error;
        wait = Math.min(Math.max(2 * wait, 1000), 10_000);
        setTrouble(`Not following ${id}: ${error.message} (${error.code}). Trying again in ${wait / 1000} s.`);
        await new Promise((resolve) => setTimeout(resolve, wait));
        continue;
      }
      wait = 0;
      setTrouble(null);
      setSteps((steps) => [...steps, ...answer.events]);
      const session = answer.events.findLast((e) => e.kind === 'session' && e.detail.desktop === true);
      if (session !== undefined) setWatching(session.detail.handle);
      after = answer.after;
      showRun(answer.run);
      if (ENDED.includes(answer.run.state) && answer.events.some((e) => e.kind === 'ended')) return;
    }
  }

  /** Directs one run at a time: `start()` names the run, which the page follows until it ends.
   * Start is off till then; the tab keeps the run's id, so a reload follows it again. */
  async function direct(start) {
    if (busy.current) return;
    busy.current = true;
    setFollowing(true);
    current.current = null;
    setRun(null);
    setSteps([]);
    // The last run's desktop isn't this one's.
    setWatching(null);
    try {
      const id = await start();
      sessionStorage.setItem(KEPT, id);
      current.current ??= { id, state: 'starting', waiting: null };
      await follow(id);
    } catch (error) {
      if (error.code === 'not_found') sessionStorage.removeItem(KEPT);
      setLine(`${error.retryable ? 'failed' : 'refused'} ${error.code}: ${error.message}`);
    } finally {
      // The follow has ended for good: nothing is tried again, and nothing waits on a decision.
      setTrouble(null);
      current.current = null;
      setRun(null);
      busy.current = false;
      setFollowing(false);
    }
  }

  function submit(event) {
    event.preventDefault();
    direct(async () => {
      const started = await backend('/api/runs', { task, target, provider });
      showRun(started);
      return started.id;
    });
  }
  function stop() {
    const r = current.current;
    if (r !== null) backend(`/api/runs/${encodeURIComponent(r.id)}/stop`, {}).catch(log('stop-refused'));
  }
  function decide(decision) {
    // The action shown, whatever waits by now.
    const { id, waiting } = run;
    setDecided(waiting);
    backend(`/api/runs/${encodeURIComponent(id)}/confirmations/${encodeURIComponent(waiting)}`, { decision }).catch(log(`${decision}-refused`));
  }
  const held = run !== null && run.state === 'waiting' && run.waiting !== null && run.waiting !== decided;
  // All that the held action does, before it can be confirmed: the run's event may leave out what a
  // file gets, an environment or the rest of a long command (its `cut`).
  const [whole, setWhole] = useState({ approval: null, text: '' });
  const waits = held ? run.waiting : null;
  useEffect(() => {
    if (waits === null) return;
    backend(`/api/runs/${encodeURIComponent(run.id)}/confirmations/${encodeURIComponent(waits)}`).then(({ text }) => setWhole({ approval: waits, text }), log('held-refused'));
  }, [waits]);
  const read = whole.approval === waits;

  return (
    <section className="host-section">
      <h2>Agent</h2>
      <form className="host-agent-form" data-testid="host-agent-form" onSubmit={submit}>
        <label>
          Target{' '}
          <select data-testid="host-agent-target" value={target} onChange={(e) => setTarget(e.target.value)}>
            {targets.map((t) => (
              <option key={t.name} value={t.name}>{`${t.name} (${t.kind})`}</option>
            ))}
          </select>
        </label>
        <label>
          Provider{' '}
          <select data-testid="host-agent-provider" value={provider} onChange={(e) => setProvider(e.target.value)}>
            {providers.map((p) => (
              <option key={p.name} value={p.name}>{`${p.name} (${p.model})`}</option>
            ))}
          </select>
        </label>
        <label>
          Task <textarea data-testid="host-agent-task" rows={2} cols={60} value={task} onChange={(e) => setTask(e.target.value)} />
        </label>
        <span className="host-bar">
          <button type="submit" data-testid="host-agent-start" disabled={following}>
            Start
          </button>
          <button type="button" data-testid="host-agent-stop" onClick={stop}>
            Stop
          </button>
          <span className="host-status" data-testid="host-agent-state">
            {line}
          </span>
        </span>
      </form>
      {held && (
        <p className="host-bar" data-testid="host-agent-held">
          <span data-testid="host-agent-held-text">{read ? whole.text : ''}</span>
          <button type="button" data-testid="host-agent-confirm" disabled={!read} onClick={() => decide('confirm')}>
            Confirm
          </button>
          <button type="button" data-testid="host-agent-decline" onClick={() => decide('decline')}>
            Decline
          </button>
        </p>
      )}
      {trouble !== null && (
        <p className="host-status" data-testid="host-agent-trouble" role="status">
          {trouble}
        </p>
      )}
      <ol className="host-steps" data-testid="host-agent-steps">
        {steps.map((e, i) => (
          <li key={i}>
            <span>{e.kind}</span>
            <span>{e.text}</span>
          </li>
        ))}
      </ol>
      <Watch handle={watching} />
    </section>
  );
}

function App() {
  const [targets, setTargets] = useState([]);
  const [opened, setOpened] = useState({ terminal: null, desktop: null });
  const [events, setEvents] = useState([]);
  // A logger for a failed call: `what` and the error's code and message, in the page's events.
  const log = (what) => (error) => setEvents((events) => [...events, `host ${what} ${JSON.stringify({ code: error.code, message: error.message })}`]);
  useEffect(() => {
    backend('/api/targets').then(({ items }) => setTargets(items), log('targets-failed'));
  }, []);
  // An ssh target opens in the terminal, a vnc or rdp one in the desktop; each open is new, so
  // opening the same target again opens it again.
  const open = (target) => {
    const kind = target.kind === 'ssh' ? 'terminal' : 'desktop';
    setOpened((opened) => ({ ...opened, [kind]: { name: target.name, protocol: target.kind === 'rdp' ? 'rdp' : 'vnc' } }));
  };
  return (
    <>
      <header>
        <h1>Salsa, embedded: the React example</h1>
        <p>
          This React application is served from <code data-testid="host-origin">{location.origin}</code>, another origin than Salsa's. Its
          backend asks Salsa for each session's ticket, and for everything else the page shows.
        </p>
      </header>
      <main>
        <Targets targets={targets} onOpen={open} />
        <Session kind="terminal" opened={opened.terminal} />
        <Session kind="desktop" opened={opened.desktop} />
        <Recordings log={log} />
        <Agent targets={targets} log={log} />
        <h2 id="host-events-heading">Events</h2>
        {/* It scrolls once it holds more than its height: the keyboard reaches it, by its name. */}
        <ol className="host-events" data-testid="host-events" tabIndex={0} aria-labelledby="host-events-heading">
          {events.map((e, i) => (
            <li key={i}>{e}</li>
          ))}
        </ol>
      </main>
    </>
  );
}

createRoot(document.getElementById('root')).render(<App />);

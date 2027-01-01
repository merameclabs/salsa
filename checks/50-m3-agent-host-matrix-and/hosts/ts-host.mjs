// The TS SDK host: the MCP TypeScript SDK 1.32.2's Client, as VS Code and
// Cursor speak to a stdio server, over StdioClientTransport to the tap and `salsa mcp`.
//
//   node ts-host.mjs SCENARIO --salsa BIN --state DIR --tap LOG --tap-py TAP [--name NAME]
//                    [--elicit url|form|none] [--decline] [--cues DIR]
//
// TAP is gate 50's tap.py: its caller names it, since this file runs as a copy beside its
// node_modules (target/s8-hosts), which needn't be two directories under the repository.
//
// It prints one JSON line per result: {label, tool, args, sent, done, ms, is_error, line, sc,
// images: [{mime, bytes, width, height, sha256}], error}, and {elicitation: params} for each
// elicitation/create it answers, {tools: [names]} for tools/list, and {protocol, server} after
// connecting. `sent` and `done` are performance.now() in ms, `wall_sent` and `wall_done` the epoch in s. A cue writes CUES/NAME.reached (with
// a handle in it) and, unless it only marks, waits for CUES/NAME.go. Scenarios: smoke, images,
// retry, approval, revoke, timeout, parallel. It exits 0 when the scenario ran to its end; the
// judge (s8.py) decides whether it passed.
import { createHash } from 'node:crypto';
import { createWriteStream, existsSync, writeFileSync } from 'node:fs';
import { Client } from '@modelcontextprotocol/sdk/client/index.js';
import { StdioClientTransport } from '@modelcontextprotocol/sdk/client/stdio.js';
import { ElicitRequestSchema } from '@modelcontextprotocol/sdk/types.js';

const argv = process.argv.slice(2);
const scenario = argv[0];
const opt = (name, dflt) => {
  const i = argv.indexOf(`--${name}`);
  return i >= 0 ? argv[i + 1] : dflt;
};
const flag = (name) => argv.includes(`--${name}`);
const salsa = opt('salsa');
const state = opt('state');
const tap = opt('tap');
const name = opt('name', 's8-ts-sdk');
const elicit = opt('elicit', 'form');
const decline = flag('decline');
const cues = opt('cues');
const tapScript = opt('tap-py');
if (!scenario || !salsa || !state || !tap || !tapScript) {
  console.error('usage: node ts-host.mjs SCENARIO --salsa BIN --state DIR --tap LOG --tap-py TAP [--name NAME] [--elicit url|form|none] [--decline] [--cues DIR]');
  process.exit(2);
}

const emit = (obj) => process.stdout.write(`${JSON.stringify(obj)}\n`);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const rand = () => Math.random().toString(16).slice(2, 10);

async function cue(cname, data = '', wait = true) {
  if (!cues) throw new Error('a cue needs --cues');
  writeFileSync(`${cues}/${cname}.reached`, data);
  if (!wait) return;
  const deadline = performance.now() + 300_000;
  while (!existsSync(`${cues}/${cname}.go`)) {
    if (performance.now() > deadline) throw new Error(`no ${cname}.go within 300 s`);
    await sleep(50);
  }
}

function pngInfo(b64) {
  const raw = Buffer.from(b64, 'base64');
  const ok = raw.subarray(1, 4).toString() === 'PNG' && raw.subarray(12, 16).toString() === 'IHDR';
  return {
    bytes: raw.length,
    width: ok ? raw.readUInt32BE(16) : null,
    height: ok ? raw.readUInt32BE(20) : null,
    sha256: createHash('sha256').update(raw).digest('hex'),
  };
}

const capabilities = {};
if (elicit === 'url') capabilities.elicitation = { form: {}, url: {} };
if (elicit === 'form') capabilities.elicitation = { form: {} };
const client = new Client({ name, version: '1.32.2' }, { capabilities });
if (elicit !== 'none') {
  client.setRequestHandler(ElicitRequestSchema, async (request) => {
    emit({ elicitation: request.params });
    if (decline) return { action: 'decline' };
    if (request.params.mode === 'url') return { action: 'accept' };
    return { action: 'accept', content: { confirm: true } };
  });
}
const transport = new StdioClientTransport({
  command: 'python3',
  args: ['-I', tapScript, tap, '--', salsa, 'mcp', '--state-dir', state],
  stderr: 'pipe',
});
const errLog = createWriteStream(`${tap}.stderr`, { flags: 'a' });
transport.stderr?.pipe(errLog);

let labels = 0;
async function call(tool, args, label = `${tool}-${++labels}`, options = {}) {
  const sent = performance.now();
  const out = { label, tool, args, sent, wall_sent: Date.now() / 1000 }; // wall clock: hosts.sh's kill_wall is ordered against it
  try {
    const result = await client.callTool({ name: tool, arguments: args, _meta: { 'salsa/structuredContent': true } }, undefined, {
      timeout: 120_000,
      ...options,
    });
    out.is_error = Boolean(result.isError);
    const texts = (result.content || []).filter((c) => c.type === 'text').map((c) => c.text);
    out.line = texts.join('\n');
    out.texts = texts.length;
    out.content = (result.content || []).map((c) => c.type);
    out.sc = result.structuredContent ?? null;
    out.images = (result.content || [])
      .filter((c) => c.type === 'image')
      .map((c) => ({ mime: c.mimeType, ...pngInfo(c.data) }));
    out.result_keys = Object.keys(result).sort();
  } catch (e) {
    out.error = String(e?.message || e);
  }
  out.done = performance.now();
  out.wall_done = Date.now() / 1000; // wall clock: as wall_sent
  out.ms = Math.round(out.done - sent);
  emit(out);
  return out;
}
const sc = (r) => r.sc || {};
const click = (x, y) => ({ type: 'click', x, y });
// The centre of the I-th 64-pixel tile (20 a row on 1280x800), counting from tile row ROW. A loop's
// clicks each paint inside a tile of their own, so the paint of one click, which may land after the
// next observe, never changes the tile under a later click (stale_observation).
const tileCentre = (i, row) => [32 + 64 * (i % 20), 32 + 64 * (row + Math.floor(i / 20))];
// An act's arguments: a click at X,Y on HANDLE's screen at STEP, returning nothing.
const act = (handle, [x, y], step, extra) =>
  ({ handle, space: 'screen', actions: [click(x, y)], step, return: 'none', ...extra });

async function open(target, extra = {}) {
  const r = await call('session_open', { target, open_key: `s8ts-${target}-${rand()}`, ...extra }, `open-${target}`);
  if (r.error || r.is_error) throw new Error(`session_open ${target}: ${r.error || r.line}`);
  return r;
}

const scenarios = {
  async smoke() {
    const r = await open('s8');
    const h = sc(r).handle;
    await call('observe', { handle: h }, 'observe');
    await call('session_close', { handle: h }, 'close');
  },

  async images() {
    const r = await open('s8');
    await call('observe', { handle: sc(r).handle }, 'observe');
  },

  async retry() {
    const r = await open('s8');
    const h = sc(r).handle;
    const a1 = act(h, [100, 100], sc(r).step, { call_id: 'r1' });
    const pair = await Promise.all([call('act', a1, 'r1-a'), call('act', a1, 'r1-b')]);
    await call('act', a1, 'r1-after');
    const step = pair.map((p) => sc(p).step).find(Boolean);
    // The same click without a call_id: a fresh look first, so it isn't stale.
    const look = await call('observe', { handle: h }, 'look');
    const a2 = act(h, [300, 100], sc(look).step || step);
    await Promise.all([call('act', a2, 'n-a'), call('act', a2, 'n-b')]);
    const s = await open('dev-ssh');
    const run = { handle: sc(s).handle, cmd: 'echo $$ >>retry.txt', call_id: 'r2', yield_ms: 10000 };
    await Promise.all([call('shell_run', run, 'r2-a'), call('shell_run', run, 'r2-b')]);
  },

  async approval() {
    const r = await open('s8-prod');
    const h = sc(r).handle;
    await cue('held', h, false);
    await call('act', act(h, [640, 400], sc(r).step, { justification: "S8's approval scenario" }), 'held-act',
      { timeout: 200_000 });
  },

  async revoke() {
    // Kill: a loop of observes and clicks until a call ends with agent_killed.
    let r = await open('s8');
    let h = sc(r).handle;
    await cue('looping', h, false);
    for (let i = 0; i < 120; i++) {
      const o = await call('observe', { handle: h }, `kill-observe-${i}`);
      if (sc(o).code === 'agent_killed') break;
      const a = await call('act', act(h, tileCentre(i, 4), sc(o).step), `kill-act-${i}`);
      if (sc(a).code === 'agent_killed') break;
    }
    await cue('lift', h);
    r = await open('s8', {});
    await call('act', act(sc(r).handle, [700, 700], sc(r).step), 'after-lift');
    // Lease: pause, take_over, hand_back.
    r = await open('s8');
    h = sc(r).handle;
    const old = sc(r).step;
    await cue('pause', h);
    await call('act', act(h, [100, 600], old), 'paused-act');
    await cue('take_over', h);
    await call('act', act(h, [150, 600], old), 'revoked-act');
    await cue('hand_back', h);
    const w = await call('wait_event', { handle: h, timeout_ms: 10000 }, 'lease-wait');
    await call('act', act(h, [200, 600], old), 'old-step-act');
    await call('act', act(h, [250, 600], sc(w).step), 'new-step-act');
  },

  async timeout() {
    const s = await open('dev-ssh');
    const h = sc(s).handle;
    const j = await call('shell_run', { handle: h, cmd: 'sleep 300', yield_ms: 0 }, 'job');
    await call('wait_event', { handle: h, job: sc(j).job, timeout_ms: 60000 }, 'wait');
  },

  async parallel() {
    // 4 lanes, each 25 rounds of observe, then an act sent twice at once, in its own quadrant.
    const r = await open('s8', { run_id: 's8/l0' });
    const h = sc(r).handle;
    const lanes = [1, 2, 3, 4].map(async (n) => {
      const lane = `s8/l${n}`;
      const [ox, oy] = [n % 2 ? 0 : 640, n <= 2 ? 0 : 400];
      for (let round = 0; round < 25; round++) {
        const o = await call('observe', { handle: h, run_id: lane }, `l${n}-${round}-observe`);
        // A tile of its own in the lane's quadrant: 10 a row; rows 1-3, or 7-9 below y = 400.
        const x = ox + 32 + 64 * (round % 10);
        const y = (oy ? 480 : 96) + 64 * Math.floor(round / 10);
        const a = act(h, [x, y], sc(o).step, { run_id: lane, call_id: `l${n}-${round}` });
        await Promise.all([call('act', a, `l${n}-${round}-act`), call('act', a, `l${n}-${round}-resend`)]);
      }
    });
    await Promise.all(lanes);
  },
};

if (!scenarios[scenario]) {
  console.error(`unknown scenario ${scenario}`);
  process.exit(2);
}
await client.connect(transport);
emit({ protocol: client.getServerVersion() ? 'connected' : null, server: client.getServerVersion(),
  instructions: Boolean(client.getInstructions?.()) });
const listed = await client.listTools();
emit({ tools: listed.tools.map((t) => t.name) });
try {
  await scenarios[scenario]();
} finally {
  await client.close();
  errLog.end();
}

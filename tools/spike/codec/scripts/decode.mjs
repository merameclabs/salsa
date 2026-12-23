// decode.mjs BROWSER DIR name:codec ... — WebCodecs support and software decode time per frame in a Playwright browser.
// Each NAME is DIR/NAME.ivf (or .h264 with NAME.csv for the access units' sizes).
import { chromium, firefox, webkit } from 'playwright-core';
import http from 'node:http';
import fs from 'node:fs';
import path from 'node:path';

const [browserName, dir, ...streams] = process.argv.slice(2);
const server = http.createServer((req, res) => {
  const u = new URL(req.url, 'http://x');
  if (u.pathname === '/') { res.setHeader('content-type', 'text/html'); res.end('<!doctype html><title>decode</title>'); return; }
  const f = path.join(dir, path.basename(u.pathname));
  if (!fs.existsSync(f)) { res.statusCode = 404; res.end(); return; }
  res.end(fs.readFileSync(f));
});
await new Promise((r) => server.listen(0, '127.0.0.1', r));
const origin = `http://127.0.0.1:${server.address().port}`;
const browser = await { chromium, firefox, webkit }[browserName].launch({ headless: true });
const page = await browser.newPage();
page.on('console', (m) => process.stderr.write(`[page] ${m.text()}\n`));
await page.goto(origin + '/');
console.log(JSON.stringify({ browser: browserName, version: browser.version(), ua: await page.evaluate(() => navigator.userAgent) }));

const support = await page.evaluate(async () => {
  if (typeof VideoDecoder === 'undefined') return { VideoDecoder: false };
  const out = {};
  const codecs = ['avc1.42c01f', 'avc1.640028', 'vp8', 'vp09.00.31.08', 'vp09.01.31.08', 'av01.0.05M.08', 'av01.1.05H.08', 'hev1.1.6.L93.B0'];
  for (const codec of codecs) for (const hw of ['no-preference', 'prefer-software', 'prefer-hardware']) {
    try {
      const s = await VideoDecoder.isConfigSupported({ codec, codedWidth: 1280, codedHeight: 800, hardwareAcceleration: hw, optimizeForLatency: true });
      (out[codec] ||= {})[hw] = s.supported;
    } catch (e) { (out[codec] ||= {})[hw] = 'error: ' + e.message; }
  }
  return out;
});
console.log(JSON.stringify({ support }));

for (const s of streams) {
  const [name, codec, drop] = s.split(':');
  const res = await page.evaluate(async ({ name, codec, drop }) => {
    const get = async (p) => { const r = await fetch('/' + p); return r.ok ? new Uint8Array(await r.arrayBuffer()) : null; };
    let chunks = [];
    const ivf = await get(name + '.ivf');
    if (ivf) {
      const dv = new DataView(ivf.buffer);
      for (let o = 32; o + 12 <= ivf.length;) { const n = dv.getUint32(o, true); chunks.push(ivf.subarray(o + 12, o + 12 + n)); o += 12 + n; }
    } else {
      const raw = await get(name + '.h264');
      const csv = new TextDecoder().decode(await get(name + '.csv')).trim().split('\n').slice(1);
      let o = 0;
      for (const l of csv) { const n = +l.split(',')[1]; chunks.push(raw.subarray(o, o + n)); o += n; }
    }
    if (drop === 'dropodd') chunks = chunks.filter((_, i) => i % 2 === 0);
    if (drop === 'drop4') chunks = chunks.filter((_, i) => i % 4 === 0);
    const stats = (a) => { const s = [...a].sort((x, y) => x - y); return { med: +s[s.length >> 1].toFixed(2), p95: +s[Math.floor(s.length * 0.95)].toFixed(2), max: +s[s.length - 1].toFixed(2), mean: +(s.reduce((x, y) => x + y, 0) / s.length).toFixed(2) }; };
    const run = async (oneByOne) => {
      let pending = null, outputs = 0, error = null, format = null;
      const dec = new VideoDecoder({
        output: (f) => { outputs++; format = f.format; f.close(); if (pending) { const p = pending; pending = null; p(true); } },
        error: (e) => { error = String(e); if (pending) { const p = pending; pending = null; p(false); } },
      });
      dec.configure({ codec, codedWidth: 1280, codedHeight: 800, hardwareAcceleration: 'prefer-software', optimizeForLatency: true });
      const times = []; let held = 0;
      const t0 = performance.now();
      for (let i = 0; i < chunks.length && !error; i++) {
        const t = performance.now();
        const got = oneByOne ? new Promise((r) => { pending = r; setTimeout(() => { if (pending === r) { pending = null; r(null); } }, 250); }) : null;
        dec.decode(new EncodedVideoChunk({ type: i === 0 ? 'key' : 'delta', timestamp: i * 33333, data: chunks[i] }));
        if (oneByOne) { const ok = await got; if (ok === null) held++; else times.push(performance.now() - t); }
      }
      if (!error) await dec.flush().catch((e) => { error = String(e); });
      const total = performance.now() - t0;
      try { dec.close(); } catch {}
      return { frames: chunks.length, outputs, error, format, held_over_250ms: held, total_ms: +total.toFixed(1), per_frame_ms: +(total / chunks.length).toFixed(2), one: times.length ? stats(times) : null };
    };
    const one = await run(true);
    const all = [];
    for (let i = 0; i < 3; i++) all.push((await run(false)).per_frame_ms);
    return { name, codec, drop, bytes: chunks.reduce((a, c) => a + c.length, 0), one_in_one_out: one, throughput_ms_per_frame: all };
  }, { name, codec, drop }).catch((e) => ({ name, codec, error: String(e) }));
  console.log(JSON.stringify(res));
}
await browser.close();
server.close();

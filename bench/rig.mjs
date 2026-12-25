// The benchmark's browser: Playwright's Chromium (or a browser named by channel or executable),
// headless, at one size, signed in to both products, opening each product's SSH, VNC and RDP
// session by a function call, with DevTools' screencast of the page for reading pictures.
// smoke.mjs uses it; the measures will.
//
// One remote pixel is one page pixel in both products: every desktop is the viewport's size, and
// each product's pages are sized so that its session's box is too (`pageSizes`).

import { execFileSync } from 'node:child_process';
import path from 'node:path';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';
import { changed, firstPicture, pictureStats, realPicture, samples } from './frames.mjs';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const require = createRequire(path.join(HERE, '..', 'web', 'package.json'));
export const { chromium } = require('playwright-core');
export const { jpegjs, PNG } = require('playwright-core/lib/utilsBundle');

export const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

/**
 * The browser's arguments: its window the viewport's size (headless Chromium's is otherwise
 * 800 × 600, whatever the pages' sizes); each name of `resolve` at its address (the products are
 * `localhost` on the far end of the link); and the bench's own certificates trusted by their
 * public keys (`trust_spki`), for both products alike. Trusted, not waved through: a browser
 * that is told to ignore a certificate's errors keeps nothing of that site in its HTTP cache,
 * and every open would then download the product's whole web client again.
 */
export function launchArgs(cfg) {
  const rules = Object.entries(cfg.resolve ?? {}).map(([name, addr]) => `MAP ${name} ${addr}`);
  return [
    `--window-size=${cfg.viewport.width},${cfg.viewport.height}`,
    ...(rules.length ? [`--host-resolver-rules=${rules.join(', ')}`] : []),
    ...(cfg.trust_spki?.length ? [`--ignore-certificate-errors-spki-list=${cfg.trust_spki.join(',')}`] : []),
  ];
}

/** The browser and its one context. */
export async function launch(cfg) {
  const env = { ...process.env };
  delete env.DISPLAY;
  delete env.WAYLAND_DISPLAY;
  const browser = await chromium.launch({
    headless: true,
    env,
    args: launchArgs(cfg),
    ...(cfg.browser?.channel ? { channel: cfg.browser.channel } : {}),
    ...(cfg.browser?.executable ? { executablePath: cfg.browser.executable } : {}),
  });
  const context = await newContext(browser, cfg);
  return { browser, context };
}

/** A context of the browser's: a profile of its own, with an empty HTTP cache. `storageState`
 * signs it in as another context was (its cookies and local storage, nothing cached). */
export async function newContext(browser, cfg, { viewport = cfg.viewport, storageState } = {}) {
  // The clipboard, as a person who uses it has granted it (a headless browser refuses it
  // otherwise, and a product that then says so draws its notice over the session's picture).
  const context = await browser.newContext({ viewport, ignoreHTTPSErrors: !cfg.trust_spki?.length, permissions: ['clipboard-read', 'clipboard-write'], ...(storageState ? { storageState } : {}) });
  await context.addInitScript(pageHook);
  return context;
}

/** In every page, before its scripts: what Salsa's elements say of their session (their events
 * bubble and are composed). */
function pageHook() {
  window.__bench = { ready: false, status: null };
  document.addEventListener('salsa-ready', () => (window.__bench.ready = true), true);
  document.addEventListener('salsa-status', (e) => (window.__bench.status = e.detail ?? null), true);
}

/**
 * What the browser can do that the products' pictures depend on: WebTransport, and for each
 * video codec whether WebCodecs says it decodes it (`supported`, and `hardware` when asked to
 * prefer a hardware decoder) and whether it really does (`decoded`: one picture encoded here by
 * WebCodecs' own encoder and decoded again; null when the browser has no encoder for the codec,
 * so that nothing could be tried).
 */
export async function capabilities(context, cfg) {
  const page = await context.newPage();
  try {
    // A secure context, as the products' pages are: WebCodecs and WebTransport need one.
    await page.goto(cfg.urls.salsa + '/healthz').catch(() => {});
    return await page.evaluate(async () => {
      const codecs = {
        'avc1.42c028': 'H.264 Constrained Baseline',
        'avc1.640028': 'H.264 High',
        vp8: 'VP8',
        'vp09.00.40.08': 'VP9 profile 0',
        'av01.0.08M.08': 'AV1 Main',
        'hev1.1.6.L120.B0': 'H.265 Main',
      };
      const has = typeof VideoDecoder === 'function';
      const asked = async (codec, hardwareAcceleration) => {
        try {
          const a = await VideoDecoder.isConfigSupported({ codec, codedWidth: 1920, codedHeight: 1080, optimizeForLatency: true, hardwareAcceleration });
          return a.supported === true;
        } catch {
          return false;
        }
      };
      /** One 320 × 240 picture through the browser's encoder and back through its decoder. */
      const roundTrip = async (codec) => {
        if (typeof VideoEncoder !== 'function') return null;
        const config = { codec, width: 320, height: 240, bitrate: 500000, framerate: 30, ...(codec.startsWith('avc1') ? { avc: { format: 'annexb' } } : {}) };
        try {
          if ((await VideoEncoder.isConfigSupported(config)).supported !== true) return null;
        } catch {
          return null;
        }
        return await new Promise((resolve) => {
          const timer = setTimeout(() => resolve(false), 5000);
          const done = (ok) => {
            clearTimeout(timer);
            resolve(ok);
          };
          const decoder = new VideoDecoder({ output: (f) => { f.close(); done(true); }, error: () => done(false) });
          const encoder = new VideoEncoder({
            output: (chunk, meta) => {
              try {
                if (decoder.state === 'unconfigured') {
                  decoder.configure({ codec: meta?.decoderConfig?.codec ?? codec, codedWidth: 320, codedHeight: 240, optimizeForLatency: true });
                }
                decoder.decode(chunk);
                decoder.flush().catch(() => done(false));
              } catch {
                done(false);
              }
            },
            error: () => done(null),
          });
          try {
            encoder.configure(config);
            const canvas = new OffscreenCanvas(320, 240);
            const c = canvas.getContext('2d');
            c.fillStyle = '#246';
            c.fillRect(0, 0, 320, 240);
            c.fillStyle = '#fc0';
            c.fillRect(40, 40, 120, 80);
            const frame = new VideoFrame(canvas, { timestamp: 0 });
            encoder.encode(frame, { keyFrame: true });
            frame.close();
            encoder.flush().catch(() => done(null));
          } catch {
            done(null);
          }
        });
      };
      const decode = {};
      for (const [codec, name] of Object.entries(codecs)) {
        decode[codec] = has
          ? { name, supported: await asked(codec, 'no-preference'), hardware: await asked(codec, 'prefer-hardware'), decoded: await roundTrip(codec) }
          : { name, supported: false, hardware: false, decoded: null };
      }
      return {
        user_agent: navigator.userAgent,
        secure_context: window.isSecureContext,
        webtransport: typeof WebTransport === 'function',
        webcodecs: has,
        video_decode: decode,
        device_pixel_ratio: window.devicePixelRatio,
      };
    });
  } finally {
    await page.close();
  }
}

// --- Frames -------------------------------------------------------------------------------------

const cache = new WeakMap();
export function decode(frame) {
  let img = cache.get(frame);
  if (!img) {
    img = jpegjs.decode(Buffer.from(frame.data, 'base64'), { useTArray: true });
    cache.set(frame, img);
  }
  return img;
}

/** The page's screencast: every frame since `start()`, with its time (ms, the browser's clock,
 * which is Date.now()'s on this machine). */
export class Screencast {
  constructor(cdp) {
    this.cdp = cdp;
    this.frames = [];
    cdp.on('Page.screencastFrame', (f) => {
      this.frames.push({ t: f.metadata.timestamp * 1000, data: f.data });
      cdp.send('Page.screencastFrameAck', { sessionId: f.sessionId }).catch(() => {});
    });
  }
  /** `scale` under 1 asks for smaller frames (cheaper to read, for a scene of big blocks). */
  async start({ scale = 1, page = null } = {}) {
    this.frames = [];
    this.scale = scale;
    const size = scale === 1 || !page ? {} : { maxWidth: Math.round(page.width * scale), maxHeight: Math.round(page.height * scale) };
    await this.cdp.send('Page.startScreencast', { format: 'jpeg', quality: 85, everyNthFrame: 1, ...size });
  }
  async stop() {
    await this.cdp.send('Page.stopScreencast').catch(() => {});
  }
  /** Frames from `t` on, and the last one before it. */
  since(t) {
    let i = this.frames.findIndex((f) => f.t >= t);
    if (i < 0) i = this.frames.length;
    return this.frames.slice(Math.max(0, i - 1));
  }
  /** Keeps only the last frame (the picture now), to bound memory. */
  trim() {
    this.frames = this.frames.slice(-1);
  }
  last() {
    return this.frames[this.frames.length - 1] ?? null;
  }
}

/** Waits until the region's picture has stopped changing for `quietMs` (a blinking cursor is too
 * small to count), at least `minMs` from now, or the deadline. True when it settled. */
export async function settle(cast, region, { quietMs = 1500, deadlineMs = 30000, minMs = 0 } = {}) {
  const start = Date.now();
  const end = start + deadlineMs;
  for (;;) {
    await sleep(250);
    const last = cast.last();
    const now = Date.now();
    if (last !== null && now - start >= minMs) {
      if (now - last.t >= quietMs) return true;
      // Frames still come: compare the newest with the one quietMs before it.
      const older = [...cast.frames].reverse().find((f) => f.t <= last.t - quietMs);
      if (older && now - cast.frames[0].t >= quietMs) {
        const pts = samples(decode(last), region, 4);
        const moving = cast.frames.filter((f) => f.t > older.t);
        if (moving.every((f) => changed(decode(f), decode(older), pts) < 0.003)) return true;
      }
    }
    if (now > end) return false;
  }
}

/** As `settle`, but not on an empty picture: a product can say it is connected, and its page
 * be still, a while before the session's picture comes. Waits for a still picture that is a
 * real one of `protocol`'s kind (frames.mjs, `realPicture`), or the deadline. */
export async function settleOnPicture(cast, region, protocol, { quietMs = 1500, deadlineMs = 30000, minMs = 0 } = {}) {
  const end = Date.now() + deadlineMs;
  for (;;) {
    const settled = await settle(cast, region, { quietMs, minMs, deadlineMs: Math.max(1000, end - Date.now()) });
    const last = cast.last();
    if (settled && last !== null && realPicture(pictureStats(decode(last), region), protocol)) return true;
    if (Date.now() >= end) return false;
    await sleep(200);
  }
}

// --- The link's counters ---------------------------------------------------------------------------

/** The bytes the browser's end of the link has received (`down`) and sent (`up`), now: every
 * packet of this browser's, both products' alike, counted on the browser's side of the shaping. */
export function linkCounters(cfg) {
  const text = execFileSync(cfg.link.ip, ['-s', '-j', 'link', 'show', 'dev', cfg.link.device], { encoding: 'utf8' });
  const stats = JSON.parse(text)[0].stats64;
  return { t: Date.now(), down: stats.rx.bytes, up: stats.tx.bytes, down_packets: stats.rx.packets, up_packets: stats.tx.packets };
}

// --- The products ---------------------------------------------------------------------------------

export const PROTOCOLS = ['ssh', 'vnc', 'rdp'];

export const PRODUCTS = {
  salsa: {
    home: (cfg) => cfg.urls.salsa + '/app/',
    /** Through the identity provider (Dex), as a person signs in. */
    async signIn(page, cfg, timeout) {
      await page.goto(cfg.urls.salsa + '/app/', { timeout });
      await page.locator('[data-testid=app-sign-in-oidc]').click({ timeout });
      await page.locator('#login').fill(cfg.salsa.user, { timeout });
      await page.locator('#password').fill(cfg.salsa.password);
      await page.locator('#submit-login').click();
      await page.waitForURL((u) => u.href.startsWith(cfg.urls.salsa) && !u.pathname.startsWith('/auth'), { timeout });
      await page.locator(`a[href$="/targets/${cfg.targets.ssh}"]`).first().waitFor({ timeout });
    },
    signedOut: (page) => page.locator('[data-testid=app-sign-in-oidc]'),
    link: (page, name) => page.locator(`a[href$="/targets/${name}"]`).first(),
    region: 'salsa-terminal, salsa-desktop',
    /** Connected: the element said `salsa-ready`. */
    ready: () => window.__bench?.ready === true,
    /** Why the session is over, when it is: the element's status. */
    failed: () => {
      const st = window.__bench?.status;
      if (!st) return null;
      return st.error ?? (st.status === 'closed' || st.status === 'error' ? st.status : null);
    },
    /** What Salsa's element says of its session: the transport it took, and a desktop's egress and
     * size. */
    info: () => {
      const el = document.querySelector('salsa-terminal, salsa-desktop');
      const status = window.__bench?.status ?? el?.status ?? null;
      const details = el && 'details' in el ? el.details : null;
      return {
        transport: status?.transport ?? null,
        session: status?.session ?? null,
        egress: details?.egress ?? null,
        display: details?.display ?? null,
        still: details?.still ?? null,
      };
    },
  },
  guacamole: {
    home: (cfg) => cfg.urls.guacamole,
    async signIn(page, cfg, timeout) {
      await page.goto(cfg.urls.guacamole, { timeout });
      await page.locator('input[name=username]').fill(cfg.guacamole.user, { timeout });
      await page.locator('input[name=password]').fill(cfg.guacamole.password);
      await page.locator('input[type=submit], button[type=submit]').first().click();
      await page.getByText(cfg.targets.ssh).first().waitFor({ timeout });
    },
    signedOut: (page) => page.locator('input[name=username]:visible'),
    link: (page, name) => page.locator('a[href^="#/client/"]', { hasText: name }).first(),
    region: '.client-main .display',
    /** Connected: its status dialog is gone and the display has a size. */
    ready: () => {
      const d = document.querySelector('.client-main .display');
      const modal = document.querySelector('.client-status-modal, guac-modal .notification');
      return d !== null && d.getBoundingClientRect().width > 0 && (modal === null || modal.offsetParent === null);
    },
    /** Why the session is over, when it is: the status dialog's words. */
    failed: () => {
      const m = document.querySelector('.client-status-modal, guac-modal .notification');
      return m !== null && m.offsetParent !== null ? (m.textContent ?? '').replace(/\s+/g, ' ').trim().slice(0, 160) || 'a dialog' : null;
    },
    /** Guacamole's display says its size by its element's (its canvases grow in steps). */
    info: () => {
      const d = document.querySelector('.client-main .display > div');
      const r = d?.getBoundingClientRect();
      return {
        transport: null,
        session: null,
        egress: null,
        display: r ? { width: Math.round(r.width), height: Math.round(r.height), scale: 100 } : null,
        still: null,
      };
    },
  },
};

/** Signs in to both products, each in a page it then closes, and sizes each product's pages
 * (`pageSizes`). */
export async function signIn(context, cfg, timeout = 60000) {
  for (const product of Object.keys(PRODUCTS)) {
    const page = await context.newPage();
    try {
      await PRODUCTS[product].signIn(page, cfg, timeout);
    } finally {
      await page.close();
    }
  }
  cfg.pages = await pageSizes(context, cfg, timeout);
}

/**
 * The size of each product's pages, such that its session is shown in a box of the viewport's
 * size (the desktops' own size) as the product opens it. Guacamole's session is its whole page.
 * Salsa's is inside its app, so its pages are larger by what the app puts around a session,
 * which is measured here on its SSH target. A desktop that asks its host for the size it is
 * shown at (rdp) then asks for the same screen in both products, from its first connection.
 */
export async function pageSizes(context, cfg, timeout = 60000) {
  const { width, height } = cfg.viewport;
  const page = await context.newPage();
  try {
    await page.goto(PRODUCTS.salsa.home(cfg), { timeout });
    await PRODUCTS.salsa.link(page, cfg.targets.ssh).click({ timeout });
    await page.waitForFunction(PRODUCTS.salsa.ready, null, { timeout, polling: 50 });
    const box = await regionOf(page, PRODUCTS.salsa.region, cfg.viewport);
    // Where each product's session is in its page: the same place whatever the page's size.
    cfg.boxes = { guacamole: { x: 0, y: 0 }, salsa: { x: Math.round(box.x), y: Math.round(box.y) } };
    return {
      guacamole: { width, height },
      salsa: { width: width + Math.round(width - box.width), height: height + Math.round(height - box.height) },
    };
  } finally {
    await page.close();
  }
}

export async function regionOf(page, selector, viewport) {
  const box = await page.evaluate((sel) => {
    const el = [...document.querySelectorAll(sel)].find((e) => e.getBoundingClientRect().width > 0);
    if (!el) return null;
    const r = el.getBoundingClientRect();
    const x = Math.max(0, r.left);
    const y = Math.max(0, r.top);
    return { x, y, width: Math.min(innerWidth, r.right) - x, height: Math.min(innerHeight, r.bottom) - y };
  }, selector);
  return box ?? { x: 0, y: 0, ...viewport };
}

/**
 * Opens a product's connection as a person does: its home page, in a page of its own, then a
 * click on the connection. Waits until the product says it is connected and the picture has
 * settled. Returns the session: its page, screencast, region, the time from the click to the
 * first picture (ms; null when none), and what the product says of it.
 */
export async function open(context, cfg, product, protocol, { timeout = 60000, quietMs = 1500, minMs = 0, pause = 500, beforeClick = null } = {}) {
  const p = PRODUCTS[product];
  const name = cfg.targets[protocol];
  const page = await context.newPage();
  if (cfg.pages?.[product]) await page.setViewportSize(cfg.pages[product]);
  const cdp = await context.newCDPSession(page);
  await page.goto(p.home(cfg), { timeout });
  const link = p.link(page, name);
  // A product that keeps its sign-in in the page asks again in a new one.
  await link.or(p.signedOut(page)).first().waitFor({ timeout });
  if (!(await link.isVisible())) await p.signIn(page, cfg, timeout);
  await link.waitFor({ timeout });
  await sleep(pause);
  const cast = new Screencast(cdp);
  await cast.start();
  await sleep(pause + 200);
  if (beforeClick) await beforeClick(page);
  const box = await link.boundingBox();
  const bytes0 = linkCounters(cfg);
  const t0 = Date.now();
  await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
  const deadline = t0 + timeout;
  const connected = await page
    .waitForFunction(p.ready, null, { timeout: Math.max(1000, deadline - Date.now()), polling: 50 })
    .then(() => true, () => false);
  await sleep(300);
  const session = { product, protocol, name, page, cdp, cast, connected, t0 };
  session.region = await regionOf(page, p.region, cfg.viewport);
  session.settled = await settleOnPicture(cast, session.region, protocol, { quietMs, minMs, deadlineMs: Math.max(minMs + 5000, deadline - Date.now()) });
  const bytes1 = linkCounters(cfg);
  session.first_picture_ms = firstPicture(cast.since(t0), t0, session.region, decode);
  session.open_bytes = { down: bytes1.down - bytes0.down, up: bytes1.up - bytes0.up, seconds: (bytes1.t - bytes0.t) / 1000 };
  session.url = page.url();
  return session;
}

// --- Work in a session ------------------------------------------------------------------------------

/** One key, down and up, as DevTools sends it: `x`, `Enter`. */
export async function key(cdp, k) {
  const code = k.length === 1 ? `Key${k.toUpperCase()}` : k;
  const vk = k.length === 1 ? k.toUpperCase().charCodeAt(0) : { Enter: 13, Escape: 27 }[k];
  const text = k.length === 1 ? k : k === 'Enter' ? '\r' : undefined;
  await cdp.send('Input.dispatchKeyEvent', { type: 'keyDown', key: k, code, windowsVirtualKeyCode: vk, ...(text ? { text } : {}) });
  await cdp.send('Input.dispatchKeyEvent', { type: 'keyUp', key: k, code, windowsVirtualKeyCode: vk });
}

/** Waits until a frame has come since `t0` and none for `quietMs`, or the deadline: a key's
 * picture has been drawn. Decodes nothing while it waits. */
export async function quiet(cast, t0, { quietMs = 350, deadlineMs = 4000 } = {}) {
  const end = Date.now() + deadlineMs;
  for (;;) {
    await sleep(40);
    const last = cast.last();
    const now = Date.now();
    if (last && last.t >= t0 && now - last.t >= quietMs) return true;
    if (now > end) return false;
  }
}

/** The session's box as real pixels: a PNG screenshot of its region, decoded ({width, height,
 * data: RGBA}), and when it was taken (the middle of the call). */
export async function shot(session) {
  const r = session.region;
  const t0 = Date.now();
  const png = await session.page.screenshot({ type: 'png', clip: { x: r.x, y: r.y, width: r.width, height: r.height } });
  return { t: (t0 + Date.now()) / 2, png };
}

export function decodePng(buffer) {
  const img = PNG.sync.read(buffer);
  return { width: img.width, height: img.height, data: img.data };
}

/**
 * Whether the session shows its remote screen at one remote pixel to a page pixel, in a box of
 * the viewport's size: {ok, region, display}. Both products do as they open, in pages of
 * `pageSizes`' sizes: no full screen is needed, and none is used (a full screen changes the
 * size an rdp desktop asks its host for, mid-session). A Salsa desktop is set to 100 % zoom all
 * the same, so that it stays at one to one whatever its box.
 */
export async function oneToOne(session, cfg) {
  const { page, product, protocol } = session;
  if (product === 'salsa') {
    await page.evaluate(() => document.querySelectorAll('salsa-desktop').forEach((d) => d.setAttribute('zoom', '100%')));
    await sleep(300);
  }
  const region = (session.region = await regionOf(page, PRODUCTS[product].region, cfg.viewport));
  const { display } = await page.evaluate(PRODUCTS[product].info);
  const { width, height } = cfg.viewport;
  const ok = Math.round(region.width) === width && Math.round(region.height) === height &&
    (protocol === 'ssh' || (display?.width === width && display?.height === height));
  return { ok, region, display };
}

/** What a session shows and says now: the picture's statistics in its region (frames.mjs), the
 * frame's size, and the product's own account of it. */
export async function describe(session) {
  const last = session.cast.last();
  const img = last ? decode(last) : null;
  const info = await session.page.evaluate(PRODUCTS[session.product].info);
  return {
    ...info,
    frame: img ? { width: img.width, height: img.height } : null,
    picture: img ? pictureStats(img, session.region) : null,
    region: session.region,
  };
}

/** Why a session is over (the product's own word for it), or null while it lives. */
export function failure(session) {
  return session.page.evaluate(PRODUCTS[session.product].failed).catch((e) => `the page: ${String(e.message).split('\n')[0]}`);
}

/**
 * Closes a session and its page. Salsa's session is closed as its own Close does it (the
 * element's `close()`): a page that just goes away leaves its session on the server for a
 * minute, waiting for the page to come back, and it would still be there, and still connected
 * to the target, under the next measure. Guacamole's session ends with its page.
 */
export async function close(session) {
  await session.cast.stop();
  if (session.product === 'salsa') {
    await session.page
      .evaluate(async () => {
        const el = document.querySelector('salsa-terminal, salsa-desktop');
        if (!el || typeof el.close !== 'function') return;
        el.close();
        const end = Date.now() + 2000;
        while (Date.now() < end && !['closed', 'error', 'idle'].includes(window.__bench?.status?.status)) await new Promise((r) => setTimeout(r, 30));
      })
      .catch(() => {});
  }
  await session.page.close();
}

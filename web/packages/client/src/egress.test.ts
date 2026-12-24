import assert from 'node:assert/strict';
import { test } from 'node:test';

import {
  type DecoderHost,
  PROBE_CONFIG,
  PROBE_CONFIGS,
  canDecode,
  canDecodeH264,
  chooseEgress,
  decodableCodecs,
  desktopMode,
  egressParam,
  joinEgress,
  openEgress,
} from './egress.ts';
import { poolSize } from './display/pool.ts';

/** A browser whose `VideoDecoder` answers `supported`, recording what it was asked. */
function host(supported: boolean | 'throws'): { host: DecoderHost; asked: unknown[] } {
  const asked: unknown[] = [];
  return {
    asked,
    host: {
      VideoDecoder: {
        isConfigSupported: (config) => {
          asked.push(config);
          return supported === 'throws' ? Promise.reject(new Error('no')) : Promise.resolve({ supported });
        },
      },
    },
  };
}

/** A browser whose `VideoDecoder` takes the codec strings that start with one of `prefixes`. */
function decodes(...prefixes: string[]): DecoderHost {
  return {
    VideoDecoder: {
      isConfigSupported: (config) => Promise.resolve({ supported: prefixes.some((p) => config.codec.startsWith(p)) }),
    },
  };
}

test('the page says which of the codecs of the gateway\'s video it decodes, in the server\'s order', async () => {
  // Each codec's probe: a 1080p stream's codec string, with optimizeForLatency.
  assert.deepEqual(PROBE_CONFIGS, {
    av1: { codec: 'av01.0.08M.08', codedWidth: 1920, codedHeight: 1080, optimizeForLatency: true },
    vp9: { codec: 'vp09.00.40.08', codedWidth: 1920, codedHeight: 1080, optimizeForLatency: true },
    h264: { codec: 'avc1.42c028', codedWidth: 1920, codedHeight: 1080, optimizeForLatency: true },
  });
  const h = host(true);
  assert.deepEqual(await decodableCodecs(h.host), ['av1', 'vp9', 'h264']);
  assert.deepEqual(h.asked, [PROBE_CONFIGS.av1, PROBE_CONFIGS.vp9, PROBE_CONFIGS.h264]);
  // Chromium and Firefox: all three, or all but H.264 (a Firefox with no system decoder).
  assert.deepEqual(await decodableCodecs(decodes('av01', 'vp09')), ['av1', 'vp9']);
  // A Safari without an AV1 hardware decoder.
  assert.deepEqual(await decodableCodecs(decodes('vp09', 'avc1')), ['vp9', 'h264']);
  assert.deepEqual(await decodableCodecs(decodes('avc1')), ['h264']);
  // None: a decoder that takes none of them, one that throws, and no VideoDecoder at all.
  assert.deepEqual(await decodableCodecs(host(false).host), []);
  assert.deepEqual(await decodableCodecs(host('throws').host), []);
  assert.deepEqual(await decodableCodecs({}), []);
  assert.equal(await canDecode(decodes('av01'), 'av1'), true);
  assert.equal(await canDecode(decodes('av01'), 'h264'), false);
  assert.equal(await canDecodeH264(decodes('av01')), false);
  // V is asked for while the page decodes any of them: the server serves it in one the page
  // decodes, or rects in its place; a page that decodes none asks for rects itself.
  const any = async (host: DecoderHost) => (await decodableCodecs(host)).length > 0;
  assert.equal(await chooseEgress(null, () => any(decodes('av01'))), 'v');
  assert.equal(await chooseEgress(null, () => any(decodes('avc1'))), 'v');
  assert.equal(await chooseEgress(null, () => any(decodes())), 'rects');
  assert.equal(await chooseEgress(null, () => any({})), 'rects');
});

test('the page asks for V by default', async () => {
  const h = host(true);
  assert.equal(await chooseEgress(egressParam(''), () => canDecodeH264(h.host)), 'v');
  assert.equal(await chooseEgress(egressParam('?egress=v'), () => canDecodeH264(h.host)), 'v');
  assert.equal(await chooseEgress(egressParam('?join=s-1&egress=unknown'), () => canDecodeH264(h.host)), 'v');
  // The probe: the 1080p codec string, with optimizeForLatency.
  assert.deepEqual(h.asked[0], PROBE_CONFIG);
  assert.deepEqual(PROBE_CONFIG, { codec: 'avc1.42c028', codedWidth: 1920, codedHeight: 1080, optimizeForLatency: true });
});

test('?egress=rects asks for rects', async () => {
  const h = host(true);
  assert.equal(await chooseEgress(egressParam('?egress=rects'), () => canDecodeH264(h.host)), 'rects');
  assert.equal(await chooseEgress(egressParam('?join=s-1&egress=rects'), () => canDecodeH264(h.host)), 'rects');
  assert.equal(h.asked.length, 0, 'no probe is needed');
});

test('?egress=stills asks a Join or Resume for stills, and an Open for V', async () => {
  for (const supported of [true, false] as const) {
    const h = host(supported);
    const fallback = await chooseEgress(egressParam('?join=s-1&egress=stills'), () => canDecodeH264(h.host));
    assert.equal(fallback, 'stills', 'stills need no decoder');
    assert.equal(h.asked.length, 0, 'no probe is needed');
    for (const desktop of [true, false]) {
      assert.equal(openEgress(egressParam('?egress=stills'), desktop, fallback), 'v');
    }
  }
});

test('a vnc open asks for V in desktop mode too, and for passthrough when the host asks', async () => {
  const h = host(true);
  const fallback = await chooseEgress(egressParam(''), () => canDecodeH264(h.host));
  // The gateway's video on every link: Tight's JPEG, which passthrough relays on a LAN, is several
  // times its bytes, and a still screen comes exact over the video.
  assert.equal(openEgress(egressParam(''), true, fallback, 'vnc'), 'v');
  assert.equal(openEgress(egressParam(''), false, fallback, 'vnc'), 'v');
  // An rdp open's default is its host's own codecs.
  assert.equal(openEgress(egressParam(''), true, fallback, 'rdp'), 'passthrough');
  assert.equal(openEgress(egressParam(''), true, fallback), 'passthrough');
  const asked = egressParam('?egress=passthrough');
  assert.equal(openEgress(asked, true, await chooseEgress(asked, () => canDecodeH264(h.host)), 'vnc'), 'passthrough');
  assert.equal(openEgress(egressParam('?egress=v'), true, await chooseEgress(egressParam('?egress=v'), () => canDecodeH264(h.host)), 'vnc'), 'v');
});

test("a browser that can't decode the gateway's video asks for rects", async () => {
  for (const supported of [false, 'throws'] as const) {
    assert.equal(await chooseEgress(egressParam(''), () => canDecodeH264(host(supported).host)), 'rects', String(supported));
    assert.equal(await chooseEgress(egressParam('?egress=v'), () => canDecodeH264(host(supported).host)), 'rects');
  }
  // No VideoDecoder at all.
  assert.equal(await chooseEgress(egressParam(''), () => canDecodeH264({})), 'rects');
});

test('an rdp open asks for passthrough in desktop mode, and ?egress= overrides it', async () => {
  const h = host(true);
  const fallback = (search: string) => chooseEgress(egressParam(search), () => canDecodeH264(h.host));
  // Desktop mode: an open and a join (and its resumes) ask for passthrough.
  assert.equal(openEgress(egressParam(''), true, await fallback('')), 'passthrough');
  assert.equal(openEgress(egressParam('?join=s-1'), true, await fallback('?join=s-1')), 'passthrough');
  assert.equal(joinEgress(egressParam('?join=s-1'), true, await fallback('?join=s-1')), 'passthrough');
  // Outside desktop mode: the load-time default.
  assert.equal(openEgress(egressParam(''), false, await fallback('')), 'v');
  assert.equal(openEgress(egressParam(''), false, 'rects'), 'rects');
  assert.equal(joinEgress(egressParam(''), false, await fallback('')), 'v');
  assert.equal(joinEgress(egressParam(''), false, 'rects'), 'rects');
  // ?egress= is sent as given, whatever the mode and the target.
  for (const desktop of [true, false]) {
    assert.equal(openEgress(egressParam('?egress=v'), desktop, await fallback('?egress=v')), 'v');
    assert.equal(openEgress(egressParam('?egress=rects'), desktop, await fallback('?egress=rects')), 'rects');
    assert.equal(openEgress(egressParam('?egress=passthrough'), desktop, await fallback('?egress=passthrough')), 'passthrough');
    assert.equal(joinEgress(egressParam('?egress=v'), desktop, await fallback('?egress=v')), 'v');
    assert.equal(joinEgress(egressParam('?egress=stills'), desktop, await fallback('?egress=stills')), 'stills');
  }
  // An unknown value is no override.
  assert.equal(openEgress(egressParam('?egress=x'), true, await fallback('?egress=x')), 'passthrough');
  // Desktop mode is the WASM codecs and WebGL2. Not H.264: a host's own H.264 is relayed only
  // to a page that says it decodes it, so a browser without it draws every other codec.
  assert.equal(desktopMode({ wasm: true, webgl2: true, h264: true }), true);
  assert.equal(desktopMode({ wasm: true, webgl2: true, h264: false }), true);
  for (const missing of ['wasm', 'webgl2'] as const) {
    assert.equal(desktopMode({ wasm: true, webgl2: true, h264: true, [missing]: false }), false, missing);
  }
  // The Progressive pool: one core left for the rest, at least 1 and at most 4 workers.
  assert.deepEqual([1, 2, 3, 4, 5, 8, 16, undefined].map(poolSize), [1, 1, 2, 3, 4, 4, 4, 1]);
});

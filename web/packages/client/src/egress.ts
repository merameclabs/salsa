// The desktop egress the page asks for, chosen once at load, before the
// first `Open`, `Join` or `Resume`: `?egress=rects` gives the lossless rects (channel 16), and
// `?egress=v` or no parameter gives V, the gateway's H.264 (channel 17). A browser that can't
// decode H.264 with WebCodecs gets rects instead. In desktop mode (WebGL2, the WASM
// codecs and WebCodecs) a desktop's `Open` asks for passthrough, and `?egress=` overrides it: the
// gateway serves an rdp opener passthrough, and a vnc opener V until its link is a LAN's, where it
// comes to passthrough and gets Tight's JPEG as the server made it (display-and-media.md §6). The
// probe runs on the main thread, so a test can replace `VideoDecoder.isConfigSupported` before the
// page loads. A `Join` in desktop mode asks for passthrough too:
// the gateway serves a joiner V, and a watcher who
// takes over an agent's rdp desktop comes to passthrough at an `Epoch`.

import { EGRESSES, type Egress } from './swp/index.ts';

/** The probe's configuration: Constrained Baseline at level 4.0, a 1080p desktop's. */
export const PROBE_CONFIG = {
  codec: 'avc1.42c028',
  codedWidth: 1920,
  codedHeight: 1080,
  optimizeForLatency: true,
} as const;

/** What the probe needs of the browser: its `VideoDecoder`, if it has one. */
export interface DecoderHost {
  VideoDecoder?: { isConfigSupported(config: typeof PROBE_CONFIG): Promise<{ supported?: boolean }> };
}

/** Whether the browser decodes H.264 with WebCodecs: `VideoDecoder` exists, and accepts the probe's
 * configuration. */
export async function canDecodeH264(host: DecoderHost): Promise<boolean> {
  const decoder = host.VideoDecoder;
  if (decoder === undefined) return false;
  try {
    const answer = await decoder.isConfigSupported(PROBE_CONFIG);
    return answer.supported === true;
  } catch {
    return false;
  }
}

/** `?egress=` in the page's query string `search`, when it names an egress. */
export function egressParam(search: string): Egress | null {
  const asked = new URLSearchParams(search).get('egress');
  return EGRESSES.find((e) => e === asked) ?? null;
}

/** The page's load-time egress, for every `Join` and `Resume` and every `Open` outside desktop
 * mode: rects or passthrough when the host `asked` for it (`?egress=`, or the session's
 * `egress` option); V otherwise, or rects when `canDecode` says the browser can't decode H.264. */
export async function chooseEgress(asked: Egress | null, canDecode: () => Promise<boolean>): Promise<Egress> {
  // Stills need no decoder: a `Join` or `Resume` asks for them.
  if (asked === 'rects' || asked === 'passthrough' || asked === 'stills') return asked;
  return (await canDecode()) ? 'v' : 'rects';
}

/** What desktop mode needs (display-and-media.md §8): the WASM codecs
 * compiled and instantiated, a WebGL2 context, and WebCodecs' H.264. */
export interface DesktopCapabilities {
  wasm: boolean;
  webgl2: boolean;
  h264: boolean;
}

export function desktopMode(c: DesktopCapabilities): boolean {
  return c.wasm && c.webgl2 && c.h264;
}

/** The egress a `Join`, and its attachment's every `Resume`, asks for: what the host `asked` for,
 * as given (the load-time `fallback` holds it); otherwise passthrough in desktop mode, which the
 * gateway serves as V until the watcher holds an agent's rdp desktop's lease (a full primary, as
 * an rdp opener is), and the load-time default outside it. */
export function joinEgress(asked: Egress | null, desktop: boolean, fallback: Egress): Egress {
  return asked === null && desktop ? 'passthrough' : fallback;
}

/** The egress a desktop's `Open` asks for: what the host `asked` for, as
 * given (the load-time `fallback` holds it); otherwise passthrough in desktop mode (an rdp or a
 * vnc target), and the load-time default outside it. */
export function openEgress(asked: Egress | null, desktop: boolean, fallback: Egress): Egress {
  // Stills are for watchers: an `Open` sends V in their place.
  if (fallback === 'stills') return 'v';
  if (asked !== null) return fallback;
  return desktop ? 'passthrough' : fallback;
}

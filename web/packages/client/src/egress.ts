// The desktop egress the page asks for, chosen once at load, before the
// first `Open`, `Join` or `Resume`: `?egress=rects` gives the lossless rects (channel 16), and
// `?egress=v` or no parameter gives V, the gateway's video (channel 17): AV1, or H.264 from a
// server built with its encoder. The page says which of the codecs its WebCodecs decodes
// (`video` on each `Open`, `Join` and `Resume`: `decodableCodecs`), and the server serves V in
// one of them or, when the page decodes none it makes, rects in its place (stills of an rdp
// desktop). A browser with no `VideoDecoder`, or one that decodes none of the codecs, asks for
// rects itself. In desktop mode (WebGL2 and the WASM
// codecs) a desktop's `Open` asks for passthrough, and `?egress=` overrides it: the
// gateway serves an rdp opener passthrough, and a vnc opener V until its link is a LAN's, where it
// comes to passthrough and gets Tight's JPEG as the server made it (display-and-media.md §6). The
// probe runs on the main thread, so a test can replace `VideoDecoder.isConfigSupported` before the
// page loads. A `Join` in desktop mode asks for passthrough too:
// the gateway serves a joiner V, and a watcher who
// takes over an agent's rdp desktop comes to passthrough at an `Epoch`.

import { EGRESSES, VIDEO_CODECS, type Egress, type VideoCodec } from './swp/index.ts';

/** A probe's configuration: a codec string and a 1080p desktop's picture. */
export interface ProbeConfig {
  codec: string;
  codedWidth: number;
  codedHeight: number;
  optimizeForLatency: boolean;
}

const probe = (codec: string): ProbeConfig => ({ codec, codedWidth: 1920, codedHeight: 1080, optimizeForLatency: true });

/** Each codec's probe, a 1080p desktop's stream: AV1 Main at level 4.0, VP9 profile 0 at level
 * 4.0, and H.264 Constrained Baseline at level 4.0. */
export const PROBE_CONFIGS: Record<VideoCodec, ProbeConfig> = {
  av1: probe('av01.0.08M.08'),
  vp9: probe('vp09.00.40.08'),
  h264: probe('avc1.42c028'),
};

/** H.264's probe. */
export const PROBE_CONFIG = PROBE_CONFIGS.h264;

/** What the probe needs of the browser: its `VideoDecoder`, if it has one. */
export interface DecoderHost {
  VideoDecoder?: { isConfigSupported(config: ProbeConfig): Promise<{ supported?: boolean }> };
}

/** Whether the browser decodes `codec` with WebCodecs: `VideoDecoder` exists, and accepts the
 * codec's probe. */
export async function canDecode(host: DecoderHost, codec: VideoCodec): Promise<boolean> {
  const decoder = host.VideoDecoder;
  if (decoder === undefined) return false;
  try {
    const answer = await decoder.isConfigSupported(PROBE_CONFIGS[codec]);
    return answer.supported === true;
  } catch {
    return false;
  }
}

/** Whether the browser decodes H.264 with WebCodecs: what an rdp host's own H.264 (the Video
 * profile's passthrough) and a recording of it need. */
export function canDecodeH264(host: DecoderHost): Promise<boolean> {
  return canDecode(host, 'h264');
}

/** The codecs of the gateway's video that the browser decodes with WebCodecs, in the server's
 * order of choice: what `video` on `Open`, `Join` and `Resume` says. */
export async function decodableCodecs(host: DecoderHost): Promise<VideoCodec[]> {
  const can = await Promise.all(VIDEO_CODECS.map((codec) => canDecode(host, codec)));
  return VIDEO_CODECS.filter((_, i) => can[i]);
}

/** `?egress=` in the page's query string `search`, when it names an egress. */
export function egressParam(search: string): Egress | null {
  const asked = new URLSearchParams(search).get('egress');
  return EGRESSES.find((e) => e === asked) ?? null;
}

/** The page's load-time egress, for every `Join` and `Resume` and every `Open` outside desktop
 * mode: rects or passthrough when the host `asked` for it (`?egress=`, or the session's
 * `egress` option); V otherwise, or rects when `canDecode` says the browser decodes none of the
 * gateway's video codecs. */
export async function chooseEgress(asked: Egress | null, canDecode: () => Promise<boolean>): Promise<Egress> {
  // Stills need no decoder: a `Join` or `Resume` asks for them.
  if (asked === 'rects' || asked === 'passthrough' || asked === 'stills') return asked;
  return (await canDecode()) ? 'v' : 'rects';
}

/** What the page can draw a desktop's own stream with (display-and-media.md §8): the WASM
 * codecs compiled and instantiated, a WebGL2 context, and WebCodecs' H.264. */
export interface DesktopCapabilities {
  wasm: boolean;
  webgl2: boolean;
  h264: boolean;
}

/** Desktop mode: the WASM codecs and WebGL2, which draw every codec of an rdp host's stream but
 * H.264. That one (the Video profile's) the server relays only to an opener whose `video` says
 * it decodes `h264`, so a browser without it still opens desktops in this mode. */
export function desktopMode(c: DesktopCapabilities): boolean {
  return c.wasm && c.webgl2;
}

/** The egress a `Join`, and its attachment's every `Resume`, asks for: what the host `asked` for,
 * as given (the load-time `fallback` holds it); otherwise passthrough in desktop mode, which the
 * gateway serves as V until the watcher holds an agent's rdp desktop's lease (a full primary, as
 * an rdp opener is), and the load-time default outside it. */
export function joinEgress(asked: Egress | null, desktop: boolean, fallback: Egress): Egress {
  return asked === null && desktop ? 'passthrough' : fallback;
}

/** The egress a desktop's `Open` asks for: what the host `asked` for, as
 * given (the load-time `fallback` holds it); otherwise passthrough for an rdp target in desktop
 * mode (its host's own codecs, drawn here), and the load-time default for everything else. A vnc
 * target's default is the gateway's video on every link: it is a fraction of the bytes of
 * Tight's JPEG, which is what passthrough relays on a LAN, and a still screen comes exact over it
 * (`Exact`). A host that asks for passthrough (`?egress=passthrough`) still gets it there. */
export function openEgress(asked: Egress | null, desktop: boolean, fallback: Egress, protocol: 'vnc' | 'rdp' = 'rdp'): Egress {
  // Stills are for watchers: an `Open` sends V in their place.
  if (fallback === 'stills') return 'v';
  if (asked !== null) return fallback;
  return desktop && protocol === 'rdp' ? 'passthrough' : fallback;
}

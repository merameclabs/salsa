// The page's sound: whether it can play, its one `AudioContext`,
// the worklet and the gain, Mute and its setting, and what the session bar and the test hook show.
// The frames never reach this thread: the net worker decodes them and posts them to the worklet
// over a port this hands both.

import { blankNetAudioStats, type NetAudioStats, type WorkletStats, type FromWorklet, type WorkletPort } from './protocol.ts';
import { saveSetting, type SettingsStorage } from '../keyboard.ts';
import { AAC_PROBE_CONFIG, OPUS_CONFIG } from './pipe.ts';

/** `localStorage`'s key: `on` or `off`; anything else, or none, is `off`. */
export const MUTED_KEY = 'salsa.audio.muted';
/** Onsets kept for the test hook. */
const ONSETS_KEPT = 100;

/** The stored setting: muted only when it is `on`, and not when storage throws. */
export function loadMuted(storage: SettingsStorage): boolean {
  try {
    return storage.getItem(MUTED_KEY) === 'on';
  } catch {
    return false;
  }
}

/** Whether this page can play the sound: WebCodecs takes Opus, and there are audio worklets. */
export async function canPlay(): Promise<boolean> {
  return (await playable()) !== null;
}

/** What this page plays (AAC passthrough): `aac` when WebCodecs takes AAC-LC as a Windows host sends it
 * as well as Opus, `opus` when Opus alone, and null when it can't play at all. */
export async function playable(): Promise<'opus' | 'aac' | null> {
  if (typeof AudioDecoder !== 'function' || typeof AudioWorkletNode !== 'function') return null;
  const ok = (config: AudioDecoderConfig) =>
    AudioDecoder.isConfigSupported(config).then(
      (r) => r.supported === true,
      () => false,
    );
  return !(await ok(OPUS_CONFIG)) ? null : (await ok(AAC_PROBE_CONFIG)) ? 'aac' : 'opus';
}

/** What `__salsaTest.desktopAudio()` gives. */
export interface DesktopAudio extends NetAudioStats, WorkletStats {
  asked: boolean;
  state: 'none' | 'playing' | 'muted' | 'suspended';
  transport: string | null;
  gain: number;
  onsets: number[];
}

/** What the page tells the net worker. */
export type PostToWorker = (
  message: { type: 'audioPort'; port: MessagePort } | { type: 'audioLatency'; ms: number },
  transfer?: Transferable[],
) => void;

export class PageAudio {
  readonly #post: PostToWorker;
  readonly #workletUrl: string | URL;
  readonly #storage: SettingsStorage;
  #context: AudioContext | null = null;
  #gain: GainNode | null = null;
  #latencyTimer: ReturnType<typeof setInterval> | undefined;
  #muted: boolean;
  /** Whether this page asks for sound (the worker can decode, and the page can play). */
  asked = false;
  /** What the session opened last has no sound to play (a vnc desktop): `ensure()` makes no
   * context for it. A join, or an rdp desktop's open, clears it. */
  soundless = false;
  #net: NetAudioStats = blankNetAudioStats();
  #worklet: WorkletStats = blankWorklet();
  /** A frame came in this attachment: the bar's item and Mute show. */
  #heard = false;
  #onsets: number[] = [];
  /** The bar and the button follow. */
  onchange: () => void = () => {};

  constructor(post: PostToWorker, workletUrl: string | URL, storage: SettingsStorage) {
    this.#post = post;
    this.#workletUrl = workletUrl;
    this.#storage = storage;
    this.#muted = loadMuted(storage);
  }

  get muted(): boolean {
    return this.#muted;
  }

  /** An embedder's Mute: as Mute's click when it changes. */
  set muted(muted: boolean) {
    if (muted !== this.#muted) this.toggleMute();
  }

  /** Whether the bar's item and Mute show: from an attachment's first frame until it ends. */
  get shown(): boolean {
    return this.#heard;
  }

  /** `none` before a frame in this attachment, `suspended` while the browser holds the context,
   * else `muted` or `playing`. */
  get state(): DesktopAudio['state'] {
    if (!this.#heard) return 'none';
    if (this.#context?.state === 'suspended') return 'suspended';
    return this.#muted ? 'muted' : 'playing';
  }

  /** The session bar's text: null while hidden. */
  get barText(): string | null {
    switch (this.state) {
      case 'none':
        return null;
      case 'suspended':
        return 'audio: click to play';
      case 'muted':
        return 'audio: muted';
      case 'playing':
        return 'audio: playing';
    }
  }

  /** In a click that opens or joins a desktop, or into one, or on Mute: the page's one context,
   * made now (a user gesture lets it start), or resumed if the browser holds it suspended. A page
   * that joins at load makes it there, suspended until a click. None is made for a desktop
   * that has no sound (`soundless`): making one took 8 ms of the click that opens it. */
  ensure(): void {
    if (!this.asked || this.soundless) return;
    if (this.#context === null) {
      this.#make();
      return;
    }
    if (this.#context.state === 'suspended') void this.#context.resume().catch(() => {});
  }

  #make(): void {
    let context: AudioContext;
    try {
      context = new AudioContext({ sampleRate: 48_000, latencyHint: 'interactive' });
    } catch {
      this.asked = false;
      return;
    }
    this.#context = context;
    context.onstatechange = () => this.onchange();
    const gain = context.createGain();
    gain.gain.value = this.#muted ? 0 : 1;
    gain.connect(context.destination);
    this.#gain = gain;
    void context.audioWorklet
      .addModule(this.#workletUrl as string)
      .then(() => {
        const node = new AudioWorkletNode(context, 'salsa-audio', {
          numberOfInputs: 0,
          numberOfOutputs: 1,
          outputChannelCount: [2],
        });
        node.connect(gain);
        node.port.onmessage = (e: MessageEvent<FromWorklet>) => this.#fromWorklet(e.data);
        const channel = new MessageChannel();
        node.port.postMessage({ type: 'port', port: channel.port2 } satisfies WorkletPort, [channel.port2]);
        this.#post({ type: 'audioPort', port: channel.port1 }, [channel.port1]);
        this.#postLatency();
        this.#latencyTimer = setInterval(() => this.#postLatency(), 1000);
      })
      .catch(() => {
        // No worklet: the page plays nothing, and says so as a context it never had.
      });
  }

  /** The context's latency, for the delay report: `outputLatency`, or `baseLatency` while that
   * is 0. */
  #postLatency(): void {
    const c = this.#context;
    if (c === null) return;
    const seconds = c.outputLatency > 0 ? c.outputLatency : c.baseLatency;
    this.#post({ type: 'audioLatency', ms: Math.round(seconds * 1000) });
  }

  #fromWorklet(m: FromWorklet): void {
    if (m.type === 'onset') {
      this.#onsets.push(performance.timeOrigin + performance.now());
      if (this.#onsets.length > ONSETS_KEPT) this.#onsets.splice(0, this.#onsets.length - ONSETS_KEPT);
      return;
    }
    this.#worklet = m.stats;
  }

  /** Mute's click: the gain alone, at once, and for later sessions. */
  toggleMute(): void {
    this.#muted = !this.#muted;
    saveSetting(this.#storage, MUTED_KEY, this.#muted ? 'on' : 'off');
    if (this.#gain !== null) this.#gain.gain.value = this.#muted ? 0 : 1;
    this.ensure();
    this.onchange();
  }

  /** The net worker's counts. */
  net(stats: NetAudioStats, first: boolean): void {
    this.#net = stats;
    if (first || (stats.frames > 0 && !this.#heard)) {
      this.#heard = true;
      this.onchange();
    }
  }

  /** The attachment ended (its `Closed`, or a new one): the item and Mute go. */
  end(): void {
    this.#net = blankNetAudioStats();
    if (this.#heard) {
      this.#heard = false;
      this.onchange();
    }
  }

  hook(transport: string | null): DesktopAudio {
    return {
      asked: this.asked,
      state: this.state,
      transport,
      ...this.#net,
      ...this.#worklet,
      gain: this.#gain?.gain.value ?? (this.#muted ? 0 : 1),
      onsets: [...this.#onsets],
    };
  }

  dispose(): void {
    clearInterval(this.#latencyTimer);
  }
}

function blankWorklet(): WorkletStats {
  return { played_ms: 0, underruns: 0, trimmed_ms: 0, depth_ms: 0, target_ms: 0, freq_hz: 0, peak: 0 };
}

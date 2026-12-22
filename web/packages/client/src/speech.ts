// A text field's microphone: a task or a message said aloud instead
// of typed. `microphone()` makes a button the host drew into one: pressed, it records from the
// microphone, and its `--level` (0 to 1) follows the voice for the host's style to show; pressed
// again, or after two minutes, it stops, sends the clip to the host's `transcribe` (Salsa's
// `speech_transcribe`), and puts the words into the field, after what is there, with the focus
// on it, for the person to read, edit and send as typed words. Nothing is sent by the microphone
// alone, and no clip is kept: it goes to `transcribe` and is dropped.
//
// - **The button** says what a press does (its `aria-label` and `title`: speak, or stop), is
//   `aria-pressed` while it listens, `aria-busy` while the words come, and its `data-state` is
//   `idle`, `listening` or `transcribing`.
// - **The clip** is Opus in WebM where the browser records it (Chromium, Firefox), else AAC in MP4
//   (Safari), at 32 kbit/s: two minutes are some 480 kB, well under Salsa's most.
// - **Why there are no words** (no microphone, or the browser may not use it; nothing heard; the
//   transcription's own trouble) goes to the host's `say`, which shows it by the field; `say(null)`
//   clears it at the next press.

/** The longest clip, in milliseconds: a recording stops itself there, as Salsa's most allows. */
export const MAX_CLIP_MS = 120_000;
/** The types a clip is recorded as, the first the browser records. */
const TYPES = ['audio/webm;codecs=opus', 'audio/mp4', 'audio/ogg;codecs=opus'];

export interface MicrophoneWords {
  /** The button's name while a press starts a recording, and while it stops one. */
  readonly speak: string;
  readonly stop: string;
  /** Why no words came: the browser may not use a microphone (or has none); nothing was heard. */
  readonly denied: string;
  readonly silent: string;
}

export interface MicrophoneOptions {
  /** The field the words go into. */
  readonly field: HTMLTextAreaElement | HTMLInputElement;
  /** The clip's words (`speech_transcribe`); a rejection's message is said. */
  readonly transcribe: (clip: Blob) => Promise<string>;
  readonly words: MicrophoneWords;
  /** Says why there are no words, by the field; null: nothing to say. */
  readonly say: (why: string | null) => void;
}

export interface Microphone {
  /** What a press of the button does: starts a recording, or stops the one going. */
  press(): void;
  /** Ends a recording going, and sends nothing (the field went away). */
  end(): void;
}

/** The level of a frame of samples (bytes about 128, as an `AnalyserNode` gives them): 0 for
 * silence, 1 for a loud voice. */
export function level(samples: Uint8Array): number {
  let sum = 0;
  for (const s of samples) sum += (s - 128) ** 2;
  return Math.min(1, Math.sqrt(sum / Math.max(1, samples.length)) / 32);
}

/** `words` put after what `field` holds, a space between. */
export function joined(was: string, words: string): string {
  const kept = was.trimEnd();
  return kept === '' ? words : `${kept} ${words}`;
}

/** A recorder of `stream`, as a clip's type and rate are, and the clip it recorded once stopped. */
function recording(stream: MediaStream): { recorder: MediaRecorder; clip: () => Blob } {
  const type = TYPES.find((t) => MediaRecorder.isTypeSupported(t));
  const recorder = new MediaRecorder(stream, type === undefined ? { audioBitsPerSecond: 32_000 } : { mimeType: type, audioBitsPerSecond: 32_000 });
  const chunks: Blob[] = [];
  recorder.addEventListener('dataavailable', (e) => chunks.push(e.data));
  return { recorder, clip: () => new Blob(chunks, { type: recorder.mimeType || 'audio/webm' }) };
}

/** Makes `button` the microphone of `options.field`: the host calls `press()` from its click. */
export function microphone(button: HTMLButtonElement, options: MicrophoneOptions): Microphone {
  const { field, words } = options;
  let going: { stop(): void; drop(): void } | null = null;
  let busy = false;
  const show = (state: 'idle' | 'listening' | 'transcribing') => {
    const on = state === 'listening';
    button.dataset['state'] = state;
    button.setAttribute('aria-pressed', String(on));
    button.setAttribute('aria-label', on ? words.stop : words.speak);
    button.title = on ? words.stop : words.speak;
    if (state === 'transcribing') button.setAttribute('aria-busy', 'true');
    else button.removeAttribute('aria-busy');
    if (!on) button.style.removeProperty('--level');
  };

  const hear = async (clip: Blob) => {
    busy = true;
    show('transcribing');
    try {
      const said = (await options.transcribe(clip)).trim();
      if (said === '') {
        options.say(words.silent);
      } else {
        field.value = joined(field.value, said);
        field.dispatchEvent(new Event('input', { bubbles: true }));
        field.focus();
        field.setSelectionRange(field.value.length, field.value.length);
      }
    } catch (e) {
      options.say(e instanceof Error ? e.message : String(e));
    } finally {
      busy = false;
      show('idle');
    }
  };

  const begin = async () => {
    busy = true;
    options.say(null);
    let stream: MediaStream;
    try {
      stream = await navigator.mediaDevices.getUserMedia({ audio: true });
    } catch {
      busy = false;
      options.say(words.denied);
      return;
    }
    busy = false;
    const { recorder, clip } = recording(stream);
    const context = new AudioContext();
    const analyser = context.createAnalyser();
    context.createMediaStreamSource(stream).connect(analyser);
    const samples = new Uint8Array(analyser.fftSize);
    let frame = 0;
    const tick = () => {
      analyser.getByteTimeDomainData(samples);
      button.style.setProperty('--level', level(samples).toFixed(2));
      frame = requestAnimationFrame(tick);
    };
    let kept = true;
    const limit = setTimeout(() => recorder.stop(), MAX_CLIP_MS);
    recorder.addEventListener('stop', () => {
      cancelAnimationFrame(frame);
      clearTimeout(limit);
      for (const track of stream.getTracks()) track.stop();
      void context.close();
      going = null;
      if (kept) void hear(clip());
      else show('idle');
    });
    going = {
      stop: () => recorder.stop(),
      drop: () => {
        kept = false;
        recorder.stop();
      },
    };
    recorder.start();
    show('listening');
    tick();
  };

  show('idle');
  return {
    press: () => {
      if (going !== null) going.stop();
      else if (!busy) void begin();
    },
    end: () => going?.drop(),
  };
}

// Hands-free listening: the microphone stays open, and each utterance
// is found in the browser by its loudness (a frame louder than `LOUD` is voice; QUIET_MS without
// one ends it), recorded, transcribed and given to the host, in the order said. Nothing is sent
// while it's quiet: a recorder runs while nothing is said, so that an utterance's first sound is
// in its clip, and is dropped and begun again every ROLL_MS until someone speaks. While the page
// speaks (its `speaking`), nothing is recorded, and what was being recorded is dropped: it never
// hears itself.

/** A frame's level from which it is voice. */
export const LOUD = 0.08;
/** How long a quiet ends an utterance; how much voice it needs to be one (less is a click). */
export const QUIET_MS = 800;
export const VOICED_MS = 250;
/** How long it listens with nothing said (nor spoken by the page) before it stops by itself. */
export const SILENT_MS = 180_000;
const FRAME_MS = 50;
const ROLL_MS = 3_000;
/** How long after the page's voice it begins to listen again: the voice's echo dies away. */
const TAIL_MS = 500;

/** An utterance being heard: when its voice began and was last heard, and how much there was. */
export interface Utterance {
  readonly first: number;
  readonly last: number;
  readonly voiced: number;
}

/** The utterance after a frame (`loud` or not, at `now`): and whether one ended, to be sent or
 * dropped (too little voice). One as long as the longest clip ends there, and is sent. */
export function hear(u: Utterance | null, loud: boolean, now: number): [Utterance | null, 'send' | 'drop' | null] {
  if (loud) u = { first: u?.first ?? now, last: now, voiced: (u?.voiced ?? 0) + FRAME_MS };
  if (u === null || (now - u.last < QUIET_MS && now - u.first < MAX_CLIP_MS)) return [u, null];
  return [null, u.voiced >= VOICED_MS ? 'send' : 'drop'];
}

export interface ListenOptions {
  /** A clip's words (`speech_transcribe`); a rejection's message goes to `trouble`. */
  readonly transcribe: (clip: Blob) => Promise<string>;
  /** An utterance's words, in the order said (none for an utterance with no words). */
  readonly heard: (words: string) => void;
  /** Whether the page's own voice speaks: it isn't heard. */
  readonly speaking: () => boolean;
  readonly trouble: (why: string) => void;
  /** It stopped by itself: the browser may not use a microphone, or nothing was said for SILENT_MS. */
  readonly stopped: (why: 'denied' | 'silent') => void;
}

/** Listens until `end()` is called, or it stops by itself. */
export function listen(options: ListenOptions): { end(): void } {
  let ended = false;
  let finish = () => {
    ended = true;
  };
  const end = () => {
    if (!ended) finish();
  };
  navigator.mediaDevices.getUserMedia({ audio: true }).then(
    (stream) => {
      const context = new AudioContext();
      const analyser = context.createAnalyser();
      context.createMediaStreamSource(stream).connect(analyser);
      const samples = new Uint8Array(analyser.fftSize);
      let rec: ReturnType<typeof recording> & { readonly at: number } | null = null;
      let u: Utterance | null = null;
      let heardAt = Date.now();
      let after = 0;
      let words = Promise.resolve();
      /** Ends the recording going: its clip transcribed, or dropped. */
      const close = (send: boolean) => {
        const was = rec;
        rec = null;
        if (was === null) return;
        if (send) {
          was.recorder.addEventListener('stop', () => {
            const clip = was.clip();
            words = words
              .then(() => options.transcribe(clip))
              .then(
                (said) => {
                  if (!ended && said.trim() !== '') options.heard(said.trim());
                },
                (e: unknown) => {
                  if (!ended) options.trouble(e instanceof Error ? e.message : String(e));
                },
              );
          });
        }
        was.recorder.stop();
      };
      const tick = () => {
        const now = Date.now();
        if (options.speaking()) {
          close(false);
          u = null;
          after = heardAt = now + TAIL_MS;
          return;
        }
        if (now - heardAt > SILENT_MS) {
          end();
          options.stopped('silent');
          return;
        }
        if (now < after) return;
        analyser.getByteTimeDomainData(samples);
        const [next, done] = hear(u, level(samples) > LOUD, now);
        u = next;
        if (done === 'send') heardAt = now;
        if (done !== null || (u === null && rec !== null && now - rec.at > ROLL_MS)) close(done === 'send');
        if (rec === null) {
          rec = { ...recording(stream), at: now };
          rec.recorder.start();
        }
      };
      const timer = setInterval(tick, FRAME_MS);
      finish = () => {
        ended = true;
        clearInterval(timer);
        close(false);
        for (const track of stream.getTracks()) track.stop();
        void context.close();
      };
      if (ended) finish();
    },
    () => {
      if (ended) return;
      ended = true;
      options.stopped('denied');
    },
  );
  return { end };
}

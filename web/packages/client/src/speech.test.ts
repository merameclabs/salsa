import assert from 'node:assert/strict';
import { afterEach, test } from 'node:test';

import { LOUD, MAX_CLIP_MS, QUIET_MS, SILENT_MS, VOICED_MS, hear, joined, level, listen, microphone } from './speech.ts';

/** Lets every settled promise's reactions run. */
const settle = async () => {
  for (let i = 0; i < 10; i++) await Promise.resolve();
};

// The timers are the test's while a browser() is: node:test's own are the real ones again after.
const real = { setTimeout: globalThis.setTimeout, clearTimeout: globalThis.clearTimeout, setInterval: globalThis.setInterval, clearInterval: globalThis.clearInterval };
const realNow = Date.now;
afterEach(() => {
  Object.assign(globalThis, real);
  Date.now = realNow;
});

const WORDS = { speak: 'Speak', stop: 'Stop', denied: 'No microphone', silent: 'Nothing heard' };

/** A browser's microphone, recorder and audio graph, as far as `microphone()` uses them; whether
 * the person allows the microphone, and what was made. */
function browser(allowed = true) {
  const made = { recorders: [] as FakeRecorder[], tracksStopped: 0, contextsClosed: 0, timers: [] as Array<{ fn: () => void; ms: number }>, loud: true, frames: [] as Array<() => void> };
  class FakeRecorder extends EventTarget {
    static isTypeSupported = (t: string) => t === 'audio/mp4';
    state = 'inactive';
    readonly options: { mimeType?: string; audioBitsPerSecond?: number };
    constructor(_stream: unknown, options: { mimeType?: string; audioBitsPerSecond?: number }) {
      super();
      this.options = options;
      made.recorders.push(this);
    }
    get mimeType() {
      return this.options.mimeType ?? '';
    }
    start() {
      this.state = 'recording';
    }
    stop() {
      if (this.state !== 'recording') return;
      this.state = 'inactive';
      const data = Object.assign(new Event('dataavailable'), { data: new Blob(['clip-bytes'], { type: this.mimeType }) });
      this.dispatchEvent(data);
      this.dispatchEvent(new Event('stop'));
    }
  }
  const stream = { getTracks: () => [{ stop: () => made.tracksStopped++ }] };
  Object.defineProperty(globalThis, 'navigator', {
    configurable: true,
    value: { mediaDevices: { getUserMedia: () => (allowed ? Promise.resolve(stream) : Promise.reject(new DOMException('no', 'NotAllowedError'))) } },
  });
  Object.assign(globalThis, {
    MediaRecorder: FakeRecorder,
    AudioContext: class {
      createAnalyser = () => ({ fftSize: 4, getByteTimeDomainData: (a: Uint8Array) => a.set(made.loud ? [128, 160, 96, 128] : [128, 129, 127, 128]) });
      createMediaStreamSource = () => ({ connect: () => undefined });
      close = () => {
        made.contextsClosed++;
        return Promise.resolve();
      };
    },
    requestAnimationFrame: () => 1,
    cancelAnimationFrame: () => undefined,
    setTimeout: (fn: () => void, ms: number) => {
      made.timers.push({ fn, ms });
      return made.timers.length;
    },
    clearTimeout: () => undefined,
    setInterval: (fn: () => void) => made.frames.push(fn),
    clearInterval: () => made.frames.splice(0),
  });
  return made;
}

/** The host's button and field, and what it was told. */
function host(transcribe: (clip: Blob) => Promise<string>) {
  const attrs = new Map<string, string>();
  const props = new Map<string, string>();
  const button = {
    dataset: {} as Record<string, string>,
    title: '',
    setAttribute: (n: string, v: string) => attrs.set(n, v),
    removeAttribute: (n: string) => attrs.delete(n),
    style: { setProperty: (n: string, v: string) => props.set(n, v), removeProperty: (n: string) => props.delete(n) },
  };
  const field = Object.assign(new EventTarget(), {
    value: 'Then',
    focused: 0,
    caret: -1,
    focus() {
      this.focused++;
    },
    setSelectionRange(at: number) {
      this.caret = at;
    },
  });
  const inputs: string[] = [];
  field.addEventListener('input', () => inputs.push(field.value));
  const said: Array<string | null> = [];
  const clips: Blob[] = [];
  const mic = microphone(button as unknown as HTMLButtonElement, {
    field: field as unknown as HTMLTextAreaElement,
    words: WORDS,
    say: (why) => said.push(why),
    transcribe: (clip) => {
      clips.push(clip);
      return transcribe(clip);
    },
  });
  return { mic, button, attrs, props, field, inputs, said, clips };
}

test('a voice is louder than silence, and never above 1', () => {
  assert.equal(level(new Uint8Array([128, 128, 128])), 0);
  assert.ok(level(new Uint8Array([128, 150, 106, 128])) > 0.3);
  assert.equal(level(new Uint8Array([0, 255, 0, 255])), 1);
  assert.equal(level(new Uint8Array([])), 0);
});

test('the words go after what the field holds', () => {
  assert.equal(joined('', 'Open the logs.'), 'Open the logs.');
  assert.equal(joined('Then  \n', 'open the logs.'), 'Then open the logs.');
});

test('pressed, it listens; pressed again, the clip goes to be transcribed and its words into the field', async () => {
  const made = browser();
  const h = host(async () => ' open the logs. ');
  assert.equal(h.attrs.get('aria-pressed'), 'false');
  assert.equal(h.attrs.get('aria-label'), 'Speak');
  h.mic.press();
  await settle();
  assert.equal(h.button.dataset['state'], 'listening');
  assert.equal(h.attrs.get('aria-pressed'), 'true');
  assert.equal(h.attrs.get('aria-label'), 'Stop');
  assert.equal(h.props.get('--level'), level(new Uint8Array([128, 160, 96, 128])).toFixed(2));
  // Opus where the browser records it, else MP4 (this one), at 32 kbit/s; and it stops itself
  // after two minutes.
  assert.deepEqual(made.recorders[0]?.options, { mimeType: 'audio/mp4', audioBitsPerSecond: 32_000 });
  assert.equal(made.timers[0]?.ms, MAX_CLIP_MS);
  h.mic.press();
  await settle();
  assert.equal(h.clips.length, 1);
  assert.equal(h.clips[0]?.type, 'audio/mp4');
  assert.equal(await h.clips[0]?.text(), 'clip-bytes');
  assert.equal(h.field.value, 'Then open the logs.');
  assert.deepEqual(h.inputs, ['Then open the logs.']);
  assert.equal(h.field.focused, 1);
  assert.equal(h.field.caret, h.field.value.length);
  assert.equal(h.button.dataset['state'], 'idle');
  assert.equal(h.attrs.has('aria-busy'), false);
  assert.equal(h.props.has('--level'), false);
  assert.equal(made.tracksStopped, 1);
  assert.equal(made.contextsClosed, 1);
  assert.deepEqual(h.said, [null]);
});

test('no words, a refusal or no microphone are said, and the field is as it was', async () => {
  browser(false);
  const denied = host(async () => 'never');
  denied.mic.press();
  await settle();
  assert.deepEqual(denied.said, [null, 'No microphone']);
  assert.equal(denied.button.dataset['state'], 'idle');

  browser();
  const silent = host(async () => '  ');
  silent.mic.press();
  await settle();
  silent.mic.press();
  await settle();
  assert.deepEqual(silent.said, [null, 'Nothing heard']);
  assert.equal(silent.field.value, 'Then');

  browser();
  const refused = host(() => Promise.reject(new Error('The provider whisper answered 401.')));
  refused.mic.press();
  await settle();
  refused.mic.press();
  await settle();
  assert.deepEqual(refused.said, [null, 'The provider whisper answered 401.']);
  assert.equal(refused.inputs.length, 0);
});

test('ended while it listens, nothing is sent', async () => {
  const made = browser();
  const h = host(async () => 'never');
  h.mic.press();
  await settle();
  h.mic.end();
  await settle();
  assert.equal(h.clips.length, 0);
  assert.equal(h.button.dataset['state'], 'idle');
  assert.equal(made.tracksStopped, 1);
});

test("a frame is voice from LOUD: an utterance ends after QUIET_MS of quiet, sent with VOICED_MS of voice, else dropped", () => {
  assert.ok(level(new Uint8Array([128, 160, 96, 128])) > LOUD);
  assert.ok(level(new Uint8Array([128, 129, 127, 128])) < LOUD);
  let [u, done] = hear(null, false, 0);
  assert.deepEqual([u, done], [null, null]);
  [u, done] = hear(null, true, 1_000);
  assert.deepEqual(u, { first: 1_000, last: 1_000, voiced: 50 });
  for (let at = 1_050; at < 1_000 + VOICED_MS; at += 50) [u, done] = hear(u, true, at);
  [u, done] = hear(u, false, 1_000 + VOICED_MS + QUIET_MS - 100);
  assert.equal(done, null);
  [u, done] = hear(u, false, 1_000 + VOICED_MS + QUIET_MS);
  assert.deepEqual([u, done], [null, 'send']);
  // A click: too little voice.
  [u, done] = hear(hear(null, true, 0)[0], false, QUIET_MS);
  assert.deepEqual([u, done], [null, 'drop']);
  // One that goes on as long as the longest clip is sent there.
  [u, done] = hear({ first: 0, last: MAX_CLIP_MS - 50, voiced: MAX_CLIP_MS }, true, MAX_CLIP_MS);
  assert.deepEqual([u, done], [null, 'send']);
});

test('listening, each utterance is transcribed and heard in turn; what is said while the page speaks, and quiet, are never sent', async () => {
  const made = browser();
  let now = 0;
  Date.now = () => now;
  let speaking = false;
  const clips: Blob[] = [];
  const heard: string[] = [];
  const stopped: string[] = [];
  const said = ['Open the logs.', '  ', 'Stop'];
  const ear = listen({
    transcribe: async (clip) => {
      clips.push(clip);
      return said[clips.length - 1] ?? '';
    },
    heard: (w) => heard.push(w),
    speaking: () => speaking,
    trouble: (why) => heard.push(`trouble: ${why}`),
    stopped: (why) => stopped.push(why),
  });
  await settle();
  /** `ms` of frames, loud or quiet. */
  const frames = async (loud: boolean, ms: number) => {
    made.loud = loud;
    for (let end = now + ms; now < end; ) {
      now += 50;
      for (const f of [...made.frames]) f();
    }
    await settle();
  };
  // A recorder runs while it's quiet, and starts again every few seconds: none is sent.
  await frames(false, 7_000);
  assert.ok(made.recorders.length >= 3);
  assert.equal(clips.length, 0);
  // An utterance, then quiet: its clip, whose recording was going before it began, is sent.
  await frames(true, 400);
  await frames(false, QUIET_MS + 100);
  assert.equal(clips.length, 1);
  assert.equal(await clips[0]?.text(), 'clip-bytes');
  assert.deepEqual(heard, ['Open the logs.']);
  // A click is no utterance.
  await frames(true, 50);
  await frames(false, QUIET_MS + 100);
  assert.equal(clips.length, 1);
  // Begun, then the page speaks: dropped, and nothing is heard while it speaks, nor just after.
  await frames(true, 300);
  speaking = true;
  await frames(true, 3_000);
  speaking = false;
  await frames(true, 300);
  made.loud = false;
  await frames(false, QUIET_MS + 100);
  assert.equal(clips.length, 1);
  // Then it hears again; an utterance with no words is nothing.
  await frames(true, 400);
  await frames(false, QUIET_MS + 100);
  await frames(true, 400);
  await frames(false, QUIET_MS + 100);
  assert.equal(clips.length, 3);
  assert.deepEqual(heard, ['Open the logs.', 'Stop']);
  // Quiet for SILENT_MS: it stops by itself, and the microphone is let go.
  await frames(false, SILENT_MS + 100);
  assert.deepEqual(stopped, ['silent']);
  assert.equal(made.tracksStopped, 1);
  assert.equal(made.contextsClosed, 1);
  assert.equal(made.frames.length, 0);
  ear.end();
  assert.equal(made.tracksStopped, 1);
});

test('listening, ended, lets the microphone go and hears nothing more; refused, it says so', async () => {
  const made = browser();
  const heard: string[] = [];
  const ear = listen({ transcribe: async () => 'never', heard: (w) => heard.push(w), speaking: () => false, trouble: () => {}, stopped: () => {} });
  await settle();
  ear.end();
  assert.equal(made.tracksStopped, 1);
  assert.equal(made.frames.length, 0);
  assert.deepEqual(heard, []);
  browser(false);
  const stopped: string[] = [];
  listen({ transcribe: async () => 'never', heard: () => {}, speaking: () => false, trouble: () => {}, stopped: (why) => stopped.push(why) });
  await settle();
  assert.deepEqual(stopped, ['denied']);
});

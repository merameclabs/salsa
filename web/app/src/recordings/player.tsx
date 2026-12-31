// A recording's player: `<salsa-player>`, its source the app's
// (`@salsa/api`'s recordingCast and recordingRecords; an agent's cast says a held command as what
// happened, transcript.ts, and Download gives it as the server wrote it), and the controls the element doesn't draw:
// Play or Pause, Speed, the position, the time, Download for a cast, the state and the error; and
// beside a desktop the agent's calls and the recording's marks, each a seek: what it did in plain
// words, then in small print what the call was to Salsa. The element loads with
// @salsa/elements, imported the first time a recording shows; leaving the route disposes it, and a
// hidden page pauses it. Its look: the screen and, under it in the same frame, one
// bar of its controls: Play or Pause (the icon alone, its name the word), the position (its label
// unseen: the time beside it says it) with a tick at each call and mark, the time, Speed, Download
// and Full screen (the frame whole, its bar under its screen); for a desktop, Zoom: Fit,
// the default, scales the desktop down to fit the screen whole, as a live desktop's; Actual size
// shows it one pixel a pixel, scrolling in the screen. A desktop's sound plays at up to 8×; at a
// faster speed the line under the state says it is too fast for sound.
// An agent's transcript is an empty screen at its start, a poor first sight: it opens with its last
// screen as its picture (all the agent did, to read at once) and the time at 0:00, and Play starts
// from the top; a seek of the person's own ends the picture.
// The time is of the recording's whole length, the one its details and the list say: a session
// stays open a while after the last thing its player has to show, and the player's end is that length's.
// A desktop's player asks for its display checkpoints: a
// seek shows the newest before its target at once, and the pointer over the position shows that
// moment's checkpoint above it, a thumbnail with its time, as long as it rests there.

import type { Recording } from '@salsa/api';
import type { PlayerSpeed, PlayerState, RecordingRequest, RecordingSource, TimelineEntry } from '@salsa/client';
import type { SalsaPlayerElement } from '@salsa/elements';
import { useEffect, useRef, useState } from 'preact/hooks';

import { api, messageOf } from '../api.ts';
import { saveAs } from '../download.ts';
import { Button } from '../ds/button.tsx';
import { download as downloadIcon, maximize, pause, play } from '../ds/icons.ts';
import { Select } from '../ds/select.tsx';
import { has, t } from '../messages/index.ts';
import { length } from '../recordings.ts';
import { ticks } from './moments.ts';
import type { Seek } from './recording.tsx';
import { plainCast } from './transcript.ts';

const SPEEDS: readonly PlayerSpeed[] = [1, 2, 4, 8, 16];
/** A desktop recording's sound plays at up to this speed (`@salsa/client`'s audio/stretch.ts,
 * `SOUND_SPEED_MAX`); above, the player says it is too fast for it. */
const SOUND_SPEED_MAX = 8;

/** The state's word. */
function stateWord(state: PlayerState): string {
  switch (state) {
    case 'idle':
    case 'loading':
      return t('player.state.loading');
    case 'ready':
      return t('player.state.ready');
    case 'playing':
      return t('player.state.playing');
    case 'paused':
      return t('player.state.paused');
    case 'seeking':
      return t('player.state.seeking');
    case 'ended':
      return t('player.state.ended');
    case 'error':
      return t('player.state.error');
  }
}

/** What a call of `tool` did, in plain words; a tool with none is named as it is. */
export function toolText(tool: string): string {
  const key = `recording.tool.${tool}`;
  return has(key) ? t(key) : tool;
}

/** A timeline entry's row: `M:SS · WHAT IT DID`, and in small print `#N TOOL · STATUS` (`…` while
 * pending); or `M:SS · TEXT`, a mark's own words. */
export function entryText(e: TimelineEntry): { readonly text: string; readonly small: string | null } {
  const at = length(e.tMs);
  if (e.kind !== 'call') return { text: t('recording.mark', { at, text: e.text ?? '' }), small: null };
  return {
    text: t('recording.mark', { at, text: toolText(e.tool ?? '') }),
    small: t('recording.call', { call: e.call ?? 0, tool: e.tool ?? '', status: e.status === null ? t('recording.call.pending') : e.status }),
  };
}

/** A thumbnail's width, in CSS pixels. */
const THUMB_WIDTH = 160;

/** An agent's cast with its held commands in words (transcript.ts); a refusal as it is. */
async function plain(cast: Promise<Response>): Promise<Response> {
  const response = await cast;
  if (!response.ok) return response;
  const words = { held: t('recording.cast.held'), confirmed: t('recording.cast.confirmed'), declined: t('recording.cast.declined'), expired: t('recording.cast.expired') };
  return new Response(plainCast(await response.text(), words));
}

/** The app's answer to the player's request: the contract's cast (an `agent`'s as a person reads
 * it), records or checkpoint. */
function read(id: string, agent: boolean, request: RecordingRequest, signal: AbortSignal): Promise<Response> {
  switch (request.format) {
    case 'cast':
      return agent ? plain(api.recordingCast(id, { signal })) : api.recordingCast(id, { signal });
    case 'records':
      return api.recordingRecords(id, request.fromMs > 0 ? { from_ms: request.fromMs } : {}, { signal });
    case 'checkpoint':
      return api.recordingCheckpoint(id, { at_ms: request.atMs }, { signal });
  }
}

/** The newest entry at or before `position`, or -1. */
function reached(entries: readonly TimelineEntry[], position: number): number {
  let current = -1;
  for (let i = 0; i < entries.length; i++) {
    if (entries[i]!.tMs > position) break;
    current = i;
  }
  return current;
}

/** `folded`: the calls and marks start folded away (beside a run's steps, which say the same in words). */
export function Player({ recording, seek, folded = false }: { readonly recording: Recording; readonly seek: Seek; readonly folded?: boolean }) {
  const element = useRef<SalsaPlayerElement>(null);
  const frame = useRef<HTMLDivElement>(null);
  const [full, setFull] = useState(false);
  const [defined, setDefined] = useState(false);
  const [state, setState] = useState<PlayerState>('idle');
  const [error, setError] = useState<string | null>(null);
  const [time, setTime] = useState({ position: 0, duration: recording.duration_ms });
  const [speed, setSpeed] = useState<PlayerSpeed>(1);
  const [zoom, setZoom] = useState<'fit' | '100%'>('fit');
  const [timeline, setTimeline] = useState<{ readonly entries: readonly TimelineEntry[]; readonly truncated: boolean }>({ entries: [], truncated: false });
  const [saving, setSaving] = useState(false);
  const id = recording.id;
  const cast = recording.kind !== 'desktop';
  const desktop = !cast;

  useEffect(() => {
    let live = true;
    void import('@salsa/elements').then(() => {
      if (live) setDefined(true);
    });
    return () => {
      live = false;
    };
  }, []);

  useEffect(() => {
    const el = element.current;
    if (!defined || el === null) return;
    // It answers display checkpoints too.
    const source: RecordingSource = Object.assign((request: RecordingRequest, signal: AbortSignal) => read(id, recording.kind === 'agent', request, signal), { checkpoints: true });
    el.assets = __SALSA_CLIENT_ASSETS__;
    el.source = source;
    el.recording = id;
    el.kind = recording.kind === 'agent' ? 'agent' : recording.kind === 'desktop' ? 'desktop' : 'terminal';
    const onState = (e: Event) => {
      const detail = (e as CustomEvent<{ state: PlayerState; error: { message: string } | null }>).detail;
      setState(detail.state);
      setError(detail.error === null ? null : detail.error.message);
    };
    const onTime = (e: Event) => setTime((e as CustomEvent<{ position: number; duration: number }>).detail);
    const onTimeline = (e: Event) => setTimeline((e as CustomEvent<{ entries: readonly TimelineEntry[]; truncated: boolean }>).detail);
    el.addEventListener('salsa-player-state', onState);
    el.addEventListener('salsa-player-time', onTime);
    el.addEventListener('salsa-player-timeline', onTimeline);
    el.load().catch(() => {});
    // A hidden page pauses the player.
    const hidden = () => {
      if (document.visibilityState === 'hidden') el.pause();
    };
    document.addEventListener('visibilitychange', hidden);
    return () => {
      document.removeEventListener('visibilitychange', hidden);
      el.removeEventListener('salsa-player-state', onState);
      el.removeEventListener('salsa-player-time', onTime);
      el.removeEventListener('salsa-player-timeline', onTimeline);
      el.close();
    };
  }, [defined]);

  // Full screen is the frame's: the screen with its bar under it.
  useEffect(() => {
    const changed = () => setFull(document.fullscreenElement !== null && document.fullscreenElement === frame.current);
    document.addEventListener('fullscreenchange', changed);
    return () => document.removeEventListener('fullscreenchange', changed);
  }, []);
  const toggleFull = () => {
    if (full) void document.exitFullscreen().catch(() => {});
    else void frame.current?.requestFullscreen().catch(() => {});
  };

  const usable = state !== 'idle' && state !== 'loading' && state !== 'error';
  const playing = state === 'playing';
  const toggle = () => {
    const el = element.current;
    if (el === null) return;
    if (playing) return el.pause();
    setPoster(false);
    // From the end it plays from the start.
    if (el.position >= el.duration) el.seek(0);
    el.play();
  };
  const changeSpeed = (value: string) => {
    const next = Number(value) as PlayerSpeed;
    setSpeed(next);
    if (element.current !== null) element.current.speed = next;
  };
  // The last screen shown as the picture of a transcript not played yet (the position says 0:00).
  const [poster, setPoster] = useState(false);
  const seekTo = (ms: number) => {
    setPoster(false);
    element.current?.seek(ms);
  };
  // The recording's whole length (the page's own is behind while it is live), and the place in it:
  // the end of what the player has to show is the recording's end.
  const whole = Math.max(time.duration, recording.duration_ms);
  const place = poster ? 0 : time.position >= time.duration ? whole : time.position;
  // The moment the page asks for, once the player can go there. The end is that of what it read: the
  // recording's own length is in whole ms, and behind while it is live.
  useEffect(() => {
    if (!usable) return;
    if (seek !== null) seekTo(Math.min(seek.ms, element.current?.duration ?? 0));
    else if (recording.kind === 'agent') {
      element.current?.seek(element.current.duration);
      setPoster(true);
    }
  }, [usable, seek]);
  // The position's keys, whatever the recording's length: the arrows a second, Page Up and Page
  // Down a tenth, Home and End the ends.
  const onSeekKey = (e: KeyboardEvent) => {
    const at = poster ? 0 : (element.current?.position ?? 0);
    const end = whole;
    const tenth = Math.max(1000, end / 10);
    const to: Record<string, number> = {
      ArrowRight: at + 1000,
      ArrowUp: at + 1000,
      ArrowLeft: at - 1000,
      ArrowDown: at - 1000,
      PageUp: at + tenth,
      PageDown: at - tenth,
      Home: 0,
      End: end,
    };
    const target = to[e.key];
    if (target === undefined) return;
    e.preventDefault();
    seekTo(Math.max(0, Math.min(end, target)));
  };
  const download = () => {
    setSaving(true);
    api
      .recordingCast(id)
      .then((response) => response.blob())
      .then((blob) => saveAs(blob, `${id}.cast`))
      .catch((e: unknown) => setError(messageOf(e)))
      .finally(() => setSaving(false));
  };
  // The seek bar's thumbnail: the time under the pointer, and its checkpoint once it has come.
  const [hover, setHover] = useState<{ readonly x: number; readonly ms: number } | null>(null);
  const thumb = useRef<HTMLCanvasElement>(null);
  const wanted = useRef<number | null>(null);
  const asking = useRef(false);
  const ask = async () => {
    const el = element.current;
    if (asking.current || el === null) return;
    asking.current = true;
    try {
      while (wanted.current !== null) {
        const ms = wanted.current;
        const got = (await el.player?.thumbnail(ms).catch(() => null)) ?? null;
        if (wanted.current !== ms) continue;
        const canvas = thumb.current;
        if (canvas !== null) {
          if (got === null || got.tMs === null) {
            canvas.hidden = true;
          } else {
            canvas.width = THUMB_WIDTH;
            canvas.height = Math.max(1, Math.round((THUMB_WIDTH * got.image.height) / got.image.width));
            const bitmap = await createImageBitmap(new ImageData(got.image.data, got.image.width, got.image.height));
            canvas.getContext('2d')?.drawImage(bitmap, 0, 0, canvas.width, canvas.height);
            bitmap.close();
            canvas.dataset['tMs'] = String(got.tMs);
            canvas.hidden = false;
          }
        }
        break;
      }
    } finally {
      asking.current = false;
    }
  };
  const onSeekHover = (e: PointerEvent) => {
    if (!desktop || !usable) return;
    const bar = e.currentTarget as HTMLElement;
    const rect = bar.getBoundingClientRect();
    const k = Math.max(0, Math.min(1, (e.clientX - rect.left) / Math.max(1, rect.width)));
    const ms = Math.round(k * whole);
    setHover({ x: e.clientX - rect.left, ms });
    wanted.current = ms;
    void ask();
  };
  const onSeekLeave = () => {
    wanted.current = null;
    setHover(null);
  };
  const position = length(place);
  const duration = length(whole);
  const current = reached(timeline.entries, place);

  return (
    <>
      <section data-testid="app-player" class="player" aria-label={t('player.region')}>
        <div class="player-frame" ref={frame}>
          <salsa-player ref={element} data-testid="app-player-element" class="player-element" zoom={zoom} />
          <div data-testid="app-player-controls" role="toolbar" aria-label={t('player.toolbar')} class="player-controls">
            <Button
              variant="primary"
              iconOnly
              icon={playing ? pause : play}
              label={playing ? t('player.pause') : t('player.play')}
              testId="app-player-toggle"
              disabled={!usable}
              onClick={toggle}
            />
            <div class="ds-field player-seek" onPointerMove={onSeekHover} onPointerLeave={onSeekLeave}>
              {desktop && (
                <div
                  data-testid="app-player-thumb"
                  class="player-thumb"
                  aria-hidden="true"
                  hidden={hover === null}
                  style={{ left: `${hover?.x ?? 0}px` }}
                >
                  <canvas ref={thumb} data-testid="app-player-thumb-picture" hidden />
                  <span data-testid="app-player-thumb-time">{length(hover?.ms ?? 0)}</span>
                </div>
              )}
              <div class="player-ticks" data-testid="app-player-ticks" aria-hidden="true">
                {ticks(timeline.entries.map((e) => e.tMs), whole).map((k) => (
                  <span key={k} data-testid="app-player-tick" data-reached={k * whole <= place ? 'true' : undefined} style={{ left: `${k * 100}%` }} />
                ))}
              </div>
              <label for="app-player-seek" class="visually-hidden">
                {t('player.position')}
              </label>
              <input
                id="app-player-seek"
                data-testid="app-player-seek"
                type="range"
                min={0}
                // The end rounded up, as a step of 1 reaches it (the player clamps a seek to the end).
                max={Math.ceil(Math.max(0, whole))}
                step={1}
                value={place >= whole ? Math.ceil(Math.max(0, whole)) : Math.round(place)}
                disabled={!usable}
                aria-valuetext={t('player.position.text', { position, duration })}
                onInput={(e) => seekTo(Number((e.currentTarget as HTMLInputElement).value))}
                onKeyDown={onSeekKey}
              />
            </div>
            <span data-testid="app-player-time" class="player-time">
              {t('player.time', { position, duration })}
            </span>
            <div class="player-speed">
              <Select
                id="app-player-speed"
                label={t('player.speed')}
                value={String(speed)}
                disabled={!usable}
                onChange={changeSpeed}
                choices={SPEEDS.map((s) => ({ value: String(s), label: t('player.speed.choice', { speed: s }) }))}
              />
            </div>
            {desktop && (
              <div class="player-speed">
                <Select
                  id="app-player-zoom"
                  label={t('player.zoom')}
                  value={zoom}
                  onChange={(value) => setZoom(value === '100%' ? '100%' : 'fit')}
                  choices={[
                    { value: 'fit', label: t('player.zoom.fit') },
                    { value: '100%', label: t('player.zoom.100') },
                  ]}
                />
              </div>
            )}
            {cast && (
              <Button variant="quiet" iconOnly icon={downloadIcon} label={t('player.download')} testId="app-player-download" busy={saving} disabled={!usable} onClick={download} />
            )}
            {document.fullscreenEnabled && (
              <Button variant="quiet" iconOnly icon={maximize} label={full ? t('player.fullscreen.leave') : t('player.fullscreen')} testId="app-player-fullscreen" onClick={toggleFull} />
            )}
          </div>
        </div>
        {/* Seen while it loads; after that the button says it, and the words are for a screen reader. */}
        <p data-testid="app-player-state" role="status" class={state === 'idle' || state === 'loading' ? 'player-state' : 'visually-hidden'}>
          {stateWord(state)}
        </p>
        {desktop && speed > SOUND_SPEED_MAX && (
          <p data-testid="app-player-sound" role="status" class="player-state">
            {t('player.sound.fast', { speed, max: SOUND_SPEED_MAX })}
          </p>
        )}
        {error !== null && (
          <p data-testid="app-player-error" role="alert" class="player-error">
            {error}
          </p>
        )}
      </section>
      {timeline.entries.length > 0 && (
        <details class="recording-calls-box" open={!folded}>
          <summary data-testid="app-recording-calls-summary">{t('recording.calls.count', { count: timeline.entries.length })}</summary>
          <ol data-testid="app-recording-calls" aria-label={t('recording.calls')} class="recording-calls">
            {timeline.entries.map((e) => [e, entryText(e)] as const).map(([e, row], k) => (
              <li key={k} data-testid="app-recording-call" data-t-ms={String(e.tMs)} data-kind={e.kind} aria-current={k === current ? 'true' : undefined}>
                <button
                  type="button"
                  class="recording-call"
                  data-testid="app-recording-call-seek"
                  disabled={!usable}
                  onClick={() => {
                    element.current?.pause();
                    seekTo(e.tMs);
                  }}
                >
                  {row.text}
                  {row.small !== null && <small> {row.small}</small>}
                </button>
              </li>
            ))}
          </ol>
          {timeline.truncated && <p class="view-text">{t('recording.calls.more')}</p>}
        </details>
      )}
    </>
  );
}

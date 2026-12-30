// A desktop recording's video: the MP4 the server makes from the recording's records,
// decoded again in a sandbox (`recording_video`), played by the browser's own `<video>`, which
// seeks it at once by ranges and plays its sound at every speed. It is what an auditor sees first
// (`design/security.md` §8); the records' player is the forensic replay, the other tab
// (recording.tsx). The first time a recording's video is asked for, the server makes it, which
// takes a while for a long one: the state says so until its first picture.
//
// Each start of the player is a playback with a name of its own (`playback`), which its requests
// carry: a live recording's video is made again for each playback, and a playback's ranges come
// from the one made at its first request (a player that joined two videos failed
// part-way). When the element fails it says nothing of why, so the API is asked again for the same
// playback's video, its body unread. An error is then shown by its words: a video the server
// couldn't make (500 `internal`) with the server's reason, for the recording itself verified. When
// the video is there, the failure was the player's: it starts again once by itself, as a new
// playback and from where it was (a server that failed once and made it the next time, or one
// restarted under a live playback), and says the browser can't play the video only when the new
// playback fails too. Try again starts a new playback by hand. A video the server refuses until
// the person's passkey (someone else's recording: step-up.ts) is no failure of the player's: the
// person is asked, and it starts again, as its first playback.
//
// Beside it, what the agent did: its calls and
// approvals (trajectory.tsx), each a seek, the one the video has reached marked; and over it, where
// each act's pointer went, a mark at its place in the picture for a while after the act.

import { useEffect, useMemo, useRef, useState } from 'preact/hooks';

import { apiUnasked, isCode, messageOf } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { t } from '../messages/index.ts';
import { askStepUp, stepUpRequired } from '../step-up.ts';
import { fittedBox, marksAt, pointerMarks } from '../trajectory.ts';
import type { Seek } from './recording.tsx';
import { TrajectoryList, useTrajectory } from './trajectory.tsx';

type VideoState = 'making' | 'ready' | 'error';

/** A new playback's name: 1 to 64 letters, digits, `-` and `_`. */
export function newPlayback(): string {
  return crypto.randomUUID();
}

/** The video's URL for one playback: `recording_video`, on the page's origin with the sign-in cookie. */
export function videoUrl(id: string, playback: string): string {
  return `/api/v1/recordings/${encodeURIComponent(id)}/video?playback=${encodeURIComponent(playback)}`;
}

/** How many times the player starts again by itself after a failure, before it says why. */
export const AUTOMATIC_TRIES = 1;

export function VideoPlayer({ id, seek: asked }: { readonly id: string; readonly seek: Seek }) {
  const [playback, setPlayback] = useState(newPlayback);
  const [state, setState] = useState<VideoState>('making');
  const [error, setError] = useState<string | null>(null);
  const element = useRef<HTMLVideoElement>(null);
  // The automatic starts since the last by hand, and where a new playback resumes.
  const tries = useRef(0);
  const resume = useRef(0);
  // Where the video is (ms), its picture's size, and its element's.
  const [position, setPosition] = useState(0);
  const [picture, setPicture] = useState<readonly [number, number] | null>(null);
  const [box, setBox] = useState<readonly [number, number]>([0, 0]);
  const trajectory = useTrajectory(id);
  const marks = useMemo(() => (trajectory.state === 'ready' ? pointerMarks(trajectory.trajectory.entries, picture) : []), [trajectory, picture]);
  useEffect(() => {
    const el = element.current;
    if (el === null) return;
    const resized = new ResizeObserver(() => setBox([el.clientWidth, el.clientHeight]));
    resized.observe(el);
    return () => resized.disconnect();
  }, []);

  const start = (at: number) => {
    resume.current = at;
    setError(null);
    setState('making');
    setPlayback(newPlayback());
  };
  const failed = () => {
    const at = element.current?.currentTime ?? 0;
    setState('error');
    // A 2xx answers the Response unread: its body isn't read. Asked as it is (no step-up's ask
    // before the answer), to tell a step-up's refusal from a failure.
    apiUnasked.recordingVideo(id, { playback }).then(
      (response) => {
        void response.body?.cancel();
        if (tries.current < AUTOMATIC_TRIES) {
          tries.current += 1;
          start(at);
        } else {
          setError(t('video.unplayable'));
        }
      },
      (e: unknown) => {
        if (stepUpRequired(e)) void askStepUp('recording').then((stepped) => (stepped ? start(at) : setError(messageOf(e))));
        else setError(isCode(e, 500, 'internal') ? t('video.unmade', { reason: e.detail }) : messageOf(e));
      },
    );
  };
  const again = () => {
    tries.current = 0;
    // The button goes with the error: the focus stays on the player.
    element.current?.focus();
    start(element.current?.currentTime ?? 0);
  };
  const seek = (ms: number) => {
    const el = element.current;
    if (el === null) return;
    el.pause();
    el.currentTime = ms / 1000;
    setPosition(ms);
  };
  // The moment the page asks for, once the video can go there; its own end, for the end.
  const ready = state === 'ready';
  useEffect(() => {
    const end = (element.current?.duration ?? 0) * 1000;
    if (ready && asked !== null && end > 0) seek(Math.min(asked.ms, end));
  }, [ready, asked]);
  const shownMarks = picture === null ? [] : marksAt(marks, position);
  const fitted = picture === null ? null : fittedBox(box, picture);
  const word = state === 'making' ? t('video.making') : state === 'ready' ? t('player.state.ready') : t('player.state.error');
  return (
    <>
    <section class="player" aria-label={t('video.region')}>
      <div class="player-frame video-frame">
        <video
          ref={element}
          data-testid="app-video-element"
          data-playback={playback}
          class="player-element video-element"
          src={videoUrl(id, playback)}
          controls
          preload="auto"
          onLoadedMetadata={(e) => {
            const el = e.currentTarget;
            setPicture(el.videoWidth > 0 && el.videoHeight > 0 ? [el.videoWidth, el.videoHeight] : null);
            setBox([el.clientWidth, el.clientHeight]);
            const at = resume.current;
            resume.current = 0;
            if (at > 0) el.currentTime = at;
          }}
          onTimeUpdate={(e) => setPosition(e.currentTarget.currentTime * 1000)}
          onSeeked={(e) => setPosition(e.currentTarget.currentTime * 1000)}
          onLoadedData={() => setState('ready')}
          onError={failed}
        />
        {fitted !== null && shownMarks.length > 0 && (
          <div
            class="video-marks"
            aria-hidden="true"
            style={{ left: `${fitted.left}px`, top: `${fitted.top}px`, width: `${fitted.width}px`, height: `${fitted.height}px` }}
          >
            {shownMarks.map((m, k) => (
              <span
                key={k}
                data-testid="app-video-mark"
                data-call={String(m.call)}
                data-press={m.press ? 'true' : 'false'}
                class="video-mark"
                style={{ left: `${m.x * 100}%`, top: `${m.y * 100}%` }}
              />
            ))}
          </div>
        )}
      </div>
      <p data-testid="app-video-state" role="status" class="player-state">
        {word}
      </p>
      {error !== null && (
        <div class="player-failed">
          <p data-testid="app-video-error" role="alert" class="player-error">
            {error}
          </p>
          <Button size="small" testId="app-video-again" onClick={again}>
            {t('video.again')}
          </Button>
        </div>
      )}
    </section>
    <TrajectoryList id={id} read={trajectory} positionMs={position} canSeek={state === 'ready'} onSeek={seek} />
    </>
  );
}

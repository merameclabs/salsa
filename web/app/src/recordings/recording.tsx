// A recording: its details, whether it verifies (recording_get), and,
// while it does, its player and an agent's calls. A recording the person may not read, or that
// isn't there, says so alike. Its heading is `TARGET · STARTED` once read (the Heading context).
// Its look, top to bottom: one line of its details under the heading (the kind with its icon, who,
// how long, its size, the state a pill; its target and start, which the heading says, are there for
// a screen reader alone), the player with its controls in one bar under its screen, and last, in
// small print, that it verifies, beside a check. One that doesn't verify says so first, and has no player.
// With `?run=`, the steps of the run whose session it is are beside the player (run.tsx), each at its
// moment (`&at=`, where the players go). With no moment it opens at its start, ready to play, as any
// recording does. What was asked and what the agent said are two lines over the
// player (under it for an address that names a moment), and what the run changed is under it
// (result.tsx). The steps say how the run ended, so a complete recording's state isn't a second pill.
// A desktop's is played two ways, a tab each: its video (video.tsx), which an auditor
// playing someone else's recording sees first, and the forensic replay, its records decoded in the
// page (player.tsx), which everyone else sees first.
// Someone else's recording plays after the person's passkey (step-up for recordings and live
// monitoring): the players' reads ask for it (step-up.ts's dialog). When the person doesn't give
// it, the players go, and in their place the page says what playing needs, with Confirm it's you,
// which asks again and puts them back.

import type { Recording } from '@salsa/api';
import type { ComponentChildren } from 'preact';
import { useContext, useEffect, useMemo, useRef, useState } from 'preact/hooks';

import { api, isCode, messageOf } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { Icon } from '../ds/icon.tsx';
import { bot, circleCheck, monitor, squareTerminal } from '../ds/icons.ts';
import { StatusPill, type Tone } from '../ds/pill.tsx';
import { TabPanel, Tabs } from '../ds/tabs.tsx';
import { t } from '../messages/index.ts';
import { NO_FILTER, elsewhereNode, firstView, length, removedNode } from '../recordings.ts';
import { type RecordingsRoute, href } from '../routes.ts';
import { askStepUp, onStepUpDeclined } from '../step-up.ts';
import { Heading } from '../views/heading.ts';
import { Chunk, sessionClient } from '../views/chunk.tsx';
import { ErrorState, Loading, Locked } from '../views/states.tsx';
import { User } from '../views/user.ts';
import { when } from '../when.ts';
import { kindText, stateText } from './list.tsx';
import { offsetOf } from './moments.ts';
import { Player } from './player.tsx';
import { RunChanges, RunResult, useResult } from './result.tsx';
import { RunSteps } from './run.tsx';
import { VideoPlayer } from './video.tsx';

type Read =
  | { readonly state: 'loading' }
  | { readonly state: 'missing' }
  /** Another node's, whose node didn't answer: it is away. */
  | { readonly state: 'elsewhere'; readonly node: string | null }
  /** A node's that an admin removed, its file gone with it: no retry brings it back. */
  | { readonly state: 'removed'; readonly node: string; readonly fetch: boolean }
  | { readonly state: 'error'; readonly message: string }
  | { readonly state: 'ready'; readonly recording: Recording };

/** A kind's icon, as the list's (`<salsa-recordings>`): a terminal's, an agent's, a desktop's. */
function kindIcon(kind: string) {
  return kind === 'agent' ? bot : kind === 'desktop' ? monitor : squareTerminal;
}

/** A state's pill's tone, as the list's: live is at work, complete done, incomplete cut short,
 * missing (gone from its node's spool) and removed (gone with its node) neutral. */
function stateTone(state: string): Tone {
  if (state === 'missing' || state === 'removed') return 'neutral';
  return state === 'live' ? 'info' : state === 'complete' ? 'success' : 'warning';
}

const SIZE = new Intl.NumberFormat(undefined, { style: 'unit', unit: 'kilobyte', unitDisplay: 'short', maximumFractionDigits: 1 });

/** The file's size, in kB. */
function size(bytes: number): string {
  return SIZE.format(bytes / 1000);
}

type View = 'video' | 'forensic';

/** Where the page has the players go, in ms: a new one at each navigation. */
export type Seek = { readonly ms: number } | null;

/** A desktop recording's players: its video and its forensic replay, a tab each, the video first
 * for an auditor (or an admin) who plays someone else's recording. */
function DesktopPlayers({ recording, seek, folded }: { readonly recording: Recording; readonly seek: Seek; readonly folded: boolean }) {
  const { user } = useContext(User);
  const [view, setView] = useState<View>(firstView(user.state === 'ready' ? user.me : null, recording.principal));
  const views: readonly { readonly key: View; readonly label: string }[] = [
    { key: 'video', label: t('recording.view.video') },
    { key: 'forensic', label: t('recording.view.forensic') },
  ];
  return (
    <>
      <Tabs
        id="app-recording-view"
        label={t('recording.views')}
        tabs={views.map((v) => ({ key: v.key, label: v.label, testId: `app-recording-view-${v.key}` }))}
        selected={view}
        onSelect={(key) => setView(key === 'video' ? 'video' : 'forensic')}
        testId="app-recording-views"
      />
      {views.map((v) => (
        <TabPanel id="app-recording-view" tabKey={v.key} selected={v.key === view} key={v.key}>
          {v.key === view && (v.key === 'video' ? <VideoPlayer id={recording.id} seek={seek} /> : <Player recording={recording} seek={seek} folded={folded} />)}
        </TabPanel>
      ))}
    </>
  );
}

/** A recording's players, unless the person was asked for their passkey to play it (it is someone
 * else's) and didn't give it: then what playing needs, and Confirm it's you, which asks again. The
 * focus goes to that button as it comes, and to the page's heading as the players come back. */
function Played({ children }: { readonly children: ComponentChildren }) {
  const [declined, setDeclined] = useState(false);
  const confirm = useRef<HTMLButtonElement>(null);
  useEffect(() => onStepUpDeclined((what) => what === 'recording' && setDeclined(true)), []);
  useEffect(() => {
    if (declined) confirm.current?.focus();
  }, [declined]);
  if (!declined) return <>{children}</>;
  const ask = () =>
    void askStepUp('recording').then((stepped) => {
      if (!stepped) return;
      setDeclined(false);
      document.querySelector<HTMLElement>('main h1')?.focus();
    });
  return (
    <Locked testId="app-recording-step-up" text={t('recording.step-up')}>
      <Button variant="primary" buttonRef={confirm} testId="app-recording-confirm" onClick={ask}>
        {t('step-up.confirm')}
      </Button>
    </Locked>
  );
}

/** How often a recording whose node is away is asked for again: it plays once the node is back. */
const ELSEWHERE_RETRY_MS = 5000;

export function RecordingPage({ route }: { readonly route: Extract<RecordingsRoute, { readonly view: 'recording' }> }) {
  const { id, run } = route;
  const setHeading = useContext(Heading);
  const [read, setRead] = useState<Read>({ state: 'loading' });

  // The recording shown now: an answer about the one before it is dropped.
  const shown = useRef(id);
  shown.current = id;
  // `quiet`: asked again while its node is away, the message kept until the answer.
  const load = (quiet = false) => {
    if (!quiet) setRead({ state: 'loading' });
    api.recordingGet(id).then(
      (recording) => {
        if (shown.current !== id) return;
        setRead({ state: 'ready', recording });
        setHeading(t('recording.heading', { target: recording.target, started: when(recording.started_at) }));
      },
      (e: unknown) => {
        if (shown.current !== id) return;
        const removed = isCode(e, 404) ? removedNode(e.detail) : null;
        if (removed) setRead({ state: 'removed', ...removed });
        else if (isCode(e, 403) || isCode(e, 404)) setRead({ state: 'missing' });
        else if (isCode(e, 503, 'target_unavailable')) setRead({ state: 'elsewhere', node: elsewhereNode(e.detail) });
        else setRead({ state: 'error', message: messageOf(e) });
      },
    );
  };
  useEffect(() => load(), [id]);
  // A recording whose node is away is asked for again until that node answers.
  const away = read.state === 'elsewhere';
  useEffect(() => {
    if (!away) return;
    const timer = setInterval(() => load(true), ELSEWHERE_RETRY_MS);
    return () => clearInterval(timer);
  }, [away]);

  // Where the players go once it is read: the moment the address names, else nowhere: a recording
  // opens at its start, ready to play, as a video does (an agent's transcript with its last screen
  // as its picture: player.tsx).
  const ready = read.state === 'ready' ? read.recording : null;
  const seek = useMemo<Seek>(() => (ready === null || route.at === undefined ? null : { ms: offsetOf(route.at, ready.started_at) }), [route, ready]);

  // What was asked and said come first, but for an address that names a moment: that is what it shows.
  const judged = useRef(route.at === undefined);
  const came = useResult(run);
  const result = run !== undefined && <RunResult result={came} />;
  const link = (
    <p class="recording-back">
      <a href={href(run === undefined ? { view: 'recordings', filter: NO_FILTER } : { view: 'runs' })} data-testid="app-recording-back">
        {t(run === undefined ? 'recording.back' : 'home.see.runs')}
      </a>
    </p>
  );
  const back = (
    <>
      {link}
      {judged.current && result}
    </>
  );
  // The run's steps, there whether or not its recording is, and kept as they are from one of its
  // recordings to the next.
  const beside = (played: ComponentChildren) =>
    run === undefined ? (
      played
    ) : (
      <div class="session-main" key="run">
        <Chunk chunk={sessionClient} render={() => <RunSteps id={run} recording={id} />} />
        <div class="recording-played">{played}</div>
      </div>
    );
  // After the player: the words, for an address that names a moment, and what the run changed.
  const after = (
    <>
      {!judged.current && result}
      {run !== undefined && <RunChanges result={came} />}
    </>
  );
  if (read.state === 'loading') {
    return run === undefined ? (
      <Loading />
    ) : (
      <>
        {back}
        {beside(<Loading />)}
        {after}
      </>
    );
  }
  if (read.state === 'error') return <ErrorState message={read.message} onRetry={() => load()} />;
  if (read.state === 'elsewhere') {
    const message = read.node === null ? t('recording.elsewhere.unnamed') : t('recording.elsewhere', { node: read.node });
    return (
      <>
        {back}
        {beside(<ErrorState message={message} onRetry={() => load()} />)}
        {after}
      </>
    );
  }
  if (read.state === 'removed') {
    return (
      <>
        {back}
        {beside(
          <p data-testid="app-recording-removed">
            {t('recording.removed', { node: read.node })}
            {read.fetch ? ` ${t('recording.removed.fetch')}` : ''}
          </p>,
        )}
        {after}
      </>
    );
  }
  if (read.state === 'missing') {
    return (
      <>
        {back}
        {beside(<p data-testid="app-recording-missing">{t('recording.missing')}</p>)}
        {after}
      </>
    );
  }
  const r = read.recording;
  const v = r.verification;
  // Beside a run's steps, which say how it ended, a complete recording's state says nothing more.
  const stated = run === undefined || r.state !== 'complete';
  const details = (
    <dl data-testid="app-recording-details" class="recording-details">
      <div class="visually-hidden">
        <dt class="visually-hidden">{t('recording.target')}</dt>
        <dd>{r.target}</dd>
      </div>
      <div class="visually-hidden">
        <dt class="visually-hidden">{t('recording.started')}</dt>
        <dd>
          <time dateTime={r.started_at}>{when(r.started_at)}</time>
        </dd>
      </div>
      <div>
        <dt class="visually-hidden">{t('recording.kind')}</dt>
        <dd>
          <Icon icon={kindIcon(r.kind)} />
          {kindText(r.kind)}
        </dd>
      </div>
      <div>
        <dt class="visually-hidden">{t('recording.who')}</dt>
        <dd>{r.who}</dd>
      </div>
      <div>
        <dt class="visually-hidden">{t('recording.length')}</dt>
        <dd>{length(r.duration_ms)}</dd>
      </div>
      <div>
        <dt class="visually-hidden">{t('recording.size')}</dt>
        <dd>{size(r.bytes)}</dd>
      </div>
      {stated && (
        <div>
          <dt class="visually-hidden">{t('recording.state')}</dt>
          <dd>
            <StatusPill tone={stateTone(r.state)}>{stateText(r.state)}</StatusPill>
          </dd>
        </div>
      )}
    </dl>
  );
  return (
    <>
      {link}
      {details}
      {v !== null && !v.ok && (
        <p data-testid="app-recording-verification" data-ok="false" role="alert" class="recording-invalid">
          {t('recording.invalid', { error: v.error ?? '' })}
        </p>
      )}
      {judged.current && result}
      {beside(v !== null && v.ok && <Played key={id}>{r.kind === 'desktop' ? <DesktopPlayers recording={r} seek={seek} folded={run !== undefined} /> : <Player recording={r} seek={seek} folded={run !== undefined} />}</Played>)}
      {after}
      {v !== null && v.ok && (
        <p data-testid="app-recording-verification" data-ok="true" class="recording-verified">
          <Icon icon={circleCheck} />
          {v.anchor !== null && (v.anchored_segments ?? 0) > 0
            ? t('recording.verified.anchored', { count: v.segments ?? 0, anchored: v.anchored_segments ?? 0, anchor: v.anchor })
            : t('recording.verified.unanchored', { count: v.segments ?? 0 })}
        </p>
      )}
    </>
  );
}

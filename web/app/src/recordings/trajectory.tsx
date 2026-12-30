// What the agent did, beside a desktop recording's video:
// its calls and the approvals they met (`recording_trajectory`), in the recording's order, each a
// seek of the video, the one it has reached marked as it plays. Each opens to its body: a call's
// arguments, its outcome with its result or error, and the images its reply carried (an
// observation's screen, `recording_image`); an approval's action, status and the screen it was held
// on. A recording of no agent's session lists nothing. Where an act's pointer went is drawn over
// the video (video.tsx's marks, from `pointerMarks`).

import { useEffect, useState } from 'preact/hooks';

import { api, messageOf } from '../api.ts';
import { type MessageKey, t } from '../messages/index.ts';
import { length } from '../recordings.ts';
import { type Trajectory, type TrajectoryEntry, parseTrajectory, reachedEntry, shown } from '../trajectory.ts';

export type TrajectoryRead = { readonly state: 'loading' } | { readonly state: 'error'; readonly message: string } | { readonly state: 'ready'; readonly trajectory: Trajectory };

/** The recording's trajectory, read once. */
export function useTrajectory(id: string): TrajectoryRead {
  const [read, setRead] = useState<TrajectoryRead>({ state: 'loading' });
  useEffect(() => {
    const abort = new AbortController();
    api
      .recordingTrajectory(id, { signal: abort.signal })
      .then((response) => response.text())
      .then(
        (text) => setRead({ state: 'ready', trajectory: parseTrajectory(text) }),
        (e: unknown) => {
          if (!abort.signal.aborted) setRead({ state: 'error', message: messageOf(e) });
        },
      );
    return () => abort.abort();
  }, [id]);
  return read;
}

/** An image of the recording's trajectory: `recording_image`, on the page's origin with the sign-in cookie. */
export function imageUrl(id: string, sha256: string): string {
  return `/api/v1/recordings/${encodeURIComponent(id)}/image?sha256=${sha256}`;
}

/** A call's outcome, in words. One that waits for a person's yes didn't fail: it was held. */
function outcomeText(outcome: string, code: unknown): string {
  if (code === 'approval_required') return t('trajectory.outcome.held');
  switch (outcome) {
    case 'complete':
      return t('trajectory.outcome.complete');
    case 'error':
      return t('trajectory.outcome.error');
    case 'rpc_error':
      return t('trajectory.outcome.rpc_error');
    case 'input_required':
      return t('trajectory.outcome.input_required');
    default:
      return t('trajectory.outcome.incomplete');
  }
}

/** An entry's row. */
export function rowText(e: TrajectoryEntry): string {
  const at = length(e.tMs);
  return e.kind === 'call'
    ? t('trajectory.call', { at, call: e.call, tool: e.tool, outcome: outcomeText(e.outcome, e.error?.code) })
    : t('trajectory.approval', { at, approval: e.approval, status: e.status });
}

function Image({ id, sha, alt }: { readonly id: string; readonly sha: string; readonly alt: string }) {
  const url = imageUrl(id, sha);
  return (
    <a href={url} target="_blank" rel="noopener" class="trajectory-image" data-testid="app-trajectory-image">
      <img src={url} alt={alt} loading="lazy" data-sha256={sha} />
    </a>
  );
}

function Json({ label, value, testId }: { readonly label: string; readonly value: unknown; readonly testId: string }) {
  return (
    <div class="trajectory-part">
      <h3>{label}</h3>
      {/* It scrolls when long: the keyboard reaches it. */}
      <pre data-testid={testId} tabIndex={0} aria-label={label}>
        {shown(value)}
      </pre>
    </div>
  );
}

/** An entry's body. */
function Body({ id, entry: e }: { readonly id: string; readonly entry: TrajectoryEntry }) {
  if (e.kind === 'call') {
    return (
      <>
        <Json label={t('trajectory.arguments')} value={e.arguments} testId="app-trajectory-arguments" />
        {e.error !== null && <Json label={t('trajectory.error-part')} value={e.error} testId="app-trajectory-error" />}
        <Json label={t('trajectory.result')} value={e.result} testId="app-trajectory-result" />
        {e.images.length > 0 && (
          <div class="trajectory-part">
            <h3>{t('trajectory.images')}</h3>
            <div class="trajectory-images">
              {e.images.map((sha, k) => (
                <Image key={sha + k} id={id} sha={sha} alt={t('trajectory.image', { n: k + 1, call: e.call })} />
              ))}
            </div>
          </div>
        )}
      </>
    );
  }
  return (
    <>
      <dl class="trajectory-facts">
        {(
          [
            ['trajectory.fact.status', e.status],
            ['trajectory.fact.call', e.call === null ? null : `#${e.call}`],
            ['trajectory.fact.action', e.action],
            ['trajectory.fact.command', e.command],
            ['trajectory.fact.via', e.via],
          ] as const satisfies readonly (readonly [MessageKey, unknown])[]
        )
          .filter(([, v]) => v !== null && v !== '')
          .map(([key, v]) => (
            <div key={key}>
              <dt>{t(key)}</dt>
              <dd>{v}</dd>
            </div>
          ))}
      </dl>
      {e.screen !== null && (
        <div class="trajectory-part">
          <h3>{t('trajectory.screen')}</h3>
          <div class="trajectory-images">
            <Image id={id} sha={e.screen} alt={t('trajectory.screen.alt', { approval: e.approval })} />
          </div>
        </div>
      )}
    </>
  );
}

export function TrajectoryList({
  id,
  read,
  positionMs,
  canSeek,
  onSeek,
}: {
  readonly id: string;
  readonly read: TrajectoryRead;
  readonly positionMs: number;
  readonly canSeek: boolean;
  readonly onSeek: (ms: number) => void;
}) {
  // The entry last sought: of entries of one moment, the one marked current.
  const [sought, setSought] = useState(-1);
  if (read.state === 'loading') {
    return (
      <p data-testid="app-trajectory-state" role="status" class="player-state">
        {t('trajectory.loading')}
      </p>
    );
  }
  if (read.state === 'error') {
    return (
      <p data-testid="app-trajectory-error-state" role="alert" class="player-error">
        {t('trajectory.unread', { reason: read.message })}
      </p>
    );
  }
  const { entries } = read.trajectory;
  if (entries.length === 0) return null;
  const current = reachedEntry(entries, positionMs, sought);
  return (
    <section data-testid="app-trajectory" class="trajectory" aria-labelledby="app-trajectory-heading">
      <h2 id="app-trajectory-heading">{t('trajectory.heading')}</h2>
      <ol class="recording-calls trajectory-entries">
        {entries.map((e, k) => (
          <li
            key={`${e.kind}-${e.tMs}-${k}`}
            data-testid="app-trajectory-entry"
            data-kind={e.kind}
            data-t-ms={String(e.tMs)}
            aria-current={k === current ? 'true' : undefined}
          >
            <button type="button" class="recording-call" data-testid="app-trajectory-seek" disabled={!canSeek} onClick={() => {
                setSought(k);
                onSeek(e.tMs);
              }}
            >
              {rowText(e)}
            </button>
            <details class="trajectory-body">
              <summary data-testid="app-trajectory-body-show">{e.kind === 'call' ? t('trajectory.body.call', { call: e.call }) : t('trajectory.body.approval', { approval: e.approval })}</summary>
              <Body id={id} entry={e} />
            </details>
          </li>
        ))}
      </ol>
    </section>
  );
}

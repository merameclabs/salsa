// What came of a run that ended, on its page (`?run=`), for the person who judges it. First, over
// its player: what they asked and what its agent says it did (or why it ended, when it isn't done),
// both whole. Under the player: what it changed, in order: each form it sent, what it typed and a
// look at the screen it was shown after (changes.ts), and on a host each command that may have
// changed something (`looks`) with its output. The screens are the images the agent itself was
// sent, so what Salsa covered on them is covered here.

import type { Run, RunEvent } from '@salsa/api';
import { useContext, useEffect, useState } from 'preact/hooks';

import { api } from '../api.ts';
import { t } from '../messages/index.ts';
import { plainOf } from '../runs/plain.ts';
import { EndedWhy } from '../runs/words.tsx';
import { parseTrajectory } from '../trajectory.ts';
import { User } from '../views/user.ts';
import { time } from '../when.ts';
import { ended } from '../workspace/agent-model.ts';
import { type Change, changesOf } from './changes.ts';
import { imageUrl } from './trajectory.tsx';

/** A change at its time (ms since the epoch): a desktop's, with the recording that has its screen, or a command. */
type Item = { readonly at: number } & ({ readonly change: Change; readonly recording: string } | { readonly command: string; readonly output: string });

/** The commands of `events` that may have changed something, each with what came back. */
function commandsOf(events: readonly RunEvent[]): Item[] {
  return events.flatMap((e, k) => {
    const { tool, looks } = e.detail;
    if (e.kind !== 'action' || looks === true || (tool !== 'shell_run' && tool !== 'fs_write')) return [];
    return [{ at: Date.parse(e.at), command: e.text, output: events.slice(k).find((r) => r.kind === 'result')?.text ?? '' }];
  });
}

/** What `run` changed, in order. A recording that can't be read leaves its own out: the player beside says why. */
async function itemsOf(run: Run, events: readonly RunEvent[]): Promise<Item[]> {
  const desktops = run.sessions.filter((s) => s.kind === 'desktop' && s.recording !== '');
  const read = await Promise.all(
    desktops.map(({ recording }) =>
      Promise.all([api.recordingGet(recording), api.recordingTrajectory(recording).then((r) => r.text())]).then(
        ([{ started_at }, text]) => changesOf(parseTrajectory(text)).map((change): Item => ({ at: Date.parse(started_at) + change.tMs, change, recording })),
        () => [],
      ),
    ),
  );
  return [...commandsOf(events), ...read.flat()].sort((a, b) => a.at - b.at);
}

/** What came of a run, once it is read: null until then, and for one that hasn't ended or is gone. */
export interface Result {
  readonly run: Run;
  readonly items: readonly Item[];
}

/** Reads what came of the run `id` (none: null). */
export function useResult(id: string | undefined): Result | null {
  const [run, setRun] = useState<Run | null>(null);
  const [items, setItems] = useState<readonly Item[]>([]);
  useEffect(() => {
    if (id === undefined) return;
    let shown = true;
    // A run that is gone has nothing here, as the steps have nothing.
    api.runEvents(id).then(
      ({ run, events }) => {
        if (!shown || !ended(run)) return;
        setRun(run);
        void itemsOf(run, events).then((all) => shown && setItems(all));
      },
      () => {},
    );
    return () => {
      shown = false;
    };
  }, [id]);
  return run === null ? null : { run, items };
}

/** What was asked and what its agent said (or why it ended): two short lines, each whole. */
export function RunResult({ result }: { readonly result: Result | null }) {
  const { user } = useContext(User);
  if (result === null) return null;
  const { run } = result;
  return (
    <section class="run-result recording-words" data-testid="app-run-result">
      <h2>{t('result.asked')}</h2>
      <p>{run.task}</p>
      {/* The summary is the agent's words only when it is done: else why it ended, Salsa's or its provider's. */}
      <h2 data-testid="app-run-result-how">{run.state === 'done' ? t('runs.said') : <EndedWhy run={run} admin={user.state === 'ready' && user.me.admin} testId="app-run-result-why" />}</h2>
      {run.summary !== null && run.summary.trim() !== '' && <p data-testid="app-run-result-said">{plainOf(run.summary)}</p>}
    </section>
  );
}

/** What the run sent or changed, under its player: each with a look at the screen after it, where
 * the act pressed (the player beside has the screen whole; the look opens the picture whole). */
export function RunChanges({ result }: { readonly result: Result | null }) {
  if (result === null || result.items.length === 0) return null;
  return (
    <section class="run-result" data-testid="app-run-result-changes">
      <h2>{t('result.changed')}</h2>
      <ol>
        {result.items.map((i, k) => (
          <li key={k} data-testid="app-run-result-change">
            <time dateTime={new Date(i.at).toISOString()}>{time(new Date(i.at).toISOString())}</time>{' '}
            {'change' in i ? (
              <>
                {i.change.typed.length > 0 && t('result.typed', { text: i.change.typed.join(' · ') })}
                <a class="run-result-screen" href={imageUrl(i.recording, i.change.sha)} target="_blank" rel="noopener" data-testid="app-run-result-screen">
                  <img
                    src={imageUrl(i.recording, i.change.sha)}
                    alt={t('result.screen')}
                    onLoad={({ currentTarget: img }) => {
                      const box = img.parentElement!;
                      box.scrollLeft = i.change.x * box.scrollWidth - box.clientWidth / 2;
                      box.scrollTop = i.change.y * box.scrollHeight - box.clientHeight / 2;
                    }}
                  />
                </a>
              </>
            ) : (
              <>
                {i.command}
                <pre tabIndex={0} data-testid="app-run-result-output">{i.output}</pre>
              </>
            )}
          </li>
        ))}
      </ol>
    </section>
  );
}

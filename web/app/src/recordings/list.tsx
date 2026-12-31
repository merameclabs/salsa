// Recordings: what the person reads, newest first, found by who, target,
// kind and local days, with Show more and a live count. The filters are the URL's query: Find
// pushes it, and the list reads it again; Show more keeps the filters it listed with. Who or target,
// Kind and Find are one row; one target by its name and the days are under More filters. The list is
// @salsa/elements' `<salsa-recordings>`, the one an embedder
// gets, fed by recording_list with the filters; the filters' form is the app's. Whose recordings
// they are is the page header's line (the shell's). A row of one of the person's own runs says
// the run's task where the others say who, and how the run ended, and opens with its steps beside it.

import type { Run } from '@salsa/api';
import type { RecordingItem, RecordingListSource, RecordingsMessages } from '@salsa/elements';
// The list elements alone: home loads no session code (the client's chunk has the rest).
import { RECORDINGS_MESSAGES } from '@salsa/elements/lists';
import { useMemo, useRef, useState } from 'preact/hooks';

import { api, messageOf } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { Field } from '../ds/field.tsx';
import { Select } from '../ds/select.tsx';
import { t } from '../messages/index.ts';
import { go } from '../navigate.ts';
import { type RecordingFilter, NO_FILTER, backwards, length, listQuery, runOf, taskLine } from '../recordings.ts';
import { href } from '../routes.ts';
import { pillOf } from '../runs/glance.ts';
import { SEARCH_MOST_BYTES, searchTooLong } from '../search.ts';
import { when } from '../when.ts';
import { ended } from '../workspace/agent-model.ts';

/** A kind's word. */
export function kindText(kind: string): string {
  return kind === 'agent' ? t('recordings.kind.agent') : kind === 'desktop' ? t('recordings.kind.desktop') : t('recordings.kind.terminal');
}

/** A state's word. */
export function stateText(state: string): string {
  if (state === 'live') return t('recordings.state.live');
  if (state === 'complete') return t('recordings.state.complete');
  if (state === 'missing') return t('recordings.state.missing');
  if (state === 'removed') return t('recordings.state.removed');
  return t('recordings.state.incomplete');
}

/** Who a run's row says: its task, and once it has ended how (the run's state word). */
function runWho(run: Run): string {
  const task = taskLine(run.task);
  return ended(run) ? t('recordings.run', { task, state: t(pillOf({ run, need: null, session: null, open: [] }).key) }) : task;
}

/** The list's words, the app's. */
function messages(): RecordingsMessages {
  return {
    caption: t('recordings.table.caption'),
    started: t('recordings.table.started'),
    target: t('recordings.table.target'),
    who: t('recordings.table.who'),
    kind: t('recordings.table.kind'),
    length: t('recordings.table.length'),
    state: t('recordings.table.state'),
    kindName: kindText,
    stateName: stateText,
    when,
    duration: length,
    count: (count) => t('recordings.count', { count }),
    empty: t('recordings.empty'),
    more: t('recordings.more'),
    loading: t('state.loading'),
    retry: t('state.retry'),
  };
}

// The element draws as it is made, before any prop is set, with its default words, which the
// app's build leaves out (vite.app.config.ts: they are an empty object there). So the app's words
// are its defaults, from before the first element is made (it sets no `messages`).
Object.assign(RECORDINGS_MESSAGES, messages());

export function Recordings({ filter }: { readonly filter: RecordingFilter }) {
  // The form's values, from the URL's filter.
  const [q, setQ] = useState(filter.q ?? '');
  const [target, setTarget] = useState(filter.target ?? '');
  const [kind, setKind] = useState(filter.kind ?? '');
  const [from, setFrom] = useState(filter.from ?? '');
  const [to, setTo] = useState(filter.to ?? '');
  // The person a `principal` filter names, by a row's `who` once the list has one.
  const [named, setNamed] = useState<string | null>(null);
  // To before From: nothing is asked, and the To field says why.
  const reversed = backwards(filter);
  // What the list is narrowed by now: Clear is there while it is.
  const filtered = filter.q !== null || filter.target !== null || filter.kind !== null || filter.from !== null || filter.to !== null;
  // The rarer filters (one target by its name, the days) are under More filters: open when the
  // list is narrowed by one, and once the person opens it.
  const [more, setMore] = useState(filter.target !== null || filter.from !== null || filter.to !== null);

  // The person's runs, read once with the first page: a recording of one of them says its task.
  // Without them (they couldn't be read, or the run is someone else's or an old one) a row says who.
  const runs = useRef<ReadonlyMap<string, Run>>(new Map());
  const asked = useRef<Promise<void> | null>(null);
  const readRuns = () =>
    (asked.current ??= api.runList().then(
      (list) => void (runs.current = new Map(list.items.map((r) => [r.id, r]))),
      () => {},
    ));
  const runFor = (r: RecordingItem) => runs.current.get(runOf(r.principal) ?? '');
  // Made once for the view (a new URL is a new view): a new source would list again.
  const source = useMemo<RecordingListSource>(
    () =>
      ({ cursor }) =>
        Promise.all([api.recordingList({ ...listQuery(filter), ...(cursor === null ? {} : { cursor }) }), readRuns()]).then(
          ([page]) => {
            const who = filter.principal === null ? undefined : page.items.find((r) => r.principal === filter.principal)?.who;
            if (who !== undefined) setNamed(who);
            return {
              ...page,
              items: page.items.map((r) => {
                const run = runFor(r);
                return run === undefined ? r : { ...r, who: runWho(run) };
              }),
            };
          },
          (e: unknown) => {
            throw new Error(messageOf(e));
          },
        ),
    [],
  );
  // With nothing to narrow it, an empty list is an empty server, not a search that found nothing.
  const words = useMemo(() => (filtered || filter.principal !== null ? {} : { empty: t('recordings.empty.none') }), []);
  const links = useMemo(
    () => ({
      open: (r: RecordingItem) => {
        const run = runFor(r);
        return href({ view: 'recording', id: r.id, ...(run !== undefined && { run: run.id }) });
      },
      who: (r: RecordingItem) => href({ view: 'recordings', filter: { ...NO_FILTER, principal: r.principal ?? null } }),
    }),
    [],
  );

  // A search or a target longer than the server takes: refused where it is typed, with the
  // reason, and Find asks nothing (the list asked for it showed only the server's refusal).
  const long = t('search.long', { count: SEARCH_MOST_BYTES });
  const qLong = searchTooLong(q);
  const targetLong = searchTooLong(target);
  const find = (e: Event) => {
    e.preventDefault();
    if (qLong || targetLong) {
      const field = document.getElementById(qLong ? 'app-recordings-q' : 'app-recordings-target');
      // Target's, folded away: More filters opens for it.
      field?.closest('details')?.setAttribute('open', '');
      field?.focus();
      return;
    }
    // (A filter typed under More filters and then folded away is still asked for: its fields keep
    // their values, and the list's address opens them again.)
    const text = (value: string) => (value.trim() === '' ? null : value.trim());
    go(href({ view: 'recordings', filter: { ...filter, q: text(q), target: text(target), kind: text(kind), from: text(from), to: text(to) } }));
  };

  const principalWho = filter.principal === null ? null : (named ?? filter.principal);

  return (
    <>
      <form role="search" aria-label={t('recordings.filters')} data-testid="app-recordings-filters" class="recordings-filters" onSubmit={find}>
        <div class="recordings-filter-row" data-testid="app-recordings-filters-main">
          <Field
            id="app-recordings-q"
            type="search"
            label={t('recordings.q')}
            value={q}
            onInput={setQ}
            error={qLong ? long : undefined}
            errorTestId="app-recordings-q-error"
            errorAlert
          />
          <Select
            id="app-recordings-kind"
            label={t('recordings.kind')}
            value={kind}
            onChange={setKind}
            choices={[
              { value: '', label: t('recordings.kind.any') },
              { value: 'terminal', label: t('recordings.kind.terminal') },
              { value: 'agent', label: t('recordings.kind.agent') },
              { value: 'desktop', label: t('recordings.kind.desktop') },
            ]}
          />
          <div class="recordings-filter-actions">
            <Button type="submit" testId="app-recordings-find">
              {t('recordings.find')}
            </Button>
            {filtered && (
              <a href={href({ view: 'recordings', filter: NO_FILTER })} data-testid="app-recordings-clear">
                {t('recordings.clear')}
              </a>
            )}
          </div>
        </div>
        <details class="recordings-more" open={more} onToggle={(e) => setMore((e.currentTarget as HTMLDetailsElement).open)}>
          <summary data-testid="app-recordings-more">{t('recordings.more-filters')}</summary>
          <div class="recordings-filter-row" data-testid="app-recordings-filters-more">
            <Field
              id="app-recordings-target"
              label={t('recordings.target')}
              value={target}
              onInput={setTarget}
              error={targetLong ? long : undefined}
              errorTestId="app-recordings-target-error"
              errorAlert
            />
            <Field id="app-recordings-from" type="date" label={t('recordings.from')} value={from} onInput={setFrom} />
            <Field
              id="app-recordings-to"
              type="date"
              label={t('recordings.to')}
              value={to}
              onInput={setTo}
              error={reversed ? t('recordings.to.before') : undefined}
              errorTestId="app-recordings-to-error"
              errorAlert
            />
          </div>
        </details>
      </form>
      {principalWho !== null && (
        <p class="view-text">
          {t('recordings.principal', { who: principalWho })}{' '}
          <a href={href({ view: 'recordings', filter: { ...filter, principal: null } })} data-testid="app-recordings-principal-clear">
            {t('recordings.principal.clear')}
          </a>
        </p>
      )}
      {!reversed && <salsa-recordings source={source} link={links.open} whoLink={links.who} messages={words} />}
    </>
  );
}

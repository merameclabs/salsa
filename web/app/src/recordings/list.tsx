// Recordings: what the person reads, newest first, found by who, target,
// kind and local days, with Show more and a live count. The filters are the URL's query: Find
// pushes it, and the list reads it again; Show more keeps the filters it listed with. The list is
// @salsa/elements' `<salsa-recordings>`, the one an embedder
// gets, fed by recording_list with the filters; the filters' form is the app's. Whose recordings
// they are is the page header's line (the shell's).

import type { RecordingItem, RecordingListSource, RecordingsMessages } from '@salsa/elements';
// The list elements alone: home loads no session code (the client's chunk has the rest).
import { RECORDINGS_MESSAGES } from '@salsa/elements/lists';
import { useContext, useMemo, useState } from 'preact/hooks';

import { api, messageOf, signedOut } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { Field } from '../ds/field.tsx';
import { Select } from '../ds/select.tsx';
import { t } from '../messages/index.ts';
import { go } from '../navigate.ts';
import { type RecordingFilter, NO_FILTER, backwards, length, listQuery } from '../recordings.ts';
import { href } from '../routes.ts';
import { SEARCH_MOST_BYTES, searchTooLong } from '../search.ts';
import { User } from '../views/user.ts';
import { when } from '../when.ts';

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
  const { signedOut: onSignedOut } = useContext(User);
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

  // Made once for the view (a new URL is a new view): a new source would list again.
  const source = useMemo<RecordingListSource>(
    () =>
      ({ cursor }) =>
        api.recordingList({ ...listQuery(filter), ...(cursor === null ? {} : { cursor }) }).then(
          (page) => {
            const who = filter.principal === null ? undefined : page.items.find((r) => r.principal === filter.principal)?.who;
            if (who !== undefined) setNamed(who);
            return page;
          },
          (e: unknown) => {
            if (signedOut(e)) onSignedOut();
            throw new Error(messageOf(e));
          },
        ),
    [],
  );
  const links = useMemo(
    () => ({
      open: (r: RecordingItem) => href({ view: 'recording', id: r.id }),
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
      document.getElementById(qLong ? 'app-recordings-q' : 'app-recordings-target')?.focus();
      return;
    }
    const text = (value: string) => (value.trim() === '' ? null : value.trim());
    go(href({ view: 'recordings', filter: { ...filter, q: text(q), target: text(target), kind: text(kind), from: text(from), to: text(to) } }));
  };

  const principalWho = filter.principal === null ? null : (named ?? filter.principal);

  return (
    <>
      <form role="search" aria-label={t('recordings.filters')} data-testid="app-recordings-filters" class="recordings-filters" onSubmit={find}>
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
        <Field
          id="app-recordings-target"
          label={t('recordings.target')}
          value={target}
          onInput={setTarget}
          error={targetLong ? long : undefined}
          errorTestId="app-recordings-target-error"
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
        <div class="recordings-filter-actions">
          <Button type="submit" variant="primary" testId="app-recordings-find">
            {t('recordings.find')}
          </Button>
          <a href={href({ view: 'recordings', filter: NO_FILTER })} data-testid="app-recordings-clear">
            {t('recordings.clear')}
          </a>
        </div>
      </form>
      {principalWho !== null && (
        <p data-testid="app-recordings-principal" class="view-text">
          {t('recordings.principal', { who: principalWho })}{' '}
          <a href={href({ view: 'recordings', filter: { ...filter, principal: null } })} data-testid="app-recordings-principal-clear">
            {t('recordings.principal.clear')}
          </a>
        </p>
      )}
      {!reversed && <salsa-recordings source={source} link={links.open} whoLink={links.who} data-testid="app-recordings-list" />}
    </>
  );
}

// Recordings' filters and words, with no DOM: the URL's query as a filter
// and back, a filter as `recording_list`'s query, and a recording's length. From and To are the
// person's local days (`YYYY-MM-DD`); the API takes instants, so `since` is the local midnight that
// starts From and `until` the one that ends To.

import type { RecordingListQuery } from '@salsa/api';

/** Recordings' filters, as the URL holds them: each a string, or null when not given. */
export interface RecordingFilter {
  readonly q: string | null;
  readonly principal: string | null;
  readonly target: string | null;
  readonly kind: string | null;
  readonly from: string | null;
  readonly to: string | null;
}

/** The filter's members, in the URL's order. */
export const FILTER_KEYS = ['q', 'principal', 'target', 'kind', 'from', 'to'] as const;

/** No filter. */
export const NO_FILTER: RecordingFilter = { q: null, principal: null, target: null, kind: null, from: null, to: null };

/** The filter a URL's query holds: an empty value is no filter. */
export function filterOf(query: URLSearchParams): RecordingFilter {
  const get = (name: string) => {
    const value = query.get(name);
    return value === null || value === '' ? null : value;
  };
  return { q: get('q'), principal: get('principal'), target: get('target'), kind: get('kind'), from: get('from'), to: get('to') };
}

/** A filter as a URL's query, without `?`: '' for none. */
export function filterQuery(filter: RecordingFilter): string {
  const query = new URLSearchParams();
  for (const key of FILTER_KEYS) {
    const value = filter[key];
    if (value !== null) query.set(key, value);
  }
  return query.toString();
}

/** The local midnight that starts `day` (`YYYY-MM-DD`), or null when it isn't a day. */
function midnight(day: string, after = 0): Date | null {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(day);
  if (m === null) return null;
  const [y, mo, d] = [Number(m[1]), Number(m[2]), Number(m[3])];
  const date = new Date(y, mo - 1, d + after);
  // A day past the month's end isn't a day.
  if (after === 0 && (date.getFullYear() !== y || date.getMonth() !== mo - 1 || date.getDate() !== d)) return null;
  return date;
}

/** Whether `day` is a `YYYY-MM-DD` date. */
export function isDay(day: string): boolean {
  return midnight(day) !== null;
}

/** Whether the filter's To day comes before its From day: no instant is in both, and the server
 * refuses the query (`until` must follow `since`), so the view says which field is wrong instead
 * of asking. */
export function backwards(filter: RecordingFilter): boolean {
  const query = listQuery(filter);
  return query.since !== undefined && query.until !== undefined && Date.parse(query.until) <= Date.parse(query.since);
}

/** `recording_list`'s query for a filter: the text filters as they are, `kind` when it is one,
 * `since` the local midnight starting From, and `until` the local midnight ending To. */
export function listQuery(filter: RecordingFilter): RecordingListQuery {
  const query: { -readonly [K in keyof RecordingListQuery]: RecordingListQuery[K] } = {};
  if (filter.q !== null) query.q = filter.q;
  if (filter.principal !== null) query.principal = filter.principal;
  if (filter.target !== null) query.target = filter.target;
  if (filter.kind === 'terminal' || filter.kind === 'agent' || filter.kind === 'desktop') query.kind = filter.kind;
  const since = filter.from === null ? null : midnight(filter.from);
  if (since !== null) query.since = since.toISOString();
  const day = filter.to === null ? null : midnight(filter.to);
  const until = day === null || filter.to === null ? null : midnight(filter.to, 1);
  if (until !== null) query.until = until.toISOString();
  return query;
}

/** A recording's length or a position: `M:SS`, or `H:MM:SS` from an hour. */
export function length(ms: number): string {
  const s = Math.max(0, Math.floor(ms / 1000));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const ss = String(s % 60).padStart(2, '0');
  return h > 0 ? `${h}:${String(m).padStart(2, '0')}:${ss}` : `${m}:${ss}`;
}

/** The run whose session a recording is of, by its principal (`ru-…/for:PERSON`: a run acts for
 * its person), or null for a person's own or another agent's. */
export function runOf(principal: string | undefined): string | null {
  return /^(ru-[0-9a-f]+)\/for:/.exec(principal ?? '')?.[1] ?? null;
}

/** A run's task as a list's row has room for it: its first line, cut at 80 characters with `…`. */
export function taskLine(task: string): string {
  const line = task.trim().split('\n')[0]!.trim();
  return line.length > 80 ? `${line.slice(0, 79).trimEnd()}…` : line;
}

/** Today as a local `YYYY-MM-DD`. */
export function today(now = new Date()): string {
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${now.getFullYear()}-${pad(now.getMonth() + 1)}-${pad(now.getDate())}`;
}

/** How a desktop recording plays first: its video for an auditor (or an admin) who plays
 * someone else's recording, as `design/security.md` §8 gives auditors; its forensic replay, the
 * records decoded in the page, for everyone else. A recording is the person's own when its
 * principal is them, or acts for them (`…/for:ID`: their agent run, client or connector). */
export function firstView(me: { readonly id: string; readonly auditor: boolean } | null, principal: string): 'video' | 'forensic' {
  if (me === null || !me.auditor) return 'forensic';
  const own = principal === me.id || principal.endsWith(`/for:${me.id}`);
  return own ? 'forensic' : 'video';
}

/** The node a recording is on, from `recording_get`'s refusal of another node's recording whose
 * node is away (`recording ID is on node NAME, which is away: …`), or null when
 * its detail doesn't name one. */
export function elsewhereNode(detail: string): string | null {
  const match = / is on node ([^\s,]+),/.exec(detail);
  return match ? (match[1] ?? null) : null;
}

/** The node an admin removed with a recording's file, from `recording_get`'s 404 of it
 * (`recording ID was on node NAME, which was removed …`),
 * and whether `[storage]`'s bucket has a copy that `salsa recording fetch` puts back (`…, and salsa
 * recording fetch puts it back …`); or null when its detail doesn't say so (an id no node has). */
export function removedNode(detail: string): { readonly node: string; readonly fetch: boolean } | null {
  const match = / was on node ([^\s,]+), which was removed(.*, and salsa recording fetch)?/.exec(detail);
  return match?.[1] ? { node: match[1], fetch: match[2] !== undefined } : null;
}

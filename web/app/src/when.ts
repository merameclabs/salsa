// A time from the server (RFC 3339, UTC) as a person reads it: the browser's locale and zone.

const WHEN = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' });

export function when(iso: string): string {
  const date = new Date(iso);
  return Number.isNaN(date.getTime()) ? iso : WHEN.format(date);
}

const HOUR = new Intl.DateTimeFormat(undefined, { timeStyle: 'short' });

/** The time of day of `iso`, to the minute ("2:41 PM"). */
export function hour(iso: string): string {
  return HOUR.format(new Date(iso));
}

const TIME = new Intl.DateTimeFormat(undefined, { timeStyle: 'medium' });

/** The time of day of `iso`, to the second. */
export function time(iso: string): string {
  return TIME.format(new Date(iso));
}

/** `when(iso)` in two parts, its day and its hour ("Nov 29, 2026, " and "2:41 PM"), so that a
 * narrow cell may break it between them and nowhere else; one part where the hour isn't its end. */
export function whenParts(iso: string): readonly string[] {
  const whole = when(iso);
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return [whole];
  const hour = HOUR.format(date);
  return whole.endsWith(hour) && whole.length > hour.length ? [whole.slice(0, -hour.length), hour] : [whole];
}

const AGO = new Intl.RelativeTimeFormat(undefined, { numeric: 'auto' });
/** The units a time ago is said in, the largest first, each with its length in seconds. */
const UNITS: readonly (readonly [Intl.RelativeTimeFormatUnit, number])[] = [
  ['year', 365 * 86_400],
  ['month', 30 * 86_400],
  ['week', 7 * 86_400],
  ['day', 86_400],
  ['hour', 3_600],
  ['minute', 60],
];

/** How long ago `iso` was, in the browser's locale, in its largest whole unit ("5 minutes ago",
 * "yesterday", "now" under ten seconds): the list's time at a glance, with `when`
 * its exact one. A time ahead of `now` (another clock's) is now. */
export function ago(iso: string, now: number = Date.now()): string {
  const at = Date.parse(iso);
  if (Number.isNaN(at)) return iso;
  const seconds = Math.max(0, Math.floor((now - at) / 1000));
  for (const [unit, size] of UNITS) {
    if (seconds >= size) return AGO.format(-Math.floor(seconds / size), unit);
  }
  return seconds < 10 ? AGO.format(0, 'second') : AGO.format(-seconds, 'second');
}

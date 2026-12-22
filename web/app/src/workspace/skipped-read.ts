// What the skipped-lines dialog (skipped.tsx) shows of its gap's lines: no DOM, so the unit tests
// read it.

/** The dialog's read of a gap's lines. */
export type Read =
  /** `pressed`: More asked for this page (or for this page again, after a failure). */
  | { readonly state: 'loading'; readonly lines: readonly (string | null)[]; readonly pressed: boolean }
  | {
      readonly state: 'ready';
      readonly lines: readonly (string | null)[];
      /** Lines of the gap remain: More reads them (or asks again for an incomplete page). */
      readonly more: boolean;
      /** The recording didn't reach the page's last line: a live recording's tail isn't durable
       * yet, so asking again later reads the rest. */
      readonly incomplete: boolean;
    }
  | { readonly state: 'error'; readonly lines: readonly (string | null)[]; readonly message: string; readonly pressed: boolean }
  | { readonly state: 'ended' };

/** The read after a page of `recording_lines` answered `lines` and `complete`, following the
 * `had` lines already shown of a gap of `count` lines. An incomplete page keeps More
 * ("the page shows the note and keeps Show more"). */
export function answered(
  had: readonly (string | null)[],
  answer: { readonly lines: readonly (string | null)[]; readonly complete: boolean },
  count: number,
): Read {
  const lines = [...had, ...answer.lines];
  const more = lines.length < count;
  return { state: 'ready', lines, more, incomplete: more && !answer.complete };
}

/** Whether the dialog shows More: lines of the gap remain to read, or the page More asked for is
 * loading (More busy) or failed (More asks again). It stays mounted from the press until its page
 * has answered, so the focus a keyboard put on it stays in the dialog. */
export function moreShown(read: Read): boolean {
  if (read.state === 'ready') return read.more;
  if (read.state === 'loading' || read.state === 'error') return read.pressed;
  return false;
}

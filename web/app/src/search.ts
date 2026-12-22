// A search's longest text: the server refuses a search (`q`, a recordings' target) of more than
// 128 bytes of UTF-8 (live_api's MAX_Q, app_api's MAX_NAME), and a list that asked for one showed
// only that refusal. A page refuses it where it is typed instead, with the reason, and keeps what
// it listed. Bytes, not characters: a CJK character is three.

/** The most bytes of UTF-8 a search's text has, trimmed, as the server counts them. */
export const SEARCH_MOST_BYTES = 128;

/** Whether `text`, trimmed as it is asked, is longer than the server takes. */
export function searchTooLong(text: string): boolean {
  return new TextEncoder().encode(text.trim()).length > SEARCH_MOST_BYTES;
}

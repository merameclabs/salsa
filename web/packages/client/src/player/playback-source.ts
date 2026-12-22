// A player's source that reads a recording from Salsa itself, with a playback grant:
// the host's backend asks Salsa for the grant (`embed_playback`), and
// the page reads the recording's records or cast from Salsa's API with it, from an origin
// `[embed] origins` lists (CORS). No byte of the recording goes through the host's backend.

import { failure, keptGrants } from '../grants.ts';
import type { RecordingRequest, RecordingSource } from './recording-player.ts';

/** A playback grant, as Salsa's `embed_playback` answers it: what the host's backend hands its
 * page. */
export interface PlaybackGrant {
  /** The grant: a bearer secret for the one recording. Never log it. */
  readonly grant: string;
  /** The recording under Salsa's API, `https://SALSA/api/v1/recordings/ID`: its records are
   * `URL/records`, its asciicast `URL/cast`, a display checkpoint `URL/checkpoint`. */
  readonly url: string;
  /** When the grant stops being accepted (RFC 3339). */
  readonly expires_at: string;
}

/** The host's grant source: asks its backend for a grant for `recording`, which asks Salsa's
 * `embed_playback`. A refusal rejects, best with an error whose `code` is Salsa's. */
export type PlaybackGrantSource = (request: { readonly recording: string }, signal: AbortSignal) => Promise<PlaybackGrant>;

function isGrant(value: unknown): value is PlaybackGrant {
  const g = value as PlaybackGrant | null;
  return typeof g === 'object' && g !== null && typeof g.grant === 'string' && g.grant !== '' && typeof g.url === 'string' && /^https?:\/\//.test(g.url) && typeof g.expires_at === 'string';
}

/** What a refused read says: the problem's `code` and `detail`, else its status. */
async function refusal(response: Response): Promise<Error> {
  const body = (await response.json().catch(() => null)) as { code?: unknown; detail?: unknown } | null;
  const code = typeof body?.code === 'string' ? body.code : `http_${response.status}`;
  const detail = typeof body?.detail === 'string' ? body.detail : `the recording answered ${response.status}`;
  return failure(code, detail);
}

/**
 * A `RecordingSource` that reads each recording from Salsa with a playback grant from `grants`:
 * `<salsa-player>`'s `source`, or a `RecordingPlayer`'s. It asks for a grant once per recording and
 * keeps it while it lives, and asks again when it is near its end, or when Salsa answers 401 (an
 * expired grant, or one a restart of Salsa ended). Salsa's refusal rejects with its `code`.
 */
export function playbackSource(grants: PlaybackGrantSource): RecordingSource {
  if (typeof grants !== 'function') throw new TypeError('playbackSource takes a function that asks for a grant');
  const grant = keptGrants((recording, signal) => grants({ recording }, signal), isGrant, 'a playback grant {grant, url, expires_at}');
  const read = (g: PlaybackGrant, request: RecordingRequest, signal: AbortSignal): Promise<Response> => {
    const from = request.format === 'records' ? Math.max(0, Math.floor(request.fromMs)) : 0;
    const url =
      request.format === 'checkpoint'
        ? `${g.url}/checkpoint?at_ms=${Math.max(0, Math.floor(request.atMs))}`
        : `${g.url}/${request.format}${from > 0 ? `?from_ms=${from}` : ''}`;
    return fetch(url, { headers: { Authorization: `Playback ${g.grant}` }, credentials: 'omit', cache: 'no-store', signal });
  };
  const source = async (request: RecordingRequest, signal: AbortSignal): Promise<Response> => {
    let response = await read(await grant(request.recording, signal, false), request, signal);
    // Once more with a new grant: the one kept had ended (its time, or Salsa's restart).
    if (response.status === 401) {
      void response.body?.cancel();
      response = await read(await grant(request.recording, signal, true), request, signal);
    }
    if (!response.ok) throw await refusal(response);
    return response;
  };
  // It answers a desktop's display checkpoints too.
  return Object.assign(source, { checkpoints: true });
}

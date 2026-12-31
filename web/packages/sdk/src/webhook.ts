// What a `[[webhook]]` of Salsa's config sends your program: a message signed as Standard Webhooks
// has it (standardwebhooks.com).

import { createHmac, timingSafeEqual } from 'node:crypto';

import { SalsaError } from './errors.ts';

const PREFIX = 'whsec_';

/** A webhook's message. */
export interface WebhookMessage {
  /** `run.needs_person`, `run.state` (a run ended) or `events.missed`, and with `server = true`
   * `server.disk` (a disk nearly full); more may come. */
  readonly type: string;
  /** When it happened. */
  readonly timestamp: string;
  readonly data: Readonly<Record<string, unknown>>;
}

/** The message in a request to your webhook's address. `body` is the request's bytes as they came,
 * `headers` its headers (Node's `request.headers`, or a `Headers`), and `secret` what the
 * `secret_file` of Salsa's config holds (`whsec_…`). Throws `SalsaError` `bad_signature`, for which
 * answer 401, when Salsa didn't send it or it is older than `toleranceMs` (5 minutes). A message may
 * come twice: `webhook-id` is the same each time. */
export function readWebhook(
  body: string | Uint8Array,
  headers: Headers | Readonly<Record<string, string | readonly string[] | undefined>>,
  secret: string,
  { toleranceMs = 300_000 }: { readonly toleranceMs?: number } = {},
): WebhookMessage {
  const named = (name: string): string => {
    const value = headers instanceof Headers ? headers.get(name) : headers[name];
    return typeof value === 'string' ? value : '';
  };
  const text = secret.trim();
  const encoded = text.startsWith(PREFIX) ? text.slice(PREFIX.length) : text;
  // `Buffer.from` skips what isn't base64: a secret with such a character is refused whole.
  if (!/^[A-Za-z0-9+/]+={0,2}$/.test(encoded) || encoded.length % 4 !== 0) throw new SalsaError('invalid_request', "the secret isn't whsec_ and base64");
  const key = Buffer.from(encoded, 'base64');
  const at = named('webhook-timestamp');
  const signed = createHmac('sha256', key).update(`${named('webhook-id')}.${at}.`).update(body).digest();
  const expected = Buffer.from(`v1,${signed.toString('base64')}`);
  // Every one is compared, in a time that doesn't tell which byte differs.
  const good = named('webhook-signature')
    .split(' ')
    .map((one) => Buffer.from(one))
    .map((one) => one.length === expected.length && timingSafeEqual(one, expected));
  if (!good.includes(true)) throw new SalsaError('bad_signature', "the message isn't signed with this secret", { status: 401 });
  if (Math.abs(Date.now() - Number(at) * 1000) > toleranceMs) {
    throw new SalsaError('bad_signature', "the message's time is too far from now", { status: 401 });
  }
  return JSON.parse(typeof body === 'string' ? body : Buffer.from(body).toString('utf8')) as WebhookMessage;
}

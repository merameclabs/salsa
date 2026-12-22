// SWP decode errors. The codes are part of the protocol (crates/salsa-proto/README.md §8).

export const DECODE_ERROR_CODES = [
  'truncated',
  'reserved_flags',
  'frame_too_large',
  'message_too_large',
  'unknown_message_type',
  'missing_field',
  'duplicate_field',
  'invalid_utf8',
  'invalid_value',
] as const;

export type DecodeErrorCode = (typeof DECODE_ERROR_CODES)[number];

export class DecodeError extends Error {
  readonly code: DecodeErrorCode;

  constructor(code: DecodeErrorCode) {
    super(code);
    this.name = 'DecodeError';
    this.code = code;
  }
}

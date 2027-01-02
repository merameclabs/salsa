// The TypeScript port of the Salsa Wire Protocol. crates/salsa-proto is the reference
// implementation, and testdata/swp/vectors.json keeps the two identical.

export * from './audio.ts';
export * from './bytes.ts';
export * from './channel.ts';
export * from './clipboard.ts';
export * from './control.ts';
export * from './cursor.ts';
export * from './display.ts';
export * from './errors.ts';
export * from './feedback.ts';
export * from './files.ts';
export * from './frame.ts';
export * from './input.ts';
export * from './message.ts';
export * from './terminal.ts';
export * from './varint.ts';
export * from './video.ts';

/** The SWP versions this client speaks, lowest first. */
export const SUPPORTED_VERSIONS: readonly number[] = [1];

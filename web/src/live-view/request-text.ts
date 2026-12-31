// How an agent's request for a person reads in the live view: Salsa's own
// sentence for its kind, then the agent's reason as text, never markup, under a label that says
// whose words they are. The app says the same in its messages (app/src/workspace/lease.ts).

import type { RequestKind } from '@salsa/client/internal/swp/index.ts';

/** Salsa's words for each kind. */
export const KIND_TEXT: Record<RequestKind, string> = {
  captcha: 'solve a CAPTCHA',
  '2fa': 'enter a second factor',
  login: 'sign in',
  approval: 'approve something',
  other: 'help',
};

/** `The agent asks you to KIND_TEXT.` A kind this client doesn't know (a newer server's, or a
 * tool result a host changed) reads as `other`'s, never as `undefined`. */
export function requestSentence(kind: string): string {
  const text = Object.hasOwn(KIND_TEXT, kind) ? KIND_TEXT[kind as RequestKind] : KIND_TEXT.other;
  return `The agent asks you to ${text}.`;
}

/** The label the agent's words go under. */
export const AGENT_WORDS_LABEL = "In the agent’s words (Salsa hasn’t checked them):";

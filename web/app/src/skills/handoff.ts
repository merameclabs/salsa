// A skill's draft on its way to the Skills page: the session's
// Teach a skill drafts it, hands it here and goes to Skills, whose New skill dialog opens with it
// once. Nothing else keeps it: a reload loses it, as an unsaved dialog's words.

import type { SkillDraft } from '@salsa/api';

/** A draft the model wrote. */
export type Drafted = NonNullable<SkillDraft['draft']>;

let pending: Drafted | null = null;

/** Hands `draft` to the Skills page's next look. */
export function handDraft(draft: Drafted): void {
  pending = draft;
}

/** The draft handed over, once. */
export function takeDraft(): Drafted | null {
  const draft = pending;
  pending = null;
  return draft;
}

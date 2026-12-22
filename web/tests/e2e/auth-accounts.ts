// The authsshd's scripted answers and prompt text, shared by global-setup.ts and
// auth-prompts.spec.ts. The test checks that no answer is left in the page, so each answer has
// letters that a hex id or a timestamp can't: a PIN of 1414 matched a recording's id there.

export const OTP_CODE = 'code-271828';
export const OTP_PIN = 'pin-1414';
export const TWO_FIRST = 'first-answer';
export const TWO_SECOND = 'second-answer';
/** kbd-watch's code: asked of a person, never of an agent. */
export const WATCH_CODE = 'watch-code-577215';
/** Target-supplied text that looks like markup: the page must show it as text. */
export const MARKUP_INSTRUCTION = '<img src=x onerror="window.__pwned=1"><b>bold?</b>\nline two';
export const MARKUP_PROMPT = '<script>window.__pwned=2</script><i>Code:</i> ';

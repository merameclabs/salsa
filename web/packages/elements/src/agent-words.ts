// `<salsa-agent>`'s words for what came of an action, with no DOM, so that agent-model.test.ts holds
// them: agent.ts's `AGENT_MESSAGES` says them, and a build that sets every word itself leaves them
// out with it.

/** What a result's error code means: every code an action's result can carry (the API's, as
 * agent-model.test.ts reads them), but `approval_required` (a confirmation, never a result) and
 * `agent_killed` (it ends the run). Salsa's app has the same words (its `agent.failure.CODE`).
 * @internal */
export const FAILURES: Readonly<Record<string, string>> = {
  policy_denied: 'Salsa’s policy for agents doesn’t allow this action.',
  paused: 'The session is paused, so the agent waits until it is handed back.',
  control_revoked: 'A person is in control, so the agent waits until they hand back.',
  unauthenticated: 'Salsa no longer recognised the agent, so it didn’t act.',
  forbidden: 'The agent may not do this here.',
  permission_denied: 'The target’s account may not read or write there.',
  target_denied: 'Salsa may not connect to the target’s address.',
  invalid_request: 'The agent’s request wasn’t valid, so Salsa didn’t act.',
  not_found: 'What the agent named isn’t there.',
  session_expired: 'The session had ended.',
  precondition_failed: 'What the agent acted on had changed, so it didn’t act.',
  out_of_bounds: 'The agent pointed outside the screen, so it didn’t act.',
  stale_observation: 'The screen had changed since the agent last looked, so it didn’t act.',
  target_unavailable: 'The target couldn’t be reached.',
  host_key_mismatch: 'The target’s host key isn’t the one Salsa knows, so Salsa didn’t connect.',
  auth_failed: 'The target refused the sign-in.',
  recording_behind: 'The session’s recording was behind, so Salsa held the action.',
  recording_invalid: 'The recording failed its check.',
  history_unavailable: 'Salsa can’t show that history.',
  rate_limited: 'The agent is over one of its limits, or too many of its actions wait for you.',
  busy: 'Salsa is busy starting other sessions.',
  store_away: 'Salsa’s database couldn’t be reached. Try again in a moment.',
  internal: 'Something went wrong inside Salsa.',
  invalid_client: 'Salsa didn’t know the app the agent named.',
  invalid_redirect_uri: 'Salsa didn’t know the address the agent named.',
  precondition_required: 'Salsa needed the version the agent changes, and it named none.',
  stale: 'What the agent changed had changed meanwhile.',
  exists: 'That name is taken already.',
  step_up_required: 'Salsa needed a person’s passkey for this, so the agent didn’t act.',
  observer_required: 'Salsa needed a person watching for this, so the agent didn’t act.',
};

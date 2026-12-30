// Step-up: an admin's risky change that the server refuses with 403
// `step_up_required` (the policy, the vault's secrets, who holds which role) asks the person for
// their passkey, through the shell's dialog (views/step-up.tsx), and is sent once more when they
// gave it. So does seeing someone else's screen (step-up for recordings and live monitoring):
// playing their recording, or joining their session to watch it. Every call through `api` is
// wrapped; calls that wait at once share one ask. Without the dialog, or when the person cancels,
// the call fails with the server's refusal, whose words say what to do, and whoever follows the
// declines (`onStepUpDeclined`: a recording's page) is told. A caller that asks by itself (Live's
// thumbnails, which are read every second and never open a dialog by themselves) calls the API
// unwrapped (api.ts's `apiUnasked`) and `askStepUp`.

import { ApiError } from '@salsa/api';

import { toldByName } from './api-by-name.ts';

/** What a step-up is asked for, which the dialog's words say: a risky change, playing someone
 * else's recording, watching their session, or seeing the live sessions' screens. */
export type StepUpFor = 'change' | 'recording' | 'watch' | 'screens';

/** The dialog's ask: true once the person stepped up, false when they didn't. */
type Asker = (what: StepUpFor) => Promise<boolean>;

let asker: Asker | null = null;
let asking: Promise<boolean> | null = null;
const declined = new Set<(what: StepUpFor) => void>();

/** The dialog registers its ask while it is mounted: the returned function unregisters it. */
export function onStepUp(ask: Asker): () => void {
  asker = ask;
  return () => {
    if (asker === ask) asker = null;
  };
}

/** Follows the asks the person didn't answer with their passkey, each with what it was for: the
 * returned function stops. */
export function onStepUpDeclined(listener: (what: StepUpFor) => void): () => void {
  declined.add(listener);
  return () => {
    declined.delete(listener);
  };
}

/** Asks the person for their passkey, for `what`: true once they stepped up. An ask made while
 * another waits shares its answer. */
export function askStepUp(what: StepUpFor): Promise<boolean> {
  if (asker === null) return Promise.resolve(false);
  asking ??= asker(what)
    .then((stepped) => {
      if (!stepped) for (const listener of declined) listener(what);
      return stepped;
    })
    .finally(() => {
      asking = null;
    });
  return asking;
}

/** Whether `e` is the server's step-up refusal. */
export function stepUpRequired(e: unknown): boolean {
  return e instanceof ApiError && e.status === 403 && e.code === 'step_up_required';
}

/** What a refused call of the API's `method` asks the step-up for. A method api-by-name.ts doesn't
 * hold is a change, whatever the app's build named it. */
function asksFor(method: string): StepUpFor {
  if (!toldByName(method)) return 'change';
  return method === 'launchCreate' ? 'watch' : 'recording';
}

/** `api` with each method's step-up refusal asked once, and the call sent again after it; `failed`
 * hears each failure its caller is then given. */
export function withStepUp<T extends object>(api: T, failed: (e: unknown) => void = () => {}): T {
  return new Proxy(api, {
    get(target, key, receiver) {
      const value: unknown = Reflect.get(target, key, receiver);
      if (typeof value !== 'function') return value;
      const method = value as (...args: unknown[]) => unknown;
      return (...args: unknown[]) => {
        const result = method.apply(target, args);
        if (!(result instanceof Promise)) return result;
        return result
          .catch(async (e: unknown) => {
            if (stepUpRequired(e) && (await askStepUp(asksFor(String(key))))) return method.apply(target, args);
            throw e;
          })
          .catch((e: unknown) => {
            failed(e);
            throw e;
          });
      };
    },
  });
}

// Who is signed in, as the views see it: the shell loads `me` once, and any call that
// finds the browser signed out tells it (api.ts's `onSignedOut`).

import type { Me } from '@salsa/api';
import { createContext } from 'preact';

export type UserState =
  | { readonly state: 'loading' }
  | { readonly state: 'ready'; readonly me: Me }
  | { readonly state: 'signed-out' }
  | { readonly state: 'error'; readonly message: string };

export interface UserContext {
  readonly user: UserState;
  /** Loads `me` again (the error state's Retry). */
  readonly reload: () => void;
  /** A call answered 401: the browser is signed out. */
  readonly signedOut: () => void;
}

export const User = createContext<UserContext>({ user: { state: 'loading' }, reload: () => {}, signedOut: () => {} });

/** Whether the browser is signed in by Guacamole's encrypted JSON: it opens
 * the connections its JSON lists, and has nothing of a person's (agents, a session shared, the
 * inbox, recordings, preferences), which the server refuses it. */
export function isJsonSignIn(user: UserState): boolean {
  return user.state === 'ready' && user.me.kind === 'guacamole_json';
}

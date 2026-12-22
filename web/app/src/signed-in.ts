// Whether this page's browser is signed in, for a session that waits to be resumed.
// A sign-out in another tab, or the sign-in's expiry,
// detaches this page's sessions on the server (close 4004): each one's resume then finds the
// browser signed out (`launch_create` 401), and its ticket source waits here rather than failing,
// the session kept on the server for a resume. Once the browser is signed in again, in this tab or
// another, the shell says so here, and each waiting resume launches again: the same person's goes
// on where it was; anyone else's is refused (`unknown_session`).
//
// The shell learns of a sign-in in another tab by a message on a BroadcastChannel, which every tab
// of the app posts as it finds itself signed in, and as its tab is shown again.

/** The channel's name, the app's tabs' own. */
const CHANNEL = 'salsa.sign-in';

let signedIn = true;
const waiting = new Set<() => void>();

/** The shell's word: the browser is signed in now (`true`), or found signed out. */
export function setSignedIn(now: boolean): void {
  signedIn = now;
  if (!now) return;
  const all = [...waiting];
  waiting.clear();
  for (const resolve of all) resolve();
}

/** Resolves once the browser is signed in again (after a `setSignedIn(false)`); rejects as
 * `signal` aborts, with its reason. */
export function whenSignedIn(signal: AbortSignal): Promise<void> {
  if (signedIn) return Promise.resolve();
  return new Promise((resolve, reject) => {
    const done = () => {
      signal.removeEventListener('abort', aborted);
      resolve();
    };
    const aborted = () => {
      waiting.delete(done);
      reject(signal.reason);
    };
    if (signal.aborted) {
      aborted();
      return;
    }
    waiting.add(done);
    signal.addEventListener('abort', aborted, { once: true });
  });
}

/** Tells the app's other tabs that this browser is signed in. */
export function announceSignedIn(): void {
  if (typeof BroadcastChannel !== 'function') return;
  const channel = new BroadcastChannel(CHANNEL);
  channel.postMessage('signed-in');
  channel.close();
}

/** Calls `heard` when another tab says the browser is signed in; returns what stops it. */
export function onSignedInElsewhere(heard: () => void): () => void {
  if (typeof BroadcastChannel !== 'function') return () => {};
  const channel = new BroadcastChannel(CHANNEL);
  channel.onmessage = (e: MessageEvent) => {
    if (e.data === 'signed-in') heard();
  };
  return () => channel.close();
}

/** What `watchSignIn` listens to: the page's document, or a stand-in in a test. */
export type Shown = Pick<EventTarget, 'addEventListener' | 'removeEventListener'> & { readonly visibilityState: DocumentVisibilityState };

/**
 * Looks again whether the browser is signed in (`look`) when another tab says it is, or as this tab
 * is shown again, but only while `signedOut()` holds at that moment. The shell installs it once, for
 * the page's life, and `signedOut` reads its state as it is now: a listener kept only while signed out
 * outlived the answer that made the page signed in again (its effect runs after a paint, a second
 * late in a hidden tab), and a message that came between read `me` again, which drew the sessions
 * anew, as new ones. Returns what stops it.
 */
export function watchSignIn(signedOut: () => boolean, look: () => void, doc: Shown = document): () => void {
  const maybe = () => {
    if (signedOut()) look();
  };
  const shown = () => {
    if (doc.visibilityState === 'visible') maybe();
  };
  doc.addEventListener('visibilitychange', shown);
  const stop = onSignedInElsewhere(maybe);
  return () => {
    doc.removeEventListener('visibilitychange', shown);
    stop();
  };
}

// This browser's notifications: the app's service worker (`/app/sw.js`, scope
// `/app/`) and its Web Push subscription, kept by the server (`push_subscription_create`), which
// sends the person's runs' news to it with the app's tab closed. The kinds that notify are the
// person's preferences' (`notify`), the same in every browser of theirs.
//
// - **On:** the browser's permission first (a person's click asks for it), then the worker, the
//   server's key (`push_subscription_list`'s `application_server_key`), the browser's subscription
//   with it, and the server's copy. A subscription made with another key (the server's push key
//   was made again) is replaced. The worker's URL is a TrustedScriptURL from the page's `salsa`
//   policy (the CSP's `require-trusted-types-for 'script'`).
// - **Off:** the server forgets the subscription (its id is `ps-` and the first 24 hex digits of
//   the SHA-256 of its endpoint), then the browser's is ended.
// - **A sign-out** turns this browser off too (`offAtSignOut`): the person's runs' news isn't for
//   whoever uses the browser next.
// - **Another person's**: a session can end without a sign-out (it
//   expired, its cookie was cleared, an admin turned its person off), and the browser's
//   subscription with it. Once the app has read `me`, a subscription the server doesn't list as the
//   caller's ends in the browser (`endOthers`): its push service then refuses the server's next
//   message to it, and the server forgets its row. The browser is `on` only for a subscription the
//   server lists as the caller's.

import { api, isCode } from './api.ts';

/** Where this browser stands: `install` is an iPhone's or iPad's Safari, which offers Push only to
 * a web app added to the Home Screen. */
export type Standing = 'unsupported' | 'install' | 'blocked' | 'off' | 'on';

const SCOPE = '/app/';
const WORKER = '/app/sw.js';

/** Whether this browser can be notified: a secure page with service workers, Push and
 * Notifications. */
export function notifySupported(): boolean {
  return window.isSecureContext && 'serviceWorker' in navigator && 'PushManager' in window && 'Notification' in window;
}

/** Whether this is Safari on an iPhone or iPad, outside the Home Screen: only Apple's browsers have
 * `navigator.standalone`, and it is false in a browser's tab and true in a Home Screen app. */
export function outsideHomeScreen(nav: object = navigator): boolean {
  return 'standalone' in nav && nav.standalone === false;
}

async function registration(): Promise<ServiceWorkerRegistration | undefined> {
  return navigator.serviceWorker.getRegistration(SCOPE);
}

// What changes the browser's subscription (turning it on or off, ending another person's) runs one
// at a time: an `endOthers` that read the server's list before a `turnOn` posted would otherwise end
// the subscription the person had just turned on.
let queue: Promise<unknown> = Promise.resolve();

function serial<T>(work: () => Promise<T>): Promise<T> {
  const done = queue.then(work, work);
  queue = done.catch(() => {});
  return done;
}

type Page = { readonly items: readonly { readonly id: string }[]; readonly next_cursor: string | null };

/** The ids of the caller's subscriptions at the server, every page of `list`'s. */
export async function listedIds(list: (query: { limit: number; cursor?: string }) => Promise<Page>): Promise<Set<string>> {
  const ids = new Set<string>();
  let cursor: string | null = null;
  do {
    const page: Page = await list(cursor === null ? { limit: 200 } : { limit: 200, cursor });
    for (const item of page.items) ids.add(item.id);
    cursor = page.next_cursor;
  } while (cursor !== null);
  return ids;
}

/** The ids of the caller's subscriptions at this server. */
function serverIds(): Promise<Set<string>> {
  return listedIds((query) => api.pushSubscriptionList(query));
}

/** Ends `sub` in this browser unless `ids` (the server's list of the caller's) has it: whether it
 * ended. */
export async function endUnlisted(sub: Pick<PushSubscription, 'endpoint' | 'unsubscribe'>, ids: () => Promise<Set<string>>): Promise<boolean> {
  if ((await ids()).has(await subscriptionId(sub.endpoint))) return false;
  await sub.unsubscribe();
  return true;
}

/** This browser's standing: on only when it has a subscription that the server lists as the
 * caller's, and the permission. */
export async function standing(): Promise<Standing> {
  if (!notifySupported()) return window.isSecureContext && outsideHomeScreen() ? 'install' : 'unsupported';
  if (Notification.permission === 'denied') return 'blocked';
  const reg = await registration();
  const sub = await reg?.pushManager.getSubscription();
  return sub && Notification.permission === 'granted' && (await serverIds()).has(await subscriptionId(sub.endpoint)) ? 'on' : 'off';
}

/** Once the app has read `me`: this browser's subscription, if the server doesn't list it as the
 * caller's (another person's, whose session ended without a sign-out), ends here. Only a browser
 * with a subscription asks the server. Never throws. */
export function endOthers(): Promise<void> {
  return serial(async () => {
    if (!notifySupported()) return;
    const sub = await (await registration())?.pushManager.getSubscription();
    if (sub) await endUnlisted(sub, serverIds);
  }).catch(() => {
    // A list that failed (offline, signed out): the next `me` asks again.
  });
}

function bytes(base64url: string): Uint8Array<ArrayBuffer> {
  const text = atob(base64url.replace(/-/g, '+').replace(/_/g, '/'));
  const out = new Uint8Array(new ArrayBuffer(text.length));
  for (let i = 0; i < text.length; i++) out[i] = text.charCodeAt(i);
  return out;
}

function base64url(buffer: ArrayBuffer | null): string {
  if (buffer === null) return '';
  let text = '';
  for (const b of new Uint8Array(buffer)) text += String.fromCharCode(b);
  return btoa(text).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
}

/** A subscription's id at the server: `ps-` and the first 24 hex digits of its endpoint's
 * SHA-256. */
export async function subscriptionId(endpoint: string): Promise<string> {
  const digest = new Uint8Array(await crypto.subtle.digest('SHA-256', new TextEncoder().encode(endpoint)));
  return `ps-${Array.from(digest.slice(0, 12), (b) => b.toString(16).padStart(2, '0')).join('')}`;
}

function sameKey(sub: PushSubscription, key: Uint8Array): boolean {
  const had = sub.options.applicationServerKey;
  if (had === null) return false;
  const a = new Uint8Array(had);
  return a.length === key.length && a.every((b, i) => b === key[i]);
}

/** Turns this browser's notifications on: its standing after, `blocked` if the person refused
 * the permission. Throws the API's or the browser's error. */
export function turnOn(): Promise<Standing> {
  return serial(subscribe);
}

async function subscribe(): Promise<Standing> {
  const permission = await Notification.requestPermission();
  if (permission === 'denied') return 'blocked';
  if (permission !== 'granted') return 'off';
  // The page's CSP requires Trusted Types for script URLs: the `salsa` policy vouches for this one.
  // The client is loaded here, on the click: the same module the elements use, so one policy.
  const { exactScriptUrl } = await import('@salsa/client');
  await navigator.serviceWorker.register(exactScriptUrl(WORKER), { scope: SCOPE });
  const reg = await navigator.serviceWorker.ready;
  const key = bytes((await api.pushSubscriptionList({ limit: 1 })).application_server_key);
  let sub = await reg.pushManager.getSubscription();
  if (sub && !sameKey(sub, key)) {
    await sub.unsubscribe();
    sub = null;
  }
  sub ??= await reg.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: key });
  await api.pushSubscriptionCreate({
    endpoint: sub.endpoint,
    keys: { p256dh: base64url(sub.getKey('p256dh')), auth: base64url(sub.getKey('auth')) },
  });
  return 'on';
}

/** Turns this browser's notifications off: the server forgets it (one it had forgotten already
 * is no error), then the browser's subscription ends. */
export async function turnOff(): Promise<Standing> {
  await serial(async () => {
    const sub = await (await registration())?.pushManager.getSubscription();
    if (!sub) return;
    try {
      await api.pushSubscriptionDelete(await subscriptionId(sub.endpoint), { ifMatch: '*' });
    } catch (e) {
      if (!isCode(e, 404)) throw e;
    }
    await sub.unsubscribe();
  });
  return standing();
}

/** Ends `sub` at the server (`remove`, by its id) and then in this browser, whatever the server
 * answered: with the browser's ended, its push service refuses the server's next message, and the
 * server forgets the subscription then. */
export async function forget(sub: Pick<PushSubscription, 'endpoint' | 'unsubscribe'>, remove: (id: string) => Promise<unknown>): Promise<void> {
  try {
    await remove(await subscriptionId(sub.endpoint));
  } catch {
    // Ending the browser's is what stops the messages.
  }
  await sub.unsubscribe();
}

/** Before a sign-out, while the session can still tell the server: this browser's notifications
 * end with it. Never throws: the sign-out goes on whatever happened here. */
export async function offAtSignOut(): Promise<void> {
  try {
    if (!notifySupported()) return;
    const sub = await (await registration())?.pushManager.getSubscription();
    if (sub) await forget(sub, (id) => api.pushSubscriptionDelete(id, { ifMatch: '*' }));
  } catch {
    // A browser that can't say: nothing to end.
  }
}

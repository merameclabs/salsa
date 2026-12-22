// Salsa's service worker: the person's runs' news, as notifications, with the
// app's tab closed. The server sends a Web Push message (encrypted for this browser) when a run of
// theirs needs them or ends: `{kind, title, body, url, tag}`, where `url` is a path in the app (the
// confirmation, or the run beside its target) and `tag` the run's id, so that a run's newer news
// replaces its older. Clicking the notification opens `url` on this origin. It handles nothing
// else: no fetch, no cache.

self.addEventListener('install', () => {
  self.skipWaiting();
});

self.addEventListener('activate', (event) => {
  event.waitUntil(self.clients.claim());
});

/** The message's note, or null for one that isn't Salsa's. */
function noteOf(data) {
  try {
    const note = data?.json();
    if (typeof note?.title !== 'string' || typeof note.body !== 'string') return null;
    return note;
  } catch {
    return null;
  }
}

/** A path in the app, or the app's home for anything else. */
function appPath(url) {
  return typeof url === 'string' && url.startsWith('/app/') && !url.startsWith('/app//') ? url : '/app/';
}

self.addEventListener('push', (event) => {
  const note = noteOf(event.data);
  if (note === null) return;
  const tag = typeof note.tag === 'string' ? note.tag : undefined;
  event.waitUntil(
    self.registration.showNotification(note.title, {
      body: note.body,
      tag,
      renotify: tag !== undefined,
      requireInteraction: note.kind !== 'ended',
      data: { url: appPath(note.url), kind: note.kind },
    }),
  );
});

self.addEventListener('notificationclick', (event) => {
  event.notification.close();
  const url = new URL(appPath(event.notification.data?.url), self.location.origin).href;
  event.waitUntil(self.clients.openWindow(url));
});

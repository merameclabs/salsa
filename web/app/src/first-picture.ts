// When a page that opened straight on a session prepares for its next one.
//
// From home the app prepares for a session while the page is idle: a terminal's and a desktop's
// workers started, and the WebAssembly of both compiled (workspace.tsx, `prepare`), so that an
// open waits for none of it. A page that loads on a session's own address is already opening
// one, of one kind: preparing then would fetch the other kind's workers and WebAssembly beside
// what this session needs for its first picture, on the same link. So such a page prepares
// `SETTLE_MS` after that session has shown its first picture (the element's `salsa-ready`, which
// bubbles), or `PREPARE_AFTER_MS` on when none came (the open failed, or waits on a person). The
// moment after the first picture is the session's too: a desktop's first frame is often its
// host's blank screen, and the desktop itself is still on its way.

/** How long a page that loaded on a session waits for its first picture before it prepares all
 * the same. */
export const PREPARE_AFTER_MS = 15_000;

/** How long after the first picture the page prepares: the session's picture has settled. */
export const SETTLE_MS = 2000;

/** The parts of the page and its clock this uses, so that a test can stand in for them. */
export interface PictureWatch {
  listen(heard: () => void): () => void;
  setTimeout(run: () => void, ms: number): unknown;
  clearTimeout(timer: unknown): void;
}

/** The page's own: `salsa-ready` at the document, from any session element. */
export const PAGE: PictureWatch = {
  listen: (heard) => {
    document.addEventListener('salsa-ready', heard, true);
    return () => document.removeEventListener('salsa-ready', heard, true);
  },
  setTimeout: (run, ms) => setTimeout(run, ms),
  clearTimeout: (timer) => clearTimeout(timer as ReturnType<typeof setTimeout>),
};

/** Runs `work` once: `SETTLE_MS` after the first session's first picture, or `PREPARE_AFTER_MS`
 * on with none. Returns a way to give it up. */
export function afterFirstPicture(work: () => void, watch: PictureWatch = PAGE): () => void {
  let done = false;
  let timer: unknown;
  const stop = () => {
    done = true;
    unlisten();
    watch.clearTimeout(timer);
  };
  const run = () => {
    if (done) return;
    stop();
    work();
  };
  const unlisten = watch.listen(() => {
    if (done) return;
    unlisten();
    watch.clearTimeout(timer);
    timer = watch.setTimeout(run, SETTLE_MS);
  });
  timer = watch.setTimeout(run, PREPARE_AFTER_MS);
  return stop;
}

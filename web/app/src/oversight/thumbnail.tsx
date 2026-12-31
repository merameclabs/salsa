// A live session's thumbnail: a desktop's newest still, or a terminal's
// screen as text (what is written on it: the blank rows under its last line and the blanks after
// each line's end are left out, so that a screen with a few lines on it shows them at a size to
// read, not as a speck in a corner), read again every second while its card or row is on screen,
// with how old it is once it is stale (STALE_MS; a fresh one says nothing: "Now" under every
// picture told no one anything).
// The server asks a desktop for stills while its thumbnail is read, at most two a second, so a
// changing desktop's is at most about a second old. A session with no screen (an agent's shell
// session) or no picture yet says so. A thumbnail scrolled away is read no more, and keeps what it
// last showed (a page of 200 sessions with a dozen on screen asks for a dozen
// a second, not 200), so the server stops asking its desktop for stills 5 s later.
// Someone else's screen shows after the person's passkey (step-up for recordings and live
// monitoring): a read the server refuses for it opens no dialog (it is read every second); its
// frame says it needs the passkey, and the page is told (`onLocked`), which asks for it once for
// them all (live.tsx). It is read no more until the person gave it (`confirmed` counts those).

import type { LiveSession } from '@salsa/api';
import { useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks';

import { apiUnasked, notFound } from '../api.ts';
import { t } from '../messages/index.ts';
import { stepUpRequired } from '../step-up.ts';

/** How often a row's thumbnail is read again. */
export const THUMB_POLL_MS = 1000;

/** The response header that says how old a thumbnail is, in milliseconds. */
const AGE = 'Salsa-Age-Ms';

type Shown =
  | { readonly state: 'loading' }
  | { readonly state: 'none' }
  /** Someone else's screen, which the server shows after the person's passkey. */
  | { readonly state: 'locked' }
  | { readonly state: 'image'; readonly url: string; readonly age: number }
  | { readonly state: 'text'; readonly text: string; readonly age: number };

/** How old a picture is before its thumbnail says so: one read again every second, of a desktop
 * asked for stills twice a second, is younger unless something is behind. A fresh one says nothing. */
export const STALE_MS = 2000;

/** How old a stale thumbnail is, in words. */
export function ageText(ms: number): string {
  return t('live.thumb.age', { count: Math.floor(ms / 1000) });
}

/** The most a terminal's text is grown: a screen with a line or two on it is drawn at a size to
 * read (its 10 px at 1.3), not as wide as the frame. */
const TEXT_MOST_ZOOM = 1.3;

/** What is written on a terminal's screen: its rows without the blanks after their ends, and
 * without the blank rows under the last one written. */
function written(text: string): string {
  const rows = text.split('\n').map((row) => row.trimEnd());
  while (rows.length > 0 && rows.at(-1) === '') rows.pop();
  return rows.join('\n');
}

/**
 * A terminal's screen as text, the whole of what is written on it (every row, the widest line)
 * scaled to fit the frame: its size is measured as laid out at its own size, and a zoom shrinks it
 * (or grows it, a small screen, up to TEXT_MOST_ZOOM) to the frame's width or height, whichever is
 * reached first. A zoom, not a
 * transform: a transform draws it small but lays it out at its whole width, which the frame then
 * holds hidden, past its edge (the Live page's frames "clipped" a long line by
 * hundreds of px, and a find in the page could scroll a frame sideways).
 */
function ScreenText({ text, label }: { readonly text: string; readonly label: string }) {
  const box = useRef<HTMLDivElement>(null);
  const pre = useRef<HTMLPreElement>(null);
  const [scale, setScale] = useState(1);
  useLayoutEffect(() => {
    const fit = () => {
      const b = box.current;
      const p = pre.current;
      if (b === null || p === null) return;
      // Measured at its own size: a zoomed text's rows round to other heights.
      const zoom = p.style.zoom;
      p.style.zoom = '1';
      const width = p.offsetWidth;
      const height = p.offsetHeight;
      p.style.zoom = zoom;
      if (width === 0 || height === 0) return;
      setScale(Math.min(TEXT_MOST_ZOOM, b.clientWidth / width, b.clientHeight / height));
    };
    fit();
    // The monospace font may arrive after the first measure, with other widths.
    let alive = true;
    void document.fonts?.ready.then(() => alive && fit());
    // A card's frame takes its width from the grid's: fitted again as that changes.
    // Watched on the frame, whose size the text never changes (its overflow is hidden).
    const watch = new ResizeObserver(fit);
    if (box.current !== null) watch.observe(box.current);
    return () => {
      alive = false;
      watch.disconnect();
    };
  }, [text]);
  return (
    <div ref={box} role="img" aria-label={label} class="live-thumb-text">
      <pre ref={pre} data-testid="app-live-thumb-text" style={{ zoom: String(scale) }}>
        {text}
      </pre>
    </div>
  );
}

/** Whether `el` is on screen (any part of it in the viewport), followed as it scrolls. */
function useOnScreen(el: { readonly current: Element | null }): boolean {
  const [on, setOn] = useState(false);
  useEffect(() => {
    const watch = new IntersectionObserver((seen) => seen.forEach((e) => setOn(e.isIntersecting)));
    if (el.current !== null) watch.observe(el.current);
    return () => watch.disconnect();
  }, []);
  return on;
}

export function Thumbnail({ session, confirmed, onLocked }: {
  readonly session: LiveSession;
  /** How many times the person has confirmed it's them on this page: a thumbnail that waited reads again. */
  readonly confirmed: number;
  readonly onLocked: (locked: boolean) => void;
}) {
  const [shown, setShown] = useState<Shown>({ state: 'loading' });
  const frame = useRef<HTMLElement>(null);
  const onScreen = useOnScreen(frame);
  // The picture's object URL, kept from one time on screen to the next.
  const url = useRef<string | null>(null);
  useEffect(
    () => () => {
      if (url.current !== null) URL.revokeObjectURL(url.current);
    },
    [],
  );

  // Whether it waits for the person's passkey, told to the page as it changes, and as it goes.
  const locked = useRef(false);
  const lock = (on: boolean) => {
    if (locked.current === on) return;
    locked.current = on;
    onLocked(on);
  };
  useEffect(() => () => lock(false), []);

  useEffect(() => {
    if (!onScreen) return undefined;
    let alive = true;
    let timer: ReturnType<typeof setTimeout> | null = null;
    const next = () => {
      if (alive) timer = setTimeout(read, THUMB_POLL_MS);
    };
    // Every outcome reads again, a body that fails mid-read too; but one that waits for the
    // person's passkey, which is read again when they gave it.
    const read = async () => {
      try {
        const response = await apiUnasked.liveSessionThumbnail(session.id);
        if (!alive) return;
        lock(false);
        const age = Number(response.headers.get(AGE) ?? '0');
        if ((response.headers.get('Content-Type') ?? '').startsWith('image/')) {
          const blob = await response.blob();
          if (!alive) return;
          const old = url.current;
          const made = URL.createObjectURL(blob);
          url.current = made;
          setShown({ state: 'image', url: made, age });
          if (old !== null) URL.revokeObjectURL(old);
        } else {
          const text = await response.text();
          if (!alive) return;
          setShown({ state: 'text', text, age });
        }
      } catch (e) {
        if (!alive) return;
        // No screen, or none yet: said, and asked again. Any other failure keeps what is shown.
        if (notFound(e)) setShown({ state: 'none' });
        else if (stepUpRequired(e)) {
          setShown({ state: 'locked' });
          lock(true);
          return;
        }
      }
      next();
    };
    void read();
    return () => {
      alive = false;
      if (timer !== null) clearTimeout(timer);
    };
  }, [session.id, onScreen, confirmed]);

  const words = { who: session.who, target: session.target };
  return (
    <figure
      ref={frame}
      class="live-thumb"
      data-testid="app-live-thumb"
      data-state={shown.state}
      data-on-screen={onScreen ? 'true' : 'false'}
      data-age-ms={shown.state === 'image' || shown.state === 'text' ? shown.age : undefined}
    >
      {shown.state === 'image' && <img src={shown.url} alt={t('live.thumb.desktop', words)} data-testid="app-live-thumb-image" />}
      {shown.state === 'text' && (
        <ScreenText text={written(shown.text)} label={t('live.thumb.terminal', words)} />
      )}
      {shown.state === 'none' && <span class="live-thumb-none">{t('live.thumb.none')}</span>}
      {shown.state === 'locked' && (
        <span class="live-thumb-none" data-testid="app-live-thumb-locked">
          {t('live.thumb.locked')}
        </span>
      )}
      {/* Its frame before its first picture, of the picture's size: a card far down, never yet on
          screen, is as tall as when it is, so that the cards below don't move as it fills. */}
      {shown.state === 'loading' && <span class="live-thumb-wait" aria-hidden="true" />}
      {(shown.state === 'image' || shown.state === 'text') && shown.age >= STALE_MS && (
        <figcaption data-testid="app-live-thumb-age">
          {ageText(shown.age)}
        </figcaption>
      )}
    </figure>
  );
}

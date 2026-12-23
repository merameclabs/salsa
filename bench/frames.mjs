// What the benchmark reads in the browser's pictures: pure functions over decoded frames ({width,
// height, data: RGBA}), so that frames.test.mjs tests them with pictures it draws itself. A frame
// is the compositor's picture of the whole page, as Chrome's DevTools screencast gives it, with
// its time in ms; a region is a rectangle of page pixels: the product's session (Salsa's
// <salsa-terminal> or <salsa-desktop>, Guacamole's display).
//
// Both products are read the same way. Nothing here knows which product drew the picture.

/** Two pixels differ when a channel differs by more than this (JPEG's noise stays well under it). */
export const TOLERANCE = 48;
/** Every STEP-th pixel of every STEP-th row is read: a glyph is still several samples. */
export const STEP = 2;

/** The sample points of a region, clipped to the picture: offsets into `data`. */
export function samples(img, region, step = STEP) {
  const x0 = Math.max(0, Math.floor(region.x));
  const y0 = Math.max(0, Math.floor(region.y));
  const x1 = Math.min(img.width, Math.floor(region.x + region.width));
  const y1 = Math.min(img.height, Math.floor(region.y + region.height));
  const out = [];
  for (let y = y0; y < y1; y += step) for (let x = x0; x < x1; x += step) out.push((y * img.width + x) * 4);
  return out;
}

export function same(a, b, i, tol = TOLERANCE) {
  return (
    Math.abs(a.data[i] - b.data[i]) <= tol &&
    Math.abs(a.data[i + 1] - b.data[i + 1]) <= tol &&
    Math.abs(a.data[i + 2] - b.data[i + 2]) <= tol
  );
}

/** The share (0 to 1) of the points at which `a` and `b` differ. */
export function changed(a, b, points) {
  if (points.length === 0) return 0;
  let n = 0;
  for (const i of points) if (!same(a, b, i)) n++;
  return n / points.length;
}

/** The share of `points` at which `img` shows what `target` shows (1 when there are none). */
export function matching(img, target, points) {
  if (points.length === 0) return 1;
  let n = 0;
  for (const i of points) if (same(img, target, i)) n++;
  return n / points.length;
}

/** The commonest colour at the points (each channel to 5 bits): a terminal's or a desktop's
 * background. */
export function dominant(img, points) {
  const counts = new Map();
  let best = 0;
  let bestKey = 0;
  for (const i of points) {
    const k = ((img.data[i] >> 3) << 10) | ((img.data[i + 1] >> 3) << 5) | (img.data[i + 2] >> 3);
    const c = (counts.get(k) ?? 0) + 1;
    counts.set(k, c);
    if (c > best) {
      best = c;
      bestKey = k;
    }
  }
  return [((bestKey >> 10) & 31) * 8 + 4, ((bestKey >> 5) & 31) * 8 + 4, (bestKey & 31) * 8 + 4];
}

/** The points at which `img` shows something other than its background: what a first picture
 * must show. All the points when nearly none are (a blank screen). */
export function content(img, points, min = 20) {
  const bg = dominant(img, points);
  const out = points.filter(
    (i) =>
      Math.abs(img.data[i] - bg[0]) > TOLERANCE ||
      Math.abs(img.data[i + 1] - bg[1]) > TOLERANCE ||
      Math.abs(img.data[i + 2] - bg[2]) > TOLERANCE,
  );
  return out.length >= min ? out : points;
}

/** A first picture is a frame that shows this share of what the session settles to. */
export const FIRST_PICTURE_SHARE = 0.9;
/** A key's picture is a frame that shows this share of what the key changed. */
export const KEY_SHARE = 0.5;

/**
 * The time from `t0` to the first frame that shows FIRST_PICTURE_SHARE of the settled picture's
 * content in the region: the time to a first picture. `frames` are {t, ...} in time order, the
 * last one the settled picture; `decode(frame)` gives its pixels. Null when none does.
 */
export function firstPicture(frames, t0, region, decode) {
  if (frames.length === 0) return null;
  const settled = decode(frames[frames.length - 1]);
  const points = content(settled, samples(settled, region));
  for (const f of frames) {
    if (f.t < t0) continue;
    if (matching(decode(f), settled, points) >= FIRST_PICTURE_SHARE) return f.t - t0;
  }
  return null;
}

/**
 * The time from a key at `t0` to the first frame that shows KEY_SHARE of what the key changed in
 * the region: the frame before `t0` against the last frame (the picture once it settled). Null
 * when nothing changed (the key was lost) or no frame shows it.
 */
export function keyLatency(frames, t0, region, decode) {
  let before = null;
  for (const f of frames) if (f.t < t0) before = f;
  const after = frames[frames.length - 1];
  if (before === null || after === before) return null;
  const b = decode(before);
  const s = decode(after);
  const points = samples(s, region).filter((i) => !same(b, s, i));
  if (points.length === 0) return null;
  for (const f of frames) {
    if (f.t < t0) continue;
    if (matching(decode(f), s, points) >= KEY_SHARE) return f.t - t0;
  }
  return null;
}

/**
 * What a region shows, for telling a real picture from an empty one: `content`, the share of its
 * points that aren't its background (its commonest colour), and `colours`, how many colours it
 * has (each channel to 3 bits).
 */
export function pictureStats(img, region) {
  const points = samples(img, region);
  if (points.length === 0) return { points: 0, content: 0, colours: 0 };
  const bg = dominant(img, points);
  const seen = new Set();
  let n = 0;
  for (const i of points) {
    const r = img.data[i];
    const g = img.data[i + 1];
    const b = img.data[i + 2];
    seen.add(((r >> 5) << 6) | ((g >> 5) << 3) | (b >> 5));
    if (Math.abs(r - bg[0]) > TOLERANCE || Math.abs(g - bg[1]) > TOLERANCE || Math.abs(b - bg[2]) > TOLERANCE) n++;
  }
  return { points: points.length, content: n / points.length, colours: seen.size };
}

/** What a real picture is, by protocol: a terminal with its prompt drawn (a few glyphs on its
 * background), or a desktop (a wallpaper, a panel and a window: many colours, much that isn't the
 * background). An empty or one-colour region is neither. */
export const REAL_PICTURE = {
  ssh: { points: 12, content: 0, colours: 2 },
  vnc: { points: 0, content: 0.05, colours: 12 },
  rdp: { points: 0, content: 0.05, colours: 12 },
};

/** Whether `stats` (pictureStats's) is a real picture of `protocol`'s kind. */
export function realPicture(stats, protocol) {
  const want = REAL_PICTURE[protocol];
  return (
    stats.points > 0 &&
    stats.content * stats.points >= want.points &&
    stats.content >= want.content &&
    stats.colours >= want.colours
  );
}

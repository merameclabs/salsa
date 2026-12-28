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

// --- A line typed without a pause (video.mjs) --------------------------------------------------------

/**
 * How far right the typed line reaches in a picture: the rightmost column of `region` at which
 * `img` differs from `before` (the picture before the first key), or null when nothing does.
 * Every pixel of the region's rows is read: a glyph's last stroke can be one column.
 */
export function typedEdge(img, before, region) {
  const x0 = Math.max(0, Math.floor(region.x));
  const y0 = Math.max(0, Math.floor(region.y));
  const x1 = Math.min(img.width, Math.floor(region.x + region.width));
  const y1 = Math.min(img.height, Math.floor(region.y + region.height));
  for (let x = x1 - 1; x >= x0; x--) {
    for (let y = y0; y < y1; y++) if (!same(img, before, (y * img.width + x) * 4)) return x;
  }
  return null;
}

/**
 * How long each key of a line typed without a pause took to show: `edges` are {t, x} in time
 * order (`typedEdge` of each frame, recorded until the whole line showed), `keys` the times the
 * keys were sent. A terminal's characters are one width, so the line is as many characters
 * short of whole as its edge is cell widths left of the furthest it ever reached; the cell's
 * width is the median step of the edge. Counting back from the whole line, a cursor of any
 * shape counts the same, and one that is gone once the typing has stopped (it blinks, or the
 * product hides it) is not missed. A key's time is that of the first frame that shows it and
 * every key before it, less the key's own; null for a key no frame shows.
 */
export function typedLatencies(edges, keys) {
  const seen = edges.filter((e) => e.x !== null);
  if (seen.length === 0) return keys.map(() => null);
  const steps = [];
  let reach = seen[0].x;
  for (const e of seen) {
    if (e.x > reach + 2) steps.push(e.x - reach);
    reach = Math.max(reach, e.x);
  }
  const end = reach;
  steps.sort((a, b) => a - b);
  const cell = steps.length ? steps[steps.length >> 1] : end + 1;
  let shown = 0;
  const first = keys.map(() => null);
  for (const e of seen) {
    const n = Math.min(keys.length, Math.max(0, keys.length - Math.round((end - e.x) / cell)));
    for (; shown < n; shown++) first[shown] = e.t;
  }
  return keys.map((t, i) => (first[i] === null ? null : Math.max(0, first[i] - t)));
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

// --- The motion scene's frames (motion.py) ------------------------------------------------------------

/** The strip at the top of the motion scene's window: 20 blocks of 24 remote pixels, 40 tall. */
export const CODE = { bits: 20, block: 24, strip: 40 };

/**
 * The time a motion-scene frame says it was made (ms modulo 65 536), read from a picture in
 * which the scene's window is at (x0, y0), `scale` picture pixels to a remote pixel. Null when
 * the strip isn't there or its check fails (a picture caught between two frames).
 */
export function readCode(img, x0, y0, scale = 1) {
  let value = 0;
  let check = 0;
  for (let i = 0; i < CODE.bits; i++) {
    let sum = 0;
    let n = 0;
    // Five points around the block's middle.
    for (const [dx, dy] of [[0, 0], [-4, -6], [4, -6], [-4, 6], [4, 6]]) {
      const x = Math.round((x0 + (i + 0.5) * CODE.block + dx) * scale);
      const y = Math.round((y0 + CODE.strip / 2 + dy) * scale);
      if (x < 0 || y < 0 || x >= img.width || y >= img.height) return null;
      const p = (y * img.width + x) * 4;
      sum += img.data[p] + img.data[p + 1] + img.data[p + 2];
      n += 3;
    }
    const mean = sum / n;
    // A block is black or white; a grey one is no strip.
    if (mean > 80 && mean < 175) return null;
    const bit = mean >= 175 ? 1 : 0;
    if (i < 16) value = (value << 1) | bit;
    else check = (check << 1) | bit;
  }
  const want = ((value >> 12) + (value >> 8) + (value >> 4) + value + 5) & 0xf;
  return check === want ? value : null;
}

/** How old a frame was when it was seen at `t` (ms, a wall clock): `t` less the frame's code,
 * modulo 65 536, between −5 s and 60 s. */
export function codeAge(t, code) {
  const d = (((Math.round(t) % 65536) - code) % 65536 + 65536) % 65536;
  return d > 60536 ? d - 65536 : d;
}

/**
 * What a watcher saw of the motion scene between `t0` and `t1`: `fps`, the distinct frames a
 * second; `freeze_ms`, the longest time with no new frame; `lag_ms`, the median age of a frame
 * when it first showed. `readings` are {t, code} in time order, code null where none was read.
 */
export function motionStats(readings, t0, t1) {
  const firsts = [];
  let last = null;
  for (const r of readings) {
    if (r.code === null || r.t < t0 || r.t > t1) continue;
    if (r.code !== last) firsts.push(r);
    last = r.code;
  }
  const seconds = (t1 - t0) / 1000;
  if (firsts.length === 0) return { fps: 0, freeze_ms: t1 - t0, lag_ms: null, frames: 0 };
  let freeze = Math.max(firsts[0].t - t0, t1 - firsts[firsts.length - 1].t);
  for (let i = 1; i < firsts.length; i++) freeze = Math.max(freeze, firsts[i].t - firsts[i - 1].t);
  const ages = firsts.map((r) => codeAge(r.t, r.code)).sort((a, b) => a - b);
  return { fps: firsts.length / seconds, freeze_ms: freeze, lag_ms: ages[ages.length >> 1], frames: firsts.length };
}

// --- A picture against the target's own ---------------------------------------------------------------

/** The byte offset of pixel (x, y) and the bytes a pixel takes: RGBA pictures, or RGB ones
 * (`channels: 3`, the target's framebuffer). */
const at = (img, x, y) => (y * img.width + x) * (img.channels ?? 4);

/** PSNR in dB over R, G and B of two pictures of one size; 99 when they are the same. */
export function psnr(a, b) {
  if (a.width !== b.width || a.height !== b.height) throw new Error(`pictures of ${a.width}×${a.height} and ${b.width}×${b.height}`);
  const sa = a.channels ?? 4;
  const sb = b.channels ?? 4;
  let sum = 0;
  const n = a.width * a.height;
  for (let i = 0, pa = 0, pb = 0; i < n; i++, pa += sa, pb += sb) {
    const r = a.data[pa] - b.data[pb];
    const g = a.data[pa + 1] - b.data[pb + 1];
    const bl = a.data[pa + 2] - b.data[pb + 2];
    sum += r * r + g * g + bl * bl;
  }
  if (sum === 0) return 99;
  return Math.min(99, 10 * Math.log10((255 * 255) / (sum / (n * 3))));
}

/**
 * How close picture `a` is to `b`: `psnr_db`; `exact_pct`, the share of pixels whose R, G and B
 * are all the same; and `ssim`, the mean structural similarity of their luma over 8 × 8 windows.
 */
export function compare(a, b) {
  const sa = a.channels ?? 4;
  const sb = b.channels ?? 4;
  const n = a.width * a.height;
  let exact = 0;
  for (let i = 0, pa = 0, pb = 0; i < n; i++, pa += sa, pb += sb) {
    if (a.data[pa] === b.data[pb] && a.data[pa + 1] === b.data[pb + 1] && a.data[pa + 2] === b.data[pb + 2]) exact++;
  }
  const luma = (img, p) => 0.299 * img.data[p] + 0.587 * img.data[p + 1] + 0.114 * img.data[p + 2];
  const C1 = (0.01 * 255) ** 2;
  const C2 = (0.03 * 255) ** 2;
  let total = 0;
  let windows = 0;
  for (let y = 0; y + 8 <= a.height; y += 8) {
    for (let x = 0; x + 8 <= a.width; x += 8) {
      let ma = 0, mb = 0, va = 0, vb = 0, cov = 0;
      for (let dy = 0; dy < 8; dy++) {
        for (let dx = 0; dx < 8; dx++) {
          const la = luma(a, at(a, x + dx, y + dy));
          const lb = luma(b, at(b, x + dx, y + dy));
          ma += la; mb += lb; va += la * la; vb += lb * lb; cov += la * lb;
        }
      }
      ma /= 64; mb /= 64;
      va = va / 64 - ma * ma; vb = vb / 64 - mb * mb; cov = cov / 64 - ma * mb;
      total += ((2 * ma * mb + C1) * (2 * cov + C2)) / ((ma * ma + mb * mb + C1) * (va + vb + C2));
      windows++;
    }
  }
  return { psnr_db: psnr(a, b), exact_pct: (exact / n) * 100, ssim: windows ? total / windows : 1 };
}

/**
 * The time from `t0` until a picture stayed sharp: the first of `series` ({t, psnr}, in time
 * order) from which every later one is within `margin` dB of the last, the settled one.
 */
export function sharpAt(series, t0, margin = 0.5) {
  if (series.length === 0) return null;
  const settled = series[series.length - 1].psnr;
  let i = series.length - 1;
  while (i > 0 && series[i - 1].psnr >= settled - margin) i--;
  return Math.max(0, series[i].t - t0);
}

/**
 * The time from `t0` until a picture was at `db` or over and stayed so: the first of `series`
 * ({t, psnr}, in time order) from which every one, the last too, is. Null when the last isn't
 * (it never was, or didn't stay), or there is none.
 */
export function sharpFrom(series, t0, db) {
  let i = series.length;
  while (i > 0 && series[i - 1].psnr >= db) i--;
  return i < series.length ? Math.max(0, series[i].t - t0) : null;
}

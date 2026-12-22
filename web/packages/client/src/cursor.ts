// The desktop's cursor (design §9): the host's shape as a PNG, shown with
// `cursor:` at the display factor k, desktop pixels per CSS pixel, or drawn by the page.
//
// - At k = 1, `url(URL) HX HY, default`.
// - Otherwise `image-set(url("URL") Kx) HX' HY', default`: the image's pixels are k to a CSS px,
//   so a shape keeps its size on the desktop, one device pixel a pixel at HiDPI. The hot spot is in
//   CSS px, floored.
// - No shape (0 × 0) is `none`.
// - **The drawn cursor:** a shape over 32 CSS px on a side (`size ÷ k`), which Chrome refuses
//   near its own window's edges, and a shape with an inverting pixel (an XOR cursor's: SWP's
//   transparent white, `CursorShape`), which CSS can't show, are drawn over the desktop instead
//   (desktop.ts), and the CSS cursor is `none`: the page that controls the session draws them.
//   Any other page (a viewer's) shows `default` for them.

/** The largest CSS cursor, in CSS px (DIP): Chrome blocks larger ones that come near its UI. */
export const MAX_CSS_CURSOR = 32;

/** What a cursor needs of a shape. */
export interface CursorShapeLike {
  width: number;
  height: number;
  hot_x: number;
  hot_y: number;
}

/** Whether the RGBA pixel at byte `i` of `pixels` inverts what is under it: SWP's transparent
 * white, (255, 255, 255, 0). */
export function invertingPixel(pixels: ArrayLike<number>, i: number): boolean {
  return pixels[i + 3] === 0 && pixels[i] === 255 && pixels[i + 1] === 255 && pixels[i + 2] === 255;
}

/** Whether RGBA `pixels` has a pixel that inverts what is under it. */
export function invertsPixels(pixels: ArrayLike<number>): boolean {
  for (let i = 0; i + 3 < pixels.length; i += 4) if (invertingPixel(pixels, i)) return true;
  return false;
}

/** Whether `shape` is drawn by the page at `k` rather than shown as a CSS cursor: one over 32 CSS
 * px on a side, or one that inverts (`inverts`, from `invertsPixels`). No shape is never drawn. */
export function drawnCursor(shape: CursorShapeLike, k: number, inverts: boolean): boolean {
  if (shape.width === 0 || shape.height === 0) return false;
  const f = k > 0 && Number.isFinite(k) ? k : 1;
  return inverts || shape.width / f > MAX_CSS_CURSOR || shape.height / f > MAX_CSS_CURSOR;
}

/** The keyword a shape shows as instead of its image at `k`: `none` for no shape, and for one CSS
 * can't show (`drawnCursor`) while the page draws it (`drawing`: it controls the session); `default`
 * for one CSS can't show that the page doesn't draw (a viewer's); null when its image shows. */
export function cursorKeyword(shape: CursorShapeLike, k: number, inverts: boolean, drawing: boolean): 'none' | 'default' | null {
  if (shape.width === 0 || shape.height === 0) return 'none';
  if (!drawnCursor(shape, k, inverts)) return null;
  return drawing ? 'none' : 'default';
}

/** The CSS `cursor` for `shape`, its PNG at `url`, shown at `k` desktop pixels per CSS pixel; a
 * keyword (`cursorKeyword`) for one CSS can't show. */
export function cursorCss(url: string, shape: CursorShapeLike, k: number, inverts: boolean, drawing: boolean): string {
  const keyword = cursorKeyword(shape, k, inverts, drawing);
  if (keyword !== null) return keyword;
  if (k === 1 || !(k > 0) || !Number.isFinite(k)) return `url(${url}) ${shape.hot_x} ${shape.hot_y}, default`;
  const hx = Math.floor(shape.hot_x / k);
  const hy = Math.floor(shape.hot_y / k);
  return `image-set(url("${url}") ${k}x) ${hx} ${hy}, default`;
}

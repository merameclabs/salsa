// The terminal's theme: ghostty-web 0.4.0's default, fixed here so that an
// upgrade can't change it silently. The gateway answers colour queries (OSC 4/10/11/12, the
// colour scheme) from the same values, which the client sends in `Open` and `Appearance`.
// A host may give a session or a player a `TerminalTheme` of its own, CSS colours
// by name; what it leaves out, or gives as no opaque colour, is the default's.

import type { ITheme } from 'ghostty-web';

import type { TerminalTheme } from './terminal-theme.ts';

/** Foreground, background, cursor, then palette entries 0–15, each 0xRRGGBB. */
export const DEFAULT_THEME: readonly number[] = Object.freeze([
  0xd4d4d4, 0x1e1e1e, 0xffffff,
  // black, red, green, yellow, blue, magenta, cyan, white
  0x000000, 0xcd3131, 0x0dbc79, 0xe5e510, 0x2472c8, 0xbc3fbc, 0x11a8cd, 0xe5e5e5,
  // the bright ones
  0x666666, 0xf14c4c, 0x23d18b, 0xf5f543, 0x3b8eea, 0xd670d6, 0x29b8db, 0xffffff,
]);

const PALETTE_NAMES = [
  'black',
  'red',
  'green',
  'yellow',
  'blue',
  'magenta',
  'cyan',
  'white',
  'brightBlack',
  'brightRed',
  'brightGreen',
  'brightYellow',
  'brightBlue',
  'brightMagenta',
  'brightCyan',
  'brightWhite',
] as const;

/** `0xRRGGBB` as a CSS colour. */
export function css(rgb: number): string {
  return `#${rgb.toString(16).padStart(6, '0')}`;
}

/** A theme in ghostty-web's terms. */
export function ghosttyTheme(theme: readonly number[]): ITheme {
  const out: ITheme = { foreground: css(theme[0]!), background: css(theme[1]!), cursor: css(theme[2]!) };
  PALETTE_NAMES.forEach((name, i) => {
    out[name] = css(theme[3 + i]!);
  });
  return out;
}

/** The theme's names, in the order of `DEFAULT_THEME`'s values. */
export const THEME_NAMES: readonly (keyof TerminalTheme)[] = ['foreground', 'background', 'cursor', ...PALETTE_NAMES];

/**
 * `theme` as 19 values in `DEFAULT_THEME`'s order: each colour `parse` reads as `0xRRGGBB`, and
 * the default's where it is missing or `parse` gives null (with a warning naming it, when it was
 * given). A `TypeError` when `theme` is neither an object nor undefined.
 */
export function themeValues(
  theme: TerminalTheme | undefined,
  parse: (value: string) => number | null = parseColor,
  warn: (message: string) => void = (message) => console.warn(message),
): number[] {
  if (theme === undefined || theme === null) return [...DEFAULT_THEME];
  if (typeof theme !== 'object') throw new TypeError('theme is an object of CSS colours');
  return THEME_NAMES.map((name, i) => {
    const value: unknown = theme[name];
    if (value === undefined) return DEFAULT_THEME[i]!;
    const rgb = typeof value === 'string' && value.trim() !== '' ? parse(value.trim()) : null;
    if (rgb === null) warn(`Salsa: the terminal theme's ${name} (${JSON.stringify(value)}) isn't an opaque CSS colour; it is Salsa's ${css(DEFAULT_THEME[i]!)}`);
    return rgb ?? DEFAULT_THEME[i]!;
  });
}

/** A value whose colour depends on an element (`currentcolor`, `light-dark()`): with none here,
 * it is no colour. `@salsa/elements` resolves these on the element before they reach this. */
const IN_CONTEXT = /currentcolor|light-dark\(/i;

let context: CanvasRenderingContext2D | null | undefined;

/**
 * A CSS colour as `0xRRGGBB` in sRGB, as the browser paints it: any syntax the browser's canvas
 * takes (`#rgb`, names, `rgb()`, `hsl()`, `oklch()`, `lab()`, `color(display-p3 …)`,
 * `color-mix()`…), filled into a pixel of a 2D canvas and read back, so that colours of other
 * spaces come out converted. Null for one the canvas refuses, one that isn't opaque, and one that
 * needs an element to mean anything (`IN_CONTEXT`).
 */
export function parseColor(value: string): number | null {
  if (context === undefined) {
    if (typeof document === 'undefined') context = null;
    else {
      const canvas = document.createElement('canvas');
      canvas.width = canvas.height = 1;
      context = canvas.getContext('2d', { willReadFrequently: true });
    }
  }
  if (context === null || IN_CONTEXT.test(value)) return null;
  const c = context;
  // Two different starting colours: a value the canvas refuses leaves each as it was.
  const read = (start: string) => {
    c.clearRect(0, 0, 1, 1);
    c.fillStyle = start;
    c.fillStyle = value;
    c.fillRect(0, 0, 1, 1);
    return c.getImageData(0, 0, 1, 1).data;
  };
  const a = read('#000000');
  const b = read('#ffffff');
  if (a.some((v, i) => v !== b[i]) || a[3] !== 255) return null;
  return (a[0]! << 16) | (a[1]! << 8) | a[2]!;
}

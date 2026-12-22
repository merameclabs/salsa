// A terminal's colours as a host gives them: theme.ts reads them.

/** A terminal's colours, each a CSS colour in any syntax the browser's canvas takes (`#0b1020`,
 * `rebeccapurple`, `rgb(…)`, `oklch(…)`, `color(display-p3 …)`, `color-mix(…)`), drawn in sRGB: the
 * default colours, the cursor's, and the 16 of the palette. One left out is Salsa's default; one
 * that isn't an opaque colour, or that means a colour only on an element (`currentcolor`,
 * `light-dark(…)`: `@salsa/elements` resolves those on the element), is Salsa's default with a
 * console warning that names it. */
export interface TerminalTheme {
  readonly foreground?: string;
  readonly background?: string;
  readonly cursor?: string;
  readonly black?: string;
  readonly red?: string;
  readonly green?: string;
  readonly yellow?: string;
  readonly blue?: string;
  readonly magenta?: string;
  readonly cyan?: string;
  readonly white?: string;
  readonly brightBlack?: string;
  readonly brightRed?: string;
  readonly brightGreen?: string;
  readonly brightYellow?: string;
  readonly brightBlue?: string;
  readonly brightMagenta?: string;
  readonly brightCyan?: string;
  readonly brightWhite?: string;
}

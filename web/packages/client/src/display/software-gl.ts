// Whether the browser renders WebGL in software, and so which compositor draws passthrough
// (display-and-media.md §8): the WebGL2 one (compositor.ts), or the 2D one (compositor2d.ts)
// where every GL pass would be CPU work. Pure, with no DOM, so node --test runs it.
//
// Two signs, either of which is enough:
// - the renderer's name (`WEBGL_debug_renderer_info`'s unmasked one, or `RENDERER` where the
//   extension is hidden) names a software rasterizer;
// - the browser gives no context with `failIfMajorPerformanceCaveat`, which is what it is for.
//   This one needs no name, so it holds where the name is hidden or made generic.

/** `salsa.compose` in the page's storage (`localStorage`): one compositor, whatever the
 * browser's WebGL is. For tests, and for telling the two apart on one machine. */
export type Compose = 'gl' | '2d';

export function composeParam(asked: string | null | undefined): Compose | null {
  return asked === 'gl' || asked === '2d' ? asked : null;
}

/** Software rasterizers, by the names browsers give them: SwiftShader (Chromium), llvmpipe,
 * softpipe, lavapipe and swrast (Mesa), WARP ("Microsoft Basic Render Driver"), and Apple's and
 * anyone's "Software" renderer. */
const SOFTWARE = /swiftshader|llvmpipe|softpipe|lavapipe|swrast|basic render|software/i;

export function softwareRenderer(name: string): boolean {
  return SOFTWARE.test(name);
}

/** The little of a WebGL context the name is read from. */
export interface NamedGl {
  readonly RENDERER: number;
  getExtension(name: string): unknown;
  getParameter(name: number): unknown;
}

/** The renderer's name: the unmasked one, or `RENDERER` where the extension is hidden. */
export function rendererOf(gl: NamedGl): string {
  const info = gl.getExtension('WEBGL_debug_renderer_info') as { UNMASKED_RENDERER_WEBGL: number } | null;
  return String(gl.getParameter(info === null ? gl.RENDERER : info.UNMASKED_RENDERER_WEBGL));
}

/** Which compositor draws: what the page `asked` for; otherwise the 2D one when the scratch
 * context's renderer (`name`, null with no WebGL2) is a software one or `hardware()` finds no
 * context without a major performance caveat, and the WebGL2 one when neither says so.
 * `hardware` is asked only when the name doesn't settle it. Null: no WebGL2, and so no
 * passthrough (desktop mode asks for both). */
export function chooseCompositor(asked: Compose | null, name: string | null, hardware: () => boolean): Compose | null {
  if (name === null) return null;
  if (asked !== null) return asked;
  if (softwareRenderer(name)) return '2d';
  return hardware() ? 'gl' : '2d';
}

// What a headed Playwright Firefox needs on a machine with no GPU to be in the page's desktop mode (WebGL2,
// WebCodecs H.264 and the WASM codecs), as a person's Firefox is: so that it opens an RDP desktop.
// The harness's `browser start --firefox` and the walk's driver
// (tools/walk/driver.mjs) launch Firefox with it.
//
// - WebGL2: Mesa's llvmpipe, from the dev shell, draws it on an X display (an Xvfb: headless Firefox
//   has no GL at all), and `webgl.force-enabled` lets Firefox use it: its blocklist refuses llvmpipe
//   (`AllowWebgl2:false`).
// - H.264: Firefox decodes it with the system's libavcodec, which it finds by its library path.
//   Without one, `VideoDecoder.isConfigSupported` says no, and the page asks an RDP target for rects,
//   which the server refuses (`egress_unsupported`). The dev shell's ffmpeg links one: its directory
//   goes on LD_LIBRARY_PATH.

import { execFileSync } from 'node:child_process';
import { accessSync, constants } from 'node:fs';
import path from 'node:path';

/** The directory of the libavcodec the dev shell's `ffmpeg` links, or null with why not. */
export function avcodecDir(pathVar = process.env.PATH ?? '') {
  const ffmpeg = pathVar
    .split(':')
    .filter(Boolean)
    .map((dir) => path.join(dir, 'ffmpeg'))
    .find((file) => {
      try {
        accessSync(file, constants.X_OK);
        return true;
      } catch {
        return false;
      }
    });
  if (ffmpeg === undefined) return { dir: null, why: 'no ffmpeg on PATH (run it in the dev shell: nix develop)' };
  let out;
  try {
    out = execFileSync('ldd', [ffmpeg], { encoding: 'utf8' });
  } catch (e) {
    return { dir: null, why: `ldd ${ffmpeg} failed: ${e.message}` };
  }
  const lib = /libavcodec\.so\.\d+ => (\S+)/.exec(out)?.[1];
  return lib ? { dir: path.dirname(lib), why: null } : { dir: null, why: `${ffmpeg} links no libavcodec` };
}

/** Firefox's environment and prefs for desktop mode, from `env` (the launch's). Throws when the
 * dev shell's libavcodec can't be found: a Firefox without H.264 would be refused every RDP desktop. */
export function firefoxDesktopMode(env) {
  const { dir, why } = avcodecDir(env.PATH);
  if (dir === null) throw new Error(`Firefox would have no H.264 (WebCodecs): ${why}`);
  return {
    env: { ...env, LD_LIBRARY_PATH: [dir, env.LD_LIBRARY_PATH].filter(Boolean).join(':') },
    prefs: { 'webgl.force-enabled': true },
  };
}

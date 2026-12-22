// A key that arrives without the Shift its character needs: Playwright's `type` (and so the
// harness's `browser type`, and any tool that types through CDP) and an on-screen keyboard send
// `$` as a keydown whose `key` is `$`, with no Shift down. Its `code` is the key a US keyboard
// types it with (`Digit4`), or empty. Sent as that key, the desktop types `4` (physical mode's
// scancode, a VNC server's QEMU key) or nothing (translated mode's Unicode event, on a host that
// ignores those, as FreeRDP's shadow server and xrdp do).
//
// - **Which keys:** no Shift, Control, Alt, Meta or AltGr down; a `key` of one printable character
//   a US keyboard types with Shift; and a `code` that is that character's US key, or empty. A
//   letter with Caps Lock on is a real keyboard's, and so is a character of AltGr's layer (Linux
//   reports AltGr with no Alt: a Swedish AltGr+4 is a `$` on `Digit4`): those go as before. No
//   layout Salsa knows types a US Shift character on its key with no modifier (the tests hold
//   each one to that), so a real keyboard's unshifted key is never one.
// - **What goes instead:** the character as a keysym, with no scancode, between a press and a
//   release of Left Shift's keysym, in either mode. An RDP adapter of a US session then sends
//   Shift and the key's scancode, as it does for an agent's typing; one of another layout a
//   Unicode event. A VNC server types the keysym in its own layout. The key's keyup sends nothing.

import type { KeyLike } from './compose.ts';
import { LAYOUT_CODES, SKIP } from './layouts.ts';

/** The characters a US keyboard types with Shift, in `LAYOUT_CODES`' order. */
export const US_SHIFTED = '~!@#$%^&*()_+QWERTYUIOP{}ASDFGHJKL:"|·ZXCVBNM<>?';

/** Left Shift's keysym (Shift_L). */
export const SHIFT_L = 0xffe1;

/** What a key event carries that `unshifted` reads. */
export type UnshiftedKeyLike = Omit<KeyLike, 'isComposing' | 'keyCode'>;

/** Whether `e` is a key whose character needs Shift and came without it (the module's rule). */
export function unshifted(e: UnshiftedKeyLike): boolean {
  if (e.shiftKey || e.ctrlKey || e.altKey || e.metaKey || e.altGraph === true) return false;
  const points = [...e.key];
  if (points.length !== 1 || points[0] === SKIP) return false;
  const c = points[0]!;
  const at = US_SHIFTED.indexOf(c);
  if (at < 0) return false;
  if (e.capsLock === true && c.toLowerCase() !== c) return false;
  return e.code === '' || e.code === LAYOUT_CODES[at];
}

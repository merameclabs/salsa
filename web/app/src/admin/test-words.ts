// Test connection's words for a test that stopped short (target-test.tsx), with no DOM.

import type { RdpProbe, TargetTest as TestAnswer } from '@salsa/api';

import { has, type MessageKey, t } from '../messages/index.ts';

/** What the trust step checked, by the target's kind and its `host_trust` (an ssh target's): an
 * ssh host's key, or a certificate, which is all a Proxmox console's terminal (`none`) has. */
export function trustLabel(kind: TestAnswer['kind'], hostTrust: string | null): MessageKey {
  return kind === 'ssh' && hostTrust !== 'none' ? 'admin.test.trust.ssh' : 'admin.test.trust.cert';
}

/** Why a test stopped short, in words: by its `why` when it names an RDS broker's redirect that
 * wasn't followed (the broker passed every step: the session page's words for an admin, which name
 * the cause after it and the fix), else by its code; a certificate that doesn't match by its
 * `hostTrust` too (`ca`: a VNC server's CA, not a pin). An ssh host's sshd (`sshd`) that refuses the
 * credentials may be one not yet set up for Salsa's certificates: its words name that too. */
export function why(code: string | null, host: string, said: TestAnswer['why'] = null, hostTrust: string | null = null, sshd = false): string {
  // A Proxmox console's `why` has the session page's words for an admin too, each key written out:
  // a key made from `said` would carry every session error's words into this chunk and the page's.
  if (said === 'proxmox_not_running') return t('session.error.proxmox_not_running.admin');
  if (said === 'proxmox_refused') return t('session.error.proxmox_refused.admin');
  if (said === 'proxmox_token') return t('session.error.proxmox_token.admin');
  // Every other `why` but a host's drawing and a computer's wait is a redirect's.
  if (said !== null && said !== 'legacy' && said !== 'drawing' && said !== 'waiting') return t(`session.error.redirect.${said}.admin`);
  if (code === 'certificate_mismatch' && hostTrust === 'ca') return t('admin.test.why.certificate_mismatch.ca', { host });
  if (code === 'auth_failed' && sshd) return t('admin.test.why.auth_failed.ssh', { host });
  // Each code's words are its own, but a broken protocol's: an unsupported server's.
  const key = `admin.test.why.${code === 'target_protocol' ? 'target_unsupported' : code}`;
  return t(has(key) ? key : 'admin.test.why.internal', { host });
}

/** An rdp test's report (`probe`), row by row in words: what a person's session of the target
 * will get. `video` is null for a host that draws without the graphics pipeline, which has none;
 * `gfx` and `codecs` are null too when the host ended the session before the test learnt them
 * (only its frames were counted). */
export function probeWords(probe: RdpProbe): { readonly gfx: string | null; readonly video: string | null; readonly codecs: string | null; readonly rate: string } {
  const unknown = !probe.legacy && probe.gfx === null && probe.ended !== 'time';
  const gfx = unknown ? null : probe.legacy ? t('admin.test.probe.gfx-legacy') : probe.gfx === null ? t('admin.test.probe.gfx-none') : t('admin.test.probe.gfx', { version: probe.gfx });
  const video = probe.legacy || probe.avc === null ? null : !probe.avc ? t('admin.test.probe.video-declined') : probe.h264 === true ? t('admin.test.probe.video-h264') : t('admin.test.probe.video-allowed');
  const codecs = Object.entries(probe.codecs)
    .map(([name, count]) => `${name} (${String(count)})`)
    .join(', ');
  return {
    gfx,
    video,
    codecs: unknown ? null : codecs === '' ? t('admin.test.probe.codecs-none') : codecs,
    rate: t('admin.test.probe.rate', { count: probe.fps_max, frames: probe.frames, seconds: probe.seconds }),
  };
}

import { expect, test } from '@playwright/test';

import { appSignedIn, panel, panelOpen } from './app-helpers.ts';
import { clickXterm, desktopStats, egressShown, openDesktop, pixelsEqualXwd, sessionId } from './desktop-app-helpers.ts';
import { type Desktop, env, fileHolds, rdpDesktopFor, sessionProcesses, typeKeys } from './desktop-helpers.ts';
import { loginUrl } from './helpers.ts';

// Lean sessions watched, on the login server: alice (ops) opens a lean
// target whose host resets its graphics pipeline in-channel (the patched shadow server,
// `--gfx-reset`, probed with --epoch: its stored readiness says so), and frank (admin) watches it.
// His join promotes the session: its salsa frame and salsa encode start, at an Epoch, and he gets
// video while alice stays on passthrough. Once he leaves, the session is demoted after its 10 s
// hold-down: the display processes stop, and alice's session goes on. What runs is read from the
// session's processes: the login server has no dev stats. (desktop-passthrough.spec.ts has the
// lean target never probed, whose join is refused.)

test.use({ viewport: { width: 1400, height: 1300 } });

let desktop: Desktop | undefined;

test.afterEach(async () => {
  await desktop?.done();
  desktop = undefined;
});

/** Session `id`'s display processes: its salsa frame and salsa encode. */
function displayProcesses(id: string): string[] {
  return sessionProcesses(id).filter((l) => / (frame|encode) --session /.test(l));
}

test("an admin watches a person's lean session: it is promoted for him, and demoted after he leaves", async ({ browser }) => {
  test.setTimeout(90_000);
  desktop = await rdpDesktopFor(env('SALSA_E2E_LOGIN_STATE'), ['--gfx-reset'], { lean: true, probe: [], flags: ['--role', 'ops'] });
  const v = desktop.vnc;
  const alice = await appSignedIn(browser, 'alice@example.test');
  const frank = await appSignedIn(browser, 'frank@example.test');
  try {
    await openDesktop(alice, desktop.target, undefined, '', loginUrl());
    await egressShown(alice, 'passthrough');
    const id = await sessionId(alice);
    expect(id).toMatch(/^s-/);
    expect(displayProcesses(id)).toHaveLength(0);

    // frank watches it: the session is promoted, and he gets video.
    await frank.goto(`${loginUrl()}/app/sessions/${id}?kind=desktop`);
    await panelOpen(panel(frank, `join.${id}`));
    await egressShown(frank, 'v', 10_000);
    await expect.poll(async () => (await desktopStats(frank)).video?.keyframes ?? 0, { timeout: 10_000 }).toBeGreaterThanOrEqual(1);
    await expect.poll(() => displayProcesses(id).length, { timeout: 5000 }).toBe(2);
    await expect(alice.getByTestId('app-session-watchers')).toHaveText(/^Watching \(2\): /);
    // alice stays on passthrough, and drives it.
    await egressShown(alice, 'passthrough');
    await clickXterm(alice);
    await typeKeys(alice, 'echo watched > watched.txt');
    await alice.keyboard.press('Enter');
    await fileHolds(v, 'watched.txt', 'watched', 5000);

    // frank leaves: after the hold-down the display processes stop; alice's session goes on.
    await frank.context().close();
    await expect(alice.getByTestId('app-session-watchers')).toHaveCount(0, { timeout: 10_000 });
    expect(displayProcesses(id), 'not before the hold-down').toHaveLength(2);
    await expect.poll(() => displayProcesses(id).length, { timeout: 20_000 }).toBe(0);
    expect(sessionProcesses(id).filter((l) => / adapter --session /.test(l))).toHaveLength(1);
    await egressShown(alice, 'passthrough');
    await clickXterm(alice);
    await typeKeys(alice, 'echo demoted > demoted.txt');
    await alice.keyboard.press('Enter');
    await fileHolds(v, 'demoted.txt', 'demoted', 5000);
    await pixelsEqualXwd(alice, v);
  } finally {
    await alice.context().close();
    await frank.context().close();
  }
});

test("on a host that doesn't reset in-channel, an admin's join promotes a person's lean session at an ARC reconnect", async ({ browser }) => {
  // The plain shadow server confirms a re-advertise and
  // doesn't reset, as every Windows Server, so its probe stores no in-channel reset; the
  // promotion's Epoch is an ARC reconnect, and alice's passthrough stream goes on through it.
  test.setTimeout(90_000);
  desktop = await rdpDesktopFor(env('SALSA_E2E_LOGIN_STATE'), [], { lean: true, probe: [], flags: ['--role', 'ops'] });
  const v = desktop.vnc;
  const alice = await appSignedIn(browser, 'alice@example.test');
  const frank = await appSignedIn(browser, 'frank@example.test');
  try {
    await openDesktop(alice, desktop.target, undefined, '', loginUrl());
    await egressShown(alice, 'passthrough');
    const id = await sessionId(alice);
    expect(displayProcesses(id)).toHaveLength(0);

    await frank.goto(`${loginUrl()}/app/sessions/${id}?kind=desktop`);
    await panelOpen(panel(frank, `join.${id}`));
    await egressShown(frank, 'v', 20_000);
    await expect.poll(async () => (await desktopStats(frank)).video?.keyframes ?? 0, { timeout: 20_000 }).toBeGreaterThanOrEqual(1);
    await expect.poll(() => displayProcesses(id).length, { timeout: 5000 }).toBe(2);
    await expect.poll(async () => (await desktopStats(alice)).epoch, { timeout: 5000 }).toBe(2);
    await egressShown(alice, 'passthrough');
    await clickXterm(alice);
    await typeKeys(alice, 'echo arc-watched > arc-watched.txt');
    await alice.keyboard.press('Enter');
    await fileHolds(v, 'arc-watched.txt', 'arc-watched', 5000);
    await pixelsEqualXwd(alice, v);
  } finally {
    await alice.context().close();
    await frank.context().close();
  }
});

import { writeFileSync } from 'node:fs';

import { type Page, expect, test } from '@playwright/test';

import { appUrl, closeShown, pageNow, sessionOpen, timedDesktopOpen, withHook } from './app-helpers.ts';
import { type KerberosDesktop, env, kerberosDesktopFor, summary } from './desktop-helpers.ts';

// T4 from the click (`measure t4`), what a person waits for:
// In the app: from the click on a target's link on its home, each open a new
// session element, closed with the session's Close.
// - an SSH terminal: from the click on `salsa-target-dev-ssh` (the page's clock just before it) to the
//   first animation frame that draws the terminal with a non-blank cell (`terminalPaints()`);
// - an RDP desktop with Kerberos NLA: a vault target that logs in as salsa@SALSA.TEST through the
//   KDC proxy, from the click to the first present (`timedOpen`).
// 22 opens of each, one after another, each closed; the first two of each are left out. With
// SALSA_T4_PERF_OUT set it writes {"ssh_first_paint_ms": {"n", "p50", "p95"},
// "krb_first_present_ms": {…}, "samples": N} there (checks/51-m1-hardening-fuzzing-kill-9/t4-perf.sh); without it, it checks only
// that each open painted.

const OPENS = 22;
const WARMUP = 2;

let desktop: KerberosDesktop | undefined;

test.afterEach(async () => {
  await desktop?.done();
  desktop = undefined;
});

/** The first paint with a non-blank cell at or after `since`, read in the page. */
async function firstPaint(page: Page, since: number) {
  await withHook(page);
  return page.evaluate((since) => {
    try {
      return window.__salsaAppTest.of().terminalPaints().find((p) => p.at >= since && p.non_blank)?.at;
    } catch {
      // No session element yet, or no hook before the workspace's module.
      return undefined;
    }
  }, since);
}

/** Opens dev-ssh by its button: the time from the click to the first paint with a non-blank cell. */
async function timedShell(page: Page): Promise<number> {
  const clicked = await pageNow(page);
  await page.getByTestId('salsa-target-dev-ssh').click();
  let first: number | undefined;
  await expect
    .poll(
      async () => {
        first = await firstPaint(page, clicked);
        return first !== undefined;
      },
      { timeout: 10_000, intervals: [5, 10, 20] },
    )
    .toBe(true);
  await sessionOpen(page);
  return first! - clicked;
}

test("an ssh terminal's first paint and a kerberos rdp desktop's first present, from the click @t4-perf", async ({
  page,
}) => {
  test.setTimeout(300_000);
  await page.goto(appUrl());
  const ssh: number[] = [];
  for (let i = 0; i < OPENS; i++) {
    ssh.push(await timedShell(page));
    await closeShown(page);
  }
  desktop = await kerberosDesktopFor(env('SALSA_E2E_STATE'));
  await page.goto(appUrl());
  const krb: number[] = [];
  for (let i = 0; i < OPENS; i++) {
    krb.push(await timedDesktopOpen(page, desktop.target));
    await closeShown(page);
  }
  const report = {
    ssh_first_paint_ms: summary(ssh.slice(WARMUP)),
    krb_first_present_ms: summary(krb.slice(WARMUP)),
    samples: 2 * (OPENS - WARMUP),
  };
  expect(report.ssh_first_paint_ms.n).toBe(OPENS - WARMUP);
  expect(report.krb_first_present_ms.n).toBe(OPENS - WARMUP);
  const out = process.env['SALSA_T4_PERF_OUT'];
  if (out) writeFileSync(out, `${JSON.stringify(report)}\n`);
});

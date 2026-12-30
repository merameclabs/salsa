// VISION.md's yardstick as its one story, in its order, taught by demonstration: app-yardstick.spec.ts
// walks the same systems from a skill written in words, over a host and with a guard on the submit.
//
// 1. **Taught.** alice opens the desktop, chooses Teach a skill and files a real change, ledger
//    2.3.1's, as she always does: signs in, fills the request and its tasks, downloads the test
//    report and the SBOM, completes the security check, attaches both files, submits. Stop: she
//    says in her words what the screen can't show, names the inputs, has the model draft the skill,
//    answers its questions, and creates it. The night ends her sign-in to the desk.
// 2. **Asked for in a chat.** On home she asks for payments 4.2.0's change; the agent asks for what
//    it lacks, she replies on the run's card.
// 3. **Carried out** on the desktop alone, whose browser still has ledger's files in ~/Downloads:
//    she signs in on the desktop when asked, from the card.
// 4. **Waited for.** The desk's page says it waits on bob and never changes by itself, as a change
//    desk's doesn't. The agent messages bob in Teams with the link (she confirms on the card); bob
//    approves from it later; the agent sees it, tells her, and ends.
//
// alice does everything through the app's own controls, from home; the run's events only say when to
// look. What came of it is judged on what the systems hold (the files by their SHA-256) and on both
// Teams chats. With the environment of app-yardstick.spec.ts it runs on a real model
// (docs/reports/yardstick.md): SALSA_YARDSTICK_APPROVE_S is how long bob takes (180; 0:
// he sees the change on the desk by himself, and approves it while alice reads the message to him),
// SALSA_YARDSTICK_OUT a directory that keeps what alice saw, the skill, the run's events and
// result.json.

import { mkdirSync, writeFileSync } from 'node:fs';
import path from 'node:path';

import { type Page, expect, test } from '@playwright/test';

import type { Step } from './app-runs-helpers.ts';
import { DESK, REAL, type Scripted, address, base, call, downloads, link, provider, scripted, setUp, signedIn, sys, tearDown } from './yardstick-helpers.ts';
import { REASON, TASKS, carriedOut, fetchDesk, teach } from './yardstick-taught.ts';

const APPROVE_S = REAL ? Number(process.env['SALSA_YARDSTICK_APPROVE_S'] ?? 180) : 1;
/** How long the agent has to notice the approval. */
const NOTICE_S = REAL ? 900 : 120;
/** Each repeat's own. */
const out = () => (process.env['SALSA_YARDSTICK_OUT'] === undefined ? null : path.join(process.env['SALSA_YARDSTICK_OUT'], String(test.info().repeatEachIndex)));

test.beforeEach(() => setUp({ debug: true }));
test.afterEach(tearDown);

/** The scripted model: it drafts the skill, with a question, writes it again with the answer, and
 * carries it out. Its pages' ready files count on from the demonstration's. */
function fakeModel(): Scripted {
  const u = sys.url;
  const skill = (instructions: string, questions: string[]): Step[] => ['tool', 'write_skill', JSON.stringify({
    name: 'file-change-request', description: 'Files the change request of a production deploy, and sees it approved', instructions, inputs: ['service', 'version', 'reason'], questions,
  })];
  const steps = '1. Open the change desk and file the change of `service` at `version`, for `reason`.\n2. Message its approver, and wait until it is approved.';
  const use = (inputs: Record<string, string>): Step[] => ['use_skill', 'file-change-request', JSON.stringify(inputs)];
  const fields = (...parts: (string | null)[]): Step[] => parts.flatMap((p, i) => [...(i === 0 ? [] : ['+']), ...(p === null ? ['key', 'Tab'] : ['type', p])]);
  return scripted([
    [null, skill(steps, ['How do you answer the security check?'])],
    [null, skill(`${steps}\n3. Answer Yes to both questions of the security check.`, [])],
    [null, use({ service: 'payments', version: '4.2.0' })],
    [null, ['chat', 'What is the reason for this change?']],
    [null, use({ service: 'payments', version: '4.2.0', reason: REASON })],
    [null, ['say', 'I open the change desk.', ...address(`${u}/desk/new`)]],
    ['login-2', ['say', 'The desk asks for a sign-in.', 'ask_person', 'login', 'Sign in to the change desk as yourself, please.', 'on', DESK]],
    ['new-2', fields('Deploy payments 4.2.0', null, 'payments', null, '4.2.0', null, 'M', null, REASON, null).concat('+', 'key', 'Return')],
    ['chg-6', fields(TASKS.implementation, null, TASKS.backout, null, TASKS.test, null).concat('+', 'key', 'Return')],
    ['chg-7', address(`${u}/ci/payments`)],
    ['ci-2', ['key', 'Return']],
    // Its browser still has ledger's files: these get a number.
    [path.join(downloads(), 'report (1).xml'), address(`${u}/sbom/payments`)],
    ['sbom-2', ['key', 'Return']],
    [path.join(downloads(), 'sbom.spdx (1).json'), address(`${u}/sec/new`)],
    ['sec-new-2', fields('CHG0002', null, 'Y', null, 'Y', null, 'Checked.').concat('+', 'key', 'Return')],
    ['sec-2', address(`${u}/desk/CHG0002`)],
    ['chg-8', ['key', 'space']],
    ['chg-away-6', ['type', '~/Downloads/report (1).xml', '+', 'key', 'alt+o']],
    ['chg-file-3', ['key', 'Tab', '+', 'key', 'space']],
    ['chg-away-7', ['type', '~/Downloads/sbom.spdx (1).json', '+', 'key', 'alt+o']],
    ['chg-file-4', ['key', 'Tab', '+', 'type', 'SEC-0002', '+', 'key', 'Return']],
    ['chg-9', ['key', 'Return']],
    ['submit-2', ['key', 'ctrl+Return']],
    ['chg-10', ['message_person', 'bob@example.test', 'CHG0002, the deploy of payments 4.2.0, waits for your approval.', 'with', 'link', JSON.stringify(`${u}/desk/CHG0002`)]],
    // The page never changes by itself: Salsa reloads it before each look.
    [null, ['wait_for', "bob's approval of CHG0002", 'with', 'check_every', 2, 'with', 'press', '"F5"', 'with', 'region', '[24, 340, 1000, 400]']],
    [null, ['say', 'CHG0002 is approved by bob: payments 4.2.0 may go to production.', 'done']],
  ]);
}

test('the yardstick as one story: a change filed once by hand teaches the skill, a short chat starts the next one, and the run signs in with the person, moves the evidence between the systems, submits, messages the approver, waits on a page that never changes by itself, and says when it is approved @app', async ({ browser: b }) => {
  const alice = await signedIn(b, 'alice@example.test');
  const bob = await signedIn(b, 'bob@example.test');
  const aliceTeams = await link(alice, 'Alice Teams');
  const bobTeams = await link(bob, 'Bob Teams');
  await provider(REAL ? { steps: [], holds: [], seen: [] } : fakeModel());

  let shots = 0;
  /** Keeps what `page` shows, for the person who ran it. */
  const shot = async (what: string, page: Page = alice) => {
    const dir = out();
    if (dir === null) return;
    mkdirSync(dir, { recursive: true });
    await page.screenshot({ path: path.join(dir, `${String(++shots).padStart(2, '0')}-${what}.png`) });
  };
  const keep = (file: string, what: unknown) => {
    const dir = out();
    if (dir === null) return;
    mkdirSync(dir, { recursive: true });
    writeFileSync(path.join(dir, file), typeof what === 'string' ? what : JSON.stringify(what, null, 1));
  };

  // 1. Taught.
  const skill = await teach(alice, shot, keep);
  // The night: the desk's sign-ins end.
  expect(fetchDesk('POST', '/expire')).toBe(true);

  // 2. Asked for, on home.
  await alice.goto(`${base}/app/`);
  const form = alice.getByTestId('app-runs-new');
  await form.getByTestId('app-runs-new-task').fill('Please file the change request for payments 4.2.0.');
  await shot('home-task');
  await form.getByTestId('app-runs-new-start').click();
  await expect(form.getByTestId('app-runs-new-status')).toContainText('Started a run', { timeout: 15_000 });
  const run = ((await call(alice, 'GET', '/runs')).body.items as { id: string }[])[0]!.id;

  // 3 and 4. alice on home, bob in his chat, until it ends.
  const { wrong, said } = await carriedOut({ b, alice, run, aliceTeams, bobTeams, skill, approveS: APPROVE_S, noticeS: NOTICE_S, mostMs: REAL ? 35 * 60_000 : 200_000, shot, keep });
  expect(wrong, JSON.stringify(said)).toEqual([]);
  await alice.context().close();
  await bob.context().close();
});

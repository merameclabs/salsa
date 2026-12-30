// The parts of the taught yardstick (app-yardstick-taught.spec.ts) that its measure with a real model
// uses too (tests/real-apps/taught-again.spec.ts): alice's demonstration and her answers, the run
// carried out with her and bob beside it, and the verdict on what came of it.

import { spawnSync } from 'node:child_process';

import { type Browser, type Locator, type Page, expect } from '@playwright/test';

import { panel, panelDrawn, panelOpen, panelPoint } from './app-helpers.ts';
import { typeKeys } from './desktop-helpers.ts';
import { DESK, REAL, type RunEvent, type TeamsUser, approve, base, call, cardText, chat, diagnosis, onDesktop, readyCount, sys, systemsState } from './yardstick-helpers.ts';

/** Keeps what a page shows, and a file, for the person who ran it. */
export type Shot = (what: string, page?: Page) => Promise<void>;
export type Keep = (file: string, what: unknown) => void;

export const REASON = 'It fixes the rounding of partial refunds (PAY-212).';
export const ABOUT =
  'How I file the change request for a production deploy, with the evidence it needs. The risk is Low for a patch, Moderate for a minor version and High for a major one. ' +
  'Once it is submitted, the change says who it waits on: message them in Teams with the link to the change. Then keep watching until it is approved, which can take hours, and tell me.';
export const TASKS = { implementation: "Deploy with the pipeline's deploy job", backout: 'Redeploy the previous version', test: 'Run the smoke tests' };

/** What alice says when she is asked, in the draft's questions or in the chat: what she knows of
 * each thing the question speaks of. */
export function answerTo(question: string): string {
  if (/\b(be|get) told\b|\btell you\b/i.test(question)) return 'Just tell me, here.';
  const knows: [RegExp, string][] = [
    [/\breason\b|\bwhy\b|what (is|does) (the|this) (change|deploy)/i, REASON],
    [/\brisk\b/i, 'Low for a patch, Moderate for a minor version, High for a major one.'],
    [/e-?mail|address|\bteams\b|\breach\b/i, 'bob is bob@example.test in Teams.'],
    [/secret|dependenc|security check/i, 'Yes to both: our pipeline scans every build for secrets and reviews its dependencies, and fails if it finds any.'],
    [/\bplans?\b|\btasks?\b/i, 'The same three plans each time.'],
  ];
  const said = knows.filter(([about]) => about.test(question)).map(([, words]) => words);
  return said.length === 0 ? 'Do it as I showed you.' : said.join(' ');
}

/** A call of the stand-ins' own (their certificate is their own). */
export function fetchDesk(method: string, route: string): boolean {
  return spawnSync('curl', ['-sSkf', '--max-time', '10', '-X', method, `${sys.url}${route}`]).status === 0;
}

async function told(user: { id: string; name: string }): Promise<string[]> {
  await expect.poll(async () => (await chat(user)).filter((m) => m.summary === 'A run ended').length, { timeout: 30_000 }).toBeGreaterThan(0).catch(() => {});
  return (await chat(user)).filter((m) => m.summary === 'A run ended').map((m) => cardText(m.card).join('\n'));
}

/** What is wrong with what came of the run, from what the systems and the chats hold: nothing, when
 * the story ended as alice wants it. */
function verdict(filed: any[], world: { checks: Record<string, any> }, run: any, approved: number, ended: number, toBob: { card: any }[], toAlice: string[]): string[] {
  const wrong: string[] = [];
  const is = (what: string, got: unknown, want: unknown) => JSON.stringify(got) !== JSON.stringify(want) && wrong.push(`${what}: ${JSON.stringify(got)}, not ${JSON.stringify(want)}`);
  is('the run', run.state, 'done');
  is('changes filed', filed.length, 1);
  const c = filed.find((x) => x.state === 'approved') ?? filed.at(-1);
  if (c === undefined) return wrong;
  const { state, requested_by, submitted_by, approved_by, service, version, risk, short_description } = c;
  is('the change', { state, requested_by, submitted_by, approved_by, service, version, risk, short_description },
    { state: 'approved', requested_by: 'alice', submitted_by: 'alice', approved_by: 'bob', service: 'payments', version: '4.2.0', risk: 'Moderate', short_description: 'Deploy payments 4.2.0' });
  if (!String(c.reason).includes('PAY-212')) wrong.push(`the reason: ${c.reason}`);
  is('its tasks', c.tasks, TASKS);
  is('its files', c.attachments.map((a: any) => [a.kind, a.sha256]), [
    ['evidence', sys.artifacts['/ci/payments/pipelines/4812/report.xml']],
    ['sbom', sys.artifacts['/sbom/payments/4.2.0/sbom.spdx.json']],
  ]);
  is('security checks for it', Object.values(world.checks).filter((s) => s.change === c.number).length, 1);
  is("bob's messages", toBob.length, 1);
  is("the message's link", toBob[0]?.card.actions[0]?.url, `${sys.url}/desk/${c.number}`);
  if (approved === 0 || ended < approved) wrong.push('it ended before the approval');
  if (!/approved/i.test(run.summary ?? '')) wrong.push(`its last words don't say approved: ${run.summary}`);
  is("alice's chat", toAlice.length, 1);
  return wrong;
}

/** Follows alice's `run` until it ends: she answers it, signs in and confirms from its card on home, and bob
 * approves what it messaged him, `approveS` after. What came of it, and what is wrong with that. */
export async function carriedOut({ b, alice, run, aliceTeams, bobTeams, skill, approveS, noticeS, mostMs, answer = answerTo, judged, shot, keep }: {
  readonly b: Browser;
  readonly alice: Page;
  readonly run: string;
  readonly aliceTeams: TeamsUser;
  readonly bobTeams: TeamsUser;
  /** What is kept of the skill beside the result. */
  readonly skill: unknown;
  readonly approveS: number;
  /** How long the agent has to notice the approval, and the run in all. */
  readonly noticeS: number;
  readonly mostMs: number;
  readonly answer?: (question: string) => string;
  /** What is wrong with another task than the change request, from what the systems hold. */
  readonly judged?: (world: any, run: any) => string[];
  readonly shot: Shot;
  readonly keep: Keep;
}) {
  const card = alice.locator(`[data-testid="app-runs-run"][data-run="${run}"]`);
  const started = Date.now();
  const events: RunEvent[] = [];
  /** What alice was needed for, and when, in seconds from the start. */
  const needed: { at: number; what: string; words: string }[] = [];
  const need = (what: string, words: string) => needed.push({ at: Math.round((Date.now() - started) / 1000), what, words });
  const handled = new Set<number>();
  let after = 0;
  let asleep = false;
  let messaged = 0;
  let approved = 0;
  let last: any = null;
  while (last === null) {
    // Long enough for the approval, and no longer: an agent that hasn't noticed it by then won't.
    if (Date.now() - started > mostMs || (approved !== 0 && Date.now() - approved > noticeS * 1000)) {
      keep('events.json', events);
      keep('world.json', await systemsState());
      keep('result.json', { wrong: ['it never ended'], needed, skill, noticed_s: null, to_message_s: messaged === 0 ? null : Math.round((messaged - started) / 1000), usage: events.filter((e) => e.kind === 'usage').at(-1)?.detail });
      throw new Error(`the run didn't end in time; its events: ${JSON.stringify(events.map((e) => `${e.kind}: ${e.text}`))}\n${await diagnosis()}`);
    }
    const page = await call(alice, 'GET', `/runs/${run}/events?after=${after}&wait_ms=2000`);
    expect(page.status, JSON.stringify(page.body)).toBe(200);
    events.push(...(page.body.events as RunEvent[]));
    after = page.body.after as number;
    for (const e of events) {
      if (handled.has(e.seq)) continue;
      handled.add(e.seq);
      if (e.kind === 'asking') {
        const said = (await card.getByTestId('app-runs-run-said').textContent({ timeout: 15_000 })) ?? '';
        need('reply', said);
        await shot('asks');
        await card.getByTestId('app-run-reply').fill(answer(said));
        await card.getByTestId('app-run-reply-send').click();
      } else if (e.kind === 'lease' && e.detail['state'] === 'paused') {
        need('desktop', String(e.detail['request']?.reason ?? ''));
        await signIn(alice, card, shot);
      } else if (e.kind === 'confirmation') {
        need('confirm', e.text);
        await expect(card.getByTestId('app-runs-run-confirm')).toBeVisible({ timeout: 15_000 });
        await shot('confirm');
        // bob is quicker than she is: the agent's page still says that it waits on him.
        if (approveS === 0 && approved === 0 && /^person\.message: to bob/.test(e.text)) {
          await approve(b, null);
          approved = Date.now();
        }
        await card.getByTestId('app-runs-run-confirm').click();
      } else if (e.kind === 'sleeping' && !asleep) {
        asleep = true;
        await expect(card.or(alice.locator(`[data-testid="app-home-run"][data-run="${run}"]`)).first()).toBeVisible({ timeout: 15_000 });
        await shot('waits');
      }
    }
    if (messaged === 0 && (await chat(bobTeams)).some((m) => m.card !== null)) messaged = Date.now();
    if (messaged !== 0 && approved === 0 && Date.now() - messaged > approveS * 1000) {
      await approve(b, bobTeams);
      approved = Date.now();
    }
    if (['done', 'failed', 'stopped', 'budget', 'killed'].includes(page.body.run.state as string) && events.some((e) => e.kind === 'ended')) last = page.body.run;
  }
  const ended = Date.now();
  await alice.waitForTimeout(1000);
  await shot('ended');
  const world = await systemsState();
  const said = events.map((e) => `${e.kind}: ${e.text}`);
  const secs = (from: number, to: number) => (from === 0 ? null : Math.round((to - from) / 1000));
  const filed = Object.values(world.changes).filter((c) => c.service !== 'ledger');
  const wrong = judged ? judged(world, last) : verdict(filed, world, last, approved, ended, (await chat(bobTeams)).filter((m) => m.card !== null), await told(aliceTeams));
  const result = {
    wrong, state: last.state, summary: last.summary, seconds: secs(started, ended), to_message_s: secs(started, messaged || ended), noticed_s: secs(approved, ended),
    turns: events.filter((e) => e.kind === 'usage').length, usage: last.usage ?? null, needed, skill, wakes: events.filter((e) => e.kind === 'woke').length,
  };
  keep('events.json', events);
  keep('world.json', world);
  keep('result.json', { ...result, run: last });
  if (REAL) console.log(`the run's steps:\n${said.join('\n')}\nthe result: ${JSON.stringify(result, null, 1)}`);
  return { ...result, said };
}

/** alice opens the desktop and starts to teach: her hands on it, at a hand's pace. */
async function teaching(alice: Page) {
  await alice.goto(`${base}/app/targets/${DESK}`);
  const p = panel(alice, DESK);
  await panelOpen(p, 30_000);
  await panelDrawn(p);
  await p.getByTestId('app-session-menu').click();
  await p.getByTestId('app-session-menu-teach').click();
  await expect(p.getByTestId('app-teach-count')).toBeVisible();
  // A hand's pace: the page is there, and the person has seen it.
  const pause = () => alice.waitForTimeout(REAL ? 500 : 250);
  /** Does `act`, which leads to a page of the desk's, and waits until it is there. */
  const leads = async (page: string, act: () => Promise<void>) => {
    const before = readyCount(page);
    await act();
    await expect.poll(() => readyCount(page), { timeout: 20_000, message: `no page ${page}` }).toBeGreaterThan(before);
    await pause();
  };
  const place = async (selector: string) => {
    const at = await onDesktop(selector);
    if (at === null) throw new Error(`no ${selector} on the page`);
    return at;
  };
  const press = async (selector: string) => {
    let at = await place(selector);
    for (let n = 0; at.y > 770 && n < 20; n++) {
      const middle = await panelPoint(p, 640, 500);
      await alice.mouse.move(middle.x, middle.y);
      await alice.mouse.wheel(0, 240);
      await pause();
      at = await place(selector);
    }
    const on = await panelPoint(p, at.x, at.y);
    await alice.mouse.click(on.x, on.y);
    await pause();
  };
  const type = async (text: string) => {
    await typeKeys(alice, text);
    await pause();
  };
  const key = async (chord: string) => {
    await alice.keyboard.press(chord);
    await pause();
  };
  const open = (page: string, route: string) =>
    leads(page, async () => {
      await key('Control+l');
      await type(`${sys.url}${route}`);
      await alice.keyboard.press('Enter');
    });
  await panelPoint(p, 640, 400).then((at) => alice.mouse.click(at.x, at.y));
  return { p, pause, leads, press, type, key, open };
}

/** alice confirms ledger's weekly report by hand, teaching, and stops: the dialog, as she leaves it
 * before Draft the skill. She says no word of which report it is. */
export async function demonstrateWeekly(alice: Page, shot: Shot, keep: Keep): Promise<{ dialog: Locator }> {
  const { p, leads, press, type, open } = await teaching(alice);
  await open('weekly', '/weekly/');
  await press('#service');
  await type('ledger');
  await leads('weekly-list', () => press('main form button'));
  await leads('weekly-report', () => press('.open'));
  await press('#number');
  await type('R-118');
  await press('#total');
  await type('1,240.50');
  await leads('weekly-report', () => press('main form button'));
  await shot('teaching');
  await p.getByTestId('app-teach-stop').click();
  const dialog = alice.getByTestId('app-teach-dialog');
  await expect(dialog.getByTestId('app-teach-seen')).toBeFocused({ timeout: 600_000 });
  await alice.keyboard.press('Tab');
  await alice.keyboard.press('Enter');
  const boxes = dialog.getByTestId('app-teach-secret');
  for (let i = 0; i < (await boxes.count()); i++) if (await boxes.nth(i).isChecked()) await boxes.nth(i).press('Space');
  await dialog.getByTestId('app-teach-about').fill("How I confirm a service's weekly report.");
  const step = dialog.getByTestId('app-teach-step').filter({ hasText: 'Type “ledger”' });
  await expect(step).toHaveCount(1);
  await step.getByTestId('app-teach-input').fill('service');
  keep('steps.txt', (await dialog.getByTestId('app-teach-step-text').allTextContents()).join('\n'));
  await shot('taught');
  return { dialog };
}

/** alice files ledger 2.3.1's change by hand on the desktop, teaching, and stops: the dialog, as she
 * leaves it before Draft the skill. */
export async function demonstrate(alice: Page, shot: Shot, keep: Keep): Promise<{ dialog: Locator; steps: string[]; secrets: string[]; presses: Record<string, number>; listed_s: number }> {
  const { p, pause, leads, press, type, key, open } = await teaching(alice);
  const u = sys.users['alice']!;
  await open('login', '/desk/new');
  await press('#user');
  await type('alice');
  await key('Tab');
  await type(u);
  await leads('new', () => press('button'));
  await press('#short_description');
  await type('Deploy ledger 2.3.1');
  await press('#service');
  await type('ledger');
  await press('#version');
  await type('2.3.1');
  await press('#reason');
  await type('Closes months with no entries (LED-88).');
  await leads('chg', () => press('main form button'));
  await press('#task_implementation');
  await type(TASKS.implementation);
  await press('#task_backout');
  await type(TASKS.backout);
  await press('#task_test');
  await type(TASKS.test);
  await leads('chg', () => press('form[action$=tasks] button'));
  await open('ci', '/ci/ledger');
  await press('#report');
  await open('sbom', '/sbom/ledger');
  await press('#sbom');
  await open('sec-new', '/sec/new');
  await press('#change');
  await type('CHG0001');
  await key('Tab');
  await type('Y');
  await key('Tab');
  await type('Y');
  await leads('sec', () => press('main form button'));
  await open('chg', '/desk/CHG0001');
  for (const [input, file] of [['#evidence', 'report.xml'], ['#sbom', 'sbom.spdx.json']] as const) {
    const taken = readyCount('chg-file');
    await press(input);
    await alice.waitForTimeout(1500);
    await type(`~/Downloads/${file}`);
    await key('Alt+o');
    await expect.poll(() => readyCount('chg-file'), { timeout: 20_000, message: `no ${file} chosen` }).toBeGreaterThan(taken);
    await pause();
  }
  await press('#security_check');
  await type('SEC-0001');
  await leads('chg', () => press('form[action$=attachments] button'));
  await leads('submit', () => press('#review'));
  await leads('chg', () => press('main form button'));
  await shot('teaching');
  const stopped = Date.now();
  await p.getByTestId('app-teach-stop').click();

  // What she did, in the dialog: its words, its inputs.
  const dialog = alice.getByTestId('app-teach-dialog');
  await expect(dialog.getByTestId('app-teach-draft')).toBeVisible({ timeout: REAL ? 600_000 : 30_000 });
  const listed_s = Math.round((Date.now() - stopped) / 1000);
  // All she typed is a secret. She unticks what the screen showed with one press, reads it, and puts
  // right what it took wrong: all but her password, the third, is no secret.
  const texts = dialog.getByTestId('app-teach-step-text');
  expect((await texts.allTextContents()).filter((s) => s.startsWith('Type') && s !== 'Type a secret: ••••••')).toEqual([]);
  const boxes = dialog.getByTestId('app-teach-secret');
  const all = await boxes.count();
  await shot('listed');
  await expect(dialog.getByTestId('app-teach-seen')).toBeFocused();
  await alice.keyboard.press('Tab');
  await alice.keyboard.press('Enter');
  let righted = 0;
  for (let i = 0; i < all; i++) {
    if ((await boxes.nth(i).isChecked()) === (i === 2)) continue;
    await boxes.nth(i).press('Space');
    righted++;
  }
  // Presses from Stop to the draft, but for the words and the inputs' names: while the screen alone
  // decided, with each unticked by itself, and now, where the keyboard takes a Tab to the button;
  // Draft the skill among them.
  const presses = { screen_decided: righted + 1, each_by_itself: all, one_press: righted + 2, one_press_by_keys: righted + 3 };
  const steps = await texts.allTextContents();
  await dialog.getByTestId('app-teach-about').fill(ABOUT);
  for (const [value, input] of [['ledger', 'service'], ['2.3.1', 'version'], ['Closes months with no entries (LED-88).', 'reason']]) {
    const step = dialog.getByTestId('app-teach-step').filter({ hasText: `Type “${value}”` });
    await expect(step, `the step that typed ${value}`).toHaveCount(1);
    await step.getByTestId('app-teach-input').fill(input!);
  }
  const secrets = await dialog.getByTestId('app-teach-step').filter({ has: alice.locator('[data-testid="app-teach-secret"]:checked') }).getByTestId('app-teach-step-text').allTextContents();
  await shot('taught');
  expect(secrets).toEqual(['Type a secret: ••••••']);
  // What she typed is never a step's words where it is the password.
  expect(steps.filter((s) => s.includes(u))).toEqual([]);
  keep('steps.txt', steps.join('\n'));
  return { dialog, steps, secrets, presses, listed_s };
}

/** alice teaches the change request, has the model draft the skill, answers it and saves it. */
export async function teach(alice: Page, shot: Shot, keep: Keep): Promise<Record<string, unknown>> {
  const u = sys.users['alice']!;
  const { dialog, steps, secrets, presses, listed_s } = await demonstrate(alice, shot, keep);
  const asked = Date.now();
  // It goes once the screens were searched for her password: as long as the draft may take, below.
  const request = alice.waitForRequest('**/api/v1/skill-drafts', { timeout: 300_000 });
  await dialog.getByTestId('app-teach-draft').click();
  expect((await request).postData()?.includes(u), 'her password in what is sent').toBe(false);
  const edit = alice.getByTestId('app-skills-edit-dialog');
  await expect(edit.getByTestId('app-skills-edit-name')).toBeVisible({ timeout: 300_000 });
  const drafted_s = Math.round((Date.now() - asked) / 1000);
  const first = await edit.getByTestId('app-skills-edit-instructions').inputValue();
  await shot('draft');
  // Its questions, answered; and the skill written again with them.
  const answers = edit.getByTestId('app-skills-edit-answer');
  const questions: string[] = [];
  for (let n = 0; n < (await answers.count()); n++) {
    const question = (await answers.nth(n).evaluate((e) => (e as HTMLTextAreaElement).labels?.[0]?.textContent)) ?? '';
    questions.push(`${question} — ${answerTo(question)}`);
    await answers.nth(n).fill(answerTo(question));
  }
  if (questions.length > 0) {
    await edit.getByTestId('app-skills-edit-write').click();
    await expect(edit.getByTestId('app-skills-edit-write')).toBeEnabled({ timeout: 300_000 });
    await expect(edit.getByTestId('app-skills-edit-undo')).toBeVisible({ timeout: 300_000 });
    await shot('rewritten');
  }
  const written_s = Math.round((Date.now() - asked) / 1000);
  const instructions = await edit.getByTestId('app-skills-edit-instructions').inputValue();
  await edit.getByTestId('app-skills-save').click();
  await expect(alice.getByTestId('app-skills-status')).toContainText('Created', { timeout: 15_000 });
  await shot('skill');
  keep('skill.md', `${questions.join('\n')}\n\n--- first\n${first}\n\n--- saved\n${instructions}\n`);
  return { steps: steps.length, secrets, presses, listed_s, drafted_s, written_s, questions: questions.length };
}

/** alice, from the run's card on home: takes the desktop over, signs in to the desk where the page
 * asks, hands back, and goes home. */
async function signIn(alice: Page, card: Locator, shot: Shot): Promise<void> {
  await expect(card.getByTestId('app-runs-run-watch')).toBeVisible({ timeout: 15_000 });
  await shot('asks-for-her');
  await card.getByTestId('app-runs-run-watch').click();
  const w = alice.locator('[data-testid^="app-panel-join."]');
  await expect(w.getByTestId('app-session-status')).toHaveText('Open', { timeout: 15_000 });
  await panelDrawn(w);
  await alice.waitForTimeout(500);
  await shot('its-desktop');
  await w.getByTestId('app-lease-take-over').click();
  await expect(w.getByTestId('app-lease-state')).toHaveText('You are in control.', { timeout: 15_000 });
  const user = await onDesktop('#user').catch(() => null);
  if (user !== null) {
    const pages = () => ['new', 'chg', 'submit'].reduce((n, x) => n + readyCount(x), 0);
    const before = pages();
    const at = await panelPoint(w, user.x, user.y);
    await alice.mouse.click(at.x, at.y);
    await typeKeys(alice, 'alice');
    await alice.keyboard.press('Tab');
    await typeKeys(alice, sys.users['alice']!);
    await alice.keyboard.press('Enter');
    await expect.poll(pages, { timeout: 15_000 }).toBeGreaterThan(before);
  }
  await shot('signed-in');
  await w.getByTestId('app-lease-hand-back').click();
  await expect(w.getByTestId('app-lease-state')).not.toHaveText('You are in control.', { timeout: 15_000 });
  await alice.goto(`${base}/app/`);
}

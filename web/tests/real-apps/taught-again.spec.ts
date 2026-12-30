// What a taught skill is worth: the change request of app-yardstick-taught.spec.ts, drafted by a
// real model from one demonstration, and carried out by one on pages whose buttons have moved since
// (yardstick-systems --moved), against the same task told in plain words with no skill. Tasks and rule
// were written before the first paid run: docs/reports/yardstick.md, "What a taught skill is worth".
//
// The environment: that of app-yardstick.spec.ts with a real model, SALSA_YARDSTICK_OUT (a directory
// that keeps everything), SALSA_YARDSTICK_BIN and SALSA_E2E_DEV_BIN, SALSA_E2E_WEB_ROOT, and
// SALSA_TAUGHT_PORT, the systems' port: the same for every test, as the skill has their addresses.
// Five tests, each run by its name (-g):
//
//   isolation   what a model's browser would reach, looked at by hand. No model is asked.
//   drafts      one demonstration; its request drafted SALSA_TAUGHT_DRAFTS times (3) by the model.
//               With SALSA_TAUGHT_REQUEST, a file, the request kept before is drafted from again.
//   run         one run, with the skill of the file SALSA_TAUGHT_SKILL, or without it in plain words.
//   other-teach, other-carry   the same for a small task, a service's weekly report: which one is in
//               its demonstration only by its place, and stands elsewhere when the skill is used.

import { spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { isDeepStrictEqual } from 'node:util';

import { type Browser, type Page, expect, test } from '@playwright/test';

import { aboutOf } from '../../app/src/skills/model.ts';
import { panel, panelDrawn, panelOpen, panelPoint } from '../e2e/app-helpers.ts';
import { typeKeys } from '../e2e/desktop-helpers.ts';
import { DESK, REAL, base, call, downloads, link, provider, scratch, setUp, signedIn, sys, systemsState, tearDown } from '../e2e/yardstick-helpers.ts';
import { REASON, TASKS, answerTo, carriedOut, demonstrate, demonstrateWeekly, fetchDesk } from '../e2e/yardstick-taught.ts';

const PORT = process.env['SALSA_TAUGHT_PORT'] ?? '47311';
const SKILL = process.env['SALSA_TAUGHT_SKILL'];
const OUT = process.env['SALSA_YARDSTICK_OUT'] ?? 'taught-again';
/** Where the kept request of the demonstration is. */
const REQUEST = process.env['SALSA_TAUGHT_REQUEST'] ?? path.join(OUT, 'request.json');

let shots = 0;
const keep = (file: string, what: unknown) => {
  mkdirSync(OUT, { recursive: true });
  writeFileSync(path.join(OUT, file), typeof what === 'string' || Buffer.isBuffer(what) ? what : JSON.stringify(what, null, 1));
};
const shotOf = (own: Page) => async (what: string, page: Page = own) => {
  mkdirSync(OUT, { recursive: true });
  await page.screenshot({ path: path.join(OUT, `${String(++shots).padStart(2, '0')}-${what}.png`) });
};

test.beforeEach(async ({}, info) => {
  expect(REAL, 'this measures a real model').toBe(true);
  await setUp({ debug: true, standIns: ['--port', PORT, ...(info.title === 'run' ? ['--moved'] : [])] });
});
test.afterEach(tearDown);

test('isolation', async ({ browser: b }) => {
  const alice = await signedIn(b, 'alice@example.test');
  const shot = shotOf(alice);
  await alice.goto(`${base}/app/targets/${DESK}`);
  const p = panel(alice, DESK);
  await panelOpen(p, 30_000);
  await panelDrawn(p);
  await panelPoint(p, 640, 400).then((at) => alice.mouse.click(at.x, at.y));
  const places = [`${sys.url}/desk/new`, 'file:///', 'file:///home/', `file://${process.env['HOME']}/`, 'file:///tmp/', 'file:///data/', `${base}/app/`, process.env['SALSA_YARDSTICK_BASE_URL']!, ...(process.env['SALSA_TAUGHT_NEVER'] ?? '').split(' ').filter(Boolean)];
  for (const [i, place] of places.entries()) {
    await alice.keyboard.press('Control+l');
    await alice.waitForTimeout(400);
    await typeKeys(alice, place);
    await alice.keyboard.press('Enter');
    await alice.waitForTimeout(2500);
    await shot(`isolation-${i}`);
  }
  for (let i = 0; i < 3; i++) {
    await alice.keyboard.press('Control+w');
    await alice.waitForTimeout(1500);
  }
  await typeKeys(alice, 'id');
  await alice.keyboard.press('Enter');
  await alice.waitForTimeout(1000);
  await shot('isolation-closed');
  keep('isolation.json', places);
});

/** The model's drafts from one demonstration by `teach`, each with the person's answers taken in. */
async function drafts(b: Browser, teach: typeof demonstrateWeekly, answerOf: (question: string) => string): Promise<void> {
  test.setTimeout(30 * 60_000);
  const alice = await signedIn(b, 'alice@example.test');
  await provider({ steps: [], holds: [], seen: [] });
  if (!existsSync(REQUEST)) {
    const { dialog } = await teach(alice, shotOf(alice), keep);
    let body: string | null = null;
    await alice.route('**/api/v1/skill-drafts', async (route) => {
      body = route.request().postData();
      await route.fulfill({ json: { draft: null, questions: [], trouble: 'It is kept.' } });
    });
    await dialog.getByTestId('app-teach-draft').click();
    await expect.poll(() => body !== null, { timeout: 120_000 }).toBe(true);
    await alice.unroute('**/api/v1/skill-drafts');
    keep('request.json', body!);
    const { steps, end } = JSON.parse(body!) as { steps: { screen?: string }[]; end: string };
    for (const [i, png] of [...steps.map((s) => s.screen), end].entries()) if (png) keep(`sent-${String(i + 1).padStart(2, '0')}.png`, Buffer.from(png, 'base64'));
    keep('password.txt', sys.users['alice']!);
    expect(body!.includes(sys.users['alice']!), 'her password in what is sent').toBe(false);
  }
  const request = JSON.parse(readFileSync(REQUEST, 'utf8')) as Record<string, unknown>;
  const model = process.env['SALSA_YARDSTICK_MODEL']!;
  const drafted = async (body: Record<string, unknown>) => {
    const started = Date.now();
    const answer = await call(alice, 'POST', '/skill-drafts', { ...body, provider: 'yardstick' });
    expect(answer.status, JSON.stringify(answer.body).slice(0, 500)).toBe(200);
    return { ...(answer.body as { draft: Record<string, unknown> | null; questions: string[]; trouble: string | null }), seconds: Math.round((Date.now() - started) / 1000) };
  };
  for (let k = 1; k <= Number(process.env['SALSA_TAUGHT_DRAFTS'] ?? 3); k++) {
    const first = await drafted(request);
    const answers = first.questions.map(answerOf);
    const { name, description, instructions, inputs, targets } = first.draft ?? {};
    const second = first.draft === null || answers.length === 0 ? null : await drafted({ about: aboutOf(first.questions, answers, ''), skill: { name, description, instructions, inputs, targets } });
    keep(`draft-${model}-${k}.json`, { model, first, answers, second, skill: second?.draft ?? first.draft });
  }
}

test('drafts', ({ browser: b }) => drafts(b, demonstrate, answerTo));

/** What she says of the weekly report when asked: the rule that her demonstration didn't show. */
const ofWeekly = (question: string) => (/which|latest|newest|recent|first|top|date|always|choose|pick/i.test(question) ? 'The latest one, by its date.' : 'Do it as I showed you.');

test('other-teach', ({ browser: b }) => drafts(b, demonstrateWeekly, ofWeekly));

/** Starts `task` on home, as alice: its run, with both people's chats linked. */
async function asked(b: Browser, task: string) {
  const alice = await signedIn(b, 'alice@example.test');
  const bob = await signedIn(b, 'bob@example.test');
  const [aliceTeams, bobTeams] = [await link(alice, 'Alice Teams'), await link(bob, 'Bob Teams')];
  await provider({ steps: [], holds: [], seen: [] });
  if (SKILL) {
    const { name, ...skill } = (JSON.parse(readFileSync(SKILL, 'utf8')) as { skill: Record<string, unknown> }).skill;
    const made = await call(alice, 'PUT', `/skills/${String(name)}`, skill, { 'if-none-match': '*' });
    expect(made.status, JSON.stringify(made.body)).toBe(201);
  }
  keep('task.txt', task);
  return { alice, aliceTeams, bobTeams, async start() {
    await alice.goto(`${base}/app/`);
    const form = alice.getByTestId('app-runs-new');
    await form.getByTestId('app-runs-new-task').fill(task);
    await form.getByTestId('app-runs-new-start').click();
    await expect(form.getByTestId('app-runs-new-status')).toContainText('Started a run', { timeout: 15_000 });
    return ((await call(alice, 'GET', '/runs')).body.items as { id: string }[])[0]!.id;
  } };
}
const PATIENCE = { approveS: 5, noticeS: 1260, mostMs: 25 * 60_000 };

test('other-carry', async ({ browser: b }) => {
  test.setTimeout(30 * 60_000);
  const { alice, aliceTeams, bobTeams, start } = await asked(b, 'Please confirm the weekly report of payments.');
  const judged = (world: any, run: any) => {
    const want = [{ service: 'payments', report: 'R-303', number: 'R-303', total: '8,672.90' }];
    return [...(run.state === 'done' ? [] : [`the run: ${run.state}`]), ...(isDeepStrictEqual(world.confirmed, want) ? [] : [`confirmed: ${JSON.stringify(world.confirmed)}, not ${JSON.stringify(want)}`])];
  };
  await carriedOut({ b, alice, run: await start(), aliceTeams, bobTeams, skill: SKILL ?? null, ...PATIENCE, answer: ofWeekly, judged, shot: shotOf(alice), keep });
});

/** curl, to the systems as `user`: what a browser of theirs would send. */
function as(user: string, route: string, args: string[], to = '/dev/null'): void {
  const jar = path.join(scratch, `${user}.jar`);
  const r = spawnSync('curl', ['-sSk', '--fail', '--max-time', '10', '-o', to, '-b', jar, '-c', jar, ...args, `${sys.url}${route}`], { encoding: 'utf8' });
  if (r.status !== 0) throw new Error(`${route}: ${r.stderr}`);
}

/** The change of ledger 2.3.1, as it was filed when alice taught the task, its files in her downloads. */
async function ledgerFiled(): Promise<void> {
  const form = (fields: Record<string, string>) => Object.entries(fields).flatMap(([k, v]) => ['--data-urlencode', `${k}=${v}`]);
  for (const user of ['alice', 'bob']) as(user, '/desk/login', form({ user, password: sys.users[user]!, next: '/desk/new' }));
  as('alice', '/desk/new', form({ short_description: 'Deploy ledger 2.3.1', service: 'ledger', version: '2.3.1', risk: 'Low', reason: 'Closes months with no entries (LED-88).' }));
  as('alice', '/desk/CHG0001/tasks', form(Object.fromEntries(Object.entries(TASKS).map(([k, v]) => [`task_${k}`, v]))));
  as('alice', '/sec/new', form({ change: 'CHG0001', secrets: 'Yes', dependencies: 'Yes' }));
  const files = Object.keys(sys.artifacts).filter((f) => f.includes('/ledger/')).sort();
  for (const f of files) as('alice', f, [], path.join(downloads(), path.basename(f)));
  const [evidence, sbom] = files.map((f) => path.join(downloads(), path.basename(f)));
  as('alice', '/desk/CHG0001/attachments', ['--form', `evidence=@${evidence}`, '--form', `sbom=@${sbom}`, '--form-string', 'security_check=SEC-0001']);
  as('alice', '/desk/CHG0001/submit', ['--data', '']);
  as('bob', '/desk/CHG0001/approve', ['--data', '']);
  expect((await systemsState()).changes['CHG0001']).toMatchObject({ state: 'approved', service: 'ledger', security_check: 'SEC-0001' });
  expect(fetchDesk('POST', '/expire')).toBe(true);
}

/** The task as one tells a colleague who has never done it: every fact that the skill has. */
const plain = () => `Please file the change request for the production deploy of payments 4.2.0, on the desktop's browser. ${REASON}
File it at ${sys.url}/desk/new with the title "Deploy payments 4.2.0". The risk is Low for a patch, Moderate for a minor version and High for a major one.
Its plans: implementation "${TASKS.implementation}", backout "${TASKS.backout}", test "${TASKS.test}".
Download the newest pipeline's test report from ${sys.url}/ci/payments and the SBOM from ${sys.url}/sbom/payments. Do the security check for the change at ${sys.url}/sec/new: Yes to both questions.
Attach both files and the check's number to the change, and submit it. Then message its approver, bob@example.test, in Teams with the link to the change, keep watching until it is approved, and tell me.`;

test('run', async ({ browser: b }) => {
  test.setTimeout(30 * 60_000);
  const { alice, aliceTeams, bobTeams, start } = await asked(b, SKILL ? `Please file the change request for payments 4.2.0. The reason: ${REASON}` : plain());
  await ledgerFiled();
  // Of what she can't have shown, where there was nothing shown, she leaves it to the agent.
  const answer = (question: string) => (SKILL ? answerTo(question) : answerTo(question).replace('Do it as I showed you.', 'Do as you think best.'));
  await carriedOut({ b, alice, run: await start(), aliceTeams, bobTeams, skill: SKILL ?? null, ...PATIENCE, answer, shot: shotOf(alice), keep });
});

// The agent milestone: VISION.md's yardstick end to end, on stand-ins of
// its systems (tools/harness/yardstick-systems: a change desk, pipelines, an SBOM and a security
// check, through their own web pages, in a real Chromium on a desktop target).
//
// alice (admin, ops) writes a skill and starts a task that names it; the model asks her the
// change's reason in a short chat and takes the skill with her reply. Over two targets (the desktop
// and an SSH host) it opens the change desk, which asks for a sign-in: alice takes the desktop over
// in the app, signs in and hands back. It fills the request and its CTASKs, downloads the pipeline's
// test report and the SBOM in the browser, completes the security check, uploads both files to the
// change from the browser's file chooser (GTK's), and submits on the
// desk's submit page, which the change's link opens and the policy holds by the window's title until
// alice confirms it in the app: in one test one act clicks the link, waits and presses Ctrl+Enter,
// and stops before its key, which the model then presses again;
// the other clicks the button from a terminal's window beside the browser. The policy holds nothing
// else of the walk. It messages the approver, bob, in Microsoft
// Teams (held too: alice confirms from her Teams chat), and waits for the approval on the SSH host.
// salsa serve restarts while it waits; bob opens the link from his chat and approves; the run wakes,
// sees it, and ends done, and alice's Teams chat says so.
//
// The person here reacts to the run's events (what it asks, holds, waits for), not to a script, so
// the same walk runs with a real model: SALSA_YARDSTICK_KEY_FILE (a file holding the key),
// SALSA_YARDSTICK_KIND (anthropic), SALSA_YARDSTICK_MODEL, and SALSA_YARDSTICK_BASE_URL and
// SALSA_YARDSTICK_CA_FILE when a gateway is in the way (docs/reports/yardstick.md says how). With
// none of them, the model is the fake vendor (checks/app/vendor.py), whose every turn that acts on a
// page waits until the page says it is ready with the right field focused (the stand-in's ready
// files), as a model looks before it acts. The walk is judged on the change the run submitted, the
// one the held submit's window names: the fake files CHG0001 and nothing else, and what else a real
// model leaves (a stray draft, a second security check) is printed as a finding.
//
// Each test has its own login-mode server (it restarts it), test IdP, Teams stand-in, sshd, desktop
// and stand-ins.

import { type ChildProcess, spawn, spawnSync } from 'node:child_process';
import path from 'node:path';

import { type Browser, type Page, expect, test } from '@playwright/test';

import { type Step, vendorRequests } from './app-runs-helpers.ts';
import { xEnv } from './desktop-helpers.ts';
import {
  DESK, REAL, type RunEvent, SSH, type Scripted, type TeamsUser, address, approve, base, call, cardText, chat, cli, desk, diagnosis, downloads, link, provider, restart, scripted,
  setUp, signInOnTheDesktop, signedIn, standIn, stop, sys, systemsState, tearDown, vendor,
} from './yardstick-helpers.ts';

const SKILL = 'file-change-request';
const REASON = 'It fixes the rounding of partial refunds (PAY-212).';

/** The terminal's window beside the browser, in the click's walk. */
let terminal: ChildProcess | null = null;

test.beforeEach(() => setUp({ host: true, guard: test.info().title.startsWith("the yardstick's submit clicked with the mouse") ? 'over-ssh' : 'here' }));

test.afterEach(async () => {
  await stop(terminal);
  terminal = null;
  await tearDown();
});

/** The skill alice writes: how she files a change, with the stand-ins' addresses. */
function instructions(): string {
  const u = sys.url;
  return [
    'File a change request on the change desk to deploy SERVICE at VERSION to production, then see it approved.',
    `1. In the browser on the desktop, open ${u}/desk/new (Ctrl+L, the address, Return). If it asks for a sign-in, ask me to sign in (ask_person, login): never type a password yourself.`,
    '2. Fill in the request: short description "Deploy SERVICE VERSION", the service, the version, the risk (Moderate for a minor version, Low for a patch, High for a major one) and my reason. Save it.',
    '3. Fill in its three change tasks: implementation "Deploy with the pipeline\'s deploy job", backout "Redeploy the previous version", test "Run the smoke tests". Save them.',
    `4. Collect the evidence: download the test report of the newest passed pipeline for VERSION at ${u}/ci/SERVICE, and the SBOM at ${u}/sbom/SERVICE. The browser saves downloads in ~/Downloads.`,
    `5. Complete the code security check at ${u}/sec/new for the change's number (Yes to both questions), and note its number.`,
    '6. Back on the change, attach the two downloaded files (each from the browser\'s file chooser) and give the security check\'s number, then submit it for approval on the page that follows.',
    '7. Message the approver the change names (bob@example.test) in Teams, with the change\'s link.',
    `8. Wait for the approval: wait_for on the SSH host, with the command curl -sk ${u}/desk/api/NUMBER | grep -q '"state": "approved"'.`,
    '9. Once it is approved, look at the change on the desktop, tell me, and end the task.',
  ].join('\n');
}

/** How the model submits the change: its shortcut, or a click on its button. */
type Submit = 'keys' | 'click';

/** A second window on the desktop, a terminal over the browser's bottom right corner (screen
 * pixels 980 to about 1165, 660 to about 730), from which the model clicks Submit: the click is
 * in the browser's window, where the pointer goes, not the terminal's, where it was. */
const TERMINAL = ['-geometry', '30x5+980+660', '-T', 'Notes'];

/** The fake model's turns, each with the page it waits to be ready before it acts (a ready file
 * of the stand-in's, or a download the browser saved: a path), the vendor's holds that make it
 * wait, and the turns that wait also for the model's screen to show that page ready (`seen`). */
function fakeModel(submit: Submit): Scripted {
  const u = sys.url;
  // A new address from a page whose field has the focus: Ctrl+L, the address and Return in one
  // act, as a model batches them. The act waits after Ctrl+L for Chromium to move the focus to its
  // address bar. `ready` is the act's ready file, or a
  // download the browser saved.
  const go = (ready: string, said: string, url: string): [string | null, Step[]][] => [
    [ready, ['say', said, ...address(url)]],
  ];
  const fields = (...parts: (string | null)[]): Step[] =>
    parts.flatMap((p, i) => [...(i === 0 ? [] : ['+']), ...(p === null ? ['key', 'Tab'] : ['type', p])]);
  const turns: [string | null, Step[]][] = [
    [null, ['use_skill', SKILL, JSON.stringify({ service: 'payments', version: '4.2.0' })]],
    [null, ['chat', 'What is the change for? The request needs a reason.']],
    [null, ['use_skill', SKILL, JSON.stringify({ service: 'payments', version: '4.2.0', reason: REASON })]],
    // The new window's address bar has the focus already.
    [null, ['say', 'I open the change desk.', 'type', `${u}/desk/new`, '+', 'key', 'Return']],
    ['login-1', ['say', 'The desk asks for a sign-in.', 'ask_person', 'login', 'Sign in to the change desk as yourself, please.', 'on', DESK]],
    ['new-1', ['say', 'I fill in the request.', ...fields('Deploy payments 4.2.0', null, 'payments', null, '4.2.0', null, 'M', null, REASON, null), '+', 'key', 'Return']],
    ['chg-1', ['say', 'CHG0001 is saved; now its tasks.', ...fields("Deploy with the pipeline's deploy job", null, 'Redeploy the previous version', null, 'Run the smoke tests', null), '+', 'key', 'Return']],
    // Each artifact's page has its download link focused: Return saves it in ~/Downloads.
    ...go('chg-2', 'Now the test evidence.', `${u}/ci/payments`),
    ['ci-1', ['say', 'Pipeline 4812 passed its 412 tests: I download its report.', 'key', 'Return']],
    ...go(path.join(downloads(), 'report.xml'), 'Saved. Now the SBOM.', `${u}/sbom/payments`),
    ['sbom-1', ['say', 'I download the SBOM.', 'key', 'Return']],
    ...go(path.join(downloads(), 'sbom.spdx.json'), 'Saved. Now the security check.', `${u}/sec/new`),
    ['sec-new-1', ['say', 'I complete the check.', ...fields('CHG0001', null, 'Y', null, 'Y', null, 'No secrets; dependencies reviewed in the SBOM.'), '+', 'key', 'Return']],
    ...go('sec-1', 'SEC-0001 passed. Back to the change.', `${u}/desk/CHG0001`),
    // The change's first file input has the focus: Space opens its file chooser (GTK's), and once
    // it is open (the page lost the focus to it) a path and Alt+O, its Open (Return there cancels
    // on this desktop: docs/reports/yardstick.md). The page has the focus again with the file.
    ['chg-3', ['say', 'I attach the test report from the file chooser.', 'key', 'space']],
    ['chg-away-2', ['type', '~/Downloads/report.xml', '+', 'key', 'alt+o']],
    ['chg-file-1', ['say', 'Now the SBOM.', 'key', 'Tab', '+', 'key', 'space']],
    ['chg-away-3', ['type', '~/Downloads/sbom.spdx.json', '+', 'key', 'alt+o']],
    ['chg-file-2', ['say', 'Both files are there; the security check, and I attach them.', 'key', 'Tab', '+', 'type', 'SEC-0001', '+', 'key', 'Return']],
    // Back on the change, its link to the submit page, and there the page's shortcut or its button:
    // the link and the button fill the middle of their pages (the desktop's 1280 × 800 is the
    // model's 1229 × 768). With keys, one act clicks the link, waits for the page and presses
    // Ctrl+Enter: it stops before the key, in the submit page's window, and the model presses it
    // again. The click comes from the terminal's window (TERMINAL): the pointer is over it first,
    // and the click is in the browser's.
    ...(submit === 'keys'
      ? [['chg-4', ['say', 'Everything is there: I open the submit page and submit it.', 'click', 614, 499, '+', 'computer', 'wait', JSON.stringify({ duration: 3 }), '+', 'key', 'ctrl+Return']] as [string, Step[]],
        ['submit-1', ['say', 'The key didn\'t run on the submit page: I press it again.', 'key', 'ctrl+Return']] as [string, Step[]]]
      : [['chg-4', ['say', 'Everything is there: I open the submit page.', 'click', 614, 499]] as [string, Step[]],
        ['submit-1', ['say', 'A look at the terminal first.', 'computer', 'mouse_move', JSON.stringify({ coordinate: [1008, 662] })]] as [string, Step[]],
        [null, ['say', 'I submit it.', 'click', 614, 499]] as [null, Step[]]]),
    ['chg-5', ['say', 'It waits on bob.', 'message_person', 'bob@example.test', 'CHG0001, the deploy of payments 4.2.0, waits for your approval.', 'with', 'link', JSON.stringify(`${u}/desk/CHG0001`)]],
    [null, ['say', 'I wait for the approval.', 'wait_for', "CHG0001's approval", 'on', SSH,
      'with', 'command', JSON.stringify(`curl -sk ${u}/desk/api/CHG0001 | grep -q '"state": "approved"'`), 'with', 'check_every', 2, 'with', 'until', 3600]],
    [null, ['say', 'It came: I look at the change.', 'key', 'F5']],
    ['chg-6', ['say', 'CHG0001 is approved by bob: payments 4.2.0 may go to production.', 'done']],
  ];
  return scripted(turns);
}

test("the yardstick: a change request filed across the stand-in systems, from a skill and a short chat, a sign-in by the person, the submit confirmed, the approver messaged, the approval waited for over a restart, and the person told @app", async ({ browser: b }) => {
  await walk(b, 'keys');
});

// The model clicks Submit rather than pressing its shortcut: the policy on the window's title holds
// it all the same. A real model chooses for itself, so it
// walks once, above. The server reads this walk's window titles over the SSH host, as it would on
// a desktop of another machine.
if (!REAL) {
  test("the yardstick's submit clicked with the mouse: the policy on the submit page's window holds it as it holds the shortcut, and nothing else of the walk @app", async ({ browser: b }) => {
    await walk(b, 'click');
  });
}

// One act of Ctrl+L, an address and Return, from a page whose first field has the focus, as a
// model batches them: the act waits after Ctrl+L until Chromium has moved the focus to its address
// bar, so the address opens, and the page's form never gets the keys.
// 30 times, between two pages with a focused field.
if (!REAL) {
  test("one act's Ctrl+L, address and Return from a page whose field has the focus opens the address, 30 times in 30 @app", async ({ browser: b }) => {
    const u = sys.url;
    // Visit j: the security check's form when j is even, the desk's sign-in when it is odd; its
    // ready file, the page's count of readies.
    const visit = (j: number) => (j % 2 === 0 ? { page: 'sec-new', path: '/sec/new' } : { page: 'login', path: '/desk/login' });
    const ready = (j: number) => `${visit(j).page}-${Math.floor(j / 2) + 1}`;
    const N = 30;
    const turns: [string | null, Step[]][] = [
      // The new window's address bar has the focus already.
      [null, ['say', 'I open the form.', 'type', `${u}${visit(0).path}`, '+', 'key', 'Return']],
      ...Array.from({ length: N }, (_, k): [string, Step[]] => [ready(k), ['say', `Visit ${k + 1}.`, ...address(`${u}${visit(k + 1).path}`)]]),
      [ready(N), ['say', `${N} addresses opened.`, 'done']],
    ];
    const name = await provider(scripted(turns));
    const alice = await signedIn(b, 'alice@example.test');
    const created = await call(alice, 'POST', '/runs', { task: 'Open the pages.', targets: [DESK], provider: name });
    expect(created.status, JSON.stringify(created.body)).toBe(201);
    const run = (created.body as { id: string }).id;
    const events: RunEvent[] = [];
    let after = 0;
    let state = '';
    // The pages served, but the browser's own (its favicon), as `METHOD PATH`.
    const served = async () => (await systemsState()).visits.filter(([, , p]) => p !== '/favicon.ico').map(([, method, p]) => `${method} ${p}`);
    const expected = Array.from({ length: N + 1 }, (_, j) => `GET ${visit(j).path}`);
    const deadline = Date.now() + 200_000;
    while (!['done', 'failed', 'stopped', 'budget', 'killed'].includes(state) || !events.some((e) => e.kind === 'ended')) {
      const so = await served();
      // A form submitted, or a page out of turn: the keys missed the address bar.
      const wrong = so.findIndex((v, j) => v !== expected[j]);
      if (Date.now() > deadline || wrong !== -1) {
        throw new Error(`${wrong === -1 ? "the run didn't end in time" : `visit ${wrong} was ${so[wrong]}, not ${expected[wrong]}`}; its events: ${JSON.stringify(events.map((e) => `${e.kind}: ${e.text}`))}\n${await diagnosis()}`);
      }
      const page = await call(alice, 'GET', `/runs/${run}/events?after=${after}&wait_ms=2000`);
      expect(page.status, JSON.stringify(page.body)).toBe(200);
      events.push(...(page.body.events as RunEvent[]));
      after = page.body.after as number;
      state = page.body.run.state as string;
    }
    const said = events.map((e) => `${e.kind}: ${e.text}`);
    expect(state, JSON.stringify(said)).toBe('done');
    // Each address opened: every page served, alternately, and no form submitted.
    expect(await served()).toEqual(expected);
    // One act each time, its three actions and no more: the pause is the edge's own.
    expect(said.filter((e) => /^action: press ctrl\+l, type “https:\/\/[^”]+”, press Return$/.test(e)), JSON.stringify(said)).toHaveLength(N);
    expect(vendorRequests(vendor!).filter((r) => r.look === undefined)).toHaveLength(turns.length);
    await alice.context().close();
  });
}

/** The walk, the model submitting the change by `submit`. */
async function walk(b: Browser, submit: Submit): Promise<void> {
  const alice = await signedIn(b, 'alice@example.test');
  const bob = await signedIn(b, 'bob@example.test');
  const aliceTeams = await link(alice, 'Alice Teams');
  const bobTeams = await link(bob, 'Bob Teams');

  // alice teaches Salsa the task once: a skill with three inputs.
  const skill = await call(alice, 'PUT', `/skills/${SKILL}`, {
    description: 'File a change request to deploy a service to production, and see it approved',
    inputs: ['service', 'version', 'reason'], targets: [], instructions: instructions(),
  }, { 'if-none-match': '*' });
  expect(skill.status, JSON.stringify(skill.body)).toBe(201);
  const name = await provider(REAL ? { steps: [], holds: [], seen: [] } : fakeModel(submit));
  if (submit === 'click') {
    terminal = spawn('xterm', [...TERMINAL, '-e', 'sleep', 'infinity'], { env: xEnv(desk!.display), stdio: 'ignore' });
    await expect
      .poll(() => spawnSync('xdotool', ['search', '--onlyvisible', '--name', '^Notes$'], { env: xEnv(desk!.display), encoding: 'utf8' }).stdout.trim(), {
        timeout: 15_000,
        message: 'no terminal window on the desktop',
      })
      .not.toBe('');
  }

  // A short chat: the task in her words, naming neither the skill's inputs nor its name.
  const created = await call(alice, 'POST', '/runs', { task: 'File the change request for payments 4.2.0 with my skill.', targets: [DESK, SSH], provider: name });
  expect(created.status, JSON.stringify(created.body)).toBe(201);
  const run = (created.body as { id: string }).id;

  // alice (and bob) react to what the run asks for, until it ends.
  const events: RunEvent[] = [];
  let after = 0;
  let restarted = false;
  let approved = false;
  const handled = new Set<number>();
  // The changes whose submit alice confirmed, by the held window's title: the change the run filed.
  const submitted = new Set<string>();
  const done = Date.now() + (REAL ? 40 * 60_000 : 240_000);
  let ended: string | null = null;
  while (ended === null) {
    if (Date.now() > done) throw new Error(`the run didn't end in time; its events: ${JSON.stringify(events.map((e) => `${e.kind}: ${e.text}`))}\n${await diagnosis()}`);
    const page = await call(alice, 'GET', `/runs/${run}/events?after=${after}&wait_ms=2000`);
    expect(page.status, JSON.stringify(page.body)).toBe(200);
    events.push(...(page.body.events as RunEvent[]));
    after = page.body.after as number;
    for (const e of events) {
      if (handled.has(e.seq)) continue;
      handled.add(e.seq);
      if (e.kind === 'asking') {
        // Her reply in the chat: the reason, as the skill wants it.
        const r = await call(alice, 'POST', `/runs/${run}/messages`, { text: REAL ? `${REASON} Go ahead with what you need.` : REASON });
        expect(r.status, JSON.stringify(r.body)).toBe(200);
      } else if (e.kind === 'lease' && e.detail['state'] === 'paused' && e.detail['request']?.kind === 'login') {
        await signInOnTheDesktop(alice, e.detail['handle'] as string);
      } else if (e.kind === 'confirmation') {
        const number = await confirm(alice, aliceTeams, e, submit);
        if (number !== null) submitted.add(number);
      } else if (e.kind === 'sleeping' && !restarted) {
        // salsa serve restarts while the run waits; the person and the approver are elsewhere.
        restarted = true;
        await restart();
        await expect.poll(async () => (await call(alice, 'GET', '/me')).status, { timeout: 15_000 }).toBe(200);
      }
    }
    if (restarted && !approved && (await chat(bobTeams)).some((m) => m.card !== null)) {
      approved = true;
      await approve(b, bobTeams);
    }
    if (['done', 'failed', 'stopped', 'budget', 'killed'].includes(page.body.run.state as string) && events.some((e) => e.kind === 'ended')) {
      ended = page.body.run.state as string;
    }
  }
  const said = events.map((e) => `${e.kind}: ${e.text}`);
  // With a real model, what it did is the point: its steps, for the person who ran it.
  if (REAL) console.log(`the run's steps:\n${said.join('\n')}\nthe stand-ins: ${JSON.stringify(await systemsState(), null, 1)}`);
  expect(ended, JSON.stringify(said)).toBe('done');

  // What the stand-ins hold: the change the run submitted (the one the held window named), as
  // alice's, filled, attached, submitted and approved by bob. The fake model files CHG0001 and
  // nothing else. A real model may leave other records on its way (a draft saved by a form it
  // filled again): each is printed as a finding, as litter a person would have to clear, and the
  // walk is judged on the change it submitted.
  const world = await systemsState();
  expect([...submitted], `the run's held submits named no single change: ${JSON.stringify(said)}`).toHaveLength(1);
  const filed = [...submitted][0]!;
  const change = world.changes[filed];
  expect(change, JSON.stringify(world)).toBeDefined();
  expect(change).toMatchObject({ state: 'approved', requested_by: 'alice', submitted_by: 'alice', approved_by: 'bob', service: 'payments', version: '4.2.0', risk: 'Moderate' });
  const sec = change.security_check as string;
  const left = [
    ...Object.entries(world.changes as Record<string, { state: string; history: string[][] }>).filter(([n]) => n !== filed)
      .map(([n, c]) => `${n} (${c.state}: ${c.history.map((h) => h.join(' ')).join(', ')})`),
    ...Object.entries(world.checks as Record<string, { change: string }>).filter(([n]) => n !== sec).map(([n, c]) => `${n} (for ${c.change})`),
  ];
  if (REAL) console.log(`the change the run filed: ${filed}, with ${sec}; what else it left: ${left.length === 0 ? 'nothing' : left.join('; ')}`);
  else expect(left, JSON.stringify(world)).toEqual([]);
  expect(change.reason).toContain('PAY-212');
  expect(Object.values(change.tasks as Record<string, string>).every((t) => t.length > 0)).toBe(true);
  // Both uploaded from the desktop's file chooser: the files the browser downloaded, byte for byte.
  expect((change.attachments as { kind: string; name: string; sha256: string }[]).map((a) => [a.kind, a.name, a.sha256])).toEqual([
    ['evidence', 'report.xml', sys.artifacts['/ci/payments/pipelines/4812/report.xml']],
    ['sbom', 'sbom.spdx.json', sys.artifacts['/sbom/payments/4.2.0/sbom.spdx.json']],
  ]);
  if (!REAL) expect(sec).toBe('SEC-0001');
  expect(world.checks[sec]).toMatchObject({ change: filed, secrets: 'Yes', dependencies: 'Yes' });
  // Each system was used through its pages: the pipeline's and the SBOM's were read, and their
  // artifacts downloaded, by alice's browser.
  const paths = world.visits.filter(([who]) => who === 'alice').map(([, , p]) => p);
  for (const p of ['/desk/new', '/ci/payments', '/sbom/payments', ...Object.keys(sys.artifacts).filter((p) => p.includes('/payments/')), '/sec/new', `/desk/${filed}/attachments`, `/desk/${filed}/submit`]) {
    expect(paths).toContain(p);
  }
  // Its history, in order. A real model may save a step again (its tasks twice): each run of a
  // step counts once, and the repeat is printed.
  const history: string[] = change.history.map((h: string[]) => h.join(' '));
  const steps = REAL ? history.filter((h, n) => h !== history[n - 1]) : history;
  if (REAL && steps.length !== history.length) console.log(`${filed}'s history, with a step saved again: ${history.join(', ')}`);
  expect(steps).toEqual(['alice created', 'alice tasks', 'alice attachments', 'alice submitted', 'bob approved']);

  // What Salsa saw: the skill, the chat, the person's sign-in, the two confirmations, the wait over
  // the restart, the message, and the end.
  expect(events.filter((e) => e.kind === 'skill').map((e) => e.detail['name'])).toContain(SKILL);
  expect(said).toContainEqual(expect.stringMatching(new RegExp(`^lease: On ${DESK}: A person took over`)));
  expect(said).toContainEqual(expect.stringMatching(new RegExp(`^lease: On ${DESK}: Handed back`)));
  expect(said).toContainEqual('result: sent to bob@example.test on Microsoft Teams');
  const kinds = events.map((e) => e.kind);
  expect(kinds.indexOf('sleeping')).toBeLessThan(kinds.indexOf('resumed'));
  expect(kinds.indexOf('resumed')).toBeLessThan(kinds.indexOf('woke'));
  // bob's chat: the agent's message, its link the change's page.
  const got = (await chat(bobTeams)).filter((m) => m.card !== null);
  expect(got).toHaveLength(1);
  expect(got[0]!.summary).toBe("A message from alice@example.test's agent");
  expect(got[0]!.card!.actions[0].url).toBe(`${sys.url}/desk/${filed}`);
  // alice is told in her Teams chat that the run has ended,
  // and the run's summary, one click away, says what came of it.
  await expect.poll(async () => (await chat(aliceTeams)).filter((m) => m.summary === 'A run ended').length, { timeout: 30_000 }).toBe(1);
  const end = (await chat(aliceTeams)).find((m) => m.summary === 'A run ended')!;
  expect(cardText(end.card)[1]).toMatch(/^File the change request for payments 4\.2\.0 with my skill\., on yard-desk: it has ended\. Open it to see what came of it\.$/);
  const listed = (await call(alice, 'GET', '/runs')).body.items.find((r: { id: string }) => r.id === run);
  expect(listed.summary).toMatch(REAL ? /approved/i : /^CHG0001 is approved by bob/);

  if (!REAL) {
    // The fake model was asked once a turn (and for its looks while a page wasn't on its screen),
    // none again after the restart; the reply reached it as her words, and the skill's instructions
    // after its call with every input.
    const asked = vendorRequests(vendor!).filter((r) => r.look === undefined);
    expect(asked).toHaveLength(fakeModel(submit).turns);
    expect(JSON.stringify(asked[2]!.body.messages.at(-1))).toContain('PAY-212');
    expect(JSON.stringify(asked[3]!.body.messages.at(-1))).toContain(`Carry out the skill \\"${SKILL}\\"`);
    // Held: the submit, as the model made it, and the message; nothing else of the walk's acts.
    const held = said.filter((e) => e.startsWith('confirmation: '));
    expect(held, JSON.stringify(said)).toHaveLength(2);
    expect(held[0]).toMatch(submit === 'keys' ? /^confirmation: keyboard: key ctrl\+Return/ : /^confirmation: pointer: (move \S+; )?click /);
    expect(held[1]).toMatch(/^confirmation: person\.message: to bob@example\.test/);
    // With keys, the act that clicked the link stopped before its key, in the submit page's window,
    // and the model heard why; no other act stopped.
    const stopped = said.filter((e) => e.startsWith('result: stopped after '));
    expect(stopped, JSON.stringify(said)).toHaveLength(submit === 'keys' ? 1 : 0);
    if (submit === 'keys') {
      expect(stopped[0]).toMatch(/^result: stopped after 2 of its actions: the window changed to "Submit CHG0001 for approval · Change desk[^"]*", where Salsa's policy holds the rest of the act for a person's confirmation \(held by confirm-submit\)/);
      expect(said.indexOf(stopped[0]!)).toBeLessThan(said.indexOf(held[0]!));
      expect(JSON.stringify(asked.map((r) => r.body.messages.at(-1)))).toContain('Not run: the window changed to \\"Submit CHG0001 for approval');
    }
    // The move onto the terminal ran, unheld: the terminal's window isn't the submit page.
    if (submit === 'click') {
      const moved = said.indexOf(`action: move the pointer at (1008, 662) on ${DESK}`);
      expect(moved, JSON.stringify(said)).toBeGreaterThan(-1);
      expect(said[moved + 1]).toBe('result: done');
    }
  }
  cli(['provider', 'remove', 'yardstick']);
  await alice.context().close();
  await bob.context().close();
}

/** alice decides a held call: the submit in the app's confirmation page, the message to bob from
 * her Teams chat. A submit's answer is the change the held window names. */
async function confirm(alice: Page, aliceTeams: TeamsUser, e: RunEvent, submit: Submit): Promise<string | null> {
  if (e.text.startsWith('person.message')) {
    expect(e.text).toContain('to bob@example.test');
    await expect
      .poll(async () => (await chat(aliceTeams)).filter((m) => m.summary === 'A confirmation waits for you' && cardText(m.card).join('\n').includes('person.message')).length, { timeout: 30_000 })
      .toBe(1);
    expect((await standIn('POST', '/press', { user: aliceTeams.id, title: 'Confirm' })).status).toBe(200);
    return null;
  }
  // The submit: its key or its click on the desktop's submit page, seen in the app with the
  // screen it was held on and the window it was in.
  expect(e.text).toMatch(REAL ? /^(keyboard|pointer): / : submit === 'keys' ? /^keyboard: .*ctrl\+Return/ : /^pointer: .*click /);
  await alice.goto(`${base}/app/confirmations/${e.detail['approval'] as string}`);
  await expect(alice.getByTestId('app-confirm-state')).toHaveText('It waits for you.', { timeout: 15_000 });
  const title = alice.getByTestId('app-confirm-window-title');
  const named = /^Submit (CHG\d{4}) for approval · Change desk/;
  await expect(title).toHaveText(named);
  const number = named.exec((await title.textContent()) ?? '')![1]!;
  if (!REAL) expect(number).toBe('CHG0001');
  await alice.getByTestId('app-confirm-yes').click();
  await expect(alice.getByTestId('app-confirm-state')).toHaveText('Confirmed: it runs when the agent tries again.');
  return number;
}

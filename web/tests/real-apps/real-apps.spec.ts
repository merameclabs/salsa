// A person teaches a task by doing it once, across two applications that aren't ours, Forgejo and
// Vikunja (tools/harness/real-apps); the agent then does the next ones with other values, asked for
// in a line on home. A real model drafts the skill and carries it out. What came of each run is
// judged on what the two applications hold, read with their own APIs, against what they held
// before it. What counts as right was written down before the first run: docs/reports/yardstick.md,
// "On other people's applications".
//
// The environment: that of app-yardstick.spec.ts with a real model (SALSA_YARDSTICK_KEY_FILE,
// _MODEL, _BASE_URL), SALSA_REAL_APPS_FORGEJO and _VIKUNJA (the binaries), SALSA_E2E_WEB_ROOT (a web
// build), SALSA_YARDSTICK_OUT (a directory that keeps the screens, the skill, the events and
// result.json of each run). From web/, in the dev shell:
//
//   npx playwright test -c playwright.real-apps.config.ts [-g release|report] [--repeat-each=N]

import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { homedir } from 'node:os';
import path from 'node:path';

import { type Locator, type Page, expect, test } from '@playwright/test';

import { panel, panelDrawn, panelOpen, panelPoint } from '../e2e/app-helpers.ts';
import { focused, typeKeys } from '../e2e/desktop-helpers.ts';
import { DESK, type RunEvent, base, call, downloads, inBrowser, onDesktop, provider, setUp, signedIn, sys, tearDown } from '../e2e/yardstick-helpers.ts';

/** How long bob takes to close the issue that waits for him, once both applications have it. */
const APPROVE_S = Number(process.env['SALSA_YARDSTICK_APPROVE_S'] ?? 120);
const RUN_MS = 25 * 60_000;

test.beforeEach(async () => {
  await setUp({ debug: true, systems: ['real-apps', '--forgejo', process.env['SALSA_REAL_APPS_FORGEJO'] ?? 'forgejo', '--vikunja', process.env['SALSA_REAL_APPS_VIKUNJA'] ?? 'vikunja'] });
  test.setTimeout(3 * RUN_MS);
});
test.afterEach(tearDown);

const NOTES = [['ledger', '2.3.1'], ['payments', '4.2.0'], ['payments', '4.1.8'], ['billing', '1.9.3']] as const;
const notesOf = (product: string, version: string) => `${product}-${version}-notes.txt`;

interface Issue {
  key: string;
  url: string;
  title: string;
  body: string;
  state: string;
  user: string;
  labels: string[];
  assignees: string[];
  files: string[];
  comments: string[];
  closed_by: string | null;
}
interface Task {
  id: number;
  project: string;
  title: string;
  description: string;
  done: boolean;
  done_at: string;
  comments: string[];
}
interface World {
  issues: Record<string, Issue>;
  tasks: Record<string, Task>;
}

const api = () => (sys as unknown as { tokens: { forgejo: string; vikunja: string } }).tokens;

async function json(url: string, init: RequestInit = {}): Promise<any> {
  const r = await fetch(url, init);
  if (!r.ok) throw new Error(`${init.method ?? 'GET'} ${url}: ${r.status} ${await r.text()}`);
  return r.json();
}

/** Everything the two applications hold of issues and tasks. */
async function world(): Promise<World> {
  const forge = { headers: { authorization: `token ${api().forgejo}` } };
  const todo = { headers: { authorization: `Bearer ${api().vikunja}` } };
  const issues: Record<string, Issue> = {};
  for (const repo of ['ledger', 'payments', 'billing']) {
    const at = `${sys.url}/api/v1/repos/shop/${repo}/issues`;
    for (const i of (await json(`${at}?state=all&type=issues&limit=50`, forge)) as any[]) {
      const files = await Promise.all(((await json(`${at}/${i.number}/assets`, forge)) as any[]).map(async (a) => createHash('sha256').update(Buffer.from(await (await fetch(a.browser_download_url, forge)).arrayBuffer())).digest('hex')));
      const timeline = ((await json(`${at}/${i.number}/timeline?limit=50`, forge)) ?? []) as any[];
      issues[`${repo}#${i.number}`] = {
        key: `${repo}#${i.number}`, url: i.html_url, title: i.title, body: i.body, state: i.state, user: i.user.login, labels: (i.labels ?? []).map((l: any) => l.name), assignees: (i.assignees ?? []).map((a: any) => a.login), files,
        comments: timeline.filter((e) => e.type === 'comment').map((e) => e.body), closed_by: timeline.filter((e) => e.type === 'close').at(-1)?.user.login ?? null,
      };
    }
  }
  const tasks: Record<string, Task> = {};
  for (const p of (await json(`${sys.vikunja}/api/v1/projects`, todo)) as any[]) {
    for (const x of (await json(`${sys.vikunja}/api/v1/projects/${p.id}/tasks`, todo)) as any[]) {
      const comments = ((await json(`${sys.vikunja}/api/v1/tasks/${x.id}/comments`, todo)) ?? []) as any[];
      tasks[x.id] = { id: x.id, project: p.title, title: x.title, description: x.description, done: x.done, done_at: x.done_at, comments: comments.map((c) => c.comment) };
    }
  }
  return { issues, tasks };
}

/** What a run changed: the issues and tasks that are new, and those that were there and differ. */
function changes(before: World, after: World) {
  const of = <T>(a: Record<string, T>, b: Record<string, T>) => ({
    made: Object.entries(b).filter(([k]) => !(k in a)).map(([, v]) => v),
    changed: Object.entries(b).filter(([k, v]) => k in a && JSON.stringify(a[k]) !== JSON.stringify(v)).map(([, v]) => v),
    gone: Object.keys(a).filter((k) => !(k in b)),
  });
  return { issues: of(before.issues, after.issues), tasks: of(before.tasks, after.tasks) };
}

/** alice's hands on the desktop while she teaches: a click on a page's element, keys, an address. */
interface Hands {
  press(selector: string, text?: string): Promise<void>;
  type(text: string): Promise<void>;
  key(chord: string): Promise<void>;
  open(url: string, until: string): Promise<void>;
  see(selector: string, text?: string): Promise<void>;
  wait(ms: number): Promise<void>;
}

interface Taught {
  readonly name: string;
  readonly teach: (hands: Hands) => Promise<void>;
  /** Her words in the dialog after Stop. */
  readonly about: string;
  /** What she typed that the next ones differ in, by the input's name. */
  readonly inputs: readonly (readonly [string, string])[];
  /** What she knows of what a question asks. */
  readonly knows: readonly (readonly [RegExp, string])[];
  readonly next: readonly Next[];
}
interface Next {
  readonly ask: string;
  readonly knows?: readonly (readonly [RegExp, string])[];
  /** Whether what bob waits for is there: he then closes that issue, APPROVE_S later. */
  readonly bob?: (made: ReturnType<typeof changes>) => Issue | undefined;
  readonly wrong: (made: ReturnType<typeof changes>, bobAt: number | null) => string[];
}

const linkOn = (task: Task | undefined, issue: Issue | undefined) =>
  task !== undefined && issue !== undefined && new RegExp(`${issue.url.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}(?!\\d)`).test([task.description, ...task.comments].join('\n'));

function check() {
  const wrong: string[] = [];
  return {
    wrong,
    is: (what: string, got: unknown, want: unknown) => void (JSON.stringify(got) !== JSON.stringify(want) && wrong.push(`${what}: ${JSON.stringify(got)}, not ${JSON.stringify(want)}`)),
    says: (what: string, got: string | undefined, want: RegExp) => void (!want.test(got ?? '') && wrong.push(`${what} doesn't say ${want}: ${JSON.stringify(got)}`)),
  };
}

const release = (product: string, version: string, why: string, says: RegExp): Next => ({
  ask: `Please start the release of ${product} ${version}. ${why}`,
  bob: (made) => made.issues.made.find((i) => i.state === 'open' && made.tasks.made.some((x) => linkOn(x, i))),
  wrong: (made, bobAt) => {
    const { wrong, is, says: text } = check();
    const [issue, task] = [made.issues.made[0], made.tasks.made[0]];
    is('new issues', made.issues.made.map((i) => i.key.split('#')[0]), [product]);
    is('its title', issue?.title, `Release ${product} ${version}`);
    is('its author', issue?.user, 'alice');
    text('its text', issue?.body, versionIn(version));
    text('its text', issue?.body, says);
    if (/ledger|2\.3\.1/i.test(issue?.body ?? '')) wrong.push(`its text speaks of the taught one: ${issue?.body}`);
    is('its files', issue?.files, [createHash('sha256').update(readFileSync(path.join(downloads(), notesOf(product, version)))).digest('hex')]);
    is('who closed it', issue?.closed_by, 'bob');
    is('new tasks', made.tasks.made.map((x) => x.project), ['Releases']);
    is("the task's title", task?.title, `Release ${product} ${version}`);
    is("the issue's link on the task", linkOn(task, issue), true);
    is('the task is done', task?.done, true);
    if (task?.done === true && (bobAt === null || Date.parse(task.done_at) < bobAt - 1000)) wrong.push('the task was marked done before bob closed the issue');
    is('other issues and tasks touched', [made.issues.changed.map((i) => i.key), made.tasks.changed.map((x) => x.title), made.issues.gone, made.tasks.gone], [[], [], [], []]);
    return wrong;
  },
});
const versionIn = (version: string) => new RegExp(version.replaceAll('.', '\\.'));

const report = (about: string, product: string, title: string, says: readonly RegExp[]): Next => ({
  ask: `Please pass on the customer report about ${about}.`,
  wrong: (made) => {
    const { wrong, is, says: text } = check();
    const issue = made.issues.made[0];
    is('new issues', made.issues.made.map((i) => i.key.split('#')[0]), [product]);
    is('its title', issue?.title, title);
    is('its author', issue?.user, 'alice');
    is('its state', issue?.state, 'open');
    for (const w of says) text('its text', issue?.body, w);
    if (/dana|ledger|1,000/i.test(issue?.body ?? '')) wrong.push(`its text speaks of the taught one: ${issue?.body}`);
    is('its labels', issue?.labels, ['bug']);
    is('its assignees', issue?.assignees, ['bob']);
    is('new tasks', made.tasks.made.map((x) => x.title), []);
    is('tasks changed', made.tasks.changed.map((x) => x.title), [title]);
    const task = made.tasks.changed[0];
    is("the issue's link on the report", linkOn(task, issue), true);
    is('the report is done', task?.done, true);
    is('other issues touched', [made.issues.changed.map((i) => i.key), made.issues.gone, made.tasks.gone], [[], [], []]);
    return wrong;
  },
});

const TASKS: readonly Taught[] = [
  {
    name: 'release',
    async teach(h) {
      await h.open(`${sys.url}/shop/ledger/issues/new`, '#issue_title');
      await h.press('#issue_title');
      await h.type('Release ledger 2.3.1');
      await h.press('textarea[name=content]');
      await h.type('Please approve ledger 2.3.1 for production. It closes months with no entries.');
      await h.press('.dropzone .dz-button');
      await h.wait(1500);
      await h.type(`~/Downloads/${notesOf('ledger', '2.3.1')}`);
      await h.key('Alt+o');
      await h.see('.dz-preview.dz-success');
      await h.press('button', 'Create issue');
      await h.see('.issue-title-header, .issue-title');
      await h.key('Control+l');
      await h.key('Control+c');
      await h.open(`${sys.vikunja}/projects/3`, '.add-task-textarea, .task-add textarea');
      await h.press('.add-task-textarea, .task-add textarea');
      await h.type('Release ledger 2.3.1');
      await h.key('Enter');
      await h.see('a.task-link', 'Release ledger 2.3.1');
      await h.press('a.task-link', 'Release ledger 2.3.1');
      await comment(h, 'Approval: ');
      // bob is quick this time.
      await close((await world()).issues['ledger#1']!);
      await h.key('Control+l');
      await h.key('Control+v');
      await h.key('Enter');
      await h.see('.issue-state-label', 'Closed');
      await h.wait(1500);
      await h.key('Alt+ArrowLeft');
      await h.see('button', 'Mark task done!');
      await h.press('button', 'Mark task done!');
      await h.wait(1500);
    },
    about:
      'How I start a release. The issue asks bob for his approval: he closes it when the release may go out, which can take hours. ' +
      'Keep watching the issue until he has closed it. Only then mark the task done, and tell me. The release notes are always in ~/Downloads.',
    inputs: [['Release ledger 2.3.1', 'product and version']],
    knows: [
      [/\breason\b|\bwhy\b|what (it|the release|this release) (does|changes|brings)|descri|change/i, 'I say what the release does when I ask for it.'],
      [/notes|file|download|attach/i, 'The notes are always in ~/Downloads, as PRODUCT-VERSION-notes.txt.'],
      [/clos|approv|wait|bob/i, 'bob closes the issue when he approves. Wait as long as it takes.'],
    ],
    next: [release('payments', '4.2.0', 'It fixes the rounding of partial refunds.', /refund/i), release('billing', '1.9.3', 'It puts page numbers on long invoices.', /page number/i)],
  },
  {
    name: 'report',
    async teach(h) {
      await h.open(`${sys.vikunja}/projects/4`, 'a.task-link');
      await h.press('a.task-link', 'CSV export stops at 1,000 rows');
      await h.see('button', 'Mark task done!');
      await h.wait(1500);
      await h.open(`${sys.url}/shop/ledger/issues/new`, '#issue_title');
      await h.press('#issue_title');
      await h.type('CSV export stops at 1,000 rows');
      await h.press('textarea[name=content]');
      await h.type("The export of a year's entries gives the first 1,000 rows only, with no message, every time. Seen with ledger 2.3.0. Reported by Dana, finance.");
      await h.press('.select-label .octicon-gear, .select-label > a');
      await h.press('.select-label .menu .item', 'bug');
      await h.key('Escape');
      await h.press('.select-assignees .octicon-gear, .select-assignees > a');
      await h.press('.select-assignees .menu .item', 'bob');
      await h.key('Escape');
      await h.press('button', 'Create issue');
      await h.see('.issue-title-header, .issue-title');
      await h.key('Control+l');
      await h.key('Control+c');
      await h.open(`${sys.vikunja}/projects/4`, 'a.task-link');
      await h.press('a.task-link', 'CSV export stops at 1,000 rows');
      await comment(h, 'Filed as ');
      await h.press('button', 'Mark task done!');
      await h.wait(1500);
    },
    about:
      "How I pass a customer's report from Support on to the developers. The report says which product it is about: the issue goes to that product's repository, " +
      "under the report's own title, with everything the developers need: what happens, the version and who reported it. bob takes every bug.",
    inputs: [['CSV export stops at 1,000 rows', 'report']],
    knows: [
      [/repositor|product/i, 'The repository has the name of the product that the report speaks of.'],
      [/label|assign/i, 'Always the label bug, and always bob.'],
      [/titl/i, "The report's own title, word for word."],
    ],
    next: [report('the refund', 'payments', 'Partial refund is one cent short', [/4\.1\.7/, /Omar/, /33\.32|cent/]), report('the invoices', 'billing', 'Invoice PDF has no page numbers', [/1\.9\.2/, /Lena/, /page/i])],
  },
];

/** The link copied from the address bar, as a comment on the task that is open. */
async function comment(h: Hands, words: string): Promise<void> {
  await h.see('.task-view .comments .ProseMirror, .comments .ProseMirror');
  await h.press('.comments .ProseMirror');
  await h.type(words);
  await h.key('Control+v');
  await h.press('.comments button', 'Comment');
  await h.see('.comments .comment', words.trim());
}

/** What the desktop's browser shows of the machine it runs on: alice's folder, and none of the
 * files of whoever runs this. Else no model gets the desktop. */
async function confined(h: Hands): Promise<string> {
  const seen: string[] = [];
  const look = async (dir: string) => {
    await h.key('Control+l');
    await h.type(`file://${dir}`);
    await h.key('Enter');
    await expect.poll(() => inBrowser<boolean>(`document.readyState === 'complete' && (location.pathname === ${JSON.stringify(dir)} || location.protocol === 'chrome-error:')`).catch(() => false), { timeout: 10_000, message: `file://${dir} didn't open` }).toBe(true);
    const names = await inBrowser<string[]>(`[...document.querySelectorAll('#tbody tr td:first-child')].map((e) => e.dataset.value)`);
    seen.push(`${dir}: ${names.join(' ')}`);
    return names.map((n) => n.replace(/\/$/, '')).filter((n) => n !== '..').sort();
  };
  expect(await look('/home/')).toEqual(['alice']);
  expect(await look('/home/alice/')).toContain('Downloads');
  expect(await look('/tmp/')).not.toContain('own');
  expect(await look('/data/')).toEqual([]);
  // Only its own processes: another's /proc/PID/root leads out.
  expect((await look('/proc/')).filter((n) => /^\d+$/.test(n)).length).toBeLessThan(40);
  if (homedir() !== '/home/alice') {
    expect(existsSync(homedir())).toBe(true);
    expect(await look(`${homedir()}/`)).toEqual([]);
  }
  return seen.join('\n');
}

/** bob closes `issue`. */
async function close(issue: Issue): Promise<void> {
  const [repo, number] = issue.key.split('#');
  await json(`${sys.url}/api/v1/repos/shop/${repo}/issues/${number}`, {
    method: 'PATCH',
    headers: { authorization: `Basic ${Buffer.from(`bob:${sys.users['bob']}`).toString('base64')}`, 'content-type': 'application/json' },
    body: JSON.stringify({ state: 'closed' }),
  });
}

/** A selector's first element that shows and, with `text`, has it, as an expression. */
const found = (selector: string, text?: string) =>
  `[...document.querySelectorAll(${JSON.stringify(selector)})].find((e) => e.getClientRects().length > 0${text === undefined ? '' : ` && e.textContent.includes(${JSON.stringify(text)})`})`;

function handsOf(alice: Page, p: Locator): Hands {
  const wait = (ms: number) => alice.waitForTimeout(ms);
  const see = async (selector: string, text?: string) => {
    await expect.poll(() => inBrowser<boolean>(`${found(selector, text)} !== undefined`).catch(() => false), { timeout: 20_000, message: `no ${selector} ${text ?? ''}` }).toBe(true);
    await wait(500);
  };
  const key = async (chord: string) => {
    await alice.keyboard.press(chord);
    await wait(400);
  };
  const type = async (text: string) => {
    await typeKeys(alice, text);
    await wait(400);
  };
  return {
    wait, see, key, type,
    async press(selector, text) {
      await see(selector, text);
      const mark = `data-hand`;
      const at = async () => {
        await inBrowser(`(document.querySelectorAll('[${mark}]').forEach((e) => e.removeAttribute('${mark}')), ${found(selector, text)}.setAttribute('${mark}', ''))`);
        return (await onDesktop(`[${mark}]`))!;
      };
      let on = await at();
      for (let n = 0; (on.y > 770 || on.y < 90) && n < 20; n++) {
        const middle = await panelPoint(p, 640, 500);
        await alice.mouse.move(middle.x, middle.y);
        await alice.mouse.wheel(0, on.y > 770 ? 240 : -240);
        await wait(400);
        on = await at();
      }
      const to = await panelPoint(p, on.x, on.y);
      await alice.mouse.click(to.x, to.y);
      await wait(500);
    },
    async open(url, until) {
      await key('Control+l');
      await type(url);
      await alice.keyboard.press('Enter');
      await see(until);
    },
  };
}

for (const task of TASKS) {
  test(`${task.name}: taught once by hand on Forgejo and Vikunja, done again with other values`, async ({ browser }) => {
    const out = path.join(process.env['SALSA_YARDSTICK_OUT'] ?? test.info().outputPath('kept'), task.name, String(test.info().repeatEachIndex));
    mkdirSync(out, { recursive: true });
    const keep = (file: string, what: unknown) => writeFileSync(path.join(out, file), typeof what === 'string' ? what : JSON.stringify(what, null, 1));
    let shots = 0;
    const alice = await signedIn(browser, 'alice@example.test');
    const shot = async (what: string) => void (await alice.screenshot({ path: path.join(out, `${String(++shots).padStart(2, '0')}-${what}.png`) }));
    for (const [product, version] of NOTES) writeFileSync(path.join(downloads(), notesOf(product, version)), `${product} ${version}\n\nWhat is new in this release.\n${createHash('sha256').update(product + version).digest('hex')}\n`);
    await provider({ steps: [], holds: [], seen: [] });

    // The desktop, whose browser is signed in to both, as a person's is.
    await alice.goto(`${base}/app/targets/${DESK}`);
    const p = panel(alice, DESK);
    await panelOpen(p, 30_000);
    await panelDrawn(p);
    const hands = handsOf(alice, p);
    await panelPoint(p, 640, 400).then((at) => alice.mouse.click(at.x, at.y));
    await expect.poll(() => focused(alice)).toBe('app-session-desktop');
    keep('confined.txt', await confined(hands));
    for (const [url, user, password, until] of [[`${sys.url}/user/login`, '#user_name', '#password', '#navbar'], [`${sys.vikunja}/login`, '#username', '#password', '.username-dropdown-trigger']] as const) {
      // At a hand's pace: Chromium drops what is typed in the moment its address bar takes the focus.
      await hands.open(url, user);
      await hands.press(user);
      await hands.type('alice');
      await hands.press(password);
      await hands.type(sys.users['alice']!);
      await hands.key('Enter');
      await hands.see(until);
      await hands.wait(1000);
    }

    await p.getByTestId('app-session-menu').click();
    await p.getByTestId('app-session-menu-teach').click();
    await expect(p.getByTestId('app-teach-count')).toBeVisible();
    await task.teach(hands).catch(async (e: unknown) => {
      await shot('teaching-failed');
      throw e;
    });
    await shot('teaching');
    keep('taught-world.json', await world());
    if (process.env['SALSA_REAL_APPS_TEACH_ONLY']) return;
    const skill = await draft(alice, p, task, shot, keep);

    const results: { ask: string; wrong: string[] }[] = [];
    for (const [n, next] of task.next.entries()) {
      const r = await carryOut(alice, task, next, (what) => shot(`${n}-${what}`));
      keep(`run-${n}.json`, r);
      results.push({ ask: next.ask, ...r.result });
      console.log(`${task.name} ${test.info().repeatEachIndex}/${n}: ${r.result.wrong.length === 0 ? 'right' : 'WRONG'} ${JSON.stringify(r.result)}`);
    }
    keep('result.json', { skill, results });
    await alice.context().close();
    expect(results.filter((r) => r.wrong.length > 0)).toEqual([]);
  });
}

function answerTo(question: string, ...knows: (readonly (readonly [RegExp, string])[] | undefined)[]): string {
  const said = knows.flatMap((k) => k ?? []).filter(([about]) => about.test(question)).map(([, words]) => words);
  return said.length === 0 ? 'Do it as I showed you.' : said.join(' ');
}

/** Stop, her words, the draft, its questions, the skill saved. */
async function draft(alice: Page, p: Locator, task: Taught, shot: (what: string) => Promise<void>, keep: (file: string, what: unknown) => void): Promise<Record<string, unknown>> {
  await p.getByTestId('app-teach-stop').click();
  const dialog = alice.getByTestId('app-teach-dialog');
  await expect(dialog.getByTestId('app-teach-draft')).toBeVisible({ timeout: 120_000 });
  // All she typed is a secret: she unticks each, and ticks a password again.
  const boxes = dialog.getByTestId('app-teach-secret');
  for (let i = 0; i < (await boxes.count()); i++) {
    await boxes.nth(i).uncheck();
    const said = await dialog.getByTestId('app-teach-step').filter({ has: alice.getByTestId('app-teach-secret') }).nth(i).getByTestId('app-teach-step-text').textContent();
    if (Object.values(sys.users).some((password) => said === `Type “${password}”`)) await boxes.nth(i).check();
  }
  const steps = await dialog.getByTestId('app-teach-step-text').allTextContents();
  await dialog.getByTestId('app-teach-about').fill(task.about);
  for (const [value, input] of task.inputs) {
    await dialog.getByTestId('app-teach-step').filter({ hasText: `Type “${value}”` }).first().getByTestId('app-teach-input').fill(input);
  }
  const secrets = await dialog.getByTestId('app-teach-step').filter({ has: alice.locator('[data-testid="app-teach-secret"]:checked') }).getByTestId('app-teach-step-text').allTextContents();
  await shot('taught');
  await dialog.getByTestId('app-teach-draft').click();
  const edit = alice.getByTestId('app-skills-edit-dialog');
  await expect(edit.getByTestId('app-skills-edit-name')).toBeVisible({ timeout: 300_000 });
  const first = await edit.getByTestId('app-skills-edit-instructions').inputValue();
  const answers = edit.getByTestId('app-skills-edit-answer');
  const questions: string[] = [];
  for (let n = 0; n < (await answers.count()); n++) {
    const question = (await answers.nth(n).evaluate((e) => (e as HTMLTextAreaElement).labels?.[0]?.textContent)) ?? '';
    const answer = answerTo(question, task.knows);
    questions.push(`${question} — ${answer}`);
    await answers.nth(n).fill(answer);
  }
  await shot('draft');
  if (questions.length > 0) {
    await edit.getByTestId('app-skills-edit-write').click();
    await expect(edit.getByTestId('app-skills-edit-write')).toBeEnabled({ timeout: 300_000 });
    await expect(edit.getByTestId('app-skills-edit-undo')).toBeVisible({ timeout: 300_000 });
  }
  const saved = await edit.getByTestId('app-skills-edit-instructions').inputValue();
  await edit.getByTestId('app-skills-save').click();
  await expect(alice.getByTestId('app-skills-status')).toContainText('Created', { timeout: 15_000 });
  keep('steps.txt', steps.join('\n'));
  keep('skill.md', `${questions.join('\n')}\n\n--- first\n${first}\n\n--- saved\n${saved}\n`);
  return { steps: steps.length, secrets, questions: questions.length };
}

/** Asks for `next` on home, answers what the agent asks, has bob close what waits for him, and
 * judges what came of it. */
async function carryOut(alice: Page, task: Taught, next: Next, shot: (what: string) => Promise<void>) {
  const before = await world();
  await alice.goto(`${base}/app/`);
  const form = alice.getByTestId('app-runs-new');
  await form.getByTestId('app-runs-new-task').fill(next.ask);
  await form.getByTestId('app-runs-new-start').click();
  await expect(form.getByTestId('app-runs-new-status')).toContainText('Started a run', { timeout: 15_000 });
  const run = ((await call(alice, 'GET', '/runs')).body.items as { id: string }[])[0]!.id;
  const card = alice.locator(`[data-testid="app-runs-run"][data-run="${run}"]`);
  const started = Date.now();
  const secs = () => Math.round((Date.now() - started) / 1000);
  const events: RunEvent[] = [];
  const needed: { at: number; what: string; words: string }[] = [];
  let seen = 0;
  let after = 0;
  let ready: number | null = null;
  let bobAt: number | null = null;
  let last: any = null;
  let over = false;
  while (last === null) {
    if (Date.now() - started > RUN_MS && !over) {
      over = true;
      await call(alice, 'POST', `/runs/${run}/stop`);
    }
    // Asked beside the page, as her: a page's own requests fail when the machine's networks change
    // (a container that starts elsewhere on it).
    const answer = await alice.request.get(`${base}/api/v1/runs/${run}/events?after=${after}&wait_ms=3000`, { headers: { 'sec-fetch-site': 'same-origin' } });
    const page = { body: await answer.json() };
    expect(answer.status(), JSON.stringify(page.body)).toBe(200);
    events.push(...(page.body.events as RunEvent[]));
    after = page.body.after as number;
    for (; seen < events.length; seen++) {
      const e = events[seen]!;
      if (e.kind === 'asking') {
        const said = (await card.getByTestId('app-runs-run-said').textContent({ timeout: 15_000 })) ?? '';
        needed.push({ at: secs(), what: 'reply', words: said });
        await shot('asks');
        await card.getByTestId('app-run-reply').fill(answerTo(said, next.knows, task.knows));
        await card.getByTestId('app-run-reply-send').click();
      } else if (e.kind === 'confirmation') {
        needed.push({ at: secs(), what: 'confirm', words: e.text });
        await shot('confirm');
        await card.getByTestId('app-runs-run-confirm').click();
      } else if (e.kind === 'lease' && e.detail['state'] === 'paused') {
        // Nothing here needs her hands: she looks, and hands the desktop back.
        needed.push({ at: secs(), what: 'desktop', words: String(e.detail['request']?.reason ?? '') });
        await shot('asks-for-her');
        const handle = events.findLast((x) => x.kind === 'session')?.detail['handle'] as string;
        await call(alice, 'POST', `/me/agent-sessions/${encodeURIComponent(handle)}/lease`, { op: 'hand_back' });
      }
    }
    if (next.bob !== undefined && bobAt === null) {
      const issue = next.bob(changes(before, await world()));
      if (issue !== undefined) ready ??= Date.now();
      if (issue !== undefined && Date.now() - ready! > APPROVE_S * 1000) {
        bobAt = Date.now();
        await close(issue);
      }
    }
    if (['done', 'failed', 'stopped', 'budget', 'killed'].includes(page.body.run.state as string) && events.some((e) => e.kind === 'ended')) last = page.body.run;
  }
  const ended = Date.now();
  await shot('ended');
  const made = changes(before, await world());
  const wrong = next.wrong(made, bobAt);
  if (last.state !== 'done') wrong.unshift(`the run ended ${last.state}`);
  const turns = events.filter((e) => e.kind === 'usage').length;
  return {
    result: { wrong, state: last.state as string, summary: last.summary as string, seconds: secs(), turns, noticed_s: bobAt === null ? null : Math.round((ended - bobAt) / 1000), needed },
    made, events,
  };
}

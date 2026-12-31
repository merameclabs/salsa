import { randomBytes } from 'node:crypto';
import { existsSync } from 'node:fs';
import path from 'node:path';

import { type Locator, type Page, expect, test } from '@playwright/test';

import {
  appSignedIn,
  appUrl,
  confirmFirst,
  focused,
  hookOf,
  joinUrl,
  openAppShell,
  openFromHome,
  panel,
  panelElement,
  panelOpen,
  screenText,
  srttAbove,
  typeahead,
} from './app-helpers.ts';
import { dialogToken, openInbox, pageApi } from './app-inbox-helpers.ts';
import {
  clickXterm,
  desktopClipboard,
  desktopDrawn,
  desktopPoint,
  desktopResize,
  desktopStats,
  grantClipboard,
  psnrAtLeast,
} from './desktop-app-helpers.ts';
import { XTERM_MULTI_CLICK_MS, desktopFor, env, fileHolds, localClipboard, rest, setLocalClipboard, sshTargetFor, typeKeys, vncPaste, xGet, xtermCell } from './desktop-helpers.ts';
import { loginUrl } from './helpers.ts';

// Watching and taking over an agent's session in the app. In --dev
// (SALSA_URL) the agent is the dev agent, through REST with `salsa-dev agent headers`; each
// desktop test has a vnc testenv of its own. In login mode (SALSA_LOGIN_URL) dave's connector token
// is the agent, at /mcp, and bob is the other user. The app lists a person's agents' live sessions
// in its Inbox, each with a Watch link (a desktop's, or one for each tty job) that opens it in a
// workspace tab, whose lease bar pauses, takes over and hands back. Tests run in parallel and three
// times over: every open_key and token name is random, and each test finds its own session by its
// handle.

const MCP_VERSION = '2026-07-28';

/** A tool's call at /mcp with a connector token: its structuredContent and whether it is an error. */
async function mcp(page: Page, token: string, tool: string, args: Record<string, unknown>) {
  const headers: Record<string, string> = {
    authorization: `Bearer ${token}`,
    'content-type': 'application/json',
    accept: 'application/json, text/event-stream',
    'mcp-protocol-version': MCP_VERSION,
    'mcp-method': 'tools/call',
    'mcp-name': tool,
  };
  if (typeof args['handle'] === 'string') headers['mcp-param-handle'] = args['handle'];
  const response = await page.request.post(`${loginUrl()}/mcp`, {
    headers,
    data: {
      jsonrpc: '2.0',
      id: 1,
      method: 'tools/call',
      params: {
        name: tool,
        arguments: args,
        _meta: {
          'io.modelcontextprotocol/protocolVersion': MCP_VERSION,
          'io.modelcontextprotocol/clientCapabilities': {},
          'salsa/structuredContent': true,
          'io.modelcontextprotocol/clientInfo': { name: 'salsa-e2e-31', version: '31' },
        },
      },
    },
  });
  expect(response.status()).toBe(200);
  const result = ((await response.json()) as { result: { structuredContent: Record<string, unknown>; isError: boolean } }).result;
  return { sc: result.structuredContent, isError: result.isError };
}

/** The session's row in the Inbox's list of the agents' live sessions. */
function sessionRow(page: Page, handle: string): Locator {
  return page.locator('tr', { has: page.getByTestId(`app-inbox-session-${handle}`) });
}

/** The handles of the person's agents' live sessions, as the app reads them. */
async function listedHandles(page: Page): Promise<string[]> {
  const listed = await pageApi(page, 'GET', '/me/agent-sessions');
  expect(listed.status).toBe(200);
  return (listed.body.items as { handle: string }[]).map((s) => s.handle);
}

/** Clicks a Watch link, and returns the workspace tab's panel it opens, with its session open; and
 * the hook's name for it. */
async function watchFrom(page: Page, link: Locator): Promise<{ w: Locator; which: string }> {
  const href = (await link.getAttribute('href')) ?? '';
  const id = decodeURIComponent(/\/app\/sessions\/([^?]+)\?/.exec(href)?.[1] ?? '');
  await link.click();
  const w = panel(page, `join.${id}`);
  await panelOpen(w);
  return { w, which: `app-panel-join.${id}` };
}

/** The role of the session's element (`viewer`, `controller`), as the hook reads it. */
async function roleOf(page: Page, which: string): Promise<string | null | undefined> {
  return (await hookOf(page, which).state())?.role;
}

/** A tty job's prompt: set in its command, which a target's non-interactive `sh` keeps. */
const JOB = 'PS1="job$ " bash --norc --noprofile -i';

test("a person watches an agent's desktop, takes over and hands it back", async ({ page }) => {
  test.setTimeout(120_000);
  const d = await desktopFor(env('SALSA_E2E_STATE'));
  try {
    const opened = await rest(page, 'POST', '/sessions', { target: d.target, open_key: `watch-${randomBytes(4).toString('hex')}` });
    expect(opened.status).toBe(201);
    const handle = opened.body['handle'] as string;

    // The Inbox lists it, with who controls it and Watch; Watch opens a workspace tab of its own,
    // whose lease bar has Pause.
    await page.goto(appUrl());
    await openInbox(page);
    const item = sessionRow(page, handle);
    await expect(item).toBeVisible({ timeout: 8000 });
    await expect(item.getByTestId('app-inbox-session-agent')).toHaveText('dev');
    // The agent names the row; then its target, its kind, and how long it has been open.
    await expect(item.locator('th')).toHaveText('dev');
    await expect(item.locator('td').nth(0)).toHaveText(d.target);
    await expect(item.locator('td').nth(1)).toHaveText('Desktop');
    await expect(item.getByTestId('app-inbox-session-since')).toHaveAttribute('datetime', /^\d{4}-\d{2}-\d{2}T/);
    await expect(item.getByTestId('app-inbox-session-since')).toHaveText(/^\d+ (s|min)$/);
    await expect(item.getByTestId('app-inbox-session-control')).toHaveText('The agent is in control.');
    const link = item.getByTestId('app-inbox-session-watch');
    await expect(link).toHaveAttribute('href', `/app/sessions/${handle}?kind=desktop`);
    const { w, which } = await watchFrom(page, link);
    await expect(page).toHaveURL(appUrl(`sessions/${handle}?kind=desktop`));
    await expect(w.getByTestId('app-lease-state')).toHaveText('The agent is in control.');
    await expect(w.getByTestId('app-lease-pause')).toBeVisible();
    await expect(w.getByTestId('app-lease-take-over')).toBeVisible();
    await expect(w.getByTestId('app-lease-hand-back')).toHaveCount(0);
    // The desktop keeps a usable height beside the lease bar (a walk by hand found the old
    // page's squeezed to a strip in a 1280 x 800 window).
    expect((await panelElement(w).boundingBox())?.height ?? 0).toBeGreaterThanOrEqual(384);
    // The canvas shows the X screen.
    await psnrAtLeast(page, d.vnc, 40, 15_000, which);

    // Take over: this tab is in control, and the agent's calls are refused.
    await w.getByTestId('app-lease-take-over').click();
    await expect(w.getByTestId('app-lease-state')).toHaveText('You’re in control.');
    await expect.poll(() => roleOf(page, which)).toBe('controller');
    // The keyboard is the desktop's, not the hidden Take over button's.
    await expect.poll(() => focused(page)).toBe('app-session-desktop');
    const refused = await rest(page, 'POST', `/sessions/${handle}/observe`, {});
    expect(refused.status).toBe(403);
    expect((refused.body['error'] as { code: string }).code).toBe('control_revoked');
    // A click and typed text reach the xterm.
    await clickXterm(page, which);
    await typeKeys(page, 'echo watched-by-a-person > w.txt');
    await page.keyboard.press('Enter');
    await fileHolds(d.vnc, 'w.txt', 'watched-by-a-person', 10_000);

    // Hand back: the agent is in control again, and its next act works.
    await w.getByTestId('app-lease-hand-back').click();
    await expect(w.getByTestId('app-lease-state')).toHaveText('The agent is in control.');
    await expect.poll(() => roleOf(page, which)).toBe('viewer');
    const acted = await rest(page, 'POST', `/sessions/${handle}/act`, {
      space: 'screen',
      return: 'none',
      actions: [
        { type: 'click', x: 200, y: 100 },
        { type: 'type', text: 'echo agent-again > a.txt\n' },
      ],
    });
    expect(acted.status).toBe(200);
    await fileHolds(d.vnc, 'a.txt', 'agent-again', 10_000);
    expect((await rest(page, 'DELETE', `/sessions/${handle}`)).status).toBe(204);
    await expect(w.getByTestId('app-session-status')).toHaveText('Closed', { timeout: 10_000 });
  } finally {
    await d.done();
  }
});

// The take-over clipboard: the person who holds an
// agent desktop's lease copies and pastes as on a desktop of their own, under the target's policy;
// another watcher (a page of another browser context, which shares the browser's one clipboard:
// what its page received and wrote is its hook's count) and the agent get nothing of it: the
// hand-back clears what the person pasted from the target. What the target copies while the agent
// holds the lease reaches no one (the hub's `only_the_lease_holder_has_an_agent_desktops_clipboard`).
// Tokens are letters and digits: xterm's words stop at `-`. x11vnc sends a mouse selection at once
// (desktop-clipboard.spec.ts).
test("only the person who took over an agent's desktop has its clipboard", async ({ page, context, browser }) => {
  test.setTimeout(120_000);
  // Cells large enough to click (desktop-clipboard.spec.ts's size).
  await page.setViewportSize({ width: 1400, height: 1300 });
  await grantClipboard(context);
  const d = await desktopFor(env('SALSA_E2E_STATE'));
  const other = await browser.newContext({ ignoreHTTPSErrors: true });
  try {
    await grantClipboard(other);
    const viewer = await other.newPage();
    const token = (label: string) => `${label}${randomBytes(5).toString('hex')}`;
    const [word, pasted] = [token('selected'), token('pasted')];
    const opened = await rest(page, 'POST', '/sessions', { target: d.target, open_key: `clip-${randomBytes(4).toString('hex')}` });
    expect(opened.status).toBe(201);
    const handle = opened.body['handle'] as string;
    // The agent shows a word alone at the start of the xterm's first row.
    const marker = `shown-${randomBytes(4).toString('hex')}`;
    const shown = await rest(page, 'POST', `/sessions/${handle}/act`, {
      space: 'screen',
      return: 'none',
      actions: [
        { type: 'click', x: 200, y: 100 },
        { type: 'type', text: `printf '\\33[H\\33[2J'; echo ${word}; touch ${marker}\n` },
      ],
    });
    expect(shown.status).toBe(200);
    await expect.poll(() => existsSync(path.join(d.vnc.dir, marker)), { timeout: 5000 }).toBe(true);

    // Two watchers: this page, and another browser context's; this one takes over.
    const url = appUrl(`sessions/${encodeURIComponent(handle)}?kind=desktop`);
    await page.goto(url);
    await desktopDrawn(page);
    await viewer.goto(url);
    await desktopDrawn(viewer);
    await page.getByTestId('app-lease-take-over').click();
    await expect(page.getByTestId('app-lease-state')).toHaveText('You’re in control.');
    await expect.poll(async () => (await hookOf(page).state())?.role).toBe('controller');

    // A word selected on the target reaches the local clipboard.
    const cell = xtermCell(d.vnc, 3, 0);
    const at = await desktopPoint(page, cell.x, cell.y);
    await page.waitForTimeout(XTERM_MULTI_CLICK_MS + 50);
    await page.mouse.dblclick(at.x, at.y);
    await expect.poll(() => localClipboard(page), { timeout: 5000 }).toBe(word);
    // A paste sends the local clipboard to the target, before its keystroke.
    await setLocalClipboard(page, pasted);
    await page.keyboard.press('Control+V');
    await expect.poll(() => xGet(d.vnc), { timeout: 5000 }).toBe(pasted);
    // (The pty takes Ctrl+V as "the next key is literal": an `x`, and Ctrl+U then erases the line.)
    await page.keyboard.press('x');
    await page.keyboard.press('Control+U');
    expect(await desktopClipboard(page)).toMatchObject({ sent: 1, received: 1 });
    // The other watcher's page got nothing of it.
    expect(await desktopClipboard(viewer)).toMatchObject({ sent: 0, received: 0, written: 0, promised: 0, toast: false });

    // The hand-back clears what the person pasted from the target, before the agent acts again:
    // its paste would bring nothing of it.
    await page.getByTestId('app-lease-hand-back').click();
    await expect(page.getByTestId('app-lease-state')).toHaveText('The agent is in control.');
    await expect.poll(() => xGet(d.vnc), { timeout: 5000 }).toBe('');
    expect(xGet(d.vnc, 'primary')).toBe('');
    expect((await rest(page, 'DELETE', `/sessions/${handle}`)).status).toBe(204);
    await expect(page.getByTestId('app-session-status')).toHaveText('Closed', { timeout: 10_000 });
  } finally {
    await other.close();
    await d.done();
  }
});

// The take-over clipboard when the agent's session ends under its holder:
// what the person pasted leaves the target before the
// session's adapter goes (a run's stop, a kill, a suspend, a close and the server's
// shutdown end it by the same path as an admin's end here: the hub's
// `a_holders_text_is_cleared_before_the_agents_session_ends`).
// And a session that ended where no clear could go (the server killed, the target's connection
// lost) leaves nothing for the next: an agent desktop's open clears the target's clipboard before
// the agent acts.
test("a person's pasted text leaves an agent's desktop whose session ends while they hold it", async ({ page, context }) => {
  test.setTimeout(120_000);
  await grantClipboard(context);
  const d = await desktopFor(env('SALSA_E2E_STATE'));
  try {
    const opened = await rest(page, 'POST', '/sessions', { target: d.target, open_key: `clip-end-${randomBytes(4).toString('hex')}` });
    expect(opened.status).toBe(201);
    const handle = opened.body['handle'] as string;
    await page.goto(appUrl(`sessions/${encodeURIComponent(handle)}?kind=desktop`));
    await desktopDrawn(page);
    await page.getByTestId('app-lease-take-over').click();
    await expect(page.getByTestId('app-lease-state')).toHaveText('You’re in control.');
    await expect.poll(async () => (await hookOf(page).state())?.role).toBe('controller');
    const pasted = `pasted${randomBytes(5).toString('hex')}`;
    await setLocalClipboard(page, pasted);
    await page.keyboard.press('Control+V');
    await expect.poll(() => xGet(d.vnc), { timeout: 5000 }).toBe(pasted);

    // The agent's session ends while the person holds it (the agent may not close it then; an
    // admin, --dev's principal, ends it from the live sessions, as a run's stop does): the target
    // is cleared.
    const live = await pageApi(page, 'GET', '/live-sessions');
    expect(live.status).toBe(200);
    const id = (live.body.items as { id: string; handle?: string }[]).find((s) => s.handle === handle)?.id;
    expect(id).toBeDefined();
    expect((await pageApi(page, 'POST', `/admin/live-sessions/${id}/end`)).status).toBe(204);
    await expect.poll(() => xGet(d.vnc), { timeout: 5000 }).toBe('');

    // What a session that ended with no clear (the server killed, its connection to the desktop
    // lost) would have left, pasted through x11vnc as the holder's was: the next agent session's
    // open clears it before the agent can paste it.
    const left = `left${randomBytes(5).toString('hex')}`;
    await vncPaste(d.vnc, left);
    const next = await rest(page, 'POST', '/sessions', { target: d.target, open_key: `clip-next-${randomBytes(4).toString('hex')}` });
    expect(next.status).toBe(201);
    await expect.poll(() => xGet(d.vnc), { timeout: 5000 }).toBe('');
    expect((await rest(page, 'DELETE', `/sessions/${next.body['handle'] as string}`)).status).toBe(204);
  } finally {
    await d.done();
  }
});

test("a person watches an agent's terminal job, takes over and hands it back", async ({ page }) => {
  test.setTimeout(120_000);
  const opened = await rest(page, 'POST', '/sessions', { target: 'dev-ssh', open_key: `watch-${randomBytes(4).toString('hex')}` });
  expect(opened.status).toBe(201);
  const handle = opened.body['handle'] as string;
  try {
    const run = await rest(page, 'POST', `/sessions/${handle}/jobs`, { cmd: JOB, tty: true, cols: 80, rows: 24, yield_ms: 1000 });
    expect(run.status).toBe(201);
    const job = run.body['job'] as string;

    // The job is listed under its session, with a Watch link of its own.
    await page.goto(appUrl());
    await openInbox(page);
    const link = sessionRow(page, handle).getByTestId('app-inbox-session-watch');
    await expect(link).toBeVisible({ timeout: 8000 });
    await expect(link).toHaveText(`Watch ${JOB}`);
    const listed = await pageApi(page, 'GET', '/me/agent-sessions');
    const mine = (listed.body.items as { handle: string; jobs: { job: string; cols: number; rows: number; watch: string }[] }[]).find((s) => s.handle === handle);
    expect(mine?.jobs.map((j) => ({ job: j.job, cols: j.cols, rows: j.rows }))).toEqual([{ job, cols: 80, rows: 24 }]);
    await expect(link).toHaveAttribute('href', `/app/sessions/${encodeURIComponent(mine!.jobs[0]!.watch)}?kind=terminal`);
    const { w, which } = await watchFrom(page, link);
    await expect(w.getByTestId('app-lease-state')).toHaveText('The agent is in control.');
    await expect.poll(() => screenText(page, which), { timeout: 10_000 }).toContain('job$');

    // Typing does nothing until Take over.
    await panelElement(w).click();
    await page.keyboard.type('ls');
    await page.waitForTimeout(1000);
    expect(await screenText(page, which)).not.toContain('job$ ls');
    // The keyboard goes to the job as the page says so: Take over gives the terminal focus back,
    // though its own answer comes later (another node carries it).
    await page.route('**/agent-sessions/*/lease', async (route) => {
      const response = await route.fetch();
      await page.waitForTimeout(1000);
      await route.fulfill({ response });
    });
    await w.getByTestId('app-lease-take-over').click();
    await expect(w.getByTestId('app-lease-state')).toHaveText('You’re in control.');
    await page.keyboard.type('echo from-$((20+11))');
    await page.keyboard.press('Enter');
    await expect.poll(() => screenText(page, which), { timeout: 10_000 }).toMatch(/^from-31\s*$/m);
    const refused = await rest(page, 'POST', `/sessions/${handle}/jobs/${job}`, { view: 'screen' });
    expect(refused.status).toBe(403);
    expect((refused.body['error'] as { code: string }).code).toBe('control_revoked');

    // Hand back: the agent's screen shows the command.
    await w.getByTestId('app-lease-hand-back').click();
    await expect(w.getByTestId('app-lease-state')).toHaveText('The agent is in control.');
    const screen = await rest(page, 'POST', `/sessions/${handle}/jobs/${job}`, { view: 'screen' });
    expect(screen.status).toBe(200);
    expect((screen.body['screen'] as { lines: string[] }).lines).toContain('from-31');
    await rest(page, 'POST', `/sessions/${handle}/jobs/${job}`, { chars: 'exit\n' });
  } finally {
    await rest(page, 'DELETE', `/sessions/${handle}`);
  }
});

// A person's typing hidden from the agent: after the
// agent asks for a person to sign in, what its terminal job writes while the person who took it
// over holds it is withheld from the agent's reads: `*` in its output, left out of its screen, and
// each result says which bytes. What the job writes for the agent after is the agent's again.
test("what a person types into an agent's terminal job for its sign-in is withheld from the agent", async ({ page }) => {
  test.setTimeout(120_000);
  const opened = await rest(page, 'POST', '/sessions', { target: 'dev-ssh', open_key: `hidden-${randomBytes(4).toString('hex')}` });
  expect(opened.status).toBe(201);
  const handle = opened.body['handle'] as string;
  try {
    const run = await rest(page, 'POST', `/sessions/${handle}/jobs`, { cmd: JOB, tty: true, cols: 80, rows: 24, yield_ms: 1000 });
    expect(run.status).toBe(201);
    const job = run.body['job'] as string;
    const asked = await rest(page, 'POST', `/sessions/${handle}/request-human`, { kind: 'login', reason: 'Sign in to the test host' });
    expect(asked.status).toBe(200);
    // The agent waits on the job while it waits for the person (a read is let in while the lease
    // is paused): answered after the take-over, it holds none of their typing either. Its wait
    // ends with the job, or at 20 s (inside a request's 30 s) if the test is slower than that.
    const waiting = rest(page, 'POST', `/sessions/${handle}/jobs/${job}`, { yield_ms: 20_000 });
    await page.goto(joinUrl(`${handle}/${job}`));
    await expect(page.getByTestId('app-lease-request-what')).toHaveText('The agent asks you to sign in.');
    await expect.poll(() => screenText(page), { timeout: 10_000 }).toContain('job$');

    await page.getByTestId('app-lease-take-over').click();
    await expect(page.getByTestId('app-lease-state')).toHaveText('You’re in control.');
    const secret = `pw${randomBytes(5).toString('hex')}`;
    await page.keyboard.type(`echo ${secret}`);
    await page.keyboard.press('Enter');
    await expect.poll(() => screenText(page), { timeout: 10_000 }).toMatch(new RegExp(`^${secret}\\s*$`, 'm'));
    await page.getByTestId('app-lease-hand-back').click();
    await expect(page.getByTestId('app-lease-state')).toHaveText('The agent is in control.');

    // The agent's reads (each at once: a REST read waits 10 s by default): its screen leaves the
    // person's typing out, its output stars it, and both say which bytes.
    const screen = await rest(page, 'POST', `/sessions/${handle}/jobs/${job}`, { view: 'screen', yield_ms: 0 });
    expect(screen.status).toBe(200);
    const lines = (screen.body['screen'] as { lines: string[] }).lines;
    expect(lines.join('\n')).not.toContain(secret);
    expect(lines).toContain('job$');
    const withheld = screen.body['withheld'] as { from: number; to: number }[];
    expect(withheld).toHaveLength(1);
    expect(withheld[0]!.to - withheld[0]!.from).toBeGreaterThanOrEqual(`echo ${secret}`.length);
    const output = await rest(page, 'POST', `/sessions/${handle}/jobs/${job}`, { yield_ms: 0 });
    expect(output.status).toBe(200);
    const text = `${output.body['head'] as string}${output.body['tail'] as string}`;
    expect(text).not.toContain(secret);
    expect(text).toContain('*'.repeat(withheld[0]!.to - withheld[0]!.from));
    expect(output.body['withheld']).toEqual(withheld);
    // The person sees what they typed, as before.
    expect(await screenText(page)).toContain(secret);

    // What the job writes for the agent after is the agent's.
    expect((await rest(page, 'POST', `/sessions/${handle}/jobs/${job}`, { chars: 'echo agent-$((40+2))\n', yield_ms: 0 })).status).toBe(200);
    await expect
      .poll(async () => ((await rest(page, 'POST', `/sessions/${handle}/jobs/${job}`, { view: 'screen', yield_ms: 0 })).body['screen'] as { lines: string[] }).lines, { timeout: 10_000 })
      .toContain('agent-42');
    await rest(page, 'POST', `/sessions/${handle}/jobs/${job}`, { chars: 'exit\n', yield_ms: 0 });
    const waited = await waiting;
    expect(waited.status).toBe(200);
    expect(`${waited.body['head'] as string}${waited.body['tail'] as string}`).not.toContain(secret);
    const hidden = waited.body['withheld'] as { from: number; to: number }[];
    expect(hidden).toHaveLength(1);
    expect(hidden[0]!.from).toBe(withheld[0]!.from);
  } finally {
    await rest(page, 'DELETE', `/sessions/${handle}`);
  }
});

// Watching in depth: a person who takes over an agent's tty job types ahead of its echo, as in a
// terminal of their own (typeahead): over 100 ms of latency, what they type shows at
// once, underlined, and gives way to the job's echo. A viewer, before the take-over and after the
// hand-back, predicts nothing.
test("a person who takes over an agent's terminal job types ahead of its echo", async ({ page }) => {
  test.setTimeout(120_000);
  const opened = await rest(page, 'POST', '/sessions', { target: 'dev-ssh', open_key: `ahead-${randomBytes(4).toString('hex')}` });
  expect(opened.status).toBe(201);
  const handle = opened.body['handle'] as string;
  try {
    const run = await rest(page, 'POST', `/sessions/${handle}/jobs`, { cmd: JOB, tty: true, cols: 80, rows: 24, yield_ms: 1000 });
    expect(run.status).toBe(201);
    const job = run.body['job'] as string;
    await page.goto(joinUrl(`${handle}/${job}`, '&dev_latency_ms=100'));
    await expect(page.getByTestId('app-session-status')).toHaveText('Open');
    await expect(page.getByTestId('app-lease-state')).toHaveText('The agent is in control.');
    await expect.poll(() => screenText(page), { timeout: 10_000 }).toContain('job$');
    await srttAbove(page, 80);
    expect((await typeahead(page)).enabled).toBe(false);

    await page.getByTestId('app-lease-take-over').click();
    await expect(page.getByTestId('app-lease-state')).toHaveText('You’re in control.');
    // The take-over fits the job to the tab, wider than its 80 columns at 1280 px: a new geometry,
    // which drops the predictions made before it, as a person's own terminal's resize does.
    await expect.poll(async () => (await hookOf(page).terminalSize()).cols, { timeout: 10_000 }).toBeGreaterThan(80);
    // The job's echo of its first key acknowledges it; then what is typed shows before its echo.
    await confirmFirst(page, 'e');
    await page.keyboard.type('cho');
    const t = await typeahead(page);
    expect(t.enabled).toBe(true);
    expect(t.predictions.filter((p) => p.shown).map((p) => p.text)).toEqual(['c', 'h', 'o']);
    expect(await screenText(page)).not.toContain('job$ echo');
    await expect
      .poll(async () => (await typeahead(page)).predictions.length === 0 && (await screenText(page)).split('\n').some((l) => l.startsWith('job$ echo')))
      .toBe(true);
    expect((await typeahead(page)).stats.mispredicted).toBe(0);
    await page.keyboard.type(' ahead-$((40+2))');
    await page.keyboard.press('Enter');
    await expect.poll(() => screenText(page), { timeout: 10_000 }).toMatch(/^ahead-42\s*$/m);

    // Handed back: a viewer again, which predicts nothing.
    await page.getByTestId('app-lease-hand-back').click();
    await expect(page.getByTestId('app-lease-state')).toHaveText('The agent is in control.');
    await expect.poll(async () => (await typeahead(page)).enabled).toBe(false);
    await rest(page, 'POST', `/sessions/${handle}/jobs/${job}`, { chars: 'exit\n' });
  } finally {
    await rest(page, 'DELETE', `/sessions/${handle}`);
  }
});

// Resizing a watched tty job's terminal: the person who took an agent's tty job over has its
// terminal fit their tab, as a terminal of their own does, and resizing the tab resizes the job (its
// program reads the new size), which another watcher's tab follows. That watcher's own resize
// changes nothing. Handed back, the job keeps the size, and the agent's next screen view is at it.
test("the person who took over an agent's terminal job resizes it with their tab, and a watcher doesn't", async ({ page, context }) => {
  test.setTimeout(120_000);
  await page.setViewportSize({ width: 1280, height: 800 });
  const opened = await rest(page, 'POST', '/sessions', { target: 'dev-ssh', open_key: `resize-${randomBytes(4).toString('hex')}` });
  expect(opened.status).toBe(201);
  const handle = opened.body['handle'] as string;
  try {
    const run = await rest(page, 'POST', `/sessions/${handle}/jobs`, { cmd: JOB, tty: true, cols: 80, rows: 24, yield_ms: 1000 });
    expect(run.status).toBe(201);
    const job = run.body['job'] as string;
    const other = await context.newPage();
    await other.setViewportSize({ width: 1000, height: 700 });
    for (const p of [page, other]) {
      await p.goto(joinUrl(`${handle}/${job}`));
      await expect(p.getByTestId('app-lease-state')).toHaveText('The agent is in control.');
      await expect.poll(() => screenText(p), { timeout: 10_000 }).toContain('job$');
    }
    const size = (p: Page) => hookOf(p).terminalSize();
    // Watching, both tabs keep the job's size.
    expect(await size(page)).toEqual({ cols: 80, rows: 24 });
    expect(await size(other)).toEqual({ cols: 80, rows: 24 });
    // What the job reads as its size: `stty size` in it, then a sentinel printed last.
    let asked = 0;
    const sttySize = async (): Promise<string> => {
      asked += 1;
      await page.keyboard.type(`stty size; printf 'X-%s\\n' ${asked}`);
      await page.keyboard.press('Enter');
      await expect.poll(() => screenText(page), { timeout: 10_000 }).toMatch(new RegExp(`^X-${asked}\\s*$`, 'm'));
      const lines = (await screenText(page)).split('\n').map((l) => l.trimEnd());
      return lines[lines.indexOf(`X-${asked}`) - 1] ?? '';
    };

    // Taken over: the terminal fits the holder's tab, which is wider than 80 columns, and the job,
    // and the other tab, take its size.
    await page.getByTestId('app-lease-take-over').click();
    await expect(page.getByTestId('app-lease-state')).toHaveText('You’re in control.');
    await expect.poll(async () => (await size(page)).cols, { timeout: 10_000 }).toBeGreaterThan(80);
    const wide = await size(page);
    await expect.poll(() => size(other), { timeout: 10_000 }).toEqual(wide);
    expect(await sttySize()).toBe(`${wide.rows} ${wide.cols}`);

    // A smaller tab: a smaller job.
    await page.setViewportSize({ width: 900, height: 600 });
    await expect.poll(async () => (await size(page)).cols, { timeout: 10_000 }).toBeLessThan(wide.cols);
    const narrow = await size(page);
    await expect.poll(() => size(other), { timeout: 10_000 }).toEqual(narrow);
    expect(await sttySize()).toBe(`${narrow.rows} ${narrow.cols}`);

    // The other watcher's resize changes nothing.
    await other.setViewportSize({ width: 1280, height: 900 });
    expect(await sttySize()).toBe(`${narrow.rows} ${narrow.cols}`);
    expect(await size(other)).toEqual(narrow);

    // Handed back: the job keeps its size, and the agent's screen view is at it.
    await page.getByTestId('app-lease-hand-back').click();
    await expect(page.getByTestId('app-lease-state')).toHaveText('The agent is in control.');
    const screen = await rest(page, 'POST', `/sessions/${handle}/jobs/${job}`, { view: 'screen', yield_ms: 0 });
    expect(screen.status).toBe(200);
    const shown = screen.body['screen'] as { cols: number; rows: number; lines: string[] };
    expect({ cols: shown.cols, rows: shown.rows }).toEqual(narrow);
    expect(shown.lines).toContain(`${narrow.rows} ${narrow.cols}`);
    const listed = await pageApi(page, 'GET', '/me/agent-sessions');
    const mine = (listed.body.items as { handle: string; jobs: { job: string; cols: number; rows: number }[] }[]).find((s) => s.handle === handle);
    expect(mine?.jobs.map((j) => ({ cols: j.cols, rows: j.rows }))).toEqual([narrow]);
    await rest(page, 'POST', `/sessions/${handle}/jobs/${job}`, { chars: 'exit\n' });
  } finally {
    await rest(page, 'DELETE', `/sessions/${handle}`);
  }
});

// A person's own session beside a full list of their agents' sessions (in a 1280 x
// 800 window the old page's boxes around it squeezed a person's terminal to two rows and their
// desktop to 0 px). In the app the agents' sessions are the Inbox's, a view of its own, and the
// workspace's chrome doesn't grow with them; the promise is the same: in this 500 px high window,
// with six agent sessions listed, a person's terminal and desktop keep a usable size (200 px, the
// old floor of max(12rem, 40vh) here), wholly in the window, and work.
// require_observer: the `--dev` server's policy (global-setup.ts) lets an agent use the pointer and
// the keyboard, and type into a job, on a target tagged `watched` only while a person watches its
// session in a visible tab. Each act and each line typed is a new one: a call sent again as it was
// answers what it answered before.

/** An agent's act on `handle` at a place of its own: its status and error code. */
async function actOnce(page: Page, handle: string, n: number): Promise<{ status: number; code: string | undefined }> {
  const acted = await rest(page, 'POST', `/sessions/${handle}/act`, { space: 'screen', return: 'none', actions: [{ type: 'move', x: 100 + n, y: 100 }] });
  return { status: acted.status, code: (acted.body['error'] as { code?: string } | undefined)?.code };
}

test("an agent's act the policy wants watched waits for a person's visible tab on its desktop", async ({ page }) => {
  test.setTimeout(120_000);
  const d = await desktopFor(env('SALSA_E2E_STATE'), [], ['--tag', 'watched']);
  try {
    const opened = await rest(page, 'POST', '/sessions', { target: d.target, open_key: `watched-${randomBytes(4).toString('hex')}` });
    expect(opened.status).toBe(201);
    const handle = opened.body['handle'] as string;
    let n = 0;

    // No one watches: the act is refused, retryable, with what to do; seeing the screen isn't.
    const alone = await rest(page, 'POST', `/sessions/${handle}/act`, { space: 'screen', return: 'none', actions: [{ type: 'move', x: 90, y: 100 }] });
    expect(alone.status).toBe(403);
    const error = alone.body['error'] as { code: string; message: string; retryable: boolean };
    expect(error.code).toBe('observer_required');
    expect(error.retryable).toBe(true);
    expect(error.message).toContain(`only while a person watches session ${handle} in a visible tab`);
    expect(error.message).toContain('(required by e2e-watched)');
    expect((await rest(page, 'POST', `/sessions/${handle}/observe`, {})).status).toBe(200);

    // The person opens its Watch tab: the agent's next act works, with the agent still in control.
    await page.goto(appUrl());
    await openInbox(page);
    const { w, which } = await watchFrom(page, sessionRow(page, handle).getByTestId('app-inbox-session-watch'));
    await psnrAtLeast(page, d.vnc, 40, 15_000, which);
    await expect(w.getByTestId('app-lease-state')).toHaveText('The agent is in control.');
    expect(await actOnce(page, handle, (n += 1))).toEqual({ status: 200, code: undefined });

    // They put another page of the app in front of it: refused again, once the server hears.
    await openInbox(page);
    await expect.poll(async () => (await actOnce(page, handle, (n += 1))).code, { timeout: 10_000 }).toBe('observer_required');
    // Back on its tab, by its Watch link: the act works again.
    await sessionRow(page, handle).getByTestId('app-inbox-session-watch').click();
    await panelOpen(w);
    await expect.poll(async () => (await actOnce(page, handle, (n += 1))).status, { timeout: 10_000 }).toBe(200);

    // The tab closed (the page left): no one watches.
    await page.goto('about:blank');
    await expect.poll(async () => (await actOnce(page, handle, (n += 1))).code, { timeout: 10_000 }).toBe('observer_required');
    expect((await rest(page, 'DELETE', `/sessions/${handle}`)).status).toBe(204);
  } finally {
    await d.done();
  }
});

test("typing into a job the policy wants watched waits for a person's visible tab on the job", async ({ page }) => {
  test.setTimeout(120_000);
  const t = sshTargetFor(env('SALSA_E2E_STATE'), ['--tag', 'watched']);
  let handle = '';
  try {
    const opened = await rest(page, 'POST', '/sessions', { target: t.target, open_key: `watched-${randomBytes(4).toString('hex')}` });
    expect(opened.status).toBe(201);
    handle = opened.body['handle'] as string;
    // Starting the job isn't what the permit names; typing into it is.
    const run = await rest(page, 'POST', `/sessions/${handle}/jobs`, { cmd: JOB, tty: true, cols: 80, rows: 24, yield_ms: 1000 });
    expect(run.status).toBe(201);
    const job = run.body['job'] as string;
    let n = 0;
    const typed = async () => {
      const wrote = await rest(page, 'POST', `/sessions/${handle}/jobs/${job}`, { chars: `echo typed-${(n += 1)}\n`, yield_ms: 0 });
      return { status: wrote.status, code: (wrote.body['error'] as { code?: string } | undefined)?.code };
    };
    expect(await typed()).toEqual({ status: 403, code: 'observer_required' });

    // The person watches the job: the agent types, and they see it.
    await page.goto(appUrl());
    await openInbox(page);
    const { which } = await watchFrom(page, sessionRow(page, handle).getByTestId('app-inbox-session-watch'));
    await expect.poll(() => screenText(page, which), { timeout: 10_000 }).toContain('job$');
    expect((await typed()).status).toBe(200);
    await expect.poll(() => screenText(page, which), { timeout: 10_000 }).toMatch(new RegExp(`^typed-${n}\\s*$`, 'm'));

    // The browser hides the page (another browser tab in front, a minimized window): refused.
    const hide = (hidden: boolean) =>
      page.evaluate((state) => {
        Object.defineProperty(document, 'visibilityState', { configurable: true, get: () => state });
        document.dispatchEvent(new Event('visibilitychange'));
      }, hidden ? 'hidden' : 'visible');
    await hide(true);
    await expect.poll(async () => (await typed()).code, { timeout: 10_000 }).toBe('observer_required');
    // Shown again: the agent types on.
    await hide(false);
    await expect.poll(async () => (await typed()).status, { timeout: 10_000 }).toBe(200);
  } finally {
    if (handle !== '') await rest(page, 'DELETE', `/sessions/${handle}`);
    t.done();
  }
});

test("a person's own terminal and desktop keep a usable size beside a full Agents box", async ({ page }) => {
  test.setTimeout(120_000);
  await page.setViewportSize({ width: 1280, height: 500 });
  const d = await desktopFor(env('SALSA_E2E_STATE'));
  const handles: string[] = [];
  try {
    for (let i = 0; i < 6; i++) {
      const opened = await rest(page, 'POST', '/sessions', { target: 'dev-ssh', open_key: `full-${randomBytes(4).toString('hex')}` });
      expect(opened.status).toBe(201);
      handles.push(opened.body['handle'] as string);
    }
    await page.goto(appUrl());
    await openInbox(page);
    for (const handle of handles) await expect(page.getByTestId(`app-inbox-session-${handle}`)).toBeAttached({ timeout: 8000 });
    // The list is full: it runs past the window's foot.
    const list = (await page.getByTestId('app-inbox-sessions').boundingBox())!;
    expect(list.y + list.height).toBeGreaterThan(500);

    // The person's terminal keeps its floor, wholly in the window, and it works.
    await openFromHome(page, 'dev-ssh');
    const p = panel(page, 'dev-ssh');
    await panelOpen(p);
    const terminal = panelElement(p);
    await expect.poll(async () => (await terminal.boundingBox())?.height ?? 0).toBeGreaterThanOrEqual(200);
    await terminal.scrollIntoViewIfNeeded();
    const box = (await terminal.boundingBox())!;
    expect(box.y).toBeGreaterThanOrEqual(0);
    expect(box.y + box.height).toBeLessThanOrEqual(500);
    await expect.poll(async () => (await hookOf(page, 'app-panel-dev-ssh').terminalSize()).rows).toBeGreaterThanOrEqual(12);
    await terminal.click();
    await page.keyboard.type('echo usable-$((9+9))');
    await page.keyboard.press('Enter');
    await expect.poll(() => screenText(page, 'app-panel-dev-ssh'), { timeout: 10_000 }).toMatch(/^usable-18\s*$/m);
    await p.getByTestId('app-session-menu').click();
    await p.getByTestId('app-session-close').click();
    await expect(p).toHaveCount(0);

    // The person's desktop keeps the same floor, and draws.
    await openFromHome(page, d.target);
    const q = panel(page, d.target);
    await panelOpen(q);
    const desktop = panelElement(q);
    await expect(desktop).toBeVisible();
    expect((await desktop.boundingBox())?.height ?? 0).toBeGreaterThanOrEqual(200);
    await desktop.scrollIntoViewIfNeeded();
    const dbox = (await desktop.boundingBox())!;
    expect(dbox.y).toBeGreaterThanOrEqual(0);
    expect(dbox.y + dbox.height).toBeLessThanOrEqual(500);
    await psnrAtLeast(page, d.vnc, 40, 15_000, `app-panel-${d.target}`);
    await q.getByTestId('app-session-menu').click();
    await q.getByTestId('app-session-close').click();
    await expect(q).toHaveCount(0);
  } finally {
    for (const handle of handles) await rest(page, 'DELETE', `/sessions/${handle}`);
    await d.done();
  }
});

// An agent's sessions coming and going never resize a person's terminal: the old page's Agents box
// grew and shrank with them, and resized the terminal below it under the person typing in it (a
// parallel test's agent session ended mid-key in s4-perf, and the resize dropped that key's
// typeahead prediction). In the app the terminal is in the workspace, and the banner's Inbox is
// what follows the agents: their sessions start and end while the app reads them, and the
// terminal's grid and box, and the banner's height, stay as they were.
test("an agent's sessions coming and going never resize a person's terminal", async ({ page }) => {
  test.setTimeout(60_000);
  // Its prompt shown: the terminal has its first picture, at the size the page asked for (until
  // then the page's emulator is at its own 80 × 24).
  await openAppShell(page);
  await expect(page.getByTestId('app-nav-inbox')).toBeVisible({ timeout: 8000 });
  const terminal = page.getByTestId('app-session-terminal');
  const sizes = async () => ({
    grid: await hookOf(page).terminalSize(),
    height: Math.round((await terminal.boundingBox())?.height ?? 0),
    banner: Math.round((await page.locator('header.shell-banner').boundingBox())?.height ?? 0),
    // The banner is the navigation beside the session, and its width is what would move it.
    side: Math.round((await page.locator('header.shell-banner').boundingBox())?.width ?? 0),
  });
  const before = await sizes();
  expect(before.grid.cols).toBeGreaterThan(0);
  expect(before.side).toBeGreaterThan(0);
  const handles: string[] = [];
  try {
    for (let i = 0; i < 3; i++) {
      const opened = await rest(page, 'POST', '/sessions', { target: 'dev-ssh', open_key: `still-${randomBytes(4).toString('hex')}` });
      expect(opened.status).toBe(201);
      handles.push(opened.body['handle'] as string);
    }
    await expect
      .poll(async () => {
        const listed = await listedHandles(page);
        return handles.every((h) => listed.includes(h));
      }, { timeout: 8000 })
      .toBe(true);
    expect(await sizes()).toEqual(before);
    for (const handle of handles.splice(0)) {
      await rest(page, 'DELETE', `/sessions/${handle}`);
      await expect.poll(async () => (await listedHandles(page)).includes(handle), { timeout: 8000 }).toBe(false);
    }
    expect(await sizes()).toEqual(before);
    await expect(page.getByTestId('app-session-status')).toHaveText('Open');
  } finally {
    for (const handle of handles) await rest(page, 'DELETE', `/sessions/${handle}`);
  }
});

test("a watcher sees where the agent's pointer is", async ({ page }) => {
  test.setTimeout(90_000);
  const d = await desktopFor(env('SALSA_E2E_STATE'));
  try {
    const opened = await rest(page, 'POST', '/sessions', { target: d.target, open_key: `watch-${randomBytes(4).toString('hex')}` });
    expect(opened.status).toBe(201);
    const handle = opened.body['handle'] as string;
    await page.goto(appUrl(`sessions/${encodeURIComponent(handle)}?kind=desktop`));
    await desktopDrawn(page);
    const pointer = page.getByTestId('remote-pointer');
    for (const [x, y] of [
      [400, 300],
      [640, 480],
    ] as const) {
      const moved = await rest(page, 'POST', `/sessions/${handle}/act`, {
        space: 'screen',
        return: 'none',
        actions: [{ type: 'move', x, y }],
      });
      expect(moved.status).toBe(200);
      await expect(pointer).toBeVisible({ timeout: 5000 });
      // Its hotspot (the X cursor's, or the arrow's tip) is on the desktop pixel the agent moved to,
      // at the factor the desktop shows at (fitted to its panel). A shape's
      // pixels are desktop pixels; the arrow keeps its CSS size.
      const at = await desktopPoint(page, x, y);
      await expect
        .poll(
          async () => {
            const box = await pointer.boundingBox();
            const k = (await desktopResize(page)).shown;
            const shape = (await desktopStats(page)).cursor;
            const hot = shape === null || shape.width === 0 ? { x: 0, y: 0 } : { x: shape.hot_x / k, y: shape.hot_y / k };
            if (box === null) return Infinity;
            return Math.max(Math.abs(box.x + hot.x - (at.x - 0.5 / k)), Math.abs(box.y + hot.y - (at.y - 0.5 / k)));
          },
          { timeout: 5000 },
        )
        .toBeLessThanOrEqual(1);
    }
    await rest(page, 'DELETE', `/sessions/${handle}`);
  } finally {
    await d.done();
  }
});

test("another user sees and controls none of an agent's sessions", async ({ browser }) => {
  test.setTimeout(120_000);
  // Dave's connector token, made in Your agents, runs a tty job on dev-ssh.
  const dave = await appSignedIn(browser, 'dave@example.test', 'me/agents');
  const name = `watch-${randomBytes(4).toString('hex')}`;
  const { token } = await dialogToken(dave, name, ['shell_run'], ['dev-ssh']);
  const opened = await mcp(dave, token, 'session_open', { target: 'dev-ssh', open_key: name });
  expect(opened.isError).toBe(false);
  const handle = opened.sc['handle'] as string;
  const ran = await mcp(dave, token, 'shell_run', { handle, cmd: 'sleep 120', tty: true, cols: 80, rows: 24, yield_ms: 0 });
  expect(ran.isError).toBe(false);
  const job = ran.sc['job'] as string;
  const watch = `${handle}/${job}`;

  // Dave's Inbox lists the job, with its Watch link.
  await openInbox(dave);
  const link = sessionRow(dave, handle).getByTestId('app-inbox-session-watch');
  await expect(link).toBeVisible({ timeout: 8000 });
  await expect(link).toHaveAttribute('href', `/app/sessions/${encodeURIComponent(watch)}?kind=terminal`);

  // Bob's list doesn't have it, and his launch of its watch id fails as for nothing there.
  const bob = await appSignedIn(browser, 'bob@example.test');
  expect(await listedHandles(bob)).not.toContain(handle);
  await openInbox(bob);
  await expect(bob.getByTestId(`app-inbox-session-${handle}`)).toHaveCount(0);
  for (const id of [watch, handle]) {
    const launched = await pageApi(bob, 'POST', '/launches', { join: id });
    expect(launched.status).toBe(404);
  }
  // Dave's link, opened by bob, joins nothing.
  await bob.goto(appUrl(`sessions/${encodeURIComponent(watch)}?kind=terminal`, loginUrl()));
  await expect(bob.getByTestId('app-session-status')).toHaveText('Failed', { timeout: 15_000 });
  await expect(bob.getByTestId('app-session-error')).toContainText('This session is no longer there: it ended, or Salsa restarted.');
  // Nor may he pause it.
  const paused = await pageApi(bob, 'POST', `/me/agent-sessions/${handle}/lease`, { op: 'pause' });
  expect(paused.status).toBe(404);
  await mcp(dave, token, 'session_close', { handle });
  await dave.context().close();
  await bob.context().close();
});

// Watching in depth: an admin watches any agent's session, from the live sessions: frank (an
// admin) watches dave's connector token's tty job, takes it over, types and hands it back. His
// watch and his lease changes are audited as his, and the agent's calls are refused meanwhile.
test("an admin watches another person's agent from the live sessions, takes it over and hands it back", async ({ browser }) => {
  test.setTimeout(120_000);
  const dave = await appSignedIn(browser, 'dave@example.test', 'me/agents');
  const name = `admin-${randomBytes(4).toString('hex')}`;
  const { token } = await dialogToken(dave, name, ['shell_run', 'shell_write'], ['dev-ssh']);
  const opened = await mcp(dave, token, 'session_open', { target: 'dev-ssh', open_key: name });
  expect(opened.isError).toBe(false);
  const handle = opened.sc['handle'] as string;
  const frank = await appSignedIn(browser, 'frank@example.test', 'live');
  try {
    const ran = await mcp(dave, token, 'shell_run', { handle, cmd: JOB, tty: true, cols: 80, rows: 24, yield_ms: 1000 });
    expect(ran.isError).toBe(false);
    const job = ran.sc['job'] as string;

    // The live sessions list it, with a Watch link to its tty job.
    let id = '';
    await expect
      .poll(async () => {
        const listed = await pageApi(frank, 'GET', '/live-sessions');
        const item = (listed.body.items as { id: string; handle: string | null; watch: string | null }[]).find((i) => i.handle === handle);
        id = item?.id ?? '';
        return item?.watch;
      })
      .toBe(`${handle}/${job}`);
    const card = frank.getByTestId('app-live-card').filter({ has: frank.getByTestId(`app-live-${id}`) });
    const link = card.getByTestId('app-live-watch');
    await expect(link).toHaveAttribute('href', `/app/sessions/${encodeURIComponent(`${handle}/${job}`)}?kind=terminal`);
    const { w, which } = await watchFrom(frank, link);
    await expect(w.getByTestId('app-lease-state')).toHaveText('The agent is in control.');
    await expect.poll(() => screenText(frank, which), { timeout: 10_000 }).toContain('job$');
    // His name is among those watching.
    await frank.getByTestId('app-nav-live').click();
    await expect(card.getByTestId('app-live-watching')).toHaveText(/^Watching: .*\bfrank\b/);
    await frank.goBack();
    await panelOpen(w);

    await w.getByTestId('app-lease-take-over').click();
    await expect(w.getByTestId('app-lease-state')).toHaveText('You’re in control.');
    await frank.keyboard.type('echo by-the-$((1+1))nd');
    await frank.keyboard.press('Enter');
    await expect.poll(() => screenText(frank, which), { timeout: 10_000 }).toMatch(/^by-the-2nd\s*$/m);
    const refused = await mcp(dave, token, 'shell_write', { handle, job, view: 'screen' });
    expect(refused.isError).toBe(true);
    expect(refused.sc['code']).toBe('control_revoked');
    await w.getByTestId('app-lease-hand-back').click();
    await expect(w.getByTestId('app-lease-state')).toHaveText('The agent is in control.');
    const screen = await mcp(dave, token, 'shell_write', { handle, job, view: 'screen' });
    expect(screen.isError).toBe(false);

    // The watch and the lease's changes are frank's, in the audit log.
    const frankId = (await pageApi(frank, 'GET', '/me')).body.id as string;
    const watched = await pageApi(frank, 'GET', `/audit?action=session.watched&subject=${id}`);
    expect((watched.body.items as { actor: string }[]).map((e) => e.actor)).toContain(frankId);
    const leased = await pageApi(frank, 'GET', `/audit?action=session.lease&subject=${id}`);
    const ops = (leased.body.items as { actor: string; detail: { op: string } }[]).map((e) => [e.actor, e.detail.op]);
    expect(ops).toEqual(expect.arrayContaining([[frankId, 'take_over'], [frankId, 'hand_back']]));
    await mcp(dave, token, 'shell_write', { handle, job, chars: 'exit\n' });
  } finally {
    await mcp(dave, token, 'session_close', { handle });
    await dave.context().close();
    await frank.context().close();
  }
});

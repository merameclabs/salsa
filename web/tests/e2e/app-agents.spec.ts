// Agents' access in the app (Agents' access), on the login server (frank admin, alice ops): an admin makes
// a service principal in the app, whose key the browser makes; the key and the agent file it offers
// to save work with `salsa exec` at once. The admin kills it (its next call is refused, and it is
// in the kills in force), lifts the kill (the next runs), sets a policy that holds its next command
// and sets the policy back, changes its roles, and removes it; each change is audited as frank.
// Someone who isn't an admin has no Agents in the banner, and the forbidden state there.
//
// The policy is the server's, and the suite's workers share the server: each repeat of this test
// sets it in turn (a lock in the login server's state directory, taken with a deadline), its hold
// names this repeat's own principal alone, and the text it sets back is the one it read.

import { execFile } from 'node:child_process';
import { chmodSync, mkdtempSync, readFileSync, rmSync, statSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';

import { type Page, expect, test } from '@playwright/test';

import { appSignedIn, appUrl, auditEntries, focused, headingFocused, meOf } from './app-helpers.ts';
import { alone } from './app-policy-helpers.ts';
import { screenText } from './app-recordings-helpers.ts';
import { loginUrl } from './helpers.ts';

function env(name: string): string {
  const value = process.env[name];
  if (value === undefined || value === '') throw new Error(`${name} isn't set: run through playwright's global setup`);
  return value;
}

/** `salsa ARGS` in `cwd`: its exit status, stdout and stderr. */
function salsa(args: readonly string[], cwd?: string): Promise<{ code: number; stdout: string; stderr: string }> {
  return new Promise((resolve) => {
    execFile(env('SALSA_E2E_BIN'), args, { timeout: 60_000, cwd }, (error, stdout, stderr) => {
      const code = error === null ? 0 : typeof error.code === 'number' ? error.code : -1;
      resolve({ code, stdout, stderr });
    });
  });
}

/** `salsa exec --agent-file FILE dev-ssh -- CMD`: its exit status, stdout and stderr. */
function salsaExec(agentFile: string, cmd: string): Promise<{ code: number; stdout: string; stderr: string }> {
  return salsa(['exec', '--agent-file', agentFile, 'dev-ssh', '--', cmd]);
}

/** Saves the file the button `testId` offers into `dir`, under the name it offers: its path. */
async function saveOffered(page: Page, testId: string, dir: string): Promise<string> {
  const [download] = await Promise.all([page.waitForEvent('download'), page.getByTestId(testId).click()]);
  const file = path.join(dir, download.suggestedFilename());
  await download.saveAs(file);
  return file;
}


test('an admin makes a service principal whose files work, kills and lifts it, holds it by policy and removes it @app', async ({ browser }, info) => {
  test.setTimeout(180_000);
  const name = `e2e-bot-${info.repeatEachIndex}-${Math.random().toString(16).slice(2, 8)}`;
  const dir = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-agent-'));
  const ca = path.join(env('SALSA_E2E_LOGIN_STATE'), 'tls', 'cert.pem');
  const frank = await appSignedIn(browser, 'frank@example.test');
  const frankId = (await meOf(frank)).id;

  try {
    // Agents in the banner, then Add: name, roles, and the CA file the agent file names.
    await frank.getByTestId('app-nav-agents').click();
    await expect(frank).toHaveURL(appUrl('admin/agents', loginUrl()));
    await expect(frank.getByTestId('app-nav-agents')).toHaveAttribute('aria-current', 'page');
    await expect(frank.getByTestId('app-agents-nav-principals')).toHaveAttribute('aria-current', 'page');
    await frank.getByTestId('app-agents-add').click();
    await expect(frank).toHaveURL(appUrl('admin/agents/new', loginUrl()));
    // No name: the form says so, and nothing is made.
    await frank.getByTestId('app-agents-new-save').click();
    await expect(frank.getByTestId('app-agents-new-errors')).toBeFocused();
    await expect(frank.getByTestId('app-agents-new-errors')).toContainText('Give it a name.');
    // A name against the rule: the rule in words, not the server's pattern.
    await frank.getByTestId('app-agents-new-name').fill('Bad_Name');
    await frank.getByTestId('app-agents-new-save').click();
    await expect(frank.getByTestId('app-agents-new-errors')).toContainText('Use lowercase letters, digits and hyphens');
    await expect(frank.getByTestId('app-agents-new-errors')).not.toContainText('^[a-z0-9]');
    await expect(frank.getByTestId('app-agents-new-errors')).toContainText('at most 63 characters');
    // A role against the rule: the rule in words too.
    await frank.getByTestId('app-agents-new-name').fill(name);
    await frank.getByTestId('app-agents-new-roles').fill('ops Bad_Role');
    await frank.getByTestId('app-agents-new-save').click();
    await expect(frank.getByTestId('app-agents-new-errors')).toContainText('Each role is lowercase letters, digits and hyphens');
    await expect(frank.getByTestId('app-agents-new-errors')).not.toContainText('^[a-z0-9]');
    await frank.getByTestId('app-agents-new-roles').fill('ops');
    // The CA file is under More options: a server with a public certificate needs none.
    await expect(frank.getByTestId('app-agents-new-ca')).toBeHidden();
    await frank.getByTestId('app-agents-new-more-summary').click();
    await frank.getByTestId('app-agents-new-ca').fill(ca);
    await frank.getByTestId('app-agents-new-save').click();

    // The files' step: its heading has the focus; the key and the agent file are saved.
    await expect(frank.locator('#app-agents-files-heading')).toBeFocused();
    await expect(frank.getByTestId('app-agents-files-chmod')).toContainText(`chmod 600 ${name}-key.pem`);
    await expect(frank.getByTestId('app-agents-files-mcp')).toHaveText(`An MCP client (Cursor, VS Code) starts: salsa mcp --agent-file ${name}-agent.json`);
    // Each command has Copy beside it, and the key's Save is the one primary button.
    for (const line of ['chmod', 'use', 'mcp']) await expect(frank.getByTestId(`app-agents-files-${line}-copy`)).toHaveText('Copy');
    await expect(frank.getByTestId('app-agents-files').locator('.ds-button.primary')).toHaveText(['Save the key']);
    const key = await saveOffered(frank, 'app-agents-files-key', dir);
    const agentFile = await saveOffered(frank, 'app-agents-files-agent', dir);
    expect(path.basename(key)).toBe(`${name}-key.pem`);
    expect(path.basename(agentFile)).toBe(`${name}-agent.json`);
    await expect(frank.getByTestId('app-agents-files-said')).toHaveText(`Saved ${name}-agent.json.`);
    expect(JSON.parse(readFileSync(agentFile, 'utf8'))).toEqual({ url: loginUrl(), principal: name, key_file: `${name}-key.pem`, ca_file: ca });
    expect(readFileSync(key, 'utf8')).toMatch(/^-----BEGIN PRIVATE KEY-----\n[A-Za-z0-9+/=\n]+-----END PRIVATE KEY-----\n$/);
    // salsa refuses a key others can read, as the page says; with chmod 600 it works at once.
    chmodSync(key, 0o644);
    const loose = await salsaExec(agentFile, 'true');
    expect(loose.stderr).toContain('chmod 600');
    chmodSync(key, 0o600);
    expect(statSync(key).mode & 0o777).toBe(0o600);
    const ran = await salsaExec(agentFile, 'echo e2e-agent-ok');
    expect(ran, ran.stderr).toMatchObject({ code: 0, stdout: 'e2e-agent-ok\n' });
    // The page's example runs as written, in the files' directory, with a target and a command.
    const example = /: salsa (exec .+ TARGET -- COMMAND)$/.exec((await frank.getByTestId('app-agents-files-use').textContent()) ?? '');
    expect(example, 'the page shows a salsa exec example').not.toBeNull();
    const words = (example?.[1] ?? '').split(' ').map((w) => (w === 'TARGET' ? 'dev-ssh' : w === 'COMMAND' ? 'true' : w));
    const asShown = await salsa(words, dir);
    expect(asShown, asShown.stderr).toMatchObject({ code: 0 });

    // Done: the list, with what was added.
    await frank.getByTestId('app-agents-files-done').click();
    await expect(frank).toHaveURL(appUrl('admin/agents', loginUrl()));
    await expect(frank.getByTestId('app-agents-status')).toHaveText(`Added ${name}.`);
    await expect(frank.getByTestId(`app-agents-state-${name}`)).toHaveText('Active');

    // Kill, with a reason: refused from its next call, and listed as killed; the focus goes to Lift.
    await frank.getByTestId(`app-agents-kill-${name}`).click();
    await expect(frank.getByTestId('app-agents-kill-cancel')).toBeFocused();
    await frank.getByTestId('app-agents-kill-reason').fill('e2e kill');
    await frank.getByTestId('app-agents-kill-confirm').click();
    await expect(frank.getByTestId('app-agents-status')).toHaveText(new RegExp(`^Killed ${name}: \\d+ sessions?\\b`));
    await expect(frank.getByTestId(`app-agents-state-${name}`)).toHaveText(/^Killed /);
    await expect(frank.getByTestId(`app-agents-lift-${name}`)).toBeFocused();
    const killedRow = frank.getByTestId('app-agents-kills-table').locator('tr', { hasText: name });
    await expect(killedRow).toContainText('e2e kill');
    await expect(killedRow).toContainText('Agent with its own key');
    // Who killed it, as people know them: the email, not the user id.
    await expect(killedRow).toContainText('frank@example.test');
    await expect(killedRow).not.toContainText(frankId);
    const refused = await salsaExec(agentFile, 'echo never');
    expect(refused.code).not.toBe(0);
    expect(refused.stderr).toContain('agent_killed');
    // Lift it by the keyboard: its calls run again, and the focus goes to Kill.
    await frank.keyboard.press('Enter');
    await expect(frank.getByTestId('app-agents-status')).toHaveText(`Lifted the kill of ${name}: its calls are taken again.`);
    await expect(frank.getByTestId(`app-agents-kill-${name}`)).toBeFocused();
    expect(await focused(frank)).toBe(`app-agents-kill-${name}`);
    const again = await salsaExec(agentFile, 'echo lifted');
    expect(again, again.stderr).toMatchObject({ code: 0, stdout: 'lifted\n' });

    // What it did: its recording opens with all of it on the screen, and Play starts from the top.
    const watcher = await frank.context().newPage();
    // Its session after the kill has a recording of its own, begun perhaps in the same second as the
    // first's: the one that holds the command, once that is stored whole.
    const read = async (path: string) => (await watcher.request.get(`${loginUrl()}/api/v1/recordings${path}`, { headers: { 'sec-fetch-site': 'same-origin' } })).text();
    let lifted = '';
    await expect
      .poll(
        async () => {
          for (const { id } of (JSON.parse(await read(`?q=${name}`)) as { items: { id: string }[] }).items) {
            const cast = await read(`/${id}/cast`);
            if (cast.includes('$ echo lifted') && cast.includes('[exited 0]')) lifted = id;
          }
          return lifted;
        },
        { timeout: 15_000 },
      )
      .not.toBe('');
    // The length the page is told may be behind what is stored, as a live recording's is: the end is
    // that of what the player read.
    const told = { ...(JSON.parse(await read(`/${lifted}`)) as object), duration_ms: 1 };
    await watcher.route(`**/api/v1/recordings/${lifted}`, (r) => r.fulfill({ json: told }));
    await watcher.goto(appUrl(`recordings?q=${name}`, loginUrl()));
    await watcher.getByTestId(`salsa-recording-${lifted}`).click();
    await expect(watcher.getByTestId('app-recording-details')).toContainText(name);
    await expect.poll(() => screenText(watcher), { timeout: 15_000 }).toMatch(/\$ echo lifted[^]*lifted[^]*\[exited 0\]/);
    await expect(watcher.getByTestId('app-player-state')).toHaveText('Paused');
    await watcher.getByTestId('app-player-toggle').click();
    await expect(watcher.getByTestId('app-player-state')).toHaveText('Ended', { timeout: 15_000 });
    await expect.poll(() => screenText(watcher)).toContain('[exited 0]');
    // It acts for no one, so it isn't among the agents of the Inbox: the way to it is there.
    await watcher.route('**/api/v1/me/agent-sessions*', (r) => r.fulfill({ json: { items: [], next_cursor: null } }));
    await watcher.goto(appUrl('inbox', loginUrl()));
    await expect(watcher.getByTestId('app-inbox-sessions-empty')).toHaveText('No agent that acts for you has a session open.');
    await watcher.getByTestId('app-live-now-link').click();
    await expect(watcher).toHaveURL(appUrl('live', loginUrl()));
    await watcher.close();

    // The policy: a check finds a bad text's problems; a hold on this principal, saved, refuses its
    // next command; the text read is set back.
    await alone('policy', async () => {
      await frank.getByTestId('app-agents-nav-policy').click();
      await expect(frank).toHaveURL(appUrl('admin/policy', loginUrl()));
      const text = frank.getByTestId('app-policy-text');
      await expect(text).not.toHaveValue('');
      const original = await text.inputValue();
      await text.fill(`${original}\npermit (principal, action, resource) when { resource.nothing };\n`);
      await frank.getByTestId('app-policy-check').click();
      await expect(frank.getByTestId('app-policy-problems')).toContainText(/It has \d+ problems?:/);
      await expect(text).toHaveAttribute('aria-invalid', 'true');
      const hold = `${original}\n@id("hold-${name}")\n@hold("confirm")\npermit (principal, action == Salsa::Action::"shell.run", resource)\nwhen { principal.name == "${name}" };\n`;
      await text.fill(hold);
      await frank.getByTestId('app-policy-check').click();
      await expect(frank.getByTestId('app-policy-said')).toHaveText(/^No problems: \d+ policies\.$/);
      await frank.getByTestId('app-policy-save').click();
      await expect(frank.getByTestId('app-policy-said')).toHaveText(/^Saved: version \d+ is in force\.$/);
      await expect(frank.getByTestId('app-policy-ids')).toContainText(`hold-${name}`);
      await expect(frank.getByTestId('app-policy-version')).toContainText('by frank@example.test.');
      await expect(frank.getByTestId('app-policy-version')).not.toContainText(frankId);
      const held = await salsaExec(agentFile, 'echo held');
      expect(held.code).not.toBe(0);
      expect(held.stderr).toContain('policy_denied');
      expect(held.stdout).toBe('');
      await text.fill(original);
      await frank.getByTestId('app-policy-save').click();
      await expect(frank.getByTestId('app-policy-ids')).not.toContainText(`hold-${name}`);
    });
    const unheld = await salsaExec(agentFile, 'echo unheld');
    expect(unheld, unheld.stderr).toMatchObject({ code: 0, stdout: 'unheld\n' });

    // Its roles: lab alone, so dev-ssh is no longer its.
    await frank.getByTestId('app-agents-nav-principals').click();
    await frank.getByTestId(`app-agents-actions-${name}`).click();
    await frank.getByTestId(`app-agents-roles-${name}`).click();
    await expect(frank.getByTestId('app-agents-roles-field')).toBeFocused();
    await expect(frank.getByTestId('app-agents-roles-field')).toHaveValue('ops');
    // A role against the rule: the dialog says it in words, and stays open.
    await frank.getByTestId('app-agents-roles-field').fill('lab Bad_Role');
    await frank.getByTestId('app-agents-roles-save').click();
    await expect(frank.locator('#app-agents-roles-field-error')).toContainText('Each role is lowercase letters, digits and hyphens');
    await expect(frank.locator('#app-agents-roles-field-error')).not.toContainText('^[a-z0-9]');
    await frank.getByTestId('app-agents-roles-field').fill('lab');
    await frank.getByTestId('app-agents-roles-save').click();
    await expect(frank.getByTestId('app-agents-status')).toHaveText(`Saved the roles of ${name}.`);
    await expect(frank.getByTestId('app-agents-table').locator('tr', { hasText: name })).toContainText('lab');
    const lab = await salsaExec(agentFile, 'true');
    expect(lab.stderr).toContain('not_found');

    // Kill it once more, so that its kill outlives it.
    await frank.getByTestId(`app-agents-kill-${name}`).click();
    await frank.getByTestId('app-agents-kill-confirm').click();
    await expect(frank.getByTestId(`app-agents-state-${name}`)).toHaveText(/^Killed /);
    const id = auditEntries(env('SALSA_E2E_LOGIN_STATE')).find((e) => e.action === 'principal.added' && (e.detail as { name?: string }).name === name)?.subject;
    expect(id).toMatch(/^sp-[0-9a-f]{24}$/);

    // Remove it: Cancel has the focus; confirmed, the row goes and the heading has the focus; its
    // calls are refused.
    await frank.getByTestId(`app-agents-actions-${name}`).click();
    await frank.getByTestId(`app-agents-remove-${name}`).click();
    await expect(frank.getByTestId('app-agents-remove-cancel')).toBeFocused();
    await frank.getByTestId('app-agents-remove-confirm').click();
    await expect(frank.getByTestId('app-agents-status')).toHaveText(`Removed ${name}.`);
    await expect(frank.getByTestId(`app-agents-principal-${name}`)).toHaveCount(0);
    await headingFocused(frank);
    const gone = await salsaExec(agentFile, 'true');
    expect(gone.code).not.toBe(0);
    // Its kill stays listed, by its id; lifted, the page says it no longer exists, not that its calls
    // are taken again.
    const outlived = frank.getByTestId('app-agents-kills-table').locator('tr', { has: frank.getByTestId(`app-agents-killed-${id}`) });
    await expect(outlived).toContainText(id ?? '');
    await outlived.getByTestId('app-agents-kills-lift').click();
    await expect(frank.getByTestId('app-agents-status')).toHaveText(`Lifted the kill of ${id}, an agent that no longer exists.`);
    await expect(frank.getByTestId(`app-agents-killed-${id}`)).toHaveCount(0);

    // Each change, audited as frank.
    const mine = auditEntries(env('SALSA_E2E_LOGIN_STATE')).filter((e) => e.subject === id || (e.action === 'policy.set' && e.actor === frankId));
    for (const action of ['principal.added', 'agent.killed', 'agent.lifted', 'principal.changed', 'principal.removed', 'policy.set']) {
      expect(mine.some((e) => e.action === action && e.actor === frankId), action).toBe(true);
    }
  } finally {
    rmSync(dir, { recursive: true, force: true });
    await frank.context().close();
  }
});

// What a person typed wraps in the Agents' tables, so that
// at an ordinary window width the whole of a kill's reason (the longest the server takes, 200
// characters, a long unbroken word among them) and the row's Lift are on the page, for an agent
// with the longest name (63 characters), with no sideways scroll in either table or the page. (A
// click scrolls its button into view, so the test measures the boxes.)
test("a kill's longest reason wraps in the kills' table, and the row's Lift stays on the page @app", async ({ browser }, info) => {
  test.setTimeout(120_000);
  const name = `e2e-long-${info.repeatEachIndex}-${Math.random().toString(16).slice(2, 8)}-`.padEnd(63, 'n');
  const words = 'Its key was pushed to a public repository, so it stays killed until its owner replaces it.';
  const reason = `${words} https://git.example/${'x'.repeat(60)} ${words}`.slice(0, 199) + '.';
  expect([...reason].length).toBe(200);
  const frank = await appSignedIn(browser, 'frank@example.test', 'admin/agents/new', { viewport: { width: 1280, height: 780 } });
  try {
    await frank.getByTestId('app-agents-new-name').fill(name);
    await frank.getByTestId('app-agents-new-roles').fill('ops');
    await frank.getByTestId('app-agents-new-save').click();
    await expect(frank.locator('#app-agents-files-heading')).toBeFocused();
    await frank.getByTestId('app-agents-files-done').click();
    await expect(frank.getByTestId(`app-agents-state-${name}`)).toHaveText('Active');

    // One character more than the server takes: refused in the dialog, at the field, and no kill.
    await frank.getByTestId(`app-agents-kill-${name}`).click();
    await frank.getByTestId('app-agents-kill-reason').fill(`${reason}!`);
    await frank.getByTestId('app-agents-kill-confirm').click();
    await expect(frank.locator('#app-agents-kill-reason-error')).toContainText('at most 200 characters');
    await expect(frank.getByTestId(`app-agents-state-${name}`)).toHaveText('Active');
    // The longest it takes: killed, and the kills' row has the whole of it.
    await frank.getByTestId('app-agents-kill-reason').fill(reason);
    await frank.getByTestId('app-agents-kill-confirm').click();
    await expect(frank.getByTestId(`app-agents-lift-${name}`)).toBeFocused();
    const row = frank.getByTestId('app-agents-kills-table').locator('tr', { hasText: name });
    const shown = row.getByTestId('app-agents-kills-reason');
    await expect(shown).toHaveText(reason);
    const lift = row.getByTestId('app-agents-kills-lift');
    await expect(lift).toBeVisible();

    // No sideways scroll, in either table or the page.
    for (const id of ['app-agents-kills-table', 'app-agents-table']) {
      const widths = await frank.getByTestId(id).evaluate((el) => {
        const box = el.parentElement as HTMLElement;
        return { scroll: box.scrollWidth, client: box.clientWidth, page: document.documentElement.scrollWidth, view: window.innerWidth };
      });
      expect(widths.scroll, `${id}: ${JSON.stringify(widths)}`).toBeLessThanOrEqual(widths.client);
      expect(widths.page, `${id}: ${JSON.stringify(widths)}`).toBeLessThanOrEqual(widths.view);
    }
    // The reason is on more than one line, and none of its words is cut off.
    const lines = await shown.evaluate((el) => {
      const height = el.getBoundingClientRect().height;
      return { lines: height / Number.parseFloat(getComputedStyle(el).lineHeight), scroll: el.scrollWidth, client: el.clientWidth };
    });
    expect(lines.lines, JSON.stringify(lines)).toBeGreaterThanOrEqual(2);
    expect(lines.scroll, JSON.stringify(lines)).toBeLessThanOrEqual(lines.client);
    // The reason, the kill's Lift and the principal's own Lift and menu are inside the window, where they are.
    for (const inside of [shown, lift, frank.getByTestId(`app-agents-lift-${name}`), frank.getByTestId(`app-agents-actions-${name}`)]) {
      const box = await inside.boundingBox();
      expect(box, 'a box').not.toBeNull();
      expect(box!.x).toBeGreaterThanOrEqual(0);
      expect(box!.x + box!.width).toBeLessThanOrEqual(1280);
    }

    // Lift, from the kills' row: the row goes, and the principal with it.
    await lift.click();
    await expect(frank.getByTestId('app-agents-status')).toHaveText(`Lifted the kill of ${name}: its calls are taken again.`);
    await expect(row).toHaveCount(0);
    await frank.getByTestId(`app-agents-actions-${name}`).click();
    await frank.getByTestId(`app-agents-remove-${name}`).click();
    await frank.getByTestId('app-agents-remove-confirm').click();
    await expect(frank.getByTestId(`app-agents-principal-${name}`)).toHaveCount(0);
  } finally {
    await frank.context().close();
  }
});

test('someone who is not an admin has no Agents, and the forbidden state at its views @app', async ({ browser }) => {
  const alice = await appSignedIn(browser, 'alice@example.test');
  await expect(alice.getByTestId('app-nav-recordings')).toBeVisible();
  await expect(alice.getByTestId('app-nav-agents')).toHaveCount(0);
  for (const where of ['admin/agents', 'admin/agents/new', 'admin/policy']) {
    await alice.goto(appUrl(where, loginUrl()));
    // The words fit every admin view, not only connections.
    await expect(alice.getByTestId('app-forbidden')).toContainText('Only an admin of this server can see this.');
  }
  await alice.context().close();
});

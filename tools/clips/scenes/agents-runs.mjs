// agents-runs: one person, several agents. The Runs page with five runs on five targets: two
// that need the person first, two at work, one ended. The person confirms the command one run
// holds, answers the question another asks, and opens a third to watch the agent on its desktop.
//
// Every run's model is a scripted one (tools/harness/agent-run: one vendor and one provider a
// run), so the caption must say that the agents' steps are scripted. The runs, the targets, the
// held command, the reply and the live desktop are Salsa's own. The stage has one SSH host and one
// desktop; the scene adds three SSH targets on an sshd of its own (ledger-db, tagged prod, where
// the built-in policy holds an agent's commands, files-01 and build-02), and removes them after.

import { spawn } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';

// The desktop fills the tab of a window this high, under the bar that says who is in control.
export const stage = { size: '1032x615', page: 'returns.html' };
export const viewport = { width: 1120, height: 760 };

const AGENT_RUN = 'tools/harness/agent-run';
const EXTRA = [['ledger-db', ['prod']], ['files-01', []], ['build-02', []]];

/** The files the runs' commands work on, in the stage's home (every target's shell starts there). */
function files(home) {
  const old = new Date(Date.now() - 60 * 86400e3);
  for (const dir of ['exports/2026-11', 'exports/2026-12', 'uploads/thumbnails', 'uploads/invoices', 'logs']) {
    fs.rmSync(path.join(home, dir), { recursive: true, force: true });
    fs.mkdirSync(path.join(home, dir), { recursive: true });
  }
  for (const month of ['2026-11', '2026-12']) {
    for (const f of ['orders.csv', 'refunds.csv', 'customers.csv']) fs.writeFileSync(path.join(home, 'exports', month, f), 'id,total\n'.repeat(2000));
  }
  for (let i = 0; i < 240; i++) {
    const file = path.join(home, 'uploads/thumbnails', `thumb-${String(i).padStart(4, '0')}.jpg`);
    fs.writeFileSync(file, Buffer.alloc(48 * 1024, i));
    if (i < 180) fs.utimesSync(file, old, old);
  }
  for (let i = 0; i < 12; i++) fs.writeFileSync(path.join(home, 'uploads/invoices', `invoice-${3100 + i}.pdf`), Buffer.alloc(20 * 1024, 1));
  const auth = [];
  for (let i = 0; i < 40; i++) auth.push(i % 3 === 0 && auth.filter((l) => l.includes('Failed')).length < 12 ? `sshd: Failed password for admin from 203.0.113.${7 + i}` : 'sshd: Accepted publickey for deploy');
  fs.writeFileSync(path.join(home, 'logs/auth.log'), `${auth.join('\n')}\n`);
  fs.writeFileSync(path.join(home, 'run-tests'), '#!/bin/sh\n# The clip\'s stand-in for a slow test suite.\nfor n in 1 2 3 4 5 6 7 8 9 10 11 12; do echo "suite $n of 12 ..."; sleep 10; done\necho "214 passed, 0 failed"\n', { mode: 0o755 });
}

/** An sshd of the scene's own that takes the extra targets' certificates, and those targets. */
async function extraTargets(clip) {
  const { stage: s } = clip;
  const env = { HOME: s.home, USER: process.env.USER, LOGNAME: process.env.USER, PATH: process.env.PATH, LANG: 'C.UTF-8', TERM: 'xterm-256color', SHELL: '/bin/sh' };
  const args = ['testenv', 'sshd', '--json', '--user-ca', path.join(s.dir, 'testenv', 'user-ca.pub'), '--home', s.home, ...EXTRA.flatMap(([name]) => ['--target', name])];
  const child = spawn(s.dev_bin, args, { cwd: s.home, env, detached: true, stdio: ['ignore', 'pipe', 'ignore'] });
  clip.cleanups.push(async () => {
    try { process.kill(-child.pid, 'SIGTERM'); } catch { /* gone */ }
  });
  const sshd = JSON.parse(await new Promise((resolve, reject) => {
    let out = '';
    child.stdout.on('data', (d) => { out += d; if (out.includes('\n')) resolve(out.split('\n')[0]); });
    child.once('exit', (code) => reject(new Error(`the scene's sshd exited (${code})`)));
  }));
  const base = (await clip.api('GET', `/admin/targets/${clip.targets.ssh}`)).settings;
  for (const [name, tags] of EXTRA) {
    await clip.api('DELETE', `/admin/targets/${name}`, undefined, { 'if-match': '*' }).catch(() => {});
    const settings = { ...base, name, tags, address: { ...base.address, port: sshd.port }, host_trust: { type: 'pin', sha256: sshd.host_key_sha256 } };
    await clip.api('PUT', `/admin/targets/${name}`, settings, { 'if-none-match': '*' });
    clip.cleanups.unshift(() => clip.api('DELETE', `/admin/targets/${name}`, undefined, { 'if-match': '*' }));
  }
}

/** One run on a scripted model of its own; stopped, with its vendor and provider, after the clip. */
async function run(clip, n, target, task, steps, { pace = 1.2 } = {}) {
  const out = await clip.sh(AGENT_RUN, [target, task, '--url', clip.url, '--provider', `scripted-${n}`, '--pace', String(pace), '--', ...steps]);
  clip.cleanups.unshift(() => clip.sh(AGENT_RUN, ['--stop', out.trim(), '--rm']));
  clip.notes.push('scripted models (tools/harness/agent-run) answered the agent loops');
  return JSON.parse(out).run;
}

export default async function (clip) {
  const { page } = clip;
  await page.goto(`${clip.url}/app/runs`);
  // The first-session tips would cover the desktop the person opens at the end.
  await page.evaluate(() => { localStorage.setItem('salsa.hint.chord', '1'); localStorage.setItem('salsa.hint.hand', '1'); });
  for (const r of (await clip.api('GET', '/runs')).items) {
    if (!r.ended_at) await clip.api('POST', `/runs/${r.id}/stop`).catch(() => {});
  }
  files(clip.stage.home);
  await extraTargets(clip);
  await clip.sh('xdotool', ['key', 'F5']);

  // Ended, then the two that will need the person, then the two at work.
  await run(clip, 1, clip.targets.ssh, 'Count yesterday’s failed sign-ins',
    ['shell', 'grep -c "Failed password" logs/auth.log', 'say', '12 sign-ins failed yesterday, all of them for the user admin.', 'done'], { pace: 0.3 });
  await run(clip, 2, 'ledger-db', 'Clear out last month’s export files',
    ['say', 'Last month’s exports are in exports/2026-11.', 'shell', 'rm -r exports/2026-11', 'say', 'Removed exports/2026-11: three files.', 'done'], { pace: 1.4 });
  await run(clip, 3, 'files-01', 'Find what is filling the disk',
    ['shell', 'du -sh uploads/*', 'chat', 'uploads/thumbnails is the biggest folder, and 180 of its 240 files are older than 30 days. Shall I delete those?',
      'say', 'I delete them.', 'shell', 'find uploads/thumbnails -type f -mtime +30 -delete', 'say', 'Deleted the 180 thumbnails older than 30 days.', 'done'], { pace: 1.4 });
  await run(clip, 4, 'build-02', 'Run the test suite and tell me what fails',
    ['say', 'I run the suite.', 'shell', './run-tests', 'say', 'All 214 tests pass.', 'done'], { pace: 0.5 });
  const row = (task) => page.getByTestId('app-runs-run').filter({ hasText: task });
  await row('Clear out').getByTestId('app-runs-run-confirm').waitFor();
  await row('Find what').getByTestId('app-run-reply').waitFor();
  await row('failed sign-ins').getByText('Done', { exact: true }).waitFor();
  const approve = ['click', '166', '352'];
  await run(clip, 5, clip.targets.vnc, 'Approve today’s returns under $200',
    ['say', 'I work through the returns.', 'click', '260', '195', ...approve, 'click', '260', '291', ...approve, 'click', '260', '339', ...approve,
      'click', '260', '387', ...approve, 'click', '260', '436', ...approve, 'click', '260', '484', ...approve, 'say', 'Approved six returns. R-2208 is over $200 and still waits.', 'done'], { pace: 2.2 });
  await row('Approve today').getByTestId('app-runs-run-watch').waitFor();
  await page.evaluate(() => document.activeElement?.blur());
  await page.mouse.move(700, 60);
  clip.at = { x: 700, y: 60 };
  await clip.pause(600);

  await clip.start();
  await clip.pause(1100);
  // The command an agent wants to run on a prod target waits for the person.
  await clip.click(row('Clear out').getByTestId('app-runs-run-confirm'));
  await clip.pause(1300);
  // Another asked a question: the answer is typed in its row.
  await clip.click(row('Find what').getByTestId('app-run-reply'));
  await clip.type('Yes, delete them', { delay: 60 });
  await clip.pause(200);
  await clip.click(row('Find what').getByTestId('app-run-reply-send'));
  await clip.pause(1500);
  // And a look at the one working on a desktop.
  await clip.click(row('Approve today').getByTestId('app-runs-run-watch'));
  await page.getByTestId('app-session-status').filter({ hasText: 'Open' }).first().waitFor();
  await clip.move({ x: 1030, y: 91 }, { ms: 600 });
  await clip.pause(5200);
}

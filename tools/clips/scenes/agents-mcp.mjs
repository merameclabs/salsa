// agents-mcp: an agent of one's own, connected over MCP, with the person still in charge. An MCP
// client in a terminal on the desktop calls Salsa's tools (`salsa mcp`: session_open, act) to
// approve returns in the browser window beside it; its session shows in the person's Inbox; they
// press Watch, see it work, take the desktop over, reject a return by hand and hand back. The client's call
// in between is refused (control_revoked); it waits with wait_event and goes on.
//
// The client is desk/mcp-client.py: a script, with no model. Where it clicks is written in it,
// and its window says so; the caption must too. It runs on the desktop it drives only so that one
// picture shows both: it reaches the desktop through Salsa, as any MCP client does.

import { spawn } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';

export const stage = { size: '1032x615', page: 'returns.html' };
export const viewport = { width: 1120, height: 760 };

// The browser window's client area, beside the terminal; and, with it there, where the page's
// rows, its Approve refund and its Reject are on the desktop.
const BROWSER = { x: 428, y: 22, width: 596, height: 511 };
const ROW_X = 640;
const APPROVE_X = 548;
const REJECT = { x: 668, y: 352 };
const ROW_2208 = { x: ROW_X, y: 243 };

export default async function (clip) {
  const { page, stage: s } = clip;
  await page.goto(`${clip.url}/app/inbox`);
  await page.evaluate(() => { localStorage.setItem('salsa.hint.chord', '1'); localStorage.setItem('salsa.hint.hand', '1'); });
  // The desktop: the browser window to the right, the client's terminal to the left.
  const win = (await clip.sh('xdotool', ['search', '--onlyvisible', '--class', 'chrom'])).trim().split('\n').pop();
  await clip.sh('xdotool', ['windowsize', win, String(BROWSER.width), String(BROWSER.height), 'windowmove', win, String(BROWSER.x), String(BROWSER.y)]);
  await clip.sh('xdotool', ['key', '--window', win, 'F5']);
  const go = path.join(s.dir, 'agents-mcp-go');
  const progress = path.join(s.dir, 'agents-mcp-progress');
  fs.rmSync(go, { force: true });
  fs.writeFileSync(progress, '');
  const env = { HOME: s.home, PATH: process.env.PATH, LANG: 'C.UTF-8', DISPLAY: s.display, CLIP_ROW_X: String(ROW_X), CLIP_APPROVE_X: String(APPROVE_X) };
  for (const v of ['FONTCONFIG_FILE', 'FONTCONFIG_PATH', 'XDG_DATA_DIRS', 'LOCALE_ARCHIVE']) if (process.env[v]) env[v] = process.env[v];
  const xterm = spawn('xterm', ['-T', 'MCP client: a script, no model', '-fa', 'DejaVu Sans Mono:pixelsize=15', '-geometry', '44x28+6+22', '-bg', '#0f1720', '-fg', '#e6edf3', '+sb', '-e',
    'python3', '-I', path.resolve('tools/clips/desk/mcp-client.py'), '--go', go, '--pace', '1.1', '--progress', progress,
    clip.targets.vnc, '--', s.bin, 'mcp', '--state-dir', s.state_dir], { cwd: s.home, env, detached: true, stdio: 'ignore' });
  clip.cleanups.push(async () => {
    try { process.kill(-xterm.pid, 'SIGTERM'); } catch { /* gone */ }
  });
  // It opens its session and waits there until the recording starts: the Inbox lists the session.
  const watch = page.getByRole('link', { name: /Watch/ }).or(page.getByRole('button', { name: /Watch/ })).first();
  await watch.waitFor({ timeout: 60000 });
  await page.evaluate(() => document.activeElement?.blur());
  await page.mouse.move(820, 300);
  clip.at = { x: 820, y: 300 };
  await clip.pause(500);
  const approved = (n) => fs.readFileSync(progress, 'utf8').split('\n').filter(Boolean).length >= n;
  const until = async (test) => { while (!test()) await clip.pause(40); };

  await clip.start();
  await clip.pause(700);
  // The client's session is in the person's Inbox: they open it, and the client starts to work.
  await clip.click(watch);
  fs.writeFileSync(go, '');
  await page.getByTestId('app-session-status').filter({ hasText: 'Open' }).first().waitFor();
  const desktop = page.getByTestId('app-session-desktop');
  const at = async ({ x, y }) => {
    const b = await desktop.boundingBox();
    return { x: b.x + (x * b.width) / 1032, y: b.y + (y * b.height) / 615 };
  };
  // After its second return the person takes over, rejects the large one and hands back.
  const take = page.getByTestId('app-lease-take-over');
  await clip.move(take);
  await until(() => approved(2));
  await clip.click(take, { rest: 0 });
  await clip.pause(700);
  await clip.click(await at(ROW_2208));
  await clip.pause(500);
  await clip.click(await at(REJECT));
  await clip.pause(900);
  await clip.click(page.getByTestId('app-lease-hand-back'));
  await clip.move({ x: 860, y: 36 }, { ms: 500 });
  // The client goes on.
  await until(() => approved(3));
  await clip.pause(2600);
}

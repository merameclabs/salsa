// take-over: an agent reaches a step only a person can do, and the person does it. The agent
// approves returns on a desktop until one asks for a manager's password; it asks for its person,
// who clicks into the desktop (which takes it over), types the password, tells the agent what
// they did and hands back. The agent goes on with the next return.
//
// The model is a scripted one (tools/harness/agent-run), so the caption must say that the agent's
// steps are scripted. The run, its request for a person, the take-over, the note and the hand-back
// are Salsa's own, on the stage's desktop (desk/returns.html, a made-up shop's returns).

import fs from 'node:fs';
import path from 'node:path';

// The desktop fills the tab of a window this high, under the bar that says who is in control and
// the line that says what the agent asks for.
export const stage = { size: '1032x587', page: 'returns.html' };
export const viewport = { width: 1120, height: 800 };

const AGENT_RUN = 'tools/harness/agent-run';
const TASK = 'Approve today’s returns';

export default async function (clip) {
  const { page } = clip;
  await page.goto(`${clip.url}/app/runs`);
  // The first-session tips would cover the desktop.
  await page.evaluate(() => { localStorage.setItem('salsa.hint.chord', '1'); localStorage.setItem('salsa.hint.hand', '1'); });
  for (const r of (await clip.api('GET', '/runs')).items) {
    if (!r.ended_at) await clip.api('POST', `/runs/${r.id}/stop`).catch(() => {});
  }
  await clip.sh('xdotool', ['key', 'F5']);

  // The run, its model's first answer kept back until the recording starts.
  const go = path.join(clip.stage.dir, 'take-over-go');
  fs.rmSync(go, { force: true });
  const approve = ['click', '166', '352'];
  const out = await clip.sh(AGENT_RUN, [clip.targets.vnc, TASK, '--url', clip.url, '--provider', 'scripted', '--pace', '1.3', '--hold', `0:${go}`, '--',
    'say', 'I work through the returns.', 'click', '260', '195', ...approve, 'click', '260', '243', ...approve,
    'ask_person', 'login', 'Return R-2208 is over $200, and the page asks for a manager’s password.',
    'click', '260', '291', ...approve, 'click', '260', '339', ...approve, 'click', '260', '387', ...approve,
    'say', 'Approved five returns; you signed in for R-2208.', 'done']);
  clip.cleanups.unshift(() => clip.sh(AGENT_RUN, ['--stop', out.trim(), '--rm']));
  clip.notes.push('a scripted model (tools/harness/agent-run) answered the agent loop');
  await page.getByTestId('app-runs-run').filter({ hasText: TASK }).getByTestId('app-runs-run-watch').click();
  await page.getByTestId('app-session-status').filter({ hasText: 'Open' }).first().waitFor();
  const desktop = page.getByTestId('app-session-desktop');
  await page.getByTestId('app-lease-take-over').waitFor();
  await page.mouse.move(860, 36);
  clip.at = { x: 860, y: 36 };
  await clip.pause(1200);
  /** A point of the desktop's own 1032 pixels, on the page. */
  const at = async (x, y) => {
    const b = await desktop.boundingBox();
    return { x: b.x + (x * b.width) / 1032, y: b.y + (y * b.height) / 587 };
  };

  await clip.start();
  fs.writeFileSync(go, '');
  // The agent approves one return, and the next asks for a manager: it asks for its person.
  await page.getByTestId('app-lease-request').waitFor({ timeout: 60000 });
  await clip.pause(1500);
  // A click on the desktop takes it over (Salsa keeps that click to itself); the next is the
  // person's own. They sign in.
  await clip.click(await at(245, 285));
  await page.getByTestId('app-lease-state').filter({ hasText: 'You are in control' }).waitFor();
  await clip.pause(500);
  await clip.click(await at(245, 285), { rest: 60 });
  await clip.type('larkspur-manager', { delay: 55 });
  await clip.press('Enter', { after: 1100 });
  // They tell the agent what they did, and hand back.
  await clip.click(page.getByTestId('app-lease-note'));
  await clip.type('Signed in as manager', { delay: 55 });
  await clip.pause(200);
  await clip.click(page.getByTestId('app-lease-hand-back'));
  await clip.move({ x: 860, y: 36 }, { ms: 500 });
  // The agent goes on.
  await clip.pause(3900);
}

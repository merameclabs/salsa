// Salsa inside another site's page: the embed kit's iframe example (web/examples/iframe), a site
// of its own look whose backend asks Salsa for tickets, opens a desktop and then a terminal in
// its frame.
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const EXAMPLES = path.join(path.dirname(fileURLToPath(import.meta.url)), '..', '..', '..', 'web', 'examples');
// The site's origin, which the stage's `[embed]` lists (another port for each SALSA_SLOT, as the stage's).
const PORT = 8463 + 100 * Number(process.env.SALSA_SLOT ?? 0);
const SITE = `http://localhost:${PORT}`;

// The desktop is the size of the site's frame in this window.
export const viewport = { width: 1196, height: 944 };
export const stage = { size: '760x768', page: 'dispatch.html', toml: `[embed]\norigins = ["${SITE}"]\nprincipals = ["dev"]\n` };

export default async function (clip) {
  const { page, stage } = clip;
  const x = (args) => clip.sh('xdotool', args.map(String));
  const windows = async (name) => (await x(['search', '--onlyvisible', '--name', name]).catch(() => '')).trim().split('\n').filter(Boolean);

  // The site: the example's own server, as Salsa's dev principal, for the desktop and the shell.
  const log = path.join(stage.dir, 'logs', 'site.out');
  const out = fs.openSync(log, 'w');
  const site = spawn('python3', ['-I', path.join(EXAMPLES, 'iframe', 'serve.py'), '--agent-file', path.join(stage.state_dir, 'dev-agent.json'),
    '--target', clip.targets.vnc, '--target', clip.targets.ssh, '--port', String(PORT)], { stdio: ['ignore', out, out] });
  clip.cleanups.push(async () => site.kill('SIGTERM'));
  for (let i = 0; i < 150 && !fs.readFileSync(log, 'utf8').startsWith('iframe: '); i++) await clip.pause(100);
  if (!fs.readFileSync(log, 'utf8').startsWith('iframe: ')) throw new Error(`the site didn't start: ${fs.readFileSync(log, 'utf8')}`);

  // The desktop: the dispatch board, and the notes under it. The shell's machine has a note too.
  await clip.sh('env', ['-i', `HOME=${stage.home}`, `DISPLAY=${stage.display}`, `PATH=${process.env.PATH}`, `SALSA_CLIPS_STAGE=${stage.dir}`,
    ...['FONTCONFIG_FILE', 'FONTCONFIG_PATH', 'XDG_DATA_DIRS', 'LOCALE_ARCHIVE'].filter((v) => process.env[v]).map((v) => `${v}=${process.env[v]}`),
    `${stage.dir}/bin/chromium`, `--app=file://${stage.home}/desk/handover.html`]).catch(() => {});
  for (let i = 0; i < 100 && (await windows('^Handover notes')).length === 0; i++) await clip.pause(100);
  const [board] = await windows('^Dispatch');
  const [notes] = await windows('^Handover notes');
  await x(['windowsize', board, 716, 384, 'windowmove', board, 20, 40]);
  await x(['windowsize', notes, 366, 236, 'windowmove', notes, 368, 476]);
  await x(['windowactivate', notes]);
  fs.writeFileSync(path.join(stage.home, 'pickup.txt'), 'Northline pickup, bay D1, 16:30\nBooking reference: NL-48213-QX\n');

  await page.goto(SITE);
  await page.getByTestId(`site-open-${clip.targets.vnc}`).waitFor();
  const frame = await page.getByTestId('site-frame').boundingBox();
  const at = (dx, dy) => ({ x: frame.x + 2 + dx, y: frame.y + 2 + dy });
  await clip.move({ x: 330, y: 330 }, { ms: 1 });
  await clip.pause(1500);

  await clip.start();
  await clip.pause(400);
  // A desktop in the site's frame, and a line typed into it.
  await clip.click(`[data-testid=site-open-${clip.targets.vnc}]`);
  await page.getByTestId('site-frame-status').filter({ hasText: 'desktop open' }).waitFor({ timeout: 30000 });
  await clip.pause(700);
  await clip.click(at(541, 626));
  await clip.type('Northline moved to bay D1', { delay: 55 });
  await clip.pause(900);
  // Then a terminal, in the site's colours.
  await clip.click(`[data-testid=site-open-${clip.targets.ssh}]`);
  await page.getByTestId('site-frame-status').filter({ hasText: 'terminal open' }).waitFor({ timeout: 30000 });
  await clip.pause(500);
  await clip.click(at(380, 300));
  await clip.type('cat pickup.txt');
  await clip.press('Enter', { after: 1500 });
}

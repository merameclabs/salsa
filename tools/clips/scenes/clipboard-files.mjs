// The clipboard and files, as the Session menu offers them: text selected in a terminal is pasted
// into a desktop, and a file of the terminal's machine is downloaded to this computer.
import fs from 'node:fs';
import path from 'node:path';

// A smaller window, so that the terminal's type is legible in the animation; the desktop is the
// size of its tab.
export const viewport = { width: 1000, height: 562 };
export const stage = { size: '912x474', page: 'dispatch.html' };

export default async function (clip) {
  const { page, stage } = clip;
  const x = (args) => clip.sh('xdotool', args.map(String));
  const windows = async (name) => (await x(['search', '--onlyvisible', '--name', name]).catch(() => '')).trim().split('\n').filter(Boolean);
  const open = (name) => page.getByTestId(`app-panel-${name}`).getByTestId('app-session-status').filter({ hasText: 'Open' }).first().waitFor({ timeout: 30000 });

  // The desktop: the dispatch board, and the notes beside it.
  await clip.sh('env', ['-i', `HOME=${stage.home}`, `DISPLAY=${stage.display}`, `PATH=${process.env.PATH}`, `SALSA_CLIPS_STAGE=${stage.dir}`,
    ...['FONTCONFIG_FILE', 'FONTCONFIG_PATH', 'XDG_DATA_DIRS', 'LOCALE_ARCHIVE'].filter((v) => process.env[v]).map((v) => `${v}=${process.env[v]}`),
    `${stage.dir}/bin/chromium`, `--app=file://${stage.home}/desk/handover.html`]).catch(() => {});
  for (let i = 0; i < 100 && (await windows('^Handover notes')).length === 0; i++) await clip.pause(100);
  const [board] = await windows('^Dispatch');
  const [notes] = await windows('^Handover notes');
  await x(['windowsize', board, 520, 388, 'windowmove', board, 14, 40]);
  await x(['windowsize', notes, 346, 236, 'windowmove', notes, 552, 40]);
  await x(['windowactivate', notes]);

  // The shell's machine has a note of the carrier's, and the day's shipments.
  fs.writeFileSync(path.join(stage.home, 'pickup.txt'), 'Northline pickup, bay D1, 16:30\nBooking reference: NL-48213-QX\n');
  fs.writeFileSync(path.join(stage.home, 'shipments-today.csv'), 'order,customer,carrier,bay\n1062,Priya Raman,Northline,A1\n1061,Tomas Okafor,Parcelway,B4\n1060,Dana Whitfield,Harbor Freight Co.,C1\n');

  // Both sessions open, each in its tab: the desktop first, then the shell from Targets.
  await page.evaluate(() => localStorage.setItem('salsa.hint.chord', '1'));
  await page.goto(`${clip.url}/app/targets/${clip.targets.vnc}`);
  await open(clip.targets.vnc);
  await page.getByTestId('app-nav-targets').click();
  await page.getByText(clip.targets.ssh, { exact: true }).first().click();
  await open(clip.targets.ssh);
  await clip.pause(600);
  await page.mouse.click(600, 400);
  await page.keyboard.type('ls *.csv *.txt\n', { delay: 20 });
  await clip.pause(400);
  await page.keyboard.type('cat pickup.txt\n', { delay: 20 });
  await clip.pause(900);
  const at = (dx, dy) => ({ x: 72 + dx, y: 72 + dy });

  await clip.start();
  // The booking reference, selected in the terminal: that copies it.
  await clip.move({ x: 259, y: 150 });
  await page.mouse.down();
  await clip.move({ x: 355, y: 150 }, { ms: 500 });
  await page.mouse.up();
  await clip.pause(500);

  // Into the desktop's notes, with the Session menu's paste.
  await clip.click(`[data-testid=app-tab-${clip.targets.vnc}]`);
  await clip.click(at(725, 190));
  await clip.click(page.getByTestId(`app-panel-${clip.targets.vnc}`).getByTestId('app-session-menu'));
  await clip.pause(300);
  await clip.click(page.getByTestId(`app-panel-${clip.targets.vnc}`).getByTestId('app-session-menu-paste'));
  await clip.pause(1100);

  // Back in the terminal: a file of its machine comes to this computer.
  await clip.click(`[data-testid=app-tab-${clip.targets.ssh}]`);
  const term = page.getByTestId(`app-panel-${clip.targets.ssh}`);
  await clip.click(term.getByTestId('app-session-menu'));
  await clip.pause(300);
  const download = page.waitForEvent('download');
  download.catch(() => {});
  await clip.click(term.getByTestId('app-session-menu-download'));
  await clip.pause(300);
  await clip.type('shipments-today.csv', { delay: 50 });
  await clip.click(page.getByTestId('app-files-submit').locator('visible=true'));
  await download;
  await clip.pause(1600);
}

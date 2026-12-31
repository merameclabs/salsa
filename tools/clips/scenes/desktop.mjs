// A remote desktop in a tab: opened from Targets, a window dragged, a line typed, a list scrolled,
// while the desktop's own page keeps moving.
export const stage = { size: '2064x1084', page: 'dispatch.html' };

export default async function (clip) {
  const { page, stage } = clip;
  const target = clip.targets.rdp;
  const x = (args) => clip.sh('xdotool', args.map(String));
  const windows = async (name) => (await x(['search', '--onlyvisible', '--name', name]).catch(() => '')).trim().split('\n').filter(Boolean);

  // The desktop's two windows: the dispatch board, and the notes half over it.
  if ((await windows('^Handover notes')).length === 0) {
    await clip.sh('env', ['-i', `HOME=${stage.home}`, `DISPLAY=${stage.display}`, `PATH=${process.env.PATH}`, `SALSA_CLIPS_STAGE=${stage.dir}`,
      ...['FONTCONFIG_FILE', 'FONTCONFIG_PATH', 'XDG_DATA_DIRS', 'LOCALE_ARCHIVE'].filter((v) => process.env[v]).map((v) => `${v}=${process.env[v]}`),
      `${stage.dir}/bin/chromium`, `--app=file://${stage.home}/desk/handover.html`]).catch(() => {});
    for (let i = 0; i < 100 && (await windows('^Handover notes')).length === 0; i++) await clip.pause(100);
  }
  // The app asks an RDP host for the tab's size in device pixels, two a CSS pixel here: the desktop
  // is that size (the stage's `size`), so its window manager's type and bars are twice theirs too
  // (in the stage's copy of its settings, where a moved window also shows no coordinates), as the
  // two pages are.
  await clip.sh('sh', ['-c', `grep -q sans-24 "$1" || { sed -i -e 's/height="32"/height="64"/; s/maxwidth="220"/maxwidth="600"/; s/sans-12/sans-24/; s/sans-11/sans-22/; s|<Width>3<|<Width>6<|; s|<Height>26<|<Height>52<|; s|<FocusModel>|<MoveMode coordinates="off">opaque</MoveMode><FocusModel>|' "$1" && "$(readlink -f /proc/$(pgrep -n -x jwm)/exe)" -restart && sleep 1.5; }`, 'sh', `${stage.home}/.jwmrc`]);
  const [board] = await windows('^Dispatch');
  const [notes] = await windows('^Handover notes');
  await x(['windowsize', board, 1220, 880, 'windowmove', board, 44, 80]);
  await x(['windowsize', notes, 732, 500, 'windowmove', notes, 800, 420]);
  await x(['windowactivate', notes]);

  // The app says its escape chord over the first session a browser opens: this one has had its first.
  await page.evaluate(() => localStorage.setItem('salsa.hint.chord', '1'));
  await page.goto(`${clip.url}/app`);
  const card = page.getByText(target, { exact: true }).first();
  await card.waitFor();
  await page.evaluate(() => document.activeElement?.blur());
  await clip.pause(1200);

  await clip.start();
  await clip.click(card);
  await page.getByTestId('app-session-status').filter({ hasText: 'Open' }).first().waitFor({ timeout: 30000 });
  // Where a desktop pixel is on the page.
  const view = await page.evaluate(() => {
    const find = (root) => {
      for (const e of root.querySelectorAll('*')) {
        if (e.tagName === 'CANVAS' && e.getBoundingClientRect().width > 200) return e;
        const inner = e.shadowRoot && find(e.shadowRoot);
        if (inner) return inner;
      }
      return null;
    };
    const r = find(document).getBoundingClientRect();
    return { x: r.x, y: r.y, w: r.width, h: r.height };
  });
  // A point of the desktop, in the tab's CSS pixels from the desktop's corner.
  const at = (dx, dy) => ({ x: view.x + (dx * 2 * view.w) / stage.width, y: view.y + (dy * 2 * view.h) / stage.height });
  await clip.pause(150);

  // Drag the notes clear of the board.
  await clip.move(at(560, 196));
  await clip.pause(150);
  await page.mouse.down();
  await clip.pause(120);
  await clip.move(at(810, 30), { ms: 1050 });
  await clip.pause(120);
  await page.mouse.up();
  await clip.pause(350);

  // A line in the notes.
  await clip.click(at(833, 196));
  await clip.type('Bay C2 is full: send Northline to D1', { delay: 55 });
  await clip.pause(500);

  // Down the shipments and back.
  await clip.move(at(330, 330));
  for (const dy of [...Array(14).fill(40), 0, ...Array(14).fill(-40)]) {
    if (dy) await page.mouse.wheel(0, dy);
    await clip.pause(dy ? 70 : 500);
  }
  await clip.pause(1100);
}

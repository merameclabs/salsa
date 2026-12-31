// A finished terminal session's recording, played back in the app: opened from Recordings,
// played, sped up, and its position dragged back.
import { project } from './terminal.mjs';

export const viewport = { width: 1024, height: 680 };

export default async function (clip) {
  const { page } = clip;
  // Before the clip: a person's session on web-01, typed at a person's pace, and closed.
  project(clip.stage.home);
  await page.evaluate(() => localStorage.setItem('salsa.hint.chord', '1'));
  // In a window as short as the player's picture will be, so that the player shows all its lines.
  await page.setViewportSize({ width: 1024, height: 400 });
  await page.goto(`${clip.url}/app/targets/${clip.targets.ssh}`);
  await page.getByTestId('app-session-status').filter({ hasText: 'Open' }).first().waitFor({ timeout: 30000 });
  await clip.pause(800);
  for (const [cmd, after] of [['cd shop-api && ls --color', 900], ['git log --oneline', 1300], ['git show --color --stat', 1600], ['git diff --color HEAD~1 app.py', 1800]]) {
    await clip.type(cmd, { delay: 55 });
    await clip.press('Enter', { after });
  }
  await page.getByTestId('app-tab-close-web-01').click();
  await page.setViewportSize(viewport);
  await page.getByTestId('app-nav-recordings').click();
  await page.getByText('Complete').first().waitFor({ timeout: 90000 });
  await page.goto(`${clip.url}/app`);
  await page.getByTestId('app-nav-recordings').waitFor();
  await page.evaluate(() => document.activeElement?.blur());
  await clip.move({ x: 600, y: 280 }, { ms: 1 });
  await clip.pause(500);

  await clip.start();
  await clip.pause(300);
  await clip.click('[data-testid=app-nav-recordings]', { after: 900 });
  await clip.click(page.locator('table tbody a').first(), { after: 300 });
  const toggle = page.getByTestId('app-player-toggle');
  await toggle.waitFor();
  await page.locator('[data-testid=app-player-toggle]:not([disabled])').waitFor({ timeout: 30000 });
  await clip.pause(700);
  await clip.click(toggle, { after: 3000 });
  await clip.move('#app-player-speed');
  await clip.pause(250);
  await page.selectOption('#app-player-speed', '4');
  await page.getByTestId('app-player-state').filter({ hasText: 'Ended' }).waitFor({ timeout: 20000 });
  await clip.pause(900);
  // The position, dragged back to an earlier moment.
  const seek = await page.getByTestId('app-player-seek').boundingBox();
  const y = seek.y + seek.height / 2;
  await clip.move({ x: seek.x + seek.width - 4, y });
  await page.mouse.down();
  await clip.move({ x: seek.x + seek.width * 0.3, y }, { ms: 1200 });
  await clip.pause(300);
  await clip.move({ x: seek.x + seek.width * 0.62, y }, { ms: 900 });
  await page.mouse.up();
  await clip.pause(1400);
}

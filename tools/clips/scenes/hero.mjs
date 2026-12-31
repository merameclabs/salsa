// hero: a person gives an agent a task on a desktop, the agent works, its refund waits for the
// person's Confirm, and the agent finishes the task and says what it did. confirm.mjs records
// the middle of the same scene.
//
// The model is a real one when ANTHROPIC_API_KEY is in the environment (README.md), else a
// scripted one, and the recorder says which it was. The desktop's page is desk/shop.html, a
// made-up shop's orders; the policy is desk/hero.cedar, which holds what an agent does in the
// window of the refund page. Nothing is played faster or left out. The desktop is the size the
// app shows it at beside the agent panel, so that it fills its place.

export const stage = { size: '668x540', page: 'shop.html' };

const TASK = 'Refund order 1042, then archive it.';

/** `part`: 'confirm' records from the task's start to the refund alone. */
export default async function hero(clip, part = 'all') {
  const { page } = clip;
  const provider = (await clip.anthropic()) ?? (await clip.scripted(
    ['click', '170', '283', 'click', '126', '315', 'click', '141', '233', 'click', '110', '340', 'say', 'Order 1042 is refunded and archived.', 'done'],
    { pace: 1.5 },
  ));
  await clip.salsa(['policy', 'set', 'tools/clips/desk/hero.cedar']);

  // On a stage that was left running: no run of an earlier try, and the shop's page as it starts.
  await page.goto(`${clip.url}/app/targets/${clip.targets.vnc}`);
  for (const run of (await clip.api('GET', '/runs')).items) {
    if (!run.ended_at) await clip.api('POST', `/runs/${run.id}/stop`).catch(() => {});
  }
  await clip.sh('xdotool', ['key', 'F5']);
  await page.reload();
  await page.getByTestId('app-session-status').filter({ hasText: 'Open' }).first().waitFor();
  const agent = page.locator('salsa-agent');
  if (!(await agent.isVisible())) await page.getByTestId('app-session-agent').click();
  const again = agent.getByTestId('salsa-agent-again');
  const task = agent.getByTestId('salsa-agent-task');
  await again.or(task).first().waitFor();
  if (await again.isVisible()) await again.click();
  const tip = page.getByTestId('app-session-tip-dismiss');
  if (await tip.isVisible()) await tip.click();
  const choice = agent.getByTestId('salsa-agent-provider');
  if (await choice.isVisible().catch(() => false)) await choice.selectOption(provider);
  await page.mouse.move(905, 330);
  clip.at = { x: 905, y: 330 };
  await clip.pause(1000);

  // The person types the task.
  if (part === 'all') await clip.start();
  await clip.pause(300);
  await clip.click(task);
  await clip.type(TASK, { delay: 45 });
  await clip.pause(250);
  if (part === 'confirm') await clip.start();
  await clip.click(agent.getByTestId('salsa-agent-start'));

  // The agent works and the person watches. Its click on Issue refund is held.
  await clip.move({ x: 930, y: 480 }, { ms: 700 });
  const confirm = agent.getByTestId('salsa-agent-confirm');
  await confirm.waitFor({ timeout: 120000 });
  await clip.pause(700);
  await clip.click(confirm);
  if (part === 'confirm') {
    await clip.move({ x: 930, y: 480 }, { ms: 600 });
    await clip.pause(1400);
    await clip.stop();
    return;
  }

  // The agent goes on to archive the order, and says what it did.
  await clip.move({ x: 930, y: 480 }, { ms: 600 });
  const ended = async () => (await clip.api('GET', '/runs')).items.every((r) => r.ended_at);
  for (let i = 0; i < 80 && !(await ended()); i++) await clip.pause(250);
  await clip.pause(2300);
}

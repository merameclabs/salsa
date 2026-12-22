// A run's agent points at the screen, on the --dev server with a Claude
// transcript replayed by checks/app/vendor.py: the model circles the password field and asks the
// person to sign in, in one turn; the person's watching tab shows the circle where the field is,
// with the request; the circle is still there once they take over, and goes once the agent acts
// again after the hand-back. Then the person asks in the panel "Where is Save?": the model circles
// the Save button and calls task_done at once, as a real model did; the runner
// holds that end, the model says where Save is in words, and the watching tab still shows the
// circle while the run waits for the person's reply. Their "Thanks" gets a draw off the screen,
// which the panel shows refused, and the run ends.
//
// The suite runs three times over on several workers against one server: every provider, target
// and session is the test's own.

import { type Locator, expect, test } from '@playwright/test';

import { appUrl, openFromHome, panel, panelDrawn, panelOpen } from './app-helpers.ts';
import { type Desktop, desktopFor, env } from './desktop-helpers.ts';
import { type Vendor, chooseProvider, providerName, removeProvider, setUpProvider, startVendor, stopRunsOn, vendorRequests } from './app-runs-helpers.ts';

/** The desktop's size: the run's image's (1366 × 768), so that the model's pixels are the screen's. */
const WIDTH = 1366;
const HEIGHT = 768;
/** Where the model circles: the password field, then the Save button, in the image's pixels. */
const PASSWORD = { x: 520, y: 300, width: 320, height: 40 };
const SAVE = { x: 40, y: 60, width: 90, height: 32 };
/** A circle off the image: the edge refuses it. */
const OFF = { x: 1400, y: 60, width: 90, height: 32 };
const REASON = 'Type your password in the circled field, then hand back.';
const WHERE = 'Save is at the top left of the window: I circled it.';

let desktops: Desktop[] = [];
let vendors: Vendor[] = [];
let providers: string[] = [];
test.afterEach(async ({ page }) => {
  await stopRunsOn(page, new Set(desktops.map((d) => d.target)));
  await Promise.all(desktops.map((d) => d.done()));
  for (const v of vendors) v.stop();
  for (const p of providers) await removeProvider(page, p);
  desktops = [];
  vendors = [];
  providers = [];
});

/** Expects the one circle on `w`'s desktop where `rect` is on the screen, labelled `label`. */
async function circled(w: Locator, rect: typeof PASSWORD, label: string): Promise<void> {
  const circle = w.locator('[data-testid="agent-mark"][data-kind="circle"]');
  await expect(circle).toHaveCount(1, { timeout: 30_000 });
  await expect(circle.locator('.mark-label')).toHaveText(label);
  await expect(circle.locator('.mark-badge')).toHaveText('Agent');
  await expect
    .poll(async () => {
      const c = await w.getByTestId('app-session-desktop').evaluate((e) => {
        const canvas = [...e.shadowRoot!.querySelectorAll<HTMLElement>('canvas[part="screen"]')].find((v) => !v.hidden)!;
        const r = canvas.getBoundingClientRect();
        return { left: r.left, top: r.top, width: r.width };
      });
      const b = await circle.boundingBox();
      if (b === null) return 'not shown';
      const k = c.width / WIDTH;
      const near = (a: number, want: number) => Math.abs(a - want) <= 2;
      const ok = near(b.x, c.left + rect.x * k) && near(b.y, c.top + rect.y * k) && near(b.width, rect.width * k) && near(b.height, rect.height * k);
      return ok ? 'placed' : JSON.stringify({ circle: b, canvas: c, rect });
    })
    .toBe('placed');
}

test("a run's agent circles the field it asks the person for, and shows where Save is when asked @app", async ({ page, context }) => {
  test.setTimeout(150_000);
  const mark = (rect: typeof PASSWORD, label: string) => JSON.stringify([{ type: 'circle', rect, label }]);
  const vendor = await startVendor([
    // The circle and the request, in one turn.
    'say', 'I need you to sign in: I circled the password field.', 'show', mark(PASSWORD, 'Password'), '+', 'ask_person', 'login', REASON,
    // After the hand-back, a click (the runner clears the circle before it acts), then a question.
    'click', 683, 384,
    'chat', 'Signed in. What next?',
    // The person's "Where is Save?": a circle on it, and the end at once; held, the answer in
    // words, and it waits.
    'show', mark(SAVE, 'Save'),
    'done',
    'chat', WHERE,
    // Their "Thanks": a draw off the screen, refused; then the end, which the circle held once.
    'show', mark(OFF, 'Off'),
    'done',
  ]);
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);
  await setUpProvider(page, name, vendor);
  const desk = await desktopFor(env('SALSA_E2E_STATE'), ['--size', `${WIDTH}x${HEIGHT}`]);
  desktops.push(desk);

  await page.goto(appUrl());
  await openFromHome(page, desk.target);
  const p = panel(page, desk.target);
  await p.getByTestId('app-session-agent').click();
  const agent = p.getByTestId('app-agent-panel');
  await chooseProvider(agent, name);
  await agent.getByTestId('salsa-agent-task').fill('Save the form in the bank');
  await agent.getByTestId('salsa-agent-start').click();
  const session = agent.getByTestId('salsa-agent-step-session');
  await expect(session).toBeVisible({ timeout: 30_000 });
  const handle = (await session.locator('.text').textContent()) ?? '';
  expect(handle).toMatch(/^sh-[0-9a-f]{24}$/);
  await expect(agent.getByTestId('salsa-agent-step-lease')).toHaveCount(1, { timeout: 30_000 });
  // The panel says what it drew, before its request.
  const steps = agent.getByTestId('salsa-agent-steps');
  await expect(steps).toContainText('show you on the screen: circle “Password”');

  // The person's watching tab (the Runs view's Watch): the circle where the field is, and the request.
  const watch = await context.newPage();
  await watch.goto(appUrl(`sessions/${handle}?kind=desktop`));
  const w = panel(watch, `join.${handle}`);
  await panelOpen(w, 30_000);
  await panelDrawn(w);
  await expect(w.getByTestId('app-lease-request-reason')).toHaveText(REASON, { timeout: 15_000 });
  await circled(w, PASSWORD, 'Password');

  // They take over: the circle stays, with the request.
  await w.getByTestId('app-lease-take-over').click();
  await expect(w.getByTestId('app-lease-state')).toHaveText('You are in control.', { timeout: 15_000 });
  await expect(w.getByTestId('app-lease-request-reason')).toHaveText(REASON);
  await circled(w, PASSWORD, 'Password');
  expect(vendorRequests(vendor)).toHaveLength(1);

  // They hand back: the agent acts again, and its marks go before it does.
  await w.getByTestId('app-lease-hand-back').click();
  await expect(w.getByTestId('app-lease-state')).toHaveText('The agent is in control.', { timeout: 15_000 });
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('It waits for your reply.', { timeout: 30_000 });
  await expect(w.getByTestId('agent-mark')).toHaveCount(0);

  // "Where is Save?": a circle on it, and where it is in words; the model's task_done right after
  // the circle doesn't take it away: the run waits for the person with the circle up.
  const box = agent.getByTestId('salsa-agent-message');
  await box.fill('Where is Save?');
  await agent.getByTestId('salsa-agent-message-send').click();
  await expect(steps.getByTestId('salsa-agent-step-model')).toContainText([`It said: ${WHERE}`], { timeout: 30_000 });
  await expect(steps).toContainText('show you on the screen: circle “Save”');
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('It waits for your reply.', { timeout: 30_000 });
  await circled(w, SAVE, 'Save');

  // "Thanks": the draw the edge refuses shows its error, as a failed act does; then the run ends.
  await box.fill('Thanks');
  await agent.getByTestId('salsa-agent-message-send').click();
  await expect(steps).toContainText('show you on the screen: circle “Off”', { timeout: 30_000 });
  await expect(steps.locator('[data-testid="salsa-agent-step-result"][data-code="out_of_bounds"]')).toHaveCount(1, { timeout: 30_000 });
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('Done.', { timeout: 30_000 });

  // What the model was offered, and heard: the tool beside ask_person; the circle drawn; the
  // person's question as their words.
  const asked = vendorRequests(vendor) as unknown as { body: { tools: { name?: string; type?: string }[]; system: { text: string }[]; messages: { role: string; content: unknown }[] } }[];
  expect(asked).toHaveLength(8);
  expect(asked[0]?.body.tools.map((t) => t.name ?? t.type)).toEqual(['computer_toolset_20260801', 'ask_person', 'show_on_screen', 'wait_for', 'message_person', 'task_done']);
  expect(asked[0]?.body.system.map((s) => s.text).join('')).toContain('A mark is no substitute for asking');
  const first = JSON.stringify(asked[1]?.body.messages[2]?.content);
  expect(first).toContain('The person sees your mark, over the screen.');
  expect(JSON.stringify(asked[3]?.body.messages.at(-1)?.content)).toContain('Where is Save?');
  expect(JSON.stringify(asked[4]?.body.messages.at(-1)?.content)).toContain('The person sees your mark, over the screen.');
  expect(JSON.stringify(asked[5]?.body.messages.at(-1)?.content)).toContain("Not done yet: your marks leave the person's view when the task ends");
  expect(JSON.stringify(asked[6]?.body.messages.at(-1)?.content)).toContain('Thanks');
  expect(JSON.stringify(asked[7]?.body.messages.at(-1)?.content)).toContain('Not shown: out_of_bounds');
  await watch.close();
});

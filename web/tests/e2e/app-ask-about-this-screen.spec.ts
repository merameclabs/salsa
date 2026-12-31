// Ask about this screen, on the --dev server with a Claude transcript
// replayed by checks/app/vendor.py: in a desktop of their own, the person asks "Where do I change
// the font?" from the toolbar's Ask; the dialog shows the picture of their screen, which goes with
// the question. The agent's circle shows on their view, where it drew it in the picture's pixels,
// and its answer in words in the agent panel beside the desktop. A follow-up goes with a new
// picture, and gets new marks; one whose picture the person drops goes alone. The provider's
// requests hold the pictures sent, each once it was sent, and no other. With the policy forbidding
// `guide.ask` on the target, there is no Ask, and the API refuses one.
//
// The suite runs three times over on several workers against one server: every provider, target
// and session is the test's own, and the policy forbids the Ask on this test's target alone.

import { type Locator, type Page, expect, test } from '@playwright/test';

import { appUrl, axeViolations, openFromHome, panel, panelDrawn } from './app-helpers.ts';
import { type Desktop, desktopFor, env } from './desktop-helpers.ts';
import { type Vendor, providerName, removeProvider, setUpProvider, startVendor, stopRunsOn, vendorRequests } from './app-runs-helpers.ts';
import { salsaUrl } from './helpers.ts';

/** The desktop's size: the picture's largest (1366 × 768), so the picture's pixels are the screen's. */
const WIDTH = 1366;
const HEIGHT = 768;
/** Where the model marks, in the picture's pixels: the font menu, then the size beside it. */
const FONT = { x: 40, y: 20, width: 120, height: 30 };
const SIZE = { x: 300, y: 36 };
const ANSWER = 'Open Format, then Font: I circled it.';

// bypassCSP: axe's script, as the a11y specs run it (app-helpers.ts's axeViolations).
test.use({ bypassCSP: true });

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

/** Opens a desktop of the test's own from home: its panel, drawn. */
async function openDesktop(page: Page): Promise<{ desk: Desktop; p: Locator }> {
  const desk = await desktopFor(env('SALSA_E2E_STATE'), ['--size', `${WIDTH}x${HEIGHT}`]);
  desktops.push(desk);
  await page.goto(appUrl());
  await openFromHome(page, desk.target);
  const p = panel(page, desk.target);
  await panelDrawn(p, 30_000);
  return { desk, p };
}

/** Asks `question` from the toolbar on provider `name`, with the picture or without it: the
 * dialog's picture's size as the page drew it. */
async function ask(page: Page, p: Locator, name: string, question: string, withPicture: boolean, axe = false): Promise<{ width: number; height: number }> {
  await p.getByTestId('app-session-ask').click();
  const dialog = page.getByTestId('app-ask-dialog');
  await expect(dialog).toBeVisible();
  const picture = dialog.getByTestId('app-ask-picture');
  await expect(picture).toBeVisible({ timeout: 15_000 });
  const size = await picture.evaluate((img: HTMLImageElement) => ({ width: img.naturalWidth, height: img.naturalHeight }));
  await expect(picture).toHaveAccessibleName('The picture of your screen that goes with your question');
  const select = dialog.getByTestId('app-ask-provider');
  if ((await select.count()) > 0) await select.selectOption(name);
  await dialog.getByTestId('app-ask-question').fill(question);
  if (axe) expect(await axeViolations(page)).toEqual([]);
  if (!withPicture) {
    await dialog.getByTestId('app-ask-picture-send').uncheck();
    await expect(picture).toBeHidden();
  }
  await dialog.getByTestId('app-ask-send').click();
  await expect(dialog).toBeHidden({ timeout: 15_000 });
  return size;
}

/** Expects the one mark of `kind` on `p`'s desktop where `rect` is on the screen, labelled `label`. */
async function marked(p: Locator, kind: string, rect: { x: number; y: number; width?: number; height?: number }, label: string): Promise<void> {
  const mark = p.locator(`[data-testid="agent-mark"][data-kind="${kind}"]`);
  await expect(mark).toHaveCount(1, { timeout: 30_000 });
  await expect(mark.locator('.mark-label')).toHaveText(label);
  await expect
    .poll(async () => {
      const c = await p.getByTestId('app-session-desktop').evaluate((e) => {
        const canvas = [...e.shadowRoot!.querySelectorAll<HTMLElement>('canvas[part="screen"]')].find((v) => !v.hidden)!;
        const r = canvas.getBoundingClientRect();
        return { left: r.left, top: r.top, width: r.width };
      });
      const b = await mark.boundingBox();
      if (b === null) return 'not shown';
      const k = c.width / WIDTH;
      const near = (a: number, want: number) => Math.abs(a - want) <= 2;
      // A point is drawn about its place; a box or circle over its rect.
      const ok =
        rect.width === undefined
          ? near(b.x + b.width / 2, c.left + rect.x * k) && near(b.y + b.height / 2, c.top + rect.y * k)
          : near(b.x, c.left + rect.x * k) && near(b.y, c.top + rect.y * k) && near(b.width, rect.width * k) && near(b.height, (rect.height ?? 0) * k);
      return ok ? 'placed' : JSON.stringify({ mark: b, canvas: c, rect });
    })
    .toBe('placed');
}

/** The images of a request's newest user message (the vendor's log names each `png:WxH`), and its
 * text. */
function lastAsked(request: { body: { messages: { role: string; content: unknown }[] } }): { images: string[]; text: string } {
  const content = (request.body.messages.at(-1)?.content ?? []) as { type: string; text?: string; source?: { data: string } }[];
  return {
    images: content.filter((b) => b.type === 'image').map((b) => b.source?.data ?? ''),
    text: content.map((b) => b.text ?? '').join('\n'),
  };
}

test('a person asks about their own screen: the answer marks where, in words beside it; a follow-up sends a new picture, or none @app', async ({ page }) => {
  test.setTimeout(150_000);
  const mark = (marks: object[]) => JSON.stringify(marks);
  const vendor = await startVendor([
    'show', mark([{ type: 'circle', rect: FONT, label: 'Font' }]),
    'chat', ANSWER,
    'show', mark([{ type: 'point', at: SIZE, label: 'Size' }]), 'with', 'clear', 'true',
    'chat', 'The size is beside it: I pointed at it.',
    'chat', "I can't see your screen now: send a picture with your question.",
  ]);
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);
  await setUpProvider(page, name, vendor);
  const { p } = await openDesktop(page);

  // The picture is shown before it goes, and nothing has gone yet.
  const size = await ask(page, p, name, 'Where do I change the font?', true, true);
  expect(size).toEqual({ width: WIDTH, height: HEIGHT });
  // Its circle on the person's own view, and its words beside it in the agent panel.
  await marked(p, 'circle', FONT, 'Font');
  const agent = p.getByTestId('app-agent-panel');
  const steps = agent.getByTestId('salsa-agent-steps');
  await expect(steps.getByTestId('salsa-agent-step-model')).toContainText([`It said: ${ANSWER}`], { timeout: 30_000 });
  await expect(steps).toContainText('show you on the screen: circle “Font”');
  await expect(steps).toContainText('Where do I change the font?');
  let asked = vendorRequests(vendor);
  expect(asked).toHaveLength(2);
  const first = lastAsked(asked[0]!);
  expect(first.text).toContain('Where do I change the font?');
  expect(first.images).toHaveLength(1);
  // The vendor's log names a picture by its size: the screen's whole.
  expect(first.images).toEqual([`png:${WIDTH}x${HEIGHT}`]);
  // Its one tool: no computer, so it can't act or look.
  const tools = (asked[0]!.body as unknown as { tools: { name?: string; type?: string }[] }).tools.map((t) => t.name ?? t.type);
  expect(tools).toEqual(['show_on_screen']);

  // A follow-up with a new picture: new marks, the old ones cleared. The dialog's picture is
  // taken as it opens, and goes only once the person sends it.
  await p.getByTestId('app-session-ask').click();
  await expect(page.getByTestId('app-ask-picture')).toBeVisible({ timeout: 15_000 });
  expect(vendorRequests(vendor)).toHaveLength(2);
  await page.getByTestId('app-ask-cancel').click();
  expect(vendorRequests(vendor)).toHaveLength(2);
  await ask(page, p, name, 'And the size?', true);
  await marked(p, 'point', SIZE, 'Size');
  await expect(p.locator('[data-testid="agent-mark"][data-kind="circle"]')).toHaveCount(0);
  await expect(steps.getByTestId('salsa-agent-step-model')).toContainText(['It said: The size is beside it: I pointed at it.'], { timeout: 30_000 });
  asked = vendorRequests(vendor);
  expect(asked).toHaveLength(4);
  const second = lastAsked(asked[2]!);
  expect(second.text).toContain('And the size?');
  expect(second.images).toEqual([`png:${WIDTH}x${HEIGHT}`]);

  // A question whose picture the person drops goes alone.
  await ask(page, p, name, 'What about bold?', false);
  await expect(steps.getByTestId('salsa-agent-step-model')).toContainText(["It said: I can't see your screen now: send a picture with your question."], { timeout: 30_000 });
  asked = vendorRequests(vendor);
  expect(asked).toHaveLength(5);
  const third = lastAsked(asked[4]!);
  expect(third.text).toContain('What about bold?');
  expect(third.text).toContain('sent no picture');
  expect(third.images).toHaveLength(0);
  // Every picture the provider got is one the person sent: the conversation holds two.
  const pictures = asked[4]!.body.messages.flatMap((m) => (Array.isArray(m.content) ? (m.content as { type: string }[]) : [])).filter((b) => b.type === 'image');
  expect(pictures).toHaveLength(2);

  // Stop closes the Ask: its marks go.
  await agent.getByTestId('salsa-agent-stop').click();
  await expect(p.getByTestId('agent-mark')).toHaveCount(0, { timeout: 30_000 });

  // Asked again before the page has read whether an Ask is going: the question waits for that
  // read and starts a new Ask. It doesn't go to the one that ended.
  const going = (u: URL) => /^\/api\/v1\/live-sessions\/[^/]+\/ask$/.test(u.pathname);
  let release = () => {};
  const held = new Promise<void>((r) => (release = r));
  await page.route(going, async (route) => {
    if (route.request().method() === 'GET') await held;
    await route.continue();
  });
  const sent: string[] = [];
  page.on('request', (r) => {
    const u = new URL(r.url());
    if (r.method() === 'POST' && (going(u) || /^\/api\/v1\/runs\/[^/]+\/messages$/.test(u.pathname))) sent.push(u.pathname.replace(/\/(live-sessions|runs)\/[^/]+\//, '/$1/ID/'));
  });
  await p.getByTestId('app-session-ask').click();
  await expect(page.getByTestId('app-ask-picture')).toBeVisible({ timeout: 15_000 });
  await page.getByTestId('app-ask-question').fill('And now?');
  await page.getByTestId('app-ask-send').click();
  await page.waitForTimeout(500);
  expect(sent).toEqual([]);
  release();
  await expect.poll(() => sent, { timeout: 15_000 }).toEqual(['/api/v1/live-sessions/ID/ask']);
  await page.unroute(going);
});

test('with guide.ask forbidden on the target, there is no Ask, and the API refuses one @app', async ({ page }) => {
  test.setTimeout(90_000);
  const vendor = await startVendor(['chat', 'Hello.']);
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);
  await setUpProvider(page, name, vendor);
  const desk = await desktopFor(env('SALSA_E2E_STATE'), ['--size', `${WIDTH}x${HEIGHT}`]);
  desktops.push(desk);
  const headers = { 'sec-fetch-site': 'same-origin' };
  const policy = async (change: (text: string) => string) => {
    const now = (await (await page.request.get(`${salsaUrl()}/api/v1/admin/policy`, { headers })).json()) as { text: string };
    const r = await page.request.put(`${salsaUrl()}/api/v1/admin/policy`, { headers: { ...headers, 'if-match': '*' }, data: { text: change(now.text) } });
    expect(r.status(), await r.text()).toBe(200);
  };
  const line = `@id("no-ask-${desk.target}") forbid (principal, action == Salsa::Action::"guide.ask", resource) when { resource == Salsa::Target::"${desk.target}" };`;
  await policy((text) => `${text}\n${line}\n`);
  try {
    await page.goto(appUrl());
    // The page asks whether it may offer Ask once the session is open: no Ask after its answer.
    const answered = page.waitForResponse((r) => /^\/api\/v1\/live-sessions\/[^/]+\/ask$/.test(new URL(r.url()).pathname));
    await openFromHome(page, desk.target);
    const p = panel(page, desk.target);
    await panelDrawn(p, 30_000);
    expect(await (await answered).json()).toEqual({ allowed: false, run: null });
    await expect(p.getByTestId('app-session-fullscreen')).toBeVisible();
    await expect(p.getByTestId('app-session-ask')).toHaveCount(0);
    const live = (await (await page.request.get(`${salsaUrl()}/api/v1/live-sessions`, { headers })).json()) as { items: { id: string; target: string }[] };
    const mine = live.items.find((s) => s.target === desk.target);
    expect(mine).toBeDefined();
    const state = await page.request.get(`${salsaUrl()}/api/v1/live-sessions/${mine!.id}/ask`, { headers });
    expect(await state.json()).toEqual({ allowed: false, run: null });
    const refused = await page.request.post(`${salsaUrl()}/api/v1/live-sessions/${mine!.id}/ask`, { headers, data: { question: 'Where?', provider: name } });
    expect(refused.status()).toBe(403);
    expect(((await refused.json()) as { code: string }).code).toBe('policy_denied');
    expect(vendorRequests(vendor)).toHaveLength(0);
  } finally {
    await policy((text) => text.split('\n').filter((l) => l !== line).join('\n'));
  }
});

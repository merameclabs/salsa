// The design system's gallery at /app/gallery on the `--dev` server. Its
// screenshots in both themes against committed baselines (made on the reference machine with the gate's
// Chromium: update them only for a deliberate change, with --update-snapshots, and commit both),
// and each component's keys and names. The visual language's tokens (status
// colours, radius, elevation), icons and components are here too.

import { expect, test } from '@playwright/test';

import { appUrl, headingFocused, menuKeys, ringed } from './app-helpers.ts';
import { stubWaiting } from './helpers.ts';

test("the gallery's screenshots in the light and dark themes @app", async ({ page }) => {
  // The Inbox's badge counts the --dev user's pending confirmations, which other tests make: live
  // data, as a clock would be. This page reads none, so the badge is empty, as in the baselines (a
  // mask alone isn't enough: Playwright paints none over the empty badge, which is hidden, and one
  // over a badge with a count).
  // The same of the banner's Runs, which counts the runs that need the person:
  // the app's one poller reads them together (`waiting_get`).
  await stubWaiting(page, () => ({}));
  for (const theme of ['light', 'dark'] as const) {
    // The kept theme wins over the system's, which is the other one here.
    await page.emulateMedia({ colorScheme: theme === 'light' ? 'dark' : 'light' });
    await page.goto(appUrl('gallery'));
    await page.evaluate((t) => localStorage.setItem('salsa.theme', t), theme);
    await page.reload();
    await expect(page.getByTestId('app-gallery')).toBeVisible();
    await expect(page.getByTestId('app-user-menu')).toBeVisible();
    await expect(page.locator('html')).toHaveAttribute('data-theme', theme);
    await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
    await page.evaluate(() => document.fonts.ready);
    // The badge stays masked too (its box is the same size, shown or not).
    await expect(page).toHaveScreenshot(`gallery-${theme}.png`, {
      fullPage: true,
      animations: 'disabled',
      caret: 'hide',
      mask: [page.getByTestId('app-nav-inbox-badge'), page.getByTestId('app-nav-runs-badge')],
    });
  }
});

test("the gallery's button, field and menu are complete from the keyboard @app", async ({ page }) => {
  await page.goto(appUrl('gallery'));
  await expect(page.getByTestId('app-gallery')).toBeVisible();
  await headingFocused(page);
  // The sections and their tokens.
  for (const id of ['gallery-tokens', 'gallery-button', 'gallery-status', 'gallery-page', 'gallery-field', 'gallery-menu']) {
    await expect(page.getByTestId(id)).toBeVisible();
  }
  // The neutrals, the accent and the focus ring; each status with its text-on and its subtle
  // background; the radius scale and the two shadows.
  const tokens = page.getByTestId('gallery-tokens');
  for (const name of ['bg', 'surface', 'sunken', 'text', 'text-muted', 'border', 'border-subtle', 'accent', 'accent-text', 'accent-subtle', 'danger', 'focus']) {
    await expect(tokens).toContainText(`--salsa-color-${name}`);
  }
  for (const name of ['success', 'warning', 'danger', 'info']) {
    await expect(tokens).toContainText(`--salsa-color-${name}`);
    await expect(tokens.getByText(`${name}-text`, { exact: true })).toBeVisible();
    await expect(tokens.getByText(`${name}-subtle`, { exact: true })).toBeVisible();
  }
  for (const name of ['--salsa-radius-sm', '--salsa-radius', '--salsa-radius-lg', '--salsa-radius-full', '--salsa-shadow', '--salsa-shadow-lg']) {
    await expect(tokens.getByText(name, { exact: true })).toBeVisible();
  }
  // The icons: each inline SVG, hidden from the accessibility tree, beside its name.
  const icons = page.getByTestId('gallery-icons').locator('li');
  await expect(icons).toHaveText(['appWindow', 'bot', 'chevronDown', 'circle', 'circleCheck', 'circleQuestionMark', 'circleUser', 'download', 'ellipsis', 'file', 'film', 'folder', 'graduationCap', 'inbox', 'keyRound', 'lock', 'logOut', 'maximize', 'menu', 'mic', 'monitor', 'panelLeft', 'pause', 'play', 'plug', 'plus', 'radio', 'rotateCw', 'scrollText', 'search', 'searchX', 'server', 'squareTerminal', 'sunMoon', 'triangleAlert', 'upload', 'users', 'volume2', 'wifiOff', 'x']);
  for (const icon of await icons.locator('svg').all()) await expect(icon).toHaveAttribute('aria-hidden', 'true');

  // Tab from the heading reaches each control in reading order; the disabled ones are skipped,
  // the busy button isn't. Each has a visible ring.
  const order = [
    'gallery-button-primary',
    'gallery-button-secondary',
    'gallery-button-busy',
    'gallery-button-quiet',
    'gallery-button-danger',
    'gallery-button-small',
    'gallery-button-icon',
    'gallery-button-more',
    'gallery-button-dismiss',
    'gallery-page-action',
    'gallery-empty-action',
    'gallery-field-empty',
    'gallery-field-value',
    'gallery-field-described',
    'gallery-field-invalid',
    'gallery-field-email',
    'gallery-field-search',
    'gallery-menu-button',
  ];
  for (const id of order) {
    await page.keyboard.press('Tab');
    const control = page.getByTestId(id);
    await expect(control).toBeFocused();
    const ring = await control.evaluate((e) => {
      const s = getComputedStyle(e);
      return { style: s.outlineStyle, width: s.outlineWidth };
    });
    expect(ring, id).toEqual({ style: 'solid', width: '2px' });
  }

  // Buttons: native, with their names; disabled is the native attribute; busy keeps the focus and
  // says so.
  for (const [id, name] of [
    ['gallery-button-primary', 'Primary'],
    ['gallery-button-secondary', 'Secondary'],
    ['gallery-button-disabled', 'Disabled'],
    ['gallery-button-busy', 'Busy'],
    ['gallery-button-quiet', 'Quiet'],
    ['gallery-button-danger', 'Danger'],
    ['gallery-button-small', 'Small'],
    // An icon beside its text adds nothing to the name; an icon alone is named by its label.
    ['gallery-button-icon', 'Add'],
    ['gallery-button-more', 'More actions'],
    ['gallery-button-dismiss', 'Dismiss'],
  ] as const) {
    const button = page.getByTestId(id);
    expect(await button.evaluate((e) => e.localName)).toBe('button');
    await expect(button).toHaveAccessibleName(name);
  }
  await expect(page.getByTestId('gallery-button-disabled')).toBeDisabled();
  // An icon-only button's name is its tooltip too, and it has no text of its own.
  await expect(page.getByTestId('gallery-button-more')).toHaveAttribute('title', 'More actions');
  await expect(page.getByTestId('gallery-button-more')).toHaveText('');
  await expect(page.getByTestId('gallery-button-more').locator('svg')).toHaveAttribute('aria-hidden', 'true');

  // The status pills say their state in words (the colour repeats it); the badges are counts; a
  // card that waits for the person is marked by its edge.
  for (const [tone, word] of [['neutral', 'Ended'], ['success', 'Done'], ['warning', 'Waiting for you'], ['danger', 'Failed'], ['info', 'Working']] as const) {
    await expect(page.getByTestId(`gallery-pill-${tone}`)).toHaveText(word);
    await expect(page.getByTestId(`gallery-pill-${tone}`)).toHaveAttribute('data-tone', tone);
  }
  await expect(page.getByTestId('gallery-badge')).toHaveText('12');
  await expect(page.getByTestId('gallery-badge-accent')).toHaveText('3');
  const edge = (id: string) => page.getByTestId(id).evaluate((e) => getComputedStyle(e).borderInlineStartWidth);
  expect(await edge('gallery-card')).toBe('1px');
  expect(await edge('gallery-card-needs')).toBe('3px');

  // The page header: a title, one line and the page's action. The empty state: an icon, a sentence
  // and the action that fills it. The skeleton: one status, named, whatever its rows.
  const header = page.getByTestId('gallery-page-header');
  await expect(header.getByRole('heading', { name: 'Connections' })).toBeVisible();
  await expect(header).toContainText('The computers people and agents can open.');
  await expect(header.getByTestId('gallery-page-action')).toHaveAccessibleName('Add a connection');
  const empty = page.getByTestId('gallery-empty');
  await expect(empty).toContainText('No connections yet');
  await expect(empty.locator('> svg')).toHaveAttribute('aria-hidden', 'true');
  await expect(empty.getByTestId('gallery-empty-action')).toHaveAccessibleName('Add a connection');
  const skeleton = page.getByTestId('gallery-skeleton');
  await expect(skeleton).toHaveAttribute('role', 'status');
  await expect(skeleton).toHaveAccessibleName('Loading…');
  await expect(skeleton.locator('span')).toHaveCount(3);
  const busy = page.getByTestId('gallery-button-busy');
  await expect(busy).toHaveAttribute('aria-busy', 'true');
  await expect(busy).toHaveAttribute('aria-disabled', 'true');
  await busy.focus();
  await page.keyboard.press('Enter');
  await page.keyboard.press(' ');
  await expect(busy).toBeFocused();

  // Fields: a visible label for each, the description and the error tied by aria-describedby,
  // and aria-invalid on the error.
  for (const [id, label] of [
    ['gallery-field-empty', 'Empty'],
    ['gallery-field-value', 'With a value'],
    ['gallery-field-described', 'With a description'],
    ['gallery-field-invalid', 'With an error'],
    ['gallery-field-disabled', 'Disabled'],
  ] as const) {
    await expect(page.getByLabel(label, { exact: true }).and(page.getByTestId(id))).toBeVisible();
    await expect(page.locator(`label[for="${id}"]`)).toBeVisible();
  }
  await expect(page.getByTestId('gallery-field-value')).toHaveValue('dev-ssh');
  // An email field: a phone's keyboard with an @, and the browser's own email offered.
  const email = page.getByLabel('Email', { exact: true }).and(page.getByTestId('gallery-field-email'));
  await expect(email).toHaveAttribute('type', 'email');
  await expect(email).toHaveAttribute('inputmode', 'email');
  await expect(email).toHaveAttribute('autocomplete', 'email');
  await expect(page.getByTestId('gallery-field-value')).toHaveAttribute('autocomplete', 'off');
  // A compact search box: named by its label, which only a screen reader has; the words show as
  // its placeholder.
  const compact = page.getByTestId('gallery-field-search');
  await expect(compact).toHaveAccessibleName('Search targets');
  await expect(compact).toHaveAttribute('placeholder', 'Search targets');
  expect(await page.locator('label[for="gallery-field-search"]').evaluate((l) => l.getBoundingClientRect().width)).toBeLessThanOrEqual(1);
  await expect(page.getByTestId('gallery-field-described')).toHaveAccessibleDescription('A target’s name, as the admin gave it.');
  const invalid = page.getByTestId('gallery-field-invalid');
  await expect(invalid).toHaveAttribute('aria-invalid', 'true');
  await expect(invalid).toHaveAccessibleDescription('A name is 1 to 63 letters, digits or dashes.');
  await expect(page.getByTestId('gallery-field-empty')).not.toHaveAttribute('aria-invalid', 'true');
  await expect(page.getByTestId('gallery-field-disabled')).toBeDisabled();
  const field = page.getByTestId('gallery-field-empty');
  await field.focus();
  await page.keyboard.type('typed');
  await expect(field).toHaveValue('typed');

  // The menu button: its name, then the APG keys.
  const button = page.getByTestId('gallery-menu-button');
  await expect(button).toHaveAccessibleName('Actions');
  await button.focus();
  await menuKeys(page, button, ['gallery-menu-open', 'gallery-menu-rename', 'gallery-menu-remove']);
  // Open, its items' names (a closed menu's are hidden); choosing an item closes the menu, the
  // focus back on the button.
  await page.keyboard.press('Enter');
  for (const [id, name] of [
    ['gallery-menu-open', 'Open'],
    ['gallery-menu-rename', 'Rename'],
    ['gallery-menu-remove', 'Remove'],
  ] as const) {
    await expect(page.getByTestId(id)).toHaveAttribute('role', 'menuitem');
    await expect(page.getByTestId(id)).toHaveAccessibleName(name);
  }
  await expect(page.getByTestId('gallery-menu-list')).toHaveAccessibleName('Actions');
  await page.keyboard.press('ArrowDown');
  await page.keyboard.press('Enter');
  await expect(page.getByTestId('gallery-menu-list')).toBeHidden();
  await expect(button).toBeFocused();
});

test("the gallery's form, table and dialog are complete from the keyboard @app", async ({ page }) => {
  await page.goto(appUrl('gallery'));
  await expect(page.getByTestId('app-gallery')).toBeVisible();
  for (const id of ['gallery-controls', 'gallery-form', 'gallery-table', 'gallery-dialog']) {
    await expect(page.getByTestId(id)).toBeVisible();
  }

  // The controls: a native select with its label and description; radios in a fieldset with its
  // legend, which Tab enters at the checked one and leaves, the arrows moving the choice; a
  // number field and a password field.
  const select = page.getByTestId('gallery-select');
  expect(await select.evaluate((e) => e.localName)).toBe('select');
  await expect(select).toHaveAccessibleName('Clipboard');
  await expect(select).toHaveAccessibleDescription('Which directions carry text.');
  await select.focus();
  await ringed(page);
  await page.keyboard.press('ArrowDown');
  await expect(select).toHaveValue('to-remote');
  const group = page.getByTestId('gallery-radio');
  expect(await group.evaluate((e) => e.localName)).toBe('fieldset');
  await expect(group.locator('legend')).toHaveText('Kind');
  await page.keyboard.press('Tab');
  await expect(page.getByTestId('gallery-radio-ssh')).toBeFocused();
  await ringed(page);
  await expect(page.getByTestId('gallery-radio-ssh')).toHaveAccessibleName('SSH');
  await page.keyboard.press('ArrowRight');
  await expect(page.getByTestId('gallery-radio-vnc')).toBeFocused();
  await expect(page.getByTestId('gallery-radio-vnc')).toBeChecked();
  // The segmented group: the same radios, the same keys, its choice ringed.
  await page.keyboard.press('Tab');
  await expect(page.getByTestId('gallery-segmented-vnc')).toBeFocused();
  await ringed(page);
  await expect(page.getByTestId('gallery-segmented-vnc')).toHaveAccessibleName('VNC');
  await page.keyboard.press('ArrowRight');
  await expect(page.getByTestId('gallery-segmented-rdp')).toBeChecked();
  await expect(page.getByTestId('gallery-radio-rdp')).toBeChecked();
  await page.keyboard.press('ArrowLeft');
  await expect(page.getByTestId('gallery-segmented-vnc')).toBeChecked();
  await page.keyboard.press('Tab');
  const number = page.getByTestId('gallery-number');
  await expect(number).toBeFocused();
  await expect(number).toHaveAttribute('type', 'number');
  await expect(number).toHaveAttribute('inputmode', 'numeric');
  await expect(number).toHaveAttribute('aria-required', 'true');
  await expect(number).toHaveAccessibleName('Port');
  await page.keyboard.press('Tab');
  const password = page.getByTestId('gallery-password');
  await expect(password).toBeFocused();
  await expect(password).toHaveAttribute('type', 'password');
  await expect(password).toHaveAttribute('autocomplete', 'new-password');
  await page.keyboard.press('Shift+Tab');
  await page.keyboard.press('Shift+Tab');
  await expect(page.getByTestId('gallery-segmented-vnc')).toBeFocused();
  await page.keyboard.press('Shift+Tab');
  await expect(page.getByTestId('gallery-radio-vnc')).toBeFocused();

  // The form: novalidate; its summary (an alert the focus can take) above the fields, its
  // heading, and a link to the field with the error, which focuses it; the field's own error.
  const form = page.getByTestId('gallery-form-sample');
  await expect(form).toHaveAttribute('novalidate', '');
  const summary = page.getByTestId('gallery-form-summary');
  await expect(summary).toHaveAttribute('role', 'alert');
  await expect(summary).toHaveAttribute('tabindex', '-1');
  await expect(summary.locator('h2')).toHaveText('There is 1 problem');
  const port = page.getByTestId('gallery-form-port');
  await expect(port).toHaveAttribute('aria-invalid', 'true');
  await expect(port).toHaveAccessibleDescription('Port is 70000; it must be from 1 to 65535.');
  const link = summary.getByRole('link');
  await expect(link).toHaveAttribute('href', '#gallery-form-port');
  await link.focus();
  await ringed(page);
  await page.keyboard.press('Enter');
  await expect(port).toBeFocused();
  const submit = page.getByTestId('gallery-form-submit');
  await expect(submit).toHaveAttribute('type', 'submit');
  await expect(submit).toHaveAccessibleName('Save');

  // The table: its caption, column headers, each row's header, and its actions by name; its
  // region takes the focus and is named by the caption.
  const table = page.getByTestId('gallery-table-sample');
  await expect(table.locator('caption')).toHaveText('Targets');
  await expect(table.locator('thead th[scope=col]')).toHaveText(['Name', 'Kind', 'Address', 'Actions']);
  await expect(table.locator('tbody th[scope=row]')).toHaveText(['web-1', 'desk-1', 'win-1']);
  const region = page.getByTestId('gallery-table').locator('[role=region]');
  await expect(region).toHaveAttribute('tabindex', '0');
  await expect(region).toHaveAccessibleName('Targets');
  await region.focus();
  await ringed(page);
  for (const [k, id] of ['gallery-table-web-1', 'gallery-table-duplicate-web-1', 'gallery-table-delete-web-1'].entries()) {
    await page.keyboard.press('Tab');
    await expect(page.getByTestId(id), `${k}`).toBeFocused();
    await ringed(page);
  }
  await expect(page.getByTestId('gallery-table-duplicate-web-1')).toHaveAccessibleName('Duplicate web-1');
  await expect(page.getByTestId('gallery-table-delete-desk-1')).toHaveAccessibleName('Delete desk-1');

  // The dialog: Enter opens it modal, named by its heading and described by its message, the
  // focus on its field; Tab stays inside; Escape closes it, the focus back on its button; a
  // click outside leaves it open; Cancel closes it.
  const open = page.getByTestId('gallery-dialog-open');
  const dialog = page.getByTestId('gallery-dialog-sample');
  await open.focus();
  await page.keyboard.press('Enter');
  await expect(dialog).toBeVisible();
  expect(await dialog.evaluate((d) => d.matches(':modal'))).toBe(true);
  await expect(dialog).toHaveAccessibleName('A new secret');
  await expect(dialog).toHaveAccessibleDescription('A dialog keeps the focus inside it until it closes.');
  await expect(page.getByTestId('gallery-dialog-field')).toBeFocused();
  for (let k = 0; k < 6; k += 1) {
    await page.keyboard.press('Tab');
    const inside = await page.evaluate(() => {
      const e = document.activeElement;
      return e === document.body || e === null || e.closest('dialog') !== null;
    });
    expect(inside, `Tab ${k + 1} left the dialog`).toBe(true);
  }
  await page.keyboard.press('Escape');
  await expect(dialog).toBeHidden();
  await expect(open).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(dialog).toBeVisible();
  await page.getByTestId('gallery-dialog-field').fill('typed');
  await page.mouse.click(5, 5);
  await expect(dialog).toBeVisible();
  await expect(page.getByTestId('gallery-dialog-field')).toHaveValue('typed');
  await page.getByTestId('gallery-dialog-cancel').click();
  await expect(dialog).toBeHidden();
  await expect(open).toBeFocused();

  // The focus goes back with the close itself, not a task later in the close event: a control
  // focused right after the dialog closes keeps the focus (the admin's search box, typed into
  // just after a delete, lost it to the heading).
  await page.keyboard.press('Enter');
  await expect(dialog).toBeVisible();
  const kept = await page.evaluate(async () => {
    const element = document.getElementById('gallery-dialog-sample') as HTMLDialogElement;
    (document.querySelector('[data-testid="gallery-dialog-cancel"]') as HTMLElement).click();
    // Preact renders in a microtask, and its layout effect closes the dialog; the close event is
    // a task later.
    for (let k = 0; k < 5 && element.open; k += 1) await Promise.resolve();
    if (element.open) return 'still open after the render';
    const backAtOnce = document.activeElement?.getAttribute('data-testid');
    document.getElementById('gallery-field-empty')?.focus();
    await new Promise((done) => setTimeout(done, 100));
    return `${backAtOnce} then ${document.activeElement?.id}`;
  });
  expect(kept).toBe('gallery-dialog-open then gallery-field-empty');
});

test("the gallery's tabs and toasts are complete from the keyboard @app", async ({ page }) => {
  await page.goto(appUrl('gallery'));
  await expect(page.getByTestId('app-gallery')).toBeVisible();
  await headingFocused(page);

  // The tabs: a named tablist; each tab a button with aria-selected and
  // aria-controls, a roving tabindex; each panel labelled by its tab, hidden unless selected.
  const list = page.getByTestId('gallery-tabs-list');
  await expect(list).toHaveAttribute('role', 'tablist');
  await expect(list).toHaveAccessibleName('Sample sessions');
  const tab = (name: string) => page.getByTestId(`gallery-tab-${name}`);
  const panel = (name: string) => page.getByTestId(`gallery-panel-${name}`);
  for (const name of ['web-1', 'desk-1', 'win-1']) {
    expect(await tab(name).evaluate((e) => e.localName)).toBe('button');
    await expect(tab(name)).toHaveAttribute('role', 'tab');
    const controls = await tab(name).getAttribute('aria-controls');
    expect(await panel(name).getAttribute('id')).toBe(controls);
    await expect(panel(name)).toHaveAttribute('role', 'tabpanel');
    expect(await panel(name).getAttribute('aria-labelledby')).toBe(await tab(name).getAttribute('id'));
  }
  // The status word is read with its tab's name.
  await expect(tab('desk-1')).toHaveAccessibleName('desk-1, reconnecting');
  await expect(tab('desk-1')).toHaveAttribute('data-status', 'reconnecting');
  const selected = async (name: string) => {
    await expect(tab(name)).toHaveAttribute('aria-selected', 'true');
    await expect(tab(name)).toHaveAttribute('tabindex', '0');
    await expect(panel(name)).toBeVisible();
    for (const other of ['web-1', 'desk-1', 'win-1'].filter((n) => n !== name)) {
      if ((await tab(other).count()) === 0) continue;
      await expect(tab(other)).toHaveAttribute('aria-selected', 'false');
      await expect(tab(other)).toHaveAttribute('tabindex', '-1');
      await expect(panel(other)).toBeHidden();
    }
  };
  await selected('web-1');

  // Tab reaches the selected tab, with a ring; the arrows move and select, wrapping; Home and End.
  await page.getByTestId('gallery-dialog-open').focus();
  await page.keyboard.press('Tab');
  await expect(tab('web-1')).toBeFocused();
  await ringed(page);
  await page.keyboard.press('ArrowRight');
  await expect(tab('desk-1')).toBeFocused();
  await selected('desk-1');
  await page.keyboard.press('ArrowRight');
  await page.keyboard.press('ArrowRight');
  await expect(tab('web-1')).toBeFocused();
  await selected('web-1');
  await page.keyboard.press('ArrowLeft');
  await expect(tab('win-1')).toBeFocused();
  await selected('win-1');
  await page.keyboard.press('Home');
  await expect(tab('web-1')).toBeFocused();
  await selected('web-1');
  await page.keyboard.press('End');
  await expect(tab('win-1')).toBeFocused();
  await selected('win-1');
  // Tab leaves the list for the panel.
  await page.keyboard.press('Tab');
  await expect(panel('win-1')).toBeFocused();
  await ringed(page);
  await page.keyboard.press('Shift+Tab');
  await expect(tab('win-1')).toBeFocused();

  // Enter moves the focus to the panel; Delete closes the focused tab, and the newly selected one
  // takes the focus.
  await page.keyboard.press('ArrowLeft');
  await expect(tab('desk-1')).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(panel('desk-1')).toBeFocused();
  await page.keyboard.press('Shift+Tab');
  await expect(tab('desk-1')).toBeFocused();
  await page.keyboard.press('Delete');
  await expect(tab('desk-1')).toHaveCount(0);
  await expect(tab('win-1')).toBeFocused();
  await selected('win-1');
  await page.keyboard.press('Delete');
  await expect(tab('web-1')).toBeFocused();
  await selected('web-1');

  // The toasts: a named region holding a status list; each toast's action and Dismiss take the
  // focus with a ring, and no toast takes it on its own.
  const region = page.getByTestId('gallery-toasts-region');
  await expect(region).toHaveAttribute('role', 'region');
  await expect(region).toHaveAccessibleName('Sample notifications');
  await expect(region.getByRole('status')).toHaveCount(1);
  const toasts = page.getByTestId('gallery-toast');
  await expect(toasts).toHaveCount(2);
  await expect(toasts.nth(0)).toHaveAttribute('data-kind', 'clipboard');
  await expect(toasts.nth(0)).toContainText('The browser didn’t let Salsa write to your clipboard');
  await expect(toasts.nth(1)).toContainText('dev started watching');
  await expect(toasts.nth(1).getByTestId('gallery-toast-action')).toHaveCount(0);
  const active = () => page.evaluate(() => document.activeElement?.closest('.ds-toast') !== null);
  expect(await active()).toBe(false);
  const action = page.getByTestId('gallery-toast-action');
  await expect(action).toHaveAccessibleName('Copy it here');
  await page.getByTestId('gallery-dialog-open').focus();
  // Tab passes the tab list and its panel, then the toasts' controls in order.
  await page.keyboard.press('Tab');
  await page.keyboard.press('Tab');
  await page.keyboard.press('Tab');
  await expect(action).toBeFocused();
  await ringed(page);
  await page.keyboard.press('Tab');
  const dismiss = toasts.nth(0).getByTestId('gallery-toast-dismiss');
  await expect(dismiss).toBeFocused();
  await expect(dismiss).toHaveAccessibleName('Dismiss');
  await ringed(page);
  await page.keyboard.press('Tab');
  await expect(toasts.nth(1).getByTestId('gallery-toast-dismiss')).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(toasts).toHaveCount(1);
  // The action runs and hides its toast.
  await action.focus();
  await page.keyboard.press('Enter');
  await expect(toasts).toHaveCount(0);
});

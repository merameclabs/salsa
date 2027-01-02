// The gallery: the design system's tokens and its
// components in their states, static so that its screenshots are stable. No user needed. The body
// of its page: the shell gives it its root and heading, and loads it with the admin's views (admin/views.tsx).

import { useRef, useState } from 'preact/hooks';

import { Button } from '../ds/button.tsx';
import { Card } from '../ds/card.tsx';
import { Dialog } from '../ds/dialog.tsx';
import { EmptyState } from '../ds/empty-state.tsx';
import { Field } from '../ds/field.tsx';
import { Form } from '../ds/form.tsx';
import { Icon } from '../ds/icon.tsx';
import { appWindow, bot, chevronDown, circle, circleCheck, circleQuestionMark, circleUser, download, ellipsis, file, film, folder, graduationCap, inbox, keyRound, lock, logOut, maximize, menu, mic, monitor, panelLeft, pause, play, plug, plus, radio, rotateCw, scrollText, search, searchX, server, squareTerminal, sunMoon, triangleAlert, upload, users, volume2, wifiOff, x } from '../ds/icons.ts';
import { Menu } from '../ds/menu.tsx';
import { PageHeader } from '../ds/page-header.tsx';
import { Badge, StatusPill } from '../ds/pill.tsx';
import { RadioGroup } from '../ds/radio-group.tsx';
import { Select } from '../ds/select.tsx';
import { Skeleton } from '../ds/skeleton.tsx';
import { Table } from '../ds/table.tsx';
import { panelId, TabPanel, Tabs } from '../ds/tabs.tsx';
import { type ToastItem, Toasts } from '../ds/toast.tsx';
import { t } from '../messages/index.ts';

/** The neutrals, the accent and the focus ring; then each status with its text-on and its subtle background. */
const COLORS = ['bg', 'surface', 'sunken', 'text', 'text-muted', 'border', 'border-subtle', 'accent', 'accent-text', 'accent-subtle', 'focus'] as const;
const STATUSES = ['success', 'warning', 'danger', 'info'] as const;
const TONES = ['neutral', ...STATUSES] as const;
/** Every icon of ds/icons.ts, by its name there (imported one by one: a namespace import would put
 * them all in the entry's chunk). */
const ICONS = Object.entries({ appWindow, bot, chevronDown, circle, circleCheck, circleQuestionMark, circleUser, download, ellipsis, file, film, folder, graduationCap, inbox, keyRound, lock, logOut, maximize, menu, mic, monitor, panelLeft, pause, play, plug, plus, radio, rotateCw, scrollText, search, searchX, server, squareTerminal, sunMoon, triangleAlert, upload, users, volume2, wifiOff, x });
const RADII = ['-sm', '', '-lg', '-xl', '-full'] as const;
const SHADOWS = ['', '-lg'] as const;
const SIZES = [1, 2, 3, 4, 5] as const;
const SPACES = [1, 2, 3, 4, 5, 6, 7] as const;
/** The gallery's own layout, as styles on its elements: it is one page, and its rules would be in
 * every page's stylesheet. */
const SECTION = { display: 'grid', gap: 'var(--salsa-space-3)' };
const ROW = { display: 'flex', flexWrap: 'wrap', alignItems: 'flex-start', gap: 'var(--salsa-space-4)' };
const ROW_CENTRE = { ...ROW, alignItems: 'center' };
const LIST = { ...ROW, listStyle: 'none', padding: 0, margin: 0 };
const SWATCH = { display: 'grid', gap: 'var(--salsa-space-1)', width: '9rem', fontSize: 'var(--salsa-font-size-1)' };
const CHIP = { height: '2.5rem', borderWidth: '1px', borderStyle: 'solid', borderColor: 'var(--salsa-color-border-subtle)', borderRadius: 'var(--salsa-radius)' };
const STATUS = { ...CHIP, display: 'grid', placeItems: 'center', height: '2rem', fontWeight: 'var(--salsa-font-weight-medium)' };
const SHAPE = { ...CHIP, width: '5rem', height: '3rem', borderColor: 'var(--salsa-color-border)', background: 'var(--salsa-color-surface)' };
const BAR = { height: 'var(--salsa-space-4)', background: 'var(--salsa-color-accent)' };
const ICON_ITEM = { display: 'inline-flex', alignItems: 'center', gap: 'var(--salsa-space-2)' };
/** An icon is 1.125em: 1.5rem here. */
const ICON_SIZE = { display: 'inline-flex', fontSize: 'calc(1.5rem / 1.125)' };
/** The table's sample rows: data, as a target's are. */
const ROWS = [
  { name: 'web-1', kind: 'ssh', address: '10.0.0.5:22' },
  { name: 'desk-1', kind: 'vnc', address: '10.0.0.6:5900' },
  { name: 'win-1', kind: 'rdp', address: 'win1.corp.example:3389' },
] as const;

export function GalleryView() {
  const noop = () => {};
  return (
    <>
      <p class="view-text">{t('gallery.text')}</p>

      <section style={SECTION} data-testid="gallery-tokens" aria-labelledby="gallery-tokens-h">
        <h2 id="gallery-tokens-h">{t('gallery.tokens')}</h2>
        <h3>{t('gallery.colors')}</h3>
        <ul aria-label={t('gallery.colors')} style={LIST}>
          {COLORS.map((name) => (
            <li key={name} style={SWATCH}>
              <span style={{ ...CHIP, background: `var(--salsa-color-${name})` }} />
              <code>{`--salsa-color-${name}`}</code>
            </li>
          ))}
          {STATUSES.map((name) => (
            <li key={name} style={SWATCH}>
              <span style={{ ...STATUS, background: `var(--salsa-color-${name})`, color: `var(--salsa-color-${name}-text)` }}>
                {`${name}-text`}
              </span>
              <span style={{ ...STATUS, background: `var(--salsa-color-${name}-subtle)`, color: `var(--salsa-color-${name})` }}>
                {`${name}-subtle`}
              </span>
              <code>{`--salsa-color-${name}`}</code>
            </li>
          ))}
        </ul>
        <h3>{t('gallery.type')}</h3>
        <div style={SECTION}>
          {SIZES.map((n) => (
            <p key={n} style={{ fontSize: `var(--salsa-font-size-${n})` }}>
              <code>{`--salsa-font-size-${n}`}</code> {t('gallery.type.sample')}
            </p>
          ))}
        </div>
        <h3>{t('gallery.spacing')}</h3>
        <div style={SECTION}>
          {SPACES.map((n) => (
            <div key={n} style={ROW}>
              <code>{`--salsa-space-${n}`}</code>
              <span style={{ ...BAR, width: `var(--salsa-space-${n})` }} />
            </div>
          ))}
        </div>
        <h3>{t('gallery.radius')}</h3>
        <div style={ROW}>
          {RADII.map((name) => (
            <div key={name} style={SWATCH}>
              <span style={{ ...SHAPE, borderRadius: `var(--salsa-radius${name})` }} />
              <code>{`--salsa-radius${name}`}</code>
            </div>
          ))}
        </div>
        <h3>{t('gallery.elevation')}</h3>
        <div style={ROW}>
          {SHADOWS.map((name) => (
            <div key={name} style={SWATCH}>
              <span style={{ ...SHAPE, boxShadow: `var(--salsa-shadow${name})` }} />
              <code>{`--salsa-shadow${name}`}</code>
            </div>
          ))}
        </div>
        <h3>{t('gallery.icons')}</h3>
        <ul data-testid="gallery-icons" aria-label={t('gallery.icons')} style={LIST}>
          {ICONS.map(([name, icon]) => (
            <li key={name} style={ICON_ITEM}>
              <span style={ICON_SIZE}>
                <Icon icon={icon} />
              </span>
              <code>{name}</code>
            </li>
          ))}
        </ul>
      </section>

      <section style={SECTION} data-testid="gallery-button" aria-labelledby="gallery-button-h">
        <h2 id="gallery-button-h">{t('gallery.button')}</h2>
        <div style={ROW_CENTRE}>
          <Button variant="primary" testId="gallery-button-primary" onClick={noop}>
            {t('gallery.button.primary')}
          </Button>
          <Button testId="gallery-button-secondary" onClick={noop}>
            {t('gallery.button.secondary')}
          </Button>
          <Button disabled testId="gallery-button-disabled" onClick={noop}>
            {t('gallery.button.disabled')}
          </Button>
          <Button busy testId="gallery-button-busy" onClick={noop}>
            {t('gallery.button.busy')}
          </Button>
        </div>
        <div style={ROW_CENTRE}>
          <Button variant="quiet" testId="gallery-button-quiet" onClick={noop}>
            {t('gallery.button.quiet')}
          </Button>
          <Button variant="danger" testId="gallery-button-danger" onClick={noop}>
            {t('gallery.button.danger')}
          </Button>
          <Button size="small" testId="gallery-button-small" onClick={noop}>
            {t('gallery.button.small')}
          </Button>
          <Button variant="primary" icon={plus} testId="gallery-button-icon" onClick={noop}>
            {t('gallery.button.icon')}
          </Button>
          <Button variant="quiet" icon={ellipsis} iconOnly label={t('gallery.button.more')} testId="gallery-button-more" onClick={noop} />
          <Button variant="quiet" size="small" icon={x} iconOnly label={t('toast.dismiss')} testId="gallery-button-dismiss" onClick={noop} />
        </div>
      </section>

      <section style={SECTION} data-testid="gallery-status" aria-labelledby="gallery-status-h">
        <h2 id="gallery-status-h">{t('gallery.status')}</h2>
        <div style={ROW}>
          {TONES.map((tone) => (
            <StatusPill key={tone} tone={tone} testId={`gallery-pill-${tone}`}>
              {t(`gallery.status.${tone}`)}
            </StatusPill>
          ))}
          <Badge testId="gallery-badge">{12}</Badge>
          <Badge accent testId="gallery-badge-accent">
            {3}
          </Badge>
        </div>
        <div style={ROW}>
          <Card testId="gallery-card">
            <p>{t('gallery.card')}</p>
          </Card>
          <Card needs testId="gallery-card-needs">
            <p>{t('gallery.card.needs')}</p>
          </Card>
        </div>
      </section>

      <section style={SECTION} data-testid="gallery-page" aria-labelledby="gallery-page-h">
        <h2 id="gallery-page-h">{t('gallery.page')}</h2>
        <PageHeader
          as="h3"
          title={t('gallery.page.title')}
          text={t('gallery.page.text')}
          testId="gallery-page-header"
          action={
            <Button variant="primary" icon={plus} testId="gallery-page-action" onClick={noop}>
              {t('gallery.page.action')}
            </Button>
          }
        />
        <EmptyState
          icon={inbox}
          text={t('gallery.empty')}
          hint={t('gallery.empty.hint')}
          testId="gallery-empty"
          action={
            <Button variant="primary" icon={plus} testId="gallery-empty-action" onClick={noop}>
              {t('gallery.page.action')}
            </Button>
          }
        />
        <Skeleton label={t('state.loading')} testId="gallery-skeleton" />
      </section>

      <section style={SECTION} data-testid="gallery-field" aria-labelledby="gallery-field-h">
        <h2 id="gallery-field-h">{t('gallery.field')}</h2>
        <Field id="gallery-field-empty" label={t('gallery.field.empty')} value="" />
        <Field id="gallery-field-value" label={t('gallery.field.value')} value={t('gallery.field.value.sample')} />
        <Field
          id="gallery-field-described"
          label={t('gallery.field.described')}
          value=""
          description={t('gallery.field.description')}
        />
        <Field
          id="gallery-field-invalid"
          label={t('gallery.field.invalid')}
          value={t('gallery.field.value.sample')}
          error={t('gallery.field.error')}
        />
        <Field id="gallery-field-disabled" label={t('gallery.field.disabled')} value="" disabled />
        <Field id="gallery-field-email" type="email" label={t('gallery.field.email')} value="alice@example.com" />
        <Field id="gallery-field-search" type="search" label={t('gallery.field.search')} value="" compact />
      </section>

      <section style={SECTION} data-testid="gallery-menu" aria-labelledby="gallery-menu-h">
        <h2 id="gallery-menu-h">{t('gallery.menu')}</h2>
        <div>
          <Menu
            id="gallery-menu-button"
            button={t('gallery.menu.button')}
            listTestId="gallery-menu-list"
            items={[
              { id: 'open', text: t('gallery.menu.open'), testId: 'gallery-menu-open', onSelect: noop },
              { id: 'rename', text: t('gallery.menu.rename'), testId: 'gallery-menu-rename', onSelect: noop },
              { id: 'remove', text: t('gallery.menu.remove'), testId: 'gallery-menu-remove', onSelect: noop },
            ]}
          />
        </div>
      </section>

      <GalleryControls />
      <GalleryForm />
      <GalleryTable />
      <GalleryDialog />
      <GalleryTabs />
      <GalleryToasts />
    </>
  );
}

function GalleryControls() {
  const [choice, setChoice] = useState('both');
  const [kind, setKind] = useState('ssh');
  const kinds = (['ssh', 'vnc', 'rdp'] as const).map((value) => ({ value, label: t(`kind.${value}`) }));
  return (
    <section style={SECTION} data-testid="gallery-controls" aria-labelledby="gallery-controls-h">
      <h2 id="gallery-controls-h">{t('gallery.controls')}</h2>
      <Select
        id="gallery-select"
        label={t('gallery.select')}
        value={choice}
        onChange={setChoice}
        description={t('gallery.select.description')}
        choices={[
          { value: 'both', label: t('gallery.select.both') },
          { value: 'to-remote', label: t('gallery.select.to-remote') },
          { value: 'off', label: t('gallery.select.off') },
        ]}
      />
      <RadioGroup
        id="gallery-radio"
        name="gallery-radio"
        legend={t('gallery.radio')}
        value={kind}
        onChange={setKind}
        choices={kinds}
        choiceTestId="gallery-radio"
      />
      <RadioGroup
        id="gallery-segmented"
        name="gallery-segmented"
        legend={t('gallery.segmented')}
        value={kind}
        onChange={setKind}
        choices={kinds}
        choiceTestId="gallery-segmented"
        segmented
      />
      <Field id="gallery-number" type="number" label={t('gallery.number')} value="22" required />
      <Field id="gallery-password" type="password" label={t('gallery.password')} value="" />
    </section>
  );
}

function GalleryForm() {
  return (
    <section style={SECTION} data-testid="gallery-form" aria-labelledby="gallery-form-h">
      <h2 id="gallery-form-h">{t('gallery.form')}</h2>
      <Form
        id="gallery-form-sample"
        errors={[{ field: 'gallery-form-port', text: t('gallery.form.error') }]}
        onSubmit={() => {}}
        submit={t('gallery.form.submit')}
        testId="gallery-form-sample"
        submitTestId="gallery-form-submit"
        summaryTestId="gallery-form-summary"
      >
        <Field id="gallery-form-name" label={t('gallery.form.name')} value="web-1" required />
        <Field
          id="gallery-form-port"
          type="number"
          label={t('gallery.form.port')}
          value="70000"
          required
          error={t('gallery.form.error')}
        />
      </Form>
    </section>
  );
}

function GalleryTable() {
  return (
    <section style={SECTION} data-testid="gallery-table" aria-labelledby="gallery-table-h">
      <h2 id="gallery-table-h">{t('gallery.table')}</h2>
      <Table
        id="gallery-table-sample"
        caption={t('gallery.table.caption')}
        columns={[t('gallery.table.name'), t('gallery.table.kind'), t('gallery.table.address')]}
        actions={t('gallery.table.actions')}
        rows={ROWS.map((row) => ({
          key: row.name,
          header: (
            <a href="#gallery-table-h" data-testid={`gallery-table-${row.name}`}>
              {row.name}
            </a>
          ),
          cells: [t(`kind.${row.kind}`), row.address],
          actions: (
            <>
              <a href="#gallery-table-h" data-testid={`gallery-table-duplicate-${row.name}`} aria-label={t('gallery.table.duplicate.label', { name: row.name })}>
                {t('gallery.table.duplicate')}
              </a>
              <Button testId={`gallery-table-delete-${row.name}`} label={t('gallery.table.delete.label', { name: row.name })} onClick={() => {}}>
                {t('gallery.table.delete')}
              </Button>
            </>
          ),
        }))}
      />
    </section>
  );
}

function GalleryDialog() {
  const [open, setOpen] = useState(false);
  const field = useRef<HTMLInputElement>(null);
  const [value, setValue] = useState('');
  return (
    <section style={SECTION} data-testid="gallery-dialog" aria-labelledby="gallery-dialog-h">
      <h2 id="gallery-dialog-h">{t('gallery.dialog')}</h2>
      <div>
        <Button testId="gallery-dialog-open" onClick={() => setOpen(true)}>
          {t('gallery.dialog.open')}
        </Button>
      </div>
      <Dialog
        id="gallery-dialog-sample"
        open={open}
        title={t('gallery.dialog.title')}
        message={<p>{t('gallery.dialog.message')}</p>}
        onClose={() => setOpen(false)}
        initialFocus={field}
        buttons={
          <>
            <Button variant="primary" testId="gallery-dialog-save" onClick={() => setOpen(false)}>
              {t('gallery.dialog.save')}
            </Button>
            <Button testId="gallery-dialog-cancel" onClick={() => setOpen(false)}>
              {t('gallery.dialog.cancel')}
            </Button>
          </>
        }
      >
        <Field id="gallery-dialog-field" label={t('gallery.dialog.field')} value={value} onInput={setValue} inputRef={field} />
      </Dialog>
    </section>
  );
}

/** The tabs' samples: three, each with its kind's icon and its state's dot,
 * one with a status word. */
const SAMPLE_TABS = [
  { key: 'web-1', status: null, dataStatus: 'open', icon: squareTerminal },
  { key: 'desk-1', status: 'gallery.tabs.reconnecting', dataStatus: 'reconnecting', icon: monitor },
  { key: 'win-1', status: null, dataStatus: 'closed', icon: monitor },
] as const;

function GalleryTabs() {
  // Delete removes the focused tab until the page reloads; Enter moves the focus to its panel.
  const [tabs, setTabs] = useState<readonly (typeof SAMPLE_TABS)[number][]>(SAMPLE_TABS);
  const [selected, setSelected] = useState<string | null>('web-1');
  const close = (key: string) => {
    const at = tabs.findIndex((tab) => tab.key === key);
    const rest = tabs.filter((tab) => tab.key !== key);
    setTabs(rest);
    if (selected === key) setSelected((rest[at] ?? rest[at - 1])?.key ?? null);
  };
  const enter = (key: string) => document.getElementById(panelId('gallery-tabs', key))?.focus();
  return (
    <section style={SECTION} data-testid="gallery-tabs" aria-labelledby="gallery-tabs-h">
      <h2 id="gallery-tabs-h">{t('gallery.tabs')}</h2>
      <Tabs
        id="gallery-tabs"
        label={t('gallery.tabs.label')}
        tabs={tabs.map((tab) => ({
          key: tab.key,
          label: tab.key,
          testId: `gallery-tab-${tab.key}`,
          dataStatus: tab.dataStatus,
          icon: tab.icon,
          closeLabel: t('workspace.tab.close', { name: tab.key }),
          closeTestId: `gallery-tab-close-${tab.key}`,
          ...(tab.status === null ? {} : { status: t(tab.status) }),
        }))}
        selected={selected}
        onSelect={setSelected}
        onClose={close}
        onEnter={enter}
        testId="gallery-tabs-list"
      />
      {tabs.map((tab) => (
        <TabPanel id="gallery-tabs" tabKey={tab.key} selected={tab.key === selected} focusable key={tab.key} testId={`gallery-panel-${tab.key}`}>
          <p>{t('gallery.tabs.panel', { name: tab.key })}</p>
        </TabPanel>
      ))}
    </section>
  );
}

/** The toasts' samples: one with an action, shown still. */
const SAMPLE_TOASTS: readonly ToastItem[] = [
  { id: 1, kind: 'clipboard', text: t('gallery.toasts.clipboard'), action: { text: t('gallery.toasts.copy'), run: () => {} } },
  { id: 2, kind: 'watching', text: t('gallery.toasts.watching') },
];

function GalleryToasts() {
  const [toasts, setToasts] = useState(SAMPLE_TOASTS);
  return (
    <section style={SECTION} data-testid="gallery-toasts" aria-labelledby="gallery-toasts-h">
      <h2 id="gallery-toasts-h">{t('gallery.toasts')}</h2>
      <Toasts
        label={t('gallery.toasts.label')}
        toasts={toasts}
        onDismiss={(id) => setToasts((list) => list.filter((toast) => toast.id !== id))}
        still
        testId="gallery-toasts-region"
        toastTestId="gallery-toast"
        actionTestId="gallery-toast-action"
        dismissTestId="gallery-toast-dismiss"
      />
    </section>
  );
}
